use super::*;
use exact_js_builtins_core::Group;
use exact_js_builtins_core::Operation as Op;
use exact_js_vm_api::bytecode::{SUSPEND_AWAIT, SUSPEND_DELEGATE, SUSPEND_FORWARD, SUSPEND_START};
use heap::type_error;
use seam::Key;
use suspension::{Delivery, Pause, Resume, Segment};
use vm::Control;

const GENERATOR_FUNCTION_PROTOTYPE: u32 = (1 << 18) | 1;
const GENERATOR_PROTOTYPE: u32 = (1 << 18) | 2;
pub(super) const ITERATOR_PROTOTYPE: u32 = (1 << 18) | 3;
const PARKED: V = V::int(0);
const RUNNING: V = V::int(1);
const DONE: V = V::int(2);
/// The kind a delegation point's resumption writes when its generic route,
/// a call of the iterator's `next`, is to run.
const UNDELEGATED: V = V::int(3);
/// A delegation chain stands for at most as many generators as frames.
pub(super) const CHAIN: usize = vm::FRAME_LIMIT;

impl Realm {
    pub(super) fn iterator_prototype(&mut self, asynchronous: bool) -> Run<V> {
        let identity_key = ITERATOR_PROTOTYPE + 4 * u32::from(asynchronous);
        if let Some(&proto) = self.state.intrinsics.get(&identity_key) {
            return Ok(proto);
        }
        let object = self.empty_object()?;
        self.root(object)?;
        let identity = V::builtin("global", b"\0iteratorIdentity").ok_or_else(type_error)?;
        let (symbol, name) = if asynchronous {
            (
                b"asyncIterator".as_slice(),
                b"[Symbol.asyncIterator]".as_slice(),
            )
        } else {
            (b"iterator".as_slice(), b"[Symbol.iterator]".as_slice())
        };
        self.install_symbol_method(object, symbol, identity, name)?;
        if !asynchronous {
            self.install_core_members(object, "iterator-prototype")?;
        }
        self.remember_intrinsic(identity_key, object)?;
        Ok(object)
    }

    fn generator_prototypes(&mut self, asynchronous: bool) -> Run<(V, V)> {
        let family = 4 * u32::from(asynchronous);
        let function_key = GENERATOR_FUNCTION_PROTOTYPE + family;
        let generator_key = GENERATOR_PROTOTYPE + family;
        if let Some(&function) = self.state.intrinsics.get(&function_key) {
            let generator = self
                .state
                .intrinsics
                .get(&generator_key)
                .copied()
                .ok_or_else(type_error)?;
            return Ok((function, generator));
        }
        let parent = self.function_prototype()?;
        let function = self.empty_object()?;
        self.root(function)?;
        self.set_direct_proto(function, parent)?;
        let (function_name, generator_name, group) = if asynchronous {
            (
                b"AsyncGeneratorFunction".as_slice(),
                b"AsyncGenerator".as_slice(),
                "async-generator",
            )
        } else {
            (
                b"GeneratorFunction".as_slice(),
                b"Generator".as_slice(),
                "generator",
            )
        };
        let ctor = self.builtin_function(
            V::builtin("global", b"Function").ok_or_else(type_error)?,
            function_name,
            1,
        )?;
        self.root(ctor)?;
        self.set_direct_proto(ctor, self.state.function_ctor)?;
        self.named_flags(ctor, b"prototype", function, 0)?;
        self.named_flags(function, b"constructor", ctor, 4)?;
        let parent = self.iterator_prototype(asynchronous)?;
        let generator = self.empty_object()?;
        self.root(generator)?;
        self.set_direct_proto(generator, parent)?;
        self.install_core_members(generator, group)?;
        self.named_flags(generator, b"constructor", function, 4)?;
        self.named_flags(function, b"prototype", generator, 4)?;
        for (object, name) in [(function, function_name), (generator, generator_name)] {
            let key = self.well_known_symbol(b"toStringTag")?;
            let value = self.text(name)?;
            self.root(value)?;
            self.store_property(object, key, value)?;
            let (slot, _) = self
                .property(object, Key::Word(key))?
                .ok_or_else(type_error)?;
            self.set_flags(object, slot, 4)?;
        }
        self.remember_intrinsic(generator_key, generator)?;
        self.remember_intrinsic(function_key, function)?;
        Ok((function, generator))
    }

