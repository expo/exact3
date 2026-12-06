//! The plan schema owns row names and header presence. The kernel schema owns
//! the ordinals inside node and binding rows. Only their names enter this crate.
use exact_kernel::{NodeType, PropId, StyleId, SCHEMA_DIGEST};
use serde_json::Value;
use std::{env, fmt::Write, fs, path::PathBuf};

#[path = "src/paint_field.rs"]
mod paint_field;
/// The prelude `paint_field` names when the crate builds without `std`; this script, a
/// host program, has `std` and needs nothing from it.
#[cfg(exact_core_no_std)]
mod vocab {
    pub mod no_std_prelude {}
}

macro_rules! admission {
    (lowered { $($prop:ident => $rule:expr,)* } refused { $($no:ident,)* } native_readers { $(($bit:literal, [$($reader:ident),*]),)* } scene_readers { $(($scene_bit:literal, [$($scene_reader:ident),*]),)* } native_tables { $($shown:ident,)* } scene_nodes { $($node:ident => $kind:ident,)* } constructs { $(($key:literal, $lower:expr),)* } unread { $($unread:ident,)* } guards { $(($guarded:ident, $call:ident),)* } lists { $(($list:literal, $list_rule:expr),)* } mutation_work { $($mutation:literal,)* } native { $($native:literal,)* } field_events { $($field:literal,)* }) => {
        fn admission(image_nodes: bool, native: bool, field_events: bool, metadata: bool) -> String {
            let mut out = String::from("pub(crate) const SUPPORT: &[(&str, Lower)] = &[\n");
            // A property with no row of its own is carried as a column of the schema's
            // kind for it: its ordinal and kind, in ordinal order.
            let mut carried = std::collections::BTreeMap::new();
            for prop in PropId::ALL {
                if prop == PropId::ImageSource && !image_nodes {continue;}
                let rule = match prop {
                    $(PropId::$prop => stringify!($rule),)*
                    p if [$(PropId::$no),*].contains(&p) => continue,
                    p if native && [$(PropId::$shown),*].contains(&p) => continue,
                    $($(PropId::$scene_reader if native && !metadata => continue,)*)*
                    // The kernel's table of attribute lengths: a value outside a
                    // property's grammar is unset by the current engine.
                    p if exact_kernel::svg::length::AttributeLength::of(p).is_some() => continue,
                    p => {
                        carried.insert(p as u16, p.kind() as u8);
                        continue;
                    }
                };
                writeln!(out, "(\"prop.{}\", {rule}),", prop.name()).unwrap();
            }
            for id in StyleId::ALL {
                let name = id.name();
                let text = match id {
                    StyleId::LineHeight => Some("LINE_HEIGHT"),
                    StyleId::FontStyle => Some("FONT_STYLE"),
                    StyleId::FontVariantNumeric => Some("FONT_VARIANT_NUMERIC"),
                    StyleId::FontFamily => Some("FONT_FAMILY"),
                    _ => None,
                };
                if let Some(prop) = text {
                    writeln!(out, "(\"style.{name}\", Style(P::{prop})),").unwrap();
                } else if paint_field::field(name).is_some() {
                    writeln!(out, "(\"style.{name}\", Paint({})),", id as u16).unwrap();
                }
            }
            $(if image_nodes || $key != "node.Image" {
                writeln!(out, "({:?}, {}),", $key, stringify!($lower)).unwrap();
            })*
            if native { $(writeln!(out,"({:?}, Metadata),",$native).unwrap();)* }
            if metadata { $(writeln!(out, "(\"node.{}\", Node(LayoutKind::{})),", NodeType::$node.name(), stringify!($kind)).unwrap();)* }
            if field_events { $(writeln!(out,"({:?}, Metadata),",$field).unwrap();)* }
            out.push_str("];\n");
            out.push_str("#[cfg(exact_native)] pub(crate) fn native_reader(prop: u16) -> u8 { match prop {\n");
            if native {
                $($(writeln!(out, "{} => {},", PropId::$reader as u16, $bit).unwrap();)*)*
            }
            if metadata {
                $($(writeln!(out, "{} => {},", PropId::$scene_reader as u16, $scene_bit).unwrap();)*)*
            }
            out.push_str("_ => 0, } }\n");
            out.push_str("pub(crate) const LIST_SUPPORT: &[(&str, Lower)] = &[\n");
            $(writeln!(out, "({:?}, {}),", $list, stringify!($list_rule)).unwrap();)*
            out.push_str("];\n");
            out.push_str("pub(crate) const MUTATION_WORK: &[&str] = &[\n");
            $(writeln!(out, "{:?},", $mutation).unwrap();)*
            out.push_str("];\n");
            out.push_str("pub(crate) const CARRIED: &[(u16, u8)] = &[\n");
            for (id, kind) in carried {
                writeln!(out, "({id}, {kind}),").unwrap();
            }
            out.push_str("];\n");
            unread(&mut out, &[$(StyleId::$unread),*]);
            out.push_str("pub(crate) const GUARD_CALLS: &[(u16, exact_plan::Stdlib)] = &[\n");
            $(writeln!(out, "({}, exact_plan::Stdlib::{}),", StyleId::$guarded as u16, stringify!($call)).unwrap();)*
            out.push_str("];\n");
            out
        }
    };
}
include!("tables/admission.in");

