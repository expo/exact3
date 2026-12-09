//! Structured Web JS expression and action lowering over `exact_plan::cfg_fold`
//! (`LLP 1228.001` D3.3, `LLP 1229.004` D1.1).
//!
//! Single-path SCNF lowerer covering Format-7 `StoreLocal(u16)`, `AbortTurn`,
//! `Emit`, `LoadSessionSlot`/`StoreSessionSlot`, `Int`/`I53*`/`IntToFloat`/`FloatToInt`,
//! `LoadEnv`, `CollectionWrite`, `CollectionStatus`, `NativeProps` (`authored_data`),
//! and `errors: Option<&mut Vec<CollectedError>>` collection.

use super::{
    alternatives, call, capture_thunk, checked_concat, concat_dimension, entry, hint_values,
    id_text, known, lower_checked, optional_result, primitive, printer, Checked, CollectedError,
    Condition, Entry, Helper, Navigation, Scope,
};
use crate::plan::Plan;
use crate::projection::props::idref::IdText;
use crate::resource::{guarded, quote, slots, transactional};
use exact_plan::cfg_fold::{
    CfgBlock, CfgBody, CfgExpr, CfgExprKind, CfgStmt, CfgStmtKind, IfSomeKind, LocalUse,
};
use exact_plan::numeric::{I53_MAX, I53_MIN};
use exact_plan::{Code, Opcode, Stdlib, TypeKind, TypesId, Value};

#[path = "expr_cfg_scan.rs"]
mod scan;
use scan::{expr_may_have_effect, is_simple_js, scan_block, stmt_mutates_or_effects, CfgFlags};

struct Emitter<'a, 'p, 'n, 'e> {
    plan: &'a Plan<'p>,
    scope: &'a Scope,
    local_uses: &'a [LocalUse],
    reached: &'a [u32],
    joined: bool,
    transactional: bool,
    ordered: bool,
    has_mutable_locals: bool,
    join_lists: bool,
    defer_writes: bool,
    prove_id_text: bool,
    traps: &'a mut bool,
    errors: Option<&'e mut Vec<CollectedError>>,
    show_modal_count: usize,
    navigation: Option<&'a mut Navigation<'n>>,
    locals: Vec<Entry>,
    statements: String,
    branch_depth: usize,
    callback_depth: usize,
}

impl Emitter<'_, '_, '_, '_> {
    fn state(&self, id: u32) -> Checked<usize> {
        self.reached
            .binary_search(&id)
            .map_err(|_| "unreached state".into())
    }

    fn typed(&self, ty: Option<TypesId>) -> bool {
        ty.is_some_and(|t| self.plan.type_(t).kind == TypeKind::Option)
    }

    fn record_stmt_error(&mut self, err: String, dialog: Option<usize>) -> Checked<()> {
        match self.errors.as_mut() {
            Some(errors) => {
                errors.push(CollectedError {
                    message: err,
                    dialog,
                });
                self.statements.push(';');
                Ok(())
            }
            None => Err(err),
        }
    }

    fn record_expr_error(&mut self, err: String, option: bool) -> Checked<Entry> {
        match self.errors.as_mut() {
            Some(errors) => {
                errors.push(CollectedError {
                    message: err,
                    dialog: None,
                });
                Ok(Entry {
                    option,
                    ..entry("undefined".into(), false)
                })
            }
            None => Err(err),
        }
    }

    fn materialize(&mut self, name: String, value: &mut Entry) {
        self.statements
            .push_str(&format!("var {name}={};", value.js));
        value.js = name;
        value.value = None;
    }

    fn bind_entry(&mut self, pc: usize, binding: u32, _slot: u16, mut value: Entry) {
        let u = self.local_uses[binding as usize];
        if u.writes > 0 {
            // Bug 1 fix: name every mutable local by its unique `cfg_fold` `binding: u32`
            // so sequential reuse of local slot 0 never emits duplicate `let l0`!
            let name = format!("l{binding}");
            self.statements
                .push_str(&format!("let {name}={};", value.js));
            value.js = name;
            value.value = None;
            value.binding = None;
            self.locals.push(value);
            return;
        }
        let simple = is_simple_js(&value.js);
        let is_reused = u.reads > 1 || u.in_callback;
        // Bug 2 fix: whenever the body has mutable locals, eagerly materialize non-constant
        // `BindLocal` expressions so subsequent `StoreLocal` mutations cannot alias or invert reads!
        let needs_eager =
            self.has_mutable_locals && !self.scope.alternatives && value.value.is_none();
        if !self.scope.alternatives
            && value.value.is_none()
            && (needs_eager || (!simple && is_reused))
        {
            if self.ordered || self.has_mutable_locals {
                self.materialize(format!("l{binding}_{pc}"), &mut value);
            } else {
                let name = format!("l{binding}");
                value.binding = Some((value.js, self.statements.len()));
                value.js = name;
            }
        }
        self.locals.push(value);
    }

    fn drop_entry(&mut self, value_opt: Option<&mut Entry>) -> Checked<()> {
        let local = self.locals.pop().ok_or("resource local")?;
        if let Some((argument, start)) = local.binding {
            if let Some(body) = value_opt {
                // Bug 3 fix: when `body` emitted statements, declare the binding at statement
                // scope before those statements instead of arrow-wrapping after them!
                if self.statements.len() > start {
                    let body_stmts = self.statements.split_off(start);
                    self.statements
                        .push_str(&format!("var {}={argument};{body_stmts}", local.js));
                } else {
                    body.js = format!("(({})=>{})({argument})", local.js, body.js);
                }
            } else {
                let body = self.statements.split_off(start);
                self.statements
                    .push_str(&format!("{{const {}={argument};{body}}}", local.js));
            }
        }
        Ok(())
    }

    fn option_test(&self, scrutinee: &Entry) -> Entry {
        let mut test = entry(format!("({}!==null)", scrutinee.js), true);
        if self.scope.dimension_strings {
            if *self.traps {
                test.condition_taken = scrutinee.option_tag;
            } else {
                test.value = scrutinee.option_tag.map(Value::Bool);
            }
        }
        test
    }

    fn unwrap_entry(&self, mut value: Entry) -> Entry {
        value.option = false;
        value.option_tag = None;
        value.value = match (self.scope.dimension_strings, value.value) {
            (true, Some(Value::Option(Some(payload)))) => Some(payload.as_ref().clone()),
            _ => None,
        };
        value
    }

