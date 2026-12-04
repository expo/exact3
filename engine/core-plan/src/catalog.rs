#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::vocab::no_std_prelude::*;
use exact_plan::Plan;
include!(concat!(env!("OUT_DIR"), "/catalog.rs"));

/// A schema row and its enum value form one admission key.
#[inline(never)]
pub(super) fn qualified(prefix: &str, value: &str) -> String {
    let mut name = String::with_capacity(prefix.len() + value.len());
    name.push_str(prefix);
    name.push_str(value);
    name
}

pub fn name(rows: &[(u16, &'static str)], id: u16) -> Option<&'static str> {
    rows.binary_search_by_key(&id, |row| row.0)
        .ok()
        .map(|i| rows[i].1)
}
