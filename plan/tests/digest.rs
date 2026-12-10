//! The generator's compatibility digest ignores prose and tracks declarations.

#[path = "../build/digest.rs"]
mod format_digest;

fn table() -> serde_json::Value {
    serde_json::from_str(include_str!("../tables/format.json")).unwrap()
}

#[test]
fn prose_edits_at_every_depth_preserve_the_generated_digest() {
    let mut value = table();
    assert_eq!(
        format_digest::base_digest(value.clone()),
        exact_plan::FORMAT_DIGEST
    );
    value["_about"] = serde_json::json!({"rewritten": ["prose"]});
    value["tables"][0]["_new_note"] = serde_json::json!("a row description");
    value["tables"][0]["fields"][0]["_comment"] = serde_json::json!("a field description");
    value["header"][3]
        .as_object_mut()
        .unwrap()
        .remove("_comment");
    assert_eq!(
        format_digest::base_digest(value.clone()),
        exact_plan::FORMAT_DIGEST
    );
    assert_eq!(
        format_digest::extended_digest(value.clone()),
        exact_plan::EXTENDED_FORMAT_DIGEST
    );
    assert_eq!(
        format_digest::components_digest(value.clone()),
        exact_plan::COMPONENTS_FORMAT_DIGEST
    );
    assert_eq!(
        format_digest::frames_digest(value),
        exact_plan::FRAMES_FORMAT_DIGEST
    );
}

/// Pin all three legacy Format 6 digests alongside the 4th `FRAMES_FORMAT_DIGEST` tier
/// (`LLP 1243.002` D1) so adding `component_frames_extension` never breaks existing plans.
#[test]
fn all_four_format_6_digest_tiers_are_distinct_and_legacy_digests_stay_pinned() {
    assert_eq!(exact_plan::FORMAT_DIGEST, 0xfbb721f953ff9d87);
    assert_ne!(
        exact_plan::FORMAT_DIGEST,
        exact_plan::EXTENDED_FORMAT_DIGEST
    );
    assert_ne!(
        exact_plan::EXTENDED_FORMAT_DIGEST,
        exact_plan::COMPONENTS_FORMAT_DIGEST
    );
    assert_ne!(
        exact_plan::COMPONENTS_FORMAT_DIGEST,
        exact_plan::FRAMES_FORMAT_DIGEST
    );
}

#[test]
fn a_row_edit_changes_the_digest() {
    let mut value = table();
    value["tables"][0]["fields"][0]["codec"] = serde_json::json!("u16");
    assert_ne!(format_digest::base_digest(value), exact_plan::FORMAT_DIGEST);
}
