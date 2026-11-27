use super::*;
use core_builtin::{arg, range};
use exact_js_builtins_core::{clamp_index, ArrayCopy, CopySource, Operation as Op};
use heap::type_error;
use seam::Key;

impl Realm {
    fn visit_array_index(
        &mut self,
        object: V,
        index: usize,
        has_first: bool,
        host: &mut dyn Host,
    ) -> Run<Option<V>> {
        self.spend(1)?;
        if self.dictionary_array(object) {
            let entries = self.state.heap.bytes(object)?.len() / 16;
            self.spend(entries as u64)?;
        }
        let key = Key::Word(V::number(index as f64));
        use internal_methods::Lookup;
        match self.lookup_until_proxy(object, key)? {
            Lookup::Exotic(proxy) => {
                let key = self.key_value(key)?;
                if has_first && !self.proxy_has(proxy, key, host)? {
                    return Ok(None);
                }
                self.proxy_get(proxy, key, object, host).map(Some)
            }
            Lookup::Namespace(namespace) => self.namespace_get(namespace, key),
            Lookup::Ordinary(Some(value)) if value.handle_id(K::Getter).is_some() => {
                self.read_accessor(value, object, host).map(Some)
            }
            Lookup::Ordinary(value) => Ok(value),
        }
    }

    fn dictionary_array(&self, value: V) -> bool {
        value.handle_id(K::Array).is_some()
            && self
                .state
                .heap
                .get(value)
                .is_ok_and(|entry| entry.elements == ElementKind::Dictionary)
    }

    // HasProperty can skip absent indices on ordinary arrays. A getter or
    // callback can change any layer, so find each candidate on the live chain.
    fn next_array_index(
        &mut self,
        object: V,
        index: i64,
        length: usize,
        step: i64,
        skip_holes: bool,
    ) -> Run<Option<usize>> {
        if !(0..length as i64).contains(&index) {
            return Ok(None);
        }
        if !skip_holes || !self.dictionary_array(object) {
            return Ok(Some(index as usize));
        }
        let scope = self.roots.len();
        let mut candidate = None;
        let mut layer = object;
        while layer != V::NULL {
            self.spend(1)?;
            if !matches!(
                layer.reference(),
                Some((K::Array | K::Object | K::Instance, _))
            ) {
                self.roots.truncate(scope);
                return Ok(Some(index as usize));
            }
            self.root(layer)?;
            for key in self.property_keys(layer, false, false)? {
                let Some(key) = self.element_index(key)?.map(|key| key as i64) else {
                    continue;
                };
                if key < length as i64
                    && (key - index) * step >= 0
                    && candidate.is_none_or(|prev| (key - prev) * step < 0)
                {
                    candidate = Some(key);
                }
            }
            layer = self.resolved_proto(layer)?;
        }
        self.roots.truncate(scope);
        Ok(candidate.map(|index| index as usize))
    }

    pub(super) fn array_search(
        &mut self,
        method: Op,
        receiver: V,
        args: &[V],
        host: &mut dyn Host,
    ) -> Run<V> {
        let object = self.to_object(receiver)?;
        self.root(object)?;
        let length = self.array_like_length(object, host)?;
        let backwards = method == Op::LastIndexOf;
        let includes = method == Op::Includes;
        let absent = if includes { V::bool(false) } else { V::int(-1) };
        if length == 0 {
            return Ok(absent);
        }

        let start = if let Some(&from) = args.get(1) {
            self.to_integer_or_infinity(from, host)?
        } else if backwards {
            length as f64 - 1.
        } else {
            0.
        };
        let start = if start < 0. {
            length as f64 + start
        } else {
            start
        };
        let search = arg(args, 0);
        let mut index = if backwards {
            start.min(length as f64 - 1.) as i64
        } else {
            start.max(0.) as i64
        };
        let step = if backwards { -1 } else { 1 };
        let scope = self.roots.len();
        while let Some(present) = self.next_array_index(object, index, length, step, !includes)? {
            index = present as i64;
            let value = self.visit_array_index(object, present, !includes, host)?;
            self.roots.truncate(scope);
            if let Some(value) = value.or(includes.then_some(V::UNDEFINED)) {
                if self.equal(value, search)?
                    || includes
                        && value.as_number().is_some_and(f64::is_nan)
                        && search.as_number().is_some_and(f64::is_nan)
                {
                    return Ok(if includes {
                        V::bool(true)
                    } else {
                        V::number(index as f64)
                    });
                }
            }
            index += step;
        }
        Ok(absent)
    }