    pub(super) fn generator_function(&mut self, closure: V, asynchronous: bool) -> Run<V> {
        let (function_proto, generator_proto) = self.generator_prototypes(asynchronous)?;
        let prototype = self.empty_object()?;
        self.root(prototype)?;
        self.set_direct_proto(prototype, generator_proto)?;
        self.set_direct_proto(closure, function_proto)?;
        self.named_flags(closure, b"prototype", prototype, 1)?;
        Ok(closure)
    }

    pub(super) fn generator_start(&mut self, asynchronous: bool, host: &mut dyn Host) -> Run<V> {
        let closure = self.frames.last().ok_or_else(type_error)?.closure;
        let prototype = self.get_value(closure, Key::Name(b"prototype"), host)?;
        let prototype = if prototype.is_object() {
            prototype
        } else {
            self.generator_prototypes(asynchronous)?.1
        };
        self.root(prototype)?;
        let frame = self.suspend(V::UNDEFINED)?;
        if asynchronous {
            self.record(
                K::AsyncGenerator,
                &[PARKED, frame, prototype, V::UNDEFINED, V::UNDEFINED],
                None,
            )
        } else {
            self.record(K::Generator, &[PARKED, frame, prototype], None)
        }
    }

    /// A synchronous generator's suspension point (fuel schedule 11). The
    /// start makes the generator and its state record and returns the
    /// generator; a yield writes the registers live where it resumes into
    /// that record, in place, and returns its value to `next`.
    pub(super) fn suspend_at(
        &mut self,
        [a, b, c]: [u32; 3],
        index: u32,
        kind: u32,
        host: &mut dyn Host,
    ) -> Run<Control> {
        let base = self.frames.last().ok_or_else(type_error)?.base();
        let value = self.regs[base + c as usize];
        if kind == SUSPEND_DELEGATE {
            return self.delegate_at(a, b, value, index);
        }
        if kind == SUSPEND_AWAIT {
            // An async function's frame is resumed by a job from the record
            // its reaction holds, so each await makes one.
            self.resumption()?;
            let value = self.await_resolved(value, host)?;
            self.root(value)?;
            let capsule = self.state_record()?;
            self.save_point(capsule, index, false, true)?;
            self.pause = Some((capsule, Pause::Await));
            return Ok(Control::Return(value));
        }
        if kind == SUSPEND_START {
            let closure = self.frame_closure()?;
            let prototype = self.get_value(closure, Key::Name(b"prototype"), host)?;
            let prototype = if prototype.is_object() {
                prototype
            } else {
                self.generator_prototypes(false)?.1
            };
            self.root(prototype)?;
            let capsule = self.state_record()?;
            self.save_point(capsule, 0, true, true)?;
            return self
                .record(K::Generator, &[PARKED, capsule, prototype], None)
                .map(Control::Return);
        }
        let (outer, generator) = self.running_generator()?;
        let capsule = self.word(generator, K::Generator, 1)?;
        // The result is made, and the registers saved, before the delivery
        // is consumed, so a throw from either still completes the generator.
        // The frame then returns as any call does.
        let result = if kind == SUSPEND_FORWARD {
            value
        } else {
            self.iterator_result(value, false)?
        };
        self.save_point(capsule, index, false, false)?;
        if kind == SUSPEND_FORWARD && outer != generator {
            // A result passed up from another iterator may be read: each
            // generator delegating to this one resumes at its delegation
            // point with it, reads it and passes it up in turn. A result
            // made here is read by none of them observably, so it goes
            // straight to the caller.
            let parent = self.delegator(outer, generator)?;
            self.take_delivery();
            self.state.heap.set_word(generator, 0, PARKED)?;
            let frame = self.pop();
            self.delegating.pop();
            let next = V::int(Resume::Next as i32);
            self.push_generator(parent, Resume::Next, next, result, frame.dest, outer)?;
            self.frames
                .last_mut()
                .unwrap()
                .set_iterator_result(frame.iterator_result());
            return Ok(Control::Next);
        }
        self.take_delivery();
        self.park_chain(outer, generator)?;
        Ok(Control::Return(result))
    }

