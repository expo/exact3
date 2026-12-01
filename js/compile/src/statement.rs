use super::*;
mod iterator;
mod literals;
use iterator::ForOfStep;
pub(super) use literals::LoopLiteral;
impl<'a> Compiler<'a> {
    pub(super) fn bind(&mut self, p: &'a Pattern, v: Reg) -> Result<()> {
        match &p.kind {
            PatternKind::Id(id) => {
                // A binding's own pattern declares it: its value is computed
                // into its register and it is initialised from here on.
                let local = self.frame().locals.get(id).copied();
                let symbol = &self.m.symbols[*id];
                match local {
                    Some(r) if !self.in_cell(*id) && !symbol.global => self.into(v, r),
                    _ => self.write(*id, v),
                }
                self.prove(*id)
            }
            PatternKind::Object(fields, rest) => {
                self.bind_properties(fields, rest.as_deref(), v)?
            }
            PatternKind::Array(items, rest) => self.bind_iterator(items, rest.as_deref(), v)?,
            PatternKind::Default(pattern, initializer) => {
                let value = self.default_value(v, initializer)?;
                self.bind(pattern, value)?;
            }
            PatternKind::Reference(reference) => self.assign_existing(reference, v)?,
        }
        Ok(())
    }
    fn bind_properties(
        &mut self,
        fields: &'a [(Key, Pattern)],
        rest: Option<&'a Pattern>,
        source: Reg,
    ) -> Result<()> {
        self.call_core(b"\0requireCoercible", &[source]);
        let excluded = rest.map(|_| self.value(Op::NewArray, &[]));
        for (key, pattern) in fields {
            let key = self.property_name(key)?;
            let place = self.prepared_reference(pattern)?;
            let value = self.value(Op::GetElem, &[source, key]);
            if let Some(excluded) = excluded {
                self.emit(Op::ArrayPush, &[excluded, key]);
            }
            self.bind_prepared(pattern, place, value)?;
        }
        if let (Some(pattern), Some(excluded)) = (rest, excluded) {
            let place = self.prepared_reference(pattern)?;
            let value = self.call_core(b"\0objectRest", &[source, excluded]);
            self.bind_prepared(pattern, place, value)?;
        }
        Ok(())
    }

    fn default_value(&mut self, value: Reg, initializer: &'a Expr) -> Result<Reg> {
        let undef = self.value(Op::LoadUndef, &[]);
        let missing = self.value(Op::StrictEq, &[value, undef]);
        let out = self.value(Op::Move, &[value]);
        let skip = self.jump(Op::JumpIfFalse, &[missing]);
        let initializer = self.expr(initializer)?;
        self.emit(Op::Move, &[out, initializer]);
        self.here(skip);
        Ok(out)
    }

    pub(super) fn prepared_reference(
        &mut self,
        pattern: &'a Pattern,
    ) -> Result<Option<expression::Place>> {
        let part = match &pattern.kind {
            PatternKind::Default(part, _) => part,
            _ => pattern,
        };
        match &part.kind {
            PatternKind::Reference(reference) => self.assignment_place(reference, false).map(Some),
            _ => Ok(None),
        }
    }

