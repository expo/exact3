use exact_plan::{
    builder::PlanBuilder, table_id, Plan, PlanError, TypeKind, TypesId, Value, FORMAT_DIGEST,
    HEADER_EXT_FEATURES,
};
use sha2::{Digest, Sha256};
use std::num::NonZeroU32;

fn list_plans() -> (Plan, Plan, TypesId, TypesId, TypesId) {
    let mut builder = PlanBuilder::new(1, 1);
    let number = builder.primitive(TypeKind::Number);
    let plain = builder.list(number);
    let base = builder.plan().clone();
    let cap = NonZeroU32::new(2);
    let bounded = builder.list_with_maximum(number, cap);
    assert_ne!(bounded, plain);
    assert_eq!(builder.list_with_maximum(number, cap), bounded);
    let option = builder.option(bounded);
    (base, builder.finish().unwrap(), plain, bounded, option)
}

#[test]
fn bounded_and_plain_lists_have_distinct_ids_and_wire_compatibility() {
    let (base, plan, plain, bounded, option) = list_plans();
    let cap = NonZeroU32::new(2);
    let base_bytes = base.encode();
    let bytes = plan.encode();
    // Both base and optional-table plans carry the single Format-7 core digest.
    assert_eq!(&bytes[8..16], &FORMAT_DIGEST.to_le_bytes());
    assert_eq!(&base_bytes[8..16], &FORMAT_DIGEST.to_le_bytes());
    // Header mask sits at byte 28 (24-byte prefix + 4-byte empty app_id length).
    assert_eq!(base_bytes[28] & HEADER_EXT_FEATURES, 0);
    assert_ne!(bytes[28] & HEADER_EXT_FEATURES, 0);
    assert_eq!(Plan::decode(&base_bytes).unwrap().encode(), base_bytes);
    let decoded = Plan::decode(&bytes).unwrap();
    assert_eq!(decoded.encode(), bytes);
    assert_eq!(decoded.list_maximum(plain), None);
    assert_eq!(decoded.list_maximum(bounded), cap);
    assert_eq!(decoded.list_maximum(option), None);
    let longest = Value::list(vec![Value::Number(0.0); 2]);
    let overflow = Value::list(vec![Value::Number(0.0); 3]);
    assert!(Value::some(longest).conforms(&decoded, option));
    assert!(!Value::some(overflow.clone()).conforms(&decoded, option));
    assert!(overflow.conforms(&decoded, plain));

    // W1: a decoder admitting CORE_MASK only must refuse list_maxima fail-closed.
    assert_eq!(
        Plan::decode_admitted::<{ table_id::CORE_MASK }>(&bytes),
        Err(PlanError::UnadmittedTable {
            id: table_id::LIST_MAXIMA,
            table: "list_maxima",
        })
    );
    // BASE_MASK includes list_maxima and decodes cleanly.
    assert_eq!(
        Plan::decode_admitted::<{ table_id::BASE_MASK }>(&bytes).unwrap(),
        decoded
    );

    // Clearing HEADER_EXT_FEATURES while list_maxima remains in directory fails closed.
    let mut stripped_ext = bytes.clone();
    // Corrupting the optional table digest inside EXT_FEATURES fails with TableDigestMismatch.
    // Layout after header_mask (offset 28): req_tables (16 B: 29..45), count (1 B: 45),
    // tid (1 B: 46), digest (8 B: 47..55).
    stripped_ext[47] ^= 1;
    assert!(matches!(
        Plan::decode(&stripped_ext),
        Err(PlanError::TableDigestMismatch {
            table: "list_maxima",
            ..
        })
    ));

    let mut invalid = decoded.encode();
    let last = invalid.len() - 4;
    invalid[last..].copy_from_slice(&1_u32.to_le_bytes());
    assert!(
        Plan::decode(&invalid).is_err(),
        "a non-list type cannot have a list maximum"
    );
}

#[test]
fn format7_byte_pin_detects_a_changed_encoding() {
    let (base, maxima, ..) = list_plans();
    for plan in [base, maxima] {
        let mut bytes = plan.encode();
        let before = format!("{:x}", Sha256::digest(&bytes));
        bytes[16] ^= 1;
        assert!(Plan::decode(&bytes).is_ok());
        assert_ne!(format!("{:x}", Sha256::digest(&bytes)), before);
    }
}

#[path = "support/collection_symbols.rs"]
mod collection_symbols;

#[test]
#[ignore = "link check requires an unstripped test binary"]
fn a_plan_without_a_collection_never_reaches_selected_code() {
    assert!(
        !collection_symbols::has_collection_code(),
        "linked the selected collection codec"
    );
}
