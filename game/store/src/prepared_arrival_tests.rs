//! Sorted arrivals are merged once. The observer includes the publication and its settlement.
use super::*;
use std::cell::Cell;
use std::cmp::Ordering;
use std::rc::Rc;

#[derive(Clone)]
struct Key(u32, Rc<Cell<usize>>);
impl Ord for Key {
    fn cmp(&self, other: &Self) -> Ordering {
        self.1.set(self.1.get() + 1);
        self.0.cmp(&other.0)
    }
}
impl PartialOrd for Key {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl PartialEq for Key {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for Key {}

#[derive(Clone, Copy)]
enum Arrival {
    Merged,
    PerKey,
    Repeated,
    FirstValue,
    Dropped,
    Reordered,
}

fn law(n: u32, arrival: Arrival) -> (bool, usize) {
    let comparisons = Rc::new(Cell::new(0));
    let key = |i| Key(i, comparisons.clone());
    let mut map = PreparedMap::default();
    for i in 0..n {
        map.insert(1, key(2 * i), i);
    }
    map.commit(1);
    map.settle();
    let mut new: Vec<_> = (0..n).map(|i| (key(2 * i + 1), i + n)).collect();
    if matches!(arrival, Arrival::Repeated | Arrival::FirstValue) {
        let i = n as usize / 2;
        new[i] = (new[i - 1].0.clone(), n * 2);
    }
    let mut oracle = map.clone();
    for (key, value) in &new {
        oracle.insert(2, key.clone(), *value);
    }
    oracle.commit(2);
    if matches!(arrival, Arrival::Repeated | Arrival::FirstValue) {
        assert_eq!(oracle.get(&key(n - 1)), Some(&(n * 2)));
    }
    match arrival {
        Arrival::FirstValue => {
            let i = n as usize / 2;
            new[i].1 = new[i - 1].1;
        }
        Arrival::Dropped => {
            new.pop();
        }
        Arrival::Reordered => {
            new.swap(0, 1);
        }
        _ => {}
    }
    comparisons.set(0);
    match arrival {
        Arrival::PerKey => {
            for (key, value) in new {
                map.insert(2, key, value);
            }
        }
        _ => {
            for (key, value) in new {
                map.stage_insert(2, key, value);
            }
            map.finish_inserts(2, None);
        }
    }
    map.commit(2);
    map.settle();
    let work = comparisons.get();
    let matches = |table: &OrderedMap<Key, u32>| {
        table
            .iter()
            .map(|(k, v)| (k.0, v))
            .eq(oracle.iter().map(|(k, v)| (k.0, v)))
    };
    (matches(&map.current) && matches(&map.next), work)
}

fn check(n: u32) {
    let bound = 2 * n as usize;
    let (equal, comparisons) = law(n, Arrival::Merged);
    assert!(
        equal,
        "the published and spare indexes must match insertion by key"
    );
    assert!(
        comparisons <= bound,
        "n={n}: {comparisons} comparisons exceed {bound}"
    );
    let (equal, seeded) = law(n, Arrival::PerKey);
    assert!(
        equal && seeded > bound,
        "per-key arrival used {seeded} comparisons"
    );
    assert!(!law(n, Arrival::Dropped).0);
    assert!(!law(n, Arrival::Reordered).0);
    let (equal, repeated) = law(n, Arrival::Repeated);
    assert!(equal, "equal arrivals must keep the final value");
    assert!(repeated <= bound, "{repeated} comparisons exceed {bound}");
    assert!(!law(n, Arrival::FirstValue).0);
    println!("{n} new and {n} retained: {comparisons} comparisons; one repeated key {repeated}; per-key {seeded}");
}

#[test]
fn sorted_arrival_agrees_with_per_key_publication() {
    check(128);
}

#[test]
#[ignore = "the 8,000 and 64,000 key arrival law runs hourly"]
fn sorted_arrival_at_eight_thousand() {
    check(8_000);
}

#[test]
#[ignore = "the 64,000 key arrival law runs hourly"]
fn sorted_arrival_at_sixty_four_thousand() {
    check(64_000);
}

#[test]
fn abandoning_a_dense_merge_keeps_the_published_index() {
    let mut map = PreparedMap::default();
    for key in 0..128 {
        map.insert(1, 2 * key, key);
    }
    map.commit(1);
    map.settle();
    for key in 0..128 {
        map.stage_insert(2, 2 * key + 1, key);
    }
    map.finish_inserts(2, None);
    assert_eq!(map.planned_len(2), 256);
    assert_eq!(map.len(), 128);
    assert!(map.keys().copied().eq((0..128).map(|i| 2 * i)));
    map.insert(3, 3, 42);
    map.commit(3);
    map.settle();
    assert_eq!(map.len(), 129);
    assert_eq!(map.get(&3), Some(&42));
    assert!(map.next.iter().eq(map.current.iter()));
}

#[test]
fn contracting_departures_preserves_this_epochs_arrivals() {
    let mut map = PreparedMap::default();
    for key in 0..128 {
        map.insert(1, key, key);
    }
    map.commit(1);
    for key in 128..256 {
        map.stage_insert(2, key, key);
    }
    for key in 0..127 {
        map.remove(2, &key);
        map.contract(2, false);
    }
    map.finish_inserts(2, None);
    map.commit(2);
    map.settle();
    assert!(map.keys().copied().eq(127..256));
}

#[test]
fn arrival_storage_follows_the_surviving_keys() {
    for n in [128, 1024] {
        for keep_scratch in [false, true] {
            let mut map = PreparedMap::default();
            for key in 0..n {
                map.stage_insert(1, key, ());
            }
            map.finish_inserts(1, None);
            map.commit(1);
            map.settle();
            for key in 8..n {
                map.remove(2, &key);
            }
            if !keep_scratch {
                map.finish_inserts(2, None);
            }
            map.contract(2, false);
            map.commit(2);
            map.settle();
            assert_eq!(map.arrivals.capacity() > 4 * map.len(), keep_scratch);
            assert!(map.keys().copied().eq(0..8));
            assert!(map.next.keys().copied().eq(0..8));
        }
    }
}
