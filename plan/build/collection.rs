use crate::{codec_width, format_digest, parse_codec, pascal, row_width, Field, Schema};
use serde::Deserialize;
use std::{fmt::Write as _, fs, path::PathBuf};

const TABLE: &str = "tables/collection.json";
const KERNEL: &str = "../kernel/tables/schema.json";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    magic: String,
    collection_each: u8,
    frame: [String; 3],
    declaration_prefix: [String; 2],
    origin: u8,
    key_ascending: u8,
    operations: Vec<String>,
    declaration: Vec<Field>,
    site: Vec<Field>,
}

pub(super) fn generate(schema: &Schema) {
    for path in [TABLE, KERNEL, "build/collection.rs"] {
        println!("cargo:rerun-if-changed={path}");
    }
    let text = fs::read_to_string(TABLE).expect("read the collection envelope table");
    let value = serde_json::from_str::<serde_json::Value>(&text).expect("collection envelope JSON");
    let digest = format_digest::digest(value.clone());
    let table: Envelope = serde_json::from_value(value).expect("collection envelope shape");
    assert_eq!(table.magic.len(), 4);
    assert!(table.magic.is_ascii() && table.magic != "EXPL");
    assert_eq!(
        table.frame,
        ["digest:u64", "declarations:bytes32", "body:bytes32"]
    );
    assert_eq!(table.declaration_prefix, ["count:u8", "name:string"]);
    assert!(usize::from(table.collection_each) >= schema.enums["RegionKind"].len());
    let mut out = format!(
        "/// The selected envelope schema digest.\n\
         pub const DIGEST: u64 = {digest:#018x};\n\
         /// The selected envelope magic.\n\
         pub const MAGIC: &[u8; 4] = b{:?};\n\
         /// Origin authority.\n\
         pub const ORIGIN: u8 = {};\n\
         /// Ascending order by the declared key.\n\
         pub const KEY_ASCENDING: u8 = {};\n\
         const COLLECTION_EACH: u8 = {};\n",
        table.magic, table.origin, table.key_ascending, table.collection_each
    );
    write_operations(&mut out, &table.operations);
    write_codec(&mut out, "Declaration", &table.declaration, true);
    write_codec(&mut out, "WriteSite", &table.site, false);
    let site_width: usize = table
        .site
        .iter()
        .map(|field| match field.codec.as_str() {
            "operation" => 1,
            codec => codec_width(&parse_codec(codec)),
        })
        .sum();
    writeln!(out, "const SITE_WIDTH: usize = {site_width};").unwrap();
    write_body_layout(&mut out, schema);
    let dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("Cargo output directory"));
    fs::write(dir.join("collection.rs"), out).expect("write the selected collection format");
}

fn write_operations(out: &mut String, operations: &[String]) {
    assert!(!operations.is_empty() && operations.len() <= 256);
    writeln!(out, "/// One origin write at an action site.\n#[allow(missing_docs)]\n#[derive(Debug, Clone, Copy, PartialEq, Eq)]\n#[repr(u8)]\npub enum Operation {{").unwrap();
    for (ordinal, op) in operations.iter().enumerate() {
        writeln!(out, "    {op} = {ordinal},").unwrap();
    }
    writeln!(out, "}}\nimpl Operation {{\n    fn read(r: &mut Reader<'_>) -> Result<Self, PlanError> {{\n        match r.u8()? {{").unwrap();
    for (ordinal, op) in operations.iter().enumerate() {
        writeln!(out, "            {ordinal} => Ok(Self::{op}),").unwrap();
    }
    writeln!(out, "            value => Err(PlanError::UnknownEnum {{ table: \"collection_sites\", field: \"operation\", value }}),\n        }}\n    }}\n}}").unwrap();
}

