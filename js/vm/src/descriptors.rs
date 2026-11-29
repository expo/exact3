use super::*;
use core_builtin::arg;
use heap::type_error;
use seam::Key;

pub(super) const WRITE: u8 = 1;
pub(super) const ENUMERATE: u8 = 2;
pub(super) const CONFIGURE: u8 = 4;

#[derive(Clone, Copy)]
pub(super) struct Property {
    pub value: V,
    pub flags: u8,
}

#[derive(Default)]
pub(super) struct Descriptor {
    pub(super) value: Option<V>,
    pub(super) flags: u8,
    pub(super) specified: u8,
    get: Option<V>,
    set: Option<V>,
}

impl Descriptor {
    pub(super) fn empty() -> Self {
        Self::default()
    }

    pub(super) fn with_value(value: V) -> Self {
        Self {
            value: Some(value),
            ..Self::default()
        }
    }

    pub(super) fn complete(mut self) -> Self {
        if self.accessor() {
            self.get.get_or_insert(V::UNDEFINED);
            self.set.get_or_insert(V::UNDEFINED);
        } else {
            self.value.get_or_insert(V::UNDEFINED);
            self.specified |= WRITE;
        }
        self.specified |= ENUMERATE | CONFIGURE;
        self
    }

    pub(super) fn flag(&mut self, flag: u8, present: bool) {
        self.specified |= flag;
        if present {
            self.flags |= flag;
        }
    }

    pub(super) fn accessor(&self) -> bool {
        self.get.is_some() || self.set.is_some()
    }

    pub(super) fn data(&self) -> bool {
        self.value.is_some() || self.specified & WRITE != 0
    }
}

impl Realm {
    pub(super) fn legacy_accessor(
        &mut self,
        method: exact_js_builtins_core::Operation,
        receiver: V,
        key: V,
        callback: V,
        host: &mut dyn Host,
    ) -> Run<V> {
        use exact_js_builtins_core::Operation::{DefineGetter, DefineSetter, LookupGetter};
        let mut object = self.to_object(receiver)?;
        let slot = self.roots.len();
        self.root(object)?;
        let define = matches!(method, DefineGetter | DefineSetter);
        if define && !self.is_callable(callback) {
            return Err(type_error());
        }
        let key = self.to_property_key(key, host)?;
        self.root(key)?;
        if define {
            let mut desc = Descriptor::empty();
            desc.flag(ENUMERATE | CONFIGURE, true);
            if method == DefineGetter {
                desc.get = Some(callback);
            } else {
                desc.set = Some(callback);
            }
            self.define_own(object, key, desc, host)?;
        } else {
            loop {
                self.spend(1)?;
                if let Some(property) = self.internal_descriptor(object, key, host)? {
                    if property.value.handle_id(K::Getter).is_some() {
                        let (getter, setter) = self.accessors(property.value)?;
                        return Ok(if method == LookupGetter {
                            getter
                        } else {
                            setter
                        });
                    }
                    break;
                }
                object = self.internal_proto(object, host)?;
                if object == V::NULL {
                    break;
                }
                self.roots[slot] = object;
            }
        }
        Ok(V::UNDEFINED)
    }

    pub(super) fn accessors(&self, accessor: V) -> Run<(V, V)> {
        self.kind(accessor, K::Getter)?;
        let mut words = self.state.heap.words(accessor)?;
        let getter = words.next().ok_or_else(type_error)?;
        Ok((getter, words.next().unwrap_or(V::UNDEFINED)))
    }

    pub(super) fn read_accessor(
        &mut self,
        accessor: V,
        receiver: V,
        host: &mut dyn Host,
    ) -> Run<V> {
        let (get, _) = self.accessors(accessor)?;
        if get == V::UNDEFINED {
            Ok(V::UNDEFINED)
        } else {
            self.count_call(counts::GETTER);
            self.callback(get, receiver, &[], host)
        }
    }

