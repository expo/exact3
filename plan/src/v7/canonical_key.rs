//! History-independent structural identity keys shared across `plan/`,
//! `engine/core-frames-api/`, `engine/core-plan/`, and `web/`
//! (`LLP 1227.003` D2.2).
//!
//! Keeping `CanonicalKey` in `exact-plan` prevents any compiler-to-runtime
//! dependency inversion while remaining `#![no_std]` + `alloc`.

use crate::Value;
use alloc::{string::String, vec::Vec};

/// Exact finite integer ceiling (`2^53 - 1`, matching Slate `i53` / IEEE-754 exact integers).
pub const MAX_CANONICAL_INT: i64 = (1i64 << 53) - 1;
/// Exact finite integer floor (`-(2^53 - 1)`).
pub const MIN_CANONICAL_INT: i64 = -MAX_CANONICAL_INT;

/// A canonical structural key identifying one dynamic `for` / keyed row occurrence.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CanonicalKey {
    /// Exact integer key (`i53` / finite integer `f64`).
    Int(i64),
    /// Exact UTF-8 string key.
    Str(String),
    /// Entity-branded string identifier key (`Id<Brand, string>`).
    Id {
        /// Entity brand name.
        brand: String,
        /// Raw identifier text.
        raw: String,
    },
    /// Entity-branded integer identifier key (`Id<Brand, int>`, distinct from string IDs).
    IntId {
        /// Entity brand name.
        brand: String,
        /// Raw checked `i53` identifier value.
        raw: i64,
    },
    /// Composite tuple key for multi-column or nested row keys.
    Composite(Vec<CanonicalKey>),
}

/// Why a runtime [`Value`] could not form a [`CanonicalKey`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CanonicalKeyError {
    /// Non-finite or non-integral floating-point number (statistically refused as `for` key).
    NonIntegralFloat,
    /// Value kind cannot serve as a structural key.
    UnsupportedKind,
}

impl CanonicalKey {
    /// Convert a runtime [`Value`] into a [`CanonicalKey`].
    ///
    /// Accepts strings and finite exact integers in `[-MAX_CANONICAL_INT, MAX_CANONICAL_INT]`
    /// (normalizing `-0.0` to `0`). Refuses non-finite floats, fractional floats, and
    /// compound non-key values.
    pub fn from_value(value: &Value) -> Result<Self, CanonicalKeyError> {
        if let Some(s) = value.as_str() {
            return Ok(Self::Str(String::from(s)));
        }
        match value {
            Value::Int(i) => {
                if (MIN_CANONICAL_INT..=MAX_CANONICAL_INT).contains(i) {
                    Ok(Self::Int(*i))
                } else {
                    Err(CanonicalKeyError::NonIntegralFloat)
                }
            }
            Value::Float(_) => Err(CanonicalKeyError::NonIntegralFloat),
            Value::Number(n) => {
                if !n.is_finite() {
                    return Err(CanonicalKeyError::NonIntegralFloat);
                }
                let trunc = if *n >= 0.0 {
                    // Pure `#![no_std]` integer check without libm dependency:
                    let i = *n as i64;
                    if (i as f64) == *n && (MIN_CANONICAL_INT..=MAX_CANONICAL_INT).contains(&i) {
                        i
                    } else {
                        return Err(CanonicalKeyError::NonIntegralFloat);
                    }
                } else {
                    let i = *n as i64;
                    if (i as f64) == *n && (MIN_CANONICAL_INT..=MAX_CANONICAL_INT).contains(&i) {
                        i
                    } else {
                        return Err(CanonicalKeyError::NonIntegralFloat);
                    }
                };
                Ok(Self::Int(trunc))
            }
            _ => Err(CanonicalKeyError::UnsupportedKind),
        }
    }

    /// Encode this key deterministically into `out` for canonical state serialization.
    pub fn encode_canonical(&self, out: &mut Vec<u8>) {
        match self {
            Self::Int(v) => {
                out.push(0x01);
                out.extend_from_slice(&v.to_le_bytes());
            }
            Self::Str(s) => {
                out.push(0x02);
                out.extend_from_slice(&(s.len() as u32).to_le_bytes());
                out.extend_from_slice(s.as_bytes());
            }
            Self::Id { brand, raw } => {
                out.push(0x03);
                out.extend_from_slice(&(brand.len() as u32).to_le_bytes());
                out.extend_from_slice(brand.as_bytes());
                out.extend_from_slice(&(raw.len() as u32).to_le_bytes());
                out.extend_from_slice(raw.as_bytes());
            }
            Self::Composite(items) => {
                out.push(0x04);
                out.extend_from_slice(&(items.len() as u32).to_le_bytes());
                for item in items {
                    item.encode_canonical(out);
                }
            }
            Self::IntId { brand, raw } => {
                out.push(0x05);
                out.extend_from_slice(&(brand.len() as u32).to_le_bytes());
                out.extend_from_slice(brand.as_bytes());
                out.extend_from_slice(&raw.to_le_bytes());
            }
        }
    }

    /// Construct a [`CanonicalKey`] using an optional static entity brand descriptor
    /// (`Id<Brand, string>` / `Id<Brand, int>`, `LLP 1229.001` D3.2).
    pub fn from_value_branded(
        brand: Option<&str>,
        value: &Value,
    ) -> Result<Self, CanonicalKeyError> {
        let Some(brand) = brand.filter(|b| !b.is_empty()) else {
            return Self::from_value(value);
        };
        if let Some(s) = value.as_str() {
            return Ok(Self::Id {
                brand: String::from(brand),
                raw: String::from(s),
            });
        }
        match value {
            Value::Int(i) if (MIN_CANONICAL_INT..=MAX_CANONICAL_INT).contains(i) => {
                Ok(Self::IntId {
                    brand: String::from(brand),
                    raw: *i,
                })
            }
            Value::Number(_) => match Self::from_value(value)? {
                Self::Int(i) => Ok(Self::IntId {
                    brand: String::from(brand),
                    raw: i,
                }),
                _ => Err(CanonicalKeyError::UnsupportedKind),
            },
            _ => Err(CanonicalKeyError::UnsupportedKind),
        }
    }
}
