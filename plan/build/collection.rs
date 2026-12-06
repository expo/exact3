use crate::{codec_width, format_digest, parse_codec, pascal, row_width, Field, Schema};
use serde::Deserialize;
use std::{collections::BTreeMap, fmt::Write as _, fs, path::PathBuf};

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
    origin_order: Vec<Field>,
    operations: Vec<String>,
    declaration: Vec<Field>,
    site: Vec<Field>,
    served: u8,
    served_part: Vec<Field>,
    served_extended_order: u8,
    served_extended_part: Vec<Field>,
    served_paged_frame: [String; 3],
    served_paged_kinds: BTreeMap<String, u8>,
    served_paged_part: Vec<Field>,
    #[serde(flatten)]
    account: AccountOrigin,
}

pub(super) fn generate(schema: &Schema) {
    for path in [TABLE, KERNEL, "build/collection.rs"] {
        println!("cargo:rerun-if-changed={path}");
    }
    let text = fs::read_to_string(TABLE).expect("read the collection envelope table");
    let value = serde_json::from_str::<serde_json::Value>(&text).expect("collection envelope JSON");
    let digest_for = |omit: &[&str], account: bool| {
        let mut schema = value.clone();
        schema
            .as_object_mut()
            .expect("collection envelope object")
            .retain(|key, _| {
                (account || !key.starts_with("account_origin_"))
                    && !omit.iter().any(|prefix| key.starts_with(prefix))
            });
        format_digest::digest(schema)
    };
    let digest = digest_for(&["served", "origin_order"], false);
    let served_digest = digest_for(&["served_extended", "served_paged", "origin_order"], false);
    let served_extended_digest = digest_for(&["served_paged", "origin_order"], false);
    let origin_order_digest = digest_for(&["served"], false);
    let served_paged_digest = digest_for(&["origin_order"], false);
    let account_digest = digest_for(&["served"], true);
    let mut digests = [
        digest,
        served_digest,
        served_extended_digest,
        origin_order_digest,
        served_paged_digest,
        account_digest,
    ];
    digests.sort_unstable();
    assert!(digests.windows(2).all(|pair| pair[0] != pair[1]));
    let table: Envelope = serde_json::from_value(value).expect("collection envelope shape");
    assert_eq!(table.magic.len(), 4);
    assert!(table.magic.is_ascii() && table.magic != "EXPL");
    assert_eq!(
        table.frame,
        ["digest:u64", "declarations:bytes32", "body:bytes32"]
    );
    assert_eq!(table.declaration_prefix, ["count:u8", "name:string"]);
    assert!(usize::from(table.collection_each) >= schema.enums["RegionKind"].len());
    assert!(table.origin != table.served);
    assert!(table.key_ascending != table.served_extended_order);
    let mut out = format!(
        "/// The selected envelope schema digest.\n\
         pub const DIGEST: u64 = {digest:#018x};\n\
         /// The selected envelope magic.\n\
         pub const MAGIC: &[u8; 4] = b{:?};\n\
         /// Origin authority.\n\
         pub const ORIGIN: u8 = {};\n\
         /// Ascending order by the declared key.\n\
         pub const KEY_ASCENDING: u8 = {};\n\
         /// The digest for an origin with a projected order.\n\
         pub const ORIGIN_ORDER_DIGEST: u64 = {origin_order_digest:#018x};\n\
         const COLLECTION_EACH: u8 = {};\n\
         /// The digest of an envelope whose declaration is served.\n\
         pub const SERVED_DIGEST: u64 = {served_digest:#018x};\n\
         /// The digest of an envelope whose served declaration uses extended forms.\n\
         pub const SERVED_EXTENDED_DIGEST: u64 = {served_extended_digest:#018x};\n\
         /// Served authority: the rows come from a declared source.\n\
         pub const SERVED: u8 = {};\n\
         /// Order by the position the server served.\n\
         pub const SERVED_ORDER: u8 = {};\n",
        table.magic,
        table.origin,
        table.key_ascending,
        table.collection_each,
        table.served,
        table.served_extended_order
    );
    write_operations(&mut out, &table.operations);
    write_codec(&mut out, "Declaration", &table.declaration, &[]);
    write_codec(&mut out, "WriteSite", &table.site, &[]);
    write_codec(
        &mut out,
        "ServedPart",
        &table.served_part,
        &table.served_extended_part,
    );
    write_codec(&mut out, "OriginOrder", &table.origin_order, &[]);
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
    generate_account_origin(&dir, table.account, account_digest);
    let mut paging = format!("/// The digest of a served envelope with paging.\npub const SERVED_PAGED_DIGEST: u64 = {served_paged_digest:#018x};\n");
    let [digest, blocks @ ..] = table.served_paged_frame.each_ref().map(String::as_str);
    assert_eq!(digest, "digest:u64");
    let order = blocks.map(|block| match block {
        "settings:bytes32" => 0,
        "served_envelope:bytes32" => 1,
        _ => panic!("unknown paged frame block {block}"),
    });
    assert_ne!(order[0], order[1]);
    writeln!(paging, "const PAGED_BLOCK_ORDER: [usize; 2] = {order:?};").unwrap();
    let kinds = table.served_paged_kinds;
    assert_eq!(kinds.len(), 2);
    assert_ne!(kinds["link"], kinds["body_cursor"]);
    for (name, ordinal) in kinds {
        writeln!(
            paging,
            "const PAGED_{}: u8 = {ordinal};",
            name.to_ascii_uppercase()
        )
        .unwrap();
    }
    write_codec(&mut paging, "Paging", &table.served_paged_part, &[]);
    fs::write(dir.join("paged_collection.rs"), paging).expect("write the paged collection format");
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

pub(super) fn write_codec(out: &mut String, row: &str, fields: &[Field], tail: &[Field]) {
    let declaration = row == "Declaration";
    let tail_arg = if tail.is_empty() {
        ""
    } else {
        ", extended: bool"
    };
    let name_arg = if declaration {
        ", name: &str, served: Option<ServedPart>"
    } else {
        tail_arg
    };
    let read_mode = if tail.is_empty() {
        ""
    } else {
        "<const EXTENDED: bool>"
    };
    writeln!(out, "impl {row} {{\n    fn read_fields{read_mode}(r: &mut Reader<'_>{name_arg}) -> Result<Self, PlanError> {{\n        Ok(Self {{").unwrap();
    for (index, Field { name, codec }) in fields.iter().chain(tail).enumerate() {
        let expr = match codec.as_str() {
            "u8" | "u16" | "u32" | "f64" | "string" => format!("r.{codec}()?"),
            "bool" => format!("match r.u8()? {{ 0 => false, 1 => true, value => return Err(PlanError::UnknownEnum {{ table: \"{row}\", field: \"{name}\", value }}) }}"),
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
        let expr = if index < fields.len() {
            expr
        } else {
            format!("if EXTENDED && extended {{ {expr} }} else {{ Default::default() }}")
        };
        writeln!(out, "            {name}: {expr},").unwrap();
    }
    if declaration {
        writeln!(
            out,
            "            name: name.to_owned(),\n            served,"
        )
        .unwrap();
    }
    writeln!(
        out,
        "        }})\n    }}\n    fn write_fields(&self, w: &mut Writer{tail_arg}) {{"
    )
    .unwrap();
    for (index, Field { name, codec }) in fields.iter().chain(tail).enumerate() {
        let f = format!("self.{name}");
        let statement = match codec.as_str() {
            "u8" | "u16" | "u32" | "f64" => format!("w.{codec}({f});"),
            "string" => format!("w.string(&{f});"),
            "bool" => format!("w.u8(u8::from({f}));"),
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
        if index < fields.len() {
            writeln!(out, "        {statement}").unwrap();
        } else {
            writeln!(out, "        if extended {{ {statement} }}").unwrap();
        }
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AccountOrigin {
    account_origin_frame: [String; 3],
    account_origin_policies: BTreeMap<String, u8>,
    account_origin_part: Vec<crate::Field>,
}

fn generate_account_origin(dir: &std::path::Path, table: AccountOrigin, digest: u64) {
    let [header, blocks @ ..] = table.account_origin_frame.each_ref().map(String::as_str);
    assert_eq!(header, "digest:u64");
    let order = blocks.map(|block| match block {
        "settings:bytes32" => 0,
        "origin_envelope:bytes32" => 1,
        _ => panic!("unknown account origin frame block {block}"),
    });
    assert_ne!(order[0], order[1]);
    let policies = table.account_origin_policies;
    assert_eq!(policies.len(), 1);
    let mut out = format!(
        "/// The digest of an account origin envelope.\n\
         pub const ACCOUNT_ORIGIN_DIGEST: u64 = {digest:#018x};\n\
         /// Seal an account's sole-copy rows at sign-out.\n\
         pub const ACCOUNT_POLICY_KEEP_SEALED: u8 = {};\n\
         const ACCOUNT_BLOCK_ORDER: [usize; 2] = {order:?};\n",
        policies["keep_sealed"]
    );
    write_codec(
        &mut out,
        "AccountPartition",
        &table.account_origin_part,
        &[],
    );
    std::fs::write(dir.join("account_collection.rs"), out)
        .expect("write the account origin format");
}
