use super::*;
use exact_js_builtins_core as core;
use heap::type_error;
use seam::Key;

const TYPED: u32 = 1 << 16;
const PROTOTYPE: u32 = 1 << 17;
const ITERATOR: u32 = 1 << 18;
/// `%Array.prototype.values%`, the realm's original, from fuel schedule 6.
const ARRAY_VALUES: u32 = (1 << 18) | 11;

impl Realm {
    pub(super) fn install_selected_globals(&mut self, global: V) -> Run<()> {
        let units = self.program()?.units;
        if units & BuiltinUnit::Proxy as u32 != 0 {
            self.install_proxy_globals(global)?;
        }
        if units & BuiltinUnit::BigInt as u32 != 0 {
            self.root(global)?;
            let bigint = self.core_global(b"BigInt")?;
            self.named_hidden(global, b"BigInt", bigint)?;
            if units & BuiltinUnit::TypedArrays as u32 != 0 {
                for name in [b"BigInt64Array".as_slice(), b"BigUint64Array"] {
                    if let Some(id) = self.typed()?.global(name) {
                        let constructor = self.typed_global(id)?.0;
                        self.named_hidden(global, name, constructor)?;
                    }
                }
            }
        }
        if self.program()?.uses_date {
            self.root(global)?;
            let date = self.core_global(b"Date")?;
            self.named_hidden(global, b"Date", date)?;
        }
        if units & BuiltinUnit::Intl as u32 != 0 {
            self.install_intl(global)?;
        }
        Ok(())
    }

    pub(super) fn remember_intrinsic(&mut self, key: u32, value: V) -> Run<()> {
        self.root(value)?;
        self.reserve(24)?;
        self.state.intrinsics.insert(key, value);
        Ok(())
    }

    /// Whether a for-of loop over `iterable`, whose iteration method is
    /// `method`, may step the array by index: the iterable is an array, the
    /// method is this realm's `Array.prototype.values`, and the iterator it
    /// would make finds this realm's own `next` and no `return` on its
    /// prototype chain, so no program can tell the two routes apart. Before
    /// anything has made the array iterator's prototype, the loop takes the
    /// ordinary route, which makes it.
    pub(super) fn unobserved_array_iteration(&mut self, iterable: V, method: V) -> Run<bool> {
        if !self.kind_matches(iterable, K::Array)
            || self.builtin_identity(method)?.and_then(V::native) != Some(("array", "values"))
        {
            return Ok(false);
        }
        // While no prototype has changed since a check found the iteration
        // unobserved, the answer stands, and pays what the check debited.
        if let Some((epoch, fuel)) = self.feedback.array_iteration {
            if epoch == self.feedback.epoch {
                self.spend(fuel)?;
                return Ok(true);
            }
        }
        let Some(&proto) = self.state.intrinsics.get(&ITERATOR) else {
            return Ok(false);
        };
        let before = self.state.fuel;
        let next = match self.property(proto, seam::Key::Name(b"next"))? {
            Some((_, next)) => self.builtin_identity(next)?.and_then(V::native),
            None => None,
        };
        if next != Some(("iterator", "next")) {
            return Ok(false);
        }
        let mut holder = proto;
        // The chain is the iterator prototypes and `Object.prototype`.
        for _ in 0..4 {
            if holder == V::NULL {
                let fuel = self.state.fuel - before;
                // A change to a marked prototype advances the epoch, as one
                // to `Object.prototype` does.
                self.mark_proto(proto)?;
                let parent = self.proto_of(proto)?;
                self.mark_proto(parent)?;
                self.feedback.array_iteration = Some((self.feedback.epoch, fuel));
                return Ok(true);
            }
            if !self.kind_matches(holder, K::Object)
                || self.property(holder, seam::Key::Name(b"return"))?.is_some()
            {
                return Ok(false);
            }
            holder = self.proto_of(holder)?;
        }
        Ok(false)
    }

