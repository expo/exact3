use super::*;
use seam::Key;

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
        if self.kind_matches(obj, K::Instance) {
            self.word(obj, K::Instance, 1)
        } else if let Some(p) = obj
            .reference()
            .and_then(|(_, id)| self.state.attributes.get(&id)?.prototype)
        {
            Ok(p)
        } else if self.is_callable(obj) {
            Ok(self.state.function_proto)
        } else if obj == self.state.object_proto {
            Ok(V::NULL)
        } else {
            Ok(self.state.object_proto)
        }
    }
    pub(super) fn own_object(&self, obj: V) -> Run<V> {
        if self.kind_matches(obj, K::Instance) {
            self.word(obj, K::Instance, 0)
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
        } else {
            Ok(obj
                .reference()
                .and_then(|(_, id)| self.state.attributes.get(&id)?.own)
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
    pub(super) fn lookup(&mut self, mut obj: V, key: Key<'_>) -> Run<Option<V>> {
        if obj == V::NULL || obj == V::UNDEFINED {
            return Err(heap::type_error());
        }
        if let Key::Word(v) = key {
            if let Some(i) = self.element_index(v) {
                if self.kind_matches(obj, K::Array) {
                    if let Some(value) = self.element(obj, i)? {
                        return Ok(Some(value));
                    }
                } else if self.kind_matches(obj, K::TypedArray) {
                    return self.typed()?.read(self, obj, i);
                }
            }
        }
        let key = self.property_key(key)?;
        loop {
            let base = self.primitive_value(obj)?;
            let kind = obj.reference().map(|(k, _)| k);
            let own = if kind == Some(K::Closure) {
                self.ordinary_function_own(obj)?
            } else {
                self.own_object(obj)?
            };
            if self.kind_matches(own, K::Object) {
                if let Some((_, value)) = self.property(own, key)? {
                    return Ok(Some(value));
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
                        return Ok(Some(V::number(self.array_length(obj)? as f64)));
                    }
                    if let Some(i) = index() {
                        if let Some(value) = self.element(obj, i as usize)? {
                            return Ok(Some(value));
                        }
                    }
                } else if self.kind_matches(base, K::String) {
                    let (bytes, offsets) = self.str_parts(base)?;
                    if name == b"length" {
                        return Ok(Some(V::number(offsets.len as f64)));
                    }
                    if let Some(i) = index() {
                        let unit = offsets.units(bytes, i).next();
                        if let Some(unit) = unit {
                            return Ok(Some(self.text(&string::encode(std::iter::once(unit)))?));
                        }
                    }
                } else if matches!(kind, Some(K::TypedArray | K::ArrayBuffer)) {
                    let typed = self.typed()?;
                    if let Some(i) = index() {
                        if kind == Some(K::TypedArray) {
                            return typed.read(self, obj, i as usize);
                        }
                    }
                } else if matches!(kind, Some(K::Map | K::Set)) && name == b"size" {
                    return Ok(Some(V::number(self.collection_size(obj)? as f64)));
                }
            }
            let prototype = self.resolved_proto(obj)?;
            if prototype == V::NULL {
                return Ok(None);
            }
            self.spend(1)?;
            obj = prototype;
        }
    }
}
