//! Generates the P15 iOS manifest-key impact table from the reconciled
//! `tools/browser/app.schema.json` (LLP 1242 D4, LLP 1172.010 Q1) and pins
//! the SHA-256 digest of `engine/core-plan/tables/admission.in`.

use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let root = manifest_dir.join("../..");
    let app_schema_path = root.join("tools/browser/app.schema.json");
    let apple_schema_path = root.join("apple/app.schema.json");
    let admission_path = root.join("engine/core-plan/tables/admission.in");

    for path in [&app_schema_path, &apple_schema_path, &admission_path] {
        println!("cargo:rerun-if-changed={}", path.display());
    }

    let app_schema: Value = serde_json::from_str(
        &fs::read_to_string(&app_schema_path).expect("read tools/browser/app.schema.json"),
    )
    .expect("parse tools/browser/app.schema.json");
    let apple_schema: Value = serde_json::from_str(
        &fs::read_to_string(&apple_schema_path).expect("read apple/app.schema.json"),
    )
    .expect("parse apple/app.schema.json");

    let top_props = app_schema["properties"]
        .as_object()
        .expect("app.schema.json root properties");
    if let Some(apple_props) = apple_schema["properties"].as_object() {
        for key in apple_props.keys() {
            assert!(
                top_props.contains_key(key),
                "apple/app.schema.json key `{key}` is missing from tools/browser/app.schema.json"
            );
        }
    }

    let top = read_impacts(top_props, "root");
    let app = read_impacts(
        top_props["app"]["properties"]
            .as_object()
            .expect("app.properties"),
        "app",
    );
    let host_platforms = read_impacts(
        top_props["host"]["properties"]
            .as_object()
            .expect("host.properties"),
        "host",
    );
    let host_ios = read_impacts(
        top_props["host"]["properties"]["ios"]["properties"]
            .as_object()
            .expect("host.ios.properties"),
        "host.ios",
    );

    let admission_bytes =
        fs::read(&admission_path).expect("read engine/core-plan/tables/admission.in");
    let admission_digest = format!("{:x}", Sha256::digest(&admission_bytes));

    let mut out = String::new();
    out.push_str(&format!(
        "pub const CORE_ADMISSION_DIGEST: &str = {admission_digest:?};\n\n"
    ));
    emit_table(&mut out, "TOP_LEVEL_IMPACT", &top);
    emit_table(&mut out, "APP_KEY_IMPACT", &app);
    emit_table(&mut out, "HOST_PLATFORM_IMPACT", &host_platforms);
    emit_table(&mut out, "HOST_IOS_KEY_IMPACT", &host_ios);

    let dest = PathBuf::from(env::var("OUT_DIR").unwrap()).join("manifest_impact.rs");
    fs::write(dest, out).expect("write generated manifest_impact.rs");
}

fn read_impacts(
    props: &serde_json::Map<String, Value>,
    scope: &str,
) -> BTreeMap<String, &'static str> {
    let mut table = BTreeMap::new();
    for (key, node) in props {
        let raw = node
            .get("x-ios-impact")
            .and_then(Value::as_str)
            .unwrap_or_else(|| {
                panic!(
                    "tools/browser/app.schema.json property `{scope}.{key}` lacks `x-ios-impact` (LLP 1242 D4, P15)"
                )
            });
        let variant = match raw {
            "stamp-plist" => "ManifestImpact::StampPlist",
            "stamp-entitlements" => "ManifestImpact::StampEntitlements",
            "stamp-payload" => "ManifestImpact::StampPayload",
            "native-binary" => "ManifestImpact::NativeBinary",
            "metadata-only" => "ManifestImpact::MetadataOnly",
            "scoped" => "ManifestImpact::Scoped",
            other => panic!(
                "tools/browser/app.schema.json property `{scope}.{key}` has invalid `x-ios-impact`: {other:?}"
            ),
        };
        table.insert(key.clone(), variant);
    }
    table
}

fn emit_table(out: &mut String, name: &str, entries: &BTreeMap<String, &'static str>) {
    out.push_str(&format!(
        "pub const {name}: &[(&str, ManifestImpact)] = &[\n"
    ));
    for (k, v) in entries {
        out.push_str(&format!("    ({k:?}, {v}),\n"));
    }
    out.push_str("];\n\n");
}
