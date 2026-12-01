//! Ranges of cells: what a window asks of a grid, counted before it is read.

use crate::{Budget, Charge, Fault, Faults, SourceError};
use exact_game_core::Entity;

/// The cells from `first` to `last`, both included, on a grid's two axes. A
/// range whose last is before its first on either axis is empty.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cells {
    pub first: [i32; 2],
    pub last: [i32; 2],
}

impl Cells {
    /// No cell.
    pub const EMPTY: Cells = Cells {
        first: [0, 0],
        last: [-1, -1],
    };

    fn along(self, axis: usize) -> u64 {
        (i64::from(self.last[axis]) - i64::from(self.first[axis]) + 1).max(0) as u64
    }

    pub fn is_empty(self) -> bool {
        self.along(0) == 0 || self.along(1) == 0
    }

    /// How many cells it names: what listing it is charged.
    pub fn count(self) -> u128 {
        u128::from(self.along(0)) * u128::from(self.along(1))
    }

    /// Whether no two features of its cells have one name
    /// ([`crate::PartFeature`]): it has at most 8,191 cells on each axis, so
    /// the grid lines its cells stand between are 8,192 or fewer.
    pub fn names_apart(self) -> bool {
        self.along(0) < 8_192 && self.along(1) < 8_192
    }

    /// The range as two that share no cell and together are it, cut across
    /// its longer axis; none where it has one cell or fewer. Each half names
    /// fewer cells than the whole, so halving ends.
    pub fn halves(self) -> Option<[Cells; 2]> {
        self.halves_with(Faults::NONE)
    }

    #[doc(hidden)]
    pub fn halves_with(self, faults: Faults) -> Option<[Cells; 2]> {
        if self.count() <= 1 {
            return None;
        }
        let axis = usize::from(self.along(1) > self.along(0));
        let mid = (i64::from(self.first[axis]) + i64::from(self.last[axis])).div_euclid(2) as i32;
        let (mut low, mut high) = (self, self);
        low.last[axis] = mid + i32::from(faults.has(Fault::HalvesShare));
        high.first[axis] = mid + 1;
        Some([low, high])
    }
}

/// Charges a listing of `ranges`: a visit for each cell of each, repeats
/// included.
pub(crate) fn admit(
    ranges: &[Cells],
    owner: Entity,
    budget: &mut Budget,
) -> Result<(), SourceError> {
    let needed = ranges
        .iter()
        .fold(0u128, |n, r| n.saturating_add(r.count()));
    budget.charge(owner, Charge::Visits, needed)
}