    fn emit_block(
        &mut self,
        block: &CfgBlock,
        unwrapped: Option<&Entry>,
        top_level: bool,
    ) -> Checked<Option<Entry>> {
        for stmt in &block.stmts {
            self.emit_stmt(stmt, unwrapped)?;
        }
        let result = match &block.result {
            Some(expr) => Some(self.emit_expr_dispatch(expr, unwrapped, top_level)?),
            None => None,
        };
        if block.aborted {
            self.statements.push_str("throw Error('TurnAborted');");
        }
        Ok(result)
    }

    fn emit_stmt(&mut self, stmt: &CfgStmt, unwrapped: Option<&Entry>) -> Checked<()> {
        let pc = stmt.pc;
        match &stmt.kind {
            CfgStmtKind::BindLocal(binding, slot, value) => {
                let v = self.emit_expr(value, unwrapped)?;
                self.bind_entry(pc, *binding, *slot, v);
            }
            CfgStmtKind::DropLocal(_) => {
                self.drop_entry(None)?;
            }
            CfgStmtKind::StoreLocal(binding, _slot, value) => {
                // Bug 1 fix: write to unique binding identifier `l{binding}`.
                let v = self.emit_expr(value, unwrapped)?;
                self.statements.push_str(&format!("l{binding}={};", v.js));
            }
            CfgStmtKind::StoreSessionSlot(slot, value) => {
                let v = self.emit_expr(value, unwrapped)?;
                self.statements
                    .push_str(&format!("sessionSlots[{slot}]={};", v.js));
            }
            CfgStmtKind::Emit(event_idx, args) => {
                let mut js_args = Vec::with_capacity(args.len());
                for a in args {
                    js_args.push(self.emit_expr(a, unwrapped)?.js);
                }
                // Synchronous JS parent callback sharing active `turn()` journal;
                // unwinds on `TurnAborted` and exits early if parent retired this frame!
                self.statements.push_str(&format!(
                    "if(typeof $emit==='function'&&$emit({event_idx},[{}]))return;",
                    js_args.join(",")
                ));
            }
            CfgStmtKind::Pop(value) => {
                // Bug 4 fix: preserve side-effectful / trapping discarded expressions!
                let v = self.emit_expr(value, unwrapped)?;
                if expr_may_have_effect(value) && !v.js.is_empty() && v.js != "undefined" {
                    self.statements.push_str(&format!("{};", v.js));
                }
            }
            CfgStmtKind::Refresh(r) => {
                let id = r.0;
                let res = match (
                    self.transactional,
                    self.scope.guarded_resource
                        || guarded(self.plan, None)
                        || crate::mutation::can_cycle_gates(self.plan),
                ) {
                    (true, _) => Ok(format!("forced.add({id});")),
                    _ if !self.statements.is_empty() => {
                        Err("resource action has several effects".into())
                    }
                    (false, true) => Ok(format!("refresh({id},true);")),
                    (false, false) => Ok(format!("ask({id},true);")),
                };
                match res {
                    Ok(effect) => self.statements.push_str(&effect),
                    Err(err) => self.record_stmt_error(err, None)?,
                }
            }
            CfgStmtKind::Send(mutation, source, args) => {
                let mut js_args = Vec::with_capacity(args.len());
                for a in args {
                    js_args.push(self.emit_expr(a, unwrapped)?.js);
                }
                let name = self.plan.str(*source);
                let src = self.plan.fetches.iter().position(|f| {
                    self.plan.str(self.plan.sources[f.source.0 as usize].name) == name
                });
                match src {
                    Some(src) => self.statements.push_str(&format!(
                        "send({},{src},[{}]);",
                        mutation.0,
                        js_args.join(",")
                    )),
                    None => {
                        self.record_stmt_error("mutation needs a declared source".into(), None)?
                    }
                }
            }
            CfgStmtKind::Command(name, args) => {
                let command = self.plan.str(*name);
                let dialog = if command == "showModal" {
                    let cur = self.show_modal_count;
                    self.show_modal_count += 1;
                    Some(cur)
                } else {
                    None
                };
                let mut js_args = Vec::with_capacity(args.len());
                for a in args {
                    let mut v = self.emit_expr(a, unwrapped)?;
                    if command == "showModal" {
                        if let Some(IdText::Constant(text)) = v.id_text.take().map(|p| *p) {
                            js_args.push(quote(&text));
                            continue;
                        }
                    }
                    js_args.push(v.js);
                }
                match crate::commands::lower(
                    self.plan,
                    command,
                    &js_args,
                    self.scope.command_site.as_ref(),
                ) {
                    Ok(js) => self.statements.push_str(&js),
                    Err(err) => self.record_stmt_error(err, dialog)?,
                }
            }
            CfgStmtKind::StoreSlot(slot_id, value)
                if self.plan.router.is_some_and(|r| r == *slot_id) =>
            {
                let v = self.emit_expr(value, unwrapped)?;
                if let Some(nav) = self.navigation.as_mut() {
                    nav.forwards = Some(
                        nav.forwards.is_none()
                            && v.forwards
                            && self.callback_depth == 0
                            && self.branch_depth == 0,
                    );
                }
                self.statements.push_str(&format!("nav={};", v.js));
            }
            CfgStmtKind::StoreSlot(slot_id, value) => {
                let slot = &self.plan.slots[slot_id.0 as usize];
                let mut v = self.emit_expr(value, unwrapped)?;
                if self.defer_writes {
                    self.materialize(format!("$s{pc}"), &mut v);
                }
                let v =
                    crate::list_maximum::write(self.plan, slot.ty, v.js, self.plan.str(slot.name));
                let v = if guarded(self.plan, None) {
                    self.plan.facts.expr_finite.set(true);
                    format!("finite({v},{})", quote(self.plan.str(slot.name)))
                } else {
                    v
                };
                if !self.transactional && !self.statements.is_empty() {
                    return self
                        .record_stmt_error("resource action has several writes".into(), None);
                }
                let store = match self.state(slot_id.0) {
                    Ok(idx) => match self.transactional {
                        _ if self.scope.instances && slot.owner.is_some() => {
                            format!("routeWrite({idx},k,{v});")
                        }
                        false => format!("s{idx}={v};"),
                        true => format!("write({idx},{v});"),
                    },
                    Err(err) => return self.record_stmt_error(err, None),
                };
                if self.defer_writes {
                    self.statements
                        .push_str(&format!("$stores.push(()=>{{{store}}});"));
                } else {
                    self.statements.push_str(&store);
                }
            }
            CfgStmtKind::If(cond, then_b) => {
                let test = self.emit_expr(cond, unwrapped)?;
                let saved = self.locals.clone();
                let prefix = self.statements.len();
                self.branch_depth += 1;
                let res = self.emit_block(then_b, unwrapped, false);
                self.branch_depth -= 1;
                res?;
                self.locals = saved;
                let yes_stmts = self.statements.split_off(prefix);
                self.statements
                    .push_str(&format!("if({}){{{yes_stmts}}}", test.js));
            }
            CfgStmtKind::IfElse(cond, then_b, else_b) => {
                let test = self.emit_expr(cond, unwrapped)?;
                let saved = self.locals.clone();
                let prefix = self.statements.len();
                self.branch_depth += 1;
                let r1 = self.emit_block(then_b, unwrapped, false);
                let yes_stmts = self.statements.split_off(prefix);
                self.locals = saved.clone();
                let r2 = self.emit_block(else_b, unwrapped, false);
                self.branch_depth -= 1;
                r1?;
                r2?;
                self.locals = saved;
                let no_stmts = self.statements.split_off(prefix);
                self.statements
                    .push_str(&format!("if({}){{{yes_stmts}}}else{{{no_stmts}}}", test.js));
            }
            CfgStmtKind::IfSome(scrutinee, kind, some_b, none_b) => {
                // Bug 6 fix: materialize non-simple `IfSome` scrutinees ONCE before `option_test`!
                let mut scrut = self.emit_expr(scrutinee, unwrapped)?;
                if !self.scope.alternatives && scrut.value.is_none() && !is_simple_js(&scrut.js) {
                    self.materialize(format!("$opt{pc}"), &mut scrut);
                }
                let test = self.option_test(&scrut);
                let saved = self.locals.clone();
                let prefix = self.statements.len();
                self.branch_depth += 1;
                let r1 = self.emit_some_arm(pc, *kind, scrut, some_b, unwrapped);
                let yes_stmts = self.statements.split_off(prefix);
                self.locals = saved.clone();
                let r2 = match none_b {
                    Some(nb) => self.emit_block(nb, unwrapped, false).map(|_| ()),
                    None => Ok(()),
                };
                self.branch_depth -= 1;
                r1?;
                r2?;
                self.locals = saved;
                let no_stmts = self.statements.split_off(prefix);
                if none_b.is_some() {
                    self.statements
                        .push_str(&format!("if({}){{{yes_stmts}}}else{{{no_stmts}}}", test.js));
                } else {
                    self.statements
                        .push_str(&format!("if({}){{{yes_stmts}}}", test.js));
                }
            }
        }
        Ok(())
    }

