//! Generates the kernel's typed vocabulary from `tables/schema.json`.
//!
//! Generates node/prop/style vocabularies, symbols, opcodes and the schema
//! digest into `OUT_DIR`; generated files are never committed.
//!
#![allow(dead_code, unused_variables)]
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;
#[derive(Deserialize)]
struct Schema {
    #[serde(rename = "schemaVersion")]
    schema_version: u32,
    #[serde(rename = "nodeTypes")]
    node_types: Vec<NodeTypeRow>,
    #[serde(rename = "ariaRoles")]
    aria_roles: Vec<String>,
    props: Vec<PropRow>,
    enums: std::collections::BTreeMap<String, EnumDef>,
    styles: Vec<StyleRow>,
    opcodes: Vec<OpcodeRow>,
    symbols: Vec<[String; 3]>,
    #[serde(rename = "symbolAliases")]
    symbol_aliases: Vec<[String; 2]>,
    #[serde(rename = "symbolGlyphs")]
    symbol_glyphs: Vec<(String, String, String, bool)>,
    materials: Vec<[String; 7]>,
    #[serde(rename = "buttonStyles")]
    button_styles: Vec<[String; 5]>,
    colors: Vec<[String; 8]>,
    #[serde(rename = "textStyleBodies")]
    text_style_bodies: Vec<f32>,
    #[serde(rename = "textStyles")]
    text_styles: Vec<TextStyleRow>,
    lengths: Vec<String>,
    #[serde(rename = "lengthRamps")]
    length_ramps: Vec<(String, Vec<f32>)>,
    metrics: Vec<MetricRow>,
    controls: Vec<[String; 9]>,
    roles: Vec<RoleRow>,
}
#[derive(Deserialize)]
struct NodeTypeRow {
    id: u8,
    name: String,
}
#[derive(Deserialize)]
struct PropRow {
    #[serde(default)]
    image_hint: Option<(Vec<String>, String)>,
    id: u16,
    name: String,
    kind: String,
    #[serde(default)]
    measure: bool,
    #[serde(default)]
    styleable: bool,
}
#[derive(Deserialize)]
struct EnumDef {
    values: Vec<String>,
    default: String,
    #[serde(default)]
    refused: Vec<String>,
}
#[derive(Deserialize)]
struct StyleRow {
    bit: u32,
    field: String,
    codec: String,
    #[serde(rename = "admitsAuto", default)]
    admits_auto: bool,
    /// A dimension row CSS gives no percentage (`column-width`).
    #[serde(rename = "refusesPercent", default)]
    refuses_percent: bool,
    #[serde(default)]
    layout: bool,
    #[serde(default)]
    text: bool,
    /// The row follows CSS inheritance (LLP 1035.000 D1).
    #[serde(default)]
    inherited: bool,
    #[serde(default)]
    default: serde_json::Value,
    /// A `u8` row authored as CSS keywords: the named vocabulary's first value
    /// is the empty set (0), a `none` is every `no-` value, and each other
    /// value is one bit in vocabulary order (`build/codec.rs` `KEYWORD_BITS`).
    #[serde(default)]
    keywords: Option<String>,
    /// An `animations` row whose every animation must end (LLP 1063).
    #[serde(default)]
    ends: bool,
    /// Few nodes set it: kept apart, behind [`build/rare.rs`]'s pointer.
    #[serde(default)]
    rare: bool,
    #[serde(default)]
    cold: bool,
    /// Kept outside the ordinary rows so a per-node value does not duplicate them.
    #[serde(default)]
    separate: bool,
    /// A parser family linked when a plan binds this row (LLP 1047 D2).
    #[serde(default)]
    capability: Option<String>,
    /// What a native host does with the row other than draw it (LLP 1159.000 D2).
    #[serde(default)]
    hosts: Vec<StyleHostRow>,
}
#[derive(Deserialize)]
struct OpcodeRow {
    id: u16,
    name: String,
}
/// Convert CSS words, `snake_case`/`kebab-case`/`camelCase` to `PascalCase`.
fn pascal(s: &str) -> String {
    let mut out = String::new();
    let mut upper = true;
    for ch in s.chars() {
        if ch == '_' || ch == '-' || ch.is_ascii_whitespace() {
            upper = true;
            continue;
        }
        if upper {
            out.extend(ch.to_uppercase());
            upper = false;
        } else {
            out.push(ch);
        }
    }
    out
}
/// The body of a generated `name()`: one packed string indexed by the
/// discriminant through u16 end offsets. A `match` compiles to a pointer
/// table and a length table, eight bytes a name; this is two. A discriminant
/// no row takes (a retired id) names nothing.
fn packed_name(ty: &str, rows: &[(u64, &str)]) -> String {
    let (packed, ends) = packed_table(ty, rows);
    format!("packed_name({packed:?}, &{ends:?}, self as usize)")
}

