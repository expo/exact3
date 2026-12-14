//! A block panel selected by matching an optional root slot.
mod product;

fn main() {
    const LINKS: exact_core_plan::Links =
        include!(concat!(env!("OUT_DIR"), "/block-option.with.rs"));
    product::open::<
        { LINKS.data.is_some() },
        { exact_core_engine::edits(&LINKS) },
        { exact_core_engine::routes(&LINKS) },
        { LINKS.selection() },
    >(
        include_bytes!(concat!(env!("OUT_DIR"), "/block-option.plan")),
        LINKS,
    );
}
