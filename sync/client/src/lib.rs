//! The stateless Notes client of LLP 1203.000 §3.3.

mod core;
pub mod notes;
mod read;
pub mod wire;

pub use read::{Confirmed, ConfirmedRow, read};

pub struct ReferenceClient;
