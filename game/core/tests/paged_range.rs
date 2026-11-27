//! The paged map's range read: from any key, the entries at or after it in key
//! order, as an ordered model of the same inserts and removals holds them, at
//! sizes from one leaf of the directory to several levels; and a range after a
//! clone reads the clone's own entries.
#![forbid(unsafe_code)]
use exact_game_core::PagedMap;
use std::collections::BTreeMap;

/// A fixed sequence of numbers, the same on every machine.
fn rolls(mut x: u64) -> impl FnMut() -> u64 {
    move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    }
}

/// Builds a map and its model by `n` inserts and a removal of every third
/// key, then compares the range from each key and between keys with the model.
fn compare(n: u64, seed: impl Fn(&mut PagedMap<u32, u32>)) -> Result<(), String> {
    let mut roll = rolls(n * 7919 + 1);
    let (mut map, mut model) = (PagedMap::new(), BTreeMap::new());
    seed(&mut map);
    for i in 0..n {
        let key = (roll() % (4 * n)) as u32 * 2;
        map.insert(key, i as u32);
        model.insert(key, i as u32);
    }
    let keys: Vec<u32> = model.keys().copied().collect();
    for key in keys.iter().step_by(3) {
        map.remove(key);
        model.remove(key);
    }
    let mut probes: Vec<u32> = keys.iter().flat_map(|k| [*k, k + 1]).collect();
    probes.extend([0, u32::MAX]);
    for from in probes {
        let read: Vec<(u32, u32)> = map.range(&from).map(|(k, v)| (*k, *v)).collect();
        let want: Vec<(u32, u32)> = model.range(from..).map(|(k, v)| (*k, *v)).collect();
        if read != want {
            return Err(format!(
                "from {from} at {n}: read {} entries, the model holds {}",
                read.len(),
                want.len()
            ));
        }
    }
    let mut after = map.clone();
    after.insert(1, 1);
    let first: Vec<u32> = after.range(&0).take(2).map(|(k, _)| *k).collect();
    let mut want: Vec<u32> = model.keys().copied().chain([1]).collect();
    want.sort_unstable();
    want.truncate(2);
    match first == want {
        true => Ok(()),
        false => Err(format!(
            "after a clone the map reads {first:?}, not {want:?}"
        )),
    }
}

#[test]
fn a_range_reads_the_entries_at_or_after_its_key_in_order() {
    for n in [1, 20, 40, 700, 6000] {
        compare(n, |_| {}).unwrap();
    }
}

#[test]
fn an_empty_map_reads_nothing() {
    let map = PagedMap::<u32, u32>::new();
    assert_eq!(map.range(&0).count(), 0);
}

#[cfg(debug_assertions)]
#[test]
fn seeded_range_from_the_first_key_is_refused() {
    let why = compare(700, |m| m.inject(exact_game_core::MapFault::RangeFromFirst)).unwrap_err();
    eprintln!("refused: {why}");
    assert!(why.contains("entries, the model holds"), "{why}");
}

#[test]
fn streaming_updates_revalidate_relocated_and_reused_rows() {
    let mut map = PagedMap::new();
    for k in 0..1300u32 {
        map.insert(k, k);
    }
    let frozen = map.clone();
    let hint = |k| frozen.sorted_reader()(&k).unwrap().1;
    let mut scan = frozen.sorted_reader();
    for k in [0, 2, 699, 700, 1299] {
        assert_eq!(scan(&k), Some((k, hint(k))));
    }
    assert_eq!(scan(&1300), None);
    map.remove(&7);
    map.insert(2000, 0);
    map.insert_hinted(
        [
            (7, 17, hint(7)),
            (700, 42, hint(700)),
            (1299, 11, hint(1299)),
            (3000, 5, u32::MAX),
        ]
        .into_iter(),
    );
    for (k, v) in [(7, 17), (700, 42), (1299, 11), (2000, 0), (3000, 5)] {
        assert_eq!(map.get(&k), Some(&v));
    }
    assert_eq!(frozen.get(&7), Some(&7));
    assert_eq!(frozen.get(&1299), Some(&1299));
    let mut set = PagedMap::new();
    set.insert_hinted([(8u32, (), 0), (9, (), u32::MAX), (8, (), 0)].into_iter());
    assert_eq!(set.len(), 2);
}
