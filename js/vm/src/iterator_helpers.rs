use super::*;
use core_builtin::arg;
use exact_js_builtins_core::Operation as Op;
use heap::type_error;
use seam::Key;

const WRAPPER_PROTOTYPE: u32 = (1 << 18) | 8;
const HELPER_PROTOTYPE: u32 = (1 << 18) | 9;
pub(super) const HELPER_STATE: &[u8] = b"iteratorHelper";
pub(super) const WRAPPED_RECORD: &[u8] = b"iteratorRecord";

impl Realm {
    pub(super) fn iterator_direct(&mut self, iterator: V, host: &mut dyn Host) -> Run<V> {
        if !iterator.is_object() {
            return Err(type_error());
        }
        let next = self.get_value(iterator, Key::Name(b"next"), host)?;
        self.record(
            K::IteratorRecord,
            &[iterator, next, V::UNDEFINED, V::bool(false)],
            None,
        )
    }

    pub(super) fn iterator_flattenable(
        &mut self,
        input: V,
        strings: bool,
        host: &mut dyn Host,
    ) -> Run<V> {
        if !(input.is_object() || strings && input.handle_id(K::String).is_some()) {
            return Err(type_error());
        }
        let key = self.well_known_symbol(b"iterator")?;
        let method = self.get_value(input, Key::Word(key), host)?;
        let iterator = if matches!(method, V::UNDEFINED | V::NULL) {
            input
        } else {
            self.callback(method, input, &[], host)?
        };
        self.root(iterator)?;
        self.iterator_direct(iterator, host)
    }

    /// ECMA-262 §27.1. Cache next when taking the iterator record.
    pub(super) fn iterator_from(&mut self, input: V, host: &mut dyn Host) -> Run<V> {
        let record = self.iterator_flattenable(input, true, host)?;
        self.root(record)?;
        let iterator = self.word(record, K::IteratorRecord, 0)?;
        let base = self.iterator_prototype(false)?;
        // A proxy's trap can answer a fresh prototype held nowhere else; the
        // walk keeps the current one in a root slot it replaces.
        let slot = self.roots.len();
        let mut parent = self.internal_proto(iterator, host)?;
        self.root(parent)?;
        while parent != V::NULL {
            self.spend(1)?;
            if parent == base {
                return Ok(iterator);
            }
            parent = self.internal_proto(parent, host)?;
            self.roots[slot] = parent;
        }
        self.iterator_wrapper(
            base,
            WRAPPER_PROTOTYPE,
            "iterator-wrapper",
            WRAPPED_RECORD,
            record,
        )
    }

    fn iterator_wrapper(
        &mut self,
        base: V,
        key: u32,
        group: &str,
        field: &[u8],
        state: V,
    ) -> Run<V> {
        let prototype = if let Some(&prototype) = self.state.intrinsics.get(&key) {
            prototype
        } else {
            let object = self.instance(base)?;
            self.root(object)?;
            let own = self.own_object(object)?;
            self.install_core_members(own, group)?;
            self.remember_intrinsic(key, object)?;
            object
        };
        let wrapper = self.instance(prototype)?;
        self.root(wrapper)?;
        let bag = self.private_bag(wrapper)?;
        self.named_hidden(bag, field, state)?;
        Ok(wrapper)
    }

    pub(super) fn iterator_concat(&mut self, args: &[V], host: &mut dyn Host) -> Run<V> {
        let symbol = self.well_known_symbol(b"iterator")?;
        let start = self.roots.len();
        for &iterable in args {
            self.spend(1)?;
            if !iterable.is_object() {
                return Err(type_error());
            }
            let scope = self.roots.len();
            let method = self.get_value(iterable, Key::Word(symbol), host)?;
            self.roots.truncate(scope);
            if !self.is_callable(method) {
                return Err(type_error());
            }
            self.root_all(&[iterable, method])?;
        }
        let inputs = self.record_roots(K::Array, start, None)?;
        self.root(inputs)?;
        let op = V::builtin("Iterator", b"concat").unwrap();
        let state = self.record(
            K::Array,
            &[V::UNDEFINED, op, inputs, V::int(0), V::bool(false)],
            None,
        )?;
        self.make_iterator_helper(state)
    }

