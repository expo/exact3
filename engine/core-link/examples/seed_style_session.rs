//! A static styled plan with the evaluator and stateful mount linked.
#[path = "../tests/fixtures/products/run.rs"]
mod run;
fn main() {
    run::product!(exact_core_plan::Links {
        run: Some(exact_core_eval::run),
        ..include!("../tests/fixtures/products/style.expr")
    });
}
