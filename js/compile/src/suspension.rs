use super::*;

impl<'a> Compiler<'a> {
    pub(super) fn yield_expr(&mut self, argument: Option<&'a Expr>, delegate: bool) -> Result<Reg> {
        let value = match argument {
            Some(argument) => self.expr(argument)?,
            None => self.value(Op::LoadUndef, &[]),
        };
        if delegate {
            return Ok(self.delegate(value));
        }
        let (received, mode) = if self.frame().suspends.is_some() && !self.frame().asynchronous {
            self.suspend(value, SUSPEND_YIELD)
        } else {
            let received = self.call_core(b"\0yield", &[value]);
            (received, self.call_core(b"\0resumeKind", &[]))
        };
        self.resume_return(mode, received);
        self.resume_throw(mode, received);
        Ok(received)
    }

    /// A synchronous generator's suspension point: answers the registers its
    /// resumption writes the received value and the resumption's kind to.
    pub(super) fn suspend(&mut self, value: Reg, kind: u32) -> (Reg, Reg) {
        let index = self.frame().suspends.unwrap_or(0);
        self.frame().suspends = Some(index + 1);
        let received = self.reg();
        let mode = self.reg();
        self.emit(Op::Suspend, &[received, mode, value, index, kind]);
        (received, mode)
    }

    pub(super) fn await_value(&mut self, value: Reg) -> Reg {
        let (received, mode) = if self.frame().suspends.is_some() && !self.frame().async_generator {
            self.suspend(value, SUSPEND_AWAIT)
        } else {
            let received = self.call_core(b"\0await", &[value]);
            (received, self.call_core(b"\0resumeKind", &[]))
        };
        self.resume_throw(mode, received);
        received
    }

    fn resume_throw(&mut self, mode: Reg, received: Reg) {
        let thrown = self.number(2.);
        let throws = self.value(Op::StrictEq, &[mode, thrown]);
        let next = self.jump(Op::JumpIfFalse, &[throws]);
        self.emit(Op::Throw, &[received]);
        self.here(next);
    }

    fn resume_return(&mut self, mode: Reg, value: Reg) {
        let returns = self.number(1.);
        let returns = self.value(Op::StrictEq, &[mode, returns]);
        let next = self.jump(Op::JumpIfFalse, &[returns]);
        self.exit(Exit::Return(value));
        self.here(next);
    }

    /// A synchronous generator's `yield*` (ECMA-262 §15.5.5): the iterator
    /// and its `next` read once, `next` called as any method is, and each
    /// result not done yielded as it is. A return or a throw passes to the
    /// iterator through `\0delegateNext`. A value the iteration protocol
    /// reads natively, with no `@@iterator` method to call, takes the
    /// iterator record's route.
    fn delegate_compiled(&mut self, iterable: Reg) -> Reg {
        let registry = self.value(Op::LoadGlobal, &[WELL_KNOWN]);
        let name = self.text(b"iterator");
        let symbol = self.value(Op::RegistrySymbol, &[registry, name]);
        let method = self.value(Op::GetElem, &[iterable, symbol]);
        let out = self.reg();
        let basic = self.jump(Op::JumpIfFalse, &[method]);
        let iterator = self.reg();
        self.emit(Op::CallMethod, &[iterator, method, iterable, 0, 0]);
        self.delegated_object(iterator);
        let next = self.get(iterator, "next");
        let received = self.value(Op::LoadUndef, &[]);
        let mode = self.number(0.);
        let result = self.reg();
        let head = self.pc();
        let completion = self.jump(Op::JumpIfTrue, &[mode]);
        // The delegation point: `next` and the value to send go in its two
        // destination registers; it answers the iterator's final result and
        // kind 0, a return's or throw's value and its kind, or the value to
        // send and kind 3 when the generic route is to run.
        let index = self.frame().suspends.unwrap_or(0);
        self.frame().suspends = Some(index + 1);
        let sent = self.reg();
        let kind = self.reg();
        self.emit(Op::Move, &[sent, next]);
        self.emit(Op::Move, &[kind, received]);
        self.emit(
            Op::Suspend,
            &[sent, kind, iterator, index, SUSPEND_DELEGATE],
        );
        let undelegated = self.number(3.);
        let generic = self.value(Op::StrictEq, &[kind, undelegated]);
        let generic = self.jump(Op::JumpIfTrue, &[generic]);
        let passed = self.jump(Op::JumpIfTrue, &[kind]);
        self.emit(Op::Move, &[result, sent]);
        let delegated = self.jump(Op::Jump, &[]);
        self.here(passed);
        self.emit(Op::Move, &[received, sent]);
        self.emit(Op::Move, &[mode, kind]);
        let completion_after = self.jump(Op::Jump, &[]);
        self.here(generic);
        let base = self.regs(2);
        self.emit(Op::Move, &[base, iterator]);
        self.emit(Op::Move, &[base + 1, sent]);
        let stepped = self.value(Op::CallMethod, &[next, base, base + 1, 1]);
        self.delegated_object(stepped);
        self.emit(Op::Move, &[result, stepped]);
        let check = self.jump(Op::Jump, &[]);
        self.here(completion);
        self.here(completion_after);
        let passed = self.call_core(b"\0delegateNext", &[iterator, mode, received]);
        self.emit(Op::Move, &[result, passed]);
        self.here(delegated);
        self.here(check);
        let done = self.get(result, "done");
        let finish = self.jump(Op::JumpIfTrue, &[done]);
        let (value, action) = self.suspend(result, SUSPEND_FORWARD);
        self.emit(Op::Move, &[received, value]);
        self.emit(Op::Move, &[mode, action]);
        self.back(head);
        self.here(finish);
        let value = self.get(result, "value");
        self.emit(Op::Move, &[out, value]);
        self.resume_return(mode, out);
        let end = self.jump(Op::Jump, &[]);
        self.here(basic);
        let value = self.delegate_record(iterable, Some(method));
        self.emit(Op::Move, &[out, value]);
        self.here(end);
        out
    }