    fn emit_some_arm(
        &mut self,
        pc: usize,
        kind: IfSomeKind,
        scrut: Entry,
        some_b: &CfgBlock,
        outer_unwrapped: Option<&Entry>,
    ) -> Checked<Option<Entry>> {
        match kind {
            IfSomeKind::UnwrapBind { binding, slot } => {
                let inner = self.unwrap_entry(scrut);
                self.bind_entry(pc, binding, slot, inner);
                let mut res = self.emit_block(some_b, outer_unwrapped, false)?;
                self.drop_entry(res.as_mut())?;
                Ok(res)
            }
            IfSomeKind::UnwrapValue => {
                let inner = self.unwrap_entry(scrut);
                self.emit_block(some_b, Some(&inner), false)
            }
            IfSomeKind::Discard => self.emit_block(some_b, outer_unwrapped, false),
        }
    }

    fn merge_expr_branch(
        &mut self,
        pc: usize,
        test: Entry,
        mut yes: Entry,
        mut yes_stmts: String,
        mut no: Entry,
        mut no_stmts: String,
    ) -> Entry {
        let staged = self.ordered && (!yes_stmts.is_empty() || !no_stmts.is_empty());
        let pure = yes_stmts.is_empty() && no_stmts.is_empty();
        let condition = &test.js;
        let js = if staged {
            let name = format!("b{pc}");
            yes_stmts.push_str(&format!("var {name}={};", yes.js));
            yes.js = name.clone();
            no_stmts.push_str(&format!("var {name}={};", no.js));
            no.js = name.clone();
            name
        } else if pure {
            Condition::select(condition, test.condition_taken, &yes.js, &no.js)
        } else {
            format!(
                "(()=>{{if({condition}){{{yes_stmts}return {};}}else{{{no_stmts}return {};}}}})()",
                yes.js, no.js
            )
        };
        let mut result = entry(js, yes.scalar && no.scalar);
        if staged {
            result.option = yes.option || no.option;
            self.statements
                .push_str(&format!("if({condition}){{{yes_stmts}}}else{{{no_stmts}}}"));
        }
        result.carried = yes.carried && no.carried;
        result.forwards = yes.forwards && no.forwards;
        if pure {
            result = match (
                self.scope.finite_items || self.scope.dimension_strings,
                test.value.as_ref(),
            ) {
                (true, Some(Value::Bool(true))) => yes,
                (true, Some(Value::Bool(false))) => no,
                _ => {
                    let choice = match test.negates.clone() {
                        Some(positive) => (positive, no, yes),
                        None => (test.condition(), yes, no),
                    };
                    alternatives::choice(
                        result,
                        choice,
                        self.scope.credential_alternatives.is_some(),
                    )
                }
            };
        }
        result
    }

