//! Audited unsafe Android JNI and `ANativeWindow` helpers shared by
//! `exact-game-android-surface` and generated per-app `exact-android-world-table`
//! crates (LLP 1225.001 D2). Keeps `exact-game-android` `#![forbid(unsafe_code)]`.
#![deny(unsafe_code)]
#![cfg(target_os = "android")]

mod aaudio;

pub use aaudio::{open_aaudio_stream, AAudioOutputStream};
pub use exact_android_shell::android::RawJavaVm;
use exact_game_android::{HostedProduct, Library, Owner};
use exact_gpu_vulkan::AndroidWindow;
use std::ffi::CStr;

/// The view's window as the Vulkan executor takes it: transfers one owned reference.
#[allow(unsafe_code)]
pub fn android_window(owner: &Owner) -> AndroidWindow {
    let reference = std::mem::ManuallyDrop::new(owner.clone());
    // SAFETY: `clone` acquired one reference to the live window, which is not
    // released here and is transferred to the executor's wrapper.
    unsafe { AndroidWindow::from_owned_raw(reference.ptr().cast()) }
}

/// The platform's API level, which selects the Android memory trim mapping (N8).
#[allow(unsafe_code)]
pub fn api_level() -> u32 {
    let mut value = [0u8; 92];
    let name = c"ro.build.version.sdk";
    // SAFETY: the name is NUL-terminated and the value buffer has the Android
    // property system's maximum length, which the call writes with its NUL.
    unsafe { libc::__system_property_get(name.as_ptr(), value.as_mut_ptr().cast()) };
    CStr::from_bytes_until_nul(&value)
        .ok()
        .and_then(|text| text.to_str().ok()?.parse().ok())
        .unwrap_or(33)
}

/// Registers the shell's native methods for `L` from a library's `JNI_OnLoad`.
///
/// # Safety
/// The platform loader calls `JNI_OnLoad` once with its live virtual machine on
/// the loading thread.
#[allow(unsafe_code)]
pub unsafe fn jni_on_load<L: Library>(vm: *mut RawJavaVm) -> i32 {
    // SAFETY: caller forwards the live `JavaVM` passed by the Android loader.
    unsafe { exact_android_shell::android::register::<HostedProduct<L>>(vm) }
}