    pub(super) fn core_global(&mut self, name: &[u8]) -> Run<V> {
        #[cfg(debug_assertions)]
        if name.starts_with(b"\0") {
            counts::bump(&self.state.counts.helper_searches, 1);
        }
        let value = V::builtin("global", name).ok_or_else(type_error)?;
        if name.starts_with(b"\0") {
            return Ok(value);
        }
        if name == b"Function" {
            self.function_prototype()?;
            return Ok(self.state.function_ctor);
        }
        if name == b"Object" {
            self.standard_prototype()?;
        }
        if let Some(family) = core::FAMILIES
            .iter()
            .find(|f| f.constructor.as_bytes() == name)
        {
            return self.core_family(*family).map(|(ctor, _)| ctor);
        }
        let key = u32::from(value.core_id().ok_or_else(type_error)?);
        if let Some(&existing) = self.state.intrinsics.get(&key) {
            return Ok(existing);
        }
        let (_, name) = value.native().ok_or_else(type_error)?;
        let object = if matches!(name, "Math" | "JSON") {
            let object = self.empty_object()?;
            self.root(object)?;
            self.install_core_members(object, name)?;
            if self
                .state
                .globals
                .get(4)
                .is_some_and(|&v| self.kind_matches(v, K::Object))
            {
                let tag = self.well_known_symbol(b"toStringTag")?;
                let label = self.text(name.as_bytes())?;
                self.root(label)?;
                self.store_property(object, tag, label)?;
                let (slot, _) = self
                    .property(object, Key::Word(tag))?
                    .ok_or_else(type_error)?;
                self.set_flags(object, slot, 4)?;
            }
            object
        } else {
            self.builtin_function(
                value,
                name.as_bytes(),
                if name == "parseInt" { 2 } else { 1 },
            )?
        };
        self.remember_intrinsic(key, object)?;
        Ok(object)
    }

    pub(super) fn symbol_member(&mut self, object: V, key: &[u8], value: V, flags: u8) -> Run<()> {
        self.root(value)?;
        let key = self.well_known_symbol(key)?;
        self.store_property(object, key, value)?;
        let own = self.own_object(object)?;
        let (slot, _) = self.property(own, Key::Word(key))?.ok_or_else(type_error)?;
        self.set_flags(own, slot, flags)
    }

    pub(super) fn install_core_members(&mut self, object: V, group: &str) -> Run<()> {
        let schedule = self.fuel_version();
        for (id, name, length) in core::members(group) {
            if core::introduced(id) > schedule {
                continue;
            }
            #[cfg(test)]
            if self.without_annex_b && annex_b_tests::ANNEX_B.contains(&name) {
                continue;
            }
            let member = self.builtin_function(V::core_method(id), name.as_bytes(), length)?;
            self.named_hidden(object, name.as_bytes(), member)?;
        }
        for (name, value) in core::constants(group) {
            self.named_flags(object, name.as_bytes(), V::number(value), 0)?;
        }
        Ok(())
    }

