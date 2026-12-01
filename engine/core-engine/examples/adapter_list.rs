//! A generated product with a keyed row window and an end handler.
mod product;

fn main() {
    const LINKS: exact_core_plan::Links = include!(concat!(env!("OUT_DIR"), "/list.links.rs"));
    product::open::<
        { LINKS.data.is_some() },
        { exact_core_engine::edits(&LINKS) },
        { exact_core_engine::routes(&LINKS) },
        { LINKS.selection() },
    >(
        include_bytes!(concat!(env!("OUT_DIR"), "/list.plan")),
        LINKS,
    );
}
