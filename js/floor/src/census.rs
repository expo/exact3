//! The names of `js/vm`'s built-in members, so that a member the floor
//! lacks is refused where `js/vm` has it, rather than read as absent: a
//! table, one `group.name` a line (`group.@@name` for a well-known
//! symbol's, and `group.@@name=text` where its value is text), which the
//! test `census` holds equal to what a `js/vm` realm with every unit has.
use std::collections::HashSet;

pub const TABLE: &str = include_str!("census.txt");

/// `group.name` for every built-in member `js/vm` has with every unit.
pub fn vm_member_names() -> HashSet<Vec<u8>> {
    TABLE.lines().map(|l| l.as_bytes().to_vec()).collect()
}