include!("build/names.rs");
include!("build/codec.rs");
include!("build/validate.rs");
include!("build/rare.rs");
include!("build/cold.rs");
include!("build/roles.rs");
fn digest(canonical: &str, codecs: &[(&str, String)]) -> u64 {
    let mut hasher = Sha256::new();
    hasher.update(DIGEST_DOMAIN);
    hasher.update(canonical.as_bytes());
    for (path, source) in codecs {
        hasher.update(b"\0wire-codec\0");
        hasher.update(path.as_bytes());
        hasher.update(b"\0");
        // Tests do not define wire bytes, so exclude them and the snapshot itself.
        hasher.update(
            source
                .split_once("\n#[cfg(test)]\n")
                .map_or(source.as_str(), |(production, _)| production)
                .as_bytes(),
        );
    }
    let bytes = hasher.finalize();
    let mut first = [0u8; 8];
    first.copy_from_slice(&bytes[..8]);
    u64::from_le_bytes(first)
}
fn generate(_schema: &Schema, digest: u64) -> String {
    let mut o = String::new();
    let w = &mut o;
    writeln!(w, "// Generated by kernel/build.rs. Do not edit.").unwrap();
    writeln!(w, "pub use exact_scene_schema::*;").unwrap();
    writeln!(w, "pub use exact_style_api::schema::*;").unwrap();
    writeln!(
        w,
        "pub use exact_style_api::symbol::{{symbol, symbol_glyph, symbol_role, SYMBOL_ROLES}};"
    )
    .unwrap();
    writeln!(w, "pub use exact_style_api::css::style_props::*;").unwrap();
    writeln!(w, "/// Domain-separated SHA-256 (first 8 bytes, little-endian) of the canonical schema and wire codec sources.").unwrap();
    writeln!(w, "pub const SCHEMA_DIGEST: u64 = {digest:#018x};").unwrap();
    o
}
/// Drop every object key that starts with `_`, recursively.
fn strip_prose(value: serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Object(map) => serde_json::Value::Object(
            map.into_iter()
                // A style row's `hosts` says what a host draws and an enum's `refused` what
                // an author may not write, which no wire carries.
                .filter(|(k, _)| !k.starts_with('_') && k != "hosts" && k != "refused")
                .map(|(k, v)| (k, strip_prose(v)))
                .collect(),
        ),
        serde_json::Value::Array(items) => {
            serde_json::Value::Array(items.into_iter().map(strip_prose).collect())
        }
        other => other,
    }
}
fn main() {
    // A directory reruns on a change to any file in it: every `include!` above.
    println!("cargo:rerun-if-changed=build");
    println!("cargo:rerun-if-changed={SCHEMA_PATH}");
    println!("cargo:rerun-if-changed=build.rs");
    for path in CODEC_PATHS {
        println!("cargo:rerun-if-changed={path}");
    }
    let raw = fs::read_to_string(SCHEMA_PATH).expect("read tables/schema.json");
    let schema: Schema = serde_json::from_str(&raw).expect("parse tables/schema.json");
    validate(&schema);
    // Serde's ordered map sorts keys and normalizes whitespace when re-serialized.
    let value: serde_json::Value = serde_json::from_str(&raw).expect("parse tables/schema.json");
    // Prose keys (`_about`, `_styles`, ...) are documentation, not schema: editing a
    // comment must not rotate the digest and refuse every producer.
    let value = strip_prose(value);
    let canonical = serde_json::to_string(&value).expect("serialize canonical schema");
    let codecs = CODEC_PATHS
        .iter()
        .map(|path| {
            (
                *path,
                fs::read_to_string(path).unwrap_or_else(|error| panic!("read {path}: {error}")),
            )
        })
        .collect::<Vec<_>>();
    let digest = digest(&canonical, &codecs);
    let code = generate(&schema, digest);
    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR")).join("schema.rs");
    fs::write(&out, code).expect("write generated schema.rs");
}
