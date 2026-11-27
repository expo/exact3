use super::*;
use descriptors::ENUMERATE;
use heap::type_error;

// Two header words, one visited word per spelling, then four words per
// candidate. The candidate retains its original owner and slot hint.
pub(super) const HEADER: usize = 2;
pub(super) const CANDIDATE: usize = 4;

impl Realm {
    pub(super) fn enumeration(&mut self, mut object: V) -> Run<V> {
        let mut candidates = Vec::new();
        let mut spellings = BTreeMap::<Vec<u8>, usize>::new();
        let mut counters_charge = 0usize;
        while !matches!(object, V::NULL | V::UNDEFINED) {
            #[cfg(test)]
            {
                self.enumeration_work[0] += 1;
            }
            self.spend(1)?;
            self.root(object)?;
            for (key, slot) in self.property_key_slots(object, false, false)? {
                #[cfg(test)]
                {
                    self.enumeration_work[1] += 1;
                }
                self.spend(1)?;
                self.root(key)?;
                let len = self.state.heap.bytes(key)?.len();
                self.spend(len as u64)?;
                let name = self.state.heap.bytes(key)?;
                let position = if let Some(&old) = spellings.get(name) {
                    old
                } else {
                    counters_charge = counters_charge.checked_add(64 + len).ok_or_else(oom)?;
                    self.reserve(counters_charge)?;
                    let index = spellings.len();
                    spellings.insert(self.state.heap.bytes(key)?.to_vec(), index);
                    index
                };
                let size = candidates.len().checked_add(CANDIDATE).ok_or_else(oom)?;
                self.reserve(
                    size.checked_mul(8)
                        .and_then(|n| n.checked_add(counters_charge))
                        .ok_or_else(oom)?,
                )?;
                candidates.extend([
                    object,
                    key,
                    V::number(position as f64),
                    slot.map_or(V::UNDEFINED, |n| V::number(n as f64)),
                ]);
            }
            object = self.resolved_proto(object)?;
        }
        let count = spellings.len();
        drop(spellings);
        let words = HEADER
            .checked_add(count)
            .and_then(|n| n.checked_add(candidates.len()))
            .ok_or_else(oom)?;
        self.reserve(words.checked_mul(8).ok_or_else(oom)?)?;
        let mut fields = Vec::with_capacity(words);
        fields.extend([V::int(0), V::number(count as f64)]);
        fields.resize(HEADER + count, V::bool(false));
        fields.extend(candidates);
        self.record(K::Enumeration, &fields, None)
    }

    pub(super) fn enumeration_next(&mut self, iterator: V) -> Run<Option<V>> {
        let read_index = |r: &Self, offset| {
            Self::index(r.word(iterator, K::Enumeration, offset)?).ok_or_else(type_error)
        };
        let visited = read_index(self, 1)?;
        let start = HEADER + visited;
        let end = (self.state.heap.bytes(iterator)?.len() / 8 - start) / CANDIDATE;
        let mut index = read_index(self, 0)?;
        while index < end {
            #[cfg(test)]
            {
                self.enumeration_work[2] += 1;
            }
            self.spend(1)?;
            let offset = start + index * CANDIDATE;
            let object = self.word(iterator, K::Enumeration, offset)?;
            let key = self.word(iterator, K::Enumeration, offset + 1)?;
            let flag = HEADER + read_index(self, offset + 2)?;
            let slot = Self::index(self.word(iterator, K::Enumeration, offset + 3)?);
            index += 1;
            if self.word(iterator, K::Enumeration, flag)? == V::bool(true) {
                continue;
            }
            if let Some(flags) = self.enumerated_flags(object, key, slot)? {
                self.state.heap.set_word(iterator, flag, V::bool(true))?;
                if flags & ENUMERATE != 0 {
                    self.state
                        .heap
                        .set_word(iterator, 0, V::number(index as f64))?;
                    return Ok(Some(key));
                }
            }
        }
        self.state
            .heap
            .set_word(iterator, 0, V::number(index as f64))?;
        Ok(None)
    }

    fn enumerated_flags(&mut self, object: V, key: V, slot: Option<usize>) -> Run<Option<u8>> {
        if let Some(slot) = slot {
            let own = self.own_object(object)?;
            if self.kind_matches(own, K::Object) && self.object_shape(own)? == shape::DICTIONARY {
                // Dictionary slots are still valid until an earlier key is
                // removed. Compare the name before reading live attributes.
                let stored = self.state.heap.words(own)?.nth(slot - 1);
                if stored.is_some_and(|name| self.equal(name, key)) {
                    return Ok(Some(self.flags(own, Some(slot), 7)));
                }
            }
        }
        Ok(self.own_descriptor(object, key)?.map(|p| p.flags))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::time::Instant;

    #[test]
    fn seeded_enumeration_record_requires_its_snapshot_version() {
        let limits = Limits::default();
        let mut realm = Realm::new(limits, Default::default());
        realm.enumeration(V::NULL).unwrap();
        let mut encoded = Realm::encode_snapshot(&realm.snapshot().unwrap());
        assert!(Realm::from_checkpoint(&encoded, limits).is_ok());
        encoded.bytes[4] = 6;
        encoded.digest = Sha256::digest(&encoded.bytes).into();
        let err = Realm::from_checkpoint(&encoded, limits)
            .err()
            .expect("enumeration version");
        assert!(err.message.contains("invalid record layout"));
    }

    fn check(keys: usize, work: [usize; 3]) -> Result<(), [usize; 3]> {
        if work == [1, keys, keys] {
            Ok(())
        } else {
            Err(work)
        }
    }

    #[test]
    fn seeded_enumeration_counts_each_candidate_once() {
        for keys in [16, 128] {
            let mut r = Realm::new(Default::default(), Default::default());
            let object = r.instance(V::NULL).unwrap();
            r.root(object).unwrap();
            for i in 0..keys {
                r.named(object, format!("key{i}").as_bytes(), V::int(1))
                    .unwrap();
            }
            let start = Instant::now();
            let iterator = r.enumeration(object).unwrap();
            r.root(iterator).unwrap();
            let mut count = 0;
            while r.enumeration_next(iterator).unwrap().is_some() {
                count += 1;
            }
            assert_eq!(count, keys);
            let work = r.enumeration_work;
            assert_eq!(check(keys, work), Ok(()));
            let elapsed = start.elapsed();
            // A seed rewinds the cursor while preserving seen keys, so
            // the same iteration makes a second pass without new effects.
            r.state.heap.set_word(iterator, 0, V::int(0)).unwrap();
            assert_eq!(r.enumeration_next(iterator).unwrap(), None);
            let seeded = r.enumeration_work;
            assert_eq!(check(keys, seeded), Err([1, keys, keys * 2]));
            eprintln!(
                "{keys} keys, {work:?} work, {} us, seed refused {seeded:?}",
                elapsed.as_micros()
            );
        }
    }
}