fn main() {
    println!("cargo:rerun-if-changed=tables/admission.in");
    println!("cargo:rerun-if-changed=src/paint_field.rs");
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let schema = "../../plan/tables/format.json";
    println!("cargo:rerun-if-changed={schema}");
    let format: Value = serde_json::from_slice(&fs::read(schema).unwrap()).unwrap();
    assert_eq!(format["formatVersion"], 6);
    let mut out = format!("pub const KERNEL_DIGEST: u64 = {SCHEMA_DIGEST};\n");
    let nodes = NodeType::ALL.map(|v| (v as u16, v.name()));
    names(&mut out, "NODES", nodes);
    let scene = "../../scene/tables/scene.json";
    println!("cargo:rerun-if-changed={scene}");
    let table: Value = serde_json::from_slice(&fs::read(scene).unwrap()).unwrap();
    let heading = rows(&table["tables"])
        .find(|r| r["name"] == "Heading")
        .unwrap();
    let level = rows(&heading["fields"]).find(|f| f[0] == "level").unwrap();
    let bounds = &level[2];
    writeln!(out, "pub const HEADING_LEVEL: [u32; 2] = {bounds};").unwrap();
    println!("cargo:rustc-check-cfg=cfg(exact_native)");
    println!("cargo:rustc-check-cfg=cfg(exact_scene_admission)");
    let native = env::var_os("CARGO_CFG_EXACT_NATIVE").is_some();
    let metadata = native && env::var_os("CARGO_CFG_EXACT_SCENE_ADMISSION").is_some();
    let field_events = native && env::var_os("CARGO_CFG_EXACT_CANVAS_FIELD_EVENTS").is_some();
    let images = env::var_os("CARGO_CFG_EXACT_CANVAS_IMAGES").is_some();
    let image_nodes = images
        && (env::var_os("CARGO_CFG_EXACT_VECTORS").is_none()
            || env::var_os("CARGO_CFG_EXACT_VECTOR_IMAGES").is_some());
    fs::write(
        output.join("admission.rs"),
        admission(image_nodes, native, field_events, metadata),
    )
    .unwrap();
    writeln!(out, "pub const IMAGE_NODES: bool = {image_nodes};").unwrap();
    // Each selection that changes what is admitted records its own census and ledger.
    let catalogue = if image_nodes {
        "-images"
    } else if field_events {
        "-fields"
    } else if native {
        "-native"
    } else {
        ""
    };
    writeln!(out, "pub const CATALOGUE: &str = {catalogue:?};").unwrap();
    if native {
        let keyboards: Vec<_> = rows(&table["field_traits"]["keyboard"])
            .flat_map(|row| row[0].as_str().unwrap().split_ascii_whitespace())
            .collect();
        writeln!(out, "pub const KEYBOARDS: &[&str] = &{keyboards:?};").unwrap();
    }
    out.push_str("pub const ROLES: &[(&str, u32)] = &[");
    let selected = |role: &&Value| images || role["feature"] != "images";
    for (i, role) in rows(&table["roles"]).filter(selected).enumerate() {
        for token in
            std::iter::once(&role["name"]).chain(role["aliases"].as_array().into_iter().flatten())
        {
            writeln!(out, "({:?}, {i}),", token.as_str().unwrap()).unwrap();
        }
    }
    out.push_str("];\n");
    // The scene's accessibility states a property authors: the property's ordinal, the
    // state's bit, and the word a string property holds for it (a boolean holds true).
    out.push_str("pub const STATES: &[(u16, u32, &str)] = &[\n");
    for (bit, state) in rows(&table["states"]).enumerate() {
        let Some(prop) = state["prop"].as_str() else {
            continue;
        };
        let id = PropId::ALL.into_iter().find(|p| p.name() == prop);
        let id = id.expect("a state's property is in the kernel schema") as u16;
        let word = state["word"].as_str().unwrap_or_default();
        writeln!(out, "({id}, {}, {word:?}),", 1u32 << bit).unwrap();
    }
    out.push_str("];\n");
    // The two properties a host reads as a node's flags.
    writeln!(
        out,
        "pub const FLAGS: [u16; 2] = [{}, {}];",
        PropId::Focusable as u16,
        PropId::Disabled as u16,
    )
    .unwrap();
    // The valued state's bit, and the properties a range's value is read from: ARIA's
    // current value, minimum and maximum.
    let valued = rows(&table["states"]).position(|state| state["name"] == "valued");
    writeln!(
        out,
        "pub const VALUED: u32 = {};\npub const RANGE: [u16; 3] = [{}, {}, {}];",
        1u32 << valued.expect("the scene has a valued state"),
        PropId::AccessibilityValueNow as u16,
        PropId::AccessibilityValueMin as u16,
        PropId::AccessibilityValueMax as u16,
    )
    .unwrap();
    names(&mut out, "PROPS", PropId::ALL.map(|v| (v as u16, v.name())));
    names(
        &mut out,
        "STYLES",
        StyleId::ALL.map(|v| (v as u16, v.name())),
    );
    let tables = rows(&format["tables"]);
    writeln!(
        out,
        "pub fn section_counts(p: &Plan) -> [(&'static str, usize); {}] {{ [",
        tables.len() + 3
    )
    .unwrap();
    for row in tables {
        let key = row["name"].as_str().unwrap();
        writeln!(out, "(\"table.{key}\", p.{key}.len()),").unwrap();
    }
    for key in ["strings", "code", "data"] {
        writeln!(out, "(\"pool.{key}\", p.{key}.len()),").unwrap();
    }
    out.push_str("] }\n");
    out.push_str("pub fn header(p: &Plan, visit: &mut dyn FnMut(&str)) {\n");
    for field in rows(&format["header"]) {
        let key = field["name"].as_str().unwrap();
        let active = match field["codec"].as_str().unwrap() {
            "string" => format!("!p.{key}.is_empty()"),
            opt if opt.starts_with("opt:") => format!("p.{key}.is_some()"),
            unknown => panic!("declare header presence for {unknown}"),
        };
        writeln!(out, "if {active} {{visit(\"header.{key}\");}}").unwrap();
    }
    out.push_str("}\n");
    out.push_str("pub fn features(p: &Plan, visit: &mut dyn FnMut(&str, &str)) {\n");
    for row in rows(&format["tables"]) {
        let table = row["name"].as_str().unwrap();
        let mut body = String::new();
        for field in rows(&row["fields"]) {
            let key = field["name"].as_str().unwrap();
            let codec = field["codec"].as_str().unwrap();
            let label = format!("{table}.{key}");
            if codec.starts_with("enum:") && !matches!(table, "bindings" | "stack_members") {
                writeln!(body, "visit(\"{label}.\", r.{key}.name());").unwrap();
            } else if let Some(condition) = semantic_presence(table, key) {
                writeln!(body, "if {condition} {{visit({label:?}, \"\");}}").unwrap();
            } else if matches!(
                table,
                "resources" | "routes" | "timers" | "modules" | "mutations" | "sequences" | "slots"
            ) {
                let condition = match codec {
                    "bool" => format!("r.{key}"),
                    "bytes" | "code" => format!("r.{key}.len != 0"),
                    s if s.starts_with("opt:") => format!("r.{key}.is_some()"),
                    s if s.starts_with("range:") => format!("!r.{key}.is_empty()"),
                    "u16" | "u32" => format!("r.{key} != 0"),
                    "str" if matches!(key, "pages" | "request" | "sync" | "substitute") => {
                        format!("!p.str(r.{key}).is_empty()")
                    }
                    "u8" if key == "wait" => {
                        writeln!(
                            body,
                            "if r.wait != 0 {{visit(\"{label}.\", &r.wait.to_string());}}"
                        )
                        .unwrap();
                        continue;
                    }
                    _ => continue,
                };
                writeln!(body, "if {condition} {{visit({label:?}, \"\");}}").unwrap();
            }
        }
        if !body.is_empty() {
            writeln!(out, "for r in p.{table}.iter() {{ {body} }}").unwrap();
        }
    }
    out.push_str("}\n");
    fs::write(output.join("catalog.rs"), out).unwrap();
    fs::write(output.join("kernel_vocab.rs"), kernel_vocab()).unwrap();
}