    /// The running frame's generator, and the generator whose `next` was
    /// called for it: itself, or one delegating to it.
    fn running_generator(&self) -> Run<(V, V)> {
        self.resumption()?;
        match self.deliveries.last() {
            Some((depth, delivery)) if *depth == self.frames.len() => match *delivery {
                Delivery::Generator(generator) => Ok((generator, generator)),
                Delivery::Delegated { outer, inner } => Ok((outer, inner)),
                _ => Err(type_error()),
            },
            _ => Err(type_error()),
        }
    }

    /// A delegation point: when the iterator is a suspended generator of
    /// this realm and `next` is the realm's own, this generator suspends
    /// here and the iterator, or the generator it delegates to in turn,
    /// resumes in its place for the same caller, as `next` called from this
    /// point would. Otherwise the generic route runs.
    fn delegate_at(&mut self, a: u32, b: u32, iterator: V, index: u32) -> Run<Control> {
        let frame = self.frames.last().ok_or_else(type_error)?;
        let (base, func) = (frame.base(), frame.func);
        let (next, received) = (self.regs[base + a as usize], self.regs[base + b as usize]);
        let program = self.program()?;
        let point = program.functions[func as usize]
            .resume
            .get(index as usize)
            .ok_or_else(type_error)?;
        let own_next = self
            .builtin_identity(next)?
            .unwrap_or(next)
            .core_operation()
            == Some((Group::Generator, Op::Next));
        // Near the frame limit the generic route runs, so its call of
        // `next` meets the limit where the specification's would.
        if point.delegate.is_none()
            || !own_next
            || !self.kind_matches(iterator, K::Generator)
            || self.word(iterator, K::Generator, 0)? != PARKED
            || self.frames.len() + self.delegating.len() + 1 >= vm::FRAME_LIMIT
        {
            self.regs[base + a as usize] = received;
            self.regs[base + b as usize] = UNDELEGATED;
            return Ok(Control::Next);
        }
        let (outer, generator) = self.running_generator()?;
        let capsule = self.word(generator, K::Generator, 1)?;
        self.save_point(capsule, index, false, false)?;
        self.take_delivery();
        let frame = self.pop();
        self.delegating.push(generator);
        if let Err(error) = self.next_through(iterator, received, frame.dest, outer) {
            self.delegating.pop();
            return Err(error);
        }
        self.frames
            .last_mut()
            .unwrap()
            .set_iterator_result(frame.iterator_result());
        Ok(Control::Next)
    }

    /// A generator's status and state record, with one table lookup.
    fn generator_state(&self, generator: V) -> Run<(V, V)> {
        let bytes = self.state.heap.record_bytes(generator, K::Generator)?;
        Ok((heap::word_at(bytes, 0)?, heap::word_at(bytes, 1)?))
    }

    /// The generator `generator` delegates to, when it is suspended at a
    /// delegation point.
    fn delegate_of(&self, generator: V) -> Run<Option<V>> {
        let (_, capsule) = self.generator_state(generator)?;
        Ok(self.capsule_point(capsule)?.1)
    }

    /// Whether a state record is at its generator's start, and the iterator
    /// its generator delegates to when it is at a delegation point.
    fn capsule_point(&self, capsule: V) -> Run<(bool, Option<V>)> {
        if capsule.handle_id(K::Suspended).is_none() {
            return Ok((false, None));
        }
        let bytes = self.state.heap.record_bytes(capsule, K::Suspended)?;
        let start = heap::word_at(bytes, 3)? == V::UNDEFINED;
        let func = self.function(heap::word_at(bytes, 0)?)?;
        let Some(index) = Self::index(heap::word_at(bytes, 1)?) else {
            return Ok((start, None));
        };
        let body = &self.program_ref()?.functions[func as usize];
        match body.resume.get(index).and_then(|point| point.delegate) {
            Some(slot) => Ok((start, Some(heap::word_at(bytes, 4 + slot as usize)?))),
            None => Ok((start, None)),
        }
    }

    /// One step of a walk along a delegation chain, its `step`th: the
    /// instruction's own unit covers the first four, and each four after
    /// are paid for before the first of them is taken, so a walk checks
    /// fuel every four generators however long the chain.
    fn chain_step(&mut self, step: usize) -> Run<()> {
        if step != 0 && step.is_multiple_of(4) {
            self.spend(1)?;
        }
        self.doing(1);
        Ok(())
    }