    pub(super) fn install_object_family(&mut self) -> Run<()> {
        self.core_family(core::FAMILIES[0])?;
        Ok(())
    }
    fn core_family(&mut self, family: core::Family) -> Run<(V, V)> {
        let name = family.constructor.as_bytes();
        let identity = V::builtin("global", name).ok_or_else(type_error)?;
        let key = u32::from(identity.core_id().ok_or_else(type_error)?);
        if let Some(&ctor) = self.state.intrinsics.get(&key) {
            return Ok((
                ctor,
                self.state
                    .intrinsics
                    .get(&(PROTOTYPE | key))
                    .copied()
                    .ok_or_else(type_error)?,
            ));
        }
        let proto = if name == b"Object" {
            self.state.object_proto
        } else if name == b"Iterator" {
            self.iterator_prototype(false)?
        } else {
            self.standard_prototype()?;
            match name {
                b"Array" => self.record(K::Array, &[], None)?,
                b"String" => {
                    let primitive = self.text(b"")?;
                    self.box_primitive(primitive)?
                }
                b"Number" => self.box_primitive(V::int(0))?,
                b"Boolean" => self.box_primitive(V::bool(false))?,
                _ => self.empty_object()?,
            }
        };
        self.root(proto)?;
        // The prototype object has its own prototype even when it carries
        // primitive or indexed storage.
        if name != b"Object" {
            self.set_direct_proto(proto, self.state.object_proto)?;
        }
        let ctor = self.builtin_function(identity, name, family.length)?;
        self.root(ctor)?;
        self.install_core_members(ctor, family.constructor)?;
        if name != b"Iterator" {
            self.install_core_members(proto, family.methods)?;
        }
        if name == b"Set" {
            let (_, values) = self
                .property(proto, Key::Name(b"values"))?
                .ok_or_else(type_error)?;
            self.named_hidden(proto, b"keys", values)?;
            if self
                .state
                .globals
                .get(4)
                .is_some_and(|&value| value.handle_id(K::Object).is_some())
            {
                let iterator = self.well_known_symbol(b"iterator")?;
                self.store_property(proto, iterator, values)?;
                let (slot, _) = self
                    .property(proto, Key::Word(iterator))?
                    .ok_or_else(type_error)?;
                self.hide_property(proto, slot)?;
            }
        }
        self.named_flags(ctor, b"prototype", proto, 0)?;
        self.named_hidden(proto, b"constructor", ctor)?;
        let legacy_accessor = self.fuel_version() >= 4;
        #[cfg(test)]
        let legacy_accessor = legacy_accessor && !self.without_annex_b;
        if name == b"Object" && legacy_accessor {
            let mut methods = [V::UNDEFINED; 2];
            for (slot, (id, name, length)) in core::members("object-proto").enumerate() {
                let method = self.builtin_function(V::core_method(id), name.as_bytes(), length)?;
                self.root(method)?;
                methods[slot] = method;
            }
            let property = self.record(K::Getter, &methods, None)?;
            self.named_flags(proto, b"__proto__", property, 4)?;
        }
        let own = self.own_object(proto)?;
        if name == b"Array" {
            self.install_array_iterator(own)?;
            if self.fuel_version() >= 6 {
                let (_, values) = self
                    .property(own, Key::Name(b"values"))?
                    .ok_or_else(type_error)?;
                self.remember_intrinsic(ARRAY_VALUES, values)?;
            }
            if self
                .state
                .globals
                .get(4)
                .is_some_and(|&v| self.kind_matches(v, K::Object))
            {
                let symbol = self.well_known_symbol(b"species")?;
                let identity =
                    V::builtin("array-keyed", b"get [Symbol.species]").ok_or_else(type_error)?;
                let getter = self.builtin_function(identity, b"get [Symbol.species]", 0)?;
                let value = self.record(K::Getter, &[getter, V::UNDEFINED], None)?;
                self.root(value)?;
                let own = self.own_object(ctor)?;
                self.store_property(own, symbol, value)?;
                let (slot, _) = self
                    .property(own, Key::Word(symbol))?
                    .ok_or_else(type_error)?;
                self.set_flags(own, slot, 4)?;
            }
        }
        if name == b"Map" {
            self.install_iterator_alias(proto, "map", b"entries")?;
        }
        let current = self.fuel_version() >= 4;
        // Promise[@@species] is present whenever the realm has its symbol
        // registry, as Array's is, not only once a program names it.
        let registry = self
            .state
            .globals
            .get(4)
            .is_some_and(|&v| self.kind_matches(v, K::Object));
        if name == b"Promise" && current && registry {
            self.well_known_symbol(b"species")?;
            let name = b"get [Symbol.species]";
            let identity = V::builtin("promise-keyed", name).ok_or_else(type_error)?;
            let method = self.builtin_function(identity, name, 0)?;
            let getter = self.record(K::Getter, &[method, V::UNDEFINED], None)?;
            self.symbol_member(ctor, b"species", getter, 4)?;
        }
        if name == b"String" {
            self.install_iterator_alias(own, "string-keyed", b"[Symbol.iterator]")?;
            // The verified unit mask selects the method; loading such a
            // program, or restoring its image, requires the provider.
            if self.program()?.units & BuiltinUnit::Normalize as u32 != 0 {
                self.install_core_members(own, "normalize")?;
            }
            for (alias, method) in [
                (b"trimLeft".as_slice(), b"trimStart".as_slice()),
                (b"trimRight", b"trimEnd"),
            ]
            .into_iter()
            .filter(|_| legacy_accessor)
            {
                let (_, function) = self
                    .property(own, Key::Name(method))?
                    .ok_or_else(type_error)?;
                self.named_hidden(proto, alias, function)?;
            }
        }
        if name == b"Date" {
            let (_, utc) = self
                .property(proto, Key::Name(b"toUTCString"))?
                .ok_or_else(type_error)?;
            self.named_hidden(proto, b"toGMTString", utc)?;
            if self
                .state
                .globals
                .get(4)
                .is_some_and(|&value| value.handle_id(K::Object).is_some())
            {
                let tag = self.well_known_symbol(b"toPrimitive")?;
                let identity =
                    V::builtin("date-keyed", b"[Symbol.toPrimitive]").ok_or_else(type_error)?;
                let method = self.builtin_function(identity, b"[Symbol.toPrimitive]", 1)?;
                self.root(method)?;
                self.store_property(proto, tag, method)?;
                let (slot, _) = self
                    .property(proto, Key::Word(tag))?
                    .ok_or_else(type_error)?;
                self.set_flags(proto, slot, 4)?;
            }
        }
        if name == b"BigInt" {
            let tag = self.well_known_symbol(b"toStringTag")?;
            let label = self.text(b"BigInt")?;
            self.root(label)?;
            self.store_property(proto, tag, label)?;
            let (slot, _) = self
                .property(proto, Key::Word(tag))?
                .ok_or_else(type_error)?;
            self.set_flags(proto, slot, 4)?;
        }
        if name == b"Symbol" {
            for name in [
                b"iterator".as_slice(),
                b"asyncIterator",
                b"toStringTag",
                b"toPrimitive",
                b"hasInstance",
                b"species",
                b"isConcatSpreadable",
                b"unscopables",
            ] {
                let symbol = self.well_known_symbol(name)?;
                self.named_flags(ctor, name, symbol, 0)?;
            }
            let key = self.well_known_symbol(b"toPrimitive")?;
            let identity =
                V::builtin("symbol-keyed", b"[Symbol.toPrimitive]").ok_or_else(type_error)?;
            let method = self.builtin_function(identity, b"[Symbol.toPrimitive]", 1)?;
            self.root(method)?;
            self.store_property(proto, key, method)?;
            let (slot, _) = self
                .property(proto, Key::Word(key))?
                .ok_or_else(type_error)?;
            self.set_flags(proto, slot, 4)?;
        }
        if self.state.regexp.is_some() {
            if name == b"Symbol" {
                for name in crate::regexp::PATTERN_SYMBOLS {
                    let symbol = self.well_known_symbol(name)?;
                    self.named_flags(ctor, name, symbol, 0)?;
                }
            }
            if name == b"String" {
                self.install_regexp_string_methods(proto)?;
            }
        }
        self.remember_intrinsic(PROTOTYPE | key, proto)?;
        self.remember_intrinsic(key, ctor)?;
        Ok((ctor, proto))
    }

