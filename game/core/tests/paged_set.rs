//! A paged map whose value is nothing, a set: its directory is the whole map.
//! It reads as an ordered model of the same inserts and removals; its digest is
//! the wrapping sum of each key's hash (the key as a save writes it), cached by
//! node and the same when read afresh; a clone shares every node, so a write
//! after it copies only its path; and the changes between two sets read the
//! keys of the nodes they do not share, at most four nodes' worth, at 1,000
//! and at 8,000 keys.
#![forbid(unsafe_code)]
use exact_game_core::data::{encode, Hasher};
use exact_game_core::PagedMap;
use std::collections::BTreeSet;

/// A fixed sequence of numbers, the same on every machine.
fn rolls(mut x: u64) -> impl FnMut() -> u64 {
    move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    }
}

/// The digest a set of these keys has: each key's hash, summed.
fn summed(keys: &BTreeSet<u32>) -> u64 {
    keys.iter().fold(0u64, |sum, key| {
        let mut hash = Hasher::new();
        hash.bytes(&encode(key));
        sum.wrapping_add(hash.finish())
    })
}

fn built(n: u64) -> (PagedMap<u32, ()>, BTreeSet<u32>) {
    let mut roll = rolls(n * 7919 + 1);
    let (mut set, mut model) = (PagedMap::new(), BTreeSet::new());
    for _ in 0..n {
        let key = (roll() % (4 * n)) as u32 * 2;
        assert_eq!(set.insert(key, ()).is_some(), !model.insert(key));
    }
    let keys: Vec<u32> = model.iter().copied().step_by(3).collect();
    for key in keys {
        assert_eq!(set.remove(&key), Some(()));
        model.remove(&key);
    }
    (set, model)
}

#[test]
fn a_set_reads_and_hashes_as_its_model() {
    for n in [1, 40, 700, 6000] {
        let (set, model) = built(n);
        assert_eq!(set.len(), model.len());
        let read: Vec<u32> = set.iter().map(|(k, _)| *k).collect();
        assert!(
            read.iter().eq(model.iter()),
            "at {n} the set reads out of order"
        );
        for key in model.iter().step_by(17) {
            assert!(set.get(key).is_some() && set.get(&(key + 1)).is_none());
            let from: Vec<u32> = set.range(key).map(|(k, _)| *k).collect();
            assert!(from.iter().eq(model.range(key..)), "from {key} at {n}");
        }
        assert_eq!(set.digest(true), summed(&model), "at {n}, cached");
        assert_eq!(set.digest(false), summed(&model), "at {n}, afresh");
        let mut after = set.clone();
        after.insert(1, ());
        let mut more = model.clone();
        more.insert(1);
        assert_eq!(after.digest(true), summed(&more), "at {n}, after a write");
        assert_eq!(
            set.digest(true),
            summed(&model),
            "at {n}, the clone's source"
        );
    }
}

/// Clones a set of `n` keys, inserts a key and removes one in the clone, and
/// gives the changes the set reads against it and the keys probed to find them.
#[cfg(debug_assertions)]
fn changed(n: u64, seed: impl Fn(&mut PagedMap<u32, ()>)) -> (Vec<u32>, u64) {
    let (mut set, model) = built(n);
    seed(&mut set);
    let mut after = set.clone();
    let gone = *model.iter().nth(model.len() / 2).unwrap();
    after.insert(1, ());
    after.remove(&gone);
    let before = set.work().counters().row_marks_probed();
    let mut read = Vec::new();
    set.changes(&after, |key| read.push(key));
    let probed = set.work().counters().row_marks_probed() - before;
    assert_eq!(read, [1, gone], "at {n} the changes read {read:?}");
    (read, probed)
}

/// The keys of four nodes: the leaf written on each side of each of the two
/// writes.
#[cfg(debug_assertions)]
const PROBED: u64 = 4 * 32;

