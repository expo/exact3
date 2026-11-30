use super::*;
use exact_js_builtins_core::Operation as Op;
use heap::type_error;
use suspension::{Delivery, Pause, Resume, Segment};

const FUNCTION_PROTOTYPE: u32 = (1 << 18) | 4;
const PARKED: V = V::int(0);
const BUSY: V = V::int(1);
const ENDED: V = V::int(2);
const FUNCTION_AWAIT: i32 = 9;
const GENERATOR_AWAIT: i32 = 10;
const GENERATOR_YIELD: i32 = 11;
const GENERATOR_COMPLETE: i32 = 12;
const GENERATOR_RETURN: i32 = 13;

impl Realm {
    pub(super) fn async_function(&mut self, closure: V) -> Run<V> {
        let prototype = if let Some(&prototype) = self.state.intrinsics.get(&FUNCTION_PROTOTYPE) {
            prototype
        } else {
            let parent = self.function_prototype()?;
            let prototype = self.empty_object()?;
            self.root(prototype)?;
            self.set_direct_proto(prototype, parent)?;
            let ctor = self.builtin_function(
                V::builtin("global", b"Function").ok_or_else(type_error)?,
                b"AsyncFunction",
                1,
            )?;
            self.root(ctor)?;
            self.set_direct_proto(ctor, self.state.function_ctor)?;
            self.named_flags(ctor, b"prototype", prototype, 0)?;
            self.named_flags(prototype, b"constructor", ctor, 4)?;
            let key = self.well_known_symbol(b"toStringTag")?;
            let label = self.text(b"AsyncFunction")?;
            self.root(label)?;
            self.store_property(prototype, key, label)?;
            let (slot, _) = self
                .property(prototype, seam::Key::Word(key))?
                .ok_or_else(type_error)?;
            self.set_flags(prototype, slot, 4)?;
            self.remember_intrinsic(FUNCTION_PROTOTYPE, prototype)?;
            prototype
        };
        self.kind(closure, K::Closure)?;
        self.set_direct_proto(closure, prototype)?;
        Ok(closure)
    }

    pub(super) fn async_start(&mut self) -> Run<()> {
        let promise = self.promise()?;
        self.root(promise)?;
        self.reserve(16 + Delivery::BYTES)?;
        self.deliveries
            .push((self.frames.len(), Delivery::Async(promise)));
        self.resumptions.push((self.frames.len(), Resume::Next));
        self.aux_charge += Delivery::BYTES + 16;
        Ok(())
    }

    pub(super) fn advance_async(
        &mut self,
        promise: V,
        frame: V,
        mode: Resume,
        value: V,
        host: &mut dyn Host,
    ) -> Run<()> {
        let boundary = self.frames.len();
        let delivery = Delivery::Async(promise);
        self.push_with_delivery(delivery, [frame, value], |r| {
            r.push_suspended(frame, mode, value, 0)
        })?;
        self.run_current(boundary, host)?;
        Ok(())
    }

    pub(super) fn async_segment(
        &mut self,
        promise: V,
        segment: Segment,
        host: &mut dyn Host,
    ) -> Run<V> {
        match segment {
            Segment::Returned(value) => self.settle_js(promise, value, false, host)?,
            Segment::Paused {
                frame,
                value,
                kind: Pause::Await,
            } => {
                self.await_job(FUNCTION_AWAIT, promise, frame, value, host)?;
            }
            Segment::Paused { .. } => return Err(type_error()),
        }
        Ok(promise)
    }

    fn await_job(
        &mut self,
        kind: i32,
        owner: V,
        frame: V,
        value: V,
        host: &mut dyn Host,
    ) -> Run<()> {
        self.root(frame)?;
        self.root(value)?;
        let promise = if matches!(kind, FUNCTION_AWAIT | GENERATOR_AWAIT) {
            value
        } else {
            self.resolved(value, false, host)?
        };
        self.root(promise)?;
        let callback = self.record(K::NativeFn, &[V::int(kind), owner, frame], None)?;
        self.root(callback)?;
        self.react(promise, callback, V::UNDEFINED)
    }

    pub(super) fn dispatch_async_generator(
        &mut self,
        operation: Op,
        generator: V,
        value: V,
        dest: u32,
        host: &mut dyn Host,
    ) -> Run<Option<V>> {
        let promise = self.promise()?;
        self.root(promise)?;
        if !self.kind_matches(generator, K::AsyncGenerator) {
            let error = self.thrown_value("TypeError: incompatible async generator")?;
            self.root(error)?;
            self.settle_js(promise, error, true, host)?;
            return Ok(Some(promise));
        }
        let mode = match operation {
            Op::Next => Resume::Next,
            Op::GeneratorReturn => Resume::Return,
            Op::GeneratorThrow => Resume::Throw,
            _ => return Err(type_error()),
        };
        let tail = self.word(generator, K::AsyncGenerator, 4)?;
        if tail == V::UNDEFINED && self.word(generator, K::AsyncGenerator, 0)? == PARKED {
            let frame = self.word(generator, K::AsyncGenerator, 1)?;
            if mode == Resume::Next
                || mode == Resume::Throw && self.word(frame, K::Suspended, 3)? != V::UNDEFINED
            {
                self.check_frame_limit()?;
            }
        }
        let request = self.record(
            K::AsyncRequest,
            &[V::int(mode as i32), value, promise, V::UNDEFINED],
            None,
        )?;
        if tail == V::UNDEFINED {
            self.state.heap.set_word(generator, 3, request)?;
        } else {
            self.state.heap.set_word(tail, 3, request)?;
        }
        self.state.heap.set_word(generator, 4, request)?;
        self.run_async_queue(generator, promise, dest, host)
    }