    pub(super) fn make_iterator_helper(&mut self, state: V) -> Run<V> {
        self.root(state)?;
        let base = self.iterator_prototype(false)?;
        self.iterator_wrapper(
            base,
            HELPER_PROTOTYPE,
            "iterator-helper",
            HELPER_STATE,
            state,
        )
    }

    fn close_concat(&mut self, state: V) -> Run<()> {
        self.state.heap.set_word(state, 0, V::UNDEFINED)?;
        self.state.heap.set_word(state, 2, V::UNDEFINED)
    }

    fn concat_resume(
        &mut self,
        state: V,
        active: V,
        method: Op,
        host: &mut dyn Host,
    ) -> Run<Option<V>> {
        if method == Op::IteratorReturn {
            self.root(active)?;
            self.close_concat(state)?;
            if active != V::UNDEFINED {
                self.close_iterator_record(active, host)?;
            }
            return Ok(None);
        }
        let result = self.concat_next(state, host);
        if matches!(result, Err(Failure::Thrown(_))) {
            self.close_concat(state)?;
        }
        result
    }

    fn concat_next(&mut self, state: V, host: &mut dyn Host) -> Run<Option<V>> {
        let inputs = self.word(state, K::Array, 2)?;
        if inputs == V::UNDEFINED {
            return Ok(None);
        }
        let scope = self.roots.len();
        loop {
            let mut active = self.word(state, K::Array, 0)?;
            if active == V::UNDEFINED {
                let index = Self::index(self.word(state, K::Array, 3)?).ok_or_else(type_error)?;
                if index == self.array_length(inputs)? {
                    self.close_concat(state)?;
                    return Ok(None);
                }
                self.spend(1)?;
                let iterable = self.word(inputs, K::Array, index)?;
                let method = self.word(inputs, K::Array, index + 1)?;
                let iterator = self.callback(method, iterable, &[], host)?;
                self.root(iterator)?;
                active = self.iterator_direct(iterator, host)?;
                self.state.heap.set_word(state, 0, active)?;
                self.state
                    .heap
                    .set_word(state, 3, V::number((index + 2) as f64))?;
                self.roots.truncate(scope);
            }
            let value = self.iterator_take(active, true, host)?;
            self.roots.truncate(scope);
            if value.is_some() {
                return Ok(value);
            }
            self.state.heap.set_word(state, 0, V::UNDEFINED)?;
        }
    }

    fn iterator_private(&mut self, receiver: V, field: &[u8]) -> Run<V> {
        let bag = receiver
            .reference()
            .and_then(|(_, id)| self.state.private.get(&id))
            .copied()
            .ok_or_else(type_error)?;
        self.property(bag, Key::Name(field))?
            .map(|(_, value)| value)
            .ok_or_else(type_error)
    }

    pub(super) fn iterator_wrapper_method(
        &mut self,
        method: Op,
        receiver: V,
        host: &mut dyn Host,
    ) -> Run<V> {
        let record = self.iterator_private(receiver, WRAPPED_RECORD)?;
        if method == Op::Next {
            self.iterator_next_result(record, host)
        } else {
            let iterator = self.word(record, K::IteratorRecord, 0)?;
            let close = self.get_value(iterator, Key::Name(b"return"), host)?;
            if matches!(close, V::NULL | V::UNDEFINED) {
                self.iterator_result(V::UNDEFINED, true)
            } else {
                self.callback(close, iterator, &[], host)
            }
        }
    }

