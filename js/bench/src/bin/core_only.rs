#![forbid(unsafe_code)]
mod support;
use exact_js_vm::Realm;
use exact_js_vm_api::JsRealm;
// EXJS main: LoadInt, Return.
const BYTECODE: &[u8] = &[
    69, 88, 74, 83, 1, 0, 0, 0, 2, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0,
    0, 0, 1, 0, 0, 0, 4, 0, 0, 0, 109, 97, 105, 110, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 5, 0, 0, 0, 1, 0, 42, 29, 0,
];
fn main() {
    support::run(Realm::new(Default::default(), Default::default()), BYTECODE)
}
