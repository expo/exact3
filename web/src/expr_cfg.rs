//! Structured Web JS expression and action lowering over `exact_plan::cfg_fold`
//! (`LLP 1228.001` D3.3).
//!
//! Replaces the ad-hoc flat CFG decompiler (`choices`/`joins`/`callbacks`) and
//! quadratic `reused()` scan for all SCNF-valid bodies, while supporting Format-7
//! `StoreLocal(u16)` and `AbortTurn` directly.

use super::{
    alternatives, call, capture_thunk, checked_concat, concat_dimension, entry, hint_values,
    id_text, known, lower_checked, primitive, printer, Checked, Condition, Entry, Helper,
    Navigation, Scope,
};
use crate::plan::Plan;
use crate::projection::props::idref::IdText;
use crate::resource::{guarded, quote, slots, transactional};
use exact_plan::cfg_fold::{
    CfgBlock, CfgBody, CfgExpr, CfgExprKind, CfgStmt, CfgStmtKind, IfSomeKind, LocalUse,
};
use exact_plan::{Code, Opcode, Stdlib, TypeKind, TypesId, Value};

#[derive(Default)]
struct CfgFlags {
    has_ordered: bool,
    has_join: bool,
    has_numeric_store: bool,
    has_refusable: bool,
    has_show_modal: bool,
    pure_noop_action: bool,
}

fn scan_block(plan: &Plan, block: &CfgBlock, f: &mut CfgFlags) {
    if block.aborted {
        f.pure_noop_action = false;
    }
    for stmt in &block.stmts {
        scan_stmt(plan, stmt, f);
    }
    if let Some(expr) = &block.result {
        scan_expr(plan, expr, f);
    }
}

fn scan_stmt(plan: &Plan, stmt: &CfgStmt, f: &mut CfgFlags) {
    match &stmt.kind {
        CfgStmtKind::BindLocal(_, _, v) | CfgStmtKind::Pop(v) => scan_expr(plan, v, f),
        CfgStmtKind::DropLocal(_) => {}
        CfgStmtKind::StoreLocal(_, _, v) => {
            f.pure_noop_action = false;
            scan_expr(plan, v, f);
        }
        CfgStmtKind::StoreSlot(id, v) => {
            f.pure_noop_action = false;
            if crate::active::numeric(plan, plan.slots[id.0 as usize].ty) {
                f.has_numeric_store = true;
            }
            scan_expr(plan, v, f);
        }
        CfgStmtKind::Send(_, _, args) => {
            f.pure_noop_action = false;
            args.iter().for_each(|a| scan_expr(plan, a, f));
        }
        CfgStmtKind::Command(name, args) => {
            f.pure_noop_action = false;
            if plan.str(*name) == "showModal" {
                f.has_show_modal = true;
            }
            args.iter().for_each(|a| scan_expr(plan, a, f));
        }
        CfgStmtKind::StoreSessionSlot(_, v) => {
            f.pure_noop_action = false;
            scan_expr(plan, v, f);
        }
        CfgStmtKind::Emit(_, args) => {
            f.pure_noop_action = false;
            args.iter().for_each(|a| scan_expr(plan, a, f));
        }
        CfgStmtKind::Refresh(_) => f.pure_noop_action = false,
        CfgStmtKind::If(c, t) => {
            f.pure_noop_action = false;
            scan_expr(plan, c, f);
            scan_block(plan, t, f);
        }
        CfgStmtKind::IfElse(c, t, e) => {
            f.pure_noop_action = false;
            scan_expr(plan, c, f);
            scan_block(plan, t, f);
            scan_block(plan, e, f);
        }
        CfgStmtKind::IfSome(s, _, sb, nb) => {
            f.pure_noop_action = false;
            f.has_ordered = true;
            f.has_refusable = true;
            scan_expr(plan, s, f);
            scan_block(plan, sb, f);
            if let Some(nb) = nb {
                scan_block(plan, nb, f);
            }
        }
    }
}

