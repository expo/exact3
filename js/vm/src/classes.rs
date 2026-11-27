use super::*;
use core_builtin::arg;
use descriptors::{CONFIGURE, ENUMERATE, WRITE};
use exact_js_builtins_core::{Group, Operation as Op};
use heap::type_error;
use seam::Key;

impl Realm {
    pub(super) fn class_operation(&mut self, op: Op, args: &[V], host: &mut dyn Host) -> Run<V> {
        let object = arg(args, 0);
        let key = arg(args, 1);
        let value = arg(args, 2);
        match op {
            Op::ClassDefinition => self.class_definition(object, key, value, host),
            Op::ClassMethod => self.class_method(args, host),
            Op::ClassInitializer => {
                self.kind(key, K::Closure)?;
                if self.word(object, K::Class, 3)? != V::UNDEFINED {
                    return Err(type_error());
                }
                self.state.heap.set_word(object, 3, key)?;
                Ok(object)
            }
            Op::InitializeInstance => self.initialize_instance(object, key, host),
            Op::PublicField => {
                let key = self.to_property_key(key, host)?;
                self.define_class_data(object, key, value, CONFIGURE | ENUMERATE | WRITE, host)?;
                Ok(value)
            }
            Op::PrivateName => {
                self.kind(object, K::String)?;
                self.record(K::Symbol, &[object], None)
            }
            Op::PrivateField => {
                self.kind(key, K::Symbol)?;
                let bag = self.private_bag(object)?;
                if self.own_descriptor(bag, key)?.is_some() {
                    return Err(type_error());
                }
                self.define_class_data(bag, key, value, WRITE, host)?;
                Ok(value)
            }
            Op::PrivateGet | Op::PrivateSet | Op::PrivateHas => {
                self.private_access(op, object, key, value, host)
            }
            Op::Construct => self.construct(object, key, args.get(2..).unwrap_or_default(), host),
            Op::SuperBase => self.resolved_proto(object),
            Op::NewTarget => Ok(self
                .constructors
                .last()
                .filter(|entry| entry.depth == self.frames.len())
                .map_or(V::UNDEFINED, |entry| entry.target)),
            Op::CheckedThis => Self::initialized_this(object),
            Op::BindDerivedThis => {
                if object != V::UNDEFINED {
                    return Err(Failure::Thrown(
                        "ReferenceError: super already called".into(),
                    ));
                }
                Ok(V::UNDEFINED)
            }
            Op::DerivedResult => {
                if object.is_object() {
                    Ok(object)
                } else if object == V::UNDEFINED {
                    Self::initialized_this(key)
                } else {
                    Err(type_error())
                }
            }
            _ => Err(type_error()),
        }
    }

    fn initialized_this(value: V) -> Run<V> {
        if value == V::UNDEFINED {
            Err(Failure::Thrown(
                "ReferenceError: this is uninitialized".into(),
            ))
        } else {
            Ok(value)
        }
    }

    fn class_definition(&mut self, ctor: V, parent: V, name: V, host: &mut dyn Host) -> Run<V> {
        if ctor != V::UNDEFINED {
            self.kind(ctor, K::Closure)?;
        }
        self.kind(name, K::String)?;
        let proto = match parent {
            V::UNDEFINED => self.standard_prototype()?,
            V::NULL => V::NULL,
            _ => {
                self.require_constructor(parent)?;
                let proto = self.get_value(parent, Key::Name(b"prototype"), host)?;
                if proto != V::NULL && !proto.is_object() {
                    return Err(type_error());
                }
                proto
            }
        };
        self.root(proto)?;
        let prototype = self.instance(proto)?;
        self.root(prototype)?;
        let class = self.record(
            K::Class,
            &[ctor, parent, prototype, V::UNDEFINED, V::UNDEFINED],
            None,
        )?;
        self.root(class)?;
        if parent.is_object() {
            self.mark_proto(parent)?;
            self.set_direct_proto(class, parent)?;
        }
        self.named_flags(class, b"prototype", prototype, 0)?;
        self.named_hidden(prototype, b"constructor", class)?;
        self.named_flags(class, b"name", name, CONFIGURE)?;
        let length = if ctor == V::UNDEFINED {
            V::int(0)
        } else {
            self.function_fields(ctor)?.ok_or_else(type_error)?[2]
        };
        self.named_flags(class, b"length", length, CONFIGURE)?;
        Ok(class)
    }