    #[inline(never)]
    fn emit_load_derive(&mut self, pc: usize, id: u32) -> Checked<Entry> {
        let mut value = if self.plan.facts.derive_cache.get()
            && !self.scope.alternatives
            && !capture_thunk(self.plan, &self.plan.derives[id as usize])
        {
            match crate::derive::call(self.plan, id, self.scope) {
                Ok(js) => Entry {
                    option: self.typed(Some(self.plan.derives[id as usize].ty)),
                    ..entry(js, false)
                },
                Err(err) => {
                    return self.record_expr_error(
                        err,
                        self.typed(Some(self.plan.derives[id as usize].ty)),
                    )
                }
            }
        } else {
            let d = &self.plan.derives[id as usize];
            let owner_scope = match self.scope.owner(self.plan, d.owner) {
                Ok(s) => s,
                Err(err) => return self.record_expr_error(err, false),
            };
            let res = lower_checked(
                self.plan,
                d.body,
                &owner_scope,
                self.errors.as_deref_mut(),
                self.traps,
                None,
            );
            let mut v = match res {
                Ok(v) => v,
                Err(err) => return self.record_expr_error(err, false),
            };
            if self.scope.dimension_strings && v.condition_key.is_none() {
                v.condition_key = Some(v.js.clone());
            }
            if !capture_thunk(self.plan, d) && guarded(self.plan, None) {
                let t = self.plan.type_(d.ty);
                let ty = t
                    .elem
                    .filter(|_| t.kind == TypeKind::Option)
                    .unwrap_or(d.ty);
                *self.traps |= self.plan.type_(ty).kind == TypeKind::Number;
                self.plan.facts.expr_finite.set(true);
                v.js = format!("finite({},{})", v.js, quote(self.plan.str(d.name)));
            }
            if self.plan.facts.development {
                v.js = format!("($work.derives[{id}]=($work.derives[{id}]||0)+1,{})", v.js);
            }
            v.option = self.typed(Some(d.ty));
            v
        };
        if self.ordered && crate::derive::read_may_refuse(self.plan, id) {
            self.materialize(format!("$v{pc}"), &mut value);
        }
        Ok(value)
    }

    #[inline(never)]
    fn emit_call(
        &mut self,
        pc: usize,
        func: Stdlib,
        args: &[CfgExpr],
        unwrapped: Option<&Entry>,
    ) -> Checked<Entry> {
        let mut eval_args = Vec::with_capacity(args.len());
        for a in args {
            eval_args.push(self.emit_expr(a, unwrapped)?);
        }
        let id = func as u32;
        let mut forwards = false;
        if let Some(nav) = self.navigation.as_mut() {
            if matches!(
                func,
                Stdlib::Go | Stdlib::Push | Stdlib::Replace | Stdlib::Open | Stdlib::Reset
            ) {
                if let Some(address) = eval_args.last() {
                    hint_values(address, nav.hints);
                    forwards = address.carried && matches!(func, Stdlib::Go | Stdlib::Push);
                }
            }
        }
        let known_alt = self
            .scope
            .credential_alternatives
            .is_some()
            .then(|| alternatives::call(self.plan, id, &eval_args))
            .flatten();
        let mut printed = match call(
            self.plan,
            &mut eval_args,
            id,
            self.traps,
            self.ordered,
            known_alt.as_ref(),
        ) {
            Ok(p) => Entry { forwards, ..p },
            Err(err) => return self.record_expr_error(err, optional_result(func)),
        };
        if self.ordered && super::call_can_refuse(func) && printed.value.is_none() {
            self.materialize(format!("$v{pc}"), &mut printed);
        }
        Ok(match known_alt {
            Some(known) => alternatives::attach(printed, known),
            None => printed,
        })
    }

    fn emit_expr(&mut self, expr: &CfgExpr, unwrapped: Option<&Entry>) -> Checked<Entry> {
        self.emit_expr_dispatch(expr, unwrapped, false)
    }

    fn emit_expr_dispatch(
        &mut self,
        expr: &CfgExpr,
        unwrapped: Option<&Entry>,
        top_level: bool,
    ) -> Checked<Entry> {
        let pc = expr.pc;
        match &expr.kind {
            CfgExprKind::LoadDerive(id) => self.emit_load_derive(pc, id.0),
            CfgExprKind::Record(_, fs) if !(fs.len() > 1 && self.scope.authored_data.live()) => {
                self.emit_seq_literal(pc, false, fs, unwrapped)
            }
            CfgExprKind::List(items) => self.emit_seq_literal(pc, true, items, unwrapped),
            CfgExprKind::Call(f, args)
                if !(self.scope.timer_clock && *f == Stdlib::PerformanceNow) =>
            {
                self.emit_call(pc, *f, args, unwrapped)
            }
            CfgExprKind::Let(..) => self.emit_let_chain(expr, unwrapped),
            CfgExprKind::IfElse(c, t, e) => self.emit_if_else(pc, c, t, e, unwrapped),
            CfgExprKind::IfSome(s, k, a, b) => self.emit_if_some(pc, s, *k, a, b, unwrapped),
            CfgExprKind::Callback(op, l, _, _, b) => self.emit_callback(pc, *op, l, b, unwrapped),
            _ => self.emit_expr_inner(expr, unwrapped, top_level),
        }
    }

    #[inline(never)]
    fn emit_let_chain(&mut self, expr: &CfgExpr, unwrapped: Option<&Entry>) -> Checked<Entry> {
        let mut cur = expr;
        let mut bound = 0usize;
        let mut res = loop {
            let CfgExprKind::Let(binding, slot, value, body) = &cur.kind else {
                unreachable!("emit_let_chain expects CfgExprKind::Let");
            };
            let v = self.emit_expr(value, unwrapped)?;
            self.bind_entry(cur.pc, *binding, *slot, v);
            bound += 1;
            if body.stmts.is_empty() {
                if let Some(tail) = &body.result {
                    if matches!(tail.kind, CfgExprKind::Let(..)) {
                        cur = tail;
                        continue;
                    }
                }
            }
            break self
                .emit_block(body, unwrapped, false)?
                .ok_or("resource expression result")?;
        };
        for _ in 0..bound {
            self.drop_entry(Some(&mut res))?;
        }
        Ok(res)
    }

    #[inline(never)]
    fn emit_if_else(
        &mut self,
        pc: usize,
        cond: &CfgExpr,
        then_b: &CfgBlock,
        else_b: &CfgBlock,
        unwrapped: Option<&Entry>,
    ) -> Checked<Entry> {
        let test = self.emit_expr(cond, unwrapped)?;
        let saved = self.locals.clone();
        let prefix = self.statements.len();
        self.branch_depth += 1;
        let r1 = self.emit_block(then_b, unwrapped, false);
        let yes_stmts = self.statements.split_off(prefix);
        self.locals = saved.clone();
        let r2 = self.emit_block(else_b, unwrapped, false);
        self.branch_depth -= 1;
        self.locals = saved;
        let no_stmts = self.statements.split_off(prefix);
        let yes = r1?.ok_or("resource branch result shape")?;
        let no = r2?.ok_or("resource branch result shape")?;
        Ok(self.merge_expr_branch(pc, test, yes, yes_stmts, no, no_stmts))
    }

