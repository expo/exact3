//! A seeded product: the calls plan's emitted links with the dynamic resolver held, and
//! through its two tables every step the evaluator exports. The byte checks must refuse
//! it by each step no body of its plan uses.
#[path = "../tests/fixtures/products/run.rs"]
mod run;
type Resolver = fn(&[u8]) -> Result<Vec<exact_core_eval::Step>, String>;
fn main() {
    std::hint::black_box(exact_core_eval::lower as Resolver);
    run::product!(include!("../tests/fixtures/products/calls.expr"));
}