fn scan_expr(plan: &Plan, expr: &CfgExpr, f: &mut CfgFlags) {
    match &expr.kind {
        CfgExprKind::Number(_)
        | CfgExprKind::Int(_)
        | CfgExprKind::Bool(_)
        | CfgExprKind::Str(_)
        | CfgExprKind::Unit
        | CfgExprKind::LoadLocal(..) => {}
        CfgExprKind::None
        | CfgExprKind::LoadSlot(_)
        | CfgExprKind::LoadSessionSlot(_)
        | CfgExprKind::LoadResource(_)
        | CfgExprKind::LoadParam(_)
        | CfgExprKind::LoadItem(_)
        | CfgExprKind::LoadIndex(_)
        | CfgExprKind::LoadBound(_)
        | CfgExprKind::ResourceStatus(..)
        | CfgExprKind::MutationStatus(..)
        | CfgExprKind::CollectionStatus(_)
        | CfgExprKind::LoadEnv(_)
        | CfgExprKind::UnwrappedValue => f.pure_noop_action = false,
        CfgExprKind::LoadDerive(id) => {
            f.pure_noop_action = false;
            if crate::derive::read_may_refuse(plan, id.0) {
                f.has_ordered = true;
                f.has_refusable = true;
            }
        }
        CfgExprKind::CollectionWrite(_, a) | CfgExprKind::Some(a) | CfgExprKind::Field(a, _) => {
            f.pure_noop_action = false;
            scan_expr(plan, a, f);
        }
        CfgExprKind::Unwrap(a) => {
            f.pure_noop_action = false;
            f.has_ordered = true;
            f.has_refusable = true;
            scan_expr(plan, a, f);
        }
        CfgExprKind::Unary(_, a) | CfgExprKind::FloatToInt(_, a) => {
            f.pure_noop_action = false;
            scan_expr(plan, a, f);
        }
        CfgExprKind::Binary(op, l, r) => {
            f.pure_noop_action = false;
            if matches!(op, Opcode::Div | Opcode::Rem) {
                f.has_ordered = true;
            } else if *op == Opcode::Concat {
                f.has_ordered = true;
                f.has_refusable = true;
            }
            scan_expr(plan, l, f);
            scan_expr(plan, r, f);
        }
        CfgExprKind::Record(_, items) => {
            f.pure_noop_action = false;
            items.iter().for_each(|it| scan_expr(plan, it, f));
        }
        CfgExprKind::List(items) => {
            f.pure_noop_action = false;
            if items.len() > 1 {
                f.has_ordered = true;
                f.has_refusable = true;
            }
            items.iter().for_each(|it| scan_expr(plan, it, f));
        }
        CfgExprKind::NativeProps(pairs) => {
            f.pure_noop_action = false;
            for (k, v) in pairs {
                scan_expr(plan, k, f);
                scan_expr(plan, v, f);
            }
        }
        CfgExprKind::Call(func, args) => {
            f.pure_noop_action = false;
            if *func == Stdlib::Join {
                f.has_join = true;
            }
            if super::call_can_refuse(*func) {
                f.has_ordered = true;
                f.has_refusable = true;
            }
            args.iter().for_each(|a| scan_expr(plan, a, f));
        }
        CfgExprKind::IfElse(c, t, e) => {
            f.pure_noop_action = false;
            scan_expr(plan, c, f);
            scan_block(plan, t, f);
            scan_block(plan, e, f);
        }
        CfgExprKind::IfSome(s, _, sb, nb) => {
            f.pure_noop_action = false;
            f.has_ordered = true;
            f.has_refusable = true;
            scan_expr(plan, s, f);
            scan_block(plan, sb, f);
            scan_block(plan, nb, f);
        }
        CfgExprKind::Let(_, _, v, b) => {
            scan_expr(plan, v, f);
            scan_block(plan, b, f);
        }
        CfgExprKind::Callback(_, list, _, _, b) => {
            f.pure_noop_action = false;
            scan_expr(plan, list, f);
            scan_block(plan, b, f);
        }
        CfgExprKind::WithTail(v, tail) => {
            scan_expr(plan, v, f);
            tail.iter().for_each(|s| scan_stmt(plan, s, f));
        }
    }
}

