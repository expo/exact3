use super::*;
use exact_js_builtins_core::Operation as Op;
use heap::type_error;
use suspension::{Pause, Resume, Segment};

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

    pub(super) fn async_start(&mut self, host: &mut dyn Host) -> Run<V> {
        let promise = self.promise()?;
        self.root(promise)?;
        let frame = self.suspend(V::UNDEFINED)?;
        self.root(frame)?;
        self.advance_async(promise, frame, Resume::Next, V::UNDEFINED, host)?;
        Ok(promise)
    }

    pub(super) fn advance_async(
        &mut self,
        promise: V,
        frame: V,
        mode: Resume,
        value: V,
        host: &mut dyn Host,
    ) -> Run<()> {
        match self.resume_frame(frame, mode, value, host) {
            Ok(Segment::Returned(value)) => {
                self.root(value)?;
                self.settle_js(promise, value, false, host)
            }
            Ok(Segment::Paused {
                frame,
                value,
                kind: Pause::Await,
            }) => self.await_job(FUNCTION_AWAIT, promise, frame, value, host),
            Ok(Segment::Paused { .. }) => Err(type_error()),
            Err(Failure::Thrown(message)) => {
                let error = self.thrown_value(&message)?;
                self.root(error)?;
                self.settle_js(promise, error, true, host)
            }
            Err(error) => Err(error),
        }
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

    pub(super) fn async_generator_method(
        &mut self,
        operation: Op,
        generator: V,
        value: V,
        host: &mut dyn Host,
    ) -> Run<V> {
        let promise = self.promise()?;
        self.root(promise)?;
        if !self.kind_matches(generator, K::AsyncGenerator) {
            let error = self.thrown_value("TypeError: incompatible async generator")?;
            self.root(error)?;
            self.settle_js(promise, error, true, host)?;
            return Ok(promise);
        }
        let mode = match operation {
            Op::Next => Resume::Next,
            Op::GeneratorReturn => Resume::Return,
            Op::GeneratorThrow => Resume::Throw,
            _ => return Err(type_error()),
        };
        let request = self.record(
            K::AsyncRequest,
            &[V::int(mode as i32), value, promise, V::UNDEFINED],
            None,
        )?;
        let tail = self.word(generator, K::AsyncGenerator, 4)?;
        if tail == V::UNDEFINED {
            self.state.heap.set_word(generator, 3, request)?;
        } else {
            self.state.heap.set_word(tail, 3, request)?;
        }
        self.state.heap.set_word(generator, 4, request)?;
        self.run_async_queue(generator, host)?;
        Ok(promise)
    }

    fn run_async_queue(&mut self, generator: V, host: &mut dyn Host) -> Run<()> {
        loop {
            let status = self.word(generator, K::AsyncGenerator, 0)?;
            let request = self.word(generator, K::AsyncGenerator, 3)?;
            if request == V::UNDEFINED || status == BUSY {
                return Ok(());
            }
            self.spend(1)?;
            let mode = Resume::decode(self.word(request, K::AsyncRequest, 0)?)?;
            let value = self.word(request, K::AsyncRequest, 1)?;
            let frame = self.word(generator, K::AsyncGenerator, 1)?;
            let start = status == PARKED && self.word(frame, K::Suspended, 3)? == V::UNDEFINED;
            self.state.heap.set_word(generator, 0, BUSY)?;
            if mode == Resume::Return {
                let frame = if start { V::UNDEFINED } else { frame };
                return self.await_job(GENERATOR_RETURN, generator, frame, value, host);
            }
            if status == ENDED || start && mode == Resume::Throw {
                let reject = mode == Resume::Throw;
                let value = if reject { value } else { V::UNDEFINED };
                self.complete_async_request(generator, value, true, reject, host)?;
            } else {
                self.advance_async_generator(generator, frame, mode, value, host)?;
            }
        }
    }

    fn advance_async_generator(
        &mut self,
        generator: V,
        frame: V,
        mode: Resume,
        value: V,
        host: &mut dyn Host,
    ) -> Run<()> {
        match self.resume_frame(frame, mode, value, host) {
            Ok(Segment::Returned(value)) => {
                self.await_job(GENERATOR_COMPLETE, generator, V::UNDEFINED, value, host)
            }
            Ok(Segment::Paused {
                frame,
                value,
                kind: Pause::Await,
            }) => self.await_job(GENERATOR_AWAIT, generator, frame, value, host),
            Ok(Segment::Paused {
                frame,
                mut value,
                kind: Pause::Yield(forward),
            }) => {
                self.root(frame)?;
                self.root(value)?;
                if forward {
                    value = self.get_value(value, seam::Key::Name(b"value"), host)?;
                }
                self.await_job(GENERATOR_YIELD, generator, frame, value, host)
            }
            Err(Failure::Thrown(message)) => {
                let error = self.thrown_value(&message)?;
                self.complete_async_request(generator, error, true, true, host)
            }
            Err(error) => Err(error),
        }
    }

    pub(super) fn async_generator_job(
        &mut self,
        tag: usize,
        callback: V,
        value: V,
        reject: bool,
        host: &mut dyn Host,
    ) -> Run<()> {
        let generator = self.word(callback, K::NativeFn, 1)?;
        let frame = self.word(callback, K::NativeFn, 2)?;
        let mode = if reject { Resume::Throw } else { Resume::Next };
        match tag as i32 {
            GENERATOR_AWAIT => self.advance_async_generator(generator, frame, mode, value, host)?,
            GENERATOR_YIELD if reject => {
                self.advance_async_generator(generator, frame, Resume::Throw, value, host)?;
            }
            GENERATOR_YIELD => {
                self.state.heap.set_word(generator, 1, frame)?;
                self.complete_async_request(generator, value, false, false, host)?;
            }
            GENERATOR_RETURN if frame != V::UNDEFINED => {
                let mode = if reject {
                    Resume::Throw
                } else {
                    Resume::Return
                };
                self.advance_async_generator(generator, frame, mode, value, host)?;
            }
            GENERATOR_RETURN | GENERATOR_COMPLETE => {
                self.complete_async_request(generator, value, true, reject, host)?;
            }
            _ => return Err(type_error()),
        }
        self.run_async_queue(generator, host)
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
