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
    pub(crate) fn of(v: V) -> Self {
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
impl Heap {
    pub(super) fn packed_array_element(&self, array: V, index: usize) -> Option<V> {
        let entry = self.entry_for(array.handle_id(K::Array)?, K::Array)?;
        if entry.elements == ElementKind::Dictionary {
            return None;
        }
        let word = self
            .entry_bytes(entry)
            .ok()?
            .as_chunks::<8>()
            .0
            .get(index)?;
        let value = V::word(u64::from_le_bytes(*word));
        (value != V::HOLE).then_some(value)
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
            .filter(|&(_, id)| self.state.heap.has_side(id, heap::SIDE_ATTR))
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
                    .element_index(key)?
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
    /// Fast dense array push (`ArrayPush`): handles dense `K::Array` without
    /// attributes in 1-2 lookups. Returns `Ok(Some(allocated))` when handled.
    pub(crate) fn push_dense(&mut self, a: V, value: V) -> Run<Option<bool>> {
        if self.fuel_version() < 4 {
            return Ok(None);
        }
        let Some(id) = a.handle_id(K::Array) else {
            return Ok(None);
        };
        let Some(entry) = self.state.heap.entry_for(id, K::Array) else {
            return Ok(None);
        };
        if entry.side_tables & heap::SIDE_ATTR != 0 || entry.elements == ElementKind::Dictionary {
            return Ok(None);
        }
        let (old_bytes, cap) = match &entry.loc {
            heap::Location::Small { page, len, .. } => {
                let p = self.state.heap.pages[*page as usize]
                    .as_ref()
                    .ok_or_else(type_error)?;
                (*len as usize, heap::CLASSES[p.class as usize])
            }
            heap::Location::Spare(bytes) => {
                let used = u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize;
                (used, bytes.len() - heap::SPARE_HEADER)
            }
            heap::Location::Large(bytes) => (bytes.len(), bytes.len()),
            heap::Location::PlanText(_) => return Ok(None),
        };
        if old_bytes / 8 >= u32::MAX as usize {
            return Ok(None);
        }
        if old_bytes + 8 <= cap {
            self.pay_work(1)?;
            self.state.heap.extend_words(a, 0, &[value])?;
            let new = ElementKind::of(value);
            let entry = self.state.heap.entry_mut(a)?;
            entry.elements = entry.elements.max(new);
            return Ok(Some(false));
        }
        self.append_words(a, 0, &[value])?;
        let new = ElementKind::of(value);
        let entry = self.state.heap.entry_mut(a)?;
        entry.elements = entry.elements.max(new);
        Ok(Some(true))
    }

    /// Schedule 11 V2: allocates an array literal from a verified `ArrayTemplate`
    /// in a single heap allocation.
    pub(crate) fn alloc_template_array(
        &mut self,
        tpl: &verify::ArrayTemplate,
        base: usize,
    ) -> Run<V> {
        let n = tpl.items.len();
        self.pay_work(n)?;
        let (arr, kind) = if let Some((ref vals, kind)) = tpl.const_vals {
            (self.record(K::Array, vals, None)?, kind)
        } else if n <= 32 {
            let mut buf = [V::UNDEFINED; 32];
            let mut kind = ElementKind::PackedInt;
            for (dst, &item) in buf[..n].iter_mut().zip(&tpl.items) {
                let v = match item {
                    verify::ArrayItem::Const(v) => v,
                    verify::ArrayItem::Reg(r) => self.regs[base + r as usize],
                };
                kind = kind.max(ElementKind::of(v));
                *dst = v;
            }
            (self.record(K::Array, &buf[..n], None)?, kind)
        } else {
            let mut buf = Vec::with_capacity(n);
            let mut kind = ElementKind::PackedInt;
            for &item in &tpl.items {
                let v = match item {
                    verify::ArrayItem::Const(v) => v,
                    verify::ArrayItem::Reg(r) => self.regs[base + r as usize],
                };
                kind = kind.max(ElementKind::of(v));
                buf.push(v);
            }
            (self.record(K::Array, &buf, None)?, kind)
        };
        self.state.heap.entry_mut(arr)?.elements = kind;
        Ok(arr)
    }

    /// Schedule 11 V2: appends `first` plus a verified constant tail to dense
    /// array `a` without per-element growth reallocations.
    pub(crate) fn push_array_tail(
        &mut self,
        a: V,
        first: V,
        tail: &verify::ArrayPushTail,
    ) -> Run<bool> {
        if self.fuel_version() < 4 {
            return Ok(false);
        }
        let Some(id) = a.handle_id(K::Array) else {
            return Ok(false);
        };
        let old_len = match self.state.heap.entry_for(id, K::Array) {
            Some(entry)
                if entry.side_tables & heap::SIDE_ATTR == 0
                    && entry.elements != ElementKind::Dictionary =>
            {
                self.state.heap.entry_bytes(entry)?.len() / 8
            }
            _ => return Ok(false),
        };
        let total = 1 + tail.items.len();
        if old_len.saturating_add(total) > u32::MAX as usize {
            return Ok(false);
        }
        if total <= 32 {
            let mut buf = [V::UNDEFINED; 32];
            buf[0] = first;
            buf[1..total].copy_from_slice(&tail.items);
            self.append_words(a, 0, &buf[..total])?;
        } else {
            self.push(a, first)?;
            self.append_words(a, 0, &tail.items)?;
        }
        let new = ElementKind::of(first).max(tail.elem_kind);
        let entry = self.state.heap.entry_mut(a)?;
        entry.elements = entry.elements.max(new);
        Ok(true)
    }

    pub(super) fn array_set(&mut self, a: V, i: usize, value: V) -> Run<()> {
        let old = self.array_length(a)?;
        let row = a
            .reference()
            .filter(|&(_, id)| self.state.heap.has_side(id, heap::SIDE_ATTR))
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
        } else if self.fuel_version() < 4 {
            let bytes = len.checked_mul(8).ok_or_else(oom)?;
            self.ensure(|r| r.state.heap.additional(bytes, false, Some(a)))?;
            self.spend(len as u64)?;
            let mut words = self.state.heap.words(a)?.collect::<Vec<_>>();
            words.resize(i, V::HOLE);
            words.push(value);
            self.record(K::Array, &words, Some(a))?;
        } else {
            self.append_words(a, i - old, &[value])?;
            let new = if i > old {
                ElementKind::Holey
            } else {
                ElementKind::of(value)
            };
            self.state.heap.entry_mut(a)?.elements = kind.max(new);
        }
        Ok(())
    }
    pub(super) fn sorted(&mut self, words: &mut [V], cmp: V, host: &mut dyn Host) -> Run<()> {
        self.merge_sort(words, |realm, a, b| {
            let rank = |v| match v {
                V::HOLE => 2,
                V::UNDEFINED => 1,
                _ => 0,
            };
            if rank(a) != 0 || rank(b) != 0 {
                Ok(rank(a) <= rank(b))
            } else if cmp == V::UNDEFINED {
                let a = realm.to_string(a, host)?;
                let a = realm.units_of(a)?;
                let b = realm.to_string(b, host)?;
                let b = realm.units_of(b)?;
                Ok(a <= b)
            } else {
                realm.sort_callback(cmp, a, b, host)
            }
        })
    }

    pub(super) fn sort_callback(&mut self, cmp: V, a: V, b: V, host: &mut dyn Host) -> Run<bool> {
        let value = self.callback(cmp, V::UNDEFINED, &[a, b], host)?;
        let number = self.to_number(value, host)?;
        Ok(number.is_nan() || number <= 0.)
    }

    pub(super) fn merge_sort(
        &mut self,
        words: &mut [V],
        left_first: impl FnMut(&mut Self, V, V) -> Run<bool>,
    ) -> Run<()> {
        let bytes = words.len().checked_mul(8).ok_or_else(oom)?;
        self.scratch_scope(bytes, |realm| realm.merge_passes(words, left_first))
    }

    /// The passes of `merge_sort`, whose second buffer the caller charges.
    fn merge_passes(
        &mut self,
        words: &mut [V],
        mut left_first: impl FnMut(&mut Self, V, V) -> Run<bool>,
    ) -> Run<()> {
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
                        left_first(self, a, b)?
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
    /// Array.prototype.join (ECMA-262 §23.1.3.18): every index is read with Get
    /// and converted with ToString; undefined and null join as "". A receiver
    /// already being joined, reached again through its elements, joins as "".
    pub(super) fn join(
        &mut self,
        object: V,
        length: u64,
        separator: V,
        host: &mut dyn Host,
    ) -> Run<V> {
        let sep = if separator == V::UNDEFINED {
            vec![44]
        } else {
            let text = self.to_string(separator, host)?;
            self.root(text)?;
            self.units_of(text)?
        };
        if self.joining.contains(&object.bits()) {
            return self.text(b"");
        }
        self.reserve(8)?;
        self.joining.push(object.bits());
        let joined = self.join_elements(object, length, &sep, host);
        self.joining.pop();
        joined
    }
    fn join_elements(
        &mut self,
        object: V,
        length: u64,
        sep: &[u16],
        host: &mut dyn Host,
    ) -> Run<V> {
        let array = self.kind_matches(object, K::Array);
        let mut units = Vec::new();
        for i in 0..length {
            self.spend(1)?;
            let start = self.roots.len();
            if i != 0 {
                self.extend_units(&mut units, sep)?;
            }
            let stored = if array && i < self.array_length(object)? as u64 {
                self.element(object, i as usize)?
            } else {
                None
            };
            let value = match stored {
                Some(value) => value,
                None => self.get_value(object, seam::Key::Word(V::number(i as f64)), host)?,
            };
            if !matches!(value, V::UNDEFINED | V::NULL) {
                self.root(value)?;
                let text = self.to_string(value, host)?;
                self.root(text)?;
                let text = self.units_of(text)?;
                self.extend_units(&mut units, &text)?;
            }
            self.roots.truncate(start);
        }
        self.from_units(&units)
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
            return self.proxy_is_array(x).map(V::bool);
        }
        if name == Op::Of {
            return self.array_of(a, args, host);
        }
        if name == Op::FlatMap {
            return self.array_flat_map(a, args, host);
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
        if let Some(mode) = array_iterator_mode(name) {
            if matches!(a, V::NULL | V::UNDEFINED) {
                return Err(type_error());
            }
            let a = self.to_object(a)?;
            return self.record(K::Iterator, &[a, V::int(mode), V::int(0)], None);
        }
        if name == Op::Join {
            let a = self.to_object(a)?;
            self.root(a)?;
            let length = self.array_like_length(a, host)?;
            return self.join(a, length, x, host);
        }
        if name == Op::ArraySpecies {
            return Ok(a);
        }
        if name == Op::At {
            let object = self.to_object(a)?;
            self.root(object)?;
            let length = self.array_like_length_number(object, host)?;
            let relative = self.to_integer_or_infinity(x, host)?;
            let index = if relative < 0. {
                length + relative
            } else {
                relative
            };
            return if (0. ..length).contains(&index) {
                self.get_value(object, seam::Key::Word(V::number(index)), host)
            } else {
                Ok(V::UNDEFINED)
            };
        }
        if matches!(name, Op::IndexOf | Op::LastIndexOf | Op::Includes) {
            return self.array_search(name, a, args, host);
        }
        if matches!(name, Op::ToSpliced | Op::ToReversed | Op::With) {
            return self.array_by_copy(name, a, args, host);
        }
        if matches!(
            name,
            Op::Map
                | Op::Filter
                | Op::Reduce
                | Op::ReduceRight
                | Op::ForEach
                | Op::Find
                | Op::FindIndex
                | Op::FindLast
                | Op::FindLastIndex
                | Op::Some
                | Op::Every
        ) {
            return self.array_iterate(name, a, args, host);
        }
        if matches!(
            name,
            Op::CopyWithin | Op::Fill | Op::Slice | Op::Splice | Op::ToSorted
        ) {
            return self.array_mutation(name, a, args, host);
        }
        if name == Op::ToLocaleString {
            return self.array_locale_string(a, args, None, host);
        }
        let generic = match name {
            Op::Push => !self.kind_matches(a, K::Array),
            Op::Pop | Op::Shift | Op::Unshift | Op::Reverse | Op::Sort | Op::Flat => {
                !self.dense_array(a)?
            }
            Op::Concat => {
                let mut generic = !self.dense_array(a)?;
                for &v in args {
                    generic = generic || v.is_object() && !self.dense_array(v)?;
                }
                generic
            }
            _ => false,
        };
        if generic {
            return self.generic_array_method(name, a, args, host);
        }
        self.array_length(a)?;
        if name == Op::Push {
            for &v in args {
                self.push(a, v)?
            }
            return Ok(V::number(self.array_length(a)? as f64));
        }
        if matches!(
            name,
            Op::Sort | Op::Pop | Op::Shift | Op::Unshift | Op::Reverse
        ) {
            self.writable(a, None)?
        }
        let mut vals = self.materialize(a)?;
        let ret = match name {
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
            Op::Flat => {
                let depth = if x == V::UNDEFINED {
                    1
                } else {
                    self.to_integer_or_infinity(x, host)?.max(0.) as usize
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

/// An array iterator's word 1: what each step yields (ECMA-262 §23.1.5.1).
pub(crate) const ITER_VALUES: i32 = 3;
pub(super) const ITER_KEYS: i32 = 4;
pub(super) const ITER_ENTRIES: i32 = 5;
/// A string iterator's word 1; word 2 is the next code unit.
pub(super) const ITER_STRING: i32 = 6;

pub(super) fn array_iterator_mode(name: Op) -> Option<i32> {
    match name {
        Op::Values => Some(ITER_VALUES),
        Op::Keys => Some(ITER_KEYS),
        Op::Entries => Some(ITER_ENTRIES),
        _ => None,
    }
}