struct Emitter<'a, 'p, 'n> {
    plan: &'a Plan<'p>,
    scope: &'a Scope,
    local_uses: &'a [LocalUse],
    reached: &'a [u32],
    joined: bool,
    transactional: bool,
    ordered: bool,
    join_lists: bool,
    defer_writes: bool,
    prove_id_text: bool,
    traps: &'a mut bool,
    navigation: Option<&'a mut Navigation<'n>>,
    locals: Vec<Entry>,
    statements: String,
    branch_depth: usize,
    callback_depth: usize,
}

impl Emitter<'_, '_, '_> {
    fn state(&self, id: u32) -> Checked<usize> {
        self.reached
            .binary_search(&id)
            .map_err(|_| "unreached state".into())
    }

    fn typed(&self, ty: Option<TypesId>) -> bool {
        ty.is_some_and(|t| self.plan.type_(t).kind == TypeKind::Option)
    }

    fn materialize(&mut self, name: String, value: &mut Entry) {
        self.statements
            .push_str(&format!("var {name}={};", value.js));
        value.js = name;
    }

    fn bind_entry(&mut self, pc: usize, binding: u32, slot: u16, mut value: Entry) {
        let u = self.local_uses[binding as usize];
        if u.writes > 0 {
            let name = format!("l{slot}");
            self.statements
                .push_str(&format!("let {name}={};", value.js));
            value.js = name;
            value.value = None;
            value.binding = None;
            self.locals.push(value);
            return;
        }
        let simple = value
            .js
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_.[]".contains(c));
        let is_reused = u.reads > 1 || u.in_callback;
        if !self.scope.alternatives && value.value.is_none() && !simple && is_reused {
            if self.ordered {
                self.materialize(format!("l{pc}"), &mut value);
            } else {
                let name = format!("l{slot}");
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
                body.js = format!("(({})=>{})({argument})", local.js, body.js);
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
    ) -> Checked<Option<Entry>> {
        for stmt in &block.stmts {
            self.emit_stmt(stmt, unwrapped)?;
        }
        let result = match &block.result {
            Some(expr) => Some(self.emit_expr(expr, unwrapped)?),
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
            CfgStmtKind::StoreLocal(_, slot, value) => {
                let v = self.emit_expr(value, unwrapped)?;
                self.statements.push_str(&format!("l{slot}={};", v.js));
            }
            CfgStmtKind::StoreSessionSlot(..) => {
                return Err("resource StoreSessionSlot lowering".into());
            }
            CfgStmtKind::Emit(..) => {
                return Err("resource Emit lowering".into());
            }
            CfgStmtKind::Pop(value) => {
                let _ = self.emit_expr(value, unwrapped)?;
            }
            CfgStmtKind::Refresh(r) => {
                let id = r.0;
                let effect = match (
                    self.transactional,
                    self.scope.guarded_resource
                        || guarded(self.plan, None)
                        || crate::mutation::can_cycle_gates(self.plan),
                ) {
                    (true, _) => format!("forced.add({id});"),
                    _ if !self.statements.is_empty() => {
                        return Err("resource action has several effects".into());
                    }
                    (false, true) => format!("refresh({id},true);"),
                    (false, false) => format!("ask({id},true);"),
                };
                self.statements.push_str(&effect);
            }
            CfgStmtKind::Send(mutation, source, args) => {
                let mut js_args = Vec::with_capacity(args.len());
                for a in args {
                    js_args.push(self.emit_expr(a, unwrapped)?.js);
                }
                let name = self.plan.str(*source);
                let src = self
                    .plan
                    .fetches
                    .iter()
                    .position(|f| {
                        self.plan.str(self.plan.sources[f.source.0 as usize].name) == name
                    })
                    .ok_or("mutation needs a declared source")?;
                self.statements.push_str(&format!(
                    "send({},{src},[{}]);",
                    mutation.0,
                    js_args.join(",")
                ));
            }
            CfgStmtKind::Command(name, args) => {
                let command = self.plan.str(*name);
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
                self.statements.push_str(&crate::commands::lower(
                    self.plan,
                    command,
                    &js_args,
                    self.scope.command_site.as_ref(),
                )?);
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
                    return Err("resource action has several writes".into());
                }
                let store = match self.transactional {
                    _ if self.scope.instances && slot.owner.is_some() => {
                        format!("routeWrite({},k,{v});", self.state(slot_id.0)?)
                    }
                    false => format!("s{}={v};", self.state(slot_id.0)?),
                    true => format!("write({},{v});", self.state(slot_id.0)?),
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
                let res = self.emit_block(then_b, unwrapped);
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
                let r1 = self.emit_block(then_b, unwrapped);
                let yes_stmts = self.statements.split_off(prefix);
                self.locals = saved.clone();
                let r2 = self.emit_block(else_b, unwrapped);
                self.branch_depth -= 1;
                r1?;
                r2?;
                self.locals = saved;
                let no_stmts = self.statements.split_off(prefix);
                self.statements
                    .push_str(&format!("if({}){{{yes_stmts}}}else{{{no_stmts}}}", test.js));
            }
            CfgStmtKind::IfSome(scrutinee, kind, some_b, none_b) => {
                let scrut = self.emit_expr(scrutinee, unwrapped)?;
                let test = self.option_test(&scrut);
                let saved = self.locals.clone();
                let prefix = self.statements.len();
                self.branch_depth += 1;
                let r1 = self.emit_some_arm(pc, *kind, scrut, some_b, unwrapped);
                let yes_stmts = self.statements.split_off(prefix);
                self.locals = saved.clone();
                let r2 = match none_b {
                    Some(nb) => self.emit_block(nb, unwrapped).map(|_| ()),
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
                let mut res = self.emit_block(some_b, outer_unwrapped)?;
                self.drop_entry(res.as_mut())?;
                Ok(res)
            }
            IfSomeKind::UnwrapValue => {
                let inner = self.unwrap_entry(scrut);
                self.emit_block(some_b, Some(&inner))
            }
            IfSomeKind::Discard => self.emit_block(some_b, outer_unwrapped),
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

    fn emit_expr(&mut self, expr: &CfgExpr, unwrapped: Option<&Entry>) -> Checked<Entry> {
        let pc = expr.pc;
        match &expr.kind {
            CfgExprKind::Number(n) => {
                known(Value::Number(*n)).ok_or_else(|| "resource Number lowering".into())
            }
            CfgExprKind::Int(_) => Err("resource Int lowering".into()),
            CfgExprKind::LoadSessionSlot(_) => Err("resource LoadSessionSlot lowering".into()),
            CfgExprKind::FloatToInt(_, _) => Err("resource FloatToInt lowering".into()),
            CfgExprKind::Bool(b) => {
                known(Value::Bool(*b)).ok_or_else(|| "resource Bool lowering".into())
            }
            CfgExprKind::Str(id) => {
                let text = self.plan.str(*id);
                let mut value =
                    known(Value::str(text)).ok_or_else(|| "resource Str lowering".to_string())?;
                if let Some(test) = self.scope.credential_alternatives {
                    value.credential.literal = test(text);
                }
                Ok(value)
            }
            CfgExprKind::Unit => Ok(entry("undefined".into(), true)),
            CfgExprKind::None => Ok(Entry {
                option: true,
                option_tag: Some(false),
                value: self.scope.finite_items.then_some(Value::NONE),
                ..entry("null".into(), false)
            }),
            CfgExprKind::Some(arg) => {
                let value = self.emit_expr(arg, unwrapped)?;
                if value.option {
                    return Err("nested option needs a record around its inner option".into());
                }
                Ok(Entry {
                    option: true,
                    option_tag: Some(true),
                    value: (self.scope.finite_items || self.scope.dimension_strings)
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
                let mut value = self.scope.slot(self.plan, id, self.state(id)?);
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
            CfgExprKind::LoadDerive(id) => {
                let id = id.0;
                let mut value = if self.plan.facts.derive_cache.get()
                    && !self.scope.alternatives
                    && !capture_thunk(self.plan, &self.plan.derives[id as usize])
                {
                    Entry {
                        option: self.typed(Some(self.plan.derives[id as usize].ty)),
                        ..entry(crate::derive::call(self.plan, id, self.scope)?, false)
                    }
                } else {
                    let d = &self.plan.derives[id as usize];
                    let mut v = lower_checked(
                        self.plan,
                        d.body,
                        &self.scope.owner(self.plan, d.owner)?,
                        None,
                        self.traps,
                        None,
                    )?;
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
            CfgExprKind::LoadResource(id) => Ok(entry(format!("resources[{}].value", id.0), false)),
            CfgExprKind::ResourceStatus(op, id) => match op {
                Opcode::PendingResource => Ok(entry(format!("resources[{}].pending", id.0), true)),
                Opcode::FailedResource => Ok(entry(format!("resources[{}].failed", id.0), true)),
                Opcode::FailureResource => Ok(Entry {
                    failure: true,
                    option: true,
                    ..entry(format!("resources[{}].failure", id.0), false)
                }),
                other => Err(format!("resource {other:?} lowering")),
            },
            CfgExprKind::MutationStatus(op, id) => match op {
                Opcode::PendingMutation => Ok(entry(format!("mutations[{}].pending", id.0), true)),
                Opcode::FailedMutation => {
                    Ok(entry(format!("(mutations[{}].failure!==null)", id.0), true))
                }
                Opcode::FailureMutation => Ok(entry(format!("mutations[{}].failure", id.0), false)),
                other => Err(format!("resource {other:?} lowering")),
            },
            CfgExprKind::LoadItem(depth) => {
                let d = u64::from(*depth);
                self.scope.record_outer_item_read(self.plan, d);
                let js = self
                    .scope
                    .item(d, self.joined)
                    .ok_or_else(|| "resource LoadItem lowering".to_string())?;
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
            CfgExprKind::LoadIndex(depth) => Ok(entry(
                self.scope
                    .frame(u64::from(*depth))
                    .and_then(|f| f.1.clone())
                    .ok_or_else(|| "resource LoadIndex lowering".to_string())?,
                true,
            )),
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
                let (name, _, failure, _) = self
                    .scope
                    .frame(d)
                    .filter(|f| f.0.is_some())
                    .ok_or_else(|| "resource LoadBound lowering".to_string())?;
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
                let record = self.emit_expr(base, unwrapped)?;
                let id = u32::from(*index);
                if record.failure && id != 0 && self.plan.mutations.is_empty() {
                    return Err(
                        "resource failure projection beyond code: its message is the host's text"
                            .into(),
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
            CfgExprKind::Record(_, fields) => self.emit_seq_literal(pc, false, fields, unwrapped),
            CfgExprKind::List(items) => self.emit_seq_literal(pc, true, items, unwrapped),
            CfgExprKind::Unary(op, arg) => {
                let a = self.emit_expr(arg, unwrapped)?;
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
            CfgExprKind::Call(func, _)
                if self.scope.timer_clock && *func == Stdlib::PerformanceNow =>
            {
                Ok(entry("$clockAt".into(), true))
            }
            CfgExprKind::Call(func, args) => {
                let mut eval_args = Vec::with_capacity(args.len());
                for a in args {
                    eval_args.push(self.emit_expr(a, unwrapped)?);
                }
                let id = *func as u32;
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
                let mut printed = Entry {
                    forwards,
                    ..call(
                        self.plan,
                        &mut eval_args,
                        id,
                        self.traps,
                        self.ordered,
                        known_alt.as_ref(),
                    )?
                };
                if self.ordered && super::call_can_refuse(*func) && printed.value.is_none() {
                    self.materialize(format!("$v{pc}"), &mut printed);
                }
                Ok(match known_alt {
                    Some(known) => alternatives::attach(printed, known),
                    None => printed,
                })
            }
            CfgExprKind::Let(binding, slot, value, body) => {
                let v = self.emit_expr(value, unwrapped)?;
                self.bind_entry(pc, *binding, *slot, v);
                let mut res = self
                    .emit_block(body, unwrapped)?
                    .ok_or("resource expression result")?;
                self.drop_entry(Some(&mut res))?;
                Ok(res)
            }
            CfgExprKind::IfElse(cond, then_b, else_b) => {
                let test = self.emit_expr(cond, unwrapped)?;
                let saved = self.locals.clone();
                let prefix = self.statements.len();
                self.branch_depth += 1;
                let r1 = self.emit_block(then_b, unwrapped);
                let yes_stmts = self.statements.split_off(prefix);
                self.locals = saved.clone();
                let r2 = self.emit_block(else_b, unwrapped);
                self.branch_depth -= 1;
                self.locals = saved;
                let no_stmts = self.statements.split_off(prefix);
                let yes = r1?.ok_or("resource branch result shape")?;
                let no = r2?.ok_or("resource branch result shape")?;
                Ok(self.merge_expr_branch(pc, test, yes, yes_stmts, no, no_stmts))
            }
            CfgExprKind::IfSome(scrutinee, kind, some_b, none_b) => {
                let scrut = self.emit_expr(scrutinee, unwrapped)?;
                let test = self.option_test(&scrut);
                let saved = self.locals.clone();
                let prefix = self.statements.len();
                self.branch_depth += 1;
                let r1 = self.emit_some_arm(pc, *kind, scrut, some_b, unwrapped);
                let yes_stmts = self.statements.split_off(prefix);
                self.locals = saved.clone();
                let r2 = self.emit_block(none_b, unwrapped);
                self.branch_depth -= 1;
                self.locals = saved;
                let no_stmts = self.statements.split_off(prefix);
                let yes = r1?.ok_or("resource branch result shape")?;
                let no = r2?.ok_or("resource branch result shape")?;
                Ok(self.merge_expr_branch(pc, test, yes, yes_stmts, no, no_stmts))
            }
            CfgExprKind::Callback(op, list_expr, _, _, body) => {
                let list = self.emit_expr(list_expr, unwrapped)?.js;
                let at = self.locals.len();
                self.locals.push(entry(format!("a{at}"), false));
                self.locals.push(entry(format!("a{}", at + 1), true));
                let start = self.statements.len();
                self.callback_depth += 1;
                let res = self.emit_block(body, unwrapped);
                self.callback_depth -= 1;
                self.locals.truncate(at);
                let body_val = res?.ok_or("callback result")?;
                let method = if *op == Opcode::Filter {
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
            CfgExprKind::WithTail(inner, tail) => {
                let v = self.emit_expr(inner, unwrapped)?;
                for s in tail {
                    self.emit_stmt(s, unwrapped)?;
                }
                Ok(v)
            }
            CfgExprKind::CollectionStatus(_) => Err("resource CollectionStatus lowering".into()),
            CfgExprKind::LoadEnv(_) => Err("LoadEnv lowering".into()),
            CfgExprKind::CollectionWrite(..) => Err("resource CollectionWrite lowering".into()),
            CfgExprKind::NativeProps(_) => Err("resource NativeProps lowering".into()),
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
    traps: &mut bool,
    navigation: Option<&mut Navigation<'_>>,
) -> Checked<Entry> {
    let mut flags = CfgFlags {
        pure_noop_action: true,
        ..CfgFlags::default()
    };
    scan_block(plan, &body.block, &mut flags);
    let transactional = scope.turns || transactional(plan);
    let action = plan.actions.iter().any(|a| a.body == code);
    let ordered =
        transactional && !scope.alternatives && (scope.ordered || action) && flags.has_ordered;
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
        join_lists,
        defer_writes,
        prove_id_text,
        traps,
        navigation,
        locals: Vec::new(),
        statements: String::new(),
        branch_depth: 0,
        callback_depth: 0,
    };
    let result = emitter.emit_block(&body.block, None)?;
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
        (false, Some(mut val)) if ordered => {
            val.js = format!("(()=>{{{}return {};}})()", emitter.statements, val.js);
            Ok(val)
        }
        _ => Err("resource expression result".into()),
    }
}
