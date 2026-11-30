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

pub(super) enum Delivery {
    Generator(V),
    /// A generator resumed for `outer`, the generator whose `next` was
    /// called, through the delegation points between them (fuel schedule 11).
    Delegated {
        outer: V,
        inner: V,
    },
    Async(V),
    AsyncGenerator {
        generator: V,
        answer: V,
    },
    Keep(V),
    Constructor {
        ctor: V,
        target: V,
        receiver: V,
        arguments: V,
        single: bool,
    },
}

impl Delivery {
    pub(super) const BYTES: usize = 48;

    pub(super) fn roots(&self) -> [V; 4] {
        match *self {
            Self::Generator(v) | Self::Async(v) | Self::Keep(v) => {
                [v, V::UNDEFINED, V::UNDEFINED, V::UNDEFINED]
            }
            Self::AsyncGenerator { generator, answer } => {
                [generator, answer, V::UNDEFINED, V::UNDEFINED]
            }
            Self::Delegated { outer, inner } => [outer, inner, V::UNDEFINED, V::UNDEFINED],
            Self::Constructor {
                ctor,
                target,
                receiver,
                arguments,
                ..
            } => [ctor, target, receiver, arguments],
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
    /// The running frame's closure. A host export enters by function index;
    /// its first suspension materializes the closure a continuation can name.
    pub(super) fn frame_closure(&mut self) -> Run<V> {
        let frame = self.frames.last().ok_or_else(type_error)?;
        if frame.closure == V::UNDEFINED {
            let func = V::number(f64::from(frame.func));
            let closure = self.record(K::Closure, &[func], None)?;
            self.root(closure)?;
            Ok(closure)
        } else {
            self.kind(frame.closure, K::Closure)?;
            Ok(frame.closure)
        }
    }

    pub(super) fn suspend(&mut self, resume_dest: V) -> Run<V> {
        let closure = self.frame_closure()?;
        let frame = self.frames.last().ok_or_else(type_error)?;
        let (base, pc, argc, func) = (frame.base(), frame.pc, frame.argc(), frame.func);
        // The frame's own registers, and its kept arguments: the file may
        // run past them when the frame's window began at its caller's
        // arguments (fuel schedule 8).
        let body = &self.program_ref()?.functions[func as usize];
        // A function with suspension points keeps its registers only through them.
        if !body.resume.is_empty() {
            return Err(type_error());
        }
        let saved = if body.preserve_args { argc } else { 0 };
        let end = (base + body.registers as usize + saved).min(self.regs.len());
        let terms = end - base;
        #[cfg(debug_assertions)]
        counts::bump(&self.state.counts.suspended_words[0], terms as u64);
        let mut words = vec![
            closure,
            V::number(pc.into()),
            V::number(argc as f64),
            resume_dest,
        ];
        self.spend(terms as u64)?;
        self.reserve(terms * 8)?;
        words.extend_from_slice(&self.regs[base..end]);
        self.record(K::Suspended, &words, None)
    }

    #[cfg(test)]
    pub(super) fn resume_frame(
        &mut self,
        capsule: V,
        mode: Resume,
        value: V,
        host: &mut dyn Host,
    ) -> Run<Segment> {
        if self.callback_depth >= call::NATIVE_LIMIT {
            return Err(Failure::Thrown("RangeError: suspension depth".into()));
        }
        let boundary = self.frames.len();
        self.push_suspended(capsule, mode, value, 0)?;
        self.callback_depth += 1;
        let outcome = self.run_current(boundary, host);
        self.callback_depth -= 1;
        let pause = self.pause.take();
        outcome.map(|value| match pause {
            Some((frame, kind)) => Segment::Paused { frame, value, kind },
            None => Segment::Returned(value),
        })
    }

    pub(super) fn push_suspended(
        &mut self,
        capsule: V,
        mode: Resume,
        value: V,
        caller_dest: u32,
    ) -> Run<()> {
        self.push_point(capsule, mode, V::int(mode as i32), value, caller_dest)
    }

    /// As `push_suspended`, writing `kind` to the register a suspension
    /// point names for the resumption's kind.
    pub(super) fn push_point(
        &mut self,
        capsule: V,
        mode: Resume,
        kind: V,
        value: V,
        caller_dest: u32,
    ) -> Run<()> {
        self.check_frame_limit()?;
        self.count_call(counts::RESUME);
        #[cfg(debug_assertions)]
        counts::bump(&self.state.counts.frames, 1);
        let header = self.state.heap.record_bytes(capsule, K::Suspended)?;
        let header: [V; 3] = std::array::from_fn(|i| heap::word_at(header, i).unwrap_or(V::NULL));
        let closure = header[0];
        let func = self.function(closure)?;
        let program = self.program()?;
        let body = &program.functions[func as usize];
        if !body.resume.is_empty() {
            let index = Self::index(header[1]).ok_or_else(type_error)?;
            let argc = Self::index(header[2]).ok_or_else(type_error)?;
            let resume = (index, argc, mode, kind, value, caller_dest);
            return self.resume_point(capsule, body, func, closure, resume);
        }
        let pc = Self::index(self.word(capsule, K::Suspended, 1)?).ok_or_else(type_error)?;
        let argc = Self::index(self.word(capsule, K::Suspended, 2)?).ok_or_else(type_error)?;
        let dest = Self::index(self.word(capsule, K::Suspended, 3)?);
        let terms = self.state.heap.bytes(capsule)?.len() / 8 - 4;
        #[cfg(debug_assertions)]
        counts::bump(&self.state.counts.suspended_words[1], terms as u64);
        self.spend(terms as u64)?;
        self.ensure_roots(&[capsule, value], None, |_| terms * 8 + 64)?;
        let base = self.regs.len();
        self.regs.extend(self.state.heap.words(capsule)?.skip(4));
        if let Some(dest) = dest {
            self.regs[base + dest] = value;
        }
        let boundary = self.frames.len();
        let mut frame = Frame::new(func, closure, base, base, argc, caller_dest)?;
        frame.pc = pc as u32;
        self.frames.push(frame);
        self.resumptions.push((boundary + 1, mode));
        Ok(())
    }

    /// Resumes a function with suspension points (fuel schedule 11): a fresh
    /// frame of its registers, those live at the record's point read back
    /// from it, the received value and the resumption's kind written where
    /// the point names, and control at the instruction after it.
    fn resume_point(
        &mut self,
        capsule: V,
        body: &verify::Body,
        func: u32,
        closure: V,
        (index, argc, mode, kind, value, caller_dest): (usize, usize, Resume, V, V, u32),
    ) -> Run<()> {
        let point = body.resume.get(index).ok_or_else(type_error)?;
        let registers = body.registers as usize;
        let slots = body.slots as usize;
        let preserved = if body.preserve_args { argc } else { 0 };
        let live = point.registers.len();
        #[cfg(debug_assertions)]
        counts::bump(
            &self.state.counts.suspended_words[1],
            (live + preserved) as u64,
        );
        self.pay_words(live + preserved)?;
        self.ensure_roots(&[capsule, value], None, |_| {
            (registers + preserved) * 8 + 64
        })?;
        let base = self.regs.len();
        self.regs.resize(base + registers + preserved, V::UNDEFINED);
        let bytes = self.state.heap.record_bytes(capsule, K::Suspended)?;
        if bytes.len() != (4 + slots + preserved) * 8 {
            self.regs.truncate(base);
            return Err(type_error());
        }
        let word = |i: usize| {
            V::word(u64::from_le_bytes(
                bytes[i * 8..i * 8 + 8].try_into().unwrap(),
            ))
        };
        for (i, r) in point.registers.iter().enumerate() {
            self.regs[base + r as usize] = word(4 + i);
        }
        for i in 0..preserved {
            self.regs[base + registers + i] = word(4 + slots + i);
        }
        self.regs[base + point.dest as usize] = value;
        self.regs[base + point.mode as usize] = kind;
        let boundary = self.frames.len();
        let mut frame = Frame::new(func, closure, base, base, argc, caller_dest)?;
        frame.pc = point.pc;
        self.frames.push(frame);
        self.resumptions.push((boundary + 1, mode));
        Ok(())
    }

    pub(super) fn push_with_delivery(
        &mut self,
        delivery: Delivery,
        keep: [V; 2],
        push: impl FnOnce(&mut Self) -> Run<()>,
    ) -> Run<()> {
        let [a, b, c, d] = delivery.roots();
        let live = [a, b, c, d, keep[0], keep[1]];
        self.ensure_roots(&live, None, |_| Delivery::BYTES)?;
        self.deliveries.push((self.frames.len() + 1, delivery));
        let result = push(self);
        if result.is_err() {
            self.deliveries.pop();
        }
        result
    }

    pub(super) fn take_delivery(&mut self) -> Option<Delivery> {
        if self
            .deliveries
            .last()
            .is_some_and(|(depth, _)| *depth == self.frames.len())
        {
            self.deliveries.pop().map(|(_, delivery)| delivery)
        } else {
            None
        }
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
        // From fuel schedule 6 a result is made with its final shape in one
        // record, debited a unit a field.
        if self.fuel_version() >= 6
            && !self.seeded(counts::Seed::IteratorResult)
            && !self.state.shapes.full()
        {
            let shape = match self.iterator_result_shape {
                Some(shape) => shape,
                None => {
                    let value = self.transition(shape::ShapeId(0), b"value")?;
                    self.transition(value, b"done")?
                }
            };
            if shape != shape::DICTIONARY {
                self.iterator_result_shape = Some(shape);
                self.spend(2)?;
                let pairs = [V::UNDEFINED, value, V::UNDEFINED, V::bool(done)];
                let result = self.pack_object(shape, &pairs, None)?;
                // Callers allocate again before they store the result.
                self.root(result)?;
                return Ok(result);
            }
        }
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
