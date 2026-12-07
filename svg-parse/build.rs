//! Generates wire IDs (`NodeType`, `PropId`, `StyleId`) and colour role names
//! from `kernel/tables/schema.json` (P15 single declaration authority).

use std::fmt::Write as _;
use std::path::PathBuf;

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

fn main() {
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let schema_path = manifest_dir.join("../kernel/tables/schema.json");
    println!("cargo:rerun-if-changed={}", schema_path.display());

    let raw = std::fs::read_to_string(&schema_path).expect("read kernel/tables/schema.json");
    let schema: serde_json::Value =
        serde_json::from_str(&raw).expect("parse kernel/tables/schema.json");

    let mut out = String::new();

    let node_types = schema["nodeTypes"].as_array().expect("nodeTypes array");
    out.push_str(
        "#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum NodeType {
",
    );
    for row in node_types {
        let name = row["name"].as_str().expect("nodeType name");
        let id = row["id"].as_u64().expect("nodeType id");
        let _ = writeln!(out, "    {name} = {id},");
    }
    out.push_str(
        "}
impl NodeType {
    pub fn from_wire(wire: u8) -> Option<Self> {
        match wire {
",
    );
    for row in node_types {
        let name = row["name"].as_str().expect("nodeType name");
        let id = row["id"].as_u64().expect("nodeType id");
        let _ = writeln!(out, "            {id} => Some(Self::{name}),");
    }
    out.push_str(
        "            _ => None,
        }
    }
}

",
    );

    let props = schema["props"].as_array().expect("props array");
    out.push_str(
        "#[repr(u16)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PropId {
",
    );
    for row in props {
        let name = pascal(row["name"].as_str().expect("prop name"));
        let id = row["id"].as_u64().expect("prop id");
        let _ = writeln!(out, "    {name} = {id},");
    }
    out.push_str(
        "}
impl PropId {
    pub fn from_wire(wire: u16) -> Option<Self> {
        match wire {
",
    );
    for row in props {
        let name = pascal(row["name"].as_str().expect("prop name"));
        let id = row["id"].as_u64().expect("prop id");
        let _ = writeln!(out, "            {id} => Some(Self::{name}),");
    }
    out.push_str(
        "            _ => None,
        }
    }
}

",
    );

    let styles = schema["styles"].as_array().expect("styles array");
    out.push_str(
        "#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum StyleId {
",
    );
    for row in styles {
        let field = pascal(row["field"].as_str().expect("style field"));
        let bit = row["bit"].as_u64().expect("style bit");
        let _ = writeln!(out, "    {field} = {bit},");
    }
    out.push_str(
        "}
impl StyleId {
    pub fn from_bit(bit: u32) -> Option<Self> {
        match bit {
",
    );
    for row in styles {
        let field = pascal(row["field"].as_str().expect("style field"));
        let bit = row["bit"].as_u64().expect("style bit");
        let _ = writeln!(out, "            {bit} => Some(Self::{field}),");
    }
    out.push_str(
        "            _ => None,
        }
    }
}

",
    );

    let colors = schema["colors"].as_array().expect("colors array");
    out.push_str(
        "pub const COLOR_ROLES: &[&str] = &[
",
    );
    for row in colors {
        let name = row[0].as_str().expect("color role name");
        let _ = writeln!(out, "    {name:?},");
    }
    out.push_str(
        "];
",
    );

    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    std::fs::write(out_dir.join("generated.rs"), out).expect("write generated.rs");
}
