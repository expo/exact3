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
        format_digest::digest(value.clone()),
        exact_plan::FULL_SCHEMA_DIGEST
    );
    let core = format_digest::core_abi_digest(value.clone());
    assert_eq!(core, exact_plan::CORE_ABI_DIGEST);
    assert_eq!(
        format_digest::provisional_v7_digest(core),
        exact_plan::PROVISIONAL_V7_DIGEST
    );
    assert_eq!(
        exact_plan::FORMAT_DIGEST,
        if exact_plan::PROVISIONAL_V7 {
            exact_plan::PROVISIONAL_V7_DIGEST
        } else {
            exact_plan::CORE_ABI_DIGEST
        }
    );
    value["_about"] = serde_json::json!({"rewritten": ["prose"]});
    value["tables"][0]["_new_note"] = serde_json::json!("a row description");
    value["tables"][0]["fields"][0]["_comment"] = serde_json::json!("a field description");
    value["header"][3]
        .as_object_mut()
        .unwrap()
        .remove("_comment");
    assert_eq!(
        format_digest::digest(value.clone()),
        exact_plan::FULL_SCHEMA_DIGEST
    );
    assert_eq!(
        format_digest::core_abi_digest(value),
        exact_plan::CORE_ABI_DIGEST
    );
}

#[test]
fn a_row_edit_changes_the_digest_and_optional_table_preserves_core_abi() {
    let mut value = table();
    value["tables"][0]["fields"][0]["codec"] = serde_json::json!("u16");
    assert_ne!(
        format_digest::core_abi_digest(value.clone()),
        exact_plan::CORE_ABI_DIGEST
    );
    assert_ne!(format_digest::digest(value), exact_plan::FULL_SCHEMA_DIGEST);

    // S0(a): Adding an unused optional v1.1 table MUST preserve CORE_ABI_DIGEST & FORMAT_DIGEST!
    let mut v11 = table();
    v11["tables"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({
            "name": "v11_optional_ext",
            "scope": "root_global",
            "abi": "optional",
            "link_group": "base",
            "fields": [{ "name": "flag", "codec": "u8" }]
        }));
    assert_eq!(
        format_digest::core_abi_digest(v11.clone()),
        exact_plan::CORE_ABI_DIGEST,
        "unused optional v1.1 table must preserve CORE_ABI_DIGEST"
    );
    assert_ne!(
        format_digest::digest(v11),
        exact_plan::FULL_SCHEMA_DIGEST,
        "FULL_SCHEMA_DIGEST tracks optional table additions"
    );
}
