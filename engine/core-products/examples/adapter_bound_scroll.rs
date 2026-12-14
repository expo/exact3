//! A bound horizontal scroll view with no lists.
mod product;

fn main() {
    const LINKS: exact_core_plan::Links =
        include!(concat!(env!("OUT_DIR"), "/bound-overflow.with.rs"));
    product::open::<
        { LINKS.data.is_some() },
        { exact_core_engine::edits(&LINKS) },
        { exact_core_engine::routes(&LINKS) },
        { LINKS.selection() },
    >(
        include_bytes!(concat!(env!("OUT_DIR"), "/bound-overflow.plan")),
        LINKS,
    );
}