    pub(super) fn setter(&self, accessor: V) -> Run<V> {
        let (_, setter) = self.accessors(accessor)?;
        if setter == V::UNDEFINED {
            return Err(type_error());
        }
        Ok(setter)
    }

    pub(super) fn own_descriptor(&mut self, obj: V, key: V) -> Run<Option<Property>> {
        if matches!(obj, V::NULL | V::UNDEFINED) {
            return Err(type_error());
        }
        if obj.handle_id(K::ModuleNamespace).is_some() {
            return self.namespace_descriptor(obj, Key::Word(key));
        }
        let own = if self.kind_matches(obj, K::Closure) {
            self.ordinary_function_own(obj)?
        } else {
            self.own_object(obj)?
        };
        if self.kind_matches(own, K::Object) {
            if let Some((slot, value)) = self.property(own, Key::Word(key))? {
                return Ok(Some(Property {
                    value,
                    flags: self.flags(own, Some(slot), 7),
                }));
            }
        }
        let base = self.primitive_value(obj)?;
        let length = self.kind_matches(key, K::String) && self.state.heap.bytes(key)? == b"length";
        let index = self.element_index(key)?;
        if self.kind_matches(base, K::Array) {
            if length {
                return Ok(Some(Property {
                    value: V::number(self.array_length(base)? as f64),
                    flags: if self.array_length_writable(base) {
                        WRITE
                    } else {
                        0
                    },
                }));
            }
            if let Some(i) = index {
                return Ok(self.element(base, i)?.map(|value| Property {
                    value,
                    flags: self.flags(base, None, 7),
                }));
            }
        } else if self.kind_matches(base, K::TypedArray) {
            if let Some(i) = index {
                return Ok(self
                    .typed()?
                    .read_value(self, base, i)?
                    .map(|value| Property { value, flags: 7 }));
            }
        } else if self.kind_matches(base, K::String) {
            let (bytes, offsets) = self.str_parts(base)?;
            if length {
                return Ok(Some(Property {
                    value: V::number(offsets.len as f64),
                    flags: 0,
                }));
            }
            if let Some(i) = index {
                let unit = offsets.units(bytes, i as u32).next();
                if let Some(unit) = unit {
                    let value = self.text(&string::encode(std::iter::once(unit)))?;
                    self.root(value)?;
                    return Ok(Some(Property {
                        value,
                        flags: ENUMERATE,
                    }));
                }
            }
        }
        Ok(None)
    }

    pub(super) fn descriptor_source(&mut self, source: V, host: &mut dyn Host) -> Run<Descriptor> {
        if !source.is_object() {
            return Err(type_error());
        }
        let mut desc = Descriptor::default();
        for (name, flag) in [
            (b"enumerable".as_slice(), ENUMERATE),
            (b"configurable", CONFIGURE),
            (b"value", 0),
            (b"writable", WRITE),
            (b"get", 0),
            (b"set", 0),
        ] {
            if !self.has_property(source, Key::Name(name), host)? {
                continue;
            }
            let value = self.get_value(source, Key::Name(name), host)?;
            self.root(value)?;
            match name {
                b"value" => desc.value = Some(value),
                b"get" | b"set" => {
                    if value != V::UNDEFINED && !self.is_callable(value) {
                        return Err(type_error());
                    }
                    if name == b"get" {
                        desc.get = Some(value);
                    } else {
                        desc.set = Some(value);
                    }
                }
                _ => desc.flag(flag, self.builtin_truthy(value)),
            }
        }
        if desc.accessor() && desc.data() {
            return Err(type_error());
        }
        Ok(desc)
    }

