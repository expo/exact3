//! The state plan with the unused column link.
#[path = "../tests/fixtures/products/run.rs"]
mod run;
fn main() {
    run::product!(exact_core_plan::Links {
        columns: Some(&exact_core_plan::COLUMNS),
        ..include!("../tests/fixtures/body.expr")
    });
}