    pub(super) fn bind_prepared(
        &mut self,
        pattern: &'a Pattern,
        place: Option<expression::Place>,
        mut value: Reg,
    ) -> Result<()> {
        if let Some(place) = place {
            if let PatternKind::Default(_, initializer) = &pattern.kind {
                value = self.default_value(value, initializer)?;
            }
            self.store(&place, value);
        } else {
            self.bind(pattern, value)?;
        }
        Ok(())
    }
    fn fresh_id(&mut self, id: Id, copy: bool) {
        if self.in_cell(id) && !self.m.symbols[id].global {
            let value = if copy {
                self.read(id)
            } else if self.m.symbols[id].lexical {
                self.value(Op::LoadGlobal, &[SYMBOL_REGISTRY])
            } else {
                self.value(Op::LoadUndef, &[])
            };
            let r = self.frame().locals[&id];
            self.emit(Op::NewCell, &[r, value]);
        } else if !copy && self.m.symbols[id].lexical && self.marked(id) {
            let empty = self.value(Op::LoadGlobal, &[SYMBOL_REGISTRY]);
            self.write(id, empty);
        }
    }
    fn fresh(&mut self, p: &Pattern, copy: bool) {
        match &p.kind {
            PatternKind::Id(i) => self.fresh_id(*i, copy),
            PatternKind::Default(p, _) => self.fresh(p, copy),
            PatternKind::Array(ps, rest) => {
                for p in ps.iter().flatten().chain(rest.as_deref()) {
                    self.fresh(p, copy)
                }
            }
            PatternKind::Object(ps, rest) => {
                for p in ps.iter().map(|(_, p)| p).chain(rest.as_deref()) {
                    self.fresh(p, copy)
                }
            }
            PatternKind::Reference(_) => {}
        }
    }
    pub(super) fn scope(
        &mut self,
        statements: impl Iterator<Item = &'a Stmt> + Clone,
    ) -> Result<()> {
        for s in statements.clone() {
            match &s.kind {
                StmtKind::Decl(ds, false) => {
                    for (p, _) in ds {
                        self.fresh(p, false)
                    }
                }
                StmtKind::Function(id, _) => self.fresh_id(*id, false),
                _ => {}
            }
        }
        for s in statements {
            if let StmtKind::Function(i, f) = &s.kind {
                let r = if let Some(entry) = self.host_entries.get(i).copied() {
                    self.host_closure(f, entry)?
                } else {
                    self.closure(f)?
                };
                self.write(*i, r);
                self.prove(*i);
            }
        }
        Ok(())
    }
    pub(super) fn block(&mut self, ss: &'a [Stmt]) -> Result<()> {
        let base = self.frame().next;
        let proofs = self.proofs();
        self.scope(ss.iter())?;
        self.frame().next = base;
        self.eval_statements(ss)?;
        self.forget(proofs);
        Ok(())
    }
    pub(super) fn eval_statements(&mut self, ss: &'a [Stmt]) -> Result<()> {
        let base = self.frame().next;
        let mut rest = ss;
        while let Some(s) = rest.first() {
            let run = self.field_run(rest);
            if run == 0 {
                self.stmt(s, vec![])?;
            } else {
                self.define_fields(&rest[..run])?;
            }
            rest = &rest[run.max(1)..];
            self.frame().next = base;
        }
        Ok(())
    }
    fn target(&mut self, labels: Vec<String>, is_loop: bool, unlabelled: bool) {
        let depth = self.frame().finalizers.len();
        self.frame().targets.push(Target {
            labels,
            is_loop,
            unlabelled,
            depth,
            continue_depth: depth,
            breaks: vec![],
            continues: vec![],
        });
    }
    fn continues(&mut self) {
        let target = self.frame().targets.last_mut().unwrap();
        for p in std::mem::take(&mut target.continues) {
            self.here(p)
        }
    }
    fn close(&mut self) {
        let target = self.frame().targets.pop().unwrap();
        for p in target.breaks {
            self.here(p)
        }
    }
    pub(super) fn exit(&mut self, mut exit: Exit) {
        let depth = match exit {
            Exit::Return(_) => 0,
            Exit::Break(i) => self.frame().targets[i].depth,
            Exit::Continue(i) => self.frame().targets[i].continue_depth,
        };
        if self.frame().finalizers.len() > depth {
            if let Exit::Return(src) = exit {
                let saved = self.frame().finalizers.last().unwrap().0;
                self.emit(Op::Move, &[saved, src]);
                exit = Exit::Return(saved);
            }
            let p = self.jump(Op::Jump, &[]);
            self.frame()
                .finalizers
                .last_mut()
                .unwrap()
                .1
                .push((p, exit));
            return;
        }
        match exit {
            Exit::Return(r) => self.return_value(r),
            Exit::Break(i) => {
                let p = self.jump(Op::Jump, &[]);
                self.frame().targets[i].breaks.push(p)
            }
            Exit::Continue(i) => {
                let p = self.jump(Op::Jump, &[]);
                self.frame().targets[i].continues.push(p)
            }
        }
    }
    pub(super) fn return_value(&mut self, mut value: Reg) {
        if let Some(id) = self.frame().derived_receiver {
            let receiver = self.raw_read(id);
            value = self.call_core(b"\0derivedResult", &[value, receiver]);
        }
        self.emit(Op::Return, &[value]);
    }
    fn stmt(&mut self, s: &'a Stmt, labels: Vec<String>) -> Result<()> {
        let previous = self.position.replace(s.span);
        let result = self.statement(s, labels);
        self.position = previous;
        result
    }
    fn statement(&mut self, s: &'a Stmt, mut labels: Vec<String>) -> Result<()> {
        if !labels.is_empty()
            && !matches!(
                &s.kind,
                StmtKind::Loop { .. }
                    | StmtKind::ForOf(..)
                    | StmtKind::ForIn(..)
                    | StmtKind::Switch(..)
                    | StmtKind::Label(..)
            )
        {
            self.target(labels, false, false);
            self.stmt(s, vec![])?;
            self.close();
            return Ok(());
        }
        match &s.kind {
            StmtKind::Empty | StmtKind::Function(..) => {}
            StmtKind::Block(ss) => self.block(ss)?,
            StmtKind::Expr(x) => self.effect(x)?,
            StmtKind::Decl(ds, var) => {
                for (p, x) in ds {
                    if *var && x.is_none() {
                        continue;
                    }
                    if !*var && !self.helpers {
                        if let (
                            PatternKind::Id(id),
                            Some(Expr {
                                kind: ExprKind::Array(xs),
                                ..
                            }),
                        ) = (&p.kind, x)
                        {
                            let s = &self.m.symbols[*id];
                            if xs.is_empty()
                                && s.immutable
                                && s.lexical
                                && !s.captured
                                && !s.global
                                && self.frame().locals.contains_key(id)
                                && self.frame().lazy_arguments != Some(*id)
                            {
                                self.frame().lazy_arrays.insert(*id);
                                let none = self.value(Op::LoadUndef, &[]);
                                self.write(*id, none);
                                self.prove(*id);
                                continue;
                            }
                        }
                    }
                    let v = if let Some(x) = x {
                        if matches!(p.kind, PatternKind::Id(_)) {
                            self.operand(x)?
                        } else {
                            self.expr(x)?
                        }
                    } else {
                        self.value(Op::LoadUndef, &[])
                    };
                    self.bind(p, v)?
                }
            }
            StmtKind::Return(x) => {
                let v = if let Some(x) = x {
                    let v = self.operand(x)?;
                    // §15.6.2 ReturnStatement: an async generator awaits the
                    // operand before it completes, inside any try around it.
                    if self.frame().async_generator {
                        self.await_value(v)
                    } else {
                        v
                    }
                } else {
                    self.value(Op::LoadUndef, &[])
                };
                self.exit(Exit::Return(v))
            }
            StmtKind::Throw(x) => {
                let r = self.operand(x)?;
                self.emit(Op::Throw, &[r]);
            }
            StmtKind::If(c, yes, no) => {
                let alt = self.false_exits(c)?;
                self.stmt(yes, vec![])?;
                if let Some(no) = no {
                    let end = self.jump(Op::Jump, &[]);
                    self.resolve_exits(alt);
                    self.stmt(no, vec![])?;
                    self.here(end)
                } else {
                    self.resolve_exits(alt)
                }
            }
            StmtKind::Label(l, s) => {
                labels.push(l.clone());
                self.stmt(s, labels)?
            }
            StmtKind::Break(label) | StmtKind::Continue(label) => {
                let cont = matches!(s.kind, StmtKind::Continue(_));
                let Some(i) = self.frame().targets.iter().rposition(|t| {
                    (!cont || t.is_loop)
                        && label
                            .as_ref()
                            .map_or(t.unlabelled, |l| t.labels.contains(l))
                }) else {
                    return self.err(s.span, "Unresolved control-flow target");
                };
                self.exit(if cont {
                    Exit::Continue(i)
                } else {
                    Exit::Break(i)
                })
            }
            StmtKind::Loop {
                init,
                test,
                update,
                body,
                post,
            } => {
                self.target(labels, true, true);
                let proofs = self.proofs();
                if let Some(init) = init {
                    if let StmtKind::Decl(ds, false) = &init.kind {
                        for (p, _) in ds {
                            self.fresh(p, false)
                        }
                    }
                    self.stmt(init, vec![])?
                }
                let hoist = self.p.fuel_schedule() >= 12
                    && self.optimize
                    && !self.helpers
                    && test
                        .as_ref()
                        .is_none_or(|c| *post || !Self::indexed_sum(c, body));
                let bottom = hoist && test.is_some();
                let literals =
                    hoist.then(|| self.loop_literals(test.as_ref(), update.as_ref(), body));
                let hoisted_test = test
                    .as_ref()
                    .filter(|_| bottom && self.seeded(|s| s.hoist_loop_test))
                    .map(|test| self.expr(test))
                    .transpose()?;
                let initial_test = (bottom && !post && !self.seeded(|s| s.skip_entry_test))
                    .then(|| self.jump(Op::Jump, &[]));
                let at_test = self.proofs();
                let head = self.pc();
                let mut end = Vec::new();
                if !post && !bottom {
                    if let Some(c) = test {
                        end = self.false_exits(c)?
                    }
                }
                self.stmt(body, vec![])?;
                self.continues();
                if let Some(init) = init {
                    if let StmtKind::Decl(ds, false) = &init.kind {
                        for (p, _) in ds {
                            self.fresh(p, true)
                        }
                    }
                }
                if let Some(u) = update {
                    self.effect(u)?;
                }
                if bottom {
                    if let Some(first) = initial_test {
                        self.here(first);
                        // The first test jumps over the body and update.
                        self.forget(at_test);
                    }
                    if let Some(value) = hoisted_test {
                        let back = self.jump(Op::JumpIfTrue, &[value]);
                        self.patch(back, head);
                    } else {
                        self.back_when_true(test.as_ref().unwrap(), head)?;
                    }
                } else {
                    if *post {
                        if let Some(c) = test {
                            end = self.false_exits(c)?
                        }
                    }
                    self.back(head);
                }
                self.resolve_exits(end);
                if let Some(start) = literals {
                    self.frame().loop_literals.truncate(start);
                }
                self.forget(proofs);
                self.close();
            }
            StmtKind::ForIn(target, source, body) => {
                self.target(labels, true, true);
                let proofs = self.proofs();
                let source = self.expr(source)?;
                let iterator = self.call_core(b"\0forIn", &[source]);
                let cursor = self.number(0.);
                let value = self.reg();
                let done = self.reg();
                let literals = (self.p.fuel_schedule() >= 12 && self.optimize && !self.helpers)
                    .then(|| self.loop_literals(None, None, body));
                let first = literals.map(|_| self.jump(Op::Jump, &[]));
                let head = self.pc();
                let end = if first.is_none() {
                    self.emit(Op::IteratorStep, &[value, iterator, cursor, done]);
                    Some(self.jump(Op::JumpIfTrue, &[done]))
                } else {
                    None
                };
                match target {
                    ForInTarget::Binding(pattern, fresh) => {
                        if *fresh {
                            self.fresh(pattern, false);
                        }
                        self.bind(pattern, value)?;
                    }
                    ForInTarget::Assignment(reference) => {
                        self.assign_existing(reference, value)?;
                    }
                }
                self.stmt(body, vec![])?;
                if let Some(start) = literals {
                    self.frame().loop_literals.truncate(start);
                }
                self.continues();
                if let Some(first) = first {
                    self.here(first);
                    self.emit(Op::IteratorStep, &[value, iterator, cursor, done]);
                    let more = self.jump(Op::JumpIfFalse, &[done]);
                    self.patch(more, head);
                } else if let Some(end) = end {
                    self.back(head);
                    self.here(end);
                }
                self.forget(proofs);
                self.close();
            }
            StmtKind::ForOf(p, x, body, fresh, true) => {
                self.for_await(p, x, body, *fresh, labels)?;
            }
            StmtKind::ForOf(p, x, body, fresh, false) => {
                self.target(labels, true, true);
                let proofs = self.proofs();
                let obj = self.expr(x)?;
                let registry = self.value(Op::LoadGlobal, &[WELL_KNOWN]);
                let name = self.text(b"iterator");
                let sym = self.value(Op::RegistrySymbol, &[registry, name]);
                let method = self.value(Op::GetElem, &[obj, sym]);
                let iter = self.reg();
                let get_next = self.reg();
                // Whether the engine steps `iter` each turn, with no call of
                // `next` and no result object (LLP 1189 §12.5): an array's
                // iterator made without calling its method, or an engine
                // iterator whose `next` is the engine's. A compiler of an
                // earlier schedule asks nothing of the engine.
                let native = (!self.helpers).then(|| self.reg());
                let array = native.map(|native| {
                    self.emit(Op::ArrayIterator, &[iter, obj, method]);
                    self.emit(Op::IsObject, &[native, iter]);
                    self.jump(Op::JumpIfTrue, &[native])
                });
                let basic = self.jump(Op::JumpIfFalse, &[method]);
                self.emit(Op::CallMethod, &[iter, method, obj, 0, 0]);
                self.iterator_object(iter);
                let next = self.get(iter, "next");
                self.emit(Op::Move, &[get_next, next]);
                if let (Some(native), Some(array)) = (native, array) {
                    self.emit(Op::NativeIterator, &[native, iter, get_next]);
                    self.here(array);
                }
                self.here(basic);
                let index = self.number(0.);
                let bottom = self.p.fuel_schedule() >= 12 && self.optimize && !self.helpers;
                let literals = bottom.then(|| self.loop_literals(None, None, body));
                let first = bottom.then(|| self.jump(Op::Jump, &[]));
                let head = self.pc();
                let val = self.reg();
                let done = self.reg();
                let step = ForOfStep {
                    native,
                    method,
                    get_next,
                    iter,
                    obj,
                    index,
                    val,
                    done,
                };
                let mut exits = if bottom {
                    Vec::new()
                } else {
                    self.for_of_step(&step, None)?
                };
                let saved = self.reg();
                self.frame().finalizers.push((saved, vec![]));
                self.frame().targets.last_mut().unwrap().continue_depth += 1;
                let protected = self.pc();
                self.emit(Op::CheckFuel, &[]);
                if *fresh {
                    self.fresh(p, false)
                }
                self.bind(p, val)?;
                self.stmt(body, vec![])?;
                if let Some(start) = literals {
                    self.frame().loop_literals.truncate(start);
                }
                let body_end = self.pc();
                self.continues();
                if let Some(first) = first {
                    self.here(first);
                    exits = self.for_of_step(&step, Some(head))?;
                } else {
                    self.back(head);
                }
                let (_, transfers) = self.frame().finalizers.pop().unwrap();
                let thrown = self.reg();
                self.handler(protected, body_end, thrown);
                let close_start = self.pc();
                self.close_iterator(method, iter, native, index, false);
                let close_end = self.pc();
                let ignored = self.reg();
                self.handler(close_start, close_end, ignored);
                self.emit(Op::Throw, &[thrown]);
                for (p, exit) in transfers {
                    self.here(p);
                    self.close_iterator(method, iter, native, index, true);
                    self.exit(exit);
                }
                self.resolve_exits(exits);
                self.forget(proofs);
                self.close();
            }
            StmtKind::Switch(x, cases) => {
                self.target(labels, false, true);
                let disc = self.expr(x)?;
                let proofs = self.proofs();
                self.frame().in_switch = true;
                let made = self.scope(cases.iter().flat_map(|(_, ss)| ss.iter()));
                self.frame().in_switch = false;
                made?;
                // A case is entered from the discriminant: what one case
                // proves, another case does not know.
                let entry = self.proofs();
                // Each test and each case statement releases its temporaries,
                // as a block's statements do.
                let base = self.frame().next;
                let mut jumps = vec![];
                for (c, _) in cases {
                    jumps.push(if let Some(c) = c {
                        let r = self.expr(c)?;
                        let eq = self.value(Op::StrictEq, &[disc, r]);
                        let jump = self.jump(Op::JumpIfTrue, &[eq]);
                        self.frame().next = base;
                        Some(jump)
                    } else {
                        None
                    })
                }
                let fallback = self.jump(Op::Jump, &[]);
                let mut default = false;
                for ((_, ss), p) in cases.iter().zip(jumps) {
                    if let Some(p) = p {
                        self.here(p)
                    } else {
                        default = true;
                        self.here(fallback)
                    }
                    self.forget(entry);
                    for s in ss {
                        self.stmt(s, vec![])?;
                        self.frame().next = base;
                    }
                }
                if !default {
                    self.here(fallback)
                }
                self.forget(proofs);
                self.close();
            }
            StmtKind::Try(body, catch, finally) => {
                self.try_stmt(body, catch.as_ref(), finally.as_deref())?
            }
        }
        Ok(())
    }
    fn close_iterator(
        &mut self,
        method: Reg,
        iter: Reg,
        native: Option<Reg>,
        index: Reg,
        check_result: bool,
    ) {
        let builtin = self.jump(Op::JumpIfFalse, &[method]);
        let target = if let Some(native) = native {
            self.value(Op::MaterializeIterator, &[iter, native, index])
        } else {
            iter
        };
        let close = self.get(target, "return");
        let null = self.value(Op::LoadNull, &[]);
        let missing = self.value(Op::Eq, &[close, null]);
        let skip = self.jump(Op::JumpIfTrue, &[missing]);
        let result = self.value(Op::CallMethod, &[close, target, 0, 0]);
        if check_result {
            self.iterator_object(result);
        }
        self.here(skip);
        self.here(builtin);
    }
    fn for_await(
        &mut self,
        pattern: &'a Pattern,
        source: &'a Expr,
        body: &'a Stmt,
        fresh: bool,
        labels: Vec<String>,
    ) -> Result<()> {
        self.target(labels, true, true);
        let proofs = self.proofs();
        let source = self.expr(source)?;
        let iterator = self.call_core(b"\0asyncIteratorRecord", &[source]);
        let wrap = self.value(Op::LoadBool, &[1]);
        let head = self.pc();
        let result = self.call_core(b"\0asyncIteratorNext", &[iterator, wrap]);
        let result = self.await_value(result);
        self.iterator_object(result);
        let done = self.get(result, "done");
        let end = self.jump(Op::JumpIfTrue, &[done]);
        let value = self.get(result, "value");

        let saved = self.reg();
        self.frame().finalizers.push((saved, Vec::new()));
        self.frame().targets.last_mut().unwrap().continue_depth += 1;
        let protected = self.pc();
        self.emit(Op::CheckFuel, &[]);
        if fresh {
            self.fresh(pattern, false);
        }
        self.bind(pattern, value)?;
        self.stmt(body, Vec::new())?;
        let body_end = self.pc();
        self.continues();
        self.back(head);
        let (_, transfers) = self.frame().finalizers.pop().unwrap();
        let thrown = self.reg();
        self.handler(protected, body_end, thrown);
        let close = self.pc();
        self.close_async_iterator(iterator, wrap);
        let close_end = self.pc();
        let ignored = self.reg();
        self.handler(close, close_end, ignored);
        self.emit(Op::Throw, &[thrown]);
        for (patch, exit) in transfers {
            self.here(patch);
            self.close_async_iterator(iterator, wrap);
            self.exit(exit);
        }
        self.here(end);
        self.forget(proofs);
        self.close();
        Ok(())
    }