#[cfg(debug_assertions)]
#[test]
fn the_changes_between_sets_read_the_nodes_they_do_not_share_at_1_000_and_8_000() {
    for n in [1_000, 8_000] {
        let (_, probed) = changed(n, |_| {});
        eprintln!("{n} keys: {probed} probed");
        assert!(
            probed <= PROBED,
            "at {n} keys {probed} probed, past {PROBED}"
        );
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_changes_that_walk_every_key_are_refused() {
    let (_, probed) = changed(8_000, |s| s.inject(exact_game_core::MapFault::WalkAll));
    eprintln!("refused: {probed} probed");
    assert!(probed > PROBED, "{probed}");
}

/// A set of the first `n` even numbers, inserted in order: leaves of 16 and
/// 17 keys.
#[cfg(debug_assertions)]
fn ordered(n: u32) -> PagedMap<u32, ()> {
    let mut set = PagedMap::new();
    for key in 0..n {
        set.insert(2 * key, ());
    }
    set
}

#[cfg(debug_assertions)]
#[test]
fn seeded_searching_again_for_each_set_change_exceeds_one_pass() {
    for n in [512, 4096] {
        let mut odd = PagedMap::new();
        for i in 0..n {
            odd.insert(2 * i + 1, ());
        }
        let even = ordered(n);
        // Ascending inserts leave at least 16 entries per non-root node.
        let bound = 2 * (1 + u64::from(n) / 15);
        for search in [false, true] {
            odd.work().reset();
            even.work().reset();
            let mut next = 0;
            odd.changes(&even, |k| {
                assert_eq!(k, next);
                next += 1;
                if search {
                    let _ = odd.get(&k);
                }
            });
            assert_eq!(next, 2 * n);
            let visits = odd.work().counters().paged_spine() + even.work().counters().paged_spine();
            assert_eq!(visits > bound, search, "{n} keys per set, {visits} visits");
        }
    }
}

#[cfg(debug_assertions)]
#[test]
fn a_single_set_change_skips_the_subtrees_beside_its_path() {
    for n in [8_192, 65_536] {
        let set = ordered(n);
        let mut after = set.clone();
        let last = 2 * (n - 1);
        after.remove(&last);
        // Each cursor seeks the first leaf, then visits at most one fanout
        // per branch on the path to the removed key.
        let depth = set.depth() as u64;
        let bound = 2 * (depth + 32 * (depth - 1));
        for walk_all in [false, true] {
            if walk_all {
                after.inject(exact_game_core::MapFault::WalkAll);
            }
            set.work().reset();
            let mut read = Vec::new();
            after.changes(&set, |k| read.push(k));
            assert_eq!(read, [last]);
            let visits = set.work().counters().paged_spine();
            assert_eq!(visits > bound, walk_all, "{n} keys, {visits} visits");
        }
    }
}

/// The nodes a write copies past a clone, at most the directory's depth: three
/// at 1,000 and 8,000 keys, four at 64,000.
#[cfg(debug_assertions)]
#[test]
fn a_write_after_a_clone_copies_the_directorys_depth() {
    for (n, depth) in [(1_000, 3), (8_000, 3), (64_000, 4)] {
        let set = ordered(n);
        assert_eq!(set.depth(), depth, "at {n} keys");
        for write in [true, false] {
            let mut after = set.clone();
            let before = set.work().counters().pages_copied();
            match write {
                true => after.insert(n + 1, ()),
                false => after.remove(&n),
            };
            let copied = set.work().counters().pages_copied() - before;
            eprintln!("{n} keys, depth {depth}: a write copied {copied}");
            assert!(
                copied <= depth as u64,
                "at {n} keys a write copied {copied}"
            );
        }
    }
}

/// A set of keys in order just short of the insert that splits its root, and
/// that insert's key: past it, the root of depth `depth` has a new one above.
#[cfg(debug_assertions)]
fn splitting(depth: usize) -> (PagedMap<u32, ()>, u32) {
    let mut set = ordered(0);
    let mut n = 0;
    while set.depth() <= depth {
        set.insert(2 * n, ());
        n += 1;
    }
    (ordered(n - 1), 2 * (n - 1))
}

/// The nodes the changes read against a clone whose root split and from which
/// a key was taken: those on each write's path and the children of each
/// branch on it, at most 33 a node of the depth, two writes on each side.
#[cfg(debug_assertions)]
fn split_changes(depth: usize, seed: impl Fn(&mut PagedMap<u32, ()>)) -> Result<u64, String> {
    let (set, key) = splitting(depth);
    let mut after = set.clone();
    after.insert(key, ());
    after.remove(&((key / 2) & !1));
    seed(&mut after);
    let deep = after.depth();
    let before = set.work().counters().paged_spine();
    let mut read = Vec::new();
    after.changes(&set, |k| read.push(k));
    let visited = set.work().counters().paged_spine() - before;
    let most = 4 * 33 * deep as u64;
    eprintln!(
        "{} keys, depth {depth} to {deep}: {visited} nodes visited, at most {most}",
        set.len()
    );
    match read == [(key / 2) & !1, key] && visited <= most {
        true => Ok(visited),
        false => Err(format!(
            "at {} keys the changes read {read:?} visiting {visited} nodes, past {most}",
            set.len()
        )),
    }
}

#[cfg(debug_assertions)]
#[test]
fn the_changes_past_a_root_split_visit_the_written_paths_at_two_depths() {
    for depth in [2, 3] {
        split_changes(depth, |_| {}).unwrap();
    }
}

/// The nodes a range of 200 keys enters, from a key in the middle: one
/// search, then each leaf once and what lies between leaves, at most twice a
/// leaf.
#[cfg(debug_assertions)]
fn ranged(n: u32, seed: impl Fn(&mut PagedMap<u32, u32>)) -> Result<u64, String> {
    let mut map = PagedMap::new();
    seed(&mut map);
    for key in 0..n {
        map.insert(2 * key, key);
    }
    let work = map.directory_work();
    let before = work.counters().paged_spine();
    let read = map.range(&n).take(200).count();
    let visited = work.counters().paged_spine() - before;
    let leaves = 200 / 16 + 2;
    let most = (map.depth() + 2 * leaves) as u64;
    eprintln!("{n} entries: a range of {read} entered {visited} nodes, at most {most}");
    match read == 200 && visited <= most {
        true => Ok(visited),
        false => Err(format!(
            "at {n} entries a range of {read} entered {visited} nodes, past {most}"
        )),
    }
}

#[cfg(debug_assertions)]
#[test]
fn a_range_enters_each_leaf_once_at_1_000_and_8_000() {
    for n in [1_000, 8_000] {
        ranged(n, |_| {}).unwrap();
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_changes_that_descend_both_heights_at_once_are_refused() {
    let why =
        split_changes(3, |s| s.inject(exact_game_core::MapFault::ChangesUnaligned)).unwrap_err();
    eprintln!("refused: {why}");
    assert!(why.contains("nodes, past"), "{why}");
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_range_that_searches_from_the_root_at_each_leaf_is_refused() {
    let why = ranged(1_000, |m| {
        m.inject(exact_game_core::MapFault::RangeSeeksEachLeaf)
    })
    .unwrap_err();
    eprintln!("refused: {why}");
    assert!(why.contains("nodes, past"), "{why}");
}
