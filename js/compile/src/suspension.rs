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
        let received = self.internal(b"\0yield", &[value]);
        let mode = self.internal(b"\0resumeKind", &[]);
        self.resume_return(mode, received);
        self.resume_throw(mode, received);
        Ok(received)
    }

    pub(super) fn await_value(&mut self, value: Reg) -> Reg {
        let received = self.internal(b"\0await", &[value]);
        let mode = self.internal(b"\0resumeKind", &[]);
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

    fn delegate(&mut self, iterable: Reg) -> Reg {
        let asynchronous = self.frame().asynchronous;
        let get_iterator = if asynchronous {
            b"\0asyncIteratorRecord".as_slice()
        } else {
            b"\0iteratorRecord".as_slice()
        };
        let iterator = self.internal(get_iterator, &[iterable]);
        let native = asynchronous.then(|| self.internal(b"\0asyncIteratorProtocol", &[iterator]));
        let received = self.value(Op::LoadUndef, &[]);
        let mode = self.number(0.);
        let forward = self.value(Op::LoadBool, &[u32::from(!asynchronous)]);
        let head = self.pc();
        let result = self.internal(b"\0delegateNext", &[iterator, mode, received]);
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
        let value = self.internal(b"\0yield", &[yielded, forward]);
        let action = self.internal(b"\0resumeKind", &[]);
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
        let iterator = self.internal(b"\0iteratorRecord", &[value]);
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
            let value = self.internal(b"\0iteratorNextValue", &[iterator, used]);
            if let Some(pattern) = item {
                self.bind_prepared(pattern, place, value)?;
            }
        }
        if let Some(pattern) = rest {
            let place = self.prepared_reference(pattern)?;
            let value = self.internal(b"\0iteratorRest", &[iterator]);
            self.bind_prepared(pattern, place, value)?;
        }
        let end = self.pc();
        let (_, transfers) = self.frame().finalizers.pop().unwrap();
        let normal = self.jump(Op::Jump, &[]);
        let error = self.reg();
        self.handler(protected, end, error);
        let close = self.pc();
        self.internal(b"\0iteratorClose", &[iterator]);
        let close_end = self.pc();
        let ignored = self.reg();
        self.handler(close, close_end, ignored);
        self.emit(Op::Throw, &[error]);
        for (patch, exit) in transfers {
            self.here(patch);
            self.internal(b"\0iteratorClose", &[iterator]);
            self.exit(exit);
        }
        self.here(normal);
        self.internal(b"\0iteratorClose", &[iterator]);
        Ok(())
    }
}