    pub(super) fn iterator_lazy(
        &mut self,
        method: Op,
        receiver: V,
        argument: V,
        host: &mut dyn Host,
    ) -> Run<V> {
        if !receiver.is_object() {
            return Err(type_error());
        }
        let param = if matches!(method, Op::Take | Op::Drop) {
            // ECMA-262 §27.1.4.1 and §27.1.4.12: IfAbruptCloseIterator closes
            // the source and keeps the conversion's exception.
            let number = match self.to_number(argument, host) {
                Ok(number) => number,
                Err(error @ Failure::Thrown(_)) => {
                    let pending = self.thrown.take();
                    if let Some(value) = pending {
                        self.root(value)?;
                    }
                    let closed = self.iterator_bad_argument(receiver, error, host);
                    self.thrown = pending;
                    return closed;
                }
                Err(error) => return Err(error),
            };
            let number = number.trunc();
            if number.is_nan() || number < 0. {
                return self.iterator_bad_argument(receiver, core_builtin::range(), host);
            }
            V::number(number)
        } else if self.is_callable(argument) {
            argument
        } else {
            return self.iterator_bad_argument(receiver, type_error(), host);
        };
        let record = self.iterator_direct(receiver, host)?;
        self.root(record)?;
        let operation =
            V::builtin("iterator-prototype", method.name().as_bytes()).ok_or_else(type_error)?;
        let words = [
            record,
            operation,
            param,
            V::int(0),
            V::bool(false),
            V::UNDEFINED,
        ];
        let count = if method == Op::FlatMap { 6 } else { 5 };
        let state = self.record(K::Array, &words[..count], None)?;
        self.make_iterator_helper(state)
    }

    fn iterator_bad_argument<T>(
        &mut self,
        receiver: V,
        error: Failure,
        host: &mut dyn Host,
    ) -> Run<T> {
        let record = self.record(
            K::IteratorRecord,
            &[receiver, V::UNDEFINED, V::UNDEFINED, V::bool(false)],
            None,
        )?;
        self.root(record)?;
        self.close_after_rejection(record, host)?;
        Err(error)
    }

    fn iterator_includes(
        &mut self,
        receiver: V,
        search: V,
        skip: V,
        host: &mut dyn Host,
    ) -> Run<V> {
        let Some(mut skip) = (if skip == V::UNDEFINED {
            Some(0.)
        } else {
            skip.as_number()
        }) else {
            return self.iterator_bad_argument(receiver, type_error(), host);
        };
        if skip.is_nan() || skip.is_finite() && skip.fract() != 0. {
            return self.iterator_bad_argument(receiver, type_error(), host);
        }
        if skip < 0. || skip.is_finite() && skip > 9_007_199_254_740_991. {
            return self.iterator_bad_argument(receiver, core_builtin::range(), host);
        }
        let record = self.iterator_direct(receiver, host)?;
        self.root(record)?;
        loop {
            let scope = self.roots.len();
            let next = self.iterator_take(record, skip == 0., host)?;
            let Some(next) = next else {
                return Ok(V::bool(false));
            };
            if skip > 0. {
                skip -= 1.;
            } else if self.equal(next, search)?
                || next.as_number().is_some_and(f64::is_nan)
                    && search.as_number().is_some_and(f64::is_nan)
            {
                self.close_iterator_record(record, host)?;
                return Ok(V::bool(true));
            }
            self.roots.truncate(scope);
        }
    }

    fn iterator_join(&mut self, receiver: V, separator: V, host: &mut dyn Host) -> Run<V> {
        let separator = if separator == V::UNDEFINED {
            vec![b',' as u16]
        } else {
            let text = match self.to_string(separator, host) {
                Ok(text) => text,
                Err(error @ Failure::Thrown(_)) => {
                    let pending = self.thrown.take();
                    if let Some(value) = pending {
                        self.root(value)?;
                    }
                    let result = self.iterator_bad_argument(receiver, error, host);
                    self.thrown = pending;
                    return result;
                }
                Err(error) => return Err(error),
            };
            self.units_of(text)?
        };
        let record = self.iterator_direct(receiver, host)?;
        self.root(record)?;
        self.scratch_scope(separator.len() * 2, |r| {
            let (mut output, mut held, mut first) = (Vec::new(), 0, true);
            loop {
                let scope = r.roots.len();
                let Some(value) = r.iterator_take(record, true, host)? else {
                    break;
                };
                if !first {
                    r.join_units(&mut output, &separator, &mut held)?;
                }
                first = false;
                if !matches!(value, V::NULL | V::UNDEFINED) {
                    r.root(value)?;
                    let text = r.to_string(value, host);
                    let text = r.iterator_abrupt(record, text, host)?;
                    let units = r.units_of(text)?;
                    r.join_units(&mut output, &units, &mut held)?;
                }
                r.roots.truncate(scope);
            }
            r.from_units(&output)
        })
    }

