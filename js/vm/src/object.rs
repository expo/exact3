use super::*;
use seam::Key;
use value::Native;
impl Realm {
    pub(super) fn own_object(&self, obj: V) -> Run<V> {
        if self.kind(obj, K::Instance).is_ok() {
            self.word(obj, K::Instance, 0)
        } else {
            Ok(obj)
        }
    }
    pub(super) fn instance(&mut self, proto: V) -> Run<V> {
        let own = self.record(K::Object, &[], None)?;
        self.root(own)?;
        self.record(K::Instance, &[own, proto], None)
    }
    pub(super) fn constructor(&mut self, mut cls: V) -> Run<V> {
        if self.kind(cls, K::Closure).is_ok() {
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
            if let Some(i) = Self::index(k) {
                match obj.reference().map(|(k, _)| k) {
                    Some(K::Array) => return Ok(self.state.heap.words(obj)?.nth(i)),
                    Some(K::TypedArray) => {
                        let buf = self.word(obj, K::TypedArray, 0)?;
                        return Ok(self
                            .state
                            .heap
                            .bytes(buf)?
                            .get(i)
                            .map(|&byte| V::int(byte as i32)));
                    }
                    _ => {}
                }
            }
        }
        let key = self.property_key(key)?;
        if obj == V::NULL || obj == V::UNDEFINED {
            return Err(heap::type_error());
        }
        loop {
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
                Some(K::Object) => return Ok(self.property(obj, key)?.map(|(_, v)| v)),
                kind => {
                    let bytes = match key {
                        Key::Name(n) => n,
                        Key::Word(w) if self.kind(w, K::String).is_ok() => {
                            self.state.heap.bytes(w)?
                        }
                        _ => return Ok(None),
                    };
                    let val = match (kind, bytes) {
                        (Some(K::Array), b"push") => Some(V::builtin(Native::ArrayPush)),
                        (Some(K::String), b"charCodeAt") => {
                            Some(V::builtin(Native::StringCharCodeAt))
                        }
                        (Some(K::TypedArray), b"length" | b"byteLength") => {
                            let buf = self.word(obj, K::TypedArray, 0)?;
                            Some(V::number(self.state.heap.bytes(buf)?.len() as f64))
                        }
                        (Some(K::Class), b"prototype") => Some(self.word(obj, K::Class, 2)?),
                        (Some(K::Array), b"length") => {
                            Some(V::number((self.state.heap.bytes(obj)?.len() / 8) as f64))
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
                                self.state.heap.words(obj)?.nth(i as usize)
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
