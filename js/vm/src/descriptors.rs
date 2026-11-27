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
struct Descriptor {
    value: Option<V>,
    flags: u8,
    specified: u8,
    get: Option<V>,
    set: Option<V>,
}

impl Descriptor {
    fn flag(&mut self, flag: u8, present: bool) {
        self.specified |= flag;
        if present {
            self.flags |= flag;
        }
    }

    fn accessor(&self) -> bool {
        self.get.is_some() || self.set.is_some()
    }

    fn data(&self) -> bool {
        self.value.is_some() || self.specified & WRITE != 0
    }
}

impl Realm {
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
            self.callback(get, receiver, &[], host)
        }
    }

    pub(super) fn write_accessor(
        &mut self,
        accessor: V,
        receiver: V,
        value: V,
        host: &mut dyn Host,
    ) -> Run<()> {
        let (_, set) = self.accessors(accessor)?;
        if set == V::UNDEFINED {
            return Err(type_error());
        }
        self.callback(set, receiver, &[value], host)?;
        Ok(())
    }

    pub(super) fn own_descriptor(&mut self, obj: V, key: V) -> Run<Option<Property>> {
        if matches!(obj, V::NULL | V::UNDEFINED) {
            return Err(type_error());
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
        let index = self.element_index(key);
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
                    .read(self, base, i)?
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

    fn descriptor_source(&mut self, source: V, host: &mut dyn Host) -> Run<Descriptor> {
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
            let Some(mut value) = self.lookup(source, Key::Name(name))? else {
                continue;
            };
            if self.kind_matches(value, K::Getter) {
                value = self.read_accessor(value, source, host)?;
            }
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

    fn property_descriptor(&mut self, property: Property) -> Run<V> {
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
        let key = self.to_property_key(key, host)?;
        match self.own_descriptor(object, key)? {
            Some(property) => self.property_descriptor(property),
            None => Ok(V::UNDEFINED),
        }
    }

    pub(super) fn get_own_descriptors(&mut self, object: V) -> Run<V> {
        let result = self.empty_object()?;
        self.root(result)?;
        for key in self.property_keys(object, true, false)? {
            if let Some(property) = self.own_descriptor(object, key)? {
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
        for key in self.own_keys(source, true)? {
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

    fn define_own(&mut self, object: V, key: V, desc: Descriptor, host: &mut dyn Host) -> Run<()> {
        if !object.is_object() {
            return Err(type_error());
        }
        let existing = self.own_descriptor(object, key)?;
        if existing.is_none() && !self.extensible(object)? {
            return Err(type_error());
        }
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
        if existing.is_some() && old.flags & CONFIGURE == 0 {
            if (flags ^ old.flags) & (ENUMERATE | CONFIGURE) != 0 || !same_kind {
                return Err(type_error());
            }
            if old_accessor {
                if get != old_get || set != old_set {
                    return Err(type_error());
                }
            } else if old.flags & WRITE == 0
                && (flags & WRITE != 0
                    || desc.value.is_some_and(|v| !self.same_value(v, old.value)))
            {
                return Err(type_error());
            }
        }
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
        if existing.is_some() && flags == old.flags && self.same_value(value, old.value) {
            return Ok(());
        }
        self.root(value)?;
        self.put_descriptor(object, key, Property { value, flags }, host)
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
            if let Some(i) = self.element_index(key) {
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
