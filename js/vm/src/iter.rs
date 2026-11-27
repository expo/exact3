use super::*;
use heap::type_error;
use seam::Key;
use suspension::Resume;
pub(super) enum Iter {
    Custom {
        iterator: V,
        next: V,
    },
    Indexed {
        value: V,
        index: usize,
        len: Option<usize>,
    },
}
impl Realm {
    pub(super) fn async_iterator_record(&mut self, value: V, host: &mut dyn Host) -> Run<V> {
        let symbol = self.well_known_symbol(b"asyncIterator")?;
        let method = self.get_value(value, Key::Word(symbol), host)?;
        if matches!(method, V::UNDEFINED | V::NULL) {
            return self.iterator_record(value, host);
        }
        let iterator = self.callback(method, value, &[], host)?;
        if !iterator.is_object() {
            return Err(type_error());
        }
        self.root(iterator)?;
        let next = self.get_value(iterator, Key::Name(b"next"), host)?;
        self.record(
            K::IteratorRecord,
            &[iterator, next, V::UNDEFINED, V::bool(false), V::bool(true)],
            None,
        )
    }

    pub(super) fn async_iterator_protocol(&self, record: V) -> Run<V> {
        self.kind(record, K::IteratorRecord)?;
        let flag = self.state.heap.words(record)?.nth(4);
        Ok(V::bool(flag == Some(V::bool(true))))
    }

    pub(super) fn async_iterator_next(
        &mut self,
        record: V,
        wrap: V,
        host: &mut dyn Host,
    ) -> Run<V> {
        if wrap == V::bool(true) && self.async_iterator_protocol(record)? == V::bool(false) {
            return self.async_from_sync(record, false, host);
        }
        self.iterator_next_result(record, host)
    }

    fn iterator_next_result(&mut self, record: V, host: &mut dyn Host) -> Run<V> {
        if self.word(record, K::IteratorRecord, 2)? != V::UNDEFINED {
            return self.delegate_next(record, V::int(0), V::UNDEFINED, host);
        }
        let iterator = self.word(record, K::IteratorRecord, 0)?;
        let next = self.word(record, K::IteratorRecord, 1)?;
        self.callback(next, iterator, &[], host)
    }

    pub(super) fn async_iterator_close(
        &mut self,
        record: V,
        wrap: V,
        host: &mut dyn Host,
    ) -> Run<V> {
        if wrap == V::bool(true) && self.async_iterator_protocol(record)? == V::bool(false) {
            return self.async_from_sync(record, true, host);
        }
        if self.word(record, K::IteratorRecord, 2)? == V::UNDEFINED {
            let iterator = self.word(record, K::IteratorRecord, 0)?;
            let close = self.get_value(iterator, Key::Name(b"return"), host)?;
            if !matches!(close, V::UNDEFINED | V::NULL) {
                return self.callback(close, iterator, &[], host);
            }
        }
        self.iterator_result(V::UNDEFINED, true)
    }

    fn async_from_sync(&mut self, record: V, closing: bool, host: &mut dyn Host) -> Run<V> {
        let promise = self.promise()?;
        self.root(promise)?;
        let mut close_on_rejection = V::UNDEFINED;
        let step = (|| {
            let iterator = self.word(record, K::IteratorRecord, 0)?;
            let indexed = self.word(record, K::IteratorRecord, 2)? != V::UNDEFINED;
            let result = if closing {
                let close = if indexed {
                    V::UNDEFINED
                } else {
                    self.get_value(iterator, Key::Name(b"return"), host)?
                };
                if matches!(close, V::UNDEFINED | V::NULL) {
                    let result = self.iterator_result(V::UNDEFINED, true)?;
                    return self.settle_js(promise, result, false, host);
                }
                self.callback(close, iterator, &[], host)?
            } else {
                self.iterator_next_result(record, host)?
            };
            if !result.is_object() {
                return Err(type_error());
            }
            self.root(result)?;
            let done = self.get_value(result, Key::Name(b"done"), host)?;
            let done = self.builtin_truthy(done);
            let value = self.get_value(result, Key::Name(b"value"), host)?;
            self.root(value)?;
            if !closing && !done {
                close_on_rejection = record;
            }
            let wrapped = self.await_resolved(value, host)?;
            self.root(wrapped)?;
            let callback = self.record(
                K::NativeFn,
                &[
                    V::int(promises::ASYNC_FROM_SYNC),
                    V::bool(done),
                    close_on_rejection,
                ],
                None,
            )?;
            self.root(callback)?;
            self.react(wrapped, callback, promise)
        })();
        match step {
            Ok(()) => {}
            Err(Failure::Thrown(message)) => {
                let error = self.thrown_value(&message)?;
                self.root(error)?;
                self.close_after_rejection(close_on_rejection, host)?;
                self.settle(promise, error, true)?;
            }
            Err(error) => return Err(error),
        }
        Ok(promise)
    }

