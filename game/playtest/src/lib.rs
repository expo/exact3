//! Interactive agent playtest session, virtual clock control, O(1) CoW checkpoints,
//! and hardened JSONL protocol (LLP 1183.027).
//!
//! Strictly opt-in: depends only on `exact-game-core` and `exact-game-data`, adding
//! zero bytes to shipping web or native builds that do not link it.
#![forbid(unsafe_code)]

mod actionability;
mod gestures;
mod json;
mod session;
#[cfg(test)]
mod session_tests;
mod stdio;
mod types;

pub use json::handle_json_line;
pub use session::PlaytestSession;
pub use stdio::{
    base64_decode, base64_encode, run_stdio_jsonl, CapsuleReplayReport, HeldSaveReport,
    PixelPickReport, ReloadOutcome,
};
pub use types::{
    AdvanceOutcome, AudioProbe, AudioSummary, Cmp, ErrorPhase, FactValue, FactsDelta, FrameCapture,
    LookFilter, LookProvider, LookSnapshot, LookSummary, NoopAdapter, Observation, ObserveMask,
    OwnerActionability, PlaytestAdapter, PlaytestError, RecordedDrive, RecordedInput, RecordedPin,
    ResetInputOutcome, StopOn, StopReason, DEFAULT_MAX_STEP_BUDGET, MAX_CHECKPOINTS,
    MAX_EVENTS_RETAINED, MAX_GESTURE_ID_BYTES, MAX_JSON_DEPTH, MAX_JSON_LINE_BYTES,
    MAX_LOOK_OWNERS_REPORTED, MAX_RETIRED_GESTURES, MAX_STOP_DEPTH,
};

pub use exact_game_data::OrderedMap;
