//! What a tally sums: a number for one cell and what it holds.

/// A number of a cell and of a value in it, each mixed through all 64 bits
/// before the other enters, so that neither a change of place nor a change
/// of value is another's. A tally is the wrapping sum of the marks of what
/// a source holds: one write moves it by the marks it changes, and two
/// sources with one tally hold the same but by chance in 2^64.
pub(crate) fn mark(cell: [i32; 2], value: u32) -> u64 {
    let cell = u64::from(cell[0] as u32) << 32 | u64::from(cell[1] as u32);
    mix(mix(cell) ^ u64::from(value))
}

fn mix(v: u64) -> u64 {
    let mut z = v.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ z >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ z >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ z >> 31
}

#[cfg(test)]
mod tests {
    use super::mark;

    #[test]
    fn a_mark_is_of_its_cell_and_its_value_apart() {
        let mut marks = Vec::new();
        for cell in (-8..8).flat_map(|x| (-8..8).map(move |y| [x, y])) {
            marks.extend((0..4).map(|value| mark(cell, value)));
        }
        marks.sort_unstable();
        marks.dedup();
        assert_eq!(marks.len(), 16 * 16 * 4);
        // A value moved to the next cell, and a cell moved to the next value.
        assert_ne!(mark([3, 4], 2), mark([3, 5], 1));
        assert_ne!(
            mark([3, 4], 2).wrapping_add(mark([3, 5], 1)),
            mark([3, 4], 1).wrapping_add(mark([3, 5], 2))
        );
    }
}