    pub(super) fn property_descriptor(&mut self, property: Property) -> Run<V> {
        self.root(property.value)?;
        let result = self.empty_object()?;
        self.root(result)?;
        if self.kind_matches(property.value, K::Getter) {
            let (get, set) = self.accessors(property.value)?;
            self.named(result, b"get", get)?;
            self.named(result, b"set", set)?;
        } else {
            self.named(result, b"value", property.value)?;
            self.named(result, b"writable", V::bool(property.flags & WRITE != 0))?;
        }
        self.named(
            result,
            b"enumerable",
            V::bool(property.flags & ENUMERATE != 0),
        )?;
        self.named(
            result,
            b"configurable",
            V::bool(property.flags & CONFIGURE != 0),
        )?;
        Ok(result)
    }

    pub(super) fn get_own_descriptor(&mut self, object: V, key: V, host: &mut dyn Host) -> Run<V> {
        let object = self.to_object(object)?;
        self.root(object)?;
        let key = self.to_property_key(key, host)?;
        match self.internal_descriptor(object, key, host)? {
            Some(property) => self.property_descriptor(property),
            None => Ok(V::UNDEFINED),
        }
    }

    pub(super) fn get_own_descriptors(&mut self, object: V, host: &mut dyn Host) -> Run<V> {
        let result = self.empty_object()?;
        self.root(result)?;
        for key in self.internal_keys(object, true, false, host)? {
            if let Some(property) = self.internal_descriptor(object, key, host)? {
                let value = self.property_descriptor(property)?;
                self.root(value)?;
                self.store_property(result, key, value)?;
            }
        }
        Ok(result)
    }

    pub(super) fn define_property(
        &mut self,
        object: V,
        key: V,
        source: V,
        host: &mut dyn Host,
    ) -> Run<V> {
        if !object.is_object() {
            return Err(type_error());
        }
        let key = self.to_property_key(key, host)?;
        let desc = self.descriptor_source(source, host)?;
        self.define_own(object, key, desc, host)?;
        Ok(object)
    }

    pub(super) fn define_properties(
        &mut self,
        object: V,
        source: V,
        host: &mut dyn Host,
    ) -> Run<V> {
        if !object.is_object() {
            return Err(type_error());
        }
        let mut descriptors = Vec::new();
        for key in self.internal_keys(source, true, false, host)? {
            if self
                .internal_descriptor(source, key, host)?
                .is_none_or(|p| p.flags & ENUMERATE == 0)
            {
                continue;
            }
            let source = self.get_value(source, Key::Word(key), host)?;
            self.root(source)?;
            descriptors.push((key, self.descriptor_source(source, host)?));
        }
        for (key, desc) in descriptors {
            self.define_own(object, key, desc, host)?;
        }
        Ok(object)
    }

    pub(super) fn initialize_accessor(&mut self, args: &[V], host: &mut dyn Host) -> Run<V> {
        let object = arg(args, 0);
        let key = self.to_property_key(arg(args, 1), host)?;
        let f = arg(args, 2);
        if !self.is_callable(f) {
            return Err(type_error());
        }
        let mut desc = Descriptor::default();
        desc.flag(CONFIGURE, true);
        desc.flag(ENUMERATE, arg(args, 4) == V::bool(true));
        if arg(args, 3) == V::bool(true) {
            desc.get = Some(f);
        } else {
            desc.set = Some(f);
        }
        self.define_own(object, key, desc, host)?;
        Ok(object)
    }

    pub(super) fn initialize_method(&mut self, args: &[V], host: &mut dyn Host) -> Run<V> {
        let object = arg(args, 0);
        let key = self.to_property_key(arg(args, 1), host)?;
        let mut desc = Descriptor {
            value: Some(arg(args, 2)),
            ..Default::default()
        };
        desc.flag(CONFIGURE | WRITE, true);
        desc.flag(ENUMERATE, arg(args, 3) == V::bool(true));
        self.define_own(object, key, desc, host)?;
        Ok(object)
    }

