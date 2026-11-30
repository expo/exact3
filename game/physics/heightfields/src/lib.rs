//! Static sampled terrain with windowed contacts and sweeps (LLP 1188).
#![forbid(unsafe_code)]
mod field;
pub use field::{register, register_rolling, Heightfield};

#[cfg(test)]
mod tests;
