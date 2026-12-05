//! App calls on `engine/core` (LLP 1172.005 E20, LLP 1210.000 D1).
//!
//! `CoreEngine` natively implements [`exact_engine_api::Calls`]; this crate provides the
//! thin [`Calling`], [`AppSources`], and [`CapturedAppSources`] host-edge adapter types
//! tracking call-delivery refusal messages and optional diagnostic ticket-visit counters.
#![forbid(unsafe_code)]

mod captured;
mod source;
pub use captured::CapturedAppSources;
pub use exact_core_engine::Capability;
pub use source::{AppSources, CallTracker, Calling};
