#![forbid(unsafe_code)]
mod common;
use exact_layout::{Display, SolverRegistry};
fn main() {
    let mut r = SolverRegistry::new(exact_layout_block::block_factory);
    exact_layout_block::register_block(&mut r);

    common::run(r, &[Display::Block]);
}
