use super::*;
use core_builtin::arg;
use descriptors::{CONFIGURE, ENUMERATE, WRITE};
use exact_js_builtins_core::{Group, Operation as Op};
use heap::type_error;
use seam::Key;
use suspension::Delivery;

pub(super) struct DerivedFields {
    pub(super) depth: usize,
    pub(super) classes: V,
    remaining: usize,
}

impl DerivedFields {
    pub(super) const BYTES: usize = 24;
}

impl Realm {
    pub(super) fn class_operation(&mut self, op: Op, args: &[V], host: &mut dyn Host) -> Run<V> {
        let object = arg(args, 0);
        let key = arg(args, 1);
        let value = arg(args, 2);
        match op {
            Op::ClassDefinition => {
                // §15.7.14 step 8: a heritage that is present must be null or a
                // constructor; `undefined` without the flag means no heritage.
                if arg(args, 3) == V::bool(true) && key == V::UNDEFINED {
                    return Err(type_error());
                }
                self.class_definition(object, key, value, host)
            }
            Op::ClassMethod => self.class_method(args, host),
            Op::ClassInitializer => {
                self.kind(key, K::Closure)?;
                if self.word(object, K::Class, 3)? != V::UNDEFINED {
                    return Err(type_error());
                }
                self.state.heap.set_word(object, 3, key)?;
                Ok(object)
            }
            Op::PublicField => self.define_public_field(object, key, value, host),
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
            Op::SuperBase => self.internal_proto(object, host),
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

    pub(super) fn try_define_field_fast(&mut self, object: V, key: V, value: V) -> Run<bool> {
        if self.fuel_version() < 6
            || !self.state.views.is_empty()
            || self.seeded(counts::Seed::FieldDefine)
            || self.seeded(counts::Seed::FieldLookup)
            || self.seeded(counts::Seed::OrdinaryStorage)
            || self.seeded(counts::Seed::InstanceRead)
            || self.seeded(counts::Seed::InlineSlot)
        {
            return Ok(false);
        }
        let own = if let Some(id) = object.handle_id(K::Instance) {
            let Ok(bytes) = self.state.heap.record_bytes_by_id(id, K::Instance) else {
                return Ok(false);
            };
            let Ok(own) = heap::word_at(bytes, 0) else {
                return Ok(false);
            };
            own
        } else if object.handle_id(K::Object).is_some() {
            object
        } else {
            return Ok(false);
        };
        let Some(own_id) = own.handle_id(K::Object) else {
            return Ok(false);
        };
        if self.state.attributes.contains_key(&own_id) {
            return Ok(false);
        }
        let atom = if let Some(a) = fast_map::PropertyCaches::symbol_atom(key) {
            a
        } else if let Some(sid) = key.handle_id(K::String) {
            if let Some(a) = self.caches.cached_string_atom(sid) {
                a
            } else {
                let bytes = self.state.heap.record_bytes_by_id(sid, K::String)?;
                let a = self.caches.intern_bytes(bytes);
                self.caches.cache_string_atom(sid, a);
                a
            }
        } else {
            return Ok(false);
        };
        let own_bytes = self.state.heap.record_bytes_by_id(own_id, K::Object)?;
        let Some(shape_id) = heap::word_at(own_bytes, 0)?.as_number().map(|n| n as u32) else {
            return Ok(false);
        };
        if shape_id == shape::DICTIONARY.0 {
            return Ok(false);
        }
        let slot = if let Some(&(slot, fuel)) = self.caches.shape_slots.get(&(shape_id, atom)) {
            if slot == fast_map::CACHE_ABSENT {
                return Ok(false);
            }
            debit(&mut self.remaining, &mut self.state.fuel, fuel)?;
            slot
        } else {
            let Some(slot) = self.shaped_slot(shape::ShapeId(shape_id), Key::Word(key))? else {
                return Ok(false);
            };
            slot
        };
        let (slot_owner, idx) = self.slot_location(own, slot)?;
        let current = heap::word_at(self.state.heap.bytes(slot_owner)?, idx)?;
        if current.handle_id(K::Getter).is_some() {
            return Ok(false);
        }
        self.caches.note_object_write(own_id);
        self.state.heap.set_word(slot_owner, idx, value)?;
        Ok(true)
    }

    pub(super) fn define_public_field(
        &mut self,
        object: V,
        key: V,
        value: V,
        host: &mut dyn Host,
    ) -> Run<V> {
        let key = if key.handle_id(K::String).is_some() || key.handle_id(K::Symbol).is_some() {
            key
        } else {
            self.to_property_key(key, host)?
        };
        if self.try_define_field_fast(object, key, value)? {
            return Ok(value);
        }
        if self.fuel_version() >= 6
            && !self.seeded(counts::Seed::FieldDefine)
            && self.plain_new_key(object, key)?
        {
            #[cfg(debug_assertions)]
            counts::bump(&self.state.counts.ordinary_fields, 1);
            // From fuel schedule 7 the key found new is not looked up again.
            if self.fuel_version() >= 7 && !self.seeded(counts::Seed::FieldLookup) {
                self.store_new_property(object, key, value)?;
            } else {
                self.store_property(object, key, value)?;
            }
            return Ok(value);
        }
        #[cfg(debug_assertions)]
        counts::bump(&self.state.counts.descriptor_fields, 1);
        self.define_class_data(object, key, value, CONFIGURE | ENUMERATE | WRITE, host)?;
        Ok(value)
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
            self.function_length_value(ctor)?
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
        if let Some(fields) = self.function_fields(function)? {
            let offset = self.function_offset(function)? + 1;
            self.state.heap.set_word(function, offset, name)?;
            if fields[0] != V::UNDEFINED {
                let property = self.text(b"name")?;
                self.root(property)?;
                self.define_class_data(function, property, name, CONFIGURE, host)?;
            }
        } else if let Some(meta) = self.function_meta(function)? {
            self.append_function_fields(
                function,
                [
                    V::UNDEFINED,
                    name,
                    V::number(meta.length as f64),
                    V::UNDEFINED,
                    V::bool(meta.constructable),
                ],
            )?;
        } else {
            return Err(type_error());
        }
        Ok(function)
    }

    pub(super) fn private_bag(&mut self, object: V) -> Run<V> {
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

    pub(super) fn private_access(
        &mut self,
        op: Op,
        object: V,
        key: V,
        value: V,
        dest: u32,
        host: &mut dyn Host,
    ) -> Run<Option<V>> {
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
            return Ok(Some(V::bool(property.is_some())));
        }
        let property = property.ok_or_else(type_error)?;
        if op == Op::PrivateGet {
            if property.value.handle_id(K::Getter).is_some() {
                let (get, _) = self.accessors(property.value)?;
                if get == V::UNDEFINED {
                    return Err(type_error());
                }
                self.dispatch_call(get, object, vec![], false, dest, host)
            } else {
                Ok(Some(property.value))
            }
        } else if property.value.handle_id(K::Getter).is_some() {
            let setter = self.setter(property.value)?;
            self.push_with_delivery(Delivery::Keep(value), [setter, object], |r| {
                r.count_call(counts::ORDINARY);
                r.frame(r.function(setter)?, setter, &[object, value], dest)
            })?;
            Ok(None)
        } else {
            if property.flags & WRITE == 0 {
                return Err(type_error());
            }
            self.store_property(bag.unwrap(), key, value)?;
            Ok(Some(value))
        }
    }

    fn prepare_initializer(&mut self, class: V, instance: V) -> Run<V> {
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
        Ok(self.state.heap.words(class)?.nth(3).unwrap_or(V::UNDEFINED))
    }

    pub(super) fn dispatch_initializer(
        &mut self,
        class: V,
        instance: V,
        dest: u32,
    ) -> Run<Option<V>> {
        let init = self.prepare_initializer(class, instance)?;
        if init == V::UNDEFINED {
            return Ok(Some(instance));
        }
        self.initializer_frame(init, instance, dest, Delivery::Keep(instance))?;
        Ok(None)
    }

    fn initializer_frame(
        &mut self,
        init: V,
        instance: V,
        dest: u32,
        delivery: Delivery,
    ) -> Run<()> {
        self.push_with_delivery(delivery, [init, instance], |r| {
            r.count_call(counts::ORDINARY);
            r.frame(r.function(init)?, init, &[instance], dest)
        })
    }

    pub(super) fn require_constructor(&mut self, target: V) -> Run<()> {
        let target = self.unbind_constructor(target)?;
        if target.handle_id(K::Class).is_some()
            || target.handle_id(K::Proxy).is_some() && self.proxy_flags(target) & 2 != 0
        {
            return Ok(());
        }
        if target.handle_id(K::Closure).is_some() {
            if self.function_is_constructable(target)? {
                return Ok(());
            }
        } else {
            let identity = self.builtin_identity(target)?.unwrap_or(target);
            if let Some(id) = identity.typed_id() {
                if self.typed()?.is_constructor(id) {
                    return Ok(());
                }
            }
            if let Some(id) = identity.intl_id() {
                if self.intl_constructor(id)? {
                    return Ok(());
                }
            }
            if identity.core_operation() == Some((Group::RegExp, Op::NewRegExp)) {
                return Ok(());
            }
            if identity.core_operation() == Some((Group::Proxy, Op::NewProxy)) {
                return Ok(());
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
                        | Op::NewBigInt
                        | Op::NewDate
                        | Op::NewIterator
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
        if self.callback_depth >= call::NATIVE_LIMIT {
            return Err(Failure::Thrown("RangeError: constructor depth".into()));
        }
        let base = self.roots.len();
        let boundary = self.frames.len();
        self.callback_depth += 1;
        let result = (|| {
            let mut incoming = Vec::with_capacity(args.len() + 2);
            incoming.extend([target, new_target]);
            incoming.extend_from_slice(args);
            self.ensure_roots(&incoming, None, |_| incoming.len() * 8)?;
            self.roots.extend(incoming);
            match self.dispatch_constructor(target, new_target, args.to_vec(), 0, host)? {
                Some(value) => Ok(value),
                None => self.run_current(boundary, host),
            }
        })();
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

    fn construct_builtin(
        &mut self,
        target: V,
        new_target: V,
        args: &[V],
        host: &mut dyn Host,
    ) -> Run<V> {
        if target.handle_id(K::Proxy).is_some() {
            return self.proxy_construct(target, new_target, args, host);
        }
        if target.handle_id(K::Class).is_some() {
            let ctor = self.word(target, K::Class, 0)?;
            let method = ctor.core_operation().ok_or_else(type_error)?;
            let prototype = self.constructor_prototype(new_target, host)?;
            let object = self.instance(prototype)?;
            self.root(object)?;
            return self.core_call(method, object, args, host);
        }
        if self
            .builtin_identity(target)?
            .unwrap_or(target)
            .core_operation()
            == Some((Group::Proxy, Op::NewProxy))
        {
            return self.new_proxy(arg(args, 0), arg(args, 1));
        }
        if self
            .builtin_identity(target)?
            .unwrap_or(target)
            .core_operation()
            == Some((Group::Global, Op::NewIterator))
        {
            if self.builtin_identity(new_target)?.unwrap_or(new_target)
                == V::builtin("global", b"Iterator").unwrap()
            {
                return Err(type_error());
            }
            let prototype = self.constructor_prototype(new_target, host)?;
            return self.instance(prototype);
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
            let prototype = self.get_value(new_target, Key::Name(b"prototype"), host)?;
            if prototype.is_object() {
                self.root(prototype)?;
                self.mark_proto(prototype)?;
                self.set_direct_proto(object, prototype)?;
            }
        }
        Ok(object)
    }

    pub(super) fn dispatch_constructor(
        &mut self,
        mut target: V,
        mut new_target: V,
        mut args: Vec<V>,
        dest: u32,
        host: &mut dyn Host,
    ) -> Run<Option<V>> {
        let mut classes = Vec::new();
        loop {
            if self.kind_matches(target, K::BoundFn) {
                self.spend(1)?;
                args = self.bound_arguments(target, &args)?;
                let next = self.bound_target(target)?;
                if target == new_target {
                    new_target = next;
                }
                target = next;
                continue;
            }
            if target.handle_id(K::Class).is_some()
                && self.word(target, K::Class, 0)? == V::UNDEFINED
                && self.derived_class(target)?
            {
                self.spend(1)?;
                self.reserve(8)?;
                classes.push(target);
                target = self.resolved_proto(target)?;
                continue;
            }
            break;
        }
        let count = classes.len();
        let fields = if classes.is_empty() {
            None
        } else {
            let list = self.record(K::Array, &classes, None)?;
            self.root(list)?;
            Some(DerivedFields {
                depth: self.frames.len() + 1,
                classes: list,
                remaining: count,
            })
        };
        let outcome = self.construct_leaf(target, new_target, &args, dest, host)?;
        self.continue_derived_fields(fields, outcome, dest)
    }

    fn derived_class(&self, target: V) -> Run<bool> {
        Ok(self.state.heap.words(target)?.nth(3).is_some()
            && self.word(target, K::Class, 1)? != V::UNDEFINED)
    }

    fn construct_leaf(
        &mut self,
        target: V,
        new_target: V,
        args: &[V],
        dest: u32,
        host: &mut dyn Host,
    ) -> Run<Option<V>> {
        self.require_constructor(target)?;
        let class = target.handle_id(K::Class).is_some();
        let ctor = if class {
            self.word(target, K::Class, 0)?
        } else {
            target
        };
        let derived = class && self.derived_class(target)?;
        if ctor.handle_id(K::Closure).is_none() && !(class && !derived && ctor == V::UNDEFINED) {
            return self
                .construct_builtin(target, new_target, args, host)
                .map(Some);
        }
        self.check_frame_limit()?;
        let receiver = if derived {
            V::UNDEFINED
        } else {
            let prototype = self.constructor_prototype(new_target, host)?;
            let layout = if class && ctor.handle_id(K::Closure).is_some() {
                self.function_meta(ctor)?.map_or(0, |m| m.initial_shape)
            } else {
                0
            };
            let object = self.instance_with_layout(prototype, layout)?;
            self.root(object)?;
            object
        };
        if class && !derived {
            let init = self.prepare_initializer(target, receiver)?;
            if init != V::UNDEFINED {
                let action = if ctor == V::UNDEFINED {
                    suspension::Delivery::Keep(receiver)
                } else {
                    suspension::Delivery::Constructor {
                        ctor,
                        target: new_target,
                        receiver,
                        arguments: self.record(K::Array, args, None)?,
                    }
                };
                self.initializer_frame(init, receiver, dest, action)?;
                return Ok(None);
            }
        }
        if ctor == V::UNDEFINED {
            return Ok(Some(receiver));
        }
        self.constructor_frame(ctor, new_target, receiver, args, dest)?;
        Ok(None)
    }

    pub(super) fn take_derived_fields(&mut self) -> Option<DerivedFields> {
        if self
            .derived_fields
            .last()
            .is_some_and(|entry| entry.depth == self.frames.len())
        {
            self.derived_fields.pop()
        } else {
            None
        }
    }

    pub(super) fn continue_derived_fields(
        &mut self,
        fields: Option<DerivedFields>,
        mut result: Option<V>,
        dest: u32,
    ) -> Run<Option<V>> {
        let Some(mut fields) = fields else {
            return Ok(result);
        };
        while fields.remaining != 0 {
            let Some(receiver) = result else {
                self.ensure_roots(&[fields.classes], None, |_| DerivedFields::BYTES)?;
                self.derived_fields.push(fields);
                return Ok(None);
            };
            fields.remaining -= 1;
            let class = self.word(fields.classes, K::Array, fields.remaining)?;
            result = self.dispatch_initializer(class, receiver, dest)?;
        }
        Ok(result)
    }

    pub(super) fn constructor_frame(
        &mut self,
        ctor: V,
        new_target: V,
        receiver: V,
        args: &[V],
        dest: u32,
    ) -> Run<()> {
        let argc = args.len() + 1;
        let mut stack = [V::UNDEFINED; 9];
        let mut heap = Vec::new();
        let argv = if argc <= stack.len() {
            &mut stack[..argc]
        } else {
            heap.resize(argc, V::UNDEFINED);
            &mut heap[..]
        };
        argv[0] = receiver;
        argv[1..].copy_from_slice(args);
        let func = self.function(ctor)?;
        self.ensure_roots(argv, Some(new_target), |_| 24)?;
        self.constructors.push(Construction {
            depth: self.frames.len() + 1,
            target: new_target,
            receiver,
        });
        self.count_call(counts::ORDINARY);
        let result = self.frame(func, ctor, argv, dest);
        if result.is_err() {
            self.constructors.pop();
        }
        result
    }
}
