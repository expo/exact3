#![cfg_attr(all(not(target_os = "android"), not(test)), forbid(unsafe_code))]
#![cfg_attr(all(not(target_os = "android"), test), deny(unsafe_code))]

#[cfg(target_os = "android")]
pub mod android;
pub mod boundary;
mod clock;
mod crossing;
#[cfg(any(test, target_os = "android"))]
#[path = "android/events.rs"]
mod events;
mod input;
pub mod post;
#[cfg(any(
    target_os = "android",
    all(test, any(target_os = "linux", target_os = "macos"))
))]
#[path = "android/status.rs"]
mod status;
#[cfg(any(target_os = "android", all(test, target_os = "linux")))]
#[cfg_attr(all(test, target_os = "linux"), allow(unsafe_code))]
#[path = "android/thermal.rs"]
mod thermal;
mod view;
#[cfg(any(
    target_os = "android",
    all(test, any(target_os = "linux", target_os = "macos"))
))]
#[path = "android/view_reports.rs"]
mod view_reports;

pub use clock::LaunchClock;
#[cfg(any(target_os = "android", target_os = "linux"))]
pub use clock::{boottime_ns, monotonic_ns};
pub use crossing::*;
pub use input::{
    strays_farther, Input, KeySample, PadAxisSample, PadButtonSample, PadReservations, Phase,
    PointerSample, INPUT_CAPACITY,
};
pub use post::{
    HapticCue, HapticInbox, OsTextCallbacks, PostInbox, RasterizeGlyphFn, RecordSink, ShapeLineFn,
    MAX_PENDING_HAPTICS,
};
pub use view::{Insets, RawViewFacts, ViewFacts};
