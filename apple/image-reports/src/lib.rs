//! The entry used when a list reports against a publication from the image companion.
use exact_apple_images::Target;
use std::ffi::c_void;

/// # Safety
/// The image session and target are live and exclusive.
#[no_mangle]
pub unsafe extern "C" fn exact_images_scrolled(
    raw: *mut c_void,
    session: u64,
    target: *const Target,
    offset: f64,
    maximum: f64,
    completed: bool,
) -> bool {
    exact_apple_images::scroll(raw, session, target, offset, maximum, completed)
}
