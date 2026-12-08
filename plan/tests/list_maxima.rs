use exact_plan::{
    builder::PlanBuilder, ListMaximaRow, Plan, TypeKind, TypesId, Value, FORMAT_DIGEST,
};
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
fn bounded_and_plain_lists_have_distinct_ids_and_sparse_wire_encoding() {
    let (base, plan, plain, bounded, option) = list_plans();
    let cap = NonZeroU32::new(2);
    let base_bytes = base.encode();
    let bytes = plan.encode();
    // Format-7 uses a single FORMAT_DIGEST whether or not list_maxima is populated.
    assert_eq!(&bytes[8..16], &FORMAT_DIGEST.to_le_bytes());
    assert_eq!(&base_bytes[8..16], &FORMAT_DIGEST.to_le_bytes());
    assert_eq!(Plan::decode(&base_bytes).unwrap().encode(), base_bytes);
    let decoded = Plan::decode(&bytes).unwrap();
    assert_eq!(decoded.encode(), bytes);
    assert_eq!(
        decoded.list_maxima,
        vec![ListMaximaRow {
            ty: bounded,
            maximum: 2
        }]
    );
    assert_eq!(decoded.list_maximum(plain), None);
    assert_eq!(decoded.list_maximum(bounded), cap);
    assert_eq!(decoded.list_maximum(option), None);
    let longest = Value::list(vec![Value::Number(0.0); 2]);
    let overflow = Value::list(vec![Value::Number(0.0); 3]);
    assert!(Value::some(longest).conforms(&decoded, option));
    assert!(!Value::some(overflow.clone()).conforms(&decoded, option));
    assert!(overflow.conforms(&decoded, plain));

    let mut invalid = decoded.clone();
    invalid.list_maxima[0].ty = option;
    assert!(
        Plan::decode(&invalid.encode()).is_err(),
        "a non-list type cannot have a list maximum"
    );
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
