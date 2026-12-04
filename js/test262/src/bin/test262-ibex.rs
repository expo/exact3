//! Test262 over `ibex3` (hardened profile): `verify`, `run`, `run-sample`, `sample`
//! (see `exact_js_test262::cli`).
fn main() {
    exact_js_test262::cli::main_for(&exact_js_test262::ibex::IbexEngine);
}
