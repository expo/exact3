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

/// Cached constructor metadata for non-derived/derived `K::Class` and plain
/// `K::Closure` constructors with no field initializer or private template.
///
/// Invalidation invariants:
/// 1. Any prototype mutation (`SetProp`, `defineProperty`, `delete`,
///    `setPrototypeOf` on a prototype) and GC bump `feedback.epoch` (and
///    reset `ctor_cache` on `u32::MAX` wrap).
/// 2. Shape retirement bumps `feedback.shapes_generation`.
/// 3. For `K::Class` (`closure_own == V::HOLE`), `"prototype"` on `new_target`
///    was verified non-writable, non-configurable own data property equal to
///    `proto`, and `target` was verified 3-word (`bytes.len() == 24`, no
///    initializer or private template) when non-derived.
/// 4. For `K::Closure` (`closure_own != V::HOLE`), every hit verifies live
///    `closure_own` shape word == `closure_own_shape` AND live inline slot
///    word == `proto`, catching `F.prototype = ...`, `delete F.prototype`,
///    and redefinition as an accessor or non-object.
/// 5. Snapshot/fork/restore starts with an empty `ctor_cache`.
#[derive(Clone, Copy)]
pub(crate) struct CtorEntry {
    pub(crate) class: V,
    pub(crate) new_target: V,
    pub(crate) proto: V,
    pub(crate) ctor: V,
    pub(crate) func: u32,
    pub(crate) proto_fuel: u64,
    pub(crate) epoch: u32,
    pub(crate) shapes_gen: u64,
    pub(crate) closure_own: V,
    pub(crate) closure_own_shape: V,
    pub(crate) closure_proto_word: u16,
    pub(crate) is_derived: bool,
    /// Schedule 11 V1: pre-resolved final shape for leaf field-init constructors
    /// (`shape::DICTIONARY` when normal constructor execution applies).
    pub(crate) final_shape: shape::ShapeId,
}

impl CtorEntry {
    pub(crate) const EMPTY: Self = Self {
        class: V::HOLE,
        new_target: V::HOLE,
        proto: V::HOLE,
        ctor: V::HOLE,
        func: u32::MAX,
        proto_fuel: 0,
        epoch: 0,
        shapes_gen: 0,
        closure_own: V::HOLE,
        closure_own_shape: V::HOLE,
        closure_proto_word: 0,
        is_derived: false,
        final_shape: shape::DICTIONARY,
    };
}

impl Realm {
    /// Defines on `object`, in order, the fields layout `layout` names, with
    /// the values in the registers from `first` (LLP 1189 §12.5). An ordinary
    /// object or instance that has no property and no attribute row takes
    /// the layout's shape and the values in one record, which is what
    /// defining each new key in turn leaves; any other object has each field
    /// defined as the `\0publicField` helper defines it.
    pub(crate) fn define_fields_fast(
        &mut self,
        object: V,
        layout: usize,
        first: usize,
    ) -> Run<bool> {
        let shape = self.state.layouts[layout];
        if shape == shape::DICTIONARY
            || self.state.shapes.full()
            || self.seeded(counts::Seed::FieldsAssign)
            || self.seeded(counts::Seed::FieldDefine)
        {
            return Ok(false);
        }
        let n = self.program()?.shapes[layout].len();
        if n > 64 {
            return Ok(false);
        }
        let Some(own) = self.empty_plain(object)? else {
            return Ok(false);
        };
        self.pay_sized(n)?;
        let mut vals = [V::UNDEFINED; 64];
        let src = if self.frames.last().is_some_and(Frame::in_place) {
            self.active_regs()
        } else {
            &self.regs[..]
        };
        vals[..n].copy_from_slice(&src[first..first + n]);
        #[cfg(debug_assertions)]
        counts::bump(&self.state.counts.ordinary_fields, n as u64);
        self.doing(n);
        let scratch = self.roots.len();
        let res = self.pack_object_values(shape, &vals[..n], Some(own));
        self.roots.truncate(scratch);
        res?;
        Ok(true)
    }