fn write_codec(out: &mut String, row: &str, fields: &[Field], declaration: bool) {
    let name_arg = if declaration { ", name: &str" } else { "" };
    writeln!(out, "impl {row} {{\n    fn read_fields(r: &mut Reader<'_>{name_arg}) -> Result<Self, PlanError> {{\n        Ok(Self {{").unwrap();
    for Field { name, codec } in fields {
        let expr = match codec.as_str() {
            "u8" | "u32" | "f64" => format!("r.{codec}()?"),
            "bytes8" => "{ let n = r.u8()?; r.bytes(n as usize)?.to_vec() }".into(),
            "sites32" => "read_sites(r)?".into(),
            // A push loop, not `collect`: a new `Vec<String>` instance in this crate moves
            // the bytes of products that read no collection.
            "strings32" => {
                // Each entry is at least its four-byte length: a count the bytes left
                // cannot hold is refused before an entry is read.
                "{ let n = r.count()?; if n > r.remaining() / 4 { return Err(PlanError::BadCount(n as u32)); } let mut v = Vec::new(); for _ in 0..n { v.push(r.string()?); } v }".into()
            }
            "operation" => "Operation::read(r)?".into(),
            "code" => "Code { offset: r.u32()?, len: r.u32()? }".into(),
            c if c.starts_with("idx:") => format!("{}Id(r.u32()?)", pascal(&c[4..])),
            c if c.starts_with("opt:") => format!(
                "{{ let v = r.u32()?; (v != u32::MAX).then_some({}Id(v)) }}",
                pascal(&c[4..])
            ),
            _ => panic!("unknown collection codec {codec}"),
        };
        writeln!(out, "            {name}: {expr},").unwrap();
    }
    if declaration {
        writeln!(out, "            name: name.to_owned(),").unwrap();
    }
    writeln!(
        out,
        "        }})\n    }}\n    fn write_fields(&self, w: &mut Writer) {{"
    )
    .unwrap();
    for Field { name, codec } in fields {
        let f = format!("self.{name}");
        let statement = match codec.as_str() {
            "u8" | "u32" | "f64" => format!("w.{codec}({f});"),
            "bytes8" => format!("w.u8({f}.len() as u8); w.bytes(&{f});"),
            "sites32" => {
                format!("w.u32({f}.len() as u32); for site in &{f} {{ site.write_fields(w); }}")
            }
            "strings32" => format!("w.u32({f}.len() as u32); for s in &{f} {{ w.string(s); }}"),
            "operation" => format!("w.u8({f} as u8);"),
            "code" => format!("w.u32({f}.offset); w.u32({f}.len);"),
            c if c.starts_with("idx:") => format!("w.u32({f}.0);"),
            c if c.starts_with("opt:") => format!("w.u32({f}.map_or(u32::MAX, |id| id.0));"),
            _ => panic!("unknown collection codec {codec}"),
        };
        writeln!(out, "        {statement}").unwrap();
    }
    writeln!(out, "    }}\n}}").unwrap();
}

fn write_body_layout(out: &mut String, schema: &Schema) {
    let header: Vec<_> = schema
        .header
        .iter()
        .map(|field| field.codec == "string")
        .collect();
    writeln!(out, "const HEADER_STRINGS: &[bool] = &{header:?};").unwrap();
    let header_slots: Vec<_> = schema
        .header
        .iter()
        .enumerate()
        .filter_map(|(index, field)| (field.codec == "opt:slots").then_some(index))
        .collect();
    writeln!(
        out,
        "const HEADER_SLOT_FIELDS: &[usize] = &{header_slots:?};"
    )
    .unwrap();
    let nodes = schema
        .tables
        .iter()
        .position(|table| table.name == "nodes")
        .unwrap();
    let widths: Vec<_> = schema.tables[..=nodes]
        .iter()
        .map(|table| {
            assert!(!table.omit_empty_tail && !table.format_extension);
            row_width(table)
        })
        .collect();
    writeln!(
        out,
        "const ROW_WIDTHS: [usize; {}] = {widths:?};",
        widths.len()
    )
    .unwrap();
    for (name, fields) in [
        (
            "types",
            &[("kind", "enum:TypeKind"), ("fields", "range:fields")][..],
        ),
        ("fields", &[("ty", "idx:types")][..]),
        ("slots", &[("owner", "opt:arms")][..]),
        ("mutations", &[("slot", "idx:slots")][..]),
        ("writes", &[("slot", "idx:slots")][..]),
        ("actions", &[("body", "code")][..]),
        (
            "regions",
            &[("kind", "enum:RegionKind"), ("parent", "opt:nodes")][..],
        ),
        ("nodes", &[("node_type", "u8")][..]),
    ] {
        let (index, table) = schema.tables[..=nodes]
            .iter()
            .enumerate()
            .find(|(_, table)| table.name == name)
            .unwrap();
        let name = name.to_uppercase();
        writeln!(out, "const {name}: usize = {index};").unwrap();
        for (field, codec) in fields {
            let mut offset = 0;
            for f in &table.fields {
                if f.name == *field {
                    assert_eq!(f.codec, *codec);
                    break;
                }
                offset += codec_width(&parse_codec(&f.codec));
            }
            assert!(offset < widths[index], "missing {name}.{field}");
            writeln!(
                out,
                "const {name}_{}: usize = {offset};",
                field.to_uppercase()
            )
            .unwrap();
        }
    }
    let kernel: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(KERNEL).expect("read the kernel node schema"))
            .expect("kernel schema JSON");
    let list = kernel["nodeTypes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"] == "List")
        .expect("kernel List node");
    let list = u8::try_from(list["id"].as_u64().unwrap()).expect("List node ordinal");
    writeln!(out, "const LIST_NODE: u8 = {list};").unwrap();
    for (name, kind, constant) in [
        ("virtualized", "bool", "VIRTUALIZED_PROP"),
        ("estimatedItemHeight", "float", "ESTIMATED_ITEM_HEIGHT_PROP"),
    ] {
        let prop = kernel["props"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["name"] == name)
            .unwrap_or_else(|| panic!("missing kernel property {name}"));
        assert_eq!(prop["kind"], kind);
        let prop = u16::try_from(prop["id"].as_u64().unwrap()).expect("kernel property ordinal");
        writeln!(out, "const {constant}: u16 = {prop};").unwrap();
    }
}
