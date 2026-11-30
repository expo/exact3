//! A seeded product: the calls plan's emitted links with the `filter` step held, which no
//! body of its plan uses. The byte checks must refuse it by that step.
#[path = "../tests/fixtures/products/run.rs"]
mod run;
static UNUSED: exact_core_eval::Step = exact_core_eval::Step {
    run: exact_core_eval::op::filter,
    pc: 0,
    operand: 1,
};
fn main() {
    std::hint::black_box(&UNUSED);
    run::product!(include!("../tests/fixtures/products/calls.expr"));
}
