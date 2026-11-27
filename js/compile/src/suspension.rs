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
        let thrown = self.number(2.);
        let throws = self.value(Op::StrictEq, &[mode, thrown]);
        let next = self.jump(Op::JumpIfFalse, &[throws]);
        self.emit(Op::Throw, &[received]);
        self.here(next);
        Ok(received)
    }

    fn resume_return(&mut self, mode: Reg, value: Reg) {
        let returns = self.number(1.);
        let returns = self.value(Op::StrictEq, &[mode, returns]);
        let next = self.jump(Op::JumpIfFalse, &[returns]);
        self.exit(Exit::Return(value));
        self.here(next);
    }

    fn delegate(&mut self, iterable: Reg) -> Reg {
        let iterator = self.internal(b"\0iteratorRecord", &[iterable]);
        let received = self.value(Op::LoadUndef, &[]);
        let mode = self.number(0.);
        let forward = self.value(Op::LoadBool, &[1]);
        let head = self.pc();
        let result = self.internal(b"\0delegateNext", &[iterator, mode, received]);
        let done = self.get(result, "done");
        let finish = self.jump(Op::JumpIfTrue, &[done]);
        let value = self.internal(b"\0yield", &[result, forward]);
        let action = self.internal(b"\0resumeKind", &[]);
        self.emit(Op::Move, &[received, value]);
        self.emit(Op::Move, &[mode, action]);
        self.back(head);
        self.here(finish);
        let value = self.get(result, "value");
        self.resume_return(mode, value);
        value
    }

    pub(super) fn bind_iterator(&mut self, items: &'a [Option<Pattern>], value: Reg) -> Result<()> {
        let iterator = self.internal(b"\0iteratorRecord", &[value]);
        let protected = self.pc();
        self.emit(Op::CheckFuel, &[]);
        for item in items {
            let used = self.value(Op::LoadBool, &[u32::from(item.is_some())]);
            let value = self.internal(b"\0iteratorNextValue", &[iterator, used]);
            if let Some(pattern) = item {
                self.bind(pattern, value)?;
            }
        }
        let end = self.pc();
        let normal = self.jump(Op::Jump, &[]);
        let error = self.reg();
        self.handler(protected, end, error);
        let close = self.pc();
        self.internal(b"\0iteratorClose", &[iterator]);
        let close_end = self.pc();
        let ignored = self.reg();
        self.handler(close, close_end, ignored);
        self.emit(Op::Throw, &[error]);
        self.here(normal);
        self.internal(b"\0iteratorClose", &[iterator]);
        Ok(())
    }
}