    fn class_method(&mut self, args: &[V], host: &mut dyn Host) -> Run<V> {
        let owner = arg(args, 0);
        let key = arg(args, 1);
        let function = arg(args, 2);
        let kind = Self::index(arg(args, 3)).ok_or_else(type_error)?;
        let placement = Self::index(arg(args, 4)).ok_or_else(type_error)?;
        let private = placement != 0;
        let key = self.to_property_key(key, host)?;
        self.set_member_name(function, key, kind, private, host)?;
        let object = match placement {
            0 => owner,
            1 => self.private_bag(owner)?,
            2 => {
                let template = self.word(owner, K::Class, 4)?;
                if template == V::UNDEFINED {
                    let bag = self.empty_object()?;
                    self.state.heap.set_word(owner, 4, bag)?;
                    bag
                } else {
                    template
                }
            }
            _ => return Err(type_error()),
        };
        if kind == 0 {
            let flags = if private { 0 } else { CONFIGURE | WRITE };
            self.define_class_data(object, key, function, flags, host)?;
        } else {
            self.initialize_accessor(
                &[object, key, function, V::bool(kind == 1), V::bool(false)],
                host,
            )?;
        }
        Ok(function)
    }

    pub(super) fn set_member_name(
        &mut self,
        function: V,
        key: V,
        kind: usize,
        private: bool,
        host: &mut dyn Host,
    ) -> Run<V> {
        self.kind(function, K::Closure)?;
        let mut name = match kind {
            0 => Vec::new(),
            1 => b"get ".to_vec(),
            2 => b"set ".to_vec(),
            _ => return Err(type_error()),
        };
        if key.handle_id(K::Symbol).is_some() {
            let description = self.word(key, K::Symbol, 0)?;
            name.push(if private { b'#' } else { b'[' });
            name.extend(self.state.heap.bytes(description)?);
            if !private {
                name.push(b']');
            }
        } else {
            self.kind(key, K::String)?;
            name.extend(self.state.heap.bytes(key)?);
        }
        let name = self.text(&name)?;
        self.root(name)?;
        let fields = self.function_fields(function)?.ok_or_else(type_error)?;
        let offset = self.function_offset(function)? + 1;
        self.state.heap.set_word(function, offset, name)?;
        if fields[0] != V::UNDEFINED {
            let property = self.text(b"name")?;
            self.root(property)?;
            self.define_class_data(function, property, name, CONFIGURE, host)?;
        }
        Ok(function)
    }

    fn private_bag(&mut self, object: V) -> Run<V> {
        let (_, id) = object
            .reference()
            .filter(|_| object.is_object())
            .ok_or_else(type_error)?;
        if let Some(&bag) = self.state.private.get(&id) {
            return Ok(bag);
        }
        self.materialize_record(object)?;
        let bag = self.empty_object()?;
        self.root(bag)?;
        self.reserve(24)?;
        self.state.private.insert(id, bag);
        self.state.attr_bytes += 24;
        Ok(bag)
    }

    fn private_access(
        &mut self,
        op: Op,
        object: V,
        key: V,
        value: V,
        host: &mut dyn Host,
    ) -> Run<V> {
        let (_, id) = object
            .reference()
            .filter(|_| object.is_object())
            .ok_or_else(type_error)?;
        self.kind(key, K::Symbol)?;
        let bag = self.state.private.get(&id).copied();
        let property = match bag {
            Some(bag) => self.own_descriptor(bag, key)?,
            None => None,
        };
        if op == Op::PrivateHas {
            return Ok(V::bool(property.is_some()));
        }
        let property = property.ok_or_else(type_error)?;
        if op == Op::PrivateGet {
            if property.value.handle_id(K::Getter).is_some() {
                let (get, _) = self.accessors(property.value)?;
                if get == V::UNDEFINED {
                    return Err(type_error());
                }
                self.callback(get, object, &[], host)
            } else {
                Ok(property.value)
            }
        } else if property.value.handle_id(K::Getter).is_some() {
            self.write_accessor(property.value, object, value, host)?;
            Ok(value)
        } else {
            if property.flags & WRITE == 0 {
                return Err(type_error());
            }
            self.store_property(bag.unwrap(), key, value)?;
            Ok(value)
        }
    }

