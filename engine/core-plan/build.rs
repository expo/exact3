//! The plan schema owns row names and header presence. The kernel schema owns
//! the ordinals inside node and binding rows. Only their names enter this crate.
use exact_kernel::{NodeType, PropId, StyleId, SCHEMA_DIGEST};
use serde_json::Value;
use std::{env, fmt::Write, fs, path::PathBuf};

macro_rules! admission {
    (lowered { $($prop:ident => $rule:expr,)* } refused { $($no:ident,)* } constructs { $(($key:literal, $lower:expr),)* } native { $($native:literal,)* } field_events { $($field:literal,)* }) => {
        fn admission(image_nodes: bool, native: bool, field_events: bool) -> String {
            let mut out = String::from("pub(crate) const SUPPORT: &[(&str, Lower)] = &[\n");
            for prop in PropId::ALL {
                if prop == PropId::ImageSource && !image_nodes {continue;}
                let rule = match prop {
                    $(PropId::$prop => stringify!($rule),)*
                    $(PropId::$no)|* => continue,
                };
                writeln!(out, "(\"prop.{}\", {rule}),", prop.name()).unwrap();
            }
            $(if image_nodes || $key != "node.Image" {
                writeln!(out, "({:?}, {}),", $key, stringify!($lower)).unwrap();
            })*
            if native { $(writeln!(out,"({:?}, Metadata),",$native).unwrap();)* }
            if field_events { $(writeln!(out,"({:?}, Metadata),",$field).unwrap();)* }
            out.push_str("];\n");
            out
        }
    };
}
include!("tables/admission.in");

fn main() {
    println!("cargo:rerun-if-changed=tables/admission.in");
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let schema = "../../plan/tables/format.json";
    println!("cargo:rerun-if-changed={schema}");
    let format: Value = serde_json::from_slice(&fs::read(schema).unwrap()).unwrap();
    assert_eq!(format["formatVersion"], 6);
    let mut out = format!("pub const KERNEL_DIGEST: u64 = {SCHEMA_DIGEST};\n");
    let nodes = NodeType::ALL.map(|v| (v as u16, v.name()));
    names(&mut out, "NODES", nodes);
    // The node kinds that can hold no text, by id, so a product's check names no strings.
    let free = [NodeType::View, NodeType::ScrollView, NodeType::Pressable].map(|v| v as u16);
    writeln!(out, "pub const TEXT_FREE_NODES: [u16; 3] = {free:?};").unwrap();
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
    let native = env::var_os("CARGO_CFG_EXACT_NATIVE").is_some();
    let field_events = native && env::var_os("CARGO_CFG_EXACT_CANVAS_FIELD_EVENTS").is_some();
    let images = env::var_os("CARGO_CFG_EXACT_CANVAS_IMAGES").is_some();
    let image_nodes = images
        && (env::var_os("CARGO_CFG_EXACT_VECTORS").is_none()
            || env::var_os("CARGO_CFG_EXACT_VECTOR_IMAGES").is_some());
    fs::write(
        output.join("admission.rs"),
        admission(image_nodes, native, field_events),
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
    names(&mut out, "PROPS", PropId::ALL.map(|v| (v as u16, v.name())));
    names(
        &mut out,
        "STYLES",
        StyleId::ALL.map(|v| (v as u16, v.name())),
    );
    out.push_str("pub fn tables(p: &Plan) -> Vec<(&'static str, usize)> { vec![\n");
    for row in rows(&format["tables"]) {
        let key = row["name"].as_str().unwrap();
        writeln!(out, "({key:?}, p.{key}.len()),").unwrap();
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
        writeln!(out, "if {active} {{visit({key:?});}}").unwrap();
    }
    out.push_str("}\n");
    out.push_str("pub fn features(p: &Plan, visit: &mut dyn FnMut(String)) {\n");
    for row in rows(&format["tables"]) {
        let table = row["name"].as_str().unwrap();
        let mut body = String::new();
        for field in rows(&row["fields"]) {
            let key = field["name"].as_str().unwrap();
            let codec = field["codec"].as_str().unwrap();
            let label = format!("{table}.{key}");
            if codec.starts_with("enum:") && !matches!(table, "bindings" | "stack_members") {
                writeln!(body, "visit(format!(\"{label}.{{}}\", r.{key}.name()));").unwrap();
            } else if let Some(condition) = semantic_presence(table, key) {
                writeln!(body, "if {condition} {{visit({label:?}.into());}}").unwrap();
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
                            "if r.wait != 0 {{visit(format!(\"{label}.{{}}\", r.wait));}}"
                        )
                        .unwrap();
                        continue;
                    }
                    _ => continue,
                };
                writeln!(body, "if {condition} {{visit({label:?}.into());}}").unwrap();
            }
        }
        if !body.is_empty() {
            writeln!(out, "for r in p.{table}.iter() {{ {body} }}").unwrap();
        }
    }
    out.push_str("}\n");
    fs::write(output.join("catalog.rs"), out).unwrap();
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
