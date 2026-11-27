//! Test262 over the Rust VM: `verify`, `run`, `sample` (see `exact_js_test262::cli`).
fn main() {
    exact_js_test262::cli::main_for(&exact_js_test262::rust_vm::RustVm);
}