    fn initialize_instance(&mut self, class: V, instance: V, host: &mut dyn Host) -> Run<V> {
        let base = self.roots.len();
        self.root(instance)?;
        let template = self.state.heap.words(class)?.nth(4).unwrap_or(V::UNDEFINED);
        if template != V::UNDEFINED {
            let bag = self.private_bag(instance)?;
            for key in self.property_keys(template, true, false)? {
                self.spend(1)?;
                if self.property(bag, Key::Word(key))?.is_some() {
                    return Err(type_error());
                }
                let property = self.own_descriptor(template, key)?.ok_or_else(type_error)?;
                self.store_property(bag, key, property.value)?;
                let (slot, _) = self.property(bag, Key::Word(key))?.ok_or_else(type_error)?;
                self.set_flags(bag, slot, property.flags)?;
            }
        }
        let init = self.state.heap.words(class)?.nth(3).unwrap_or(V::UNDEFINED);
        if init != V::UNDEFINED {
            self.callback(init, instance, &[], host)?;
        }
        self.roots.truncate(base);
        Ok(instance)
    }

    fn require_constructor(&mut self, target: V) -> Run<()> {
        let target = self.unbind_constructor(target)?;
        if target.handle_id(K::Class).is_some() {
            return Ok(());
        }
        if target.handle_id(K::Closure).is_some() {
            if self
                .function_fields(target)?
                .is_none_or(|fields| fields[4] == V::bool(true))
            {
                return Ok(());
            }
        } else {
            let identity = self.builtin_identity(target)?.unwrap_or(target);
            if let Some(id) = identity.typed_id() {
                if self.typed()?.is_constructor(id) {
                    return Ok(());
                }
            }
            if let Some((Group::Global, op)) = identity.core_operation() {
                if matches!(
                    op,
                    Op::NewObject
                        | Op::NewArray
                        | Op::NewString
                        | Op::NewNumber
                        | Op::NewBoolean
                        | Op::NewMap
                        | Op::NewSet
                        | Op::NewWeakMap
                        | Op::NewWeakSet
                        | Op::NewPromise
                        | Op::NewFunction
                ) {
                    return Ok(());
                }
            }
        }
        Err(type_error())
    }

    pub(super) fn construct(
        &mut self,
        target: V,
        new_target: V,
        args: &[V],
        host: &mut dyn Host,
    ) -> Run<V> {
        if self.callback_depth >= 32 {
            return Err(Failure::Thrown("RangeError: constructor depth".into()));
        }
        let base = self.roots.len();
        self.root(target)?;
        self.root(new_target)?;
        self.callback_depth += 1;
        let result = self.construct_inner(target, new_target, args, host);
        self.callback_depth -= 1;
        self.roots.truncate(base);
        result
    }

    fn constructor_prototype(&mut self, target: V, host: &mut dyn Host) -> Run<V> {
        let proto = self.get_value(target, Key::Name(b"prototype"), host)?;
        if proto.is_object() {
            Ok(proto)
        } else {
            self.standard_prototype()
        }
    }

