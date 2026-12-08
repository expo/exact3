//! The accessibility publisher selection flags on the Apple C ABI registry.
use crate::links::Registry;
use std::ffi::c_void;

/// # Safety
/// Selection is live and exclusive, before transfer to create.
#[no_mangle]
pub unsafe extern "C" fn exact_links_accessibility_walk(raw: *mut c_void) {
    (*raw.cast::<Registry>()).accessible = true;
}

/// # Safety
/// Selection is live and exclusive, before transfer to create.
#[no_mangle]
pub unsafe extern "C" fn exact_links_accessibility_receipts(raw: *mut c_void) {
    (*raw.cast::<Registry>()).accessible = true;
}

/// # Safety
/// Selection is live and exclusive, before transfer to create.
#[no_mangle]
pub unsafe extern "C" fn exact_links_accessibility_row_pairs(raw: *mut c_void) {
    (*raw.cast::<Registry>()).accessible = true;
}
