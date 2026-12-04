//! Standalone Android game host library (LLP 1183.014).
//!
//! Links `android/shell`, `game/mount`, `game/hosted`, the built-in games, and
//! `gpu/vulkan` (on Android) into `libexact_game_android.so`.
#![deny(unsafe_code)]

pub mod games;
#[cfg(target_os = "android")]
mod host;
pub mod keys;
pub mod pump;
pub mod saves;

/// # Safety
/// Invoked by ART with the process `JavaVM*` during `System.loadLibrary`.
#[cfg(target_os = "android")]
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn JNI_OnLoad(
    vm: *mut std::ffi::c_void,
    _reserved: *mut std::ffi::c_void,
) -> i32 {
    unsafe { exact_android_shell::jni::on_load(vm, host::frame_main) }
}
