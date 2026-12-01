//! The shape probe's vector compare against the same search a key at a
//! time: the first index of a key in lists of every padded length, with the
//! key at every place, repeated, and absent.
use exact_js_floor::heap::{find_each, find_listed};

#[test]
fn the_vector_compare_finds_what_the_scalar_search_finds() {
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    let mut draw = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 40) as u32 % 24
    };
    let mut compared = 0;
    for len in (4..=32).step_by(4) {
        for _ in 0..200 {
            let keys: Vec<u32> = (0..len).map(|_| draw()).collect();
            for atom in 0..25 {
                assert_eq!(
                    find_listed(&keys, atom),
                    find_each(&keys, atom),
                    "{keys:?} {atom}"
                );
                compared += 1;
            }
        }
    }
    assert!(compared > 0);
}

/// The search a key at a time refuses a seeded fault the vector form could
/// have: answering the last match rather than the first.
#[test]
fn a_last_match_is_not_the_first() {
    let keys = [7, 3, 7, 9];
    let last = keys.iter().rposition(|&k| k == 7);
    assert_ne!(find_listed(&keys, 7), last);
    assert_eq!(find_listed(&keys, 7), Some(0));
}
