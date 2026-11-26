//! The generator's compatibility digest ignores prose and tracks declarations.

#[path = "../build/digest.rs"]
mod format_digest;

fn declarations(v: &serde_json::Value) -> miniserde::json::Value {
    miniserde::json::from_str(&v.to_string()).unwrap()
}

fn table() -> serde_json::Value {
    serde_json::from_str(include_str!("../tables/format.json")).unwrap()
}

#[test]
fn prose_edits_at_every_depth_preserve_the_generated_digest() {
    let mut value = table();
    assert_eq!(
        format_digest::base_digest(declarations(&value)),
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
        format_digest::base_digest(declarations(&value)),
        exact_plan::FORMAT_DIGEST
    );
    assert_eq!(
        format_digest::digest(declarations(&value)),
        exact_plan::EXTENDED_FORMAT_DIGEST
    );
}

#[test]
fn a_row_edit_changes_the_digest() {
    let mut value = table();
    value["tables"][0]["fields"][0]["codec"] = serde_json::json!("u16");
    assert_ne!(
        format_digest::base_digest(declarations(&value)),
        exact_plan::FORMAT_DIGEST
    );
}
