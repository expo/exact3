//! A product whose text names a text style, with no router.
mod product;

fn main() {
    const LINKS: exact_core_plan::Links = include!(concat!(env!("OUT_DIR"), "/named.with.rs"));
    product::open::<
        { LINKS.data.is_some() },
        { exact_core_engine::edits(&LINKS) },
        { exact_core_engine::routes(&LINKS) },
        { LINKS.selection() },
    >(
        include_bytes!(concat!(env!("OUT_DIR"), "/named.plan")),
        LINKS,
    );
}
