use exact_plan::{
    builder::PlanBuilder, Plan, TypeKind, TypesId, Value, EXTENDED_FORMAT_DIGEST, FORMAT_DIGEST,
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
    let base = base.encode();
    let bytes = plan.encode();
    assert_eq!(&bytes[8..16], &EXTENDED_FORMAT_DIGEST.to_le_bytes());
    assert_eq!(&base[8..16], &FORMAT_DIGEST.to_le_bytes());
    assert_eq!(Plan::decode(&base).unwrap().encode(), base);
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

    let mut invalid = bytes;
    invalid[8..16].copy_from_slice(&FORMAT_DIGEST.to_le_bytes());
    assert!(
        Plan::decode(&invalid).is_err(),
        "the base format cannot carry bounded rows"
    );
    let mut invalid = decoded.encode();
    let last = invalid.len() - 4;
    invalid[last..].copy_from_slice(&1_u32.to_le_bytes());
    assert!(
        Plan::decode(&invalid).is_err(),
        "a non-list type cannot have a list maximum"
    );
}

fn v6_matches(bytes: &[u8], expected: &str) -> bool {
    format!("{:x}", Sha256::digest(bytes)) == expected
}

const BASE_BYTES: &str = "9c231f2ef207b0c4e2d8a1303b5e4dda585c196b028ca2b1eb68ea5bfec88302";
const MAXIMA_BYTES: &str = "495ce8a71328e35bbc10b01da2609a9f08137e86d5496c412d67c7c2a0f91dcd";

#[test]
fn old_encodings_and_digests_are_untouched() {
    assert_eq!(FORMAT_DIGEST, 0xda054002e5bba6f3);
    assert_eq!(EXTENDED_FORMAT_DIGEST, 0x424fc163ee9a9983);
    let (base, maxima, ..) = list_plans();
    for (encoding, structure, bytes_digest, structure_digest) in [
        (
            base.encode(),
            base.structure(),
            BASE_BYTES,
            "78afb686a639e157509b9bc209e73caad0126de4a536242fefc33df6a211bc1d",
        ),
        (
            maxima.encode(),
            maxima.structure(),
            MAXIMA_BYTES,
            "be17e8664224b04fcd5035c01a4f96ad30a1068566f41bbf10c2c8f50ffefbe0",
        ),
    ] {
        assert!(v6_matches(&encoding, bytes_digest), "v6 encoding changed");
        assert!(
            v6_matches(&structure, structure_digest),
            "v6 structure changed"
        );
    }
}

#[test]
fn v6_byte_pin_detects_a_changed_encoding() {
    let (base, maxima, ..) = list_plans();
    for (plan, digest) in [(base, BASE_BYTES), (maxima, MAXIMA_BYTES)] {
        let mut bytes = plan.encode();
        bytes[16] ^= 1;
        assert!(Plan::decode(&bytes).is_ok());
        assert!(!v6_matches(&bytes, digest));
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