    fn close_async_iterator(&mut self, iterator: Reg, wrap: Reg) {
        let result = self.call_core(b"\0asyncIteratorClose", &[iterator, wrap]);
        let result = self.await_value(result);
        self.iterator_object(result);
    }
    pub(super) fn iterator_object(&mut self, r: Reg) {
        let object = self.value(Op::IsObject, &[r]);
        let yes = self.jump(Op::JumpIfTrue, &[object]);
        let e = self.error("TypeError", "Iterator method must return an object");
        self.emit(Op::Throw, &[e]);
        self.here(yes)
    }
    pub(super) fn handler(&mut self, start: u32, end: u32, r: Reg) {
        let handler_pc = self.pc();
        self.frame().body.handlers.push(HandlerRange {
            start,
            end,
            handler_pc,
            catch_reg: r,
        });
    }
    fn try_stmt(
        &mut self,
        body: &'a [Stmt],
        catch: Option<&'a (Option<Pattern>, Vec<Stmt>)>,
        finally: Option<&'a [Stmt]>,
    ) -> Result<()> {
        let error = self.reg();
        if finally.is_some() {
            let saved = self.reg();
            self.frame().finalizers.push((saved, vec![]));
        }
        let start = self.pc();
        self.emit(Op::CheckFuel, &[]);
        self.block(body)?;
        let end = self.pc();
        if let Some((pat, ss)) = catch {
            let normal = self.jump(Op::Jump, &[]);
            self.handler(start, end, error);
            let proofs = self.proofs();
            if let Some(pat) = pat {
                self.fresh(pat, false);
                self.bind(pat, error)?
            }
            self.block(ss)?;
            self.forget(proofs);
            self.here(normal);
        }
        if let Some(cleanup) = finally {
            let end = self.pc();
            let normal = self.jump(Op::Jump, &[]);
            self.handler(start, end, error);
            let (_, transfers) = self.frame().finalizers.pop().unwrap();
            self.block(cleanup)?;
            self.emit(Op::Throw, &[error]);
            // Each abrupt path starts outside the protected range, so a throw in
            // finally is handled only by an enclosing handler.
            for (p, exit) in transfers {
                self.here(p);
                self.block(cleanup)?;
                self.exit(exit);
            }
            self.here(normal);
            self.block(cleanup)?;
        }
        Ok(())
    }
}
