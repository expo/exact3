use super::*;
use exact_plan::Value;

fn mismatch() -> Failure {
    Refusal::new("Shape", "value does not match its declared shape").into()
}
pub(crate) fn shape_bytes(s: &Shape, depth: u32) -> Run<usize> {
    if depth > 64 {
        return Err(mismatch());
    }
    32usize
        .checked_add(match s {
            Shape::Option(inner) | Shape::List(inner) => shape_bytes(inner, depth + 1)?,
            Shape::Record(fields) => fields.iter().try_fold(0usize, |sum, (key, s)| {
                let child = shape_bytes(s, depth + 1)?;
                Ok::<_, Failure>(
                    sum.checked_add(key.len())
                        .and_then(|n| n.checked_add(child))
                        .ok_or_else(oom)?,
                )
            })?,
            _ => 0,
        })
        .ok_or_else(oom)
}
#[derive(Clone, Copy)]
pub(crate) enum Key<'a> {
    Name(&'a [u8]),
    Word(V),
}
impl Realm {
    pub(crate) fn property(&mut self, obj: V, key: Key<'_>) -> Run<Option<(usize, V)>> {
        self.kind(obj, K::Object)?;
        let id = self.object_shape(obj)?;
        if id != shape::DICTIONARY {
            self.feedback.stats.shape_tree_walks += 1;
            let name = match key {
                Key::Name(b) => b,
                Key::Word(v) if self.kind(v, K::String).is_ok() => self.state.heap.bytes(v)?,
                _ => return Ok(None),
            };
            return self
                .state
                .shapes
                .slot(id, name)
                .map(|i| Ok((i, self.slot_value(obj, i)?)))
                .transpose();
        }
        self.feedback.stats.dictionary_lookups += 1;
        let heap = &self.state.heap;
        if let Key::Word(symbol) = key {
            if self.kind(symbol, K::Symbol).is_ok() {
                let mut words = heap.words(obj)?.skip(1);
                let mut index = 2;
                while let Some(name) = words.next() {
                    let value = words.next().ok_or_else(heap::type_error)?;
                    debit(&mut self.remaining, &mut self.state.fuel, 1)?;
                    if name == symbol {
                        return Ok(Some((index, value)));
                    }
                    index += 2;
                }
                return Ok(None);
            }
        }
        let key = match key {
            Key::Name(s) => s,
            Key::Word(v) => {
                self.kind(v, K::String)?;
                heap.bytes(v)?
            }
        };
        let mut words = heap.words(obj)?.skip(1);
        let mut i = 2;
        while let Some(name) = words.next() {
            let val = words.next().ok_or_else(heap::type_error)?;
            if name.reference().is_some_and(|(k, _)| k == K::Symbol) {
                debit(&mut self.remaining, &mut self.state.fuel, 1)?;
                i += 2;
                continue;
            }
            let bytes = heap.bytes(name)?;
            let cost = if bytes.len() == key.len() {
                key.len() as u64 + 1
            } else {
                1
            };
            debit(&mut self.remaining, &mut self.state.fuel, cost)?;
            if bytes == key {
                return Ok(Some((i, val)));
            }
            i += 2;
        }
        Ok(None)
    }
    pub(crate) fn import(&mut self, v: &Value, shape: &Shape, depth: u32) -> Run<V> {
        if depth > 64 {
            return Err(mismatch());
        }
        self.spend(1)?;
        let base = self.roots.len();
        let value = match (v, shape) {
            (Value::Number(n), Shape::Number) if n.is_finite() => V::number(*n),
            (Value::Bool(b), Shape::Bool) => V::bool(*b),
            (v, Shape::String) if v.is_str() => self.text(v.text().as_bytes())?,
            (Value::Unit, Shape::Unit) | (Value::Option(None), Shape::Option(_)) => V::NULL,
            (Value::Option(Some(v)), Shape::Option(s)) => self.import(v, s, depth + 1)?,
            (Value::List(items), Shape::List(s)) => {
                for item in items.iter() {
                    let val = self.import(item, s, depth + 1)?;
                    self.root(val)?
                }
                self.record_roots(K::Array, base)?
            }
            (Value::Record(items), Shape::Record(fields)) if items.len() == fields.len() => {
                for (item, (name, s)) in items.iter().zip(fields) {
                    let key = self.text(name.as_bytes())?;
                    self.root(key)?;
                    let val = self.import(item, s, depth + 1)?;
                    self.root(val)?
                }
                self.object_from_fields(base)?
            }
            _ => return Err(mismatch()),
        };
        self.roots.truncate(base);
        Ok(value)
    }
    pub(crate) fn export(&mut self, v: V, s: &Shape, depth: u32) -> Run<Value> {
        if depth > 64 {
            return Err(mismatch());
        }
        self.spend(1)?;
        Ok(match s {
            Shape::Number => Value::Number(
                v.as_number()
                    .filter(|v| v.is_finite())
                    .ok_or_else(mismatch)?,
            ),
            Shape::Bool => Value::Bool(v.as_bool().ok_or_else(mismatch)?),
            Shape::Unit if v == V::NULL || v == V::UNDEFINED => Value::Unit,
            Shape::Option(_) if v == V::NULL || v == V::UNDEFINED => Value::Option(None),
            Shape::Option(s) => Value::Option(Some(Rc::new(self.export(v, s, depth + 1)?))),
            Shape::String if self.kind(v, K::String).is_ok() => {
                self.spend(self.state.heap.bytes(v)?.len() as u64)?;
                let b = self.state.heap.bytes(v)?;
                Value::str(std::str::from_utf8(b).map_err(|_| mismatch())?)
            }
            Shape::List(s) if self.kind(v, K::Array).is_ok() => {
                let n = self.array_length(v)?;
                let mut out = Vec::new();
                for i in 0..n {
                    out.push(self.export(self.array_element(v, i)?, s, depth + 1)?)
                }
                Value::list(out)
            }
            Shape::Record(fields)
                if self.kind(v, K::Object).is_ok() && self.field_count(v)? == fields.len() =>
            {
                let mut out = Vec::new();
                for (name, s) in fields {
                    let (_, val) = self
                        .property(v, Key::Name(name.as_bytes()))?
                        .ok_or_else(mismatch)?;
                    out.push(self.export(val, s, depth + 1).map_err(|e| match e {
                        Failure::Refused(r) => Failure::Refused(Refusal::new(
                            &r.code,
                            format!("field {name}: {}", r.message),
                        )),
                        other => other,
                    })?)
                }
                Value::record(out)
            }
            _ => return Err(mismatch()),
        })
    }
    pub(crate) fn host_value(&mut self, value: HostValue) -> Run<V> {
        Ok(match value {
            HostValue::Undefined => V::UNDEFINED,
            HostValue::Null => V::NULL,
            HostValue::Bool(b) => V::bool(b),
            HostValue::Number(n) => V::number(n),
            HostValue::String(s) => self.text(s.as_bytes())?,
            HostValue::Bytes(b) => self.buffer(b, true)?,
            HostValue::Buffer(h) => *self
                .state
                .shared
                .get(h.0 as usize)
                .ok_or_else(heap::type_error)?,
            HostValue::Plan(v, s) => self.import(&v, &s, 0)?,
        })
    }
    pub(crate) fn host_arg(&mut self, v: V) -> Run<HostArg> {
        if let Some(n) = v.as_number() {
            return Ok(HostArg::Number(n));
        }
        if let Some(b) = v.as_bool() {
            return Ok(HostArg::Bool(b));
        }
        if v == V::NULL {
            return Ok(HostArg::Null);
        }
        if v == V::UNDEFINED {
            return Ok(HostArg::Undefined);
        }
        let e = self.state.heap.get(v)?;
        Ok(match e.kind {
            K::String => HostArg::String(
                std::str::from_utf8(self.state.heap.bytes(v)?)
                    .map_err(|_| mismatch())?
                    .into(),
            ),
            K::Array | K::Object => {
                let (value, shape) = self.plan_arg(v, 0)?;
                HostArg::Plan(value, shape)
            }
            K::ArrayBuffer if !e.detached => {
                let heap::Location::Large(b) = &e.loc else {
                    unreachable!()
                };
                let bytes = b.data.clone();
                self.state.heap.entry_mut(v)?.host_backing = true;
                HostArg::Bytes(bytes)
            }
            _ => return Err(heap::type_error()),
        })
    }
    fn plan_arg(&mut self, v: V, depth: u32) -> Run<(Value, Shape)> {
        if depth > 64 {
            return Err(mismatch());
        }
        self.spend(1)?;
        if let Some(n) = v.as_number().filter(|n| n.is_finite()) {
            return Ok((Value::Number(n), Shape::Number));
        }
        if let Some(b) = v.as_bool() {
            return Ok((Value::Bool(b), Shape::Bool));
        }
        if v == V::NULL || v == V::UNDEFINED {
            return Ok((Value::Unit, Shape::Unit));
        }
        let kind = self.state.heap.get(v)?.kind;
        if kind == K::String {
            return Ok((self.export(v, &Shape::String, depth)?, Shape::String));
        }
        match kind {
            K::Array => {
                let n = self.array_length(v)?;
                let mut items = Vec::new();
                let mut elem = None;
                for i in 0..n {
                    let (v, s) = self.plan_arg(self.array_element(v, i)?, depth + 1)?;
                    if elem.as_ref().is_some_and(|e| e != &s) {
                        return Err(mismatch());
                    }
                    elem = Some(s);
                    items.push(v)
                }
                Ok((
                    Value::list(items),
                    Shape::List(Box::new(elem.unwrap_or(Shape::Unit))),
                ))
            }
            K::Object => {
                let mut values = Vec::new();
                let mut fields = Vec::new();
                for (i, key) in self.keys_in_order(v)?.into_iter().enumerate() {
                    let name = self.export(key, &Shape::String, depth)?;
                    let (val, s) = self.plan_arg(self.slot_value(v, 2 * i + 2)?, depth + 1)?;
                    fields.push((name.text().into(), s));
                    values.push(val)
                }
                Ok((Value::record(values), Shape::Record(fields)))
            }
            _ => Err(mismatch()),
        }
    }
}