    /// The generator delegating to `inner`: the one suspended last for the
    /// running frame, in one step whatever the chain's length. Should that
    /// one not delegate to `inner`, the chain is walked from `outer` down.
    fn delegator(&mut self, outer: V, inner: V) -> Run<V> {
        let listed = !self.seeded(counts::Seed::DelegatorWalked);
        if let Some(&last) = self.delegating.last().filter(|_| listed) {
            if self.delegate_of(last).ok().flatten() == Some(inner) {
                return Ok(last);
            }
        }
        let mut at = outer;
        for step in 0..CHAIN {
            self.chain_step(step)?;
            match self.delegate_of(at)? {
                Some(next) if next == inner => return Ok(at),
                Some(next) => at = next,
                None => break,
            }
        }
        Err(type_error())
    }

    /// The function and resumption point of a generator suspended at a point.
    fn suspended_at(&self, generator: V) -> Run<(u32, u32)> {
        let (_, capsule) = self.generator_state(generator)?;
        let bytes = self.state.heap.record_bytes(capsule, K::Suspended)?;
        let func = self.function(heap::word_at(bytes, 0)?)?;
        let index = Self::index(heap::word_at(bytes, 1)?).ok_or_else(type_error)?;
        let point = self.program_ref()?.functions[func as usize]
            .resume
            .get(index)
            .ok_or_else(type_error)?;
        Ok((func, point.pc))
    }

    /// The function and resumption point of each generator delegating to
    /// `inner` from `outer` down, the nearest to `inner` first and at most
    /// `most` of them: where their frames would stand in an error's stack.
    /// They are the last of the first `suspended` generators suspended for
    /// running frames, read a step a line, and `suspended` leaves counting
    /// those before this chain. Should those not be this chain, it is
    /// walked from `outer` down.
    pub(super) fn delegators(
        &mut self,
        outer: V,
        inner: V,
        most: usize,
        suspended: &mut usize,
    ) -> Run<Vec<(u32, u32)>> {
        let mut lines = Vec::with_capacity(most);
        if self.seeded(counts::Seed::DelegatorWalked) {
            *suspended = 0;
        }
        let (mut before, mut to) = (*suspended, inner);
        while to != outer && lines.len() < most {
            let listed = before.checked_sub(1).map(|i| self.delegating[i]);
            let Some(at) = listed.filter(|&at| self.delegate_of(at).ok().flatten() == Some(to))
            else {
                *suspended = 0;
                return self.delegators_walked(outer, inner, most);
            };
            lines.push(self.suspended_at(at)?);
            (before, to) = (before - 1, at);
        }
        *suspended = before;
        Ok(lines)
    }

    fn delegators_walked(&mut self, outer: V, inner: V, most: usize) -> Run<Vec<(u32, u32)>> {
        let mut nearest = std::collections::VecDeque::with_capacity(most + 1);
        let mut at = outer;
        for step in 0..CHAIN {
            if at == inner {
                return Ok(nearest.into_iter().rev().collect());
            }
            self.chain_step(step)?;
            nearest.push_back(self.suspended_at(at)?);
            if nearest.len() > most {
                nearest.pop_front();
            }
            at = self.delegate_of(at)?.ok_or_else(type_error)?;
        }
        Err(type_error())
    }

    /// Parks `inner` and every generator delegating to it from `outer` down.
    fn park_chain(&mut self, outer: V, inner: V) -> Run<()> {
        let mut at = outer;
        for levels in 0..CHAIN {
            self.chain_step(levels)?;
            self.state.heap.set_word(at, 0, PARKED)?;
            if at == inner {
                let kept = self.delegating.len().saturating_sub(levels);
                self.delegating.truncate(kept);
                return Ok(());
            }
            at = self.delegate_of(at)?.ok_or_else(type_error)?;
        }
        Err(type_error())
    }