    #[inline(never)]
    fn emit_if_some(
        &mut self,
        pc: usize,
        scrutinee: &CfgExpr,
        kind: exact_plan::cfg_fold::IfSomeKind,
        some_b: &CfgBlock,
        none_b: &CfgBlock,
        unwrapped: Option<&Entry>,
    ) -> Checked<Entry> {
        let mut scrut = self.emit_expr(scrutinee, unwrapped)?;
        if !self.scope.alternatives && scrut.value.is_none() && !is_simple_js(&scrut.js) {
            self.materialize(format!("$opt{pc}"), &mut scrut);
        }
        let test = self.option_test(&scrut);
        let saved = self.locals.clone();
        let prefix = self.statements.len();
        self.branch_depth += 1;
        let r1 = self.emit_some_arm(pc, kind, scrut, some_b, unwrapped);
        let yes_stmts = self.statements.split_off(prefix);
        self.locals = saved.clone();
        let r2 = self.emit_block(none_b, unwrapped, false);
        self.branch_depth -= 1;
        self.locals = saved;
        let no_stmts = self.statements.split_off(prefix);
        let yes = r1?.ok_or("resource branch result shape")?;
        let no = r2?.ok_or("resource branch result shape")?;
        Ok(self.merge_expr_branch(pc, test, yes, yes_stmts, no, no_stmts))
    }

    #[inline(never)]
    fn emit_callback(
        &mut self,
        pc: usize,
        op: Opcode,
        list_expr: &CfgExpr,
        body: &CfgBlock,
        unwrapped: Option<&Entry>,
    ) -> Checked<Entry> {
        let list = self.emit_expr(list_expr, unwrapped)?.js;
        let at = self.locals.len();
        self.locals.push(entry(format!("a{at}"), false));
        self.locals.push(entry(format!("a{}", at + 1), true));
        let start = self.statements.len();
        self.callback_depth += 1;
        let res = self.emit_block(body, unwrapped, false);
        self.callback_depth -= 1;
        self.locals.truncate(at);
        let body_val = res?.ok_or("callback result")?;
        let method = if op == Opcode::Filter {
            "filter"
        } else {
            "map"
        };
        let js = if self.statements.len() == start {
            format!("{list}.{method}((a{at},a{})=>{})", at + 1, body_val.js)
        } else {
            let effects = self.statements.split_off(start);
            let result = format!("callback{pc}");
            self.statements.push_str(&format!(
                "var {result}={list}.{method}((a{at},a{})=>{{{effects}return {};}});",
                at + 1,
                body_val.js
            ));
            result
        };
        Ok(entry(js, false))
    }

