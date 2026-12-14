#![forbid(unsafe_code)]
use exact_game_core::{data, PagedMap};
use std::collections::BTreeMap;
fn equal(a: &PagedMap<u32, f32>, b: &PagedMap<u32, f32>) -> bool {
    a == b
}
fn changes(a: &PagedMap<u32, f32>, b: &PagedMap<u32, f32>) -> Vec<u32> {
    let mut out = Vec::new();
    a.changes(b, |key| out.push(key));
    out
}
fn random(seed: &mut u64) -> u32 {
    *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
    (*seed >> 32) as u32
}
fn history(seed: u64, mutate: impl FnOnce(&mut PagedMap<u32, f32>)) {
    let mut rng = seed;
    let mut a = PagedMap::new();
    let mut b = PagedMap::new();
    let value = |i| if i == 7 { f32::NAN } else { i as f32 };
    for key in 0..80 {
        a.insert(key, value(key));
    }
    for key in (0..80).rev() {
        b.insert(key, value(key));
    }
    let mut held = Vec::new();
    for _ in 0..200 {
        let key = random(&mut rng) % 80;
        if random(&mut rng).is_multiple_of(3) {
            held.push((a.clone(), b.clone()));
        }
        a.remove(&key);
        a.insert(key, value(key));
        b.insert(key, -1.0);
        b.insert(key, value(key));
        if !held.is_empty() && random(&mut rng).is_multiple_of(2) {
            held.pop();
        }
    }
    let mut a: PagedMap<u32, f32> = data::decode(&data::encode(&a)).unwrap();
    let b = b.clone();
    mutate(&mut a);
    assert!(equal(&a, &b) && equal(&b, &a), "map history seed={seed}");
    assert!(
        changes(&a, &b).is_empty() && changes(&b, &a).is_empty(),
        "map changes seed={seed}"
    );
}
#[test]
fn two_hundred_map_histories_hide_slots_and_checkpoints() {
    for seed in 0..200 {
        history(seed, |_| {});
    }
}
#[test]
fn two_hundred_map_pairs_match_the_plain_difference() {
    for seed in 0..200 {
        let mut rng = seed;
        let mut base = PagedMap::new();
        for key in 0..600 {
            base.insert(key, if key == 7 { f32::NAN } else { key as f32 });
        }
        let mut a = base.clone();
        let mut b = base.clone();
        for map in [&mut a, &mut b] {
            for _ in 0..80 {
                let key = random(&mut rng) % 640;
                match random(&mut rng) % 3 {
                    0 => {
                        map.remove(&key);
                    }
                    1 => {
                        map.insert(key, random(&mut rng) as f32);
                    }
                    _ => {
                        if let Some(old) = map.remove(&key) {
                            map.insert(key, old);
                        }
                    }
                }
            }
            map.insert(7, f32::NAN);
            map.insert(8, -1.0);
            map.insert(8, 8.0);
        }
        let model = |v: &PagedMap<u32, f32>| {
            v.iter()
                .map(|(k, v)| (*k, data::encode(v)))
                .collect::<BTreeMap<_, _>>()
        };
        let (ma, mb) = (model(&a), model(&b));
        let expected: Vec<_> = (0..640).filter(|k| ma.get(k) != mb.get(k)).collect();
        assert_eq!(changes(&a, &b), expected, "map pair seed={seed}");
        assert_eq!(changes(&b, &a), expected, "reverse map pair seed={seed}");
    }
}

#[test]
#[cfg(all(debug_assertions, not(miri)))]
fn seeded_identity_and_marks_are_refused_by_history_laws() {
    for fault in [
        exact_game_core::MapFault::IdentityEq,
        exact_game_core::MapFault::MarkChanges,
    ] {
        assert!(std::panic::catch_unwind(|| history(0, |a| a.inject(fault))).is_err());
    }
}

