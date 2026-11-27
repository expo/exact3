use super::*;
use core_builtin::arg;
use descriptors::ENUMERATE;
use heap::type_error;
use promises::KEYED_ELEMENT;
use seam::Key;

impl Realm {
    pub(super) fn promise_try(&mut self, ctor: V, args: &[V], host: &mut dyn Host) -> Run<V> {
        let cap = self.promise_capability(ctor, host)?;
        let result = self.callback(
            arg(args, 0),
            V::UNDEFINED,
            args.get(1..).unwrap_or_default(),
            host,
        );
        let (method, value) = match result {
            Ok(value) => (cap.resolve, value),
            Err(Failure::Thrown(thrown)) => (cap.reject, self.thrown_value(&thrown)?),
            Err(error) => return Err(error),
        };
        self.root(value)?;
        self.callback(method, V::UNDEFINED, &[value], host)?;
        Ok(cap.promise)
    }

    pub(super) fn promise_with_resolvers(&mut self, ctor: V, host: &mut dyn Host) -> Run<V> {
        let cap = self.promise_capability(ctor, host)?;
        let object = self.empty_object()?;
        self.root(object)?;
        self.named(object, b"promise", cap.promise)?;
        self.named(object, b"resolve", cap.resolve)?;
        self.named(object, b"reject", cap.reject)?;
        Ok(object)
    }

    pub(super) fn promise_all_keyed(
        &mut self,
        ctor: V,
        input: V,
        settled: bool,
        host: &mut dyn Host,
    ) -> Run<V> {
        let cap = self.promise_capability(ctor, host)?;
        let result = (|| {
            let resolve = self.get_value(ctor, Key::Name(b"resolve"), host)?;
            if !self.is_callable(resolve) || !input.is_object() {
                return Err(type_error());
            }
            self.root(resolve)?;
            let keys = self.internal_keys(input, true, false, host)?;
            self.root_all(&keys)?;
            let entries = self.record(K::Array, &[], None)?;
            self.root(entries)?;
            let count = self.record(K::Cell, &[V::int(1)], None)?;
            self.root(count)?;
            let scope = self.roots.len();
            for key in keys {
                self.spend(1)?;
                if !self
                    .internal_descriptor(input, key, host)?
                    .is_some_and(|p| p.flags & ENUMERATE != 0)
                {
                    self.roots.truncate(scope);
                    continue;
                }
                let value = self.get_value(input, Key::Word(key), host)?;
                self.root(value)?;
                let at = self.array_length(entries)? + 1;
                self.append_words(entries, 0, &[key, V::UNDEFINED])?;
                let next = self.callback(resolve, ctor, &[value], host)?;
                self.root(next)?;
                let then = self.get_value(next, Key::Name(b"then"), host)?;
                self.root(then)?;
                let used = self.record(K::Cell, &[V::bool(false)], None)?;
                self.root(used)?;
                let mut words = [
                    V::int(KEYED_ELEMENT as i32),
                    entries,
                    count,
                    cap.resolve,
                    used,
                    V::number(at as f64),
                    V::int(i32::from(settled)),
                ];
                let fulfill = self.record(K::NativeFn, &words, None)?;
                self.root(fulfill)?;
                self.native_promise_callback_fields(fulfill, 1)?;
                let reject = if settled {
                    words[6] = V::int(2);
                    let reject = self.record(K::NativeFn, &words, None)?;
                    self.root(reject)?;
                    self.native_promise_callback_fields(reject, 1)?;
                    reject
                } else {
                    cap.reject
                };
                let current = Self::index(self.word(count, K::Cell, 0)?).ok_or_else(type_error)?;
                self.state
                    .heap
                    .set_word(count, 0, V::number((current + 1) as f64))?;
                self.callback(then, next, &[fulfill, reject], host)?;
                self.roots.truncate(scope);
            }
            self.keyed_result(entries, count, cap.resolve, host)
        })();
        if let Err(error) = result {
            let Failure::Thrown(thrown) = error else {
                return Err(error);
            };
            let value = self.thrown_value(&thrown)?;
            self.root(value)?;
            self.callback(cap.reject, V::UNDEFINED, &[value], host)?;
        }
        Ok(cap.promise)
    }

    pub(super) fn finish_keyed_element(
        &mut self,
        callback: V,
        value: V,
        host: &mut dyn Host,
    ) -> Run<V> {
        let used = self.word(callback, K::NativeFn, 4)?;
        if self.word(used, K::Cell, 0)? == V::bool(true) {
            return Ok(V::UNDEFINED);
        }
        let mode = self.word(callback, K::NativeFn, 6)?;
        let value = if mode == V::int(0) {
            value
        } else {
            self.promise_settlement(value, mode == V::int(2))?
        };
        self.state.heap.set_word(used, 0, V::bool(true))?;
        let entries = self.word(callback, K::NativeFn, 1)?;
        let index = Self::index(self.word(callback, K::NativeFn, 5)?).ok_or_else(type_error)?;
        self.state.heap.set_word(entries, index, value)?;
        let count = self.word(callback, K::NativeFn, 2)?;
        let resolve = self.word(callback, K::NativeFn, 3)?;
        self.keyed_result(entries, count, resolve, host)?;
        Ok(V::UNDEFINED)
    }

    fn keyed_result(&mut self, entries: V, count: V, resolve: V, host: &mut dyn Host) -> Run<()> {
        let left = Self::index(self.word(count, K::Cell, 0)?)
            .and_then(|n| n.checked_sub(1))
            .ok_or_else(type_error)?;
        self.state.heap.set_word(count, 0, V::number(left as f64))?;
        if left == 0 {
            let start = self.roots.len();
            self.root(V::number(shape::DICTIONARY.0 as f64))?;
            let words = self.array_length(entries)?;
            self.pay_work(2 * words)?;
            self.ensure(|_| 8 * words)?;
            self.roots.extend(self.state.heap.words(entries)?);
            let value = self.record_roots(K::Object, start, None)?;
            self.root(value)?;
            self.set_direct_proto(value, V::NULL)?;
            self.callback(resolve, V::UNDEFINED, &[value], host)?;
        }
        Ok(())
    }
}