fn kernel_vocab() -> String {
    use exact_kernel::style::metrics::{length_in, Column};
    use exact_kernel::style::relative::column_index;
    let mut out = String::new();
    out.push_str(
        "#[derive(Clone, Copy, Debug, PartialEq, Eq)]\n#[repr(u8)]\npub enum NodeType {\n",
    );
    for v in NodeType::ALL {
        writeln!(out, "    {v:?} = {},", v as u8).unwrap();
    }
    out.push_str("}\nimpl NodeType {\n    pub const ALL: [Self; ");
    write!(out, "{}] = [\n", NodeType::ALL.len()).unwrap();
    for v in NodeType::ALL {
        writeln!(out, "        Self::{v:?},").unwrap();
    }
    out.push_str("    ];\n    pub fn from_wire(v: u8) -> Option<Self> {\n        match v {\n");
    for v in NodeType::ALL {
        writeln!(out, "            {} => Some(Self::{v:?}),", v as u8).unwrap();
    }
    out.push_str("            _ => None,\n        }\n    }\n    pub fn variant_name(self) -> &'static str {\n        match self {\n");
    for v in NodeType::ALL {
        writeln!(out, "            Self::{v:?} => {:?},", format!("{v:?}")).unwrap();
    }
    out.push_str(
        "        }\n    }\n    pub fn scrolls_by_default(self) -> bool {\n        match self {\n",
    );
    for v in NodeType::ALL {
        if v.scrolls_by_default() {
            writeln!(out, "            Self::{v:?} => true,").unwrap();
        }
    }
    out.push_str("            _ => false,\n        }\n    }\n}\n");

    out.push_str("#[derive(Clone, Copy, Debug, PartialEq, Eq)]\n#[repr(u16)]\npub enum PropId {\n");
    for v in PropId::ALL {
        writeln!(out, "    {v:?} = {},", v as u16).unwrap();
    }
    out.push_str("}\n");

    out.push_str(
        "#[derive(Clone, Copy, Debug, PartialEq, Eq)]\n#[repr(u16)]\npub enum StyleId {\n",
    );
    for v in StyleId::ALL {
        writeln!(out, "    {v:?} = {},", v as u16).unwrap();
    }
    out.push_str(
        "}\nimpl StyleId {\n    pub fn from_bit(bit: u32) -> Option<Self> {\n        match bit {\n",
    );
    for v in StyleId::ALL {
        writeln!(out, "            {} => Some(Self::{v:?}),", v as u32).unwrap();
    }
    out.push_str("            _ => None,\n        }\n    }\n    pub fn name(self) -> &'static str {\n        match self {\n");
    for v in StyleId::ALL {
        writeln!(out, "            Self::{v:?} => {:?},", v.name()).unwrap();
    }
    out.push_str("        }\n    }\n}\n");

    let overflows = [
        exact_kernel::Overflow::Visible,
        exact_kernel::Overflow::Clip,
        exact_kernel::Overflow::Hidden,
        exact_kernel::Overflow::Scroll,
        exact_kernel::Overflow::Auto,
    ];
    out.push_str("#[derive(Clone, Copy, Debug, PartialEq, Eq)]\npub enum Overflow {\n");
    for v in overflows {
        writeln!(out, "    {v:?},").unwrap();
    }
    out.push_str("}\nimpl Overflow {\n    pub fn from_name(name: &str) -> Option<Self> {\n        match name {\n");
    for v in overflows {
        for css in ["visible", "clip", "hidden", "scroll", "auto"] {
            if exact_kernel::Overflow::from_name(css) == Some(v) {
                writeln!(out, "            {css:?} => Some(Self::{v:?}),").unwrap();
            }
        }
    }
    out.push_str("            _ => None,\n        }\n    }\n    pub fn computed(self, other: Self) -> Self {\n        match (self, other) {\n");
    for a in overflows {
        for b in overflows {
            let c = a.computed(b);
            writeln!(
                out,
                "            (Self::{a:?}, Self::{b:?}) => Self::{c:?},"
            )
            .unwrap();
        }
    }
    out.push_str("        }\n    }\n}\n");

    writeln!(
        out,
        "#[derive(Clone, Copy, Debug, PartialEq, Eq)]\n#[repr(u8)]\npub enum WhiteSpace {{ PreWrap = {} }}\n",
        exact_kernel::WhiteSpace::PreWrap as u8,
    )
    .unwrap();

    let cols = [
        Column::Web,
        Column::Ios,
        Column::Mac,
        Column::Neutral,
        Column::Material,
        Column::Terminal,
    ];
    out.push_str("#[derive(Clone, Copy, Debug, PartialEq, Eq)]\npub enum Column {\n");
    for c in cols {
        writeln!(out, "    {c:?},").unwrap();
    }
    out.push_str("}\npub fn column_index(column: Column) -> usize {\n    match column {\n");
    for c in cols {
        writeln!(out, "        Column::{c:?} => {},", column_index(c)).unwrap();
    }
    out.push_str(
        "    }\n}\npub fn list_row_inset(column: Column) -> Option<f32> {\n    match column {\n",
    );
    for c in cols {
        let v = length_in(exact_kernel::metric::LIST_ROW_INSET, c, 0., 0.);
        writeln!(out, "        Column::{c:?} => {v:?},").unwrap();
    }
    out.push_str("    }\n}\n");
    out
}