    /// Whether `key` is new to `object`, an ordinary object or class
    /// instance whose storage has no attribute row (so it is extensible and
    /// has no flags) and no record view: defining a writable, enumerable,
    /// configurable data property there is the ordinary add
    /// `store_property` makes.
    pub(super) fn plain_new_key(&mut self, object: V, key: V) -> Run<bool> {
        let own = match object.reference() {
            Some((K::Object, _)) => object,
            Some((K::Instance, id)) if !self.state.heap.entry_has_attrs(id) => {
                self.word(object, K::Instance, 0)?
            }
            _ => return Ok(false),
        };
        let Some((K::Object, id)) = own.reference() else {
            return Ok(false);
        };
        if self.state.heap.entry_has_attrs(id)
            || (!self.state.views.is_empty() && self.state.views.contains_key(&id))
        {
            return Ok(false);
        }
        Ok(self.property(own, seam::Key::Word(key))?.is_none())
    }

    pub(super) fn define_class_data(
        &mut self,
        object: V,
        key: V,
        value: V,
        flags: u8,
        host: &mut dyn Host,
    ) -> Run<()> {
        self.define_own(
            object,
            key,
            Descriptor {
                value: Some(value),
                flags,
                specified: CONFIGURE | WRITE | ENUMERATE,
                ..Default::default()
            },
            host,
        )
    }

    /// [[DefineOwnProperty]] of a typed array's integer index (the TypedArray
    /// exotic object's): an element is a writable, enumerable, configurable data
    /// property of the buffer; `None` for any other object or key.
    pub(super) fn typed_define(
        &mut self,
        object: V,
        key: V,
        desc: &Descriptor,
        host: &mut dyn Host,
    ) -> Run<Option<bool>> {
        if object.handle_id(K::TypedArray).is_none() {
            return Ok(None);
        }
        let Some(index) = self.element_index(key)? else {
            return Ok(None);
        };
        let (view, bytes) = self.view_bytes(object)?;
        let refused = bytes.is_none()
            || index >= view.length as usize
            || desc.get.is_some()
            || desc.set.is_some()
            || [CONFIGURE, ENUMERATE, WRITE]
                .into_iter()
                .any(|bit| desc.specified & bit != 0 && desc.flags & bit == 0);
        if refused {
            return Ok(Some(false));
        }
        if let Some(value) = desc.value {
            self.typed()?.write(self, object, index, value, host)?;
        }
        Ok(Some(true))
    }

    fn define_own(&mut self, object: V, key: V, desc: Descriptor, host: &mut dyn Host) -> Run<()> {
        if self.internal_define(object, key, desc, host)? {
            Ok(())
        } else {
            Err(type_error())
        }
    }

    pub(super) fn descriptor_object(&mut self, desc: &Descriptor) -> Run<V> {
        let result = self.empty_object()?;
        self.root(result)?;
        for (name, value) in [
            (b"value".as_slice(), desc.value),
            (
                b"writable",
                (desc.specified & WRITE != 0).then(|| V::bool(desc.flags & WRITE != 0)),
            ),
            (b"get", desc.get),
            (b"set", desc.set),
            (
                b"enumerable",
                (desc.specified & ENUMERATE != 0).then(|| V::bool(desc.flags & ENUMERATE != 0)),
            ),
            (
                b"configurable",
                (desc.specified & CONFIGURE != 0).then(|| V::bool(desc.flags & CONFIGURE != 0)),
            ),
        ] {
            if let Some(value) = value {
                self.named(result, name, value)?;
            }
        }
        Ok(result)
    }

    pub(super) fn descriptor_compatible(
        &mut self,
        desc: &Descriptor,
        current: Option<Property>,
    ) -> Run<bool> {
        let Some(old) = current.filter(|p| p.flags & CONFIGURE == 0) else {
            return Ok(true);
        };
        if (desc.flags ^ old.flags) & desc.specified & (ENUMERATE | CONFIGURE) != 0 {
            return Ok(false);
        }
        if old.value.handle_id(K::Getter).is_some() {
            let (get, set) = self.accessors(old.value)?;
            Ok(!desc.data()
                && desc.get.is_none_or(|v| v == get)
                && desc.set.is_none_or(|v| v == set))
        } else if desc.accessor() {
            Ok(false)
        } else if old.flags & WRITE != 0 {
            Ok(true)
        } else if desc.flags & WRITE != 0 {
            Ok(false)
        } else if let Some(value) = desc.value {
            self.same_value(value, old.value)
        } else {
            Ok(true)
        }
    }

