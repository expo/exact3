use super::*;
use exact_js_builtins_core::Operation as Op;
use heap::type_error;
use seam::Key;
use suspension::{Resume, Segment};

const GENERATOR_FUNCTION_PROTOTYPE: u32 = (1 << 18) | 1;
const GENERATOR_PROTOTYPE: u32 = (1 << 18) | 2;
const ITERATOR_PROTOTYPE: u32 = (1 << 18) | 3;
const PARKED: V = V::int(0);
const RUNNING: V = V::int(1);
const DONE: V = V::int(2);

impl Realm {
    fn iterator_prototype(&mut self) -> Run<V> {
        if let Some(&proto) = self.state.intrinsics.get(&ITERATOR_PROTOTYPE) {
            return Ok(proto);
        }
        let object = self.empty_object()?;
        self.root(object)?;
        let identity = V::builtin("global", b"\0iteratorIdentity").ok_or_else(type_error)?;
        self.install_symbol_method(object, b"iterator", identity, b"[Symbol.iterator]")?;
        self.remember_intrinsic(ITERATOR_PROTOTYPE, object)?;
        Ok(object)
    }

    fn generator_prototypes(&mut self) -> Run<(V, V)> {
        if let Some(&function) = self.state.intrinsics.get(&GENERATOR_FUNCTION_PROTOTYPE) {
            let generator = self
                .state
                .intrinsics
                .get(&GENERATOR_PROTOTYPE)
                .copied()
                .ok_or_else(type_error)?;
            return Ok((function, generator));
        }
        let parent = self.function_prototype()?;
        let function = self.empty_object()?;
        self.root(function)?;
        self.set_direct_proto(function, parent)?;
        let ctor = self.builtin_function(
            V::builtin("global", b"Function").ok_or_else(type_error)?,
            b"GeneratorFunction",
            1,
        )?;
        self.root(ctor)?;
        self.set_direct_proto(ctor, self.state.function_ctor)?;
        self.named_flags(ctor, b"prototype", function, 0)?;
        self.named_flags(function, b"constructor", ctor, 4)?;
        let parent = self.iterator_prototype()?;
        let generator = self.empty_object()?;
        self.root(generator)?;
        self.set_direct_proto(generator, parent)?;
        self.install_core_members(generator, "generator")?;
        self.named_flags(generator, b"constructor", function, 4)?;
        self.named_flags(function, b"prototype", generator, 4)?;
        for (object, name) in [
            (function, b"GeneratorFunction".as_slice()),
            (generator, b"Generator"),
        ] {
            let key = self.well_known_symbol(b"toStringTag")?;
            let value = self.text(name)?;
            self.store_property(object, key, value)?;
            let (slot, _) = self
                .property(object, Key::Word(key))?
                .ok_or_else(type_error)?;
            self.set_flags(object, slot, 4)?;
        }
        self.remember_intrinsic(GENERATOR_PROTOTYPE, generator)?;
        self.remember_intrinsic(GENERATOR_FUNCTION_PROTOTYPE, function)?;
        Ok((function, generator))
    }

    pub(super) fn generator_function(&mut self, closure: V) -> Run<V> {
        let (function_proto, generator_proto) = self.generator_prototypes()?;
        let prototype = self.empty_object()?;
        self.root(prototype)?;
        self.set_direct_proto(prototype, generator_proto)?;
        self.set_direct_proto(closure, function_proto)?;
        self.named_flags(closure, b"prototype", prototype, 1)?;
        Ok(closure)
    }

    pub(super) fn generator_start(&mut self, host: &mut dyn Host) -> Run<V> {
        let closure = self.frames.last().ok_or_else(type_error)?.closure;
        let prototype = self.get_value(closure, Key::Name(b"prototype"), host)?;
        let prototype = if prototype.is_object() {
            prototype
        } else {
            self.generator_prototypes()?.1
        };
        self.root(prototype)?;
        let frame = self.suspend(V::UNDEFINED)?;
        self.record(K::Generator, &[PARKED, frame, prototype], None)
    }

    pub(super) fn generator_method(
        &mut self,
        op: Op,
        generator: V,
        value: V,
        host: &mut dyn Host,
    ) -> Run<V> {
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
                Resume::Next => self.iterator_result(V::UNDEFINED, true),
                Resume::Return => self.iterator_result(value, true),
                Resume::Throw => {
                    self.thrown = Some(value);
                    Err(Failure::Thrown(self.describe_thrown(value)?))
                }
            };
        }
        self.state.heap.set_word(generator, 0, RUNNING)?;
        let outcome = self.resume_frame(frame, mode, value, host);
        match outcome {
            Ok(Segment::Paused {
                frame,
                value,
                forward,
            }) => {
                self.state.heap.set_word(generator, 1, frame)?;
                self.state.heap.set_word(generator, 0, PARKED)?;
                if forward {
                    Ok(value)
                } else {
                    self.iterator_result(value, false)
                }
            }
            outcome => {
                self.complete_generator(generator)?;
                match outcome {
                    Ok(Segment::Returned(value)) => self.iterator_result(value, true),
                    Err(error) => Err(error),
                    _ => unreachable!(),
                }
            }
        }
    }

    fn complete_generator(&mut self, generator: V) -> Run<()> {
        self.state.heap.set_word(generator, 1, V::UNDEFINED)?;
        self.state.heap.set_word(generator, 0, DONE)
    }
}