    fn join_units(&mut self, output: &mut Vec<u16>, units: &[u16], held: &mut usize) -> Run<()> {
        let room = output
            .len()
            .checked_add(units.len())
            .and_then(usize::checked_next_power_of_two)
            .and_then(|n| n.max(4).checked_mul(2))
            .ok_or_else(oom)?;
        self.scratch_grow(held, room)?;
        self.spend(units.len() as u64)?;
        output.extend_from_slice(units);
        Ok(())
    }

    fn iterator_batches(
        &mut self,
        method: Op,
        receiver: V,
        size: V,
        undersized: V,
        host: &mut dyn Host,
    ) -> Run<V> {
        let Some(width) = size.as_number().filter(|width| width.fract() == 0.) else {
            return self.iterator_bad_argument(receiver, type_error(), host);
        };
        if !(1. ..=u32::MAX as f64).contains(&width) {
            return self.iterator_bad_argument(receiver, core_builtin::range(), host);
        }
        let partial = if method == Op::Chunks {
            true
        } else if undersized == V::UNDEFINED {
            false
        } else if undersized.handle_id(K::String).is_some() {
            match self.state.heap.bytes(undersized)? {
                b"only-full" => false,
                b"allow-partial" => true,
                _ => return self.iterator_bad_argument(receiver, type_error(), host),
            }
        } else {
            return self.iterator_bad_argument(receiver, type_error(), host);
        };
        let record = self.iterator_direct(receiver, host)?;
        self.root(record)?;
        let operation =
            V::builtin("iterator-prototype", method.name().as_bytes()).ok_or_else(type_error)?;
        let state = self.record(
            K::Array,
            &[
                record,
                operation,
                size,
                V::int(0),
                V::bool(false),
                V::bool(partial),
                V::UNDEFINED,
            ],
            None,
        )?;
        self.make_iterator_helper(state)
    }

    // A batch reads each input once. A full window retains one ring, replaces
    // one slot per input, and pays for the independent array it publishes.
    fn iterator_batch_next(
        &mut self,
        state: V,
        record: V,
        op: Op,
        host: &mut dyn Host,
    ) -> Run<Option<V>> {
        let width = Self::index(self.word(state, K::Array, 2)?).ok_or_else(type_error)?;
        let start = self.roots.len();
        let ring = self.word(state, K::Array, 6)?;
        if ring != V::UNDEFINED {
            match self.iterator_take(record, true, host) {
                Ok(Some(item)) => {
                    let head =
                        Self::index(self.word(state, K::Array, 3)?).ok_or_else(type_error)?;
                    self.pay_work(width)?;
                    self.state.heap.set_word(ring, head, item)?;
                    self.roots.truncate(start);
                    let head = (head + 1) % width;
                    self.state.heap.set_word(state, 3, V::number(head as f64))?;
                    self.ensure(|_| 8 * width)?;
                    let values = self.state.heap.words(ring)?;
                    self.roots
                        .extend(values.clone().skip(head).chain(values.take(head)));
                }
                result => {
                    self.state.heap.set_word(state, 6, V::UNDEFINED)?;
                    return result;
                }
            }
        } else {
            for _ in 0..width {
                let scope = self.roots.len();
                let item = self.iterator_take(record, true, host)?;
                self.roots.truncate(scope);
                let Some(item) = item else { break };
                self.root(item)?;
            }
            let count = self.roots.len() - start;
            if count == 0 || count < width && self.word(state, K::Array, 5)? != V::bool(true) {
                return Ok(None);
            }
            if count == width && op == Op::Windows {
                self.pay_work(count)?;
                let ring = self.record_roots(K::Array, start, None)?;
                self.state.heap.set_word(state, 6, ring)?;
            }
        }
        self.pay_work(self.roots.len() - start)?;
        self.record_roots(K::Array, start, None).map(Some)
    }