    fn construct_inner(
        &mut self,
        target: V,
        new_target: V,
        args: &[V],
        host: &mut dyn Host,
    ) -> Run<V> {
        if target.handle_id(K::BoundFn).is_some() {
            let unbound = self.word(target, K::BoundFn, 0)?;
            let args = self.bound_arguments(target, args)?;
            let new_target = if target == new_target {
                unbound
            } else {
                new_target
            };
            return self.construct(unbound, new_target, &args, host);
        }
        self.require_constructor(target)?;
        if target.handle_id(K::Class).is_some() {
            let ctor = self.word(target, K::Class, 0)?;
            if let Some(method @ (Group::Errors, _)) = ctor.core_operation() {
                let prototype = self.constructor_prototype(new_target, host)?;
                let object = self.instance(prototype)?;
                self.root(object)?;
                return self.core_call(method, object, args, host);
            }
            let parent = self.word(target, K::Class, 1)?;
            let derived = self.state.heap.words(target)?.nth(3).is_some() && parent != V::UNDEFINED;
            if derived {
                if ctor == V::UNDEFINED {
                    let parent = self.resolved_proto(target)?;
                    let object = self.construct(parent, new_target, args, host)?;
                    return self.initialize_instance(target, object, host);
                }
                return self.run_constructor(ctor, new_target, V::UNDEFINED, args, host);
            }
            let prototype = self.constructor_prototype(new_target, host)?;
            let object = self.instance(prototype)?;
            self.root(object)?;
            self.initialize_instance(target, object, host)?;
            if ctor == V::UNDEFINED {
                return Ok(object);
            }
            return self.run_constructor(ctor, new_target, object, args, host);
        }
        if target.handle_id(K::Closure).is_some() {
            let prototype = self.constructor_prototype(new_target, host)?;
            let object = self.instance(prototype)?;
            self.root(object)?;
            return self.run_constructor(target, new_target, object, args, host);
        }
        let args = if target != new_target
            && self
                .builtin_identity(target)?
                .unwrap_or(target)
                .core_operation()
                == Some((Group::Global, Op::NewObject))
        {
            &[]
        } else {
            args
        };
        let object = self.callback_with_receiver(target, V::UNDEFINED, args, true, host)?;
        if target != new_target && object.is_object() {
            self.root(object)?;
            let prototype = self.constructor_prototype(new_target, host)?;
            self.mark_proto(prototype)?;
            self.set_direct_proto(object, prototype)?;
        }
        Ok(object)
    }

    pub(super) fn direct_constructor(
        &mut self,
        args: &[V],
        dest: u32,
        host: &mut dyn Host,
    ) -> Run<bool> {
        let target = arg(args, 0);
        let new_target = arg(args, 1);
        let class = target.handle_id(K::Class).is_some();
        let ctor = if class {
            self.word(target, K::Class, 0)?
        } else {
            target
        };
        if ctor.handle_id(K::Closure).is_none() {
            return Ok(false);
        }
        self.spend(args.len() as u64)?;
        self.require_constructor(target)?;
        let derived = class
            && self.state.heap.words(target)?.nth(3).is_some()
            && self.word(target, K::Class, 1)? != V::UNDEFINED;
        let receiver = if derived {
            V::UNDEFINED
        } else {
            let prototype = self.constructor_prototype(new_target, host)?;
            let receiver = self.instance(prototype)?;
            self.root(receiver)?;
            if class {
                self.initialize_instance(target, receiver, host)?;
            }
            receiver
        };
        self.constructor_frame(
            ctor,
            new_target,
            receiver,
            args.get(2..).unwrap_or_default(),
            dest,
        )?;
        Ok(true)
    }

    fn constructor_frame(
        &mut self,
        ctor: V,
        new_target: V,
        receiver: V,
        args: &[V],
        dest: u32,
    ) -> Run<()> {
        let mut argv = Vec::with_capacity(args.len() + 1);
        argv.push(receiver);
        argv.extend_from_slice(args);
        self.reserve(24)?;
        self.frame(self.function(ctor)?, ctor, &argv, dest)?;
        self.constructors.push(Construction {
            depth: self.frames.len(),
            target: new_target,
            receiver,
        });
        Ok(())
    }

    fn run_constructor(
        &mut self,
        ctor: V,
        new_target: V,
        receiver: V,
        args: &[V],
        host: &mut dyn Host,
    ) -> Run<V> {
        let boundary = self.frames.len();
        self.constructor_frame(ctor, new_target, receiver, args, 0)?;
        self.run_current(boundary, host)
    }
}