#[cfg(debug_assertions)]
fn moved_key(seed: bool) {
    let mut map = PagedMap::new();
    for key in [9, 1, 7] {
        map.insert(key, key as f32);
    }
    let before = map.clone();
    map.remove(&9);
    map.insert(9, 9.0);
    if seed {
        map.inject(exact_game_core::MapFault::TouchedSlots);
    }
    assert!(
        changes(&map, &before).is_empty(),
        "moving an unchanged key has no difference"
    );
    map.insert(1, -1.0);
    assert_eq!(changes(&map, &before), [1]);
}
#[test]
#[cfg(debug_assertions)]
fn seeded_touched_slot_keys_are_refused() {
    moved_key(false);
    assert!(std::panic::catch_unwind(|| moved_key(true)).is_err());
}
#[cfg(debug_assertions)]
fn cost(n: u32, seed: bool) {
    let mut before = PagedMap::new();
    for key in 0..n {
        before.insert(key, key as f32);
    }
    let mut after = before.clone();
    for k in 0..8 {
        after.insert(k * (n / 8), -1.0);
    }
    if seed {
        after.inject(exact_game_core::MapFault::WalkAll);
    }
    let work = after.work();
    work.reset();
    let expected: Vec<_> = (0..8).map(|k| k * (n / 8)).collect();
    assert_eq!(changes(&after, &before), expected);
    // Eight candidate pages plus eight key-value comparisons, at most 32 children per depth.
    let depth = if n <= 16384 { 1 } else { 2 };
    let c = work.counters();
    eprintln!(
        "map comparison n={n} k=8 pages={} rows={}",
        c.mark_pages_probed(),
        c.row_marks_probed()
    );
    assert!(c.mark_pages_probed() <= 1 + 8 * 32 * depth && c.row_marks_probed() <= 8 * 512 + 8);
    work.reset();
    assert!(!equal(&after, &before));
    assert!(
        work.counters().mark_pages_probed() <= 1 + 8 * 32 * depth
            && work.counters().row_marks_probed() <= 8 * 512 + 8
    );
    work.reset();
    assert!(equal(&after, &after.clone()));
    assert_eq!(work.counters().mark_pages_probed(), 1);
    assert_eq!(work.counters().row_marks_probed(), 0);
}
#[test]
#[cfg(debug_assertions)]
fn map_sharing_bounds_work_at_eightfold_sizes_and_refuses_full_walk() {
    for n in [4096, 32768] {
        cost(n, false);
    }
    assert!(std::panic::catch_unwind(|| cost(32768, true)).is_err());
}

/// A key whose order reads `id` alone while its encoding holds `label` too.
#[derive(Clone, Copy, Debug, exact_game_core::Data)]
struct Labelled {
    id: u32,
    label: u32,
}
impl PartialEq for Labelled {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}
impl Eq for Labelled {}
impl PartialOrd for Labelled {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Labelled {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.id.cmp(&other.id)
    }
}
/// A key as a difference holds it: decimal text, or in a delivery the hex of its
/// little-endian bytes.
#[allow(unexpected_cfgs)]
fn held(key: u32) -> String {
    if cfg!(any(
        exact_delivery_refusals,
        all(target_arch = "wasm32", not(debug_assertions))
    )) {
        key.to_le_bytes()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    } else {
        key.to_string()
    }
}
fn labelled(id: u32, label: u32) -> Labelled {
    Labelled { id, label }
}

#[test]
fn set_changes_keep_the_stored_key_even_when_its_order_is_unchanged() {
    let (mut now, mut before) = (PagedMap::new(), PagedMap::new());
    for id in 0..80 {
        before.insert(labelled(id, 0), ());
    }
    for id in (1..81).rev() {
        now.insert(labelled(id, u32::from(id == 32)), ());
    }
    assert_eq!(stored(&now, &before), [(0, 0), (32, 1), (80, 0)]);
    assert_eq!(stored(&before, &now), [(0, 0), (32, 0), (80, 0)]);
}

fn stored<V: data::Data + Copy + 'static>(
    a: &PagedMap<Labelled, V>,
    b: &PagedMap<Labelled, V>,
) -> Vec<(u32, u32)> {
    let mut out = Vec::new();
    a.changes(b, |key| out.push((key.id, key.label)));
    out
}

/// A map's contents are its stored keys and values as a save writes them: a key
/// replaced by one its order calls equal is a difference, shared pages or not.
#[test]
fn a_key_is_compared_as_it_is_stored() {
    for route in ["shared", "built apart", "loaded"] {
        let mut before = PagedMap::new();
        before.insert(labelled(1, 10), 7.0f32);
        before.insert(labelled(2, 0), 8.0);
        let mut now = match route {
            "shared" => before.clone(),
            "built apart" => {
                let mut map = PagedMap::new();
                map.insert(labelled(2, 0), 8.0f32);
                map.insert(labelled(1, 10), 7.0);
                map
            }
            _ => data::decode(&data::encode(&before)).unwrap(),
        };
        assert!(now == before && stored(&now, &before).is_empty(), "{route}");
        // An insert over a stored key writes its value and keeps the key.
        now.insert(labelled(1, 99), 7.0);
        assert!(now == before, "{route}: the stored key stays");
        assert_eq!(data::encode(&now), data::encode(&before), "{route}");
        now.remove(&labelled(1, 0));
        now.insert(labelled(1, 20), 7.0);
        assert_ne!(data::encode(&now), data::encode(&before), "{route}");
        assert!(now != before && before != now, "{route}: equal by `==`");
        assert_eq!(stored(&now, &before), [(1, 20)], "{route}");
        assert_eq!(stored(&before, &now), [(1, 10)], "{route}");
        let difference = now.first_difference(&before, vec![]).expect(route);
        assert!(
            difference.a.contains(&held(20)) && difference.b.contains(&held(10)),
            "{route}: {} | {}",
            difference.a,
            difference.b
        );
    }
}
