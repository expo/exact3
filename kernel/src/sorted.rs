pub(crate) use exact_scene_schema::dom::sorted::SlotSet;
pub use exact_scene_schema::dom::sorted::{SortedMap, SortedSet};

#[cfg(test)]
mod tests {
    use super::{SlotSet, SortedMap, SortedSet};
    use std::collections::{BTreeMap, BTreeSet};

    /// xorshift64*, deterministic.
    fn rng(seed: &mut u64) -> u64 {
        *seed ^= *seed >> 12;
        *seed ^= *seed << 25;
        *seed ^= *seed >> 27;
        seed.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    #[test]
    fn maps_and_sets_answer_as_btree_does() {
        let mut seed = 7;
        let (mut map, mut tree) = (SortedMap::new(), BTreeMap::new());
        let (mut set, mut bset) = (SortedSet::new(), BTreeSet::new());
        let (mut slots, mut sset) = (SlotSet::default(), BTreeSet::new());
        for step in 0..20_000u32 {
            let key = (rng(&mut seed) % 300) as u32;
            match rng(&mut seed) % 4 {
                0 | 1 => {
                    assert_eq!(map.insert(key, step), tree.insert(key, step));
                    assert_eq!(set.insert(key), bset.insert(key));
                    assert_eq!(slots.insert(key), sset.insert(key));
                }
                2 => {
                    assert_eq!(map.remove(&key), tree.remove(&key));
                    assert_eq!(set.remove(&key), bset.remove(&key));
                    assert_eq!(slots.remove(key), sset.remove(&key));
                }
                _ => {
                    *map.get_or_insert_with(key, || 0) += 1;
                    *tree.entry(key).or_insert(0) += 1;
                }
            }
            assert_eq!(map.get(&key), tree.get(&key));
            assert_eq!(set.contains(&key), bset.contains(&key));
        }
        assert!(map.iter().eq(tree.iter()));
        assert!(set.iter().eq(bset.iter()));
        assert!(slots.iter().eq(sset.iter().copied()));
        assert_eq!(format!("{map:?}"), format!("{tree:?}"));
        assert_eq!(format!("{set:?}"), format!("{bset:?}"));
        assert_eq!(format!("{slots:?}"), format!("{sset:?}"));
        let pairs = [(3, 'a'), (1, 'b'), (3, 'c'), (2, 'd')];
        let collected: SortedMap<_, _> = pairs.into_iter().collect();
        let expected: BTreeMap<_, _> = pairs.into_iter().collect();
        assert!(
            collected.iter().eq(expected.iter()),
            "the last of equal keys wins"
        );
        let mut extended = SortedMap::new();
        extended.extend(pairs);
        assert!(extended.iter().eq(expected.iter()));
        extended.extend([(0, 'e'), (3, 'f')]);
        let mut both = expected.clone();
        both.extend([(0, 'e'), (3, 'f')]);
        assert!(extended.iter().eq(both.iter()));
        let items = [3, 1, 3, 2, 1];
        let set: SortedSet<_> = items.into_iter().collect();
        assert!(set
            .iter()
            .eq(items.into_iter().collect::<BTreeSet<_>>().iter()));
    }
}
