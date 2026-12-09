//! The shape of a confirmation (LLP 1115 D6, by Apple's HIG), in one place.
//!
//! Stateless rules live in [`exact_schema::confirmation`] so Core and hosts
//! consume them without linking the stateful kernel.

pub use exact_schema::confirmation::{alert_text, is_alert};
