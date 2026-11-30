use super::*;

pub(super) struct ForOfStep {
    pub(super) native: Option<Reg>,
    pub(super) method: Reg,
    pub(super) get_next: Reg,
    pub(super) iter: Reg,
    pub(super) obj: Reg,
    pub(super) index: Reg,
    pub(super) val: Reg,
    pub(super) done: Reg,
}

impl Compiler<'_> {
    /// The iterator protocol runs outside the protected body. A step at
    /// the bottom jumps back with the element or exits around the handler.
    pub(super) fn for_of_step(
        &mut self,
        step: &ForOfStep,
        body: Option<u32>,
    ) -> Result<Vec<Patch>> {
        let ForOfStep {
            native,
            method,
            get_next,
            iter,
            obj,
            index,
            val,
            done,
        } = *step;
        let stepped = native.map(|native| self.jump(Op::JumpIfTrue, &[native]));
        let fast = self.jump(Op::JumpIfFalse, &[method]);
        let result = self.value(Op::CallMethod, &[get_next, iter, 0, 0]);
        self.iterator_object(result);
        let d = self.get(result, "done");
        let stop = self.jump(Op::JumpIfTrue, &[d]);
        let v = self.get(result, "value");
        self.emit(Op::Move, &[val, v]);
        let protocol_body = self.jump(Op::Jump, &[]);
        self.here(fast);
        self.emit(Op::IteratorStep, &[val, obj, index, done]);
        let end = self.jump(Op::JumpIfTrue, &[done]);
        let mut exits = vec![stop, end];
        if let Some(stepped) = stepped {
            let basic_body = self.jump(Op::Jump, &[]);
            self.here(stepped);
            self.emit(Op::IteratorStep, &[val, iter, index, done]);
            if let Some(body) = body {
                let more = self.jump(Op::JumpIfFalse, &[done]);
                self.patch(more, body);
                exits.push(self.jump(Op::Jump, &[]));
                self.patch(basic_body, body);
            } else {
                exits.push(self.jump(Op::JumpIfTrue, &[done]));
                self.here(basic_body);
            }
        }
        if let Some(body) = body {
            self.patch(protocol_body, body);
        } else {
            self.here(protocol_body);
        }
        Ok(exits)
    }
}