    /// `next(value)` for `outer`'s caller on `generator`: through each
    /// generator suspended at a delegation point to a parked generator,
    /// the innermost resumes; one whose iterator is no longer parked resumes
    /// at that point on its generic route instead, so its `next` call
    /// answers as the specification's would. Each generator on the way runs.
    fn next_through(&mut self, generator: V, value: V, dest: u32, outer: V) -> Run<()> {
        let mut chain = Vec::new();
        let (mut at, mut capsule) = (generator, self.generator_state(generator)?.1);
        let mut kind = V::int(Resume::Next as i32);
        while let (_, Some(inner)) = self.capsule_point(capsule)? {
            // Two steps a generator: this one, and the one that marks it
            // running once the innermost has resumed, which so cannot fail.
            self.chain_step(2 * chain.len())?;
            self.chain_step(2 * chain.len() + 1)?;
            let (status, record) = self.generator_state(inner)?;
            // The generic route stacks a frame for each generator of the
            // chain; where the next would pass the frame limit, the one
            // reached resumes on its generic route and its call meets it.
            let depth = self.frames.len() + self.delegating.len() + chain.len() + 1;
            if status != PARKED || depth >= vm::FRAME_LIMIT {
                kind = UNDELEGATED;
                break;
            }
            chain.push(at);
            (at, capsule) = (inner, record);
        }
        let suspended = self.delegating.len();
        self.delegating.extend(&chain);
        let pushed = self.push_point_for(at, capsule, Resume::Next, kind, value, dest, outer);
        if let Err(error) = pushed {
            self.delegating.truncate(suspended);
            return Err(error);
        }
        for generator in chain {
            self.state.heap.set_word(generator, 0, RUNNING)?;
        }
        Ok(())
    }

    /// Resumes `generator`'s frame for `outer`'s caller.
    fn push_generator(
        &mut self,
        generator: V,
        mode: Resume,
        kind: V,
        value: V,
        dest: u32,
        outer: V,
    ) -> Run<()> {
        let frame = self.generator_state(generator)?.1;
        self.push_point_for(generator, frame, mode, kind, value, dest, outer)
    }

    /// Resumes `generator`'s frame from its state record `frame`.
    #[allow(clippy::too_many_arguments)]
    fn push_point_for(
        &mut self,
        generator: V,
        frame: V,
        mode: Resume,
        kind: V,
        value: V,
        dest: u32,
        outer: V,
    ) -> Run<()> {
        let delivery = if generator == outer {
            Delivery::Generator(generator)
        } else {
            Delivery::Delegated {
                outer,
                inner: generator,
            }
        };
        self.push_with_delivery(delivery, [frame, value], |r| {
            r.push_point(frame, mode, kind, value, dest)
        })?;
        if let Err(error) = self.state.heap.set_word(generator, 0, RUNNING) {
            self.take_delivery();
            self.pop();
            return Err(error);
        }
        Ok(())
    }

    /// A delegated generator's completion: it is done, and the generator
    /// delegating to it resumes at its delegation point with `result`, or,
    /// for a throw, from there.
    pub(super) fn delegation_completed(
        &mut self,
        outer: V,
        inner: V,
        result: V,
        dest: u32,
        iterator_result: bool,
    ) -> Run<()> {
        let parent = self.delegator(outer, inner)?;
        self.complete_generator(inner)?;
        self.delegating.pop();
        self.push_generator(
            parent,
            Resume::Next,
            V::int(Resume::Next as i32),
            result,
            dest,
            outer,
        )?;
        self.frames
            .last_mut()
            .unwrap()
            .set_iterator_result(iterator_result);
        Ok(())
    }

    /// Pays a unit for each word a suspension or resumption moves, in
    /// batches of at most 4,096, before it moves any.
    pub(super) fn pay_words(&mut self, words: usize) -> Run<()> {
        let mut left = words;
        while left > 0 {
            let batch = left.min(4096);
            self.spend(batch as u64)?;
            #[cfg(debug_assertions)]
            work::observe(&self.work_reading, self.state.fuel, batch);
            left -= batch;
        }
        Ok(())
    }

    /// A state record for the running frame, sized for the most registers
    /// any of its points restores and its kept arguments.
    fn state_record(&mut self) -> Run<V> {
        let closure = self.frame_closure()?;
        let frame = self.frames.last().ok_or_else(type_error)?;
        let (func, argc) = (frame.func, frame.argc());
        let program = self.program()?;
        let body = &program.functions[func as usize];
        let preserved = if body.preserve_args { argc } else { 0 };
        let mut fields = vec![V::UNDEFINED; 4 + body.slots as usize + preserved];
        fields[0] = closure;
        fields[1] = V::int(0);
        fields[2] = V::number(argc as f64);
        let capsule = self.record(K::Suspended, &fields, None)?;
        self.root(capsule)?;
        Ok(capsule)
    }

