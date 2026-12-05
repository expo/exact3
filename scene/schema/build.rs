//! Generates `NodeType`, `PropKind`, `PropId`, `OpCode`, `ARIA_ROLES`, `ROLE_KEYS`,
//! and `CONTROLS` from `kernel/tables/schema.json` (P15 single table; LLP 1210.000 D1).

use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

const SCHEMA_PATH: &str = "../../kernel/tables/schema.json";

#[derive(Deserialize)]
struct Schema {
    #[serde(rename = "schemaVersion")]
    schema_version: u32,
    #[serde(rename = "nodeTypes")]
    node_types: Vec<NodeTypeRow>,
    #[serde(rename = "ariaRoles")]
    aria_roles: Vec<String>,
    props: Vec<PropRow>,
    opcodes: Vec<OpcodeRow>,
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
struct OpcodeRow {
    id: u16,
    name: String,
}

#[derive(Deserialize)]
struct RoleRow {
    role: String,
    #[serde(rename = "memberRoles")]
    member_roles: Vec<String>,
    #[serde(rename = "memberTags", default)]
    member_tags: Vec<String>,
    scope: String,
    axis: String,
    #[serde(default)]
    orientation: bool,
    #[serde(default)]
    wraps: bool,
    #[serde(default)]
    press: bool,
    #[serde(default)]
    ends: bool,
    #[serde(rename = "tabEntry", default)]
    tab_entry: Option<String>,
}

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

fn packed_table(ty: &str, rows: &[(u64, &str)]) -> (String, Vec<usize>) {
    let max = rows.iter().map(|(id, _)| *id).max().unwrap_or(0) as usize;
    assert!(max < 2 * rows.len() + 8, "{ty}: discriminants too sparse to pack");
    let mut names = vec![""; max + 1];
    for (id, name) in rows {
        assert!(name.is_ascii() && !name.contains(['"', '\\']), "{ty}: {name}");
        assert!(names[*id as usize].is_empty(), "{ty}: discriminant {id} twice");
        names[*id as usize] = name;
    }
    let (mut packed, mut ends) = (String::new(), Vec::new());
    for name in names {
        packed.push_str(name);
        ends.push(packed.len());
    }
    assert!(packed.len() <= usize::from(u16::MAX), "{ty}: names past u16 offsets");
    (packed, ends)
}

fn packed_name(ty: &str, rows: &[(u64, &str)]) -> String {
    let (packed, ends) = packed_table(ty, rows);
    format!("packed_name({packed:?}, &{ends:?}, self as usize)")
}

fn debug_from_name(w: &mut String, ty: &str, rows: &[(&str, &str)]) {
    let body = if rows.iter().all(|(ident, name)| ident == name) {
        "f.write_str(self.name())"
    } else {
        assert!(
            rows.iter().all(|(ident, name)| *ident == pascal(name)),
            "{ty}: a variant is spelled neither as its name nor as pascal(name)"
        );
        "debug_pascal(self.name(), f)"
    };
    writeln!(w, "impl ::core::fmt::Debug for {ty} {{").unwrap();
    writeln!(
        w,
        "    fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {{ {body} }}"
    )
    .unwrap();
    writeln!(w, "}}").unwrap();
}

fn generate(schema: &Schema) -> String {
    let mut o = String::new();
    let w = &mut o;
    w.push_str(concat!(
        "fn packed_name(names: &'static str, ends: &'static [u16], i: usize) -> &'static str {\n",
        "    let start = if i == 0 { 0 } else { usize::from(ends[i - 1]) };\n",
        "    &names[start..usize::from(ends[i])]\n",
        "}\n",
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
    writeln!(w, "pub const SCHEMA_VERSION: u32 = {};", schema.schema_version).unwrap();
    writeln!(w, "pub const ARIA_ROLES: &[&str] = &{:?};", schema.aria_roles).unwrap();
    // ---- NodeType --------------------------------------------------------
    writeln!(w, "#[repr(u8)]").unwrap();
    writeln!(w, "#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]").unwrap();
    writeln!(w, "pub enum NodeType {{").unwrap();
    for row in &schema.node_types {
        writeln!(w, "    {} = {},", row.name, row.id).unwrap();
    }
    writeln!(w, "}}").unwrap();
    writeln!(w, "impl NodeType {{").unwrap();
    writeln!(
        w,
        "    pub const ALL: [NodeType; {}] = [{}];",
        schema.node_types.len(),
        schema
            .node_types
            .iter()
            .map(|r| format!("NodeType::{}", r.name))
            .collect::<Vec<_>>()
            .join(", ")
    )
    .unwrap();
    writeln!(w, "    pub fn from_wire(value: u8) -> Option<Self> {{ match value {{").unwrap();
    for row in &schema.node_types {
        writeln!(w, "        {} => Some(NodeType::{}),", row.id, row.name).unwrap();
    }
    writeln!(w, "        _ => None, }} }}").unwrap();
    let nrows: Vec<(u64, &str)> =
        schema.node_types.iter().map(|r| (u64::from(r.id), r.name.as_str())).collect();
    writeln!(w, "    pub fn name(self) -> &'static str {{ {} }}", packed_name("NodeType", &nrows))
        .unwrap();
    writeln!(w, "    pub fn from_name(name: &str) -> Option<Self> {{ match name {{").unwrap();
    for row in &schema.node_types {
        writeln!(w, "        {:?} => Some(NodeType::{}),", row.name, row.name).unwrap();
    }
    writeln!(w, "        _ => None, }} }}").unwrap();
    writeln!(w, "}}").unwrap();
    let ndrows: Vec<(&str, &str)> =
        schema.node_types.iter().map(|r| (r.name.as_str(), r.name.as_str())).collect();
    debug_from_name(w, "NodeType", &ndrows);
    // ---- PropKind & PropId -----------------------------------------------
    writeln!(w, "#[repr(u8)]").unwrap();
    writeln!(w, "#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]").unwrap();
    writeln!(w, "pub enum PropKind {{ Str = 0, Bool = 1, Int = 2, Float = 3 }}").unwrap();
    writeln!(w, "impl PropKind {{").unwrap();
    writeln!(w, "    pub fn from_wire(value: u8) -> Option<Self> {{ match value {{ 0 => Some(PropKind::Str), 1 => Some(PropKind::Bool), 2 => Some(PropKind::Int), 3 => Some(PropKind::Float), _ => None }} }}").unwrap();
    writeln!(w, "}}").unwrap();
    writeln!(w, "#[repr(u16)]").unwrap();
    writeln!(w, "#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]").unwrap();
    writeln!(w, "pub enum PropId {{").unwrap();
    for row in &schema.props {
        writeln!(w, "    {} = {},", pascal(&row.name), row.id).unwrap();
    }
    writeln!(w, "}}").unwrap();
    writeln!(w, "impl PropId {{").unwrap();
    writeln!(
        w,
        "    pub const ALL: [PropId; {}] = [{}];",
        schema.props.len(),
        schema
            .props
            .iter()
            .map(|r| format!("PropId::{}", pascal(&r.name)))
            .collect::<Vec<_>>()
            .join(", ")
    )
    .unwrap();
    writeln!(w, "    pub fn image_hint(self) -> Option<(&'static [&'static str], &'static str)> {{ Some(match self {{").unwrap();
    for row in &schema.props {
        if let Some((values, native)) = &row.image_hint {
            writeln!(w, "        PropId::{} => (&{:?}, {:?}),", pascal(&row.name), values, native)
                .unwrap();
        }
    }
    writeln!(w, "        _ => return None, }}) }}").unwrap();
    writeln!(w, "    pub fn from_wire(value: u16) -> Option<Self> {{ match value {{").unwrap();
    for row in &schema.props {
        writeln!(w, "        {} => Some(PropId::{}),", row.id, pascal(&row.name)).unwrap();
    }
    writeln!(w, "        _ => None, }} }}").unwrap();
    let prows: Vec<(u64, &str)> =
        schema.props.iter().map(|r| (u64::from(r.id), r.name.as_str())).collect();
    writeln!(w, "    pub fn name(self) -> &'static str {{ {} }}", packed_name("PropId", &prows))
        .unwrap();
    writeln!(w, "    pub fn from_name(name: &str) -> Option<Self> {{ match name {{").unwrap();
    for row in &schema.props {
        writeln!(w, "        {:?} => Some(PropId::{}),", row.name, pascal(&row.name)).unwrap();
    }
    writeln!(w, "        _ => None, }} }}").unwrap();
    let styleable: Vec<String> = schema
        .props
        .iter()
        .filter(|r| r.styleable)
        .map(|r| format!("PropId::{}", pascal(&r.name)))
        .collect();
    writeln!(
        w,
        "    pub fn styleable(self) -> bool {{ {} }}",
        if styleable.is_empty() {
            "false".into()
        } else {
            format!("matches!(self, {})", styleable.join(" | "))
        }
    )
    .unwrap();
    writeln!(w, "    pub fn kind(self) -> PropKind {{ match self {{").unwrap();
    for row in &schema.props {
        let kind = match row.kind.as_str() {
            "str" => "Str",
            "bool" => "Bool",
            "int" => "Int",
            _ => "Float",
        };
        writeln!(w, "        PropId::{} => PropKind::{kind},", pascal(&row.name)).unwrap();
    }
    writeln!(w, "    }} }}").unwrap();
    let measure: Vec<String> = schema
        .props
        .iter()
        .filter(|r| r.measure)
        .map(|r| format!("PropId::{}", pascal(&r.name)))
        .collect();
    writeln!(
        w,
        "    pub fn affects_measure(self) -> bool {{ {} }}",
        if measure.is_empty() {
            "false".into()
        } else {
            format!("matches!(self, {})", measure.join(" | "))
        }
    )
    .unwrap();
    writeln!(w, "}}").unwrap();
    let pidents: Vec<String> = schema.props.iter().map(|r| pascal(&r.name)).collect();
    let pdrows: Vec<(&str, &str)> =
        pidents.iter().zip(&schema.props).map(|(i, r)| (i.as_str(), r.name.as_str())).collect();
    debug_from_name(w, "PropId", &pdrows);
    // ---- OpCode ----------------------------------------------------------
    writeln!(w, "#[repr(u16)]").unwrap();
    writeln!(w, "#[derive(Clone, Copy, PartialEq, Eq, Hash)]").unwrap();
    writeln!(w, "pub enum OpCode {{").unwrap();
    for row in &schema.opcodes {
        writeln!(w, "    {} = {},", row.name, row.id).unwrap();
    }
    writeln!(w, "}}").unwrap();
    writeln!(w, "impl OpCode {{").unwrap();
    writeln!(
        w,
        "    pub const ALL: [OpCode; {}] = [{}];",
        schema.opcodes.len(),
        schema.opcodes.iter().map(|r| format!("OpCode::{}", r.name)).collect::<Vec<_>>().join(", ")
    )
    .unwrap();
    writeln!(w, "    pub fn from_wire(value: u16) -> Option<Self> {{ match value {{").unwrap();
    for row in &schema.opcodes {
        writeln!(w, "        {} => Some(OpCode::{}),", row.id, row.name).unwrap();
    }
    writeln!(w, "        _ => None, }} }}").unwrap();
    let orows: Vec<(u64, &str)> =
        schema.opcodes.iter().map(|r| (u64::from(r.id), r.name.as_str())).collect();
    writeln!(w, "    pub fn name(self) -> &'static str {{ {} }}", packed_name("OpCode", &orows))
        .unwrap();
    writeln!(w, "}}").unwrap();
    let odrows: Vec<(&str, &str)> =
        schema.opcodes.iter().map(|r| (r.name.as_str(), r.name.as_str())).collect();
    debug_from_name(w, "OpCode", &odrows);
    // ---- Controls --------------------------------------------------------
    w.push_str(concat!(
        "#[derive(Debug, Clone, Copy, PartialEq, Eq)]\n",
        "pub enum Fidelity { Exact, BestEffort, None }\n",
        "pub const CONTROL_HOSTS: [&str; 7] = [\"ios\", \"macos\", \"web\", \"linux\", \"windows\", \"terminal\", \"android\"];\n",
        "#[derive(Debug, Clone, Copy, PartialEq, Eq)]\n",
        "pub struct ControlRow {\n",
        "    pub control: &'static str,\n",
        "    pub state: Option<&'static str>,\n",
        "    pub parameter: &'static str,\n",
        "    pub hosts: [(Fidelity, &'static str); 7],\n",
        "}\n",
        "pub const CONTROLS: &[ControlRow] = &[\n",
    ));
    for [control, parameter, hosts @ ..] in &schema.controls {
        let (name, state) =
            control.split_once(':').map_or((control.as_str(), None), |(n, s)| (n, Some(s)));
        let cells: Vec<String> = hosts
            .iter()
            .map(|cell| {
                let (f, why) = cell.split_once(": ").unwrap_or((cell.as_str(), ""));
                let f = match f {
                    "exact" => "Exact",
                    "best-effort" => "BestEffort",
                    _ => "None",
                };
                format!("(Fidelity::{f}, {why:?})")
            })
            .collect();
        writeln!(
            w,
            "    ControlRow {{ control: {name:?}, state: {state:?}, parameter: {parameter:?}, hosts: [{}] }},",
            cells.join(", ")
        )
        .unwrap();
    }
    w.push_str("];\n");
    // ---- RoleKeys --------------------------------------------------------
    w.push_str(concat!(
        "#[derive(Debug, Clone, Copy, PartialEq, Eq)]\n",
        "pub enum RoleAxis { Both, Horizontal, Vertical }\n",
        "#[derive(Debug)]\n",
        "pub struct RoleKeys {\n",
        "    pub role: &'static str,\n",
        "    pub member_roles: &'static [&'static str],\n",
        "    pub member_tags: &'static [&'static str],\n",
        "    pub descendants: bool,\n",
        "    pub axis: RoleAxis,\n",
        "    pub orientation: bool,\n",
        "    pub wraps: bool,\n",
        "    pub press: bool,\n",
        "    pub ends: bool,\n",
        "    pub tab_entry: Option<PropId>,\n",
        "}\n",
        "pub const ROLE_KEYS: &[RoleKeys] = &[\n",
    ));
    for row in &schema.roles {
        let entry = match row.tab_entry.as_deref() {
            Some("aria-checked") => "Some(PropId::AccessibilityChecked)",
            Some("aria-selected") => "Some(PropId::AccessibilitySelected)",
            None => "None",
            other => panic!("unexpected tabEntry {other:?}"),
        };
        writeln!(
            w,
            "    RoleKeys {{ role: {:?}, member_roles: &{:?}, member_tags: &{:?}, descendants: {}, axis: RoleAxis::{}, orientation: {}, wraps: {}, press: {}, ends: {}, tab_entry: {entry} }},",
            row.role,
            row.member_roles,
            row.member_tags,
            row.scope == "descendants",
            pascal(&row.axis),
            row.orientation,
            row.wraps,
            row.press,
            row.ends
        )
        .unwrap();
    }
    w.push_str("];\n");
    o
}

fn strip_prose(value: serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Object(map) => serde_json::Value::Object(
            map.into_iter()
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

fn schema_digest(manifest: &std::path::Path, raw: &str) -> u64 {
    const CODEC_PATHS: [&str; 12] = [
        "../vendor/taffy/src/style/grid.rs",
        "../vendor/taffy/src/style/grid/tracks.rs",
        "build.rs",
        "build/codec.rs",
        "src/style/calc/wire.rs",
        "src/style/calc/parse.rs",
        "src/style/relative.rs",
        "src/style/relative/wire.rs",
        "src/style/grid.rs",
        "src/style/grid/parse.rs",
        "src/wire/codec.rs",
        "src/wire/ops.rs",
    ];
    let value: serde_json::Value = serde_json::from_str(raw).expect("valid schema.json");
    let canonical = serde_json::to_string(&strip_prose(value)).expect("canonical schema");
    let mut hasher = Sha256::new();
    hasher.update(b"exact-kernel-schema-v1\0");
    hasher.update(canonical.as_bytes());
    let kernel_dir = manifest.join("../../kernel");
    for path in CODEC_PATHS {
        let full = kernel_dir.join(path);
        if let Ok(source) = fs::read_to_string(&full) {
            println!("cargo:rerun-if-changed={}", full.display());
            hasher.update(b"\0wire-codec\0");
            hasher.update(path.as_bytes());
            hasher.update(b"\0");
            hasher.update(
                source
                    .split_once("\n#[cfg(test)]\n")
                    .map_or(source.as_str(), |(production, _)| production)
                    .as_bytes(),
            );
        }
    }
    let bytes = hasher.finalize();
    let mut first = [0u8; 8];
    first.copy_from_slice(&bytes[..8]);
    u64::from_le_bytes(first)
}

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let schema_path = manifest.join(SCHEMA_PATH);
    println!("cargo:rerun-if-changed={}", schema_path.display());
    println!("cargo:rerun-if-changed=build.rs");
    let raw = fs::read_to_string(&schema_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", schema_path.display()));
    let schema: Schema = serde_json::from_str(&raw).expect("valid schema.json");
    let digest = schema_digest(&manifest, &raw);
    let mut generated = generate(&schema);
    writeln!(generated, "pub const SCHEMA_DIGEST: u64 = {digest:#018x};").unwrap();
    let out = PathBuf::from(env::var("OUT_DIR").unwrap()).join("scene_schema.rs");
    fs::write(out, generated).unwrap();
}
