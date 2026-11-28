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
            Self::Constructor {
                ctor,
                target,
                receiver,
                arguments,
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
    pub(super) fn suspend(&mut self, resume_dest: V) -> Run<V> {
        let frame = self.frames.last().ok_or_else(type_error)?;
        let (base, pc, argc) = (frame.base, frame.pc, frame.argc);
        let closure = if frame.closure == V::UNDEFINED {
            // A host export enters by function index. Its first suspension
            // materializes the closure that a continuation can name.
            let func = V::number(f64::from(frame.func));
            let closure = self.record(K::Closure, &[func], None)?;
            self.root(closure)?;
            closure
        } else {
            self.kind(frame.closure, K::Closure)?;
            frame.closure
        };
        let terms = self.regs.len() - base;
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
        words.extend_from_slice(&self.regs[base..]);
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
        self.check_frame_limit()?;
        self.count_call(counts::RESUME);
        #[cfg(debug_assertions)]
        counts::bump(&self.state.counts.frames, 1);
        self.kind(capsule, K::Suspended)?;
        let closure = self.word(capsule, K::Suspended, 0)?;
        let func = self.function(closure)?;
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
        self.frames.push(Frame {
            argc,
            func,
            pc: pc as u32,
            base,
            closure,
            dest: caller_dest,
            iterator_result: false,
        });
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
        if self.fuel_version() >= 6 && !self.rewrites() && !self.state.shapes.full() {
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
