use super::*;
use heap::type_error;
use seam::Key;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Resume {
    Next = 0,
    Return = 1,
    Throw = 2,
}

impl Resume {
    pub(super) fn decode(value: V) -> Run<Self> {
        match Realm::index(value) {
            Some(0) => Ok(Self::Next),
            Some(1) => Ok(Self::Return),
            Some(2) => Ok(Self::Throw),
            _ => Err(type_error()),
        }
    }
}

pub(super) enum Segment {
    Returned(V),
    Paused { frame: V, value: V, kind: Pause },
}

#[derive(Clone, Copy)]
pub(super) enum Pause {
    Yield(bool),
    Await,
}

impl Realm {
    pub(super) fn suspend(&mut self, resume_dest: V) -> Run<V> {
        let frame = self.frames.last().ok_or_else(type_error)?;
        self.kind(frame.closure, K::Closure)?;
        let base = frame.base;
        let terms = self.regs.len() - base;
        #[cfg(test)]
        {
            self.suspension_words[0] += terms;
        }
        let mut words = vec![
            frame.closure,
            V::number(frame.pc.into()),
            V::number(frame.argc as f64),
            resume_dest,
        ];
        self.spend(terms as u64)?;
        self.reserve(terms * 8)?;
        words.extend_from_slice(&self.regs[base..]);
        self.record(K::Suspended, &words, None)
    }

    pub(super) fn resume_frame(
        &mut self,
        capsule: V,
        mode: Resume,
        value: V,
        host: &mut dyn Host,
    ) -> Run<Segment> {
        if self.callback_depth >= 32 {
            return Err(Failure::Thrown("RangeError: suspension depth".into()));
        }
        self.kind(capsule, K::Suspended)?;
        let closure = self.word(capsule, K::Suspended, 0)?;
        let func = self.function(closure)?;
        let pc = Self::index(self.word(capsule, K::Suspended, 1)?).ok_or_else(type_error)?;
        let argc = Self::index(self.word(capsule, K::Suspended, 2)?).ok_or_else(type_error)?;
        let dest = Self::index(self.word(capsule, K::Suspended, 3)?);
        let terms = self.state.heap.bytes(capsule)?.len() / 8 - 4;
        #[cfg(test)]
        {
            self.suspension_words[1] += terms;
        }
        self.spend(terms as u64)?;
        self.reserve(terms * 8 + 64)?;
        let base = self.regs.len();
        self.regs.extend(self.state.heap.words(capsule)?.skip(4));
        if let Some(dest) = dest {
            self.regs[base + dest] = value;
        }
        let boundary = self.frames.len();
        self.frames.push(Frame {
            argc,
            func,
            pc: pc as u32,
            base,
            closure,
            dest: 0,
        });
        self.resumptions.push((boundary + 1, mode));
        self.callback_depth += 1;
        let outcome = self.run_current(boundary, host);
        self.callback_depth -= 1;
        self.resumptions.pop();
        let pause = self.pause.take();
        outcome.map(|value| match pause {
            Some((frame, kind)) => Segment::Paused { frame, value, kind },
            None => Segment::Returned(value),
        })
    }

    pub(super) fn resumption(&self) -> Run<Resume> {
        self.resumptions
            .last()
            .filter(|&&(depth, _)| depth == self.frames.len())
            .map(|&(_, kind)| kind)
            .ok_or_else(type_error)
    }

    pub(super) fn iterator_result(&mut self, value: V, done: bool) -> Run<V> {
        self.root(value)?;
        let result = self.empty_object()?;
        self.root(result)?;
        self.named(result, b"value", value)?;
        self.named(result, b"done", V::bool(done))?;
        Ok(result)
    }

    pub(super) fn install_symbol_method(
        &mut self,
        object: V,
        symbol: &[u8],
        identity: V,
        name: &[u8],
    ) -> Run<()> {
        let key = self.well_known_symbol(symbol)?;
        let method = self.builtin_function(identity, name, 0)?;
        self.root(method)?;
        self.store_property(object, key, method)?;
        let (slot, _) = self
            .property(object, Key::Word(key))?
            .ok_or_else(type_error)?;
        self.hide_property(object, slot)
    }
}