/// Calls `each` with each cell of the union of `ranges` once, by its first
/// coordinate and then its second: part order. The work is that of the cells
/// the ranges name, repeats included, whatever their number.
pub(crate) fn merged(ranges: &[Cells], faults: Faults, mut each: impl FnMut([i32; 2])) {
    let mut waiting: Vec<Cells> = ranges.iter().copied().filter(|r| !r.is_empty()).collect();
    if faults.has(Fault::Unmerged) {
        for r in waiting {
            for x in r.first[0]..=r.last[0] {
                (r.first[1]..=r.last[1]).for_each(|y| each([x, y]));
            }
        }
        return;
    }
    waiting.sort_unstable_by_key(|r| (r.first, r.last));
    let (mut open, mut spans): (Vec<Cells>, Vec<[i32; 2]>) = (Vec::new(), Vec::new());
    let (mut next, mut x) = (0, i64::MIN);
    loop {
        open.retain(|r| i64::from(r.last[0]) >= x);
        if open.is_empty() {
            match waiting.get(next) {
                Some(r) => x = x.max(i64::from(r.first[0])),
                None => return,
            }
        }
        while let Some(r) = waiting.get(next).filter(|r| i64::from(r.first[0]) <= x) {
            open.push(*r);
            next += 1;
        }
        // The columns from `x` to `end` cross the same ranges.
        let ends = open.iter().map(|r| i64::from(r.last[0]));
        let starts = waiting.get(next).map(|r| i64::from(r.first[0]) - 1);
        let end = ends.chain(starts).min().expect("an open range");
        spans.clear();
        spans.extend(open.iter().map(|r| [r.first[1], r.last[1]]));
        spans.sort_unstable();
        let mut kept = 0;
        for i in 1..spans.len() {
            if i64::from(spans[i][0]) <= i64::from(spans[kept][1]) + 1 {
                spans[kept][1] = spans[kept][1].max(spans[i][1]);
            } else {
                kept += 1;
                spans[kept] = spans[i];
            }
        }
        spans.truncate(kept + 1);
        for column in x..=end {
            for span in &spans {
                (span[0]..=span[1]).for_each(|y| each([column as i32, y]));
            }
        }
        x = end + 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn range(first: [i32; 2], last: [i32; 2]) -> Cells {
        Cells { first, last }
    }

    /// Halves share no cell, lose none, and halving ends at single cells.
    fn halving(faults: Faults) -> bool {
        let whole = range([-3, i32::MIN], [4, i32::MAX]);
        let [low, high] = whole.halves_with(faults).unwrap();
        let apart = (low.last[1], high.first[1]) == (-1, 0);
        let smaller = low.count() < whole.count() && high.count() < whole.count();
        if !apart || !smaller || low.count() + high.count() != whole.count() {
            return false;
        }
        let mut pieces = vec![range([0, 0], [4, 2])];
        while let Some(at) = pieces.iter().position(|p| p.count() > 1) {
            let [a, b] = pieces.swap_remove(at).halves_with(faults).unwrap();
            pieces.extend([a, b]);
        }
        let mut cells: Vec<_> = pieces.iter().map(|p| p.first).collect();
        cells.sort_unstable();
        let mut all = Vec::new();
        merged(&[range([0, 0], [4, 2])], Faults::NONE, |c| all.push(c));
        cells == all
    }

    #[test]
    fn halving_shares_no_cell_loses_none_and_ends() {
        assert!(halving(Faults::NONE));
        assert_eq!(range([7, 7], [7, 7]).halves(), None);
        assert_eq!(Cells::EMPTY.halves(), None);
    }

    #[cfg(debug_assertions)]
    #[test]
    fn seeded_halves_that_share_their_middle_count_a_cell_twice() {
        assert!(!halving(Faults::of(&[Fault::HalvesShare])));
    }

    #[test]
    fn overlapping_ranges_list_each_cell_once_in_part_order() {
        let ranges = [
            range([2, 0], [5, 3]),
            range([0, 2], [3, 6]),
            Cells::EMPTY,
            range([3, 5], [3, 9]),
            range([8, 1], [8, 1]),
            range([2, 0], [5, 3]),
        ];
        let mut got = Vec::new();
        merged(&ranges, Faults::NONE, |c| got.push(c));
        let mut want: Vec<[i32; 2]> = Vec::new();
        for r in ranges.iter().filter(|r| !r.is_empty()) {
            for x in r.first[0]..=r.last[0] {
                want.extend((r.first[1]..=r.last[1]).map(|y| [x, y]));
            }
        }
        want.sort_unstable();
        want.dedup();
        assert_eq!(got, want);
        let edge = [range([i32::MAX, i32::MAX], [i32::MAX, i32::MAX])];
        let mut last = Vec::new();
        merged(&edge, Faults::NONE, |c| last.push(c));
        assert_eq!(last, [[i32::MAX, i32::MAX]]);
    }

    #[cfg(debug_assertions)]
    #[test]
    fn seeded_unmerged_ranges_repeat_a_cell() {
        let ranges = [range([0, 0], [1, 1]), range([1, 1], [2, 2])];
        let mut got = Vec::new();
        merged(&ranges, Faults::of(&[Fault::Unmerged]), |c| got.push(c));
        assert_eq!(got.iter().filter(|c| **c == [1, 1]).count(), 2);
    }
}