    /// Writes the running frame's registers live at point `index` into its
    /// state record, clearing the record's other register words, so the
    /// record keeps nothing a resumption would not read; and, into a record
    /// just made, the kept arguments.
    fn save_point(&mut self, capsule: V, index: u32, start: bool, made: bool) -> Run<()> {
        // The capsule is the one this frame was made from (`resume_point`),
        // or at the start the one just made for it.
        let frame = self.frames.last().ok_or_else(type_error)?;
        let (base, func, argc) = (frame.base(), frame.func, frame.argc());
        let program = self.program()?;
        let body = &program.functions[func as usize];
        let point = body.resume.get(index as usize).ok_or_else(type_error)?;
        let live = point.registers.len();
        let preserved = if made && body.preserve_args { argc } else { 0 };
        #[cfg(debug_assertions)]
        counts::bump(
            &self.state.counts.suspended_words[0],
            (live + preserved) as u64,
        );
        self.pay_words(live + preserved)?;
        let slots = body.slots as usize;
        let kept = base + body.registers as usize;
        let kept = self
            .regs
            .get(kept..kept + preserved)
            .ok_or_else(type_error)?;
        let dest = if start {
            V::UNDEFINED
        } else {
            V::int(point.dest as i32)
        };
        let regs = &self.regs;
        // The point's index, the argument count and the received value's
        // register, then the live registers, the rest cleared, and at the
        // start the kept arguments.
        let values = [V::int(index as i32), V::number(argc as f64), dest]
            .into_iter()
            .chain(point.registers.iter().map(|r| regs[base + r as usize]))
            .chain(std::iter::repeat_n(V::UNDEFINED, slots - live))
            .chain(kept.iter().copied());
        self.state
            .heap
            .write_words(capsule, 1, 3 + slots + preserved, values)
    }

    pub(super) fn dispatch_generator(
        &mut self,
        op: Op,
        generator: V,
        value: V,
        dest: u32,
    ) -> Run<Option<V>> {
        let mode = match op {
            Op::Next => Resume::Next,
            Op::GeneratorReturn => Resume::Return,
            Op::GeneratorThrow => Resume::Throw,
            _ => return Err(type_error()),
        };
        let (status, frame) = self.generator_state(generator)?;
        if status == RUNNING {
            return Err(type_error());
        }
        let start = status == PARKED && self.word(frame, K::Suspended, 3)? == V::UNDEFINED;
        if status == DONE || start && mode != Resume::Next {
            self.complete_generator(generator)?;
            return match mode {
                Resume::Next => self.iterator_result(V::UNDEFINED, true).map(Some),
                Resume::Return => self.iterator_result(value, true).map(Some),
                Resume::Throw => {
                    self.thrown = Some(value);
                    Err(Failure::Thrown(self.describe_thrown(value)?.into()))
                }
            };
        }
        if mode == Resume::Next {
            self.next_through(generator, value, dest, generator)?;
        } else {
            let kind = V::int(mode as i32);
            self.push_generator(generator, mode, kind, value, dest, generator)?;
        }
        Ok(None)
    }

    pub(super) fn generator_segment(&mut self, generator: V, segment: Segment) -> Run<V> {
        match segment {
            Segment::Paused {
                frame,
                value,
                kind: Pause::Yield(forward),
            } => {
                self.state.heap.set_word(generator, 1, frame)?;
                self.state.heap.set_word(generator, 0, PARKED)?;
                if forward {
                    Ok(value)
                } else {
                    self.iterator_result(value, false)
                }
            }
            Segment::Returned(value) => {
                self.complete_generator(generator)?;
                self.iterator_result(value, true)
            }
            Segment::Paused { .. } => Err(type_error()),
        }
    }

    pub(super) fn complete_generator(&mut self, generator: V) -> Run<()> {
        self.state.heap.set_word(generator, 1, V::UNDEFINED)?;
        self.state.heap.set_word(generator, 0, DONE)
    }
}
