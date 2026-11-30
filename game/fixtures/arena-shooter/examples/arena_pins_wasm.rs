#[path = "../tests/support/mod.rs"]
mod support;

/// Six consecutive little-endian digests. The caller releases the instance after reading them.
#[no_mangle]
pub extern "C" fn arena_pins() -> *const [u64; 6] {
    Box::into_raw(Box::new(support::histories::histories(|_| {})))
}
