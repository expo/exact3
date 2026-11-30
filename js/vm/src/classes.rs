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
    /// Defines on `object`, in order, the fields layout `layout` names, with
    /// the values in the registers from `first` (LLP 1189 §12.5). An ordinary
    /// object or instance that has no property and no attribute row takes
    /// the layout's shape and the values in one record, which is what
    /// defining each new key in turn leaves; any other object has each field
    /// defined as the `\0publicField` helper defines it.
    pub(super) fn define_fields(
        &mut self,
        object: V,
        layout: usize,
        first: usize,
        paid: bool,
        host: &mut dyn Host,
    ) -> Run<()> {
        let program = self.program()?;
        let keys = &program.shapes[layout];
        // With `paid`, the caller has paid for the run.
        if !paid {
            self.pay_sized(keys.len())?;
        }
        let shape = self.state.layouts[layout];
        let assign = self.seeded(counts::Seed::FieldsAssign);
        // A shape names at most 64 properties; a longer layout is a
        // dictionary's.
        let mut pairs = [V::UNDEFINED; 128];
        if let (Some(own), Some(pairs), false) = (
            self.empty_plain(object)?,
            pairs.get_mut(..2 * keys.len()),
            shape == shape::DICTIONARY
                || self.state.shapes.full()
                || assign
                || self.seeded(counts::Seed::FieldDefine),
        ) {
            for (pair, value) in pairs.chunks_exact_mut(2).zip(&self.regs[first..]) {
                pair[1] = *value;
            }
            #[cfg(debug_assertions)]
            counts::bump(&self.state.counts.ordinary_fields, keys.len() as u64);
            self.doing(keys.len());
            self.pack_object(shape, pairs, Some(own))?;
            return Ok(());
        }
        // Each field's name is rooted while that field is defined, no longer.
        let base = self.roots.len();
        for (i, &id) in keys.iter().enumerate() {
            let verify::Literal::String(bytes) = &program.constants[id as usize] else {
                unreachable!("a shape names string constants")
            };
            self.doing(1);
            let name = self.constant_string(id as usize, bytes)?;
            self.root(name)?;
            let value = self.regs[first + i];
            if assign {
                self.assign_property(object, name, value, host)?;
            } else {
                self.class_operation(Op::PublicField, &[object, name, value], host)?;
            }
            self.roots.truncate(base);
        }
        Ok(())
    }

    /// The storage of an ordinary object or instance that has no attribute
    /// row and is no view: it is extensible, and each of its properties is
    /// writable, enumerable and configurable.
    pub(super) fn plain_storage(&self, object: V) -> Run<Option<V>> {
        let own = match object.reference() {
            Some((K::Object, _)) => object,
            Some((K::Instance, id)) if !self.state.attributes.contains_key(&id) => {
                self.word(object, K::Instance, 0)?
            }
            _ => return Ok(None),
        };
        let Some((K::Object, id)) = own.reference() else {
            return Ok(None);
        };
        Ok(
            (!self.state.attributes.contains_key(&id) && !self.state.views.contains_key(&id))
                .then_some(own),
        )
    }

    /// Such storage with no property, so every key is new to it.
    pub(super) fn empty_plain(&self, object: V) -> Run<Option<V>> {
        Ok(match self.plain_storage(object)? {
            Some(own) if self.object_shape(own)? == shape::ShapeId(0) => Some(own),
            _ => None,
        })
    }

    pub(super) fn define_public_field(
        &mut self,
        object: V,
        key: V,
        value: V,
        host: &mut dyn Host,
    ) -> Run<V> {
        let key = self.to_property_key(key, host)?;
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

    pub(super) fn define_private_field(
        &mut self,
        object: V,
        key: V,
        value: V,
        host: &mut dyn Host,
    ) -> Run<V> {
        self.kind(key, K::Symbol)?;
        let bag = self.private_bag(object)?;
        if self.own_descriptor(bag, key)?.is_some() {
            return Err(type_error());
        }
        self.define_class_data(bag, key, value, WRITE, host)?;
        Ok(value)
    }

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
            Op::PrivateField => self.define_private_field(object, key, value, host),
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
            match self.dispatch_constructor_slice(target, new_target, args, 0, host)? {
                Some(value) => Ok(value),
                None => self.run_current(boundary, host),
            }
        })();
        self.callback_depth -= 1;
        self.roots.truncate(base);
        result
    }

    /// The `prototype` `new` reads; a read the realm remembers spends what
    /// the lookup spent (`instance_checks::PrototypeReads`).
    fn constructor_prototype(&mut self, target: V, host: &mut dyn Host) -> Run<V> {
        let remembered = self
            .remembered_prototype_read(target)
            .map(|(storage, slot, fuel)| Ok::<_, Failure>((self.slot_value(storage, slot)?, fuel)))
            .transpose()?
            .filter(|(word, _)| word.handle_id(K::Getter).is_none());
        let proto = if let Some((word, fuel)) = remembered {
            debit(&mut self.remaining, &mut self.state.fuel, fuel)?;
            word
        } else {
            // The lookup's price is read on the call's budget: the
            // lifetime counter stops at its maximum, and its difference
            // across a lookup made there is nothing.
            let (before, reservations) = (self.remaining, self.reservations);
            #[cfg(test)]
            let counted = self.state.fuel;
            let proto = self.get_value(target, Key::Name(b"prototype"), host)?;
            let spent = before.saturating_sub(self.remaining);
            #[cfg(test)]
            let spent = if self.loop_seed == 6 {
                self.state.fuel - counted
            } else {
                spent
            };
            self.remember_prototype_read(target, spent, reservations);
            proto
        };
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

    pub(super) fn dispatch_constructor_slice(
        &mut self,
        mut target: V,
        mut new_target: V,
        args: &[V],
        dest: u32,
        host: &mut dyn Host,
    ) -> Run<Option<V>> {
        let mut owned: Option<Vec<V>> = None;
        let mut classes = Vec::new();
        loop {
            if self.kind_matches(target, K::BoundFn) {
                self.spend(1)?;
                let current = owned.as_deref().unwrap_or(args);
                owned = Some(self.bound_arguments(target, current)?);
                let next = self.bound_target(target)?;
                if target == new_target {
                    new_target = next;
                }
                target = next;
                continue;
            }
            if target.handle_id(K::Class).is_some() {
                let bytes = self.state.heap.record_bytes(target, K::Class)?;
                let words = bytes.as_chunks::<8>().0;
                let ctor = words
                    .first()
                    .map_or(V::UNDEFINED, |w| V::word(u64::from_le_bytes(*w)));
                let derived = words.len() > 3
                    && words
                        .get(1)
                        .is_some_and(|w| V::word(u64::from_le_bytes(*w)) != V::UNDEFINED);
                if ctor == V::UNDEFINED && derived {
                    self.spend(1)?;
                    self.reserve(8)?;
                    classes.push(target);
                    target = self.resolved_proto(target)?;
                    continue;
                }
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
        let current = owned.as_deref().unwrap_or(args);
        // What the walk reached hangs from the caller's target only through
        // the links it followed, which the code a `prototype` read runs may
        // cut: it is held until the constructor's frame holds it.
        let held = self.constructing.len();
        if owned.is_some() || count != 0 {
            self.constructing.extend([target, new_target]);
            self.constructing.extend_from_slice(current);
        }
        let outcome = self.construct_leaf(target, new_target, current, dest, host);
        self.constructing.truncate(held);
        self.continue_derived_fields(fields, outcome?, dest)
    }

    fn construct_leaf(
        &mut self,
        target: V,
        new_target: V,
        args: &[V],
        dest: u32,
        host: &mut dyn Host,
    ) -> Run<Option<V>> {
        let class = target.handle_id(K::Class).is_some();
        let (ctor, derived, class_init, class_template) = if class {
            let bytes = self.state.heap.record_bytes(target, K::Class)?;
            let words = bytes.as_chunks::<8>().0;
            let word = |i: usize| {
                words
                    .get(i)
                    .map_or(V::UNDEFINED, |w| V::word(u64::from_le_bytes(*w)))
            };
            let ctor = word(0);
            let derived = words.len() > 3 && word(1) != V::UNDEFINED;
            (ctor, derived, word(3), word(4))
        } else {
            self.require_constructor(target)?;
            (target, false, V::UNDEFINED, V::UNDEFINED)
        };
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
            let object = self.instance(prototype)?;
            self.root(object)?;
            object
        };
        if class && !derived {
            let init = if class_template == V::UNDEFINED {
                class_init
            } else {
                self.prepare_initializer(target, receiver)?
            };
            if init != V::UNDEFINED {
                let action = if ctor == V::UNDEFINED {
                    suspension::Delivery::Keep(receiver)
                } else {
                    // A single argument fits in the same traced delivery word as
                    // an argument array, including when the argument is undefined.
                    let single = self.fuel_version() >= 11 && args.len() == 1;
                    let arguments = if self.seeded(counts::Seed::DeliveryArgumentDropped) {
                        V::UNDEFINED
                    } else if single {
                        args[0]
                    } else {
                        self.record(K::Array, args, None)?
                    };
                    suspension::Delivery::Constructor {
                        ctor,
                        target: new_target,
                        receiver,
                        arguments,
                        single,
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
        let total = args.len() + 1;
        let mut stack = [V::UNDEFINED; 9];
        let mut heap = Vec::new();
        let argv: &[V] = if total <= stack.len() {
            stack[0] = receiver;
            stack[1..total].copy_from_slice(args);
            &stack[..total]
        } else {
            heap.reserve(total);
            heap.push(receiver);
            heap.extend_from_slice(args);
            &heap
        };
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