    #[inline(never)]
    fn emit_expr_inner(
        &mut self,
        expr: &CfgExpr,
        unwrapped: Option<&Entry>,
        top_level: bool,
    ) -> Checked<Entry> {
        let pc = expr.pc;
        match &expr.kind {
            CfgExprKind::Number(n) => {
                known(Value::Number(*n)).ok_or_else(|| "resource Number lowering".into())
            }
            CfgExprKind::Int(n) => {
                if *n < I53_MIN || *n > I53_MAX {
                    return self
                        .record_expr_error("integer literal out of i53 range".into(), false);
                }
                known(Value::Int(*n)).ok_or_else(|| "resource Int lowering".into())
            }
            CfgExprKind::LoadSessionSlot(slot) => Ok(entry(format!("sessionSlots[{slot}]"), false)),
            CfgExprKind::FloatToInt(mode, arg) => {
                let a = self.emit_expr(arg, unwrapped)?;
                Helper::FloatToInt.require(self.plan);
                *self.traps = true;
                let mut val = entry(format!("$f2i({},{mode})", a.js), true);
                if self.ordered {
                    self.materialize(format!("$v{pc}"), &mut val);
                }
                Ok(val)
            }
            CfgExprKind::Bool(b) => {
                known(Value::Bool(*b)).ok_or_else(|| "resource Bool lowering".into())
            }
            CfgExprKind::Str(id) => {
                let text = self.plan.str(*id);
                let mut value = self
                    .scope
                    .authored_data
                    .string_span(self.plan, id.0, expr.pc, expr.next_pc)
                    .ok_or_else(|| "resource Str lowering".to_string())?;
                if let Some(test) = self.scope.credential_alternatives {
                    value.credential.literal = test(text);
                }
                Ok(value)
            }
            CfgExprKind::Unit => Ok(entry("undefined".into(), true)),
            CfgExprKind::None => Ok(Entry {
                option: true,
                option_tag: Some(false),
                value: (self.scope.finite_items || self.scope.authored_data.enabled())
                    .then_some(Value::NONE),
                ..entry("null".into(), false)
            }),
            CfgExprKind::Some(arg) => {
                let value = self.emit_expr(arg, unwrapped)?;
                if value.option {
                    return self.record_expr_error(
                        "nested option needs a record around its inner option".into(),
                        true,
                    );
                }
                Ok(Entry {
                    option: true,
                    option_tag: Some(true),
                    value: (self.scope.finite_items
                        || self.scope.dimension_strings
                        || self.scope.authored_data.enabled())
                    .then(|| value.value.map(Value::some))
                    .flatten(),
                    ..value
                })
            }
            CfgExprKind::UnwrappedValue => unwrapped
                .cloned()
                .ok_or_else(|| "resource Unwrap lowering".into()),
            CfgExprKind::Unwrap(arg) => {
                let inner = self.emit_expr(arg, unwrapped)?;
                let mut value = self.unwrap_entry(inner);
                if self.ordered {
                    self.materialize(format!("$v{pc}"), &mut value);
                    self.statements.push_str(&format!(
                        "if({}===null)throw Error('UnwrapNone');",
                        value.js
                    ));
                }
                Ok(value)
            }
            CfgExprKind::LoadLocal(_, slot) => {
                let mut value = self
                    .locals
                    .get(*slot as usize)
                    .ok_or("resource local")?
                    .clone();
                if self.scope.root_background && !value.option {
                    if let Some(s) = value.slot.take() {
                        value.value = crate::option_color::payload(self.plan, s)?.map(Value::str);
                    }
                }
                Ok(value)
            }
            CfgExprKind::LoadSlot(id) if self.plan.router.is_some_and(|r| r == *id) => {
                Ok(entry("nav".into(), false))
            }
            CfgExprKind::LoadSlot(id) => {
                let id = id.0;
                if self.scope.dimension_strings && crate::bindings::fixed_slot(self.plan, id) {
                    let init = self.plan.slots[id as usize].init;
                    if let Some(v) =
                        super::constant(self.plan, init, &Scope::default()).and_then(known)
                    {
                        return Ok(v);
                    }
                }
                let option = self.typed(self.plan.slots.get(id as usize).map(|s| s.ty));
                let idx = match self.state(id) {
                    Ok(i) => i,
                    Err(e) => return self.record_expr_error(e, option),
                };
                let mut value = self.scope.slot(self.plan, id, idx);
                if self.scope.gesture
                    && crate::control::gesture_values::slots(self.plan)
                        .values()
                        .any(|slot| *slot == id)
                {
                    value = format!("(e._fields?.get({id})??{value})");
                }
                Ok(Entry {
                    option,
                    slot: option.then_some(id),
                    ..entry(value, false)
                })
            }
            CfgExprKind::LoadResource(id) => Ok(entry(format!("resources[{}].value", id.0), false)),
            CfgExprKind::LoadResourceCurrent(id) => Ok(Entry {
                option: true,
                ..entry(
                    format!(
                        "(resources[{}].current?resources[{}].value:null)",
                        id.0, id.0
                    ),
                    false,
                )
            }),
            CfgExprKind::ResourcePhase(id, kind) => {
                let i = id.0;
                let ungated = self.plan.resources[i as usize].gate.is_empty();
                let en = if ungated {
                    String::new()
                } else {
                    format!("!!resources[{i}].enabled&&")
                };
                let js = match *kind {
                    0 => {
                        if ungated {
                            "false".into()
                        } else {
                            format!("(!resources[{i}].enabled)")
                        }
                    }
                    1 => format!("({en}resources[{i}].pending&&!resources[{i}].current)"),
                    2 => format!("({en}resources[{i}].pending&&!!resources[{i}].current)"),
                    3 => format!("({en}!resources[{i}].pending&&!resources[{i}].failed&&!!resources[{i}].current)"),
                    4 => format!("({en}!resources[{i}].pending&&resources[{i}].failed&&!resources[{i}].current)"),
                    5 => format!("({en}!resources[{i}].pending&&resources[{i}].failed&&!!resources[{i}].current)"),
                    6 => format!("({en}resources[{i}].pending)"),
                    _ => format!("(!!resources[{i}].faulted)"),
                };
                Ok(entry(js, true))
            }
            CfgExprKind::ResourceStatus(op, id) => match op {
                Opcode::PendingResource => Ok(entry(format!("resources[{}].pending", id.0), true)),
                Opcode::FailedResource => Ok(entry(format!("resources[{}].failed", id.0), true)),
                Opcode::FailureResource => Ok(Entry {
                    failure: true,
                    option: true,
                    ..entry(format!("resources[{}].failure", id.0), false)
                }),
                Opcode::CurrentResource => {
                    Ok(entry(format!("!!resources[{}].current", id.0), true))
                }
                other => self.record_expr_error(format!("resource {other:?} lowering"), false),
            },
            CfgExprKind::MutationStatus(op, id) => match op {
                Opcode::PendingMutation => Ok(entry(format!("mutations[{}].pending", id.0), true)),
                Opcode::FailedMutation => {
                    Ok(entry(format!("(mutations[{}].failure!==null)", id.0), true))
                }
                Opcode::FailureMutation => Ok(entry(format!("mutations[{}].failure", id.0), false)),
                other => self.record_expr_error(format!("resource {other:?} lowering"), false),
            },
            CfgExprKind::MutationPhase(id, kind) => {
                let i = id.0;
                let js = match *kind {
                    0 => format!("(!mutations[{i}].pending&&!mutations[{i}].settled)"),
                    1 => format!("(!!mutations[{i}].pending)"),
                    2 => format!("(mutations[{i}].settled==='ok')"),
                    3 => format!("(mutations[{i}].settled==='failed')"),
                    4 => format!("(!!mutations[{i}].faulted)"),
                    _ => format!("(mutations[{i}].atCap?mutations[{i}].atCap():false)"),
                };
                Ok(entry(js, true))
            }
            CfgExprKind::MutationPhaseKeyed(id, kind, key_expr) => {
                let i = id.0;
                let k = self.emit_expr(key_expr, unwrapped)?;
                let method = match *kind {
                    0 => "kPending",
                    1 => "kOk",
                    _ => "kAtCap",
                };
                Ok(entry(
                    format!(
                        "(mutations[{i}].{method}?mutations[{i}].{method}({}):false)",
                        k.js
                    ),
                    true,
                ))
            }
            CfgExprKind::StringScalarCompare(kind, lhs, rhs) => {
                let a = self.emit_expr(lhs, unwrapped)?;
                let b = self.emit_expr(rhs, unwrapped)?;
                Helper::UnicodeCmp.require(self.plan);
                let cmp = match *kind {
                    0 => "<0",
                    1 => "<=0",
                    2 => ">0",
                    _ => ">=0",
                };
                Ok(entry(format!("($ucmp({},{ }){cmp})", a.js, b.js), true))
            }
            CfgExprKind::LoadItem(depth) => {
                let d = u64::from(*depth);
                self.scope.record_outer_item_read(self.plan, d);
                let js = match self.scope.item(d, self.joined) {
                    Some(js) => js,
                    None => {
                        return self.record_expr_error("resource LoadItem lowering".into(), false)
                    }
                };
                let item = entry(js, false);
                Ok(if self.scope.finite_items {
                    alternatives::item_alternatives(self.plan, self.scope, d, &item).unwrap_or(item)
                } else {
                    item
                })
            }
            CfgExprKind::LoadIndex(depth) if self.joined => Ok(entry(
                format!("indices[{}]", u32::from(*depth) + self.scope.shift),
                true,
            )),
            CfgExprKind::LoadIndex(depth) => match self
                .scope
                .frame(u64::from(*depth))
                .and_then(|f| f.1.clone())
            {
                Some(name) => Ok(entry(name, true)),
                None => self.record_expr_error("resource LoadIndex lowering".into(), false),
            },
            CfgExprKind::LoadParam(index) => {
                let id = u32::from(*index);
                Ok(Entry {
                    carried: self
                        .navigation
                        .as_ref()
                        .is_some_and(|nav| nav.carried == id),
                    id_text: self
                        .prove_id_text
                        .then(|| {
                            let arg = self.scope.command_args?.iter().nth(id as usize)?;
                            let proof = Plan::new(self.plan);
                            id_text(&proof, self.plan.arg(arg).expr, self.scope).map(Box::new)
                        })
                        .flatten(),
                    ..entry(format!("p{id}"), false)
                })
            }
            CfgExprKind::LoadBound(depth)
                if *depth == 0
                    && self.scope.frame(0).is_none()
                    && !self.plan.mutations.is_empty() =>
            {
                Ok(entry("v".into(), false))
            }
            CfgExprKind::LoadBound(depth) => {
                let d = u64::from(*depth);
                let id = u32::from(*depth);
                self.scope.record_outer_item_read(self.plan, d);
                let Some((name, _, failure, _)) = self.scope.frame(d).filter(|f| f.0.is_some())
                else {
                    return self.record_expr_error("resource LoadBound lowering".into(), false);
                };
                Ok(Entry {
                    failure: *failure,
                    ..entry(
                        if self.joined && (self.scope.flat || self.scope.shift > 0 || id > 0) {
                            format!("items[{}]", id + self.scope.shift)
                        } else {
                            name.clone().unwrap()
                        },
                        false,
                    )
                })
            }
            CfgExprKind::Field(base, index) => {
                if self.scope.authored_data.live() {
                    if let CfgExprKind::Record(_, rec_fields) = &base.kind {
                        if rec_fields.len() > 1 {
                            let mut eval_fields = Vec::with_capacity(rec_fields.len());
                            for f in rec_fields {
                                eval_fields.push(self.emit_expr(f, unwrapped)?);
                            }
                            return match super::dataset::project_record_field(
                                eval_fields,
                                *index as usize,
                            ) {
                                Ok(v) => Ok(v),
                                Err(err) => self.record_expr_error(err, false),
                            };
                        }
                    }
                }
                let record = self.emit_expr(base, unwrapped)?;
                let id = u32::from(*index);
                if record.failure && id != 0 && self.plan.mutations.is_empty() {
                    return self.record_expr_error(
                        "resource failure projection beyond code: its message is the host's text"
                            .into(),
                        false,
                    );
                }
                let printed = Entry {
                    projection: Some((record.js.clone(), id)),
                    ..entry(format!("{}[{id}]", record.js), false)
                };
                Ok(if self.scope.credential_alternatives.is_some() {
                    alternatives::attach(printed, alternatives::field(&record, id as usize))
                } else {
                    printed
                })
            }
            CfgExprKind::Record(_, _) => self.record_expr_error(
                "data attributes need a direct field read from a constructed record".into(),
                false,
            ),
            CfgExprKind::Unary(op, arg) => {
                let a = self.emit_expr(arg, unwrapped)?;
                match op {
                    Opcode::I53Neg => {
                        Helper::I53.require(self.plan);
                        *self.traps = true;
                        let mut val = entry(format!("$i53Neg({})", a.js), true);
                        if self.ordered {
                            self.materialize(format!("$v{pc}"), &mut val);
                        }
                        Ok(val)
                    }
                    Opcode::IntToFloat => Ok(entry(format!("(+{})", a.js), true)),
                    _ => {
                        let value = if self.scope.dimension_strings && *op == Opcode::Not {
                            match &a.negates {
                                Some(positive) => Entry {
                                    condition_key: positive.key.clone(),
                                    ..entry(positive.js.clone(), true)
                                },
                                None => Entry {
                                    negates: Some(a.condition()),
                                    ..entry(primitive(*op, &[a], true), true)
                                },
                            }
                        } else {
                            entry(primitive(*op, &[a], true), true)
                        };
                        Ok(value)
                    }
                }
            }
            CfgExprKind::Binary(op @ (Opcode::Eq | Opcode::Ne), lhs, rhs) => {
                let a = self.emit_expr(lhs, unwrapped)?;
                let b = self.emit_expr(rhs, unwrapped)?;
                let scalar = self.plan.mutations.is_empty() && (a.scalar || b.scalar);
                if !scalar {
                    Helper::Equal.require(self.plan);
                }
                let args = [a, b];
                Ok(Entry {
                    condition_key: self.scope.dimension_strings.then(|| {
                        let condition_args = args.each_ref().map(Entry::condition_identity);
                        primitive(*op, &condition_args, scalar)
                    }),
                    ..entry(primitive(*op, &args, scalar), true)
                })
            }
            CfgExprKind::Binary(op, lhs, rhs)
                if matches!(
                    op,
                    Opcode::I53Add
                        | Opcode::I53Sub
                        | Opcode::I53Mul
                        | Opcode::I53Div
                        | Opcode::I53Rem
                ) =>
            {
                let a = self.emit_expr(lhs, unwrapped)?;
                let b = self.emit_expr(rhs, unwrapped)?;
                Helper::I53.require(self.plan);
                *self.traps = true;
                let helper_fn = match op {
                    Opcode::I53Add => "$i53Add",
                    Opcode::I53Sub => "$i53Sub",
                    Opcode::I53Mul => "$i53Mul",
                    Opcode::I53Div => "$i53Div",
                    _ => "$i53Rem",
                };
                let mut val = entry(format!("{helper_fn}({},{})", a.js, b.js), true);
                if self.ordered {
                    self.materialize(format!("$v{pc}"), &mut val);
                }
                Ok(val)
            }
            CfgExprKind::Binary(op, lhs, rhs) => {
                let a = self.emit_expr(lhs, unwrapped)?;
                let b = self.emit_expr(rhs, unwrapped)?;
                let mut args = [a, b];
                let mut value = if self.scope.dimension_strings && *op == Opcode::Concat {
                    concat_dimension(&args[0], &args[1])
                        .unwrap_or_else(|| entry(primitive(*op, &args, true), true))
                } else {
                    let mut v = entry(primitive(*op, &args, true), true);
                    if self.prove_id_text && *op == Opcode::Concat {
                        let right = args[1].id_text();
                        v.id_text = Some(Box::new(IdText::concat(args[0].id_text(), right)));
                    }
                    v
                };
                if self.scope.credential_alternatives.is_some() && *op == Opcode::Concat {
                    value = alternatives::attach(value, alternatives::concat(&args[0], &args[1]));
                }
                if self.ordered && *op == Opcode::Concat {
                    Helper::CheckedConcat.require(self.plan);
                    *self.traps = true;
                    value.js = checked_concat(&args[0].js, &args[1].js);
                    self.materialize(format!("c{pc}"), &mut value);
                } else if self.ordered && matches!(op, Opcode::Div | Opcode::Rem) {
                    self.materialize(format!("$v{pc}"), &mut value);
                }
                Ok(value)
            }
            CfgExprKind::Call(..) => Ok(entry("$clockAt".into(), true)),
            CfgExprKind::WithTail(inner, tail) => {
                // Bug 2 fix: materialize `inner` BEFORE emitting effectful `tail` so `tail`
                // mutations (such as `StoreLocal` / `StoreSlot`) never invert read order!
                let mut v = self.emit_expr(inner, unwrapped)?;
                if tail.iter().any(stmt_mutates_or_effects)
                    && !self.scope.alternatives
                    && v.value.is_none()
                {
                    self.materialize(format!("$t{pc}"), &mut v);
                }
                for s in tail {
                    self.emit_stmt(s, unwrapped)?;
                }
                Ok(v)
            }
            CfgExprKind::LoadEnv(key) => Ok(entry(
                format!(
                    "(typeof $env==='object'&&$env?($env[{}]??null):null)",
                    *key as u8
                ),
                false,
            )),
            CfgExprKind::CollectionStatus(packed) => Ok(entry(
                format!("(typeof $colStatus==='function'?$colStatus({packed}):false)"),
                true,
            )),
            CfgExprKind::CollectionWrite(site, payload) => {
                let v = self.emit_expr(payload, unwrapped)?;
                *self.traps = true;
                let mut res = entry(format!("$colWrite({site},{})", v.js), false);
                if self.ordered {
                    self.materialize(format!("$cw{pc}"), &mut res);
                }
                Ok(res)
            }
            CfgExprKind::NativeProps(pairs) => {
                let mut flat = Vec::with_capacity(pairs.len() * 2);
                for (k, v) in pairs {
                    flat.push(self.emit_expr(k, unwrapped)?);
                    flat.push(self.emit_expr(v, unwrapped)?);
                }
                if top_level && self.scope.authored_data.enabled() {
                    self.scope
                        .authored_data
                        .lower_group_entries(self.plan, flat, pc)
                        .or_else(|err| self.record_expr_error(err, false))
                } else {
                    self.record_expr_error("resource NativeProps lowering".into(), false)
                }
            }
            _ => unreachable!("handled in emit_expr_dispatch"),
        }
    }

