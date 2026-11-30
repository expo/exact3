//! The counting sorts give the comparison sort's order.
use super::*;

struct Mix(u64);
impl Mix {
    fn below(&mut self, n: u32) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 33) % u64::from(n)) as u32
    }
}

fn pairs(m: &mut Mix, len: usize, indices: u32) -> Vec<Pair> {
    (0..len)
        .map(|_| {
            let (a, b) = (m.below(indices), m.below(indices));
            let key = |index| EntityKey {
                index,
                generation: 1 + index % 3,
            };
            Pair {
                low: key(a.min(b)),
                high: key(a.max(b)),
            }
        })
        .collect()
}

#[test]
fn counted_pairs_sort_and_deduplicate_as_the_comparison_sort() {
    let mut m = Mix(7);
    let (mut tmp, mut counts) = (Vec::new(), Vec::new());
    // Short, dense, sparse and repeated candidate lists.
    for (len, indices) in [
        (40, 16),
        (500, 300),
        (500, 100_000),
        (2000, 64),
        (3000, 6000),
    ] {
        let items = pairs(&mut m, len, indices);
        let mut sorted = items.clone();
        sort_unique(&mut sorted);
        let mut counted = items;
        sort_unique_pairs(&mut counted, &mut tmp, &mut counts);
        assert!(counted == sorted, "{len} pairs over {indices} indices");
    }
}

#[test]
fn counted_indices_keep_the_order_of_equal_keys() {
    let mut m = Mix(11);
    let keys: Vec<usize> = (0..1000).map(|_| m.below(37) as usize).collect();
    let key = |i: usize| keys[i];
    let (mut counts, mut once, mut twice) = (Vec::new(), Vec::new(), Vec::new());
    counting_sort_indices(&mut counts, 37, None, keys.len(), &key, &mut once);
    let mut expected: Vec<usize> = (0..keys.len()).collect();
    expected.sort_by_key(|&i| keys[i]);
    assert_eq!(once, expected);
    let reversed: Vec<usize> = (0..keys.len()).rev().collect();
    counting_sort_indices(
        &mut counts,
        37,
        Some(&reversed),
        keys.len(),
        &key,
        &mut twice,
    );
    let mut expected = reversed.clone();
    expected.sort_by_key(|&i| keys[i]);
    assert_eq!(twice, expected);
}

/// The counting pass takes pairs whose largest index is below its bin cap and
/// dense in their count, and whose count its counters hold; any other list
/// goes to the comparison sort before a bin count is formed.
#[test]
fn pair_bins_are_checked_before_they_are_counted() {
    assert_eq!(pair_bins(u32::MAX, 65), None);
    assert_eq!(pair_bins(16384, 1 << 20), None);
    assert_eq!(pair_bins(16383, 1 << 20), Some(16384));
    assert_eq!(pair_bins(100, 25), None);
    assert_eq!(pair_bins(99, 25), Some(100));
    assert_eq!(pair_bins(10, usize::MAX), None);
    if let Some(n) = (u32::MAX as usize).checked_add(1) {
        assert_eq!(pair_bins(10, n), None, "counters of u32 hold the count");
    }
    let mut m = Mix(5);
    let mut items: Vec<Pair> = (0..65)
        .map(|_| Pair {
            low: EntityKey {
                index: m.below(40),
                generation: 0,
            },
            high: EntityKey {
                index: 40 + m.below(40),
                generation: 0,
            },
        })
        .collect();
    items[7].high.index = u32::MAX;
    let mut sorted = items.clone();
    sort_unique(&mut sorted);
    sort_unique_pairs(&mut items, &mut Vec::new(), &mut Vec::new());
    assert!(
        items == sorted,
        "the largest index sorts as the comparison does"
    );
}
