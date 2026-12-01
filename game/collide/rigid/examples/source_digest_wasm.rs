//! The digest of the fixed script, for a host that loads this as a module
//! (`scripts/digest-wasm.mjs`).

#[path = "../tests/common/script.rs"]
mod script;

#[no_mangle]
pub extern "C" fn source_digest() -> u64 {
    script::digest(&[])
}
