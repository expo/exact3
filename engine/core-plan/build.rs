//! The plan schema owns row names and header presence. The kernel schema owns
//! the ordinals inside node and binding rows. Only their names enter this crate.
use exact_kernel::{NodeType, PropId, StyleId, SCHEMA_DIGEST};
use serde_json::Value;
use std::{env, fmt::Write, fs, path::PathBuf};

fn main() {
    let schema = "../../plan/tables/format.json";
    println!("cargo:rerun-if-changed={schema}");
    let format: Value = serde_json::from_slice(&fs::read(schema).unwrap()).unwrap();
    assert_eq!(format["formatVersion"], 6);
    let mut out = format!("pub const KERNEL_DIGEST: u64 = {SCHEMA_DIGEST};\n");
    names(
        &mut out,
        "NODES",
        NodeType::ALL.map(|v| (v as u16, v.name())),
    );
    names(&mut out, "PROPS", PropId::ALL.map(|v| (v as u16, v.name())));
    names(
        &mut out,
        "STYLES",
        StyleId::ALL.map(|v| (v as u16, v.name())),
    );
    out.push_str("pub fn tables(p: &Plan) -> Vec<(&'static str, usize)> { vec![\n");
    for row in format["tables"].as_array().unwrap() {
        let key = row["name"].as_str().unwrap();
        writeln!(out, "({key:?}, p.{key}.len()),").unwrap();
    }
    out.push_str("] }\n");
    out.push_str("pub fn header(p: &Plan, visit: &mut dyn FnMut(&str)) {\n");
    for field in format["header"].as_array().unwrap() {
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
    for row in format["tables"].as_array().unwrap() {
        let table = row["name"].as_str().unwrap();
        let mut body = String::new();
        for field in row["fields"].as_array().unwrap() {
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
    fs::write(
        PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("catalog.rs"),
        out,
    )
    .unwrap();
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
