use super::*;
use seam::Key;

impl State {
    fn object_attributes(&self, obj: V) -> Option<&properties::Attributes> {
        let (_, id) = obj.reference()?;
        if !self.heap.has_side(id, heap::SIDE_ATTR) {
            return None;
        }
        self.attributes.get(&id)
    }

    fn default_object_proto(&self, obj: V) -> V {
        if obj == self.object_proto {
            V::NULL
        } else {
            self.object_proto
        }
    }
}

/// An object's prototype: its attribute row's, or the realm's default.
#[inline(always)]
pub(super) fn proto_for(attributes: &properties::AttributeTable, object_proto: V, obj: V) -> V {
    obj.reference()
        .and_then(|(_, id)| attributes.get(&id))
        .and_then(|row| row.prototype)
        .unwrap_or(if obj == object_proto {
            V::NULL
        } else {
            object_proto
        })
}

#[inline(always)]
pub(super) fn proto_for_in_heap(
    heap: &Heap,
    attributes: &properties::AttributeTable,
    object_proto: V,
    obj: V,
) -> V {
    if let Some((_, id)) = obj.reference() {
        if !heap.has_side(id, heap::SIDE_ATTR) {
            return if obj == object_proto {
                V::NULL
            } else {
                object_proto
            };
        }
        if let Some(p) = attributes.get(&id).and_then(|row| row.prototype) {
            return p;
        }
    }
    if obj == object_proto {
        V::NULL
    } else {
        object_proto
    }
}

