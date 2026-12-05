//! Re-exported from `exact-engine-api` (LLP 1210.000 D1).
pub use exact_engine_api::host_seams::request::*;

#[cfg(test)]
#[path = "request_reply_tests.rs"]
mod reply_tests;

#[cfg(test)]
#[path = "request_tests.rs"]
mod tests;
