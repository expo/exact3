//! The library a standalone Android game package (`exact-android-tool game`)
//! loads, `libexact_surface.so` (LLP 1183.014 N1, N5): Drift and Grey Box
//! over `exact-game-android`. Embedded hybrid apps generate a per-app
//! `exact-android-world-table` instead (LLP 1225.001 D2).
#![deny(unsafe_code)]
#![cfg(target_os = "android")]

use exact_game_android::{Library, Owner, Registered};
use exact_game_android_surface_ffi::{
    android_window, api_level, jni_on_load, open_aaudio_stream, RawJavaVm,
};
use exact_game_host::{AudioPull, MobileAudioStream, Refusal};
use exact_gpu_vulkan::AndroidWindow;
use std::ffi::c_void;
use std::sync::Arc;

/// The in-tree standalone games, the first when the intent names none.
pub struct InTree;

impl Library for InTree {
    const GAMES: &'static [Registered] = &[
        Registered {
            name: "drift",
            hosted: exact_game_drift::hosted_from_args,
            bundle_sha256: None,
            hosted_with_assets: None,
        },
        Registered {
            name: "greybox",
            hosted: exact_game_greybox::hosted_from_args,
            bundle_sha256: None,
            hosted_with_assets: None,
        },
    ];

    fn window(owner: &Owner) -> AndroidWindow {
        android_window(owner)
    }

    fn api_level() -> u32 {
        api_level()
    }

    fn open_audio(
        pull: Arc<dyn AudioPull>,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Option<Box<dyn MobileAudioStream>>, Refusal> {
        open_aaudio_stream(pull, wake).map(Some)
    }
}

/// Registers the shell's native methods for the standalone in-tree games.
///
/// # Safety
/// The platform calls this once as it loads the library, with its virtual machine.
#[unsafe(no_mangle)]
#[allow(unsafe_code)]
pub unsafe extern "system" fn JNI_OnLoad(vm: *mut RawJavaVm, _: *mut c_void) -> i32 {
    // SAFETY: the loader passes its live virtual machine on the loading thread.
    unsafe { jni_on_load::<InTree>(vm) }
}