impl Realm {
    pub(super) fn standard_prototype(&mut self) -> Run<V> {
        if self.state.object_proto == V::NULL {
            let obj = self.empty_object()?;
            self.root(obj)?;
            self.mark_proto(obj)?;
            self.state.object_proto = obj;
            self.install_object_family()?;
        }
        Ok(self.state.object_proto)
    }
    pub(super) fn proto_of(&self, obj: V) -> Run<V> {
        #[cfg(debug_assertions)]
        let _reading = self.count_instance_read(obj);
        if self.seeded(counts::Seed::InstanceRead) && self.kind_matches(obj, K::Instance) {
            return self.word(obj, K::Instance, 1);
        }
        if let Ok(instance) = self.state.heap.record_bytes(obj, K::Instance) {
            heap::word_at(instance, 1)
        } else if let Some(p) = self
            .state
            .object_attributes(obj)
            .and_then(|row| row.prototype)
        {
            Ok(p)
        } else if self.is_callable(obj) {
            Ok(self.state.function_proto)
        } else if self.seeded(counts::Seed::OrdinaryStorage) {
            Ok(proto_for(
                &self.state.attributes,
                self.state.object_proto,
                obj,
            ))
        } else {
            Ok(self.state.default_object_proto(obj))
        }
    }
    pub(super) fn own_object(&self, obj: V) -> Run<V> {
        #[cfg(debug_assertions)]
        let _reading = self.count_instance_read(obj);
        // An ordinary object's own storage is the record itself. Checkpoint
        // decoding also refuses an auxiliary storage reference for this kind.
        if obj.handle_id(K::Object).is_some() && !self.seeded(counts::Seed::OrdinaryStorage) {
            Ok(obj)
        } else if self.seeded(counts::Seed::InstanceRead) && self.kind_matches(obj, K::Instance) {
            self.word(obj, K::Instance, 0)
        } else if let Ok(instance) = self.state.heap.record_bytes(obj, K::Instance) {
            heap::word_at(instance, 0)
        } else if self.kind_matches(obj, K::Closure) {
            Ok(self.function_fields(obj)?.map_or(obj, |fields| {
                if fields[0] == V::UNDEFINED {
                    obj
                } else {
                    fields[0]
                }
            }))
        } else if matches!(obj.reference(), Some((K::BuiltinFn | K::PrimitiveBox, _))) {
            let (kind, _) = obj.reference().unwrap();
            self.word(obj, kind, 1)
        } else if self.kind_matches(obj, K::BoundFn) {
            self.word(obj, K::BoundFn, 2)
        } else if self.seeded(counts::Seed::OrdinaryStorage) {
            Ok(obj
                .reference()
                .and_then(|(_, id)| self.state.attributes.get(&id))
                .and_then(|row| row.own)
                .unwrap_or(obj))
        } else {
            Ok(self
                .state
                .object_attributes(obj)
                .and_then(|row| row.own)
                .unwrap_or(obj))
        }
    }
    pub(super) fn ensure_own_object(&mut self, obj: V) -> Run<V> {
        if self.kind_matches(obj, K::Closure) {
            return self.ordinary_function_own(obj);
        }
        let existing = self.own_object(obj)?;
        if existing != obj
            || self.kind_matches(obj, K::Object)
            || obj.reference().is_none()
            || !obj.is_object()
        {
            return Ok(existing);
        }
        let own = self.empty_object()?;
        self.root(own)?;
        self.attrs(obj)?.own = Some(own);
        Ok(own)
    }
    pub(super) fn instance(&mut self, proto: V) -> Run<V> {
        if proto.is_object() {
            self.root(proto)?;
        }
        self.mark_proto(proto)?;
        let own = self.empty_object()?;
        self.root(own)?;
        self.record(K::Instance, &[own, proto], None)
    }
    pub(super) fn new_class(&mut self, ctor: V, parent: V, name: &[u8], length: i32) -> Run<V> {
        let proto = if parent == V::NULL {
            self.standard_prototype()?
        } else {
            self.word(parent, K::Class, 2)?
        };
        let proto = self.instance(proto)?;
        self.root(proto)?;
        let class = self.record(K::Class, &[ctor, parent, proto], None)?;
        self.root(class)?;
        self.named_flags(class, b"prototype", proto, 0)?;
        self.named_hidden(proto, b"constructor", class)?;
        let name = self.text(name)?;
        self.named_flags(class, b"name", name, 4)?;
        self.named_flags(class, b"length", V::int(length), 4)?;
        Ok(class)
    }
    pub(super) fn constructor(&mut self, mut cls: V) -> Run<V> {
        if self.builtin_identity(cls)?.is_some()
            || matches!(cls.reference(), Some((K::Closure | K::BoundFn, _)))
        {
            return Ok(cls);
        }
        while cls != V::NULL {
            self.spend(1)?;
            let ctor = self.word(cls, K::Class, 0)?;
            if ctor != V::UNDEFINED {
                return Ok(ctor);
            }
            cls = self.word(cls, K::Class, 1)?;
        }
        Ok(V::UNDEFINED)
    }
    pub(super) fn property_key<'a>(&mut self, key: Key<'a>) -> Run<Key<'a>> {
        if let Key::Word(v) = key {
            if !matches!(v.reference(), Some((K::String | K::Symbol, _))) {
                let v = self.text(self.describe(v).as_bytes())?;
                self.root(v)?;
                return Ok(Key::Word(v));
            }
        }
        Ok(key)
    }
    pub(super) fn lookup(&mut self, obj: V, key: Key<'_>) -> Run<Option<V>> {
        match self.lookup_until_proxy(obj, key)? {
            internal_methods::Lookup::Ordinary(value) => Ok(value),
            internal_methods::Lookup::Exotic(_) => Err(heap::type_error()),
            internal_methods::Lookup::Namespace(namespace) => self.namespace_get(namespace, key),
        }
    }

    pub(super) fn lookup_until_proxy(
        &mut self,
        obj: V,
        key: Key<'_>,
    ) -> Run<internal_methods::Lookup> {
        Ok(self.lookup_walk::<false>(obj, key)?.0)
    }

    /// The lookup, and with `GUARD`, whether a read site may remember the
    /// absence it found: every object the walk visited is an ordinary shaped
    /// object, each after the first is `Object.prototype` or has a prototype
    /// cell (so a change to it moves the prototype epoch), and the first
    /// edge is the one a cache hit compares.
    /// The lookup without `GUARD` compiles as the plain walk. Last, the
    /// ordinary storage and slot where the walk found the key, if it did.
    pub(super) fn lookup_walk<const GUARD: bool>(
        &mut self,
        mut obj: V,
        key: Key<'_>,
    ) -> Run<(internal_methods::Lookup, bool, Option<(V, usize)>)> {
        use internal_methods::Lookup::{Exotic, Ordinary};
        let mut guarded = GUARD;
        let mut first = true;
        if obj == V::NULL || obj == V::UNDEFINED {
            return Err(heap::type_error());
        }
        if let Key::Word(v) = key {
            if self.kind_matches(obj, K::Array) {
                if let Some(index) = self.element_index(v)? {
                    if let Some(value) = self.element(obj, index)? {
                        return Ok((Ordinary(Some(value)), false, None));
                    }
                }
            } else if self.kind_matches(obj, K::TypedArray) {
                if let Some(index) = self.element_index(v)? {
                    return Ok((
                        Ordinary(self.typed()?.read_value(self, obj, index)?),
                        false,
                        None,
                    ));
                }
            }
        }
        let key = self.property_key(key)?;
        loop {
            if obj.handle_id(K::ModuleNamespace).is_some() {
                return Ok((internal_methods::Lookup::Namespace(obj), false, None));
            }
            if obj.handle_id(K::Proxy).is_some() {
                return Ok((Exotic(obj), false, None));
            }
            let base = self.primitive_value(obj)?;
            let kind = obj.reference().map(|(k, _)| k);
            let own = if kind == Some(K::Closure) {
                self.ordinary_function_own(obj)?
            } else {
                self.own_object(obj)?
            };
            if GUARD && guarded {
                // Past the receiver a dictionary prototype is guarded as a
                // shaped one is, by the epoch every change to it advances.
                guarded = matches!(kind, Some(K::Object | K::Instance))
                    && self.kind_matches(own, K::Object)
                    && (!first || self.object_shape(own)? != shape::DICTIONARY)
                    && (first
                        || ((own == self.state.object_proto || self.has_cell(own))
                            && (self.object_shape(own)? != shape::DICTIONARY
                                || !self.seeded(counts::Seed::DictionaryPrototypes))));
            }
            if self.kind_matches(own, K::Object) {
                if let Some((slot, value)) = self.property(own, key)? {
                    return Ok((Ordinary(Some(value)), false, Some((own, slot))));
                }
            }
            let name = match key {
                Key::Name(name) => Some(name),
                Key::Word(v) if self.kind_matches(v, K::String) => Some(self.state.heap.bytes(v)?),
                _ => None,
            };
            if let Some(name) = name {
                let index = || {
                    std::str::from_utf8(name)
                        .ok()
                        .and_then(|s| s.parse::<u32>().ok())
                        .filter(|i| i.to_string().as_bytes() == name)
                };
                if kind == Some(K::Array) {
                    if name == b"length" {
                        return Ok((
                            Ordinary(Some(V::number(self.array_length(obj)? as f64))),
                            false,
                            None,
                        ));
                    }
                    if let Some(i) = index() {
                        if let Some(value) = self.element(obj, i as usize)? {
                            return Ok((Ordinary(Some(value)), false, None));
                        }
                    }
                } else if self.kind_matches(base, K::String) {
                    let (bytes, offsets) = self.str_parts(base)?;
                    if name == b"length" {
                        return Ok((Ordinary(Some(V::number(offsets.len as f64))), false, None));
                    }
                    if let Some(i) = index() {
                        let unit = offsets.units(bytes, i).next();
                        if let Some(unit) = unit {
                            let unit = self.text(&string::encode(std::iter::once(unit)))?;
                            return Ok((Ordinary(Some(unit)), false, None));
                        }
                    }
                } else if matches!(kind, Some(K::TypedArray | K::ArrayBuffer)) {
                    let typed = self.typed()?;
                    if let Some(i) = index() {
                        if kind == Some(K::TypedArray) {
                            return Ok((
                                Ordinary(typed.read_value(self, obj, i as usize)?),
                                false,
                                None,
                            ));
                        }
                    }
                } else if matches!(kind, Some(K::Map | K::Set)) && name == b"size" {
                    return Ok((
                        Ordinary(Some(V::number(self.collection_size(obj)? as f64))),
                        false,
                        None,
                    ));
                }
            }
            let prototype = self.resolved_proto(obj)?;
            if GUARD && guarded && first {
                guarded = prototype == self.proto_of(obj)?;
            }
            first = false;
            if prototype == V::NULL {
                return Ok((Ordinary(None), guarded, None));
            }
            self.spend(1)?;
            obj = prototype;
        }
    }
}
