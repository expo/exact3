//! Open-addressed buckets contain row numbers. Rows keep insertion order;
//! a deleted row keeps its position so active iterators retain their cursor.
use super::*;
use core_builtin::arg;
use exact_js_builtins_core::Operation as Op;
use heap::type_error;
fn hash(bytes: &[u8]) -> usize {
    let mut h = 2166136261u32;
    for &b in bytes {
        h = (h ^ u32::from(b)).wrapping_mul(16777619)
    }
    h as usize
}
impl Realm {
    fn hash_key(&self, key: V) -> Run<usize> {
        if self.kind_matches(key, K::String) {
            Ok(hash(self.state.heap.bytes(key)?))
        } else {
            let bits = if let Some(n) = key.as_number() {
                if n == 0. {
                    0
                } else {
                    n.to_bits()
                }
            } else {
                key.bits()
            };
            Ok(hash(&bits.to_le_bytes()))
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
    fn layout(&self, obj: V) -> Run<(usize, usize)> {
        let buckets = self
            .state
            .heap
            .words(obj)?
            .nth(1)
            .and_then(Self::index)
            .ok_or_else(type_error)?;
        Ok((
            buckets,
            (self.state.heap.bytes(obj)?.len() / 8 - 2 - buckets) / 2,
        ))
    }
    fn probe(&mut self, obj: V, key: V) -> Run<(usize, Option<usize>)> {
        let (cap, _) = self.layout(obj)?;
        let hash = self.hash_key(key)?;
        for i in 0..cap {
            self.spend(1)?;
            let bucket = 2 + (hash.wrapping_add(i) & (cap - 1));
            let Some(row) = self
                .state
                .heap
                .words(obj)?
                .nth(bucket)
                .and_then(Self::index)
            else {
                return Ok((bucket, None));
            };
            let slot = 2 + cap + 2 * row;
            let other = self
                .state
                .heap
                .words(obj)?
                .nth(slot)
                .ok_or_else(type_error)?;
            if self.equal(key, other)
                || key.as_number().is_some_and(f64::is_nan)
                    && other.as_number().is_some_and(f64::is_nan)
            {
                return Ok((bucket, Some(slot)));
            }
        }
        Err(type_error())
    }
    fn insert_row(&mut self, obj: V, key: V, val: V) -> Run<()> {
        let (bucket, existing) = self.probe(obj, key)?;
        if let Some(slot) = existing {
            return self.state.heap.set_word(obj, slot + 1, val);
        }
        let k = self.state.heap.get(obj)?.kind;
        let (cap, rows) = self.layout(obj)?;
        let key = if key.as_number() == Some(0.) {
            V::number(0.)
        } else {
            key
        };
        let len = (2 + cap * 2 + 2 * (rows + 1))
            .checked_mul(8)
            .ok_or_else(oom)?;
        self.reserve(len)?;
        self.spend(rows as u64)?;
        let mut words = self.state.heap.words(obj)?.collect::<Vec<_>>();
        words[0] = V::number((self.collection_size(obj)? + 1) as f64);
        words.extend([key, val]);
        if 2 * (rows + 1) > cap {
            let cap2 = cap.checked_mul(2).ok_or_else(oom)?;
            words.splice(2..2 + cap, std::iter::repeat_n(V::UNDEFINED, cap2));
            words[1] = V::number(cap2 as f64);
            for i in 0..=rows {
                let key = words[2 + cap2 + 2 * i];
                if key == V::HOLE {
                    continue;
                }
                let mut j = self.hash_key(key)? & (cap2 - 1);
                while words[2 + j] != V::UNDEFINED {
                    self.spend(1)?;
                    j = (j + 1) & (cap2 - 1)
                }
                words[2 + j] = V::number(i as f64)
            }
        } else {
            words[bucket] = V::number(rows as f64)
        }
        self.record(k, &words, Some(obj))?;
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
                    })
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
        let mut words = Vec::new();
        if !weak {
            words.extend([V::int(0), V::int(4)]);
            words.resize(6, V::UNDEFINED)
        }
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
    pub(super) fn next_row(&mut self, obj: V, mut i: usize, mode: u32) -> Run<(Option<V>, usize)> {
        let (cap, n) = self.layout(obj)?;
        while i < n {
            self.spend(1)?;
            let at = 2 + cap + 2 * i;
            i += 1;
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
                    i,
                ));
            }
        }
        Ok((None, i))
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
            Op::Set | Op::Add => {
                self.insert_row(obj, key, if k == K::Set { key } else { val })?;
                Ok(obj)
            }
            Op::Get | Op::Has | Op::Delete => {
                let (_, slot) = self.probe(obj, key)?;
                if name == Op::Get {
                    return Ok(slot
                        .and_then(|i| self.state.heap.words(obj).ok()?.nth(i + 1))
                        .unwrap_or(V::UNDEFINED));
                }
                if name == Op::Delete {
                    if let Some(i) = slot {
                        let n = self.collection_size(obj)? - 1;
                        self.state.heap.set_word(obj, i, V::HOLE)?;
                        self.state.heap.set_word(obj, i + 1, V::UNDEFINED)?;
                        self.state.heap.set_word(obj, 0, V::number(n as f64))?
                    }
                }
                Ok(V::bool(slot.is_some()))
            }
            Op::Clear => {
                let (cap, n) = self.layout(obj)?;
                for row in 0..n {
                    self.spend(1)?;
                    let at = 2 + cap + 2 * row;
                    self.state.heap.set_word(obj, at, V::HOLE)?;
                    self.state.heap.set_word(obj, at + 1, V::UNDEFINED)?
                }
                self.state.heap.set_word(obj, 0, V::int(0))?;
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
}
