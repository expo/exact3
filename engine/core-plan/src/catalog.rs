use exact_plan::Plan;
include!(concat!(env!("OUT_DIR"), "/catalog.rs"));

pub fn name(rows: &[(u16, &'static str)], id: u16) -> Option<&'static str> {
    rows.binary_search_by_key(&id, |row| row.0)
        .ok()
        .map(|i| rows[i].1)
}