/// The first selection bit of a row with no unit, above the bits of a product's entry
/// (`exact_core_plan::LISTS` is the highest of those).
const UNREAD_BIT: u32 = 512;

/// The style rows with no unit. Each has a selection bit and a function of its own that
/// knows its key, so that a product whose links do not select the row holds none of it
/// and a link map names the row a product does hold. The whole table is the generator's
/// and the dynamic loader's.
fn unread(out: &mut String, rows: &[StyleId]) {
    let bit = |at: usize| {
        UNREAD_BIT
            .checked_shl(at as u32)
            .filter(|bit| *bit != 0)
            .expect("a selection bit for each row with no unit")
    };
    let all = (0..rows.len()).fold(0, |all, at| all | bit(at));
    writeln!(out, "pub(crate) const UNREAD_ROWS: u32 = {all};").unwrap();
    out.push_str("pub(crate) const UNREAD: &[(&str, u16, u32)] = &[\n");
    for (at, id) in rows.iter().enumerate() {
        writeln!(
            out,
            "(\"style.{}\", {}, {}),",
            id.name(),
            *id as u16,
            bit(at)
        )
        .unwrap();
    }
    out.push_str("];\npub(crate) mod unread {\n");
    for id in rows {
        let name = id.name();
        writeln!(
            out,
            "#[inline(never)] pub(crate) fn {name}(key: &str) -> bool {{ key == \"style.{name}\" }}"
        )
        .unwrap();
    }
    out.push_str("}\n#[inline(always)] pub(crate) fn unread_key<const SELECT: u32>(rows: u32, key: &str) -> bool {\nfalse");
    for (at, id) in rows.iter().enumerate() {
        let (bit, name) = (bit(at), id.name());
        write!(
            out,
            " || (SELECT & {bit} != 0 && rows & {bit} != 0 && unread::{name}(key))"
        )
        .unwrap();
    }
    out.push_str("\n}\n#[inline(always)] pub(crate) fn unread_style<const ROWS: u32>(style: u16) -> bool {\nfalse");
    for (at, id) in rows.iter().enumerate() {
        write!(
            out,
            " || (ROWS & {} != 0 && style == {})",
            bit(at),
            *id as u16
        )
        .unwrap();
    }
    out.push_str("\n}\n");
}

