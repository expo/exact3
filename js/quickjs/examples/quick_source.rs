#[path = "shared/minimal.rs"]
mod minimal;
use exact_js_quickjs::Realm;
use exact_js_vm_api::JsRealm;
fn main() {
    minimal::run(Realm::verify_bytecode(include_bytes!("../build/minimal.mjs")).unwrap());
}
