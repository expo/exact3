use super::*;
use core_builtin::{arg, range};
use exact_js_builtins_core::Operation as Op;
use heap::type_error;
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum ElementKind {
    #[default]
    PackedInt,
    PackedDouble,
    PackedValue,
    Holey,
    Dictionary,
}
impl ElementKind {
    pub(super) fn of(v: V) -> Self {
        if v == V::HOLE {
            Self::Holey
        } else if v
            .as_number()
            .is_some_and(|n| n.to_bits() == (n as i32 as f64).to_bits())
        {
            Self::PackedInt
        } else if v.as_number().is_some() {
            Self::PackedDouble
        } else {
            Self::PackedValue
        }
    }
}
impl Realm {
    pub(super) fn element(&self, a: V, i: usize) -> Run<Option<V>> {
        let entry = self.state.heap.get(a)?;
        if entry.kind != K::Array {
            return Err(type_error());
        }
        let bytes = self.state.heap.entry_bytes(entry)?;
        let value = |word: &[u8; 8]| V::word(u64::from_le_bytes(*word));
        if entry.elements == ElementKind::Dictionary {
            let mut words = bytes.as_chunks::<8>().0.iter().map(value).skip(1);
            while let Some(key) = words.next() {
                let value = words.next();
                if key.as_number() == Some(i as f64) {
                    return Ok(value);
                }
            }
            Ok(None)
        } else {
            let word = bytes.as_chunks::<8>().0.get(i).map(value);
            Ok(word.filter(|&v| v != V::HOLE))
        }
    }
    pub(super) fn materialize(&mut self, a: V) -> Run<Vec<V>> {
        let len = self.array_length(a)?;
        self.reserve(len.checked_mul(8).ok_or_else(oom)?)?;
        self.spend(len as u64)?;
        if self.state.heap.get(a)?.elements != ElementKind::Dictionary {
            return Ok(self.state.heap.words(a)?.collect());
        }
        let mut out = vec![V::HOLE; len];
        let mut words = self.state.heap.words(a)?.skip(1);
        while let Some(i) = words.next() {
            out[Self::index(i).ok_or_else(type_error)?] = words.next().ok_or_else(type_error)?
        }
        Ok(out)
    }
    pub(super) fn array_length_writable(&self, a: V) -> bool {
        a.reference()
            .and_then(|(_, id)| self.state.attributes.get(&id))
            .is_none_or(|row| !row.length_read_only)
    }
    pub(super) fn resize_array(&mut self, a: V, len: usize) -> Run<()> {
        let old = self.array_length(a)?;
        if !self.array_length_writable(a)
            || len < old && self.flags(a, None, 7) & descriptors::CONFIGURE == 0
        {
            return Err(type_error());
        }
        if len > old {
            return self.array_set(a, len - 1, V::HOLE);
        }
        if len == old {
            return Ok(());
        }
        let own = self.own_object(a)?;
        let mut removals = Vec::new();
        if own != a {
            for (i, key) in self.keys_in_order(own)?.into_iter().enumerate() {
                self.spend(1)?;
                if self
                    .element_index(key)
                    .is_some_and(|i| i >= len && i < u32::MAX as usize)
                {
                    let slot = 2 * i + 2;
                    if self.flags(own, Some(slot), 7) & descriptors::CONFIGURE == 0 {
                        return Err(type_error());
                    }
                    removals.push(slot);
                }
            }
        }
        if self.state.heap.get(a)?.elements == ElementKind::Dictionary {
            let mut words = vec![V::number(len as f64)];
            let mut rows = self.state.heap.words(a)?.skip(1);
            while let Some(i) = rows.next() {
                let v = rows.next().ok_or_else(type_error)?;
                if Self::index(i).is_some_and(|i| i < len) {
                    words.extend([i, v])
                }
            }
            drop(rows);
            self.record(K::Array, &words, Some(a))?;
            self.state.heap.entry_mut(a)?.elements = ElementKind::Dictionary;
        } else {
            let vals = self.state.heap.words(a)?.take(len).collect::<Vec<_>>();
            self.record(K::Array, &vals, Some(a))?;
        }
        for slot in removals.into_iter().rev() {
            self.delete_slot(own, slot)?;
        }
        Ok(())
    }
    pub(super) fn array_set(&mut self, a: V, i: usize, value: V) -> Run<()> {
        let old = self.array_length(a)?;
        let row = a
            .reference()
            .and_then(|(_, id)| self.state.attributes.get(&id));
        if let Some(row) = row {
            if i >= old && row.length_read_only {
                return Err(type_error());
            }
            if !(value == V::HOLE && self.element(a, i)?.is_none()) {
                self.writable(a, self.element(a, i)?.is_some().then_some(usize::MAX))?;
            }
        }
        let len = i
            .checked_add(1)
            .filter(|&n| n <= u32::MAX as usize)
            .ok_or_else(range)?
            .max(old);
        let kind = self.state.heap.get(a)?.elements;
        if kind == ElementKind::Dictionary || i.saturating_sub(old) > 1024 {
            let mut words = if kind == ElementKind::Dictionary {
                self.state.heap.words(a)?.collect::<Vec<_>>()
            } else {
                let mut words = vec![V::UNDEFINED];
                for (i, v) in self.state.heap.words(a)?.enumerate() {
                    if v != V::HOLE {
                        words.extend([V::number(i as f64), v]);
                    }
                }
                words
            };
            words[0] = V::number(len as f64);
            let existing = words[1..]
                .chunks_exact(2)
                .position(|p| p[0].as_number() == Some(i as f64))
                .map(|n| 2 * n + 1);
            match existing {
                Some(at) if value == V::HOLE => {
                    words.drain(at..at + 2);
                }
                Some(at) => words[at + 1] = value,
                None if value != V::HOLE => words.extend([V::number(i as f64), value]),
                _ => {}
            }
            self.spend(words.len() as u64)?;
            self.record(K::Array, &words, Some(a))?;
            self.state.heap.entry_mut(a)?.elements = ElementKind::Dictionary;
        } else if i < old {
            self.state.heap.set_word(a, i, value)?;
            self.state.heap.entry_mut(a)?.elements = kind.max(ElementKind::of(value));
        } else {
            let bytes = len.checked_mul(8).ok_or_else(oom)?;
            self.ensure(|r| r.state.heap.additional(bytes, false, Some(a)))?;
            self.spend(len as u64)?;
            let mut words = self.state.heap.words(a)?.collect::<Vec<_>>();
            words.resize(i, V::HOLE);
            words.push(value);
            self.record(K::Array, &words, Some(a))?;
        }
        Ok(())
    }
    fn rel(&self, args: &[V], i: usize, len: usize, default: usize) -> usize {
        let v = arg(args, i);
        if v == V::UNDEFINED {
            return default;
        }
        let n = self.numeric(v).trunc();
        if n < 0. {
            (len as f64 + n).max(0.) as usize
        } else {
            (n as usize).min(len)
        }
    }
    fn sorted(&mut self, words: &mut [V], cmp: V, host: &mut dyn Host) -> Run<()> {
        let mut tmp = words.to_vec();
        let mut width = 1;
        while width < words.len() {
            for (src, dst) in words.chunks(width * 2).zip(tmp.chunks_mut(width * 2)) {
                let (left, right) = src.split_at(width.min(src.len()));
                let (mut i, mut j) = (0, 0);
                for out in dst {
                    self.spend(1)?;
                    let take_left = if j == right.len() {
                        true
                    } else if i == left.len() {
                        false
                    } else {
                        self.spend(1)?;
                        let (a, b) = (left[i], right[j]);
                        let rank = |v| {
                            if v == V::HOLE {
                                2
                            } else if v == V::UNDEFINED {
                                1
                            } else {
                                0
                            }
                        };
                        if rank(a) != 0 || rank(b) != 0 {
                            rank(a) <= rank(b)
                        } else if cmp == V::UNDEFINED {
                            let a = self.units_of(a)?;
                            let b = self.units_of(b)?;
                            a <= b
                        } else {
                            let v = self.callback(cmp, V::UNDEFINED, &[a, b], host)?;
                            let n = self.numeric(v);
                            n.is_nan() || n <= 0.
                        }
                    };
                    *out = if take_left {
                        let v = left[i];
                        i += 1;
                        v
                    } else {
                        let v = right[j];
                        j += 1;
                        v
                    };
                }
            }
            self.spend(words.len() as u64)?;
            words.copy_from_slice(&tmp);
            width *= 2
        }
        Ok(())
    }
    pub(super) fn join_array(&mut self, arr: V, sep: &[u16]) -> Run<V> {
        let mut stack = vec![(arr, 0, self.array_length(arr)?)];
        let mut active = std::collections::BTreeSet::from([arr.bits()]);
        let mut units = Vec::new();
        while let Some((a, i, len)) = stack.pop() {
            if i == len {
                active.remove(&a.bits());
                continue;
            }
            self.spend(1)?;
            if i > 0 {
                self.extend_units(&mut units, if stack.is_empty() { sep } else { &[44] })?;
            }
            stack.push((a, i + 1, len));
            if let Some(v) = self.element(a, i)? {
                if self.kind_matches(v, K::Array) {
                    if active.insert(v.bits()) {
                        self.reserve(stack.len().checked_mul(64).ok_or_else(oom)?)?;
                        stack.push((v, 0, self.array_length(v)?));
                    }
                } else if v != V::NULL && v != V::UNDEFINED {
                    let base = self.roots.len();
                    let s = self.units_of(v)?;
                    self.extend_units(&mut units, &s)?;
                    self.roots.truncate(base);
                }
            }
        }
        self.text(&string::encode(units.into_iter()))
    }
    fn join_array_like(&mut self, object: V, sep: &[u16], host: &mut dyn Host) -> Run<V> {
        let length = self.array_like_length(object, host)?;
        let mut units = Vec::new();
        for i in 0..length {
            self.spend(1)?;
            let start = self.roots.len();
            if i != 0 {
                self.extend_units(&mut units, sep)?;
            }
            let value = self.get_value(object, seam::Key::Word(V::number(i as f64)), host)?;
            self.root(value)?;
            if !matches!(value, V::UNDEFINED | V::NULL) {
                let text = self.units_of(value)?;
                self.extend_units(&mut units, &text)?;
            }
            self.roots.truncate(start);
        }
        self.text(&string::encode(units.into_iter()))
    }
    pub(super) fn array_method(
        &mut self,
        name: Op,
        a: V,
        args: &[V],
        host: &mut dyn Host,
    ) -> Run<V> {
        let x = arg(args, 0);
        if name == Op::IsArray {
            return Ok(V::bool(self.kind_matches(x, K::Array)));
        }
        if name == Op::From {
            let map = arg(args, 1);
            if map != V::UNDEFINED && !self.is_callable(map) {
                return Err(type_error());
            }
            let mut iter = self.iterator(x, true, host)?;
            let mut vals = Vec::new();
            while let Some(v) = self.next_value(&mut iter, host)? {
                self.root(v)?;
                let value = if map == V::UNDEFINED {
                    v
                } else {
                    self.callback(map, arg(args, 2), &[v, V::number(vals.len() as f64)], host)?
                };
                self.root(value)?;
                vals.push(value)
            }
            return self.record(K::Array, &vals, None);
        }
        if name == Op::ToString {
            let join = self.get_value(a, seam::Key::Name(b"join"), host)?;
            if self.is_callable(join) {
                return self.callback(join, a, &[], host);
            }
            return self.object_string(a, host);
        }
        if name == Op::Values {
            if matches!(a, V::NULL | V::UNDEFINED) {
                return Err(type_error());
            }
            return self.record(K::Iterator, &[a, V::int(3), V::int(0)], None);
        }
        if name == Op::Join {
            let sep = if x == V::UNDEFINED {
                vec![44]
            } else {
                self.units_of(x)?
            };
            return if self.kind_matches(a, K::Array) {
                self.join_array(a, &sep)
            } else {
                self.join_array_like(a, &sep, host)
            };
        }
        let len = self.array_length(a)?;
        if name == Op::Push {
            for &v in args {
                self.push(a, v)?
            }
            return Ok(V::number(self.array_length(a)? as f64));
        }
        if matches!(
            name,
            Op::Map
                | Op::Filter
                | Op::Reduce
                | Op::ForEach
                | Op::Find
                | Op::FindIndex
                | Op::Some
                | Op::Every
        ) {
            if !self.is_callable(x) {
                return Err(type_error());
            }
            let mut out = Vec::new();
            if matches!(name, Op::Map | Op::Filter) {
                self.reserve(len.checked_mul(8).ok_or_else(oom)?)?
            }
            let mut acc = args.get(1).copied();
            for i in 0..len {
                self.spend(1)?;
                let elem = self.element(a, i)?;
                if elem.is_none() && !matches!(name, Op::Find | Op::FindIndex) {
                    if name == Op::Map {
                        out.push(V::HOLE)
                    }
                    continue;
                }
                let v = elem.unwrap_or(V::UNDEFINED);
                let idx = V::number(i as f64);
                if name == Op::Reduce {
                    let next = if let Some(prev) = acc {
                        self.callback(x, V::UNDEFINED, &[prev, v, idx, a], host)?
                    } else {
                        v
                    };
                    self.root(next)?;
                    acc = Some(next);
                    continue;
                }
                let result = self.callback(x, arg(args, 1), &[v, idx, a], host)?;
                let ok = self.builtin_truthy(result);
                match name {
                    Op::Map => {
                        self.root(result)?;
                        out.push(result)
                    }
                    Op::Filter if ok => {
                        self.root(v)?;
                        out.push(v)
                    }
                    Op::Find if ok => return Ok(v),
                    Op::FindIndex if ok => return Ok(idx),
                    Op::Some if ok => return Ok(V::bool(true)),
                    Op::Every if !ok => return Ok(V::bool(false)),
                    _ => {}
                }
            }
            return match name {
                Op::Reduce => acc.ok_or_else(type_error),
                Op::Map | Op::Filter => self.record(K::Array, &out, None),
                Op::Some | Op::Every => Ok(V::bool(name == Op::Every)),
                Op::FindIndex => Ok(V::int(-1)),
                _ => Ok(V::UNDEFINED),
            };
        }
        if matches!(
            name,
            Op::Sort | Op::Pop | Op::Shift | Op::Unshift | Op::Splice | Op::Reverse
        ) {
            self.writable(a, None)?
        }
        let mut vals = self.materialize(a)?;
        let ret = match name {
            Op::Slice => {
                let start = self.rel(args, 0, len, 0);
                let end = self.rel(args, 1, len, len).max(start);
                return self.record(K::Array, &vals[start..end], None);
            }
            Op::Splice => {
                let start = self.rel(args, 0, len, 0);
                let n = match args.len() {
                    0 => 0,
                    1 => len - start,
                    _ => (self.numeric(args[1]) as usize).min(len - start),
                };
                let removed = self.record(K::Array, &vals[start..start + n], None)?;
                self.root(removed)?;
                vals.splice(
                    start..start + n,
                    args.get(2..).unwrap_or_default().iter().copied(),
                );
                removed
            }
            Op::Shift | Op::Pop => {
                if vals.is_empty() {
                    V::UNDEFINED
                } else if name == Op::Shift {
                    vals.remove(0)
                } else {
                    vals.pop().unwrap()
                }
            }
            Op::Unshift => {
                vals.splice(0..0, args.iter().copied());
                V::number(vals.len() as f64)
            }
            Op::Reverse => {
                vals.reverse();
                a
            }
            Op::Sort => {
                if x != V::UNDEFINED && !self.is_callable(x) {
                    return Err(type_error());
                }
                for &v in &vals {
                    self.root(v)?
                }
                self.sorted(&mut vals, x, host)?;
                a
            }
            Op::Concat => {
                for &v in args {
                    if self.kind_matches(v, K::Array) {
                        vals.extend(self.materialize(v)?)
                    } else {
                        vals.push(v)
                    }
                }
                return self.record(K::Array, &vals, None);
            }
            Op::IndexOf | Op::Includes => {
                let start = self.rel(args, 1, len, 0);
                let found = vals.iter().enumerate().skip(start).find(|(_, v)| {
                    self.equal(**v, x)
                        || (name == Op::Includes
                            && ((**v == V::HOLE && x == V::UNDEFINED)
                                || (v.as_number().is_some_and(f64::is_nan)
                                    && x.as_number().is_some_and(f64::is_nan))))
                });
                return Ok(if name == Op::Includes {
                    V::bool(found.is_some())
                } else {
                    V::number(found.map_or(-1., |(i, _)| i as f64))
                });
            }
            Op::Flat => {
                let depth = if x == V::UNDEFINED {
                    1
                } else {
                    self.numeric(x) as usize
                };
                let mut stack = vec![(a, 0, depth)];
                let mut out = Vec::new();
                while let Some((arr, i, d)) = stack.pop() {
                    if i >= self.array_length(arr)? {
                        continue;
                    }
                    self.spend(1)?;
                    stack.push((arr, i + 1, d));
                    if let Some(v) = self.element(arr, i)? {
                        if d > 0 && self.kind_matches(v, K::Array) {
                            self.reserve(stack.len() * 24)?;
                            stack.push((v, 0, d - 1))
                        } else {
                            self.reserve(out.len() * 8 + 8)?;
                            out.push(v)
                        }
                    }
                }
                return self.record(K::Array, &out, None);
            }
            _ => return Err(type_error()),
        };
        self.record(K::Array, &vals, Some(a))?;
        Ok(if ret == V::HOLE { V::UNDEFINED } else { ret })
    }
}