    pub(super) fn well_known_symbol(&mut self, name: &[u8]) -> Run<V> {
        let registry = self.state.globals.get(4).copied().ok_or_else(type_error)?;
        if let Some((_, value)) = self.property(registry, Key::Name(name))? {
            return Ok(value);
        }
        let key = self.text(name)?;
        self.root(key)?;
        let symbol = self.record(K::Symbol, &[key], None)?;
        self.root(symbol)?;
        self.store_property(registry, key, symbol)?;
        Ok(symbol)
    }

    pub(super) fn install_array_iterator(&mut self, obj: V) -> Run<()> {
        self.install_iterator_alias(obj, "array", b"values")
    }

    /// From fuel schedule 6 an arguments object's `@@iterator` is the realm's
    /// original array values intrinsic, including after replacement of the public property.
    pub(super) fn install_arguments_iterator(&mut self, obj: V) -> Run<()> {
        if !self
            .state
            .globals
            .get(4)
            .is_some_and(|&v| self.kind_matches(v, K::Object))
        {
            return Ok(());
        }
        let iterator = self.well_known_symbol(b"iterator")?;
        self.root(iterator)?;
        let member = match self.state.intrinsics.get(&ARRAY_VALUES) {
            Some(&member) => member,
            None => {
                let array = core::FAMILIES
                    .iter()
                    .find(|family| family.constructor == "Array")
                    .copied()
                    .ok_or_else(type_error)?;
                self.core_family(array)?;
                *self
                    .state
                    .intrinsics
                    .get(&ARRAY_VALUES)
                    .ok_or_else(type_error)?
            }
        };
        self.root(member)?;
        self.store_property(obj, iterator, member)?;
        let (slot, _) = self
            .property(obj, Key::Word(iterator))?
            .ok_or_else(type_error)?;
        self.hide_property(obj, slot)
    }

    /// Stores the prototype's `name` member, or a fresh one, as its `@@iterator`.
    fn install_iterator_alias(&mut self, obj: V, group: &str, name: &[u8]) -> Run<()> {
        if !self
            .state
            .globals
            .get(4)
            .is_some_and(|&v| self.kind_matches(v, K::Object))
        {
            return Ok(());
        }
        let iterator = self.well_known_symbol(b"iterator")?;
        let (_, member) = if let Some((slot, existing)) = self.property(obj, Key::Name(name))? {
            (slot, existing)
        } else {
            let id = V::builtin(group, name).ok_or_else(type_error)?;
            (0, self.builtin_function(id, name, 0)?)
        };
        self.root(member)?;
        self.store_property(obj, iterator, member)?;
        let (slot, _) = self
            .property(obj, Key::Word(iterator))?
            .ok_or_else(type_error)?;
        self.hide_property(obj, slot)
    }

