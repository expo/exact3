#[path = "shared/minimal.rs"]
mod minimal;
fn main() {
    minimal::run(exact_js_quickjs::Module::compile_linked_fixture())
}
