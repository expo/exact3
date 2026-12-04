//! Android shell crossing crate (LLP 1183.014 N3, N4, N5, N6, N7, N8).
//!
//! Carries everything that crosses between the Android Activity main thread and
//! the frame thread, with zero dependency on `game/` or `gpu/`.
#![deny(unsafe_code)]

pub mod crossing;
pub mod facts;
pub mod input;
#[cfg(target_os = "android")]
#[allow(unsafe_code)]
pub mod jni;
#[cfg(target_os = "android")]
#[allow(unsafe_code)]
pub mod ndk;
pub mod table;

pub use crossing::{
    Crossing, EndWaitResult, FrameBatch, LaunchInfo, LifecycleEdge, LifecycleKind, NewWindow,
    PressureLevel, WakeFn, WallClock, WindowId, MAX_LIFECYCLE_EDGES, WINDOW_END_BOUND,
};
pub use facts::{
    compute_view_facts, exact_points_for_pixels, ComputedViewFacts, RawViewFacts, ViewInsets,
};
pub use input::{
    FocusTracker, InputItem, InputQueue, KeyAction, PointerPhase, PointerSample, MAX_INPUT_QUEUE,
    MAX_INPUT_QUEUE_WITH_LOSS,
};
pub use table::{verify_java_source, NativeMethodSpec, CLASS_NAME, NATIVE_METHODS, TABLE_DIGEST};
