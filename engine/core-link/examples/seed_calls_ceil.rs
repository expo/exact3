//! A seeded product: the calls plan's emitted links with the step of one more standard
//! function held, which no plan calls. The byte checks must refuse it by that function.
#[path = "../tests/fixtures/products/run.rs"]
mod run;
static UNCALLED: exact_core_eval::Step = exact_core_eval::Step {
    run: exact_core_eval::calls::ceil,
    pc: 0,
    operand: 1,
};
fn main() {
    std::hint::black_box(&UNCALLED);
    run::product!(include!("../tests/fixtures/products/calls.expr"));
}
