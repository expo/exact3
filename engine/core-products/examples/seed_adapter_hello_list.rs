//! A product that selects list support without a list.
mod product;

fn main() {
    const BASE: exact_core_plan::Links = include!(concat!(env!("OUT_DIR"), "/hello.links.rs"));
    const LINKS: exact_core_plan::Links = exact_core_plan::Links {
        property_mask: BASE.property_mask | exact_core_plan::LISTS | exact_core_plan::WINDOWS,
        ..BASE
    };
    product::open::<
        { LINKS.data.is_some() },
        { exact_core_engine::edits(&LINKS) },
        { exact_core_engine::routes(&LINKS) },
        { LINKS.selection() },
    >(
        include_bytes!(concat!(env!("OUT_DIR"), "/hello.plan")),
        LINKS,
    );
}
