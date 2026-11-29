use super::*;
impl<'a> Compiler<'a> {
    pub(super) fn bind(&mut self, p: &'a Pattern, v: Reg) -> Result<()> {
        match &p.kind {
            PatternKind::Id(id) => self.write(*id, v),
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
            PatternKind::Reference(reference) => self.assignment_place(reference).map(Some),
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
        } else if !copy && self.m.symbols[id].lexical {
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
            }
        }
        Ok(())
    }
    pub(super) fn block(&mut self, ss: &'a [Stmt]) -> Result<()> {
        let base = self.frame().next;
        self.scope(ss.iter())?;
        self.frame().next = base;
        self.eval_statements(ss)
    }
    pub(super) fn eval_statements(&mut self, ss: &'a [Stmt]) -> Result<()> {
        let base = self.frame().next;
        let mut rest = ss;
        while let Some(s) = rest.first() {
            let run = self.field_run(rest);
            if run >= 2 {
                self.define_fields(&rest[..run])?;
                rest = &rest[run..];
            } else {
                self.stmt(s, vec![])?;
                rest = &rest[1..];
            }
            self.frame().next = base;
        }
        Ok(())
    }
    /// How many statements at the head of `ss` one instruction can define:
    /// field definitions on one receiver with distinct plain names whose
    /// values are constants, so evaluating every value before the first
    /// definition is not observable.
    fn field_run(&self, ss: &'a [Stmt]) -> usize {
        #[cfg(test)]
        let (never, any) = (
            self.field_batch_seed == Some(false),
            self.field_batch_seed == Some(true),
        );
        #[cfg(not(test))]
        let (never, any) = (false, false);
        if never {
            return 0;
        }
        fn constant(x: &Expr) -> bool {
            match &x.kind {
                ExprKind::Number(_)
                | ExprKind::String(_)
                | ExprKind::Bool(_)
                | ExprKind::Null
                | ExprKind::Undefined => true,
                ExprKind::Unary(op, inner) => op == "void" && constant(inner),
                _ => false,
            }
        }
        let mut names: Vec<&str> = vec![];
        let mut receiver = None;
        for s in ss {
            let StmtKind::Expr(x) = &s.kind else { break };
            let ExprKind::DefineField(object, Key::Named(name), value) = &x.kind else {
                break;
            };
            let ExprKind::Local(id) = object.kind else {
                break;
            };
            if receiver.is_some_and(|r| r != id)
                || names.contains(&name.as_str())
                || !(any || constant(value))
                || names.len() == 255
            {
                break;
            }
            receiver = Some(id);
            names.push(name);
        }
        names.len()
    }
    fn define_fields(&mut self, fields: &'a [Stmt]) -> Result<()> {
        let mut object = None;
        let mut names = vec![];
        let base = self.regs(fields.len() as u32);
        for (i, s) in fields.iter().enumerate() {
            let StmtKind::Expr(x) = &s.kind else {
                unreachable!()
            };
            let ExprKind::DefineField(receiver, Key::Named(name), value) = &x.kind else {
                unreachable!()
            };
            if object.is_none() {
                object = Some(self.expr(receiver)?);
            }
            names.push(name.as_str());
            let value = self.expr(value)?;
            self.emit(Op::Move, &[base + i as u32, value]);
        }
        let shape = self.shape(names.into_iter());
        self.emit(
            Op::DefineFields,
            &[object.unwrap(), shape, base, fields.len() as u32],
        );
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
            StmtKind::Expr(x) => {
                self.expr(x)?;
            }
            StmtKind::Decl(ds, var) => {
                for (p, x) in ds {
                    if *var && x.is_none() {
                        continue;
                    }
                    let v = if let Some(x) = x {
                        self.expr(x)?
                    } else {
                        self.value(Op::LoadUndef, &[])
                    };
                    self.bind(p, v)?
                }
            }
            StmtKind::Return(x) => {
                let v = if let Some(x) = x {
                    let v = self.expr(x)?;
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
                let r = self.expr(x)?;
                self.emit(Op::Throw, &[r]);
            }
            StmtKind::If(c, yes, no) => {
                let r = self.expr(c)?;
                let alt = self.jump(Op::JumpIfFalse, &[r]);
                self.stmt(yes, vec![])?;
                if let Some(no) = no {
                    let end = self.jump(Op::Jump, &[]);
                    self.here(alt);
                    self.stmt(no, vec![])?;
                    self.here(end)
                } else {
                    self.here(alt)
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
                if let Some(init) = init {
                    if let StmtKind::Decl(ds, false) = &init.kind {
                        for (p, _) in ds {
                            self.fresh(p, false)
                        }
                    }
                    self.stmt(init, vec![])?
                }
                let head = self.pc();
                let mut end = None;
                if !post {
                    if let Some(c) = test {
                        let c = self.expr(c)?;
                        end = Some(self.jump(Op::JumpIfFalse, &[c]))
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
                    self.expr(u)?;
                }
                if *post {
                    if let Some(c) = test {
                        let c = self.expr(c)?;
                        end = Some(self.jump(Op::JumpIfFalse, &[c]))
                    }
                }
                self.back(head);
                if let Some(p) = end {
                    self.here(p)
                }
                self.close();
            }
            StmtKind::ForIn(target, source, body) => {
                self.target(labels, true, true);
                let source = self.expr(source)?;
                let iterator = self.call_core(b"\0forIn", &[source]);
                let cursor = self.number(0.);
                let value = self.reg();
                let done = self.reg();
                let head = self.pc();
                self.emit(Op::IteratorStep, &[value, iterator, cursor, done]);
                let end = self.jump(Op::JumpIfTrue, &[done]);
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
                self.continues();
                self.back(head);
                self.here(end);
                self.close();
            }
            StmtKind::ForOf(p, x, body, fresh, true) => {
                self.for_await(p, x, body, *fresh, labels)?;
            }
            StmtKind::ForOf(p, x, body, fresh, false) => {
                self.target(labels, true, true);
                let obj = self.expr(x)?;
                let registry = self.value(Op::LoadGlobal, &[WELL_KNOWN]);
                let name = self.text(b"iterator");
                let sym = self.value(Op::RegistrySymbol, &[registry, name]);
                let method = self.value(Op::GetElem, &[obj, sym]);
                let iter = self.reg();
                let get_next = self.reg();
                // Whether the iterator is the engine's own with its original
                // `next`: its step then needs no call and no result object.
                let native = self.value(Op::LoadBool, &[0]);
                let basic = self.jump(Op::JumpIfFalse, &[method]);
                self.emit(Op::CallMethod, &[iter, method, obj, 0, 0]);
                self.iterator_object(iter);
                let next = self.get(iter, "next");
                self.emit(Op::Move, &[get_next, next]);
                #[cfg(test)]
                let asked = self.native_iteration_seed;
                #[cfg(not(test))]
                let asked: Option<bool> = None;
                match asked {
                    None => self.emit(Op::NativeIterator, &[native, iter, get_next]),
                    Some(always) => self.emit(Op::LoadBool, &[native, u32::from(always)]),
                }
                self.here(basic);
                let index = self.number(0.);
                let head = self.pc();
                let val = self.reg();
                let done = self.reg();
                let fast = self.jump(Op::JumpIfFalse, &[method]);
                let stepped = self.jump(Op::JumpIfTrue, &[native]);
                let result = self.value(Op::CallMethod, &[get_next, iter, 0, 0]);
                self.iterator_object(result);
                let d = self.get(result, "done");
                let stop = self.jump(Op::JumpIfTrue, &[d]);
                let v = self.get(result, "value");
                self.emit(Op::Move, &[val, v]);
                let body_pc = self.jump(Op::Jump, &[]);
                self.here(stepped);
                let cursor = self.value(Op::LoadInt, &[0]);
                self.emit(Op::IteratorStep, &[val, iter, cursor, done]);
                let native_end = self.jump(Op::JumpIfTrue, &[done]);
                let native_body = self.jump(Op::Jump, &[]);
                self.here(fast);
                self.emit(Op::IteratorStep, &[val, obj, index, done]);
                let end = self.jump(Op::JumpIfTrue, &[done]);
                self.here(body_pc);
                self.here(native_body);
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
                let body_end = self.pc();
                self.continues();
                self.back(head);
                let (_, transfers) = self.frame().finalizers.pop().unwrap();
                let thrown = self.reg();
                self.handler(protected, body_end, thrown);
                let close_start = self.pc();
                self.close_iterator(method, iter, false);
                let close_end = self.pc();
                let ignored = self.reg();
                self.handler(close_start, close_end, ignored);
                self.emit(Op::Throw, &[thrown]);
                for (p, exit) in transfers {
                    self.here(p);
                    self.close_iterator(method, iter, true);
                    self.exit(exit);
                }
                self.here(end);
                self.here(native_end);
                self.here(stop);
                self.close();
            }
            StmtKind::Switch(x, cases) => {
                self.target(labels, false, true);
                let disc = self.expr(x)?;
                self.scope(cases.iter().flat_map(|(_, ss)| ss.iter()))?;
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
                    for s in ss {
                        self.stmt(s, vec![])?;
                        self.frame().next = base;
                    }
                }
                if !default {
                    self.here(fallback)
                }
                self.close();
            }
            StmtKind::Try(body, catch, finally) => {
                self.try_stmt(body, catch.as_ref(), finally.as_deref())?
            }
        }
        Ok(())
    }
    fn close_iterator(&mut self, method: Reg, iter: Reg, check_result: bool) {
        let builtin = self.jump(Op::JumpIfFalse, &[method]);
        let close = self.get(iter, "return");
        let null = self.value(Op::LoadNull, &[]);
        let missing = self.value(Op::Eq, &[close, null]);
        let skip = self.jump(Op::JumpIfTrue, &[missing]);
        let result = self.value(Op::CallMethod, &[close, iter, 0, 0]);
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
            if let Some(pat) = pat {
                self.fresh(pat, false);
                self.bind(pat, error)?
            }
            self.block(ss)?;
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