    fn emit_seq_literal(
        &mut self,
        pc: usize,
        is_list: bool,
        exprs: &[CfgExpr],
        unwrapped: Option<&Entry>,
    ) -> Checked<Entry> {
        let mut values = Vec::with_capacity(exprs.len());
        for e in exprs {
            values.push(self.emit_expr(e, unwrapped)?);
        }
        let items: Vec<_> = values.iter().map(|v| v.js.as_str()).collect();
        let mut list = entry(format!("[{}]", items.join(",")), false);
        if self.ordered
            && is_list
            && values.len() > 1
            && (self.join_lists || values.iter().any(|item| item.value.is_none()))
        {
            printer::check_list(self.plan, &mut list);
            self.materialize(format!("$v{pc}"), &mut list);
        }
        if self.scope.credential_alternatives.is_some() || self.scope.finite_items && is_list {
            list.value = values
                .into_iter()
                .map(|v| v.value)
                .collect::<Option<Vec<_>>>()
                .map(if is_list { Value::list } else { Value::record });
        }
        Ok(list)
    }
}

pub(super) fn lower_cfg_body(
    plan: &Plan,
    body: &CfgBody,
    code: Code,
    scope: &Scope,
    errors: Option<&mut Vec<CollectedError>>,
    traps: &mut bool,
    navigation: Option<&mut Navigation<'_>>,
) -> Checked<Entry> {
    let mut flags = CfgFlags {
        pure_noop_action: true,
        has_mutable_locals: body.local_uses.iter().any(|u| u.writes > 0),
        ..CfgFlags::default()
    };
    scan_block(plan, &body.block, &mut flags);
    let transactional = scope.turns || transactional(plan);
    let action = plan.actions.iter().any(|a| a.body == code);
    let ordered =
        (transactional && !scope.alternatives && (scope.ordered || action) && flags.has_ordered)
            || (flags.has_mutable_locals && !scope.alternatives);
    let join_lists = ordered && flags.has_join;
    let defer_writes =
        ordered && action && guarded(plan, None) && flags.has_numeric_store && flags.has_refusable;
    let prove_id_text = scope.prove_id_text || flags.has_show_modal;

    let mut emitter = Emitter {
        plan,
        scope,
        local_uses: &body.local_uses,
        reached: slots(plan),
        joined: crate::routes::joined(plan),
        transactional,
        ordered,
        has_mutable_locals: flags.has_mutable_locals,
        join_lists,
        defer_writes,
        prove_id_text,
        traps,
        errors,
        show_modal_count: 0,
        navigation,
        locals: Vec::new(),
        statements: String::new(),
        branch_depth: 0,
        callback_depth: 0,
    };
    let result = emitter.emit_block(&body.block, None, true)?;
    match (emitter.statements.is_empty(), result) {
        (true, None) if action && flags.pure_noop_action => Ok(entry(String::new(), false)),
        (true, Some(val)) => Ok(val),
        (false, None) if defer_writes => Ok(entry(
            format!(
                "const $stores=[];{}for(const $store of $stores)$store();",
                emitter.statements
            ),
            false,
        )),
        (false, None) => Ok(entry(emitter.statements, false)),
        (false, Some(mut val)) => {
            val.js = format!("(()=>{{{}return {};}})()", emitter.statements, val.js);
            Ok(val)
        }
        (true, None) => Err("resource expression result".into()),
    }
}
