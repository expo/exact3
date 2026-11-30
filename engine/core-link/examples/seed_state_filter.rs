//! A seeded product: the state plan's emitted links with the `filter` step held, which no
//! body of its plan uses. Beside the calls product seeded alike, the bytes between the
//! two hide the step; each product's own comparison of steps must refuse it.
#[path = "../tests/fixtures/products/run.rs"]
mod run;
static UNUSED: exact_core_eval::Step = exact_core_eval::Step {
    run: exact_core_eval::op::filter,
    pc: 0,
    operand: 1,
};
fn main() {
    std::hint::black_box(&UNUSED);
    run::product!(include!("../tests/fixtures/body.expr"));
}
