//! A seeded product: the style plan's emitted links with the admission table's `guards`
//! block selected, which its plan has no guard for. The link-map check must refuse it.
#[path = "../tests/fixtures/products/run.rs"]
mod run;
const STYLE: exact_core_plan::Links = include!("../tests/fixtures/products/style.expr");
fn main() {
    run::product!(exact_core_plan::Links {
        property_mask: STYLE.property_mask | exact_core_plan::GUARD_CALLS,
        ..STYLE
    });
}