    pub(super) fn typed_global(&mut self, id: u16) -> Run<(V, V)> {
        let key = TYPED | u32::from(id);
        if let Some(&ctor) = self.state.intrinsics.get(&key) {
            return Ok((
                ctor,
                self.state
                    .intrinsics
                    .get(&(PROTOTYPE | key))
                    .copied()
                    .ok_or_else(type_error)?,
            ));
        }
        let provider = self.typed()?;
        let name = provider.constructor_name(id).ok_or_else(type_error)?;
        self.standard_prototype()?;
        let prototype = self.empty_object()?;
        self.root(prototype)?;
        let ctor = self.builtin_function(V::typed_method(id), name, 1)?;
        self.root(ctor)?;
        self.install_typed_members(ctor, provider.constructor_members(id))?;
        if id < 2 || id == SHARED_BUFFER_ID {
            self.install_typed_members(prototype, provider.prototype_members(id))?;
            if id == 1 && self.fuel_version() >= 4 {
                let tag = self.text(b"DataView")?;
                self.symbol_member(prototype, b"toStringTag", tag, 4)?;
            }
        } else {
            let (base, parent) = self.typed_array_family(id)?;
            self.set_direct_proto(prototype, parent)?;
            self.set_direct_proto(ctor, base)?;
            let width = provider.width(id as u8).ok_or_else(type_error)?;
            let width = V::number(width as f64);
            for object in [ctor, prototype] {
                self.named_flags(object, b"BYTES_PER_ELEMENT", width, 0)?;
            }
        }
        self.named_flags(ctor, b"prototype", prototype, 0)?;
        self.named_hidden(prototype, b"constructor", ctor)?;
        self.remember_intrinsic(PROTOTYPE | key, prototype)?;
        self.remember_intrinsic(key, ctor)?;
        Ok((ctor, prototype))
    }

    fn typed_array_family(&mut self, id: u16) -> Run<(V, V)> {
        let key = TYPED | u32::from(u16::MAX);
        if let Some(&ctor) = self.state.intrinsics.get(&key) {
            let proto = self
                .state
                .intrinsics
                .get(&(PROTOTYPE | key))
                .copied()
                .ok_or_else(type_error)?;
            return Ok((ctor, proto));
        }
        let prototype = self.empty_object()?;
        self.root(prototype)?;
        let ctor = self.builtin_function(V::typed_method(u16::MAX), b"TypedArray", 0)?;
        self.root(ctor)?;
        self.install_typed_members(prototype, self.typed()?.prototype_members(id))?;
        self.install_core_members(prototype, "typed-array")?;
        self.install_iterator_alias(prototype, "typed-array", b"values")?;
        let current = self.fuel_version() >= 4;
        for (id, name, length) in core::members("TypedArray").filter(|_| current) {
            let method = self.builtin_function(V::core_method(id), name.as_bytes(), length)?;
            if name == "get [Symbol.species]" {
                let accessor = self.record(K::Getter, &[method, V::UNDEFINED], None)?;
                self.symbol_member(ctor, b"species", accessor, 4)?;
            } else {
                self.named_hidden(ctor, name.as_bytes(), method)?;
            }
        }
        if current {
            let name = b"get [Symbol.toStringTag]";
            let operation = V::builtin("typed-array-tag", name).ok_or_else(type_error)?;
            let method = self.builtin_function(operation, name, 0)?;
            let accessor = self.record(K::Getter, &[method, V::UNDEFINED], None)?;
            self.symbol_member(prototype, b"toStringTag", accessor, 4)?;
        }
        self.named_flags(ctor, b"prototype", prototype, 0)?;
        self.named_hidden(prototype, b"constructor", ctor)?;
        self.remember_intrinsic(PROTOTYPE | key, prototype)?;
        self.remember_intrinsic(key, ctor)?;
        Ok((ctor, prototype))
    }

