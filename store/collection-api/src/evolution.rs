use crate::{Collection, CollectionId, DescriptorError, Scalar, SourceId};
use std::collections::BTreeMap;

/// Durability class of a declared collection (LLP 1209.000 D1, LLP 1203).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum DurabilityClass {
    /// Collection synchronized with an external source.
    Synced { source: SourceId },
    /// Unsynced local-only collection holding the user's sole copy (`1203/sole-copy-is-marked-and-strict`).
    SoleCopyLocal,
}

impl DurabilityClass {
    pub const fn is_sole_copy(self) -> bool {
        matches!(self, Self::SoleCopyLocal)
    }

    pub const fn is_sourced(self) -> bool {
        matches!(self, Self::Synced { .. })
    }
}

/// Directional version compatibility range `(min_reader_version, written_version)` (LLP 1209.000 D3).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct FormatRange {
    pub min_reader_version: u32,
    pub written_version: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EvolutionError {
    InvalidRange,
    RequiresStagedRecovery {
        previous_max_reader: u32,
        next_written: u32,
    },
    BetaSourcedShapeChange {
        collection: CollectionId,
    },
}

impl FormatRange {
    pub const fn new(min_reader_version: u32, written_version: u32) -> Self {
        Self {
            min_reader_version,
            written_version,
        }
    }

    pub const fn is_valid(self) -> bool {
        self.min_reader_version >= 1 && self.min_reader_version <= self.written_version
    }

    /// Whether a reader compiled against `self` can read state written at `version`.
    pub const fn reads(self, version: u32) -> bool {
        self.is_valid() && version >= self.min_reader_version && version <= self.written_version
    }

    /// Checks whether a rollback to `previous` remains readable after `next` writes.
    pub const fn check_rollback_compatible(
        previous: Self,
        next: Self,
    ) -> Result<(), EvolutionError> {
        if !previous.is_valid() || !next.is_valid() {
            return Err(EvolutionError::InvalidRange);
        }
        if !previous.reads(next.written_version) {
            return Err(EvolutionError::RequiresStagedRecovery {
                previous_max_reader: previous.written_version,
                next_written: next.written_version,
            });
        }
        Ok(())
    }
}

/// Persisted-state evolution descriptor for one collection (LLP 1209.000 D3).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct CollectionEvolution {
    pub collection: CollectionId,
    pub durability: DurabilityClass,
    pub shape_digest: u64,
    pub shape_range: FormatRange,
    pub outbox_op_range: Option<FormatRange>,
}

/// Validates that every field uses an explicit non-zero permanent field number (LLP 1209.000 D3).
pub fn validate_permanent_field_numbers(
    collection: &Collection<'_>,
) -> Result<(), DescriptorError> {
    let mut seen = BTreeMap::new();
    for field in collection.fields {
        if field.number == 0 || seen.insert(field.number, ()).is_some() {
            return Err(DescriptorError::DuplicateField(collection.id, field.number));
        }
    }
    Ok(())
}

/// Computes an order-independent shape digest keyed by permanent field number, scalar, and nullability.
/// Reordering fields in source without changing permanent numbers preserves the digest; changing
/// any permanent number, scalar, or nullability produces a distinct digest.
pub fn shape_digest_by_field_number(collection: &Collection<'_>) -> Result<u64, DescriptorError> {
    validate_permanent_field_numbers(collection)?;
    let mut fields = BTreeMap::new();
    for field in collection.fields {
        fields.insert(field.number, (scalar_tag(field.scalar), field.nullable));
    }
    let mut hash: u64 = 0xcbf29ce484222325;
    let mix = |h: &mut u64, bytes: &[u8]| {
        for &b in bytes {
            *h ^= u64::from(b);
            *h = h.wrapping_mul(0x100000001b3);
        }
    };
    mix(&mut hash, &collection.id.to_le_bytes());
    for (number, (tag, nullable)) in fields {
        mix(&mut hash, &number.to_le_bytes());
        mix(&mut hash, &[tag, u8::from(nullable)]);
    }
    Ok(hash)
}

fn scalar_tag(scalar: Scalar) -> u8 {
    match scalar {
        Scalar::Unsigned => 1,
        Scalar::Signed => 2,
        Scalar::Number => 3,
        Scalar::Boolean => 4,
        Scalar::Text => 5,
        Scalar::Bytes => 6,
    }
}

#[cfg(test)]
#[path = "evolution_tests.rs"]
mod tests;
