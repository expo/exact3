//! A generated native product with one opacity declaration.
mod product;

fn main() {
    const LINKS: exact_core_plan::Links =
        include!(concat!(env!("OUT_DIR"), "/opacity-only.links.rs"));
    product::open::<
        { LINKS.data.is_some() },
        { exact_core_engine::edits(&LINKS) },
        { exact_core_engine::routes(&LINKS) },
        { LINKS.selection() },
    >(
        include_bytes!(concat!(env!("OUT_DIR"), "/opacity-only.plan")),
        LINKS,
    );
}
