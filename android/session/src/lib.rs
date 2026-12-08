//! The Android application and session boundary (LLP 1172.017 E9).
#![deny(unsafe_op_in_unsafe_fn)]

use exact_plan::Plan;
mod boot;
mod ranges;
#[cfg(any(not(target_os = "android"), feature = "runtime-vector"))]
pub mod runtime_vector;
pub use ranges::{BorrowedRange, RevisionView};
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[cfg(any(target_os = "android", test))]
mod handles;
#[cfg(any(target_os = "android", test))]
#[doc(hidden)]
pub mod jni;
/// Application state shared by its handles.
pub struct App {
    plan: Plan,
    #[allow(dead_code)]
    bytes: Box<[u8]>,
    files_dir: PathBuf,
    cache_dir: PathBuf,
}

impl App {
    pub fn plan(&self) -> &Plan {
        &self.plan
    }

    pub fn files_dir(&self) -> &Path {
        &self.files_dir
    }

    pub fn cache_dir(&self) -> &Path {
        &self.cache_dir
    }
}

/// Decode the baked plan with `decode` and hold its roots without opening either directory.
pub fn app_create_with(
    bytes: &[u8],
    files_dir: PathBuf,
    cache_dir: PathBuf,
    decode: exact_core_plan::DecodeLink,
) -> Result<Arc<App>, String> {
    let plan = decode(bytes).map_err(|error| format!("load the app's baked plan: {error}"))?;
    Ok(Arc::new(App {
        plan,
        bytes: bytes.into(),
        files_dir,
        cache_dir,
    }))
}

/// Decode the baked plan and hold its roots without opening either directory.
pub fn app_create(
    bytes: &[u8],
    files_dir: PathBuf,
    cache_dir: PathBuf,
) -> Result<Arc<App>, String> {
    app_create_with(bytes, files_dir, cache_dir, Plan::decode)
}

/// Decode and fail-closed verify an OTA plan via `codec.ota_verify` (`LLP 1229.003` D2.1).
///
/// Refuses unverified plans AND fails closed when wired to a baked AOT `PlanCodec::admitted()`
/// (`ota_verify == None`).
pub fn app_create_ota_with(
    bytes: &[u8],
    files_dir: PathBuf,
    cache_dir: PathBuf,
    codec: exact_core_plan::PlanCodec,
) -> Result<Arc<App>, String> {
    let verified = codec.decode_and_verify_ota(bytes)?;
    Ok(Arc::new(App {
        plan: verified.into_plan(),
        bytes: bytes.into(),
        files_dir,
        cache_dir,
    }))
}

/// Decode and fail-closed verify an OTA plan using `PlanCodec::DYNAMIC` (`LLP 1229.003` D2.1).
pub fn app_create_ota(
    bytes: &[u8],
    files_dir: PathBuf,
    cache_dir: PathBuf,
) -> Result<Arc<App>, String> {
    app_create_ota_with(
        bytes,
        files_dir,
        cache_dir,
        exact_core_plan::PlanCodec::DYNAMIC,
    )
}

/// Release the application's reference.
pub fn app_destroy(app: Arc<App>) {
    drop(app);
}

mod session;
pub use session::*;

#[cfg(target_os = "android")]
mod catalogue;
#[cfg(feature = "delivery")]
pub mod delivery;
#[cfg(feature = "gestures")]
pub mod gestures;
#[cfg(feature = "ibex-carrier")]
pub mod ibex_carrier;
