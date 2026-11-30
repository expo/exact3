//! Verifies generated bodies at the limits the bytecode format admits (LLP
//! 1189): the most registers with very many suspension points, and bodies
//! whose liveness converges slowest. `tests/limits_wasm32.rs` builds this
//! for wasm32 and reads the memory it grew to.
#[path = "../tests/support/limit_bodies.rs"]
mod limit_bodies;
use exact_js_vm::Realm;
use exact_js_vm_api::JsRealm;

fn main() {
    for (registers, points) in [(40_000, 32_768), (65_535, 32_768)] {
        Realm::verify_bytecode(&limit_bodies::suspending(registers, points)).unwrap();
    }
    for (jumps, handlers) in [(262_144, 0), (65_536, 32_768)] {
        Realm::verify_bytecode(&limit_bodies::chained(jumps, handlers)).unwrap();
    }
}