    pub(super) fn array_by_copy(
        &mut self,
        method: Op,
        receiver: V,
        args: &[V],
        host: &mut dyn Host,
    ) -> Run<V> {
        let object = self.to_object(receiver)?;
        self.root(object)?;
        let length = self.array_like_length(object, host)?;
        let replacement = [arg(args, 1)];
        let (copy, items) = match method {
            Op::ToReversed => (ArrayCopy::Reverse, &[][..]),
            Op::With => {
                let index = self.to_integer_or_infinity(arg(args, 0), host)?;
                let index = if index < 0. {
                    length as f64 + index
                } else {
                    index
                };
                if index < 0. || index >= length as f64 {
                    return Err(range());
                }
                (ArrayCopy::Replace(index as usize), replacement.as_slice())
            }
            Op::ToSpliced => {
                let start = self.to_integer_or_infinity(arg(args, 0), host)?;
                let start = clamp_index(start, length);
                let delete = match args.len() {
                    0 => 0,
                    1 => length - start,
                    _ => (self.to_integer_or_infinity(args[1], host)? as usize).min(length - start),
                };
                (
                    ArrayCopy::Splice { start, delete },
                    args.get(2..).unwrap_or_default(),
                )
            }
            _ => unreachable!("array copy operation"),
        };
        let length_out = copy.length(length, items.len()).ok_or_else(type_error)?;
        if length_out as u64 > 9_007_199_254_740_991 {
            return Err(type_error());
        }
        if length_out > u32::MAX as usize {
            return Err(range());
        }
        let start = self.roots.len();
        for index in 0..length_out {
            let value = match copy.source(index, length, items.len()) {
                CopySource::Property(property) => {
                    let scope = self.roots.len();
                    let value = self.visit_array_index(object, property, false, host)?;
                    self.roots.truncate(scope);
                    value.unwrap_or(V::UNDEFINED)
                }
                CopySource::NewItem(item) => items[item],
            };
            self.root(value)?;
        }
        self.spend(length_out as u64)?;
        self.record_roots(K::Array, start, None)
    }

    pub(super) fn array_species(
        &mut self,
        object: V,
        length: usize,
        host: &mut dyn Host,
    ) -> Run<Option<V>> {
        if self.proxy_is_array(object)? {
            let mut constructor = self.get_value(object, Key::Name(b"constructor"), host)?;
            self.root(constructor)?;
            if constructor.is_object() {
                constructor = if self
                    .state
                    .globals
                    .get(4)
                    .is_some_and(|&registry| self.kind_matches(registry, K::Object))
                {
                    let key = self.well_known_symbol(b"species")?;
                    self.get_value(constructor, Key::Word(key), host)?
                } else {
                    V::UNDEFINED
                };
                if constructor == V::NULL {
                    constructor = V::UNDEFINED;
                }
            }
            if constructor != V::UNDEFINED
                && self
                    .builtin_identity(constructor)?
                    .unwrap_or(constructor)
                    .core_operation()
                    != Some((exact_js_builtins_core::Group::Global, Op::NewArray))
            {
                let result =
                    self.construct(constructor, constructor, &[V::number(length as f64)], host)?;
                self.root(result)?;
                return Ok(Some(result));
            }
        }
        if length > u32::MAX as usize {
            return Err(range());
        }
        Ok(None)
    }