    fn install_typed_members(&mut self, object: V, members: &[crate::TypedMember]) -> Run<()> {
        /// The DataView members the typed-array and 64-bit units added with
        /// fuel schedule 4; a schedule-3 checkpoint installs the others.
        const SCHEDULE_4: [&[u8]; 12] = [
            b"getInt8",
            b"setInt8",
            b"getInt16",
            b"setInt16",
            b"getUint16",
            b"setUint16",
            b"getFloat16",
            b"setFloat16",
            b"getBigInt64",
            b"setBigInt64",
            b"getBigUint64",
            b"setBigUint64",
        ];
        let current = self.fuel_version() >= 4;
        for member in members
            .iter()
            .filter(|m| current || !SCHEDULE_4.contains(&m.name))
        {
            let identity = V::typed_method(member.id);
            if member.getter {
                let mut name = b"get ".to_vec();
                name.extend(member.name);
                let function = self.builtin_function(identity, &name, member.length)?;
                let getter = self.record(K::Getter, &[function, V::UNDEFINED], None)?;
                self.named_flags(object, member.name, getter, 4)?;
            } else {
                let function = self.builtin_function(identity, member.name, member.length)?;
                self.named_hidden(object, member.name, function)?;
            }
        }
        Ok(())
    }

    pub(super) fn box_primitive(&mut self, v: V) -> Run<V> {
        self.root(v)?;
        let own = self.empty_object()?;
        self.record(K::PrimitiveBox, &[v, own], None)
    }

    pub(super) fn primitive_value(&self, v: V) -> Run<V> {
        if self.kind_matches(v, K::PrimitiveBox) {
            self.word(v, K::PrimitiveBox, 0)
        } else {
            Ok(v)
        }
    }

    pub(super) fn resolved_proto(&mut self, v: V) -> Run<V> {
        if matches!(v, V::NULL | V::UNDEFINED) || v == self.state.object_proto {
            return Ok(V::NULL);
        }
        let kind = v.reference().map(|(k, _)| k);
        if kind == Some(K::ModuleNamespace) {
            return Ok(V::NULL);
        }
        if kind == Some(K::Instance)
            || v.reference().is_some_and(|(_, id)| {
                self.state
                    .attributes
                    .get(&id)
                    .is_some_and(|a| a.prototype.is_some())
            })
        {
            return self.proto_of(v);
        }
        if self.is_callable(v) {
            if kind == Some(K::Class) {
                let parent = self.word(v, K::Class, 1)?;
                if parent != V::NULL && parent != V::UNDEFINED {
                    return Ok(parent);
                }
            }
            return self.function_prototype();
        }
        let base = self.primitive_value(v)?;
        let constructor = if base.as_number().is_some() {
            "Number"
        } else if base.as_bool().is_some() {
            "Boolean"
        } else {
            match base.reference().map(|(kind, _)| kind) {
                Some(K::String) => "String",
                Some(K::Symbol) => "Symbol",
                Some(K::BigInt) => "BigInt",
                Some(K::Date) => "Date",
                Some(K::Array) => "Array",
                Some(K::Map) => "Map",
                Some(K::Set) => "Set",
                Some(K::Promise) => "Promise",
                Some(K::WeakMap) => "WeakMap",
                Some(K::WeakSet) => "WeakSet",
                Some(K::TypedArray | K::ArrayBuffer) => {
                    let id = if self.kind_matches(v, K::ArrayBuffer) {
                        if self.buffer_bounds(v)?.shared {
                            SHARED_BUFFER_ID
                        } else {
                            0
                        }
                    } else {
                        u16::from(self.view(v)?.kind)
                    };
                    return self.typed_global(id).map(|(_, p)| p);
                }
                Some(kind @ (K::Generator | K::AsyncGenerator)) => return self.word(v, kind, 2),
                Some(K::Iterator) => {
                    if let Some(&p) = self.state.intrinsics.get(&ITERATOR) {
                        return Ok(p);
                    }
                    let parent = self.iterator_prototype(false)?;
                    let p = self.empty_object()?;
                    self.root(p)?;
                    self.set_direct_proto(p, parent)?;
                    self.install_core_members(p, "iterator")?;
                    self.remember_intrinsic(ITERATOR, p)?;
                    return Ok(p);
                }
                _ => return self.standard_prototype(),
            }
        };
        let family = core::FAMILIES
            .iter()
            .find(|f| f.constructor == constructor)
            .ok_or_else(type_error)?;
        self.core_family(*family).map(|(_, proto)| proto)
    }
}