    pub(super) fn iterator_helper_method(
        &mut self,
        method: Op,
        receiver: V,
        host: &mut dyn Host,
    ) -> Run<V> {
        let state = self.iterator_private(receiver, HELPER_STATE)?;
        if self.word(state, K::Array, 4)? == V::bool(true) {
            return Err(type_error());
        }
        let record = self.word(state, K::Array, 0)?;
        let (_, op) = self
            .word(state, K::Array, 1)?
            .core_operation()
            .ok_or_else(type_error)?;
        self.state.heap.set_word(state, 4, V::bool(true))?;
        let result = if op == Op::Concat {
            self.concat_resume(state, record, method, host)
        } else if matches!(op, Op::Zip | Op::ZipKeyed) {
            self.zip_resume(state, record, op, method, host)
        } else if method == Op::IteratorReturn {
            self.close_iterator_helper(state, record, op, host)
                .map(|_| None)
        } else if op == Op::FlatMap {
            self.iterator_flat_map_next(state, record, host)
        } else if matches!(op, Op::Chunks | Op::Windows) {
            self.iterator_batch_next(state, record, op, host)
        } else {
            self.iterator_helper_next(state, record, op, host)
        };
        self.state.heap.set_word(state, 4, V::bool(false))?;
        let item = result?;
        self.iterator_result(item.unwrap_or(V::UNDEFINED), item.is_none())
    }

    fn close_iterator_helper(
        &mut self,
        state: V,
        record: V,
        op: Op,
        host: &mut dyn Host,
    ) -> Run<V> {
        if matches!(op, Op::Chunks | Op::Windows) {
            self.state.heap.set_word(state, 6, V::UNDEFINED)?;
        }
        if op == Op::FlatMap {
            let inner = self.word(state, K::Array, 5)?;
            if inner != V::UNDEFINED {
                self.root(inner)?;
                self.state.heap.set_word(state, 5, V::UNDEFINED)?;
                let result = self.close_iterator_record(inner, host);
                self.iterator_abrupt(record, result, host)?;
            }
        }
        self.close_iterator_record(record, host)
    }

    fn iterator_flat_map_next(
        &mut self,
        state: V,
        record: V,
        host: &mut dyn Host,
    ) -> Run<Option<V>> {
        let scope = self.roots.len();
        loop {
            let inner = self.word(state, K::Array, 5)?;
            if inner != V::UNDEFINED {
                let result = self.iterator_take(inner, true, host);
                self.roots.truncate(scope);
                if let Ok(Some(value)) = result {
                    return Ok(Some(value));
                }
                self.state.heap.set_word(state, 5, V::UNDEFINED)?;
                self.iterator_abrupt(record, result, host)?;
            }
            let Some(item) = self.iterator_take(record, true, host)? else {
                return Ok(None);
            };
            self.root(item)?;
            let at = self.word(state, K::Array, 3)?;
            let mapper = self.word(state, K::Array, 2)?;
            let mapped = self.iterator_callback(record, mapper, &[item, at], host)?;
            self.root(mapped)?;
            let result = self.iterator_flattenable(mapped, false, host);
            let inner = self.iterator_abrupt(record, result, host)?;
            self.state.heap.set_word(state, 5, inner)?;
            self.state.heap.set_word(
                state,
                3,
                V::number(at.as_number().ok_or_else(type_error)? + 1.),
            )?;
            self.roots.truncate(scope);
        }
    }

    fn iterator_helper_next(
        &mut self,
        state: V,
        record: V,
        op: Op,
        host: &mut dyn Host,
    ) -> Run<Option<V>> {
        let mut param = self.word(state, K::Array, 2)?;
        let scope = self.roots.len();
        if op == Op::Drop {
            while param != V::int(0) && param.as_number() != Some(0.) {
                let step = self.iterator_take(record, false, host)?;
                self.roots.truncate(scope);
                if step.is_none() {
                    return Ok(None);
                }
                param = V::number(param.as_number().ok_or_else(type_error)? - 1.);
            }
            self.state.heap.set_word(state, 2, V::int(0))?;
        }
        if op == Op::Take && param.as_number() == Some(0.) {
            self.close_iterator_record(record, host)?;
            return Ok(None);
        }
        loop {
            let item = self.iterator_take(record, true, host)?;
            self.roots.truncate(scope);
            let Some(item) = item else { return Ok(None) };
            self.root(item)?;
            match op {
                Op::Drop => return Ok(Some(item)),
                Op::Take => {
                    self.state.heap.set_word(
                        state,
                        2,
                        V::number(param.as_number().ok_or_else(type_error)? - 1.),
                    )?;
                    return Ok(Some(item));
                }
                _ => {
                    let at = self.word(state, K::Array, 3)?;
                    self.state.heap.set_word(
                        state,
                        3,
                        V::number(at.as_number().ok_or_else(type_error)? + 1.),
                    )?;
                    let result = self.iterator_callback(record, param, &[item, at], host)?;
                    if op == Op::Map {
                        return Ok(Some(result));
                    }
                    if self.builtin_truthy(result) {
                        return Ok(Some(item));
                    }
                }
            }
            self.roots.truncate(scope);
        }
    }

