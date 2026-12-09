//! Test262 ES2024 conformance over `ibex3` (unlocked, excluding intl402/annexB/post-ES2024).
fn main() {
    exact_js_test262::cli::main_for(&exact_js_test262::ibex3::Ibex3Es2024);
}
