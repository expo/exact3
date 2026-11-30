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
        let frame = *self.frames.last().ok_or_else(type_error)?;
        if frame.in_place() {
            let capsule = V::handle(K::Suspended, frame.capsule_id());
            // G1 in-place suspension: register window already lives inside `capsule[4..]`.
            self.state
                .heap
                .set_word(capsule, 1, V::number(frame.pc.into()))?;
            self.state.heap.set_word(capsule, 3, resume_dest)?;
            return Ok(capsule);
        }
        let (base, pc, argc, func) = (frame.base(), frame.pc, frame.argc(), frame.func);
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
        // The frame's own registers, and its kept arguments: the file may
        // run past them when the frame's window began at its caller's
        // arguments (fuel schedule 8).
        let body = &self.program_ref()?.functions[func as usize];
        let saved = if body.preserve_args { argc } else { 0 };
        let end = (base + body.registers as usize + saved).min(self.regs.len());
        let terms = end - base;
        #[cfg(debug_assertions)]
        counts::bump(&self.state.counts.suspended_words[0], terms as u64);
        self.spend(terms as u64)?;
        let total = 4 + terms;
        if self.alloc_variant & VARIANT_REUSE_SUSPENDED != 0 {
            let reusable = self.deliveries.last().and_then(|&(depth, ref d)| {
                (depth == self.frames.len())
                    .then_some(match *d {
                        Delivery::Generator(g) => Some((g, K::Generator)),
                        Delivery::AsyncGenerator { generator, .. } => {
                            Some((generator, K::AsyncGenerator))
                        }
                        _ => None,
                    })
                    .flatten()
            });
            if let Some((gen_v, gen_kind)) = reusable {
                let prev = self.word(gen_v, gen_kind, 1)?;
                if prev.handle_id(K::Suspended).is_some() {
                    if total <= 64 {
                        let mut words = [V::UNDEFINED; 64];
                        words[0] = closure;
                        words[1] = V::number(pc.into());
                        words[2] = V::number(argc as f64);
                        words[3] = resume_dest;
                        words[4..total].copy_from_slice(&self.regs[base..end]);
                        if self
                            .state
                            .heap
                            .overwrite_words(prev, K::Suspended, &words[..total])?
                        {
                            return Ok(prev);
                        }
                    } else {
                        let mut words = Vec::with_capacity(total);
                        words.push(closure);
                        words.push(V::number(pc.into()));
                        words.push(V::number(argc as f64));
                        words.push(resume_dest);
                        words.extend_from_slice(&self.regs[base..end]);
                        if self
                            .state
                            .heap
                            .overwrite_words(prev, K::Suspended, &words)?
                        {
                            return Ok(prev);
                        }
                    }
                }
            }
        }
        self.reserve(terms * 8)?;
        if total <= 64 {
            let mut words = [V::UNDEFINED; 64];
            words[0] = closure;
            words[1] = V::number(pc.into());
            words[2] = V::number(argc as f64);
            words[3] = resume_dest;
            words[4..total].copy_from_slice(&self.regs[base..end]);
            self.record(K::Suspended, &words[..total], None)
        } else {
            let mut words = Vec::with_capacity(total);
            words.push(closure);
            words.push(V::number(pc.into()));
            words.push(V::number(argc as f64));
            words.push(resume_dest);
            words.extend_from_slice(&self.regs[base..end]);
            self.record(K::Suspended, &words, None)
        }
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
        let (closure, pc, argc, dest, terms) = {
            let bytes = self.state.heap.record_bytes(capsule, K::Suspended)?;
            let n = bytes.len() / 8;
            if n < 4 {
                return Err(type_error());
            }
            let closure = heap::word_at(bytes, 0)?;
            let pc = Self::index(heap::word_at(bytes, 1)?).ok_or_else(type_error)?;
            let argc = Self::index(heap::word_at(bytes, 2)?).ok_or_else(type_error)?;
            let dest = Self::index(heap::word_at(bytes, 3)?);
            (closure, pc, argc, dest, n - 4)
        };
        let func = self.function(closure)?;
        if self.alloc_variant & VARIANT_G1_IN_PLACE != 0 {
            if let Some(cap_id) = capsule.handle_id(K::Suspended) {
                let body = &self.program_ref()?.functions[func as usize];
                let need = body.registers as usize + if body.preserve_args { argc } else { 0 };
                let ok_in_place = terms >= need
                    && dest.is_none_or(|d| d < terms)
                    && (cap_id as usize) < Frame::MAX_INDEX
                    && self.regs.len() < Frame::MAX_INDEX
                    && argc < Frame::MAX_INDEX
                    && self.state.heap.entries[cap_id as usize].storage() != heap::STORAGE_SHARED;
                if ok_in_place {
                    self.ensure_fixed(&[capsule, value], 64)?;
                    if let Some(dest) = dest {
                        self.state.heap.suspended_regs_mut(cap_id)[dest] = value;
                    }
                    let boundary = self.frames.len();
                    let mut frame = Frame::new_in_place(
                        func,
                        closure,
                        cap_id,
                        self.regs.len() as u32,
                        argc as u32,
                        caller_dest,
                    );
                    frame.pc = pc as u32;
                    self.frames.push(frame);
                    self.resumptions.push((boundary + 1, mode));
                    self.aux_charge += 16;
                    return Ok(());
                }
            }
        }
        #[cfg(debug_assertions)]
        counts::bump(&self.state.counts.suspended_words[1], terms as u64);
        self.spend(terms as u64)?;
        self.ensure_fixed(&[capsule, value], terms * 8 + 64)?;
        let base = self.regs.len();
        self.regs.reserve(terms);
        if let Some(cap_id) = capsule.handle_id(K::Suspended) {
            if self.state.heap.entries[cap_id as usize].storage() != heap::STORAGE_SHARED {
                self.regs
                    .extend_from_slice(self.state.heap.suspended_regs(cap_id));
            } else {
                let bytes = self.state.heap.record_bytes(capsule, K::Suspended)?;
                for chunk in bytes[32..].chunks_exact(8) {
                    self.regs
                        .push(V::word(u64::from_le_bytes(chunk.try_into().unwrap())));
                }
            }
        } else {
            return Err(type_error());
        }
        if let Some(dest) = dest {
            self.regs[base + dest] = value;
        }
        let boundary = self.frames.len();
        let mut frame = Frame::new(func, closure, base, base, argc, caller_dest)?;
        frame.pc = pc as u32;
        self.frames.push(frame);
        self.resumptions.push((boundary + 1, mode));
        self.aux_charge += 16;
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
        self.aux_charge += Delivery::BYTES;
        let result = push(self);
        if result.is_err() {
            self.deliveries.pop();
            self.aux_charge -= Delivery::BYTES;
        }
        result
    }

    pub(super) fn take_delivery(&mut self) -> Option<Delivery> {
        if self
            .deliveries
            .last()
            .is_some_and(|(depth, _)| *depth == self.frames.len())
        {
            self.aux_charge -= Delivery::BYTES;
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

    /// Fast `{value, done}` allocation for in-loop generator yield when
    /// `iterator_result_shape` is already cached (avoids root-stack churn).
    #[inline]
    pub(crate) fn iterator_result_fast(&mut self, value: V, done: bool) -> Run<V> {
        if let Some(shape) = self.iterator_result_shape {
            if self.fuel_version() >= 6 && !self.seeded(counts::Seed::IteratorResult) {
                self.spend(2)?;
                return self.record(
                    K::Object,
                    &[V::number(shape.0 as f64), value, V::bool(done)],
                    None,
                );
            }
        }
        let keep = self.roots.len();
        let out = self.iterator_result(value, done);
        self.roots.truncate(keep);
        out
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
                let result = self.record(
                    K::Object,
                    &[V::number(shape.0 as f64), value, V::bool(done)],
                    None,
                )?;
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