    pub(super) fn define_fields(
        &mut self,
        object: V,
        layout: usize,
        first: usize,
        host: &mut dyn Host,
    ) -> Run<()> {
        if self.define_fields_fast(object, layout, first)? {
            return Ok(());
        }
        let program = self.program()?;
        let keys = &program.shapes[layout];
        self.pay_sized(keys.len())?;
        let assign = self.seeded(counts::Seed::FieldsAssign);
        // Each field's name is rooted while that field is defined, no longer.
        let base = self.roots.len();
        for (i, &id) in keys.iter().enumerate() {
            let verify::Literal::String(bytes) = &program.constants[id as usize] else {
                unreachable!("a shape names string constants")
            };
            self.doing(1);
            let name = self.constant_string(id as usize, bytes)?;
            self.root(name)?;
            let value = if self.frames.last().is_some_and(Frame::in_place) {
                self.active_regs()[first + i]
            } else {
                self.regs[first + i]
            };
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
            Some((K::Instance, id)) if !self.state.heap.has_side(id, heap::SIDE_ATTR) => {
                self.word(object, K::Instance, 0)?
            }
            _ => return Ok(None),
        };
        let Some((K::Object, id)) = own.reference() else {
            return Ok(None);
        };
        Ok((!self
            .state
            .heap
            .has_side(id, heap::SIDE_ATTR | heap::SIDE_VIEW))
        .then_some(own))
    }