    pub(super) fn close_after_rejection(&mut self, record: V, host: &mut dyn Host) -> Run<()> {
        if record != V::UNDEFINED {
            match self.close_iterator_record(record, host) {
                Ok(_) => {}
                Err(Failure::Thrown(_)) => self.thrown = None,
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    pub(super) fn iterator_record(&mut self, value: V, host: &mut dyn Host) -> Run<V> {
        let (iterator, next, cursor) = match self.iterator(value, false, host)? {
            Iter::Custom { iterator, next } if iterator.is_object() => {
                (iterator, next, V::UNDEFINED)
            }
            Iter::Custom { .. } => return Err(type_error()),
            Iter::Indexed { value, .. } => (value, V::UNDEFINED, V::int(0)),
        };
        self.record(
            K::IteratorRecord,
            &[iterator, next, cursor, V::bool(false)],
            None,
        )
    }

    pub(super) fn iterator_take(
        &mut self,
        record: V,
        used: bool,
        host: &mut dyn Host,
    ) -> Run<Option<V>> {
        if self.word(record, K::IteratorRecord, 3)? == V::bool(true) {
            return Ok(None);
        }
        let iterator = self.word(record, K::IteratorRecord, 0)?;
        let cursor = self.word(record, K::IteratorRecord, 2)?;
        let step = (|| {
            self.spend(1)?;
            if let Some(cursor) = Self::index(cursor) {
                let (value, next) = self.iterator_step(iterator, cursor)?;
                self.state
                    .heap
                    .set_word(record, 2, V::number(next as f64))?;
                return Ok(value.map(|value| if used { value } else { V::UNDEFINED }));
            }
            let next = self.word(record, K::IteratorRecord, 1)?;
            let result = self.callback(next, iterator, &[], host)?;
            self.root(result)?;
            if !result.is_object() {
                return Err(type_error());
            }
            let done = self.get_value(result, Key::Name(b"done"), host)?;
            if self.builtin_truthy(done) {
                Ok(None)
            } else if used {
                self.get_value(result, Key::Name(b"value"), host).map(Some)
            } else {
                Ok(Some(V::UNDEFINED))
            }
        })();
        if matches!(step, Ok(None) | Err(Failure::Thrown(_))) {
            self.state.heap.set_word(record, 3, V::bool(true))?;
        }
        step
    }

    pub(super) fn iterator_next_value(
        &mut self,
        record: V,
        used: bool,
        host: &mut dyn Host,
    ) -> Run<V> {
        Ok(self
            .iterator_take(record, used, host)?
            .unwrap_or(V::UNDEFINED))
    }
    pub(super) fn close_iterator_record(&mut self, record: V, host: &mut dyn Host) -> Run<V> {
        if self.word(record, K::IteratorRecord, 3)? == V::bool(true) {
            return Ok(V::UNDEFINED);
        }
        self.state.heap.set_word(record, 3, V::bool(true))?;
        if self.word(record, K::IteratorRecord, 2)? == V::UNDEFINED {
            let iterator = self.word(record, K::IteratorRecord, 0)?;
            let close = self.get_value(iterator, Key::Name(b"return"), host)?;
            if !matches!(close, V::NULL | V::UNDEFINED) {
                let result = self.callback(close, iterator, &[], host)?;
                if !result.is_object() {
                    return Err(type_error());
                }
            }
        }
        Ok(V::UNDEFINED)
    }

    pub(super) fn delegate_next(
        &mut self,
        record: V,
        mode: V,
        value: V,
        host: &mut dyn Host,
    ) -> Run<V> {
        let mode = Resume::decode(mode)?;
        let iterator = self.word(record, K::IteratorRecord, 0)?;
        let cursor = self.word(record, K::IteratorRecord, 2)?;
        if let Some(cursor) = Self::index(cursor) {
            return match mode {
                Resume::Return => self.iterator_result(value, true),
                Resume::Throw => Err(type_error()),
                Resume::Next => {
                    self.spend(1)?;
                    let (value, next) = self.iterator_step(iterator, cursor)?;
                    self.state
                        .heap
                        .set_word(record, 2, V::number(next as f64))?;
                    self.iterator_result(value.unwrap_or(V::UNDEFINED), value.is_none())
                }
            };
        }
        let method = match mode {
            Resume::Next => self.word(record, K::IteratorRecord, 1)?,
            Resume::Return => self.get_value(iterator, Key::Name(b"return"), host)?,
            Resume::Throw => self.get_value(iterator, Key::Name(b"throw"), host)?,
        };
        if matches!(method, V::NULL | V::UNDEFINED) {
            match mode {
                Resume::Return => return self.iterator_result(value, true),
                Resume::Throw => {
                    self.close_iterator_record(record, host)?;
                }
                Resume::Next => {}
            }
            return Err(type_error());
        }
        let result = self.callback(method, iterator, &[value], host)?;
        if !result.is_object() {
            return Err(type_error());
        }
        Ok(result)
    }
    pub(super) fn is_callable(&self, v: V) -> bool {
        v.native().is_some()
            || v.typed_id().is_some()
            || matches!(
                v.reference(),
                Some((
                    K::Closure | K::NativeFn | K::BuiltinFn | K::BoundFn | K::Class,
                    _
                ))
            )
    }
    pub(super) fn get_value(&mut self, obj: V, key: Key<'_>, host: &mut dyn Host) -> Run<V> {
        let v = self.lookup(obj, key)?.unwrap_or(V::UNDEFINED);
        if self.kind_matches(v, K::Getter) {
            self.read_accessor(v, obj, host)
        } else {
            Ok(v)
        }
    }
    pub(super) fn array_like_length(&mut self, object: V, host: &mut dyn Host) -> Run<usize> {
        if self.kind_matches(object, K::Array) {
            return self.array_length(object);
        }
        let value = self.get_value(object, Key::Name(b"length"), host)?;
        Ok(self
            .numeric(value)
            .max(0.)
            .trunc()
            .min(9_007_199_254_740_991.) as usize)
    }
    pub(super) fn array_iterator_next(&mut self, iter: V, host: &mut dyn Host) -> Run<Option<V>> {
        let object = self.word(iter, K::Iterator, 0)?;
        if object == V::UNDEFINED {
            return Ok(None);
        }
        let cursor = self
            .word(iter, K::Iterator, 2)?
            .as_number()
            .ok_or_else(type_error)? as usize;
        if cursor >= self.array_like_length(object, host)? {
            self.state.heap.set_word(iter, 0, V::UNDEFINED)?;
            return Ok(None);
        }
        self.state
            .heap
            .set_word(iter, 2, V::number(cursor as f64 + 1.))?;
        self.get_value(object, Key::Word(V::number(cursor as f64)), host)
            .map(Some)
    }
    pub(super) fn iterator(
        &mut self,
        value: V,
        array_like: bool,
        host: &mut dyn Host,
    ) -> Run<Iter> {
        if value == V::NULL || value == V::UNDEFINED {
            return Err(type_error());
        }
        if let Some(registry) = self
            .state
            .globals
            .get(4)
            .copied()
            .filter(|v| self.kind_matches(*v, K::Object))
        {
            if let Some((_, symbol)) = self.property(registry, Key::Name(b"iterator"))? {
                let method = self.get_value(value, Key::Word(symbol), host)?;
                if method != V::UNDEFINED && method != V::NULL {
                    let iterator = self.callback(method, value, &[], host)?;
                    self.root(iterator)?;
                    let next = self.get_value(iterator, Key::Name(b"next"), host)?;
                    self.root(next)?;
                    return Ok(Iter::Custom { iterator, next });
                }
            }
        }
        let len = match value.reference().map(|(k, _)| k) {
            Some(K::Array | K::String | K::Map | K::Set | K::Iterator | K::TypedArray) => None,
            _ if array_like => {
                let v = self.get_value(value, Key::Name(b"length"), host)?;
                Some(self.numeric(v) as usize)
            }
            _ => return Err(type_error()),
        };
        Ok(Iter::Indexed {
            value,
            index: 0,
            len,
        })
    }
    pub(super) fn next_value(&mut self, iter: &mut Iter, host: &mut dyn Host) -> Run<Option<V>> {
        self.spend(1)?;
        match iter {
            Iter::Custom { iterator, next } => {
                let result = self.callback(*next, *iterator, &[], host)?;
                self.root(result)?;
                if !result.is_object() {
                    return Err(type_error());
                }
                let done = self.get_value(result, Key::Name(b"done"), host)?;
                if self.builtin_truthy(done) {
                    Ok(None)
                } else {
                    Ok(Some(self.get_value(result, Key::Name(b"value"), host)?))
                }
            }
            Iter::Indexed { value, index, len } => {
                let i = *index;
                let obj = *value;
                let (v, next) = if let Some(n) = len {
                    if i >= *n {
                        return Ok(None);
                    }
                    (
                        Some(self.get_value(obj, Key::Word(V::number(i as f64)), host)?),
                        i + 1,
                    )
                } else {
                    self.iterator_step(obj, i)?
                };
                *index = next;
                Ok(v)
            }
        }
    }
    pub(super) fn iterator_step(&mut self, obj: V, i: usize) -> Run<(Option<V>, usize)> {
        match self.state.heap.get(obj)?.kind {
            K::Array => Ok((
                if i < self.array_length(obj)? {
                    Some(self.array_element(obj, i)?)
                } else {
                    None
                },
                i.saturating_add(1),
            )),
            K::String => {
                let (bytes, index) = self.str_parts(obj)?;
                let mut units = index.units(bytes, i as u32);
                let Some(first) = units.next() else {
                    return Ok((None, i));
                };
                let second = units.next().filter(|v| {
                    (0xd800..=0xdbff).contains(&first) && (0xdc00..=0xdfff).contains(v)
                });
                let text = string::encode(std::iter::once(first).chain(second));
                drop(units);
                Ok((
                    Some(self.text(&text)?),
                    i + 1 + usize::from(second.is_some()),
                ))
            }
            K::TypedArray => Ok((self.typed()?.read(self, obj, i)?, i.saturating_add(1))),
            K::Map | K::Set => {
                self.next_row(obj, i, if self.kind_matches(obj, K::Set) { 1 } else { 2 })
            }
            K::Enumeration => Ok((self.enumeration_next(obj)?, i.saturating_add(1))),
            K::Iterator => {
                let target = self.word(obj, K::Iterator, 0)?;
                let mode = Self::index(self.word(obj, K::Iterator, 1)?).ok_or_else(type_error)?;
                let cursor = Self::index(self.word(obj, K::Iterator, 2)?).ok_or_else(type_error)?;
                if target == V::UNDEFINED {
                    return Ok((self.next_plan_row(obj, cursor)?, i.saturating_add(1)));
                }
                let (val, next) = self.next_row(target, cursor, mode as u32)?;
                self.state.heap.set_word(
                    obj,
                    2,
                    V::number(if val.is_some() {
                        next as f64
                    } else {
                        u32::MAX as f64
                    }),
                )?;
                Ok((val, i.saturating_add(1)))
            }
            _ => Err(type_error()),
        }
    }
}