    /// A delegation's iterator and each result of its `next` are objects.
    /// A value that is not goes to `\0delegateNext` as an iterator to
    /// return through, which refuses it with the error the iterator
    /// record's route throws, so the two routes throw alike.
    fn delegated_object(&mut self, value: Reg) {
        let object = self.value(Op::IsObject, &[value]);
        let yes = self.jump(Op::JumpIfTrue, &[object]);
        let returning = self.number(1.);
        let none = self.value(Op::LoadUndef, &[]);
        self.call_core(b"\0delegateNext", &[value, returning, none]);
        self.here(yes)
    }

    fn delegate(&mut self, iterable: Reg) -> Reg {
        if !self.frame().asynchronous && self.frame().suspends.is_some() {
            return self.delegate_compiled(iterable);
        }
        self.delegate_record(iterable, None)
    }

    /// The iterator record's route. `method` is the value's `@@iterator`
    /// method where the delegation has read it, which the record's helper
    /// then takes in place of reading it again.
    fn delegate_record(&mut self, iterable: Reg, method: Option<Reg>) -> Reg {
        let asynchronous = self.frame().asynchronous;
        let get_iterator = if asynchronous {
            b"\0asyncIteratorRecord".as_slice()
        } else {
            b"\0iteratorRecord".as_slice()
        };
        let iterator = match method {
            Some(method) => self.call_core(get_iterator, &[iterable, method]),
            None => self.call_core(get_iterator, &[iterable]),
        };
        let native = asynchronous.then(|| self.call_core(b"\0asyncIteratorProtocol", &[iterator]));
        let received = self.value(Op::LoadUndef, &[]);
        let mode = self.number(0.);
        let forward = self.value(Op::LoadBool, &[u32::from(!asynchronous)]);
        let head = self.pc();
        let result = self.call_core(b"\0delegateNext", &[iterator, mode, received]);
        if let Some(native) = native {
            let sync = self.jump(Op::JumpIfFalse, &[native]);
            let awaited = self.await_value(result);
            self.emit(Op::Move, &[result, awaited]);
            self.here(sync);
            self.iterator_object(result);
        }
        let done = self.get(result, "done");
        let finish = self.jump(Op::JumpIfTrue, &[done]);
        let yielded = if asynchronous {
            self.get(result, "value")
        } else {
            result
        };
        let (value, action) = if self.frame().suspends.is_some() && !asynchronous {
            self.suspend(yielded, SUSPEND_FORWARD)
        } else {
            let value = self.call_core(b"\0yield", &[yielded, forward]);
            (value, self.call_core(b"\0resumeKind", &[]))
        };
        self.emit(Op::Move, &[received, value]);
        self.emit(Op::Move, &[mode, action]);
        self.back(head);
        self.here(finish);
        let value = self.get(result, "value");
        if let Some(native) = native {
            let direct = self.jump(Op::JumpIfTrue, &[native]);
            let awaited = self.await_value(value);
            self.emit(Op::Move, &[value, awaited]);
            self.here(direct);
        }
        self.resume_return(mode, value);
        value
    }

    pub(super) fn bind_iterator(
        &mut self,
        items: &'a [Option<Pattern>],
        rest: Option<&'a Pattern>,
        value: Reg,
    ) -> Result<()> {
        let iterator = self.call_core(b"\0iteratorRecord", &[value]);
        let saved = self.reg();
        self.frame().finalizers.push((saved, Vec::new()));
        let protected = self.pc();
        self.emit(Op::CheckFuel, &[]);
        for item in items {
            let place = match item {
                Some(pattern) => self.prepared_reference(pattern)?,
                None => None,
            };
            let used = self.value(Op::LoadBool, &[u32::from(item.is_some())]);
            let value = self.call_core(b"\0iteratorNextValue", &[iterator, used]);
            if let Some(pattern) = item {
                self.bind_prepared(pattern, place, value)?;
            }
        }
        if let Some(pattern) = rest {
            let place = self.prepared_reference(pattern)?;
            let value = self.call_core(b"\0iteratorRest", &[iterator]);
            self.bind_prepared(pattern, place, value)?;
        }
        let end = self.pc();
        let (_, transfers) = self.frame().finalizers.pop().unwrap();
        let normal = self.jump(Op::Jump, &[]);
        let error = self.reg();
        self.handler(protected, end, error);
        let close = self.pc();
        self.call_core(b"\0iteratorClose", &[iterator]);
        let close_end = self.pc();
        let ignored = self.reg();
        self.handler(close, close_end, ignored);
        self.emit(Op::Throw, &[error]);
        for (patch, exit) in transfers {
            self.here(patch);
            self.call_core(b"\0iteratorClose", &[iterator]);
            self.exit(exit);
        }
        self.here(normal);
        self.call_core(b"\0iteratorClose", &[iterator]);
        Ok(())
    }
}
