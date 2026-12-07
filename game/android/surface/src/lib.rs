//! The library an Android game package loads, `libexact_surface.so` (LLP
//! 1183.014 N1, N5): the in-tree games, registered as the shell's product
//! over `exact-game-android`. Its three native calls below are the Android
//! game host's only unsafe code; everything else is in the safe crate.
#![deny(unsafe_code)]
#![cfg(target_os = "android")]

use exact_android_shell::android::RawJavaVm;
use exact_game_android::{HostedProduct, Library, Owner, Registered};
use exact_gpu_vulkan::AndroidWindow;
use std::ffi::{CStr, c_void};

/// The in-tree games, the first when the intent names none.
pub struct InTree;

impl Library for InTree {
    const GAMES: &'static [Registered] = &[
        Registered {
            name: "drift",
            hosted: exact_game_drift::hosted_from_args,
        },
        Registered {
            name: "greybox",
            hosted: exact_game_greybox::hosted_from_args,
        },
        #[cfg(feature = "plant-life")]
        Registered {
            name: "plant-life",
            hosted: |_args, bundle| {
                exact_game_plant_life::contract_hud::hosted_with_bundle(
                    exact_game_plant_life::Args::default(),
                    bundle,
                )
            },
        },
    ];

    fn window(owner: &Owner) -> AndroidWindow {
        android_window(owner)
    }

    fn api_level() -> u32 {
        api_level()
    }
}

/// The view's window as the executor takes it: one more owned reference.
#[allow(unsafe_code)]
fn android_window(owner: &Owner) -> AndroidWindow {
    let reference = std::mem::ManuallyDrop::new(owner.clone());
    // SAFETY: `clone` acquired one reference to the live window, which is not
    // released here and is transferred to the executor's wrapper.
    unsafe { AndroidWindow::from_owned_raw(reference.ptr().cast()) }
}

/// The platform's API level, which chooses the memory trim mapping (N8).
#[allow(unsafe_code)]
fn api_level() -> u32 {
    let mut value = [0u8; 92];
    let name = c"ro.build.version.sdk";
    // SAFETY: the name is NUL-terminated and the value has the property
    // system's maximum length, which the call writes with its NUL.
    unsafe { libc::__system_property_get(name.as_ptr(), value.as_mut_ptr().cast()) };
    CStr::from_bytes_until_nul(&value)
        .ok()
        .and_then(|text| text.to_str().ok()?.parse().ok())
        .unwrap_or(33)
}

/// Registers the shell's native methods for the in-tree games.
///
/// # Safety
/// The platform calls this once as it loads the library, with its virtual machine.
#[unsafe(no_mangle)]
#[allow(unsafe_code)]
pub unsafe extern "system" fn JNI_OnLoad(vm: *mut RawJavaVm, _: *mut c_void) -> i32 {
    // SAFETY: the loader passes its live virtual machine on the loading thread.
    unsafe { exact_android_shell::android::register::<HostedProduct<InTree>>(vm) }
}
