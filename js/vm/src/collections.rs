//! Open-addressed buckets contain row offsets. Iterators use insertion indices
//! so rebuilding the table can drop deleted rows and move the live ones.
use super::*;
use array_generic::MAX_SAFE;
use core_builtin::arg;
use exact_js_builtins_core::Operation as Op;
use heap::type_error;

const HEADER: usize = 4;
/// Insertion indices and iterator cursors are safe integers, so a lifetime
/// of insertions into a table that stays small never exhausts them.
const END: u64 = MAX_SAFE;

/// A non-negative safe integer: an insertion index or a cursor.
pub(super) fn position(v: V) -> Option<u64> {
    let n = v.as_number()?;
    (n >= 0. && n <= MAX_SAFE as f64 && n.fract() == 0.).then_some(n as u64)
}

#[derive(Clone, Copy)]
pub(super) struct Layout {
    pub cap: usize,
    pub rows: usize,
    pub next: u64,
    pub historical: bool,
}
impl Layout {
    pub fn read(words: &[[u8; 8]]) -> Option<Self> {
        let word = |i| words.get(i).map(decode_word);
        let size = word(1)?.as_number()?;
        let cap = Realm::index(V::number(size.abs()))?;
        if cap < 4 || !cap.is_power_of_two() {
            return None;
        }
        if size > 0. {
            let count = words.len().checked_sub(2 + cap)?;
            let rows = count / 2;
            return (count.is_multiple_of(2) && rows <= cap / 2).then_some(Self {
                cap,
                rows,
                next: rows as u64,
                historical: true,
            });
        }
        let rows = Realm::index(word(2)?)?;
        let next = position(word(3)?)?;
        (words.len() == Self::length(cap)? && rows <= cap / 2 && rows as u64 <= next).then_some(
            Self {
                cap,
                rows,
                next,
                historical: false,
            },
        )
    }
    fn length(cap: usize) -> Option<usize> {
        (cap / 2)
            .checked_mul(3)?
            .checked_add(cap)?
            .checked_add(HEADER)
    }
    pub fn bucket_base(self) -> usize {
        if self.historical {
            2
        } else {
            HEADER
        }
    }
    pub fn key(self, row: usize) -> usize {
        self.bucket_base()
            + self.cap
            + if self.historical {
                2 * row
            } else {
                3 * row + 1
            }
    }
    pub fn valid(self, words: &[[u8; 8]]) -> bool {
        let occupied = (0..self.rows)
            .filter(|&row| decode_word(&words[self.key(row)]) != V::HOLE)
            .count();
        if Realm::index(decode_word(&words[0])) != Some(occupied) {
            return false;
        }
        let base = self.bucket_base();
        if !words[base..base + self.cap]
            .iter()
            .map(decode_word)
            .all(|v| v == V::UNDEFINED || Realm::index(v).is_some_and(|i| i < self.rows))
        {
            return false;
        }
        if self.historical {
            return true;
        }
        let mut next = 0;
        for row in 0..self.rows {
            let Some(seq) = self.insertion_index(row, words) else {
                return false;
            };
            if seq < next || seq >= self.next {
                return false;
            }
            next = seq + 1;
        }
        words[self.key(self.rows) - 1..]
            .iter()
            .map(decode_word)
            .all(|v| v == V::UNDEFINED)
    }
    /// Every live row is reached by its key's probe sequence before an
    /// empty bucket, no bucket names a row twice, and no earlier row on that
    /// sequence holds an equal key, so `has`, `get` and iteration agree.
    /// `bytes` answers the contents of a string or BigInt key.
    pub fn reachable<'a>(self, words: &[[u8; 8]], bytes: impl Fn(V) -> Option<&'a [u8]>) -> bool {
        let base = self.bucket_base();
        let mut named = vec![false; self.rows];
        for word in &words[base..base + self.cap] {
            if let Some(row) = Realm::index(decode_word(word)) {
                match named.get_mut(row) {
                    Some(seen) if !*seen => *seen = true,
                    _ => return false,
                }
            }
        }
        let same = |a: V, b: V| {
            a.bits() == b.bits()
                || bytes(a).is_some_and(|x| bytes(b).is_some_and(|y| x == y))
                || a.as_number().is_some_and(f64::is_nan) && b.as_number().is_some_and(f64::is_nan)
        };
        (0..self.rows).all(|row| {
            let key = decode_word(&words[self.key(row)]);
            if key == V::HOLE {
                return true;
            }
            let hash = key_hash(key, bytes(key), self.historical);
            for i in 0..self.cap {
                let bucket = base + (hash.wrapping_add(i) & (self.cap - 1));
                let Some(found) = Realm::index(decode_word(&words[bucket])) else {
                    return false;
                };
                if found == row {
                    return true;
                }
                let other = decode_word(&words[self.key(found)]);
                if other != V::HOLE && same(key, other) {
                    return false;
                }
            }
            false
        })
    }
    fn insertion_index(self, row: usize, words: &[[u8; 8]]) -> Option<u64> {
        if self.historical {
            Some(row as u64)
        } else {
            position(decode_word(words.get(self.key(row) - 1)?))
        }
    }
}
fn decode_word(bytes: &[u8; 8]) -> V {
    V::word(u64::from_le_bytes(*bytes))
}
fn empty_table(cap: usize, next: u64) -> Run<Vec<V>> {
    let mut words = vec![V::UNDEFINED; Layout::length(cap).ok_or_else(oom)?];
    words[..HEADER].copy_from_slice(&[
        V::int(0),
        V::number(-(cap as f64)),
        V::int(0),
        V::number(next as f64),
    ]);
    Ok(words)
}
fn hash(bytes: &[u8]) -> usize {
    let mut h = 2166136261u32;
    for &b in bytes {
        h = (h ^ u32::from(b)).wrapping_mul(16777619)
    }
    h as usize
}
/// A key's hash: a string's or BigInt's `bytes`, or the key's own bits.
fn key_hash(key: V, bytes: Option<&[u8]>, historical: bool) -> usize {
    if let Some(bytes) = bytes {
        return hash(bytes);
    }
    let bits = if let Some(n) = key.as_number() {
        if n == 0. {
            0
        } else {
            n.to_bits()
        }
    } else {
        key.bits()
    };
    if historical {
        return hash(&bits.to_le_bytes());
    }
    // Numeric keys differ mostly in the high bits of their double.
    let mixed = (bits ^ (bits >> 33)).wrapping_mul(0xff51afd7ed558ccd);
    (mixed ^ (mixed >> 33)) as usize
}
impl Realm {
    fn hash_key(&mut self, key: V, historical: bool) -> Run<usize> {
        if key.handle_id(K::BigInt).is_some() {
            let size = self.state.heap.bytes(key)?.len();
            self.spend((size / 4) as u64)?;
            Ok(hash(self.state.heap.bytes(key)?))
        } else if self.kind_matches(key, K::String) {
            let size = self.state.heap.bytes(key)?.len();
            self.pay_work(size)?;
            Ok(hash(self.state.heap.bytes(key)?))
        } else {
            Ok(key_hash(key, None, historical))
        }
    }
    pub(super) fn collection_size(&self, obj: V) -> Run<usize> {
        self.state
            .heap
            .words(obj)?
            .next()
            .and_then(Self::index)
            .ok_or_else(type_error)
    }
    fn layout(&self, obj: V) -> Run<Layout> {
        Layout::read(self.state.heap.bytes(obj)?.as_chunks::<8>().0).ok_or_else(type_error)
    }
    fn probe_row(&mut self, obj: V, key: V, layout: Layout) -> Run<(usize, Option<usize>)> {
        let cap = layout.cap;
        let base = layout.bucket_base();
        let hash = self.hash_key(key, layout.historical)?;
        for i in 0..cap {
            self.spend(1)?;
            let bucket = base + (hash.wrapping_add(i) & (cap - 1));
            let Some(row) = self
                .state
                .heap
                .words(obj)?
                .nth(bucket)
                .and_then(Self::index)
            else {
                return Ok((bucket, None));
            };
            let slot = layout.key(row);
            let other = self
                .state
                .heap
                .words(obj)?
                .nth(slot)
                .ok_or_else(type_error)?;
            if other == V::HOLE {
                continue;
            }
            let equal = self.equal(key, other)?
                || key.as_number().is_some_and(f64::is_nan)
                    && other.as_number().is_some_and(f64::is_nan);
            if equal {
                return Ok((bucket, Some(row)));
            }
        }
        Err(type_error())
    }
    pub(super) fn probe(&mut self, obj: V, key: V) -> Run<(usize, Option<usize>)> {
        let layout = self.layout(obj)?;
        let (bucket, row) = self.probe_row(obj, key, layout)?;
        Ok((bucket, row.map(|r| layout.key(r))))
    }
    pub(super) fn insert_row(&mut self, obj: V, key: V, val: V) -> Run<()> {
        let layout = self.layout(obj)?;
        let (bucket, existing) = self.probe_row(obj, key, layout)?;
        let k = self.state.heap.get(obj)?.kind;
        if let Some(row) = existing {
            if k == K::Set {
                return Ok(());
            }
            return self.state.heap.set_word(obj, layout.key(row) + 1, val);
        }
        if layout.next == END {
            return Err(oom());
        }
        let key = if key.as_number() == Some(0.) {
            V::number(0.)
        } else {
            key
        };
        let value = if k == K::Set { key } else { val };
        let count = self.collection_size(obj)?;
        if layout.historical || layout.rows == layout.cap / 2 {
            let cap = if count == layout.cap / 2 {
                layout.cap.checked_mul(2).ok_or_else(oom)?
            } else {
                layout.cap
            };
            return self.rebuild_collection(obj, layout, cap, None, Some([key, value]));
        }
        self.spend(7)?;
        let heap = &mut self.state.heap;
        let slot = layout.key(layout.rows);
        for (offset, word) in [
            (slot - 1, V::number(layout.next as f64)),
            (slot, key),
            (slot + 1, value),
            (bucket, V::number(layout.rows as f64)),
            (2, V::number((layout.rows + 1) as f64)),
            (3, V::number((layout.next + 1) as f64)),
            (0, V::number((count + 1) as f64)),
        ] {
            heap.set_word(obj, offset, word)?;
        }
        Ok(())
    }
    fn rebuild_collection(
        &mut self,
        obj: V,
        layout: Layout,
        capacity: usize,
        delete: Option<usize>,
        append: Option<[V; 2]>,
    ) -> Run<()> {
        let kind = self.state.heap.get(obj)?.kind;
        let words = Layout::length(capacity).ok_or_else(oom)?;
        let bytes = words.checked_mul(8).ok_or_else(oom)?;
        let added = append.as_ref().map_or(&[][..], |pair| &pair[..]);
        self.ensure_roots(added, Some(obj), |r| {
            bytes.saturating_add(r.state.heap.additional(bytes, false, Some(obj)))
        })?;
        self.pay_work(words)?;
        self.pay_work(layout.rows * 3)?;
        let mut table = empty_table(capacity, layout.next + u64::from(append.is_some()))?;
        let (mut count, row_base) = (0, HEADER + capacity);
        for row in 0..layout.rows + added.len() / 2 {
            if Some(row) == delete {
                continue;
            }
            let (seq, [key, val]) = if row == layout.rows {
                (layout.next, append.unwrap())
            } else {
                let words = self.state.heap.bytes(obj)?.as_chunks::<8>().0;
                let slot = layout.key(row);
                (
                    layout.insertion_index(row, words).ok_or_else(type_error)?,
                    [decode_word(&words[slot]), decode_word(&words[slot + 1])],
                )
            };
            if key == V::HOLE {
                continue;
            }
            let mut bucket = self.hash_key(key, false)? & (capacity - 1);
            while table[HEADER + bucket] != V::UNDEFINED {
                self.spend(1)?;
                bucket = (bucket + 1) & (capacity - 1);
            }
            table[HEADER + bucket] = V::number(count as f64);
            let at = row_base + count * 3;
            table[at..at + 3].copy_from_slice(&[V::number(seq as f64), key, val]);
            count += 1;
        }
        table[0] = V::number(count as f64);
        table[2] = table[0];
        self.record(kind, &table, Some(obj))?;
        Ok(())
    }
    fn weak_operation(&mut self, name: Op, obj: V, key: V, val: V) -> Run<V> {
        let set = self.kind_matches(obj, K::WeakSet);
        self.spend(self.state.weak.len() as u64)?;
        let found = self
            .state
            .weak
            .iter()
            .position(|r| r.owner == obj && r.key == key);
        match name {
            Op::Get => Ok(found.map_or(V::UNDEFINED, |i| self.state.weak[i].value)),
            Op::Has => Ok(V::bool(found.is_some())),
            Op::Delete => {
                if let Some(i) = found {
                    self.state.weak.remove(i);
                    self.state.tables_charge -= 40;
                }
                Ok(V::bool(found.is_some()))
            }
            _ => {
                self.weak_key(key)?;
                if let Some(i) = found {
                    self.state.weak[i].value = val
                } else {
                    self.reserve(40)?;
                    self.state.weak.push(WeakRow {
                        owner: obj,
                        key,
                        value: val,
                        batch: 0,
                        kind: if set { WeakKind::Set } else { WeakKind::Map },
                    });
                    self.state.tables_charge += 40;
                }
                Ok(obj)
            }
        }
    }
    pub(super) fn collection_new(&mut self, name: Op, input: V, host: &mut dyn Host) -> Run<V> {
        let k = match name {
            Op::NewMap => K::Map,
            Op::NewSet => K::Set,
            Op::NewWeakMap => K::WeakMap,
            _ => K::WeakSet,
        };
        let weak = matches!(k, K::WeakMap | K::WeakSet);
        let set = matches!(k, K::Set | K::WeakSet);
        let words = if weak { Vec::new() } else { empty_table(4, 0)? };
        let obj = self.record(k, &words, None)?;
        self.root(obj)?;
        if input != V::UNDEFINED && input != V::NULL {
            let mut iter = self.iterator(input, false, host)?;
            while let Some(item) = self.next_value(&mut iter, host)? {
                self.root(item)?;
                let (key, val) = if set {
                    (item, if weak { V::UNDEFINED } else { item })
                } else {
                    (self.array_element(item, 0)?, self.array_element(item, 1)?)
                };
                if weak {
                    self.weak_operation(Op::Set, obj, key, val)?;
                } else {
                    self.insert_row(obj, key, val)?
                }
            }
        }
        Ok(obj)
    }
    pub(super) fn next_row(&mut self, obj: V, index: u64, mode: u32) -> Run<(Option<V>, u64)> {
        let layout = self.layout(obj)?;
        if index >= layout.next {
            return Ok((None, index));
        }
        let packed = || {
            let words = self.state.heap.bytes(obj).ok()?.as_chunks::<8>().0;
            let first = layout.insertion_index(0, words)?;
            let row = usize::try_from(index.checked_sub(first)?).ok()?;
            (row < layout.rows && layout.insertion_index(row, words) == Some(index)).then_some(row)
        };
        let mut row = if layout.historical {
            index as usize
        } else if let Some(row) = packed() {
            row
        } else {
            let (mut start, mut end) = (0, layout.rows);
            // Each step of the search reads one word where it stands.
            while start < end {
                if !self.seeded(counts::Seed::WorkUnpaid) {
                    self.spend(1)?;
                }
                self.doing(1);
                let mid = start + (end - start) / 2;
                let words = self.state.heap.bytes(obj)?.as_chunks::<8>().0;
                let seq = words
                    .get(layout.key(mid) - 1)
                    .map(|word| V::word(u64::from_le_bytes(*word)))
                    .and_then(position)
                    .ok_or_else(type_error)?;
                if seq < index {
                    start = mid + 1;
                } else {
                    end = mid;
                }
            }
            start
        };
        while row < layout.rows {
            if !self.seeded(counts::Seed::WorkUnpaid) {
                self.spend(1)?;
            }
            self.doing(1);
            let at = layout.key(row);
            let words = self.state.heap.bytes(obj)?.as_chunks::<8>().0;
            let index = layout.insertion_index(row, words).ok_or_else(type_error)?;
            row += 1;
            let mut pair = self.state.heap.words(obj)?.skip(at);
            let key = pair.next().ok_or_else(type_error)?;
            let val = pair.next().ok_or_else(type_error)?;
            drop(pair);
            if key != V::HOLE {
                return Ok((
                    Some(match mode {
                        0 => key,
                        1 => val,
                        _ => self.record(K::Array, &[key, val], None)?,
                    }),
                    index + 1,
                ));
            }
        }
        Ok((None, index))
    }
    pub(super) fn collection_method(
        &mut self,
        name: Op,
        obj: V,
        args: &[V],
        host: &mut dyn Host,
    ) -> Run<V> {
        let key = arg(args, 0);
        let val = arg(args, 1);
        let k = self.state.heap.get(obj)?.kind;
        if matches!(name, Op::GetOrInsert | Op::GetOrInsertComputed) {
            return self.get_or_insert(name, obj, k == K::WeakMap, key, val, host);
        }
        if matches!(k, K::WeakMap | K::WeakSet) {
            return self.weak_operation(
                name,
                obj,
                key,
                if k == K::WeakSet { V::UNDEFINED } else { val },
            );
        }
        if !matches!(k, K::Map | K::Set) {
            return Err(type_error());
        }
        match name {
            Op::Union
            | Op::Intersection
            | Op::Difference
            | Op::SymmetricDifference
            | Op::IsSubsetOf
            | Op::IsSupersetOf
            | Op::IsDisjointFrom => self.set_operation(name, obj, key, host),
            Op::Set | Op::Add => {
                self.insert_row(obj, key, if k == K::Set { key } else { val })?;
                Ok(obj)
            }
            Op::Get | Op::Has | Op::Delete => {
                let layout = self.layout(obj)?;
                let (_, row) = self.probe_row(obj, key, layout)?;
                if name == Op::Get {
                    return Ok(row
                        .and_then(|i| self.state.heap.words(obj).ok()?.nth(layout.key(i) + 1))
                        .unwrap_or(V::UNDEFINED));
                }
                if name == Op::Delete {
                    if let Some(row) = row {
                        let n = self.collection_size(obj)? - 1;
                        if layout.rows > n * 2 {
                            let cap = n
                                .checked_mul(4)
                                .and_then(usize::checked_next_power_of_two)
                                .ok_or_else(oom)?
                                .max(4);
                            self.rebuild_collection(obj, layout, cap, Some(row), None)?;
                        } else {
                            self.spend(3)?;
                            let i = layout.key(row);
                            self.state.heap.set_word(obj, i, V::HOLE)?;
                            self.state.heap.set_word(obj, i + 1, V::UNDEFINED)?;
                            self.state.heap.set_word(obj, 0, V::number(n as f64))?;
                        }
                    }
                }
                Ok(V::bool(row.is_some()))
            }
            Op::Clear => {
                let layout = self.layout(obj)?;
                if layout.rows != 0 {
                    let words = empty_table(4, layout.next)?;
                    self.spend(words.len() as u64)?;
                    self.record(k, &words, Some(obj))?;
                }
                Ok(V::UNDEFINED)
            }
            Op::ForEach => {
                let mut i = 0;
                loop {
                    let start = self.roots.len();
                    let (pair, next) = self.next_row(obj, i, 2)?;
                    let Some(pair) = pair else { break };
                    self.root(pair)?;
                    self.callback(
                        key,
                        val,
                        &[
                            self.array_element(pair, 1)?,
                            self.array_element(pair, 0)?,
                            obj,
                        ],
                        host,
                    )?;
                    self.roots.truncate(start);
                    i = next
                }
                Ok(V::UNDEFINED)
            }
            _ => self.record(
                K::Iterator,
                &[
                    obj,
                    V::int(match name {
                        Op::Keys => 0,
                        Op::Values => 1,
                        _ => 2,
                    }),
                    V::int(0),
                ],
                None,
            ),
        }
    }

