//! Hello with the data adapter and stateful mount selected.
mod product;

fn main() {
    const LINKS: exact_core_plan::Links = include!(concat!(env!("OUT_DIR"), "/hello.links.rs"));
    product::open::<
        true,
        { exact_core_engine::edits(&LINKS) },
        { exact_core_engine::routes(&LINKS) },
        { LINKS.selection() | exact_core_plan::STATEFUL },
    >(
        include_bytes!(concat!(env!("OUT_DIR"), "/hello.plan")),
        LINKS,
    );
}