    fn iterator_callback(
        &mut self,
        record: V,
        callback: V,
        arguments: &[V],
        host: &mut dyn Host,
    ) -> Run<V> {
        let result = self.callback(callback, V::UNDEFINED, arguments, host);
        self.iterator_abrupt(record, result, host)
    }

    pub(super) fn iterator_abrupt<T>(
        &mut self,
        record: V,
        result: Run<T>,
        host: &mut dyn Host,
    ) -> Run<T> {
        match result {
            Err(error @ Failure::Thrown(_)) => {
                let thrown = self.thrown.take();
                if let Some(thrown) = thrown {
                    self.root(thrown)?;
                }
                self.close_after_rejection(record, host)?;
                self.thrown = thrown;
                Err(error)
            }
            result => result,
        }
    }

    /// ECMA-262 §27.1.3.3. The consuming helpers each take one step per
    /// element, with one final step for completion or one close on exit.
    pub(super) fn iterator_consume(
        &mut self,
        method: Op,
        receiver: V,
        args: &[V],
        host: &mut dyn Host,
    ) -> Run<V> {
        let callback = arg(args, 0);
        let collect = method == Op::IteratorToArray;
        if !receiver.is_object() {
            return Err(type_error());
        }
        if method == Op::Includes {
            return self.iterator_includes(receiver, callback, arg(args, 1), host);
        }
        if method == Op::Join {
            return self.iterator_join(receiver, callback, host);
        }
        if matches!(method, Op::Chunks | Op::Windows) {
            return self.iterator_batches(method, receiver, callback, arg(args, 1), host);
        }
        if !collect && !self.is_callable(callback) {
            return self.iterator_bad_argument(receiver, type_error(), host);
        }
        let record = self.iterator_direct(receiver, host)?;
        self.root(record)?;
        let start = self.roots.len();
        let mut value = args.get(1).copied();
        let mut index = 0u64;
        if method == Op::Reduce {
            if value.is_none() {
                value = self.iterator_take(record, true, host)?;
                index = 1;
            }
            self.root(value.ok_or_else(type_error)?)?;
        }
        loop {
            let scope = self.roots.len();
            let next = self.iterator_take(record, true, host)?;
            self.roots.truncate(scope);
            let Some(item) = next else { break };
            self.root(item)?;
            if collect {
                continue;
            }
            let at = V::number(index as f64);
            let reduced = [value.unwrap_or(V::UNDEFINED), item, at];
            let pair = [item, at];
            let arguments = if method == Op::Reduce {
                reduced.as_slice()
            } else {
                pair.as_slice()
            };
            let result = self.iterator_callback(record, callback, arguments, host)?;
            let truthy = self.builtin_truthy(result);
            if method == Op::Reduce {
                self.roots[start] = result;
                value = Some(result);
            } else if method == Op::Every && !truthy
                || matches!(method, Op::Some | Op::Find) && truthy
            {
                self.close_iterator_record(record, host)?;
                return Ok(if method == Op::Find {
                    item
                } else {
                    V::bool(truthy)
                });
            }
            self.roots.truncate(scope);
            index += 1;
        }
        match method {
            Op::IteratorToArray => {
                self.spend((self.roots.len() - start) as u64)?;
                self.record_roots(K::Array, start, None)
            }
            Op::Reduce => value.ok_or_else(type_error),
            Op::Every | Op::Some => Ok(V::bool(method == Op::Every)),
            _ => Ok(V::UNDEFINED),
        }
    }
}
