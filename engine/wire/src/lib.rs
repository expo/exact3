//! Generated Rust and JavaScript v2 data-actor wire codecs (LLP 1192 D1, LLP 1210.003 D2, P15).
#![forbid(unsafe_code)]

pub mod budget;
pub use budget::{BudgetError, CumulativeBudget, DecodeBudget};

include!(concat!(env!("OUT_DIR"), "/wire.rs"));

/// Dependency-free ES module generated directly from `tables/actor_v2.toml`.
pub const PAGE_MODULE: &str = include_str!(concat!(env!("OUT_DIR"), "/wire.mjs"));
