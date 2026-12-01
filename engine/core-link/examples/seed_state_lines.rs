//! A seeded product: the state plan's emitted links, and one function of the solvers'
//! interface its plan does not use, the hash of a block's lines. The link-map check
//! must refuse it by the product's bound on the interface.
#[path = "../tests/fixtures/products/run.rs"]
mod run;
fn main() {
    let hash: fn(&[exact_layout::LineRecord]) -> exact_layout::LinesHash =
        exact_layout::LinesHash::of;
    std::hint::black_box(hash);
    run::product!(include!("../tests/fixtures/body.expr"));
}