    fn get_or_insert(
        &mut self,
        method: Op,
        map: V,
        weak: bool,
        key: V,
        mut value: V,
        host: &mut dyn Host,
    ) -> Run<V> {
        let compute = method == Op::GetOrInsertComputed;
        if compute && !self.is_callable(value) {
            return Err(type_error());
        }
        if weak {
            self.weak_key(key)?;
            if self.weak_operation(Op::Has, map, key, V::UNDEFINED)? == V::bool(true) {
                return self.weak_operation(Op::Get, map, key, V::UNDEFINED);
            }
        } else if let (_, Some(slot)) = self.probe(map, key)? {
            return self.word(map, K::Map, slot + 1);
        }
        if compute {
            let key = if key.as_number() == Some(0.) {
                V::int(0)
            } else {
                key
            };
            value = self.callback(value, V::UNDEFINED, &[key], host)?;
            self.root(value)?;
        }
        if weak {
            self.weak_operation(Op::Set, map, key, value)?;
        } else {
            self.insert_row(map, key, value)?;
        }
        Ok(value)
    }

    pub(super) fn collection_group_by(
        &mut self,
        input: V,
        callback: V,
        map: bool,
        host: &mut dyn Host,
    ) -> Run<V> {
        if matches!(input, V::NULL | V::UNDEFINED) || !self.is_callable(callback) {
            return Err(type_error());
        }
        let iter = self.iterator_record(input, host)?;
        self.root(iter)?;
        let groups = self.collection_new(Op::NewMap, V::UNDEFINED, host)?;
        let scope = self.roots.len();
        let mut index = 0;
        loop {
            if index == MAX_SAFE {
                return self.iterator_abrupt(iter, Err(type_error()), host);
            }
            let Some(value) = self.iterator_take(iter, true, host)? else {
                break;
            };
            self.root(value)?;
            let key = self.callback(
                callback,
                V::UNDEFINED,
                &[value, V::number(index as f64)],
                host,
            );
            let mut key = self.iterator_abrupt(iter, key, host)?;
            if !map {
                self.root(key)?;
                let property = self.to_property_key(key, host);
                key = self.iterator_abrupt(iter, property, host)?;
            }
            self.root(key)?;
            if let (_, Some(slot)) = self.probe(groups, key)? {
                let array = self.word(groups, K::Map, slot + 1)?;
                self.push(array, value)?;
            } else {
                let array = self.record(K::Array, &[value], None)?;
                self.root(array)?;
                self.insert_row(groups, key, array)?;
            }
            self.roots.truncate(scope);
            index += 1;
        }
        if map {
            return Ok(groups);
        }
        self.roots.truncate(scope);
        self.root(V::number(shape::DICTIONARY.0 as f64))?;
        let layout = self.layout(groups)?;
        self.pay_work(4 * layout.rows)?;
        for row in 0..layout.rows {
            let slot = layout.key(row);
            self.root_all(&[
                self.word(groups, K::Map, slot)?,
                self.word(groups, K::Map, slot + 1)?,
            ])?;
        }
        let result = self.record_roots(K::Object, scope, None)?;
        self.root(result)?;
        self.set_direct_proto(result, V::NULL)?;
        Ok(result)
    }
}