    pub(super) fn array_iterate(
        &mut self,
        method: Op,
        receiver: V,
        args: &[V],
        host: &mut dyn Host,
    ) -> Run<V> {
        let object = self.to_object(receiver)?;
        self.root(object)?;
        let length = self.array_like_length(object, host)?;
        let callback = arg(args, 0);
        if !self.is_callable(callback) {
            return Err(type_error());
        }
        let this = arg(args, 1);
        if matches!(method, Op::Reduce | Op::ReduceRight) {
            return self.array_reduce(method, object, length, callback, args.get(1).copied(), host);
        }

        let species = match method {
            Op::Map => self.array_species(object, length, host)?,
            Op::Filter => self.array_species(object, 0, host)?,
            _ => None,
        };
        let backwards = matches!(method, Op::FindLast | Op::FindLastIndex);
        let find = matches!(
            method,
            Op::Find | Op::FindIndex | Op::FindLast | Op::FindLastIndex
        );
        let sparse_result = method == Op::Map && species.is_none() && self.dictionary_array(object);
        let start = self.roots.len();
        if sparse_result {
            self.root(V::number(length as f64))?;
        }
        let mut output_length = 0usize;
        let skip_holes = !find && (method != Op::Map || species.is_some() || sparse_result);
        let (mut cursor, step) = if backwards {
            (length as i64 - 1, -1)
        } else {
            (0, 1)
        };
        while let Some(index) = self.next_array_index(object, cursor, length, step, skip_holes)? {
            cursor = index as i64 + step;
            let scope = self.roots.len();
            let item = self.visit_array_index(object, index, !find, host)?;
            self.roots.truncate(scope);
            let Some(value) = item.or(find.then_some(V::UNDEFINED)) else {
                if method == Op::Map && species.is_none() && !sparse_result {
                    self.root(V::HOLE)?;
                }
                continue;
            };
            self.root(value)?;
            let index = V::number(index as f64);
            let answer = self.callback(callback, this, &[value, index, object], host)?;
            let truthy = self.builtin_truthy(answer);
            let result = match method {
                Op::Map => Some((index, answer)),
                Op::Filter if truthy => Some((V::number(output_length as f64), value)),
                Op::Find | Op::FindLast if truthy => return Ok(value),
                Op::FindIndex | Op::FindLastIndex if truthy => return Ok(index),
                Op::Some if truthy => return Ok(V::bool(true)),
                Op::Every if !truthy => return Ok(V::bool(false)),
                _ => None,
            };
            self.roots.truncate(scope);
            if let Some((index, value)) = result {
                if sparse_result {
                    self.root(index)?;
                }
                self.root(value)?;
                if let Some(target) = species {
                    let key = self.to_property_key(index, host)?;
                    self.define_class_data(target, key, value, 7, host)?;
                    self.roots.truncate(scope);
                }
                output_length += 1;
            }
        }
        match method {
            Op::Map | Op::Filter => match species {
                Some(result) => Ok(result),
                None => {
                    self.spend((self.roots.len() - start) as u64)?;
                    let result = self.record_roots(K::Array, start, None)?;
                    if sparse_result {
                        self.state.heap.entry_mut(result)?.elements = ElementKind::Dictionary;
                    }
                    Ok(result)
                }
            },
            Op::Some | Op::Every => Ok(V::bool(method == Op::Every)),
            Op::FindIndex | Op::FindLastIndex => Ok(V::int(-1)),
            _ => Ok(V::UNDEFINED),
        }
    }

    fn array_reduce(
        &mut self,
        method: Op,
        object: V,
        length: usize,
        callback: V,
        mut accumulator: Option<V>,
        host: &mut dyn Host,
    ) -> Run<V> {
        let scope = self.roots.len();
        if let Some(value) = accumulator {
            self.root(value)?;
        }
        let (mut cursor, step) = if method == Op::ReduceRight {
            (length as i64 - 1, -1)
        } else {
            (0, 1)
        };
        while let Some(index) = self.next_array_index(object, cursor, length, step, true)? {
            cursor = index as i64 + step;
            let item = self.visit_array_index(object, index, true, host)?;
            self.roots
                .truncate(scope + usize::from(accumulator.is_some()));
            if let Some(value) = item {
                let next = if let Some(previous) = accumulator {
                    self.callback(
                        callback,
                        V::UNDEFINED,
                        &[previous, value, V::number(index as f64), object],
                        host,
                    )?
                } else {
                    value
                };
                self.roots.truncate(scope);
                self.root(next)?;
                accumulator = Some(next);
            }
        }
        accumulator.ok_or_else(type_error)
    }
}