    pub(super) fn resolve_descriptor(
        &mut self,
        desc: Descriptor,
        existing: Option<Property>,
    ) -> Run<Property> {
        let old = existing.unwrap_or(Property {
            value: V::UNDEFINED,
            flags: 0,
        });
        let old_accessor = self.kind_matches(old.value, K::Getter);
        let accessor = desc.accessor() || old_accessor && !desc.data();
        let same_kind = accessor == old_accessor;
        let mut flags = (old.flags & !desc.specified) | desc.flags;
        if accessor || !same_kind && desc.specified & WRITE == 0 {
            flags &= !WRITE;
        }
        let (old_get, old_set) = if old_accessor {
            self.accessors(old.value)?
        } else {
            (V::UNDEFINED, V::UNDEFINED)
        };
        let get = desc.get.unwrap_or(old_get);
        let set = desc.set.unwrap_or(old_set);
        let value = if accessor {
            if old_accessor && get == old_get && set == old_set {
                old.value
            } else {
                self.record(K::Getter, &[get, set], None)?
            }
        } else {
            desc.value
                .unwrap_or(if same_kind { old.value } else { V::UNDEFINED })
        };
        Ok(Property { value, flags })
    }

    pub(super) fn ordinary_define(
        &mut self,
        object: V,
        key: V,
        desc: Descriptor,
        host: &mut dyn Host,
    ) -> Run<bool> {
        if !object.is_object() {
            return Err(type_error());
        }
        let existing = self.own_descriptor(object, key)?;
        if (existing.is_none() && !self.extensible(object)?)
            || !self.descriptor_compatible(&desc, existing)?
        {
            return Ok(false);
        }
        let property = self.resolve_descriptor(desc, existing)?;
        if let Some(old) = existing {
            if property.flags == old.flags && self.same_value(property.value, old.value)? {
                return Ok(true);
            }
        }
        self.root(property.value)?;
        self.put_descriptor(object, key, property, host)?;
        Ok(true)
    }

    fn put_descriptor(
        &mut self,
        object: V,
        key: V,
        property: Property,
        host: &mut dyn Host,
    ) -> Run<()> {
        if self.kind_matches(object, K::Array) {
            if self.kind_matches(key, K::String) && self.state.heap.bytes(key)? == b"length" {
                if self.kind_matches(property.value, K::Getter) {
                    return Err(type_error());
                }
                let len = Self::index(V::number(self.to_number(property.value, host)?))
                    .ok_or_else(core_builtin::range)?;
                if len != self.array_length(object)? {
                    self.resize_array(object, len)?;
                }
                if property.flags & WRITE == 0 {
                    self.attrs(object)?.length_read_only = true;
                }
                return Ok(());
            }
            if let Some(i) = self.element_index(key)? {
                if self.element(object, i)?.is_some() || i >= self.array_length(object)? {
                    self.array_set(object, i, V::HOLE)?;
                }
            }
        }
        let own = self.ensure_own_object(object)?;
        self.materialize_record(own)?;
        if let Some((slot, value)) = self.property(own, Key::Word(key))? {
            if value != property.value {
                self.put_slot(own, slot, property.value)?;
            }
            if self.flags(own, Some(slot), 7) != property.flags {
                self.set_flags(own, slot, property.flags)?;
            }
        } else {
            self.store_property(own, key, property.value)?;
            let (slot, _) = self.property(own, Key::Word(key))?.ok_or_else(type_error)?;
            if property.flags != 7 {
                self.set_flags(own, slot, property.flags)?;
            }
        }
        self.changed(own);
        Ok(())
    }
}
