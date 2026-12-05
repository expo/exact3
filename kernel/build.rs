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
fn generate(schema: &Schema, digest: u64) -> String {
    let mut o = String::new();
    let w = &mut o;
    writeln!(w, "pub use exact_scene_schema::*;").unwrap();
    let mask_words = schema.styles.len().div_ceil(64).max(1);
    writeln!(w, "/// Portable symbol roles declared by the schema.").unwrap();
    writeln!(
        w,
        "pub const SYMBOL_ROLES: &[&str] = &{:?};",
        schema.symbols.iter().map(|row| &row[0]).collect::<Vec<_>>()
    )
    .unwrap();
    writeln!(
        w,
        "/// Resolve a role to its Apple name, browser path, and whether that path is\n/// filled (even-odd) rather than stroked; never accepts a platform name."
    )
    .unwrap();
    writeln!(
        w,
        "pub fn symbol(role: &str) -> Option<(&'static str, &'static str, bool)> {{ match role {{"
    )
    .unwrap();
    for [role, apple, path] in &schema.symbols {
        let filled = role.ends_with("-fill");
        writeln!(w, "{role:?} => Some(({apple:?}, {path:?}, {filled})),").unwrap();
    }
    writeln!(w, "_ => None, }} }}").unwrap();
    write_symbol_role(w, schema);
    write_symbol_glyphs(w, schema);
    // Pure style enums, StyleCodec, StyleId, StyleMask, COLOR_ROLES, Material,
    // and ButtonStyle are generated once by exact-style-api (LLP 1210.000 D1).
    writeln!(w, "pub use exact_style_api::schema::*;").unwrap();
    write_text_styles(w, &schema.text_style_bodies, &schema.text_styles);
    write_lengths(w, &schema.lengths);
    write_length_ramps(
        w,
        &schema.text_style_bodies,
        &schema.length_ramps,
        &schema.lengths,
    );
    // METRICS and Metric* types are re-exported from exact_style_api::schema.
    let _ = exact_names(schema);
    // SCALE and Scale* types are re-exported from exact_style_api::schema (css feature).
    writeln!(
        w,
        "// Generated by build.rs from {SCHEMA_PATH}. Do not edit."
    )
    .unwrap();
    writeln!(w, "use crate::error::{{DecodeError, StyleDomainError}};").unwrap();
    writeln!(
        w,
        "use crate::error::StyleValueError;\nuse crate::style::{{StyleValueExt, Color, ColorValue, Dimension, LineHeight, GridPlacement, GridTracks, RowValue, StyleValue, Transitions, Animations, Vec2}};"
    )
    .unwrap();
    writeln!(w, "use crate::wire::codec::{{Reader, Writer}};").unwrap();
    w.push_str(concat!(
        "/// Name `i` of a packed table: `names[ends[i - 1]..ends[i]]`.\n",
        "fn packed_name(names: &'static str, ends: &'static [u16], i: usize) -> &'static str {\n",
        "    let start = if i == 0 { 0 } else { usize::from(ends[i - 1]) };\n",
        "    &names[start..usize::from(ends[i])]\n",
        "}\n",
        "/// The index of `name` in a packed table of distinct nonempty names.\n",
        "fn packed_find(names: &'static str, ends: &'static [u16], name: &str) -> Option<usize> {\n",
        "    let mut start = 0;\n",
        "    for (i, &end) in ends.iter().enumerate() {\n",
        "        let end = usize::from(end);\n",
        "        if names[start..end] == *name {\n",
        "            return Some(i);\n",
        "        }\n",
        "        start = end;\n",
        "    }\n",
        "    None\n",
        "}\n",
        "/// What `#[derive(Debug)]` writes for a variant spelled `pascal(name)` by\n",
        "/// build.rs: each word's first letter raised; `_`, `-` and spaces dropped.\n",
        "fn debug_pascal(name: &str, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {\n",
        "    use ::core::fmt::Write as _;\n",
        "    for word in name.split(|c: char| c == '_' || c == '-' || c.is_ascii_whitespace()) {\n",
        "        let mut chars = word.chars();\n",
        "        if let Some(first) = chars.next() {\n",
        "            f.write_char(first.to_ascii_uppercase())?;\n",
        "            f.write_str(chars.as_str())?;\n",
        "        }\n",
        "    }\n",
        "    Ok(())\n",
        "}\n",
    ));
    writeln!(
        w,
        "/// Domain-separated SHA-256 (first 8 bytes, little-endian) of the canonical schema and wire codec sources."
    )
    .unwrap();
    writeln!(w, "pub const SCHEMA_DIGEST: u64 = {digest:#018x};").unwrap();
    // SCHEMA_VERSION, NodeType, PropKind, and PropId are re-exported from exact_scene_schema.
    // ---- Enums remaining local until textflow/icu_properties retire ------
    for (name, def) in &schema.enums {
        if !matches!(name.as_str(), "WhiteSpace" | "TextTransform") {
            continue;
        }
        writeln!(
            w,
            "/// Wire vocabulary `{name}`; the discriminant is the wire byte."
        )
        .unwrap();
        writeln!(w, "#[repr(u8)]").unwrap();
        writeln!(w, "#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]").unwrap();
        writeln!(w, "pub enum {name} {{").unwrap();
        for (i, v) in def.values.iter().enumerate() {
            if *v == def.default {
                writeln!(w, "    #[default]").unwrap();
            }
            writeln!(w, "    {} = {},", pascal(v), i).unwrap();
        }
        writeln!(w, "}}").unwrap();
        writeln!(w, "impl {name} {{").unwrap();
        writeln!(w, "    /// Every value, in wire order.").unwrap();
        writeln!(
            w,
            "    pub const ALL: [{name}; {}] = [{}];",
            def.values.len(),
            def.values
                .iter()
                .map(|v| format!("{name}::{}", pascal(v)))
                .collect::<Vec<_>>()
                .join(", ")
        )
        .unwrap();
        writeln!(w, "    /// Decode a wire byte; unknown values are `None`.").unwrap();
        writeln!(w, "    pub fn from_wire(value: u8) -> Option<Self> {{").unwrap();
        writeln!(w, "        match value {{").unwrap();
        for (i, v) in def.values.iter().enumerate() {
            writeln!(w, "            {i} => Some({name}::{}),", pascal(v)).unwrap();
        }
        writeln!(w, "            _ => None,").unwrap();
        writeln!(w, "        }}").unwrap();
        writeln!(w, "    }}").unwrap();
        writeln!(w, "    /// The authored spelling.").unwrap();
        let rows: Vec<(u64, &str)> = def
            .values
            .iter()
            .enumerate()
            .map(|(i, v)| (i as u64, v.as_str()))
            .collect();
        let (names, ends) = packed_table(name, &rows);
        writeln!(w, "    const NAMES: &'static str = {names:?};").unwrap();
        writeln!(w, "    const ENDS: &'static [u16] = &{ends:?};").unwrap();
        writeln!(
            w,
            "    pub fn name(self) -> &'static str {{ packed_name(Self::NAMES, Self::ENDS, self as usize) }}"
        )
        .unwrap();
        writeln!(
            w,
            "    /// Look an authored spelling up; unknown spellings are `None`, never a fallback."
        )
        .unwrap();
        writeln!(w, "    pub fn from_name(name: &str) -> Option<Self> {{").unwrap();
        writeln!(
            w,
            "        packed_find(Self::NAMES, Self::ENDS, name).map(|i| Self::ALL[i])"
        )
        .unwrap();
        writeln!(w, "    }}").unwrap();
        if schema
            .styles
            .iter()
            .any(|r| r.keywords.as_deref() == Some(name.as_str()))
        {
            write!(w, "{KEYWORD_BITS}").unwrap();
        }
        writeln!(w, "}}").unwrap();
        let idents: Vec<String> = def.values.iter().map(|v| pascal(v)).collect();
        let rows: Vec<(&str, &str)> = idents
            .iter()
            .zip(&def.values)
            .map(|(i, v)| (i.as_str(), v.as_str()))
            .collect();
        debug_from_name(w, name, &rows);
    }
    // StyleCodec, StyleId, and StyleMask are re-exported from exact_style_api::schema.
    // Compact, transient before/after values for inheritance invalidation.
    // Derive the field set from the same schema as StyleMask::INHERITED.
    writeln!(w, "#[derive(Debug)]\npub(crate) struct InheritedStyle {{").unwrap();
    for row in schema.styles.iter().filter(|r| r.inherited) {
        writeln!(
            w,
            "    {}: {},",
            row.field,
            parse_codec(&row.codec).rust_type()
        )
        .unwrap();
    }
    writeln!(w, "}}\nimpl InheritedStyle {{").unwrap();
    writeln!(
        w,
        "    pub(crate) fn new(from: &StyleProps) -> Self {{ Self {{"
    )
    .unwrap();
    for row in schema.styles.iter().filter(|r| r.inherited) {
        let clone = if parse_codec(&row.codec).is_copy() {
            ""
        } else {
            ".clone()"
        };
        writeln!(w, "        {f}: from.{f}{clone},", f = row.field).unwrap();
    }
    writeln!(w, "    }} }}").unwrap();
    writeln!(
        w,
        "    pub(crate) fn copy_rows(&mut self, from: &StyleProps, mask: StyleMask) {{"
    )
    .unwrap();
    for row in schema.styles.iter().filter(|r| r.inherited) {
        let id = pascal(&row.field);
        let clone = if parse_codec(&row.codec).is_copy() {
            ""
        } else {
            ".clone()"
        };
        writeln!(
            w,
            "        if mask.has(StyleId::{id}) {{ self.{f} = from.{f}{clone}; }}",
            f = row.field
        )
        .unwrap();
    }
    writeln!(w, "    }}").unwrap();
    writeln!(
        w,
        "    pub(crate) fn changed_mask(&self, other: &Self) -> StyleMask {{"
    )
    .unwrap();
    writeln!(w, "        let mut changed = StyleMask::EMPTY;").unwrap();
    for row in schema.styles.iter().filter(|r| r.inherited) {
        let id = pascal(&row.field);
        writeln!(
            w,
            "        if self.{f} != other.{f} {{ changed.set(StyleId::{id}); }}",
            f = row.field
        )
        .unwrap();
    }
    writeln!(w, "        changed\n    }}\n}}").unwrap();
    emit_style_storage(w, schema);
    writeln!(w, "impl StyleProps {{").unwrap();
    writeln!(
        w,
        "    /// Apply value rows and authored clears; each affected row takes the patch's provenance."
    )
    .unwrap();
    writeln!(
        w,
        "    pub fn apply_patch(&mut self, patch: &StyleProps) {{"
    )
    .unwrap();
    // One masked copy serves the patch, the reset and the row copy.
    w.push_str("        let affected = patch.mask.union(patch.written);\n        self.clear(patch.written.minus(patch.mask));\n        self.copy_rows(patch, patch.mask);\n        self.written = self.written.minus(affected).union(patch.written);\n");
    writeln!(w, "    }}").unwrap();
    writeln!(
        w,
        "    /// Reset every row in `mask` to its default and mark it unset."
    )
    .unwrap();
    writeln!(w, "    pub fn clear(&mut self, mask: StyleMask) {{").unwrap();
    writeln!(w, "        let before = self.mask;").unwrap();
    writeln!(w, "        self.copy_rows(&StyleProps::default(), mask);").unwrap();
    w.push_str("        self.mask = before.minus(mask);\n        self.written = self.written.minus(mask);\n");
    writeln!(w, "    }}").unwrap();
    writeln!(
        w,
        "    /// Copy the rows in `mask` from `from` and mark them set here, whatever `from`'s own mask says.\n    /// Which rows are written does not change: a patch says that (`apply_patch`), an inherited value never."
    )
    .unwrap();
    writeln!(
        w,
        "    pub fn copy_rows(&mut self, from: &StyleProps, mask: StyleMask) {{"
    )
    .unwrap();
    emit_rare_copy(w, schema);
    emit_cold_copy(w, schema);
    for row in schema.styles.iter().filter(|r| !r.rare && !r.cold) {
        let id = pascal(&row.field);
        let clone = if parse_codec(&row.codec).is_copy() {
            ""
        } else {
            ".clone()"
        };
        writeln!(
            w,
            "        if mask.has(StyleId::{id}) {{ self.{f} = from.{f}{clone}; }}",
            f = row.field
        )
        .unwrap();
    }
    writeln!(w, "        self.relative.copy(&from.relative, mask);").unwrap();
    writeln!(w, "        self.mask = self.mask.union(mask);").unwrap();
    writeln!(w, "    }}").unwrap();
    writeln!(
        w,
        "    /// Rows in `patch` whose explicit state or value differs from this style."
    )
    .unwrap();
    writeln!(
        w,
        "    pub fn changed_mask(&self, patch: &StyleProps) -> StyleMask {{"
    )
    .unwrap();
    writeln!(w, "        let mut changed = StyleMask::EMPTY;").unwrap();
    writeln!(
        w,
        "        for id in patch.mask.union(patch.written).iter() {{"
    )
    .unwrap();
    writeln!(
        w,
        "            let relative = (self.relative.get(id), patch.relative.get(id));"
    )
    .unwrap();
    // A row written the same relative way is unchanged, whatever pixels
    // each copy resolved to; written another way, it is changed.
    writeln!(
        w,
        "            if self.mask.has(id) != patch.mask.has(id) || self.written.has(id) != patch.written.has(id) || (patch.mask.has(id) && (relative.0 != relative.1 || (relative.1.is_none() && self.get(id) != patch.get(id)))) {{ changed.set(id); }}"
    )
    .unwrap();
    writeln!(w, "        }}").unwrap();
    writeln!(w, "        changed").unwrap();
    writeln!(w, "    }}").unwrap();
    writeln!(
        w,
        "    /// Rows whose value or authored-clear intent this clear changes."
    )
    .unwrap();
    writeln!(
        w,
        "    pub fn cleared_mask(&self, mask: StyleMask, written: bool) -> StyleMask {{"
    )
    .unwrap();
    writeln!(w, "        let mut changed = StyleMask::EMPTY;").unwrap();
    writeln!(
        w,
        "        for id in mask.iter() {{ if self.mask.has(id) || self.written.has(id) != written {{ changed.set(id); }} }}"
    )
    .unwrap();
    writeln!(w, "        changed").unwrap();
    writeln!(w, "    }}").unwrap();
    writeln!(
        w,
        "    /// Decode a masked patch: the mask words, the written rows' words, then each set row's value in bit order."
    )
    .unwrap();
    writeln!(
        w,
        "    pub fn decode_patch(r: &mut Reader<'_>) -> Result<StyleProps, DecodeError> {{"
    )
    .unwrap();
    w.push_str("        let (mask, written) = (r.style_mask()?, r.style_mask()?);\n        let mut out = StyleProps::default();\n");
    for row in &schema.styles {
        let id = pascal(&row.field);
        if emit_grid_seam(w, &id, GridSeam::Decode) {
            continue;
        }
        let codec = parse_codec(&row.codec);
        let decoded = codec.decode_expr(&id, row.admits_auto);
        let decoded = if row.separate {
            format!("({decoded}).into()")
        } else {
            decoded
        };
        writeln!(
            w,
            "        if mask.has(StyleId::{id}) {{ out.{f} = {}; }}",
            decoded,
            f = at(row)
        )
        .unwrap();
    }
    writeln!(w, "        (out.mask, out.written) = (mask, written);").unwrap();
    writeln!(
        w,
        "        out.validate_domain().map_err(DecodeError::from)?;"
    )
    .unwrap();
    writeln!(w, "        Ok(out)").unwrap();
    writeln!(w, "    }}").unwrap();
    emit_style_encoding(w, schema);
    writeln!(
        w,
        "    /// The first masked row carrying an infinite or NaN number, if any."
    )
    .unwrap();
    writeln!(
        w,
        "    pub fn check_finite(&self) -> Result<(), StyleId> {{"
    )
    .unwrap();
    // Rows in bit order, which is schema order: the first failing row is
    // the one a row-by-row check would name.
    writeln!(
        w,
        "        match self.mask.iter().find(|&id| !self.get(id).is_finite()) {{ Some(id) => Err(id), None => Ok(()) }}"
    )
    .unwrap();
    writeln!(w, "    }}").unwrap();
    // The row-by-row form it replaced, for the test that holds them equal.
    writeln!(w, "    #[cfg(test)]").unwrap();
    writeln!(
        w,
        "    pub(crate) fn check_finite_rows(&self) -> Result<(), StyleId> {{"
    )
    .unwrap();
    for row in &schema.styles {
        let id = pascal(&row.field);
        let test = match parse_codec(&row.codec) {
            Codec::F32
            | Codec::Dimension
            | Codec::LineHeight
            | Codec::Tracks
            | Codec::Transitions
            | Codec::Animations => {
                format!("self.{}.is_finite()", at(row))
            }
            Codec::Vec2 => format!(
                "self.{f}.x.is_finite() && self.{f}.y.is_finite()",
                f = at(row)
            ),
            _ => continue,
        };
        writeln!(
            w,
            "        if self.mask.has(StyleId::{id}) && !({test}) {{ return Err(StyleId::{id}); }}"
        )
        .unwrap();
    }
    writeln!(w, "        Ok(())").unwrap();
    writeln!(w, "    }}").unwrap();
    write_validate_domain(w, schema);
    writeln!(
        w,
        "    /// Set one row from an untyped value and mark it. The one place a producer"
    )
    .unwrap();
    writeln!(
        w,
        "    /// that names rows by id turns a value into a row; refused typed, nothing changed."
    )
    .unwrap();
    writeln!(w, "    pub fn set_dynamic(&mut self, id: StyleId, value: &StyleValue) -> Result<(), StyleValueError> {{").unwrap();
    // Dispatch disjoint length suffixes once; ordinary style text needs no conversion.
    // A metric's name is its value in this platform's column, or no row (LLP 1115.002 D6).
    // A length or number token's name is its value in the node's slice (LLP 1121 D7).
    w.push_str("        let measured = crate::style::theme::measured(id, value);\n        let value = measured.as_ref().unwrap_or(value);\n");
    w.push_str("        let metric = crate::style::metrics::of(id, value);\n        let Some(value) = metric.as_ref().map_or(Some(value), Option::as_ref) else { return Ok(()) };\n");
    w.push_str("        let (relative, converted) = crate::style::relative::prepare(id, value)?;\n        let value = converted.as_ref().unwrap_or(value);\n");
    writeln!(w, "        match id {{").unwrap();
    // Rows that convert alike share one conversion, then store by row: the
    // conversion (and its refusal) is written once per codec, not per row.
    let mut groups: Vec<(String, Vec<(String, String)>)> = Vec::new();
    for row in &schema.styles {
        let id = pascal(&row.field);
        if emit_grid_seam(w, &id, GridSeam::Dynamic) {
            continue;
        }
        let conv = match parse_codec(&row.codec) {
            Codec::U8 => format!(
                "{}::bits(value.text(id)?).ok_or(StyleValueError::UnknownEnumValue {{ style: id }})?",
                row.keywords.as_deref().expect("schema: u8 rows need keywords")
            ),
            Codec::Dimension => format!("value.dimension(id, {})?", row.admits_auto),
            Codec::LineHeight => "value.line_height(id)?".to_string(),
            Codec::F32 => "value.f32(id)?".to_string(),
            Codec::U16 => "value.int(id, 0.0, u16::MAX as f64)? as u16".to_string(),
            Codec::U32 => "value.int(id, 0.0, u32::MAX as f64)? as u32".to_string(),
            Codec::I32 => "value.int(id, i32::MIN as f64, i32::MAX as f64)? as i32".to_string(),
            Codec::AutoI32 => "value.auto_i32(id)?".to_string(),
            Codec::ColorValue => "value.color_value(id)?".to_string(),
            Codec::KeywordColor(keyword) => format!("value.keyword_color(id, {keyword:?})?"),
            Codec::Vec2 => "value.vec2(id)?".to_string(),
            Codec::Enum(name) if matches!(name.as_str(), "GridAutoFlow" | "JustifyItems" | "TextDecorationLine" | "ScrollSnapType" | "ScrollSnapAlign") => format!(
                "{name}::from_css(value.text(id)?).ok_or(StyleValueError::UnknownEnumValue {{ style: id }})?"
            ),
            Codec::Enum(name) => format!(
                "{name}::from_name(value.text(id)?).ok_or(StyleValueError::UnknownEnumValue {{ style: id }})?"
            ),
            Codec::Transitions => "Transitions::parse(value.text(id)?).map_err(|_| StyleValueError::BadTransition { style: id })?".to_string(),
            // Names resolve against the plan's `@keyframes` after this (LLP 1055 D5).
            // An exit must end (LLP 1063 D2), refused here as on the wire.
            Codec::Animations if row.ends => "Animations::parse(value.text(id)?).ok().filter(|a| a.validate_ending().is_ok()).ok_or(StyleValueError::BadAnimation { style: id })?".to_string(),
            Codec::Animations => "Animations::parse(value.text(id)?).map_err(|_| StyleValueError::BadAnimation { style: id })?".to_string(),
            Codec::CssValue { variant: "BackdropFilter", path, .. } => format!("{path}::check(&value.css_text(id)?).map_err(|reason| StyleValueError::BadBackdropFilter {{ style: id, reason }})?"),
            Codec::CssValue { path, error, .. } => format!("{path}::parse(&value.css_text(id)?).ok_or(StyleValueError::{error} {{ style: id }})?"),
            Codec::Tracks => "GridTracks::parse(&value.css_text(id)?).ok_or(StyleValueError::BadGridTracks { style: id })?".to_string(),
            Codec::Placement => "GridPlacement::parse(&value.css_text(id)?).ok_or(StyleValueError::BadGridPlacement { style: id })?".to_string(),
        };
        let conv = if row.separate {
            format!("({conv}).into()")
        } else {
            conv
        };
        match groups.iter_mut().find(|(c, _)| *c == conv) {
            Some((_, rows)) => rows.push((id, at(row))),
            None => groups.push((conv, vec![(id, at(row))])),
        }
    }
    for (conv, rows) in &groups {
        let pattern = rows
            .iter()
            .map(|(id, _)| format!("StyleId::{id}"))
            .collect::<Vec<_>>()
            .join(" | ");
        if let [(_, f)] = rows.as_slice() {
            writeln!(w, "            {pattern} => {{ self.{f} = {conv}; }}").unwrap();
        } else {
            writeln!(w, "            {pattern} => {{").unwrap();
            writeln!(w, "                let v = {conv};").unwrap();
            writeln!(w, "                match id {{").unwrap();
            for (id, f) in rows {
                writeln!(w, "                    StyleId::{id} => self.{f} = v,").unwrap();
            }
            writeln!(w, "                    _ => {{}}").unwrap();
            writeln!(w, "                }}").unwrap();
            writeln!(w, "            }}").unwrap();
        }
    }
    writeln!(w, "        }}").unwrap();
    writeln!(w, "        self.relative.put(id, relative);").unwrap();
    writeln!(w, "        self.mask.set(id);").unwrap();
    writeln!(w, "        Ok(())").unwrap();
    writeln!(w, "    }}").unwrap();
    writeln!(
        w,
        "    /// Read one row by id, untyped. Every codec has a form; nothing is skipped."
    )
    .unwrap();
    writeln!(w, "    pub fn get(&self, id: StyleId) -> RowValue<'_> {{").unwrap();
    writeln!(w, "        match id {{").unwrap();
    for row in &schema.styles {
        let id = pascal(&row.field);
        let f = &at(row);
        let expr = match parse_codec(&row.codec) {
            Codec::LineHeight => format!("RowValue::LineHeight(self.{f})"),
            Codec::Dimension => format!("RowValue::Dimension(self.{f}.clone())"),
            Codec::F32 | Codec::U8 | Codec::U16 | Codec::U32 | Codec::I32 => {
                format!("RowValue::Number(self.{f} as f64)")
            }
            Codec::ColorValue => format!("RowValue::ColorValue(self.{f})"),
            Codec::AutoI32 => format!("self.{f}.map(|n| RowValue::Number(f64::from(n))).unwrap_or(RowValue::Enum(\"auto\"))"),
            Codec::KeywordColor(keyword) => {
                format!("self.{f}.map(RowValue::ColorValue).unwrap_or(RowValue::Enum({keyword:?}))")
            }
            Codec::Vec2 => format!("RowValue::Vec2(self.{f})"),
            Codec::Enum(_) => format!("RowValue::Enum(self.{f}.name())"),
            Codec::Tracks => format!("RowValue::Tracks(&self.{f})"),
            Codec::Placement => format!("RowValue::Placement(&self.{f})"),
            Codec::Transitions => format!("RowValue::Transitions(&self.{f})"),
            Codec::Animations => format!("RowValue::Animations(&self.{f})"),
            Codec::CssValue { variant, .. } => format!("RowValue::{variant}(&self.{f})"),
        };
        writeln!(w, "            StyleId::{id} => {expr},").unwrap();
    }
    writeln!(w, "        }}").unwrap();
    writeln!(w, "    }}").unwrap();
    writeln!(w, "    /// Encode this patch (the rows in `self.mask`).").unwrap();
    writeln!(
        w,
        "    pub fn encode_patch(&self, w: &mut Writer) {{ self.encode_overlaid(self.mask, self.written, self, w); }}"
    )
    .unwrap();
    writeln!(w, "}}").unwrap();
    // OpCode is re-exported from exact_scene_schema.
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