fn rows(value: &Value) -> std::slice::Iter<'_, Value> {
    value.as_array().expect("schema array").iter()
}

fn names(out: &mut String, group: &str, rows: impl IntoIterator<Item = (u16, &'static str)>) {
    let rows: std::collections::BTreeMap<_, _> = rows.into_iter().collect();
    writeln!(out, "pub const {group}: &[(u16, &str)] = &[").unwrap();
    for (id, name) in rows {
        writeln!(out, "({id}, {name:?}),").unwrap();
    }
    out.push_str("];\n");
}

// These options have a presence rule beyond their field's wire codec.
fn semantic_presence(table: &str, key: &str) -> Option<&'static str> {
    Some(match (table, key) {
        ("fetches", "method") => r#"p.str(r.method) != "GET""#,
        ("fetches", "params") => "!r.params.is_empty()",
        ("fetches", "headers") => "!r.headers.is_empty()",
        ("fetches", "body") => "!p.str(r.body).is_empty()",
        ("fetches", "document") => r#"p.str(r.body) == "graphql""#,
        ("fetches", "pointer") => "!p.str(r.pointer).is_empty()",
        ("timers" | "sequences", "gate") => "r.gated",
        ("timers" | "sequences", "key") => "r.keyed",
        _ => return None,
    })
}
