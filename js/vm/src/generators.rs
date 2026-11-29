use super::*;
use exact_js_builtins_core::Operation as Op;
use heap::type_error;
use seam::Key;
use suspension::{Pause, Resume, Segment};

const GENERATOR_FUNCTION_PROTOTYPE: u32 = (1 << 18) | 1;
const GENERATOR_PROTOTYPE: u32 = (1 << 18) | 2;
const ITERATOR_PROTOTYPE: u32 = (1 << 18) | 3;
const PARKED: V = V::int(0);
const RUNNING: V = V::int(1);
const DONE: V = V::int(2);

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

    pub(super) fn generator_prototypes_aot(&mut self, asynchronous: bool) -> Run<(V, V)> {
        self.generator_prototypes(asynchronous)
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
        let status = self.word(generator, K::Generator, 0)?;
        if status == RUNNING {
            return Err(type_error());
        }
        let frame = self.word(generator, K::Generator, 1)?;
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
        let delivery = suspension::Delivery::Generator(generator);
        self.push_with_delivery(delivery, [frame, value], |r| {
            r.push_suspended(frame, mode, value, dest)
        })?;
        if let Err(error) = self.state.heap.set_word(generator, 0, RUNNING) {
            self.take_delivery();
            self.pop();
            return Err(error);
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
