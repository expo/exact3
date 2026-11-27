use super::*;
use seam::Key;

impl Realm {
    pub(super) fn standard_prototype(&mut self) -> Run<V> {
        if self.state.object_proto == V::NULL {
            let obj = self.empty_object()?;
            self.root(obj)?;
            let key = self.text(b"hasOwnProperty")?;
            self.root(key)?;
            self.store_property(
                obj,
                key,
                V::builtin("object", b"hasOwnProperty").ok_or_else(heap::type_error)?,
            )?;
            self.hide_property(obj, 2)?;
            self.mark_proto(obj)?;
            self.state.object_proto = obj;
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
        } else if self.kind_matches(obj, K::BuiltinFn) {
            self.word(obj, K::BuiltinFn, 1)
        } else if self.kind_matches(obj, K::BoundFn) {
            self.word(obj, K::BoundFn, 2)
        } else {
            Ok(obj)
        }
    }
    pub(super) fn ensure_own_object(&mut self, obj: V) -> Run<V> {
        if self.kind_matches(obj, K::Closure) {
            self.ordinary_function_own(obj)
        } else {
            self.own_object(obj)
        }
    }
    pub(super) fn instance(&mut self, proto: V) -> Run<V> {
        self.mark_proto(proto)?;
        let own = self.empty_object()?;
        self.root(own)?;
        self.record(K::Instance, &[own, proto], None)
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
        if let Key::Word(k) = key {
            if let Some(i) = self.element_index(k) {
                match obj.reference().map(|(k, _)| k) {
                    Some(K::Array) => return self.element(obj, i),
                    Some(K::TypedArray) => return self.typed()?.read(self, obj, i),
                    _ => {}
                }
            }
        }
        let key = self.property_key(key)?;
        if obj.native() == Some(("global", "Object")) {
            let proto = match key {
                Key::Name(n) => n == b"prototype",
                Key::Word(v) => self.state.heap.bytes(v)? == b"prototype",
            };
            if proto {
                return Ok(Some(self.standard_prototype()?));
            }
        }
        if obj == V::NULL || obj == V::UNDEFINED {
            return Err(heap::type_error());
        }
        loop {
            if matches!(
                obj.reference(),
                Some((K::Closure | K::BuiltinFn | K::BoundFn, _))
            ) {
                let own = self.ensure_own_object(obj)?;
                if let Some((_, v)) = self.property(own, key)? {
                    return Ok(Some(v));
                }
                self.function_prototype()?;
                obj = self.proto_of(obj)?;
                if obj == V::NULL {
                    return Ok(None);
                }
                self.spend(1)?;
                continue;
            }
            match obj.reference().map(|(k, _)| k) {
                Some(K::Instance) => {
                    self.spend(1)?;
                    let own = self.word(obj, K::Instance, 0)?;
                    if let Some((_, v)) = self.property(own, key)? {
                        return Ok(Some(v));
                    }
                    obj = self.word(obj, K::Instance, 1)?;
                    if obj == V::NULL {
                        return Ok(None);
                    }
                }
                Some(K::Object) => {
                    if let Some((_, v)) = self.property(obj, key)? {
                        return Ok(Some(v));
                    }
                    let proto = self.proto_of(obj)?;
                    if proto == V::NULL {
                        return if self.state.object_proto == V::NULL {
                            self.object_method(key)
                        } else {
                            Ok(None)
                        };
                    }
                    self.spend(1)?;
                    obj = proto;
                }
                kind => {
                    let bytes = match key {
                        Key::Name(n) => n,
                        Key::Word(w) if self.kind_matches(w, K::String) => {
                            self.state.heap.bytes(w)?
                        }
                        _ => return Ok(None),
                    };
                    if bytes == b"hasOwnProperty" {
                        return self.object_method(key);
                    }
                    if let Some(v) = self.core_member(obj, bytes)? {
                        return Ok(Some(v));
                    }
                    let val = match (kind, bytes) {
                        (Some(K::TypedArray | K::ArrayBuffer), _) => {
                            return self.typed()?.property(self, obj, bytes);
                        }
                        (Some(K::Class), b"prototype") => Some(self.word(obj, K::Class, 2)?),
                        (Some(K::Class), b"name") => self
                            .builtin_identity(self.word(obj, K::Class, 0)?)?
                            .and_then(V::native)
                            .map(|(_, name)| self.text(name.as_bytes()))
                            .transpose()?,
                        (Some(K::Array), b"length") => {
                            Some(V::number(self.array_length(obj)? as f64))
                        }
                        (Some(K::String), b"length") => {
                            Some(V::number(self.str_parts(obj)?.1.len as f64))
                        }
                        (Some(K::Array | K::String), _) => {
                            let Some(i) = std::str::from_utf8(bytes)
                                .ok()
                                .and_then(|s| s.parse::<u32>().ok())
                                .filter(|i| i.to_string().as_bytes() == bytes)
                            else {
                                return Ok(None);
                            };
                            if kind == Some(K::Array) {
                                self.element(obj, i as usize)?
                            } else {
                                let unit = self
                                    .str_parts(obj)?
                                    .1
                                    .units(self.state.heap.bytes(obj)?, i)
                                    .next();
                                if let Some(u) = unit {
                                    Some(self.text(&string::encode(std::iter::once(u)))?)
                                } else {
                                    None
                                }
                            }
                        }
                        _ => None,
                    };
                    return Ok(val);
                }
            }
        }
    }
}
