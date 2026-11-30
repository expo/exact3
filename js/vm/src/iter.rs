use super::*;
use exact_js_builtins_core::{Group, Operation};
use heap::type_error;
use seam::Key;
use suspension::Resume;
pub(super) fn iterator_object(value: V) -> Run<V> {
    if value.is_object() {
        Ok(value)
    } else {
        Err(type_error())
    }
}

pub(super) enum Iter {
    Custom {
        iterator: V,
        next: V,
    },
    Indexed {
        value: V,
        index: usize,
        len: Option<u64>,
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

    pub(super) fn iterator_next_result(&mut self, record: V, host: &mut dyn Host) -> Run<V> {
        if self.word(record, K::IteratorRecord, 2)? != V::UNDEFINED {
            return self
                .delegate_next(record, V::int(0), V::UNDEFINED, None, host)?
                .ok_or_else(type_error);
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
        self.iterator_record_with(value, None, host)
    }

    /// An iterator record for `value`; `read` is its `@@iterator` method
    /// where the caller has read it already.
    pub(super) fn iterator_record_with(
        &mut self,
        value: V,
        read: Option<V>,
        host: &mut dyn Host,
    ) -> Run<V> {
        let (iterator, next, cursor) = match self.iterator_with(value, false, read, host)? {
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
                let (value, next) = self.iterator_step(iterator, cursor, host)?;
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
        dest: Option<u32>,
        host: &mut dyn Host,
    ) -> Run<Option<V>> {
        let mode = Resume::decode(mode)?;
        // From fuel schedule 11 a synchronous generator's `yield*` calls `next`
        // itself and passes the iterator alone for a return or a throw. A
        // program of an earlier schedule passes an iterator record or is
        // refused, as that schedule refused it.
        if self.fuel_version() >= 11 && !self.kind_matches(record, K::IteratorRecord) {
            return self.delegate_completion(record, mode, value, dest, host);
        }
        let iterator = self.word(record, K::IteratorRecord, 0)?;
        let cursor = self.word(record, K::IteratorRecord, 2)?;
        if let Some(cursor) = Self::index(cursor) {
            return match mode {
                Resume::Return => self.iterator_result(value, true).map(Some),
                Resume::Throw => Err(type_error()),
                Resume::Next => {
                    self.spend(1)?;
                    let (value, next) = self.iterator_step(iterator, cursor, host)?;
                    self.state
                        .heap
                        .set_word(record, 2, V::number(next as f64))?;
                    self.iterator_result(value.unwrap_or(V::UNDEFINED), value.is_none())
                        .map(Some)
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
                Resume::Return => return self.iterator_result(value, true).map(Some),
                Resume::Throw => {
                    self.close_iterator_record(record, host)?;
                }
                Resume::Next => {}
            }
            return Err(type_error());
        }
        match dest {
            Some(dest) => {
                match self.dispatch_call(method, iterator, vec![value], false, dest, host)? {
                    Some(result) => iterator_object(result).map(Some),
                    None => {
                        self.frames.last_mut().unwrap().set_iterator_result(true);
                        Ok(None)
                    }
                }
            }
            None => iterator_object(self.callback(method, iterator, &[value], host)?).map(Some),
        }
    }
    /// A return or a throw passed to the iterator a `yield*` delegates to,
    /// as ECMA-262 §15.5.5 orders them: its `return` or `throw` method
    /// called with the value, or without one, the value returned, or the
    /// iterator closed and a `TypeError` thrown.
    fn delegate_completion(
        &mut self,
        iterator: V,
        mode: Resume,
        value: V,
        dest: Option<u32>,
        host: &mut dyn Host,
    ) -> Run<Option<V>> {
        if !iterator.is_object() {
            return Err(type_error());
        }
        let method = match mode {
            Resume::Next => return Err(type_error()),
            Resume::Return => self.get_value(iterator, Key::Name(b"return"), host)?,
            Resume::Throw => self.get_value(iterator, Key::Name(b"throw"), host)?,
        };
        self.root(method)?;
        if matches!(method, V::NULL | V::UNDEFINED) {
            if mode == Resume::Return {
                return self.iterator_result(value, true).map(Some);
            }
            let close = self.get_value(iterator, Key::Name(b"return"), host)?;
            if !matches!(close, V::NULL | V::UNDEFINED) {
                let result = self.callback(close, iterator, &[], host)?;
                if !result.is_object() {
                    return Err(type_error());
                }
            }
            return Err(type_error());
        }
        match dest {
            Some(dest) => {
                match self.dispatch_call(method, iterator, vec![value], false, dest, host)? {
                    Some(result) => iterator_object(result).map(Some),
                    None => {
                        self.frames.last_mut().unwrap().set_iterator_result(true);
                        Ok(None)
                    }
                }
            }
            None => iterator_object(self.callback(method, iterator, &[value], host)?).map(Some),
        }
    }
    pub(super) fn is_callable(&self, v: V) -> bool {
        v.handle_id(K::Proxy).is_some() && self.proxy_flags(v) & 1 != 0
            || v.native().is_some()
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
        self.get_with_receiver(obj, key, obj, host)
    }
    pub(super) fn array_like_length_number(&mut self, object: V, host: &mut dyn Host) -> Run<f64> {
        if self.kind_matches(object, K::Array) {
            return self.array_length(object).map(|length| length as f64);
        }
        let value = self.get_value(object, Key::Name(b"length"), host)?;
        Ok(self
            .to_number(value, host)?
            .max(0.)
            .trunc()
            .min(array_generic::MAX_SAFE as f64))
    }
    /// An array-like length is a safe integer on every target; storage
    /// indexes convert from it only where the elements exist.
    pub(super) fn array_like_length(&mut self, object: V, host: &mut dyn Host) -> Run<u64> {
        self.array_like_length_number(object, host)
            .map(|length| length as u64)
    }
    /// Whether calling `f` runs the core operation `operation`: `f` is that
    /// built-in, as a call resolves it.
    fn runs(&self, f: V, operation: (Group, Operation)) -> Run<bool> {
        Ok(self.builtin_identity(f)?.unwrap_or(f).core_operation() == Some(operation))
    }

    /// Whether stepping `iterator` gives what calling `next` on it and
    /// reading `done` and `value` of the result would (LLP 1189 §12.5): it is
    /// an engine iterator and `next` is the engine's, which steps it and
    /// answers a new ordinary object of those two data properties.
    pub(super) fn steps_natively(&self, iterator: V, next: V) -> Run<bool> {
        Ok(self.kind_matches(iterator, K::Iterator)
            && !self.seeded(counts::Seed::IterationProtocol)
            && (self.seeded(counts::Seed::IteratorNextUnread)
                || self.runs(next, (Group::Iterator, Operation::Next))?))
    }

    /// The iterator `method` would make of `array`, where no program can
    /// tell that `method` was not called and the iterator's `next` not read
    /// (LLP 1189 §12.5); otherwise undefined. `array` is an array, whose
    /// iteration no getter or trap can observe; `method` is the engine's
    /// `values`, which makes this record and does nothing else; and `next`,
    /// which a new iterator has only from the iterators' prototype, is that
    /// prototype's own property holding the engine's.
    pub(super) fn array_iteration(&mut self, array: V, method: V) -> Run<V> {
        if !self.kind_matches(array, K::Array)
            || !self.runs(method, (Group::Array, Operation::Values))?
            || self.seeded(counts::Seed::IterationProtocol)
        {
            return Ok(V::UNDEFINED);
        }
        // Until an iterator's prototype is first read no program holds it.
        if let Some(&prototype) = self.state.intrinsics.get(&intrinsics::ITERATOR) {
            let engine = match self.property(prototype, Key::Name(b"next"))? {
                Some((_, next)) => self.runs(next, (Group::Iterator, Operation::Next))?,
                None => false,
            };
            if !engine && !self.seeded(counts::Seed::IteratorNextUnread) {
                return Ok(V::UNDEFINED);
            }
        }
        if self.fuel_version() >= 11 {
            return Ok(array);
        }
        self.record(
            K::Iterator,
            &[array, V::int(arrays::ITER_VALUES), V::int(0)],
            None,
        )
    }

    /// The close lookup can expose the iterator as its receiver, even if an
    /// accessor was installed during the loop. Give it the next unread index.
    pub(super) fn materialize_iterator(&mut self, iter: V, native: V, cursor: V) -> Run<V> {
        if iter.handle_id(K::Array).is_some() && native == V::bool(true) {
            let cursor = if self.seeded(counts::Seed::CloseAtZero) {
                V::int(0)
            } else {
                cursor
            };
            self.record(
                K::Iterator,
                &[iter, V::int(arrays::ITER_VALUES), cursor],
                None,
            )
        } else {
            Ok(iter)
        }
    }

    pub(super) fn array_iterator_next(&mut self, iter: V, host: &mut dyn Host) -> Run<Option<V>> {
        let object = self.word(iter, K::Iterator, 0)?;
        if object == V::UNDEFINED {
            return Ok(None);
        }
        let cursor = self
            .word(iter, K::Iterator, 2)?
            .as_number()
            .ok_or_else(type_error)? as u64;
        if cursor >= self.array_like_length(object, host)? {
            self.state.heap.set_word(iter, 0, V::UNDEFINED)?;
            return Ok(None);
        }
        self.state
            .heap
            .set_word(iter, 2, V::number(cursor as f64 + 1.))?;
        let index = V::number(cursor as f64);
        let mode = self.word(iter, K::Iterator, 1)?;
        if mode == V::int(arrays::ITER_KEYS) {
            return Ok(Some(index));
        }
        let value = self.get_value(object, Key::Word(index), host)?;
        if mode == V::int(arrays::ITER_ENTRIES) {
            self.root(value)?;
            return self.record(K::Array, &[index, value], None).map(Some);
        }
        Ok(Some(value))
    }
    pub(super) fn iterator(
        &mut self,
        value: V,
        array_like: bool,
        host: &mut dyn Host,
    ) -> Run<Iter> {
        self.iterator_with(value, array_like, None, host)
    }

    /// `iterator`, with the value's `@@iterator` method as the caller read
    /// it, if it has: the method is then not read again.
    fn iterator_with(
        &mut self,
        value: V,
        array_like: bool,
        read: Option<V>,
        host: &mut dyn Host,
    ) -> Run<Iter> {
        if value == V::NULL || value == V::UNDEFINED {
            return Err(type_error());
        }
        if let Some(method) = read {
            if method != V::UNDEFINED && method != V::NULL {
                let iterator = self.callback(method, value, &[], host)?;
                self.root(iterator)?;
                let next = self.get_value(iterator, Key::Name(b"next"), host)?;
                self.root(next)?;
                return Ok(Iter::Custom { iterator, next });
            }
        } else if let Some(registry) = self
            .state
            .globals
            .get(4)
            .copied()
            .filter(|v| self.kind_matches(*v, K::Object))
        {
            // A value without a native iteration (a proxy, an object) is
            // asked for `@@iterator` even before any intrinsic has made it.
            let native = matches!(
                value.reference().map(|(k, _)| k),
                Some(K::Array | K::String | K::Map | K::Set | K::Iterator | K::TypedArray)
            ) || !value.is_object();
            let symbol = match self.property(registry, Key::Name(b"iterator"))? {
                Some((_, symbol)) => Some(symbol),
                None if !native => Some(self.well_known_symbol(b"iterator")?),
                None => None,
            };
            if let Some(symbol) = symbol {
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
            // ECMA-262 §7.3.18 LengthOfArrayLike: ToLength can throw.
            _ if array_like => Some(self.array_like_length(value, host)?),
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
                    if i as u64 >= *n {
                        return Ok(None);
                    }
                    (
                        Some(self.get_value(obj, Key::Word(V::number(i as f64)), host)?),
                        i + 1,
                    )
                } else {
                    self.iterator_step(obj, i, host)?
                };
                *index = next;
                Ok(v)
            }
        }
    }
    pub(super) fn iterator_step(
        &mut self,
        obj: V,
        i: usize,
        host: &mut dyn Host,
    ) -> Run<(Option<V>, usize)> {
        if let Some(id) = obj.handle_id(K::Array) {
            let entry = self
                .state
                .heap
                .entry_for(id, K::Array)
                .ok_or_else(type_error)?;
            if entry.elements != ElementKind::Dictionary {
                let bytes = self.state.heap.entry_bytes(entry)?;
                let words = bytes.as_chunks::<8>().0;
                if i >= words.len() {
                    return Ok((None, i.saturating_add(1)));
                }
                let value = V::word(u64::from_le_bytes(words[i]));
                if value != V::HOLE && value.handle_id(K::Getter).is_none() {
                    return Ok((Some(value), i.saturating_add(1)));
                }
                let value = if self.fuel_version() >= 11 {
                    self.get_value(obj, Key::Word(V::number(i as f64)), host)?
                } else if value == V::HOLE {
                    V::UNDEFINED
                } else {
                    value
                };
                return Ok((Some(value), i.saturating_add(1)));
            }
            return Ok((
                if i < self.array_length(obj)? {
                    Some(if self.fuel_version() >= 11 {
                        self.get_value(obj, Key::Word(V::number(i as f64)), host)?
                    } else {
                        self.array_element(obj, i)?
                    })
                } else {
                    None
                },
                i.saturating_add(1),
            ));
        }
        match self.state.heap.get(obj)?.kind {
            K::Array => unreachable!(),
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
            K::TypedArray => Ok((self.typed()?.read_value(self, obj, i)?, i.saturating_add(1))),
            K::Map | K::Set => {
                let (value, next) = self.next_row(
                    obj,
                    i as u64,
                    if self.kind_matches(obj, K::Set) { 1 } else { 2 },
                )?;
                // Every target refuses a row position past u32::MAX alike.
                Ok((value, u32::try_from(next).map_err(|_| oom())? as usize))
            }
            K::Enumeration => Ok((self.enumeration_next(obj, host)?, i.saturating_add(1))),
            K::Iterator
                if Self::index(self.word(obj, K::Iterator, 1)?).is_some_and(|mode| {
                    (arrays::ITER_VALUES as usize..=arrays::ITER_ENTRIES as usize).contains(&mode)
                }) =>
            {
                Ok((self.array_iterator_next(obj, host)?, i.saturating_add(1)))
            }
            K::Iterator if self.word(obj, K::Iterator, 1)? == V::int(arrays::ITER_STRING) => {
                let cursor = collections::position(self.word(obj, K::Iterator, 2)?)
                    .and_then(|cursor| usize::try_from(cursor).ok())
                    .ok_or_else(type_error)?;
                if cursor == u32::MAX as usize {
                    return Ok((None, i));
                }
                let target = self.word(obj, K::Iterator, 0)?;
                let (value, next) = self.iterator_step(target, cursor, host)?;
                let next = if value.is_some() {
                    next
                } else {
                    u32::MAX as usize
                };
                self.state.heap.set_word(obj, 2, V::number(next as f64))?;
                Ok((value, i.saturating_add(1)))
            }
            K::Iterator => {
                let target = self.word(obj, K::Iterator, 0)?;
                let mode = Self::index(self.word(obj, K::Iterator, 1)?).ok_or_else(type_error)?;
                let cursor = collections::position(self.word(obj, K::Iterator, 2)?)
                    .ok_or_else(type_error)?;
                if target == V::UNDEFINED {
                    let index = usize::try_from(cursor).map_err(|_| type_error())?;
                    return Ok((self.next_plan_row(obj, index)?, i.saturating_add(1)));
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

#[cfg(test)]
mod tests {
    use super::*;
    use exact_js_vm_api::bytecode::{BytecodeArtifact, Function, Op};

    struct NoHost;
    impl Host for NoHost {
        fn call_sync(&mut self, _: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
            panic!("unexpected host call")
        }

        fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
            panic!("unexpected host request")
        }
    }

    /// A loop the engine steps counts its turns in a register the step
    /// requires to be an index (LLP 1189 §12.5). The count stops at the
    /// largest index, so the step after it is not refused: a loop over an
    /// engine iterator takes any number of turns.
    #[test]
    fn a_step_past_the_largest_index_continues() {
        let mut r = Realm::new(Limits::default(), SessionInputs::default());
        r.remaining = 1_000_000;
        // Steps the iterator in register 0 twice, counting in register 1,
        // and answers the second element.
        let mut run = Function::new("run", 4);
        run.emit(Op::IteratorStep, &[2, 0, 1, 3]);
        run.emit(Op::IteratorStep, &[2, 0, 1, 3]);
        run.emit(Op::Return, &[2]);
        let program = Realm::verify_bytecode(&BytecodeArtifact::new(vec![run]).encode()).unwrap();
        r.constant_strings = program.0.empty_string_cache();
        r.state.program = Some(program);
        let array = r.record(K::Array, &[V::int(5), V::int(6)], None).unwrap();
        r.root(array).unwrap();
        let iterator = r
            .record(
                K::Iterator,
                &[array, V::int(arrays::ITER_VALUES), V::int(0)],
                None,
            )
            .unwrap();
        r.root(iterator).unwrap();
        let turns = V::number(f64::from(u32::MAX));
        let second = r.run(0, V::UNDEFINED, &[iterator, turns], &mut NoHost);
        assert_eq!(second.ok(), Some(V::int(6)));
    }
}
