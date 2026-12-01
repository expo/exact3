//! Hello with unused border, computed-style and paint-table entries.
mod product;

fn main() {
    const BASE: exact_core_plan::Links = include!(concat!(env!("OUT_DIR"), "/hello.links.rs"));
    const LINKS: exact_core_plan::Links = exact_core_plan::Links {
        property_words: true,
        styles: Some(&exact_core_plan::StyleUnit {
            borders: Some(exact_core_plan::read_border),
            bind: Some(exact_core_plan::bind_style),
            paint: Some(&exact_core_plan::paint::FIXED),
            ..exact_core_plan::SCALAR_STYLES
        }),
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