    fn run_async_queue(
        &mut self,
        generator: V,
        answer: V,
        dest: u32,
        host: &mut dyn Host,
    ) -> Run<Option<V>> {
        loop {
            let status = self.word(generator, K::AsyncGenerator, 0)?;
            let request = self.word(generator, K::AsyncGenerator, 3)?;
            if request == V::UNDEFINED || status == BUSY {
                return Ok(Some(answer));
            }
            self.spend(1)?;
            let mode = Resume::decode(self.word(request, K::AsyncRequest, 0)?)?;
            let value = self.word(request, K::AsyncRequest, 1)?;
            let frame = self.word(generator, K::AsyncGenerator, 1)?;
            let start = status == PARKED && self.word(frame, K::Suspended, 3)? == V::UNDEFINED;
            if mode == Resume::Return {
                let frame = if start { V::UNDEFINED } else { frame };
                self.state.heap.set_word(generator, 0, BUSY)?;
                if let Err(error) = self.await_job(GENERATOR_RETURN, generator, frame, value, host)
                {
                    self.state.heap.set_word(generator, 0, status)?;
                    return Err(error);
                }
                return Ok(Some(answer));
            }
            if status == ENDED || start && mode == Resume::Throw {
                let reject = mode == Resume::Throw;
                let value = if reject { value } else { V::UNDEFINED };
                self.complete_async_request(generator, value, true, reject, host)?;
            } else {
                self.push_async_generator(generator, frame, mode, value, answer, dest)?;
                if let Err(error) = self.state.heap.set_word(generator, 0, BUSY) {
                    self.take_delivery();
                    self.pop();
                    return Err(error);
                }
                return Ok(None);
            }
        }
    }

    fn push_async_generator(
        &mut self,
        generator: V,
        frame: V,
        mode: Resume,
        value: V,
        answer: V,
        dest: u32,
    ) -> Run<()> {
        let delivery = Delivery::AsyncGenerator { generator, answer };
        self.push_with_delivery(delivery, [frame, value], |r| {
            r.push_suspended(frame, mode, value, dest)
        })
    }

    pub(super) fn async_generator_segment(
        &mut self,
        generator: V,
        segment: Segment,
        host: &mut dyn Host,
    ) -> Run<()> {
        match segment {
            Segment::Returned(value) => {
                self.await_job(GENERATOR_COMPLETE, generator, V::UNDEFINED, value, host)
            }
            Segment::Paused {
                frame,
                value,
                kind: Pause::Await,
            } => self.await_job(GENERATOR_AWAIT, generator, frame, value, host),
            Segment::Paused {
                frame,
                mut value,
                kind: Pause::Yield(forward),
            } => {
                if forward {
                    value = self.get_value(value, seam::Key::Name(b"value"), host)?;
                }
                self.await_job(GENERATOR_YIELD, generator, frame, value, host)
            }
        }
    }

    pub(super) fn reject_async_generator(
        &mut self,
        generator: V,
        answer: V,
        dest: u32,
        thrown: V,
        host: &mut dyn Host,
    ) -> Run<Option<V>> {
        self.complete_async_request(generator, thrown, true, true, host)?;
        self.run_async_queue(generator, answer, dest, host)
    }

    pub(super) fn async_generator_job(
        &mut self,
        tag: usize,
        callback: V,
        value: V,
        reject: bool,
        host: &mut dyn Host,
    ) -> Run<()> {
        let boundary = self.frames.len();
        let generator = self.word(callback, K::NativeFn, 1)?;
        let frame = self.word(callback, K::NativeFn, 2)?;
        let mode = if reject { Resume::Throw } else { Resume::Next };
        match tag as i32 {
            GENERATOR_AWAIT => {
                self.push_async_generator(generator, frame, mode, value, V::UNDEFINED, 0)?
            }
            GENERATOR_YIELD if reject => {
                self.push_async_generator(generator, frame, Resume::Throw, value, V::UNDEFINED, 0)?;
            }
            GENERATOR_YIELD => {
                self.state.heap.set_word(generator, 1, frame)?;
                self.complete_async_request(generator, value, false, false, host)?;
                self.run_async_queue(generator, V::UNDEFINED, 0, host)?;
            }
            GENERATOR_RETURN if frame != V::UNDEFINED => {
                let mode = if reject {
                    Resume::Throw
                } else {
                    Resume::Return
                };
                self.push_async_generator(generator, frame, mode, value, V::UNDEFINED, 0)?;
            }
            GENERATOR_RETURN | GENERATOR_COMPLETE => {
                self.complete_async_request(generator, value, true, reject, host)?;
                self.run_async_queue(generator, V::UNDEFINED, 0, host)?;
            }
            _ => return Err(type_error()),
        }
        if self.frames.len() > boundary {
            self.run_current(boundary, host)?;
        }
        Ok(())
    }

    fn complete_async_request(
        &mut self,
        generator: V,
        value: V,
        done: bool,
        reject: bool,
        host: &mut dyn Host,
    ) -> Run<()> {
        self.root(value)?;
        let request = self.word(generator, K::AsyncGenerator, 3)?;
        let promise = self.word(request, K::AsyncRequest, 2)?;
        self.root(promise)?;
        let next = self.word(request, K::AsyncRequest, 3)?;
        let result = if reject {
            value
        } else {
            self.iterator_result(value, done)?
        };
        self.state.heap.set_word(generator, 3, next)?;
        if next == V::UNDEFINED {
            self.state.heap.set_word(generator, 4, V::UNDEFINED)?;
        }
        if done {
            self.state.heap.set_word(generator, 1, V::UNDEFINED)?;
        }
        self.state
            .heap
            .set_word(generator, 0, if done { ENDED } else { PARKED })?;
        self.settle_js(promise, result, reject, host)
    }
}
