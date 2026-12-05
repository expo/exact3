use super::*;
use crate::{Field, Holding, Projection};

fn sample_collection<'a>(fields: &'a [Field]) -> Collection<'a> {
    Collection {
        id: 7,
        holding: Holding::Resident,
        shape: 1,
        version: 1,
        fields,
        primary: &[1],
        order: &[Projection {
            field: 1,
            descending: false,
        }],
        prefix_len: 0,
    }
}

fn field(number: u32, scalar: Scalar, nullable: bool) -> Field {
    Field {
        number,
        scalar,
        nullable,
        apart: None,
    }
}

#[test]
fn permanent_field_numbers_are_order_independent() {
    let a = [
        field(1, Scalar::Text, false),
        field(2, Scalar::Text, false),
        field(5, Scalar::Boolean, true),
    ];
    let b = [
        field(1, Scalar::Text, false),
        field(5, Scalar::Boolean, true),
        field(2, Scalar::Text, false),
    ];
    let da = shape_digest_by_field_number(&sample_collection(&a)).unwrap();
    let db = shape_digest_by_field_number(&sample_collection(&b)).unwrap();
    assert_eq!(da, db);
}

#[test]
fn seeded_zero_field_number_is_refused() {
    let bad = [field(0, Scalar::Text, false)];
    assert_eq!(
        validate_permanent_field_numbers(&sample_collection(&bad)),
        Err(DescriptorError::DuplicateField(7, 0))
    );
}

#[test]
fn seeded_renumbered_field_changes_shape_digest() {
    let before = [field(1, Scalar::Text, false), field(2, Scalar::Text, false)];
    let after = [field(1, Scalar::Text, false), field(3, Scalar::Text, false)];
    assert_ne!(
        shape_digest_by_field_number(&sample_collection(&before)).unwrap(),
        shape_digest_by_field_number(&sample_collection(&after)).unwrap()
    );
}

#[test]
fn seeded_incompatible_format_range_requires_staged_recovery() {
    let prev = FormatRange::new(1, 1);
    let next = FormatRange::new(2, 2);
    assert_eq!(
        FormatRange::check_rollback_compatible(prev, next),
        Err(EvolutionError::RequiresStagedRecovery {
            previous_max_reader: 1,
            next_written: 2,
        })
    );
    assert!(FormatRange::check_rollback_compatible(FormatRange::new(1, 2), next).is_ok());
    assert_eq!(
        FormatRange::check_rollback_compatible(FormatRange::new(0, 1), prev),
        Err(EvolutionError::InvalidRange)
    );
}

#[test]
fn sole_copy_and_synced_durability_classes_are_distinct() {
    assert!(DurabilityClass::SoleCopyLocal.is_sole_copy());
    assert!(!DurabilityClass::SoleCopyLocal.is_sourced());
    let synced = DurabilityClass::Synced { source: 1 };
    assert!(!synced.is_sole_copy());
    assert!(synced.is_sourced());
}