    /// Such storage with no property, so every key is new to it.
    pub(super) fn empty_plain(&self, object: V) -> Run<Option<V>> {
        Ok(match self.plain_storage(object)? {
            Some(own) if self.object_shape(own)? == shape::ShapeId(0) => Some(own),
            _ => None,
        })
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
                self.invalidate_prototypes();
                Ok(object)
            }
            Op::PublicField => {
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
                    self.invalidate_prototypes();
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
        if self.state.heap.has_side(id, heap::SIDE_PRIVATE) {
            if let Some(&bag) = self.state.private.get(&id) {
                return Ok(bag);
            }
        }
        self.materialize_record(object)?;
        let bag = self.empty_object()?;
        self.root(bag)?;
        self.reserve(24)?;
        self.state.private.insert(id, bag);
        self.state.heap.set_side(id, heap::SIDE_PRIVATE);
        self.state.attr_bytes += 24;
        self.state.tables_charge += 24;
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
            match self.dispatch_constructor(target, new_target, args, 0, host)? {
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

    #[inline(always)]
    fn ctor_cache_slot(target: V, new_target: V) -> usize {
        ((target.bits() ^ new_target.bits().rotate_left(13)) as usize) & 7
    }

    #[inline]
    pub(crate) fn lookup_ctor_cache(&self, target: V, new_target: V) -> Option<CtorEntry> {
        #[cfg(debug_assertions)]
        if self.seeded(counts::Seed::SiteMiss)
            || self.seeded(counts::Seed::InstanceRead)
            || self.seeded(counts::Seed::OrdinaryStorage)
            || self.seeded(counts::Seed::FrameCopy)
            || self.seeded(counts::Seed::ClosureRead)
            || self.seeded(counts::Seed::FieldDefine)
            || self.seeded(counts::Seed::FieldLookup)
            || self.seeded(counts::Seed::ChargeAfterRefusal)
            || self.seeded(counts::Seed::StaleCallArgument)
            || self.seeded(counts::Seed::FieldBeforeCharge)
            || self.seeded(counts::Seed::ShapeReusedAcrossClasses)
        {
            return None;
        }
        let entry = self.ctor_cache[Self::ctor_cache_slot(target, new_target)];
        if entry.class != target
            || entry.new_target != new_target
            || entry.epoch != self.feedback.epoch
            || entry.shapes_gen != self.feedback.shapes_generation
        {
            return None;
        }
        if entry.closure_own != V::HOLE {
            let bytes = self
                .state
                .heap
                .record_bytes(entry.closure_own, K::Object)
                .ok()?;
            if heap::word_at(bytes, 0).ok()? != entry.closure_own_shape
                || heap::word_at(bytes, entry.closure_proto_word as usize).ok()? != entry.proto
            {
                return None;
            }
        }
        Some(entry)
    }

    /// Schedule 11 V1: checks whether `proto`'s prototype chain is guarded and
    /// free of every field name in `func`'s `CtorPlan`, and resolves the final
    /// `ShapeId` for single-shot construction.
    fn resolve_ctor_plan_shape(&mut self, proto: V, func: u32) -> Run<Option<shape::ShapeId>> {
        if self.alloc_variant & VARIANT_FINAL_NEW == 0
            || self.fuel_version() < 6
            || self.state.shapes.full()
        {
            return Ok(None);
        }
        let program = self.program()?;
        let Some(plan) = program.functions[func as usize].ctor_plan.as_ref() else {
            return Ok(None);
        };
        let mut current = proto;
        let mut hops = 0usize;
        while current != V::NULL {
            hops += 1;
            if hops > 32 || !matches!(current.reference(), Some((K::Object | K::Instance, _))) {
                return Ok(None);
            }
            let owner = self.own_object(current)?;
            if owner.handle_id(K::Object).is_none()
                || (owner != self.state.object_proto && !self.has_cell(owner))
            {
                return Ok(None);
            }
            if !plan.fields.is_empty() {
                let oshape = self.object_shape(owner)?;
                if oshape == shape::DICTIONARY {
                    let bytes = self.state.heap.record_bytes(owner, K::Object)?;
                    let pairs = bytes.len() / 8;
                    let mut i = 1;
                    while i + 1 < pairs {
                        let k = heap::word_at(bytes, i)?;
                        if let Ok(kb) = self.state.heap.record_bytes(k, K::String) {
                            for &(key_c, _) in &plan.fields {
                                if let verify::Literal::String(name) =
                                    &program.constants[key_c as usize]
                                {
                                    if kb == name.as_slice() {
                                        return Ok(None);
                                    }
                                }
                            }
                        }
                        i += 2;
                    }
                } else {
                    for &(key_c, _) in &plan.fields {
                        if let verify::Literal::String(name) = &program.constants[key_c as usize] {
                            if self
                                .state
                                .shapes
                                .find_name_slot_unmetered(oshape, name)
                                .is_some()
                            {
                                return Ok(None);
                            }
                        }
                    }
                }
            }
            current = if current.handle_id(K::Object).is_some() {
                self.proto_of(current)?
            } else {
                self.word(current, K::Instance, 1)?
            };
        }
        let mut s = shape::ShapeId(0);
        for &(key_c, _) in &plan.fields {
            let verify::Literal::String(name) = &program.constants[key_c as usize] else {
                return Ok(None);
            };
            s = self.transition_key(
                s,
                shape::ShapeKey::Name(std::sync::Arc::from(name.as_slice())),
            )?;
            if s == shape::DICTIONARY {
                return Ok(None);
            }
        }
        Ok(Some(s))
    }

    /// Schedule 11 V1: allocates an instance with `final_shape` and its leaf
    /// constructor fields initialized in place under one deterministic charge.
    fn alloc_final_plan_instance(
        &mut self,
        proto: V,
        func: u32,
        final_shape: shape::ShapeId,
        args: &[V],
    ) -> Run<V> {
        let mut vals = [V::UNDEFINED; 16];
        let count = {
            let program = self.program_ref()?;
            let plan = program.functions[func as usize]
                .ctor_plan
                .as_ref()
                .ok_or_else(type_error)?;
            for (dst, &(_, src)) in vals.iter_mut().zip(&plan.fields) {
                *dst = match src {
                    verify::CtorFieldSrc::Param(idx) => {
                        args.get(idx as usize).copied().unwrap_or(V::UNDEFINED)
                    }
                    verify::CtorFieldSrc::Const(v) => v,
                };
            }
            plan.fields.len()
        };
        self.spend(1 + count as u64)?;
        let scratch = self.roots.len();
        let own = if count == 0 {
            self.empty_object()
        } else {
            self.pack_object_values(final_shape, &vals[..count], None)
        };
        self.roots.truncate(scratch);
        let own = own?;
        self.record(K::Instance, &[own, proto], None)
    }

    fn remember_ctor_cache(
        &mut self,
        target: V,
        new_target: V,
        derived: bool,
        ctor: V,
        proto: V,
        proto_fuel: u64,
        final_shape: shape::ShapeId,
    ) {
        let epoch = self.feedback.epoch;
        let shapes_gen = self.feedback.shapes_generation;
        if target.handle_id(K::Class).is_some() {
            if derived {
                if ctor.handle_id(K::Closure).is_none() || new_target.handle_id(K::Class).is_none()
                {
                    return;
                }
                let Ok(func) = self.function(ctor) else {
                    return;
                };
                let slot = Self::ctor_cache_slot(target, new_target);
                self.ctor_cache[slot] = CtorEntry {
                    class: target,
                    new_target,
                    proto: V::HOLE,
                    ctor,
                    func,
                    proto_fuel: 0,
                    epoch,
                    shapes_gen,
                    closure_own: V::HOLE,
                    closure_own_shape: V::HOLE,
                    closure_proto_word: 0,
                    is_derived: true,
                    final_shape: shape::DICTIONARY,
                };
                return;
            }
            // Non-derived class: require no field initializer (word 3) and no
            // private template (word 4), and non-writable, non-configurable own
            // `"prototype"` data property on `new_target` equal to `proto`.
            let Ok(bytes) = self.state.heap.record_bytes(target, K::Class) else {
                return;
            };
            let plain_class = bytes.len() == 24
                || (bytes.len() == 40
                    && heap::word_at(bytes, 3).ok() == Some(V::UNDEFINED)
                    && heap::word_at(bytes, 4).ok() == Some(V::UNDEFINED));
            if !plain_class {
                return;
            }
            if new_target.handle_id(K::Class).is_none() {
                return;
            }
            let Ok(nt_own) = self.own_object(new_target) else {
                return;
            };
            if nt_own.handle_id(K::Object).is_none() {
                return;
            }
            let Ok(shape) = self.object_shape(nt_own) else {
                return;
            };
            if shape == shape::DICTIONARY {
                return;
            }
            let Some(prop_slot) = self
                .state
                .shapes
                .find_name_slot_unmetered(shape, b"prototype")
            else {
                return;
            };
            if self.flags(nt_own, Some(prop_slot), 7) & (WRITE | CONFIGURE) != 0 {
                return;
            }
            let Ok(val) = self.slot_value(nt_own, prop_slot) else {
                return;
            };
            if val != proto || self.kind_matches(val, K::Getter) || !proto.is_object() {
                return;
            }
            let func = if ctor == V::UNDEFINED {
                u32::MAX
            } else {
                let Ok(func) = self.function(ctor) else {
                    return;
                };
                func
            };
            let slot = Self::ctor_cache_slot(target, new_target);
            self.ctor_cache[slot] = CtorEntry {
                class: target,
                new_target,
                proto,
                ctor,
                func,
                proto_fuel,
                epoch,
                shapes_gen,
                closure_own: V::HOLE,
                closure_own_shape: V::HOLE,
                closure_proto_word: 0,
                is_derived: false,
                final_shape,
            };
        } else if !derived
            && target == new_target
            && target.handle_id(K::Closure).is_some()
            && proto.is_object()
        {
            let Ok(func) = self.function(target) else {
                return;
            };
            let Ok(own) = self.own_object(target) else {
                return;
            };
            if own.handle_id(K::Object).is_none() {
                return;
            }
            let Ok(shape) = self.object_shape(own) else {
                return;
            };
            if shape == shape::DICTIONARY {
                return;
            }
            let Some(prop_slot) = self
                .state
                .shapes
                .find_name_slot_unmetered(shape, b"prototype")
            else {
                return;
            };
            let word_idx = prop_slot / 2;
            if word_idx == 0 || word_idx > shape::INLINE {
                return;
            }
            let Ok(own_bytes) = self.state.heap.record_bytes(own, K::Object) else {
                return;
            };
            if heap::word_at(own_bytes, word_idx).ok() != Some(proto)
                || self.kind_matches(proto, K::Getter)
            {
                return;
            }
            let slot = Self::ctor_cache_slot(target, new_target);
            self.ctor_cache[slot] = CtorEntry {
                class: target,
                new_target,
                proto,
                ctor: target,
                func,
                proto_fuel,
                epoch,
                shapes_gen,
                closure_own: own,
                closure_own_shape: V::number(f64::from(shape.0)),
                closure_proto_word: word_idx as u16,
                is_derived: false,
                final_shape,
            };
        }
    }

    /// Runs a cached constructor call from caller registers `base + arg_start`
    /// (`ctor_argc` arguments, `raw_argc` total args passed to `\0construct`).
    /// Returns `Ok(Some((func, ctor)))` when a constructor frame was pushed,
    /// or `Ok(None)` when a default empty constructor wrote `receiver` directly.
    pub(crate) fn run_cached_construct_regs(
        &mut self,
        entry: CtorEntry,
        base: usize,
        arg_start: usize,
        ctor_argc: usize,
        raw_argc: usize,
        dest: u32,
    ) -> Run<Option<(u32, V)>> {
        self.count_call(counts::NATIVE);
        #[cfg(debug_assertions)]
        self.executed
            .insert(((Group::Global as u32) << 16) | Op::Construct as u32);
        self.spend(raw_argc as u64)?;
        if entry.proto_fuel != 0 {
            self.spend(entry.proto_fuel)?;
        }
        self.check_frame_limit()?;
        let in_place = self.frames.last().is_some_and(Frame::in_place);
        if entry.final_shape != shape::DICTIONARY {
            let mut arg_buf = [V::UNDEFINED; 16];
            let n = ctor_argc.min(arg_buf.len());
            if in_place {
                arg_buf[..n].copy_from_slice(&self.active_regs()[arg_start..arg_start + n]);
            } else {
                let from = base + arg_start;
                arg_buf[..n].copy_from_slice(&self.regs[from..from + n]);
            }
            let receiver = self.alloc_final_plan_instance(
                entry.proto,
                entry.func,
                entry.final_shape,
                &arg_buf[..n],
            )?;
            if dest != call::DISCARD {
                self.set_top_reg(dest as usize, receiver);
            }
            return Ok(None);
        }
        let receiver = if entry.is_derived {
            V::UNDEFINED
        } else {
            let own = self.empty_object()?;
            self.record(K::Instance, &[own, entry.proto], None)?
        };
        if entry.ctor == V::UNDEFINED {
            if dest != call::DISCARD {
                self.set_top_reg(dest as usize, receiver);
            }
            return Ok(None);
        }
        let mut stack = [V::UNDEFINED; 9];
        let mut heap = Vec::new();
        let argv: &[V] = if ctor_argc < stack.len() {
            stack[0] = receiver;
            if in_place {
                stack[1..1 + ctor_argc]
                    .copy_from_slice(&self.active_regs()[arg_start..arg_start + ctor_argc]);
            } else {
                let from = base + arg_start;
                stack[1..1 + ctor_argc].copy_from_slice(&self.regs[from..from + ctor_argc]);
            }
            &stack[..1 + ctor_argc]
        } else {
            heap.reserve_exact(ctor_argc + 1);
            heap.push(receiver);
            if in_place {
                heap.extend_from_slice(&self.active_regs()[arg_start..arg_start + ctor_argc]);
            } else {
                let from = base + arg_start;
                heap.extend_from_slice(&self.regs[from..from + ctor_argc]);
            }
            &heap
        };
        self.constructor_frame_known(
            entry.ctor,
            entry.func,
            entry.new_target,
            receiver,
            argv,
            dest,
        )?;
        Ok(Some((entry.func, entry.ctor)))
    }

    fn run_cached_construct_slice(
        &mut self,
        entry: CtorEntry,
        args: &[V],
        dest: u32,
    ) -> Run<Option<V>> {
        if entry.proto_fuel != 0 {
            self.spend(entry.proto_fuel)?;
        }
        self.check_frame_limit()?;
        if entry.final_shape != shape::DICTIONARY {
            let receiver =
                self.alloc_final_plan_instance(entry.proto, entry.func, entry.final_shape, args)?;
            return Ok(Some(receiver));
        }
        let receiver = if entry.is_derived {
            V::UNDEFINED
        } else {
            let own = self.empty_object()?;
            self.record(K::Instance, &[own, entry.proto], None)?
        };
        if entry.ctor == V::UNDEFINED {
            return Ok(Some(receiver));
        }
        let mut stack = [V::UNDEFINED; 9];
        let mut heap = Vec::new();
        let argv: &[V] = if args.len() < stack.len() {
            stack[0] = receiver;
            stack[1..1 + args.len()].copy_from_slice(args);
            &stack[..1 + args.len()]
        } else {
            heap.reserve_exact(args.len() + 1);
            heap.push(receiver);
            heap.extend_from_slice(args);
            &heap
        };
        self.constructor_frame_known(
            entry.ctor,
            entry.func,
            entry.new_target,
            receiver,
            argv,
            dest,
        )?;
        Ok(None)
    }

    pub(super) fn dispatch_constructor(
        &mut self,
        mut target: V,
        mut new_target: V,
        args: &[V],
        dest: u32,
        host: &mut dyn Host,
    ) -> Run<Option<V>> {
        if let Some(entry) = self.lookup_ctor_cache(target, new_target) {
            return self.run_cached_construct_slice(entry, args, dest);
        }
        let mut owned: Option<Vec<V>> = None;
        let mut classes = Vec::new();
        loop {
            if self.kind_matches(target, K::BoundFn) {
                self.spend(1)?;
                let cur = owned.as_deref().unwrap_or(args);
                owned = Some(self.bound_arguments(target, cur)?);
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
        let allow_cache = owned.is_none() && classes.is_empty();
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
        let final_args = owned.as_deref().unwrap_or(args);
        let outcome =
            self.construct_leaf(target, new_target, final_args, dest, allow_cache, host)?;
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
        allow_cache: bool,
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
        let before_epoch = self.feedback.epoch;
        let before_gen = self.feedback.shapes_generation;
        let (receiver, proto, proto_fuel, proto_pure) = if derived {
            (V::UNDEFINED, V::HOLE, 0u64, true)
        } else {
            let before_fuel = self.state.fuel;
            let before_res = self.reservations;
            let prototype = self.constructor_prototype(new_target, host)?;
            let proto_fuel = self.state.fuel - before_fuel;
            let proto_pure = self.reservations == before_res;
            if self.alloc_variant & VARIANT_FINAL_NEW != 0 && ctor != V::UNDEFINED {
                let plain = if class {
                    self.state
                        .heap
                        .record_bytes(target, K::Class)
                        .ok()
                        .is_some_and(|bytes| {
                            bytes.len() == 24
                                || (bytes.len() == 40
                                    && heap::word_at(bytes, 3).ok() == Some(V::UNDEFINED)
                                    && heap::word_at(bytes, 4).ok() == Some(V::UNDEFINED))
                        })
                } else {
                    true
                };
                if plain {
                    if prototype.is_object() {
                        self.root(prototype)?;
                    }
                    self.mark_proto(prototype)?;
                    let func = self.function(ctor)?;
                    if let Some(final_shape) = self.resolve_ctor_plan_shape(prototype, func)? {
                        let receiver =
                            self.alloc_final_plan_instance(prototype, func, final_shape, args)?;
                        if allow_cache
                            && proto_pure
                            && self.feedback.epoch == before_epoch
                            && self.feedback.shapes_generation == before_gen
                        {
                            self.remember_ctor_cache(
                                target,
                                new_target,
                                false,
                                ctor,
                                prototype,
                                proto_fuel,
                                final_shape,
                            );
                        }
                        return Ok(Some(receiver));
                    }
                }
            }
            let object = self.instance(prototype)?;
            self.root(object)?;
            (object, prototype, proto_fuel, proto_pure)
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
        if allow_cache
            && proto_pure
            && self.feedback.epoch == before_epoch
            && self.feedback.shapes_generation == before_gen
        {
            self.remember_ctor_cache(
                target,
                new_target,
                derived,
                ctor,
                proto,
                proto_fuel,
                shape::DICTIONARY,
            );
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
            self.aux_charge -= DerivedFields::BYTES;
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
                self.aux_charge += DerivedFields::BYTES;
                return Ok(None);
            };
            fields.remaining -= 1;
            let class = self.word(fields.classes, K::Array, fields.remaining)?;
            result = self.dispatch_initializer(class, receiver, dest)?;
        }
        Ok(result)
    }

    fn constructor_frame_known(
        &mut self,
        ctor: V,
        func: u32,
        new_target: V,
        receiver: V,
        argv: &[V],
        dest: u32,
    ) -> Run<()> {
        self.ensure_roots(argv, Some(new_target), |_| 24)?;
        self.constructors.push(Construction {
            depth: self.frames.len() + 1,
            target: new_target,
            receiver,
        });
        self.aux_charge += 24;
        self.count_call(counts::ORDINARY);
        let result = self.frame(func, ctor, argv, dest);
        if result.is_err() {
            self.constructors.pop();
            self.aux_charge -= 24;
        }
        result
    }

    pub(super) fn constructor_frame(
        &mut self,
        ctor: V,
        new_target: V,
        receiver: V,
        args: &[V],
        dest: u32,
    ) -> Run<()> {
        let mut stack = [V::UNDEFINED; 9];
        let mut heap = Vec::new();
        let argv: &[V] = if args.len() < stack.len() {
            stack[0] = receiver;
            stack[1..1 + args.len()].copy_from_slice(args);
            &stack[..1 + args.len()]
        } else {
            heap.reserve_exact(args.len() + 1);
            heap.push(receiver);
            heap.extend_from_slice(args);
            &heap
        };
        let func = self.function(ctor)?;
        self.constructor_frame_known(ctor, func, new_target, receiver, argv, dest)
    }
}
