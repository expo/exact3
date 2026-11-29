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
        #[cfg(debug_assertions)]
        if self.seeded(counts::Seed::PropertyKind) {
            self.kind(obj, K::Object)?;
        }
        // Reading the shape refuses a record that is not an ordinary object.
        let id = self.object_shape(obj)?;
        if id != shape::DICTIONARY {
            self.feedback.stats.shape_tree_walks += 1;
            return self
                .shaped_slot(id, key)?
                .map(|i| Ok((i, self.slot_value(obj, i)?)))
                .transpose();
        }
        let seeded = self.seeded(counts::Seed::KeyBytes) || self.seeded(counts::Seed::PropertyKind);
        let obj_id = obj.reference().unwrap().1;
        let atom = if !seeded { self.key_atom(key) } else { None };
        if let Some(atom) = atom {
            if let Some(&(slot, fuel)) = self.caches.dict_slots.get(&(obj_id, atom)) {
                debit(&mut self.remaining, &mut self.state.fuel, fuel)?;
                if slot == fast_map::CACHE_ABSENT {
                    return Ok(None);
                }
                let val = heap::word_at(self.state.heap.record_bytes(obj, K::Object)?, slot)?;
                if val == V::UNDEFINED
                    && !self.state.views.is_empty()
                    && self.state.views.contains_key(&obj_id)
                {
                    return Ok(Some((slot, self.read_view_slot(obj, slot)?)));
                }
                return Ok(Some((slot, val)));
            }
        }
        self.feedback.stats.dictionary_lookups += 1;
        let before = self.state.fuel;
        let found = self.dictionary_scan(obj, key)?;
        if let Some(atom) = atom {
            let slot = found.map_or(fast_map::CACHE_ABSENT, |(slot, _)| slot);
            self.caches
                .record_dict_slot(obj_id, atom, slot, self.state.fuel - before);
        }
        Ok(found)
    }

    fn dictionary_scan(&mut self, obj: V, key: Key<'_>) -> Run<Option<(usize, V)>> {
        let heap = &self.state.heap;
        if let Key::Word(symbol) = key {
            if self.kind_matches(symbol, K::Symbol) {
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
                if self.seeded(counts::Seed::KeyBytes) {
                    self.kind(v, K::String)?;
                }
                heap.record_bytes(v, K::String)?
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
                if val == V::UNDEFINED
                    && !self.state.views.is_empty()
                    && self.state.views.contains_key(&obj.reference().unwrap().1)
                {
                    drop(words);
                    return Ok(Some((i, self.read_view_slot(obj, i)?)));
                }
                return Ok(Some((i, val)));
            }
            i += 2;
        }
        Ok(None)
    }
    pub(crate) fn import(&mut self, v: &Value, s: &Shape, _depth: u32) -> Run<V> {
        let layout = self.declared_layout(s)?;
        self.import_layout(v, &layout)
    }
    pub(crate) fn export(&mut self, v: V, s: &Shape, _depth: u32) -> Run<Value> {
        let layout = self.declared_layout(s)?;
        self.export_layout(v, &layout, &mut String::new())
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
                    .map_err(|_| {
                        Refusal::new("LoneSurrogate", "host string contains a lone surrogate")
                    })?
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
                let bytes = b.clone();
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
                    let val = self.slot_value(v, 2 * i + 2)?;
                    let (val, s) = self.plan_arg(val, depth + 1)?;
                    fields.push((name.text().into(), s));
                    values.push(val)
                }
                Ok((Value::record(values), Shape::Record(fields)))
            }
            _ => Err(mismatch()),
        }
    }
}
