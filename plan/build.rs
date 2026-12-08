//! Generates the plan format from `tables/format.json`: row structs, the
//! `Plan` container, the canonical encoder, the validating decoder, the opcode
//! and stdlib enums, the enum vocabularies, and `FORMAT_DIGEST`.
//!
//! The generator fails closed: a table or codec it cannot validate is a build
//! error. Output goes to `OUT_DIR/format.rs` and is never committed.

use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

#[path = "build/codec.rs"]
mod codec;
#[path = "build/collection.rs"]
mod collection;
#[path = "build/digest.rs"]
mod format_digest;
#[path = "build/rows.rs"]
mod rows_code;
#[path = "build/verify_meta.rs"]
mod verify_meta;

const SCHEMA_PATH: &str = "tables/format.json";
const LENT_TABLES: &[&str] = &["bindings", "nodes", "view"];

#[derive(Deserialize)]
struct Schema {
    #[serde(rename = "formatVersion")]
    format_version: u32,
    /// Extra header fields after the four fixed integers, in declaration
    /// order (LLP 1023 D5: `app_id`; LLP 1038 D2: `router`).
    #[serde(default)]
    header: Vec<Field>,
    tables: Vec<Table>,
    enums: BTreeMap<String, Vec<String>>,
    opcodes: Vec<Opcode>,
    stdlib: Vec<StdlibEntry>,
}

#[derive(Deserialize)]
struct Table {
    name: String,
    scope: String,
    fields: Vec<Field>,
}

#[derive(Deserialize)]
struct Field {
    name: String,
    codec: String,
    #[serde(default)]
    ref_scope: Option<String>,
    #[serde(default)]
    body_kind: Option<String>,
    #[serde(default)]
    param_arity_source: Option<String>,
    #[serde(default)]
    result_arity: Option<String>,
}

#[derive(Deserialize)]
struct Opcode {
    name: String,
    operands: Vec<String>,
    operand_scopes: Vec<String>,
    ref_scopes: Vec<String>,
    stack_effect: serde_json::Value,
    locals_effect: String,
    allowed_kinds: Vec<String>,
}

#[derive(Deserialize)]
struct StdlibEntry {
    name: String,
    params: Vec<String>,
    /// The trailing parameters a call may omit, as the constant each
    /// defaults to (LLP 1088 D2), in JavaScript's spelling: for a `number`
    /// only `Number.MAX_VALUE`, an index past any end, since a plan's
    /// number constants are finite; for a literal choice only `""`, which
    /// no call can write (LLP 1116 D8: `formatNumber`'s currency code).
    #[serde(default)]
    optional: Vec<String>,
    /// Whether a call carries the format locale after its parameters, a
    /// string the compiler fills and no call writes (LLP 1054.000.003 D6).
    #[serde(default)]
    locale: bool,
    returns: String,
}

#[derive(Clone)]
enum Codec {
    U8,
    U16,
    U32,
    I32,
    U64,
    F64,
    Bool,
    Str,
    OptStr,
    Enum(String),
    Idx(String),
    Opt(String),
    Range(String),
    Code,
    Bytes,
}

fn parse_codec(s: &str) -> Codec {
    match s {
        "u8" => Codec::U8,
        "u16" => Codec::U16,
        "u32" => Codec::U32,
        "i32" => Codec::I32,
        "u64" => Codec::U64,
        "f64" => Codec::F64,
        "bool" => Codec::Bool,
        "str" => Codec::Str,
        "opt:str" => Codec::OptStr,
        "code" => Codec::Code,
        "bytes" => Codec::Bytes,
        other => {
            if let Some(n) = other.strip_prefix("enum:") {
                Codec::Enum(n.into())
            } else if let Some(t) = other.strip_prefix("idx:") {
                Codec::Idx(t.into())
            } else if let Some(t) = other.strip_prefix("opt:") {
                Codec::Opt(t.into())
            } else if let Some(t) = other.strip_prefix("range:") {
                Codec::Range(t.into())
            } else {
                panic!("format: unknown codec `{other}`")
            }
        }
    }
}

fn pascal(s: &str) -> String {
    let mut out = String::new();
    let mut up = true;
    for ch in s.chars() {
        if ch == '_' || ch == '-' {
            up = true;
        } else if up {
            out.extend(ch.to_uppercase());
            up = false;
        } else {
            out.push(ch);
        }
    }
    out
}

fn rust_type(c: &Codec) -> String {
    match c {
        Codec::U8 => "u8".into(),
        Codec::U16 => "u16".into(),
        Codec::U32 => "u32".into(),
        Codec::I32 => "i32".into(),
        Codec::U64 => "u64".into(),
        Codec::F64 => "f64".into(),
        Codec::Bool => "bool".into(),
        Codec::Str => "StrId".into(),
        Codec::OptStr => "Option<StrId>".into(),
        Codec::Enum(n) => n.clone(),
        Codec::Idx(t) => format!("{}Id", pascal(t)),
        Codec::Opt(t) => format!("Option<{}Id>", pascal(t)),
        Codec::Range(t) => format!("{}Range", pascal(t)),
        Codec::Code => "Code".into(),
        Codec::Bytes => "Bytes".into(),
    }
}

/// The `icons` row's `path` uses the `str` wire codec and the Rust type
/// `IconPathId`, so nothing reads it as a string (LLP 1121 stage 14 C2).
/// An even-odd icon's path carries its rule's `evenodd:` marker, which only
/// `exact_kernel::Icon` strips; `IconPathId`'s one method is the way out,
/// which `exact_runner::icon_of` alone calls (a guard test holds that).
fn icon_path(table: &str, field: &str) -> bool {
    table == "icons" && field == "path"
}

/// A row field's Rust type: its codec's, but [`icon_path`]'s.
fn field_type(table: &str, field: &Field) -> String {
    if icon_path(table, &field.name) {
        return "IconPathId".into();
    }
    rust_type(&parse_codec(&field.codec))
}

fn codec_width(codec: &Codec) -> usize {
    match codec {
        Codec::U8 | Codec::Bool | Codec::Enum(_) => 1,
        Codec::U16 => 2,
        Codec::U32 | Codec::I32 | Codec::Str | Codec::OptStr | Codec::Idx(_) | Codec::Opt(_) => 4,
        Codec::U64 | Codec::F64 | Codec::Range(_) | Codec::Code | Codec::Bytes => 8,
    }
}

fn row_width(table: &Table) -> usize {
    table
        .fields
        .iter()
        .map(|f| codec_width(&parse_codec(&f.codec)))
        .sum()
}

fn read_at(codec: &Codec, offset: usize) -> String {
    let number = |ty: &str, width: usize, at: usize| {
        let bytes = (at..at + width)
            .map(|i| format!("bytes[{i}]"))
            .collect::<Vec<_>>()
            .join(", ");
        format!("{ty}::from_le_bytes([{bytes}])")
    };
    let u32_at = |at| number("u32", 4, at);
    match codec {
        Codec::U8 => format!("bytes[{offset}]"),
        Codec::U16 => number("u16", 2, offset),
        Codec::U32 => u32_at(offset),
        Codec::I32 => number("i32", 4, offset),
        Codec::U64 => number("u64", 8, offset),
        Codec::F64 => number("f64", 8, offset),
        Codec::Bool => format!("bytes[{offset}] == 1"),
        Codec::Str => format!("StrId({})", u32_at(offset)),
        Codec::OptStr => format!(
            "{{ let v = {}; (v != u32::MAX).then_some(StrId(v)) }}",
            u32_at(offset)
        ),
        Codec::Enum(e) => format!("{e}::from_wire(bytes[{offset}]).unwrap_or({e}::ALL[0])"),
        Codec::Idx(t) => format!("{}Id({})", pascal(t), u32_at(offset)),
        Codec::Opt(t) => format!(
            "{{ let v = {}; (v != u32::MAX).then_some({}Id(v)) }}",
            u32_at(offset),
            pascal(t)
        ),
        Codec::Range(t) => format!(
            "{}Range {{ start: {}, len: {} }}",
            pascal(t),
            u32_at(offset),
            u32_at(offset + 4)
        ),
        Codec::Code | Codec::Bytes => format!(
            "{} {{ offset: {}, len: {} }}",
            rust_type(codec),
            u32_at(offset),
            u32_at(offset + 4)
        ),
    }
}

fn rows(w: &mut String) {
    rows_code::write(w);
}

fn validate(schema: &Schema) {
    assert_eq!(
        schema.format_version, 7,
        "format: unsupported formatVersion"
    );
    let tables: BTreeSet<&str> = schema.tables.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(tables.len(), schema.tables.len(), "format: duplicate table");
    for name in LENT_TABLES {
        let table = schema
            .tables
            .iter()
            .find(|t| &t.name == name)
            .expect("format: lent table exists");
        assert!(
            row_width(table) > 0,
            "format: lent rows must have a nonzero width"
        );
    }
    for f in &schema.header {
        // @ref LLP 1038 D2 — optional table references in the header.
        if f.codec != "string" {
            match parse_codec(&f.codec) {
                Codec::Opt(t) => assert!(tables.contains(t.as_str()), "format: header table `{t}`"),
                _ => panic!("format: unsupported header codec `{}`", f.codec),
            }
        }
    }
    assert!(
        !schema.header.is_empty()
            && schema.header[0].name == "app_id"
            && schema.header[0].codec == "string",
        "format: header[0] must be unconditional string `app_id`"
    );
    assert!(
        schema.header.len() - 1 <= 8,
        "format: at most 8 optional header fields fit in header_mask: u8"
    );
    assert!(
        schema.tables.len() <= 128,
        "format: at most 128 tables fit in the Format-7 directory"
    );
    for t in &schema.tables {
        let mut names = BTreeSet::new();
        for f in &t.fields {
            assert!(
                names.insert(&f.name),
                "format: duplicate field `{}` in `{}`",
                f.name,
                t.name
            );
            match parse_codec(&f.codec) {
                Codec::Idx(r) | Codec::Opt(r) | Codec::Range(r) => {
                    assert!(
                        tables.contains(r.as_str()),
                        "format: `{}` refers to unknown table `{r}`",
                        t.name
                    )
                }
                Codec::Enum(e) => {
                    assert!(schema.enums.contains_key(&e), "format: unknown enum `{e}`")
                }
                _ => {}
            }
        }
    }
    for (name, values) in &schema.enums {
        assert!(
            !values.is_empty() && values.len() <= 255,
            "format: enum `{name}` size"
        );
        let set: BTreeSet<_> = values.iter().collect();
        assert_eq!(set.len(), values.len(), "format: enum `{name}` duplicates");
    }
    let mut ops = BTreeSet::new();
    for op in &schema.opcodes {
        assert!(
            ops.insert(&op.name),
            "format: duplicate opcode `{}`",
            op.name
        );
        for o in &op.operands {
            match parse_codec(o) {
                Codec::Idx(r) => assert!(
                    tables.contains(r.as_str()),
                    "format: opcode `{}` operand table `{r}`",
                    op.name
                ),
                Codec::Enum(e) => assert!(
                    e == "Stdlib" || schema.enums.contains_key(&e),
                    "format: opcode `{}` enum `{e}`",
                    op.name
                ),
                Codec::U8 | Codec::U16 | Codec::U32 | Codec::F64 | Codec::Str => {}
                _ => panic!(
                    "format: opcode `{}` has an operand codec with no VM meaning",
                    op.name
                ),
            }
        }
    }
    assert!(schema.opcodes.len() <= 255, "format: opcodes exceed u8");
    // @ref LLP 1038 D3 — reserved shapes and typed lists in the roster.
    let mut fns = BTreeSet::new();
    for f in &schema.stdlib {
        assert!(fns.insert(&f.name), "format: duplicate stdlib `{}`", f.name);
        let returns = std::iter::once((&f.returns, false));
        for (t, param) in f.params.iter().map(|p| (p, true)).chain(returns) {
            // A parameter spelled as string literals, `"a" | "b"` (LLP
            // 1054.000.003 D9): a string the compiler requires written as one.
            let literal = |l: &str| {
                l.len() > 2
                    && l.starts_with('"')
                    && l.ends_with('"')
                    && !l[1..l.len() - 1].contains('"')
            };
            // A whole-number literal in a range, `0..=100` (LLP 1102 §3.2:
            // `toFixed`'s digits), likewise written at the call; it may close
            // a list of string literals (`formatNumber`'s code or digits).
            let range = |l: &str| {
                l.split_once("..=").is_some_and(|(a, b)| {
                    a.parse::<u32>()
                        .is_ok_and(|a| b.parse::<u32>().is_ok_and(|b| a <= b))
                })
            };
            let choices: Vec<&str> = t.split(" | ").collect();
            let (last, first) = choices.split_last().expect("a type");
            let literals =
                param && first.iter().all(|l| literal(l)) && (literal(last) || range(last));
            let range = param && range(t);
            assert!(
                literals
                    || range
                    || (param && t == "number | string")
                    || matches!(
                        t.as_str(),
                        "number"
                            | "string"
                            | "bool"
                            | "any"
                            | "Router"
                            | "Entry"
                            | "Geometry"
                            | "SharedFiles"
                            | "list<Router>"
                            | "list<Entry>"
                            | "list<string>"
                            | "list<number>"
                            | "option<string>"
                            | "option<number>"
                    ),
                "format: stdlib `{}` type `{t}`",
                f.name
            );
        }
    }
    for f in &schema.stdlib {
        assert!(
            f.optional.len() <= f.params.len()
                && f.params[f.params.len() - f.optional.len()..]
                    .iter()
                    .zip(&f.optional)
                    .all(|(p, d)| match d.as_str() {
                        "Number.MAX_VALUE" => p == "number",
                        "\"\"" => p.starts_with('"'),
                        _ => false,
                    }),
            "format: stdlib `{}` optional defaults must be trailing: `Number.MAX_VALUE` for a number, `\"\"` for a literal choice",
            f.name
        );
    }
    assert!(schema.stdlib.len() <= 255, "format: stdlib exceeds u8");
    verify_meta::validate_metadata(schema);
}

fn main() {
    println!("cargo:rerun-if-changed={SCHEMA_PATH}");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=build/codec.rs");
    println!("cargo:rerun-if-changed=build/digest.rs");
    println!("cargo:rerun-if-changed=build/rows.rs");
    println!("cargo:rerun-if-changed=build/verify_meta.rs");
    let text = std::fs::read_to_string(SCHEMA_PATH).expect("read tables/format.json");
    let value: serde_json::Value = serde_json::from_str(&text).expect("format.json parses");
    let schema: Schema = serde_json::from_value(value.clone()).expect("format.json shape");
    validate(&schema);
    collection::generate(&schema);
    // Only format declarations define compatibility: discard keys beginning
    // with `_` at every depth before hashing, so prose edits preserve it.
    let digest = format_digest::digest(value);

    let mut w = String::new();
    let _ = writeln!(
        w,
        "// Generated by build.rs from {SCHEMA_PATH}. Do not edit."
    );
    let _ = writeln!(w, "use crate::bytes::{{Reader, Writer}};");
    let _ = writeln!(
        w,
        "use crate::{{Bytes, Code, CodeError, IconPathId, PlanError, StrId}};"
    );
    let _ = writeln!(w);
    let _ = writeln!(w, "/// Compatibility digest of the Format-7 plan format.");
    let _ = writeln!(w, "pub const FORMAT_DIGEST: u64 = {digest:#018x};");
    let _ = writeln!(w, "/// The format version the digest was computed under.");
    let _ = writeln!(
        w,
        "pub const FORMAT_VERSION: u32 = {};",
        schema.format_version
    );
    let _ = writeln!(w);

    // ---- enums ------------------------------------------------------------
    let mut enums: Vec<(&String, &Vec<String>)> = schema.enums.iter().collect();
    enums.sort();
    let stdlib_names: Vec<String> = schema.stdlib.iter().map(|f| f.name.clone()).collect();
    let mut all_enums: Vec<(String, Vec<String>)> = enums
        .iter()
        .map(|(n, v)| ((*n).clone(), (*v).clone()))
        .collect();
    all_enums.push(("Stdlib".into(), stdlib_names));
    for (name, values) in &all_enums {
        let _ = writeln!(w, "/// `{name}` vocabulary; the wire ordinal is the index.");
        let _ = writeln!(w, "#[repr(u8)]");
        let _ = writeln!(
            w,
            "#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]"
        );
        let _ = writeln!(w, "pub enum {name} {{");
        for (i, v) in values.iter().enumerate() {
            let _ = writeln!(w, "    /// `{v}`");
            let _ = writeln!(w, "    {} = {i},", pascal(v));
        }
        let _ = writeln!(w, "}}");
        let _ = writeln!(w, "impl {name} {{");
        let _ = writeln!(w, "    /// Every value, in wire order.");
        let _ = writeln!(
            w,
            "    pub const ALL: [{name}; {}] = [{}];",
            values.len(),
            values
                .iter()
                .map(|v| format!("{name}::{}", pascal(v)))
                .collect::<Vec<_>>()
                .join(", ")
        );
        let _ = writeln!(w, "    /// From the wire ordinal.");
        let _ = writeln!(
            w,
            "    pub fn from_wire(v: u8) -> Option<Self> {{ Self::ALL.get(v as usize).copied() }}"
        );
        let _ = writeln!(w, "    /// The declared name.");
        let _ = writeln!(w, "    pub fn name(self) -> &'static str {{ match self {{");
        for v in values {
            let _ = writeln!(w, "        {name}::{} => \"{v}\",", pascal(v));
        }
        let _ = writeln!(w, "    }} }}");
        let _ = writeln!(w, "    /// From the declared name.");
        let _ = writeln!(w, "    pub fn from_name(s: &str) -> Option<Self> {{ Self::ALL.into_iter().find(|v| v.name() == s) }}");
        if name == "Stdlib" {
            let _ = writeln!(
                w,
                "    /// The plan's argument count: the declared parameters, then the\n    /// format locale of a [`Stdlib::localized`] entry."
            );
            let _ = writeln!(
                w,
                "    pub fn arity(self) -> usize {{ self.params().len() + usize::from(self.localized()) }}"
            );
            let _ = writeln!(
                w,
                "    /// Whether a call carries the format locale as its last argument, which\n    /// the compiler fills and no call writes (LLP 1054.000.003 D6)."
            );
            let _ = writeln!(w, "    pub fn localized(self) -> bool {{ {} }}", {
                let names: Vec<String> = schema
                    .stdlib
                    .iter()
                    .filter(|f| f.locale)
                    .map(|f| format!("Stdlib::{}", pascal(&f.name)))
                    .collect();
                if names.is_empty() {
                    "false".to_string()
                } else {
                    format!("matches!(self, {})", names.join(" | "))
                }
            });
            let _ = writeln!(
                w,
                "    /// Declared parameter types, as the table spells them."
            );
            let _ = writeln!(
                w,
                "    pub fn params(self) -> &'static [&'static str] {{ match self {{"
            );
            for f in &schema.stdlib {
                let ps: Vec<String> = f.params.iter().map(|p| format!("{p:?}")).collect();
                let _ = writeln!(
                    w,
                    "        Stdlib::{} => &[{}],",
                    pascal(&f.name),
                    ps.join(", ")
                );
            }
            let _ = writeln!(w, "    }} }}");
            let _ = writeln!(
                w,
                "    /// The fewest arguments a call may write: the trailing optional\n    /// ones are filled with [`Stdlib::defaults`] (LLP 1088 D2)."
            );
            let _ = writeln!(
                w,
                "    pub fn min_arity(self) -> usize {{ self.params().len() - self.defaults().len() }}"
            );
            let _ = writeln!(
                w,
                "    /// The values the trailing optional parameters take when a call omits them."
            );
            let _ = writeln!(
                w,
                "    pub fn defaults(self) -> &'static [StdlibDefault] {{ match self {{"
            );
            for f in schema.stdlib.iter().filter(|f| !f.optional.is_empty()) {
                let ds: Vec<&str> = f
                    .optional
                    .iter()
                    .map(|d| match d.as_str() {
                        "Number.MAX_VALUE" => "StdlibDefault::Number(f64::MAX)",
                        _ => "StdlibDefault::Str(\"\")",
                    })
                    .collect();
                let _ = writeln!(
                    w,
                    "        Stdlib::{} => &[{}],",
                    pascal(&f.name),
                    ds.join(", ")
                );
            }
            let _ = writeln!(w, "        _ => &[],");
            let _ = writeln!(w, "    }} }}");
            let _ = writeln!(
                w,
                "    /// The defaults a call of `given` arguments leaves for the parameters it omits."
            );
            let _ = writeln!(
                w,
                "    pub fn omitted(self, given: usize) -> &'static [StdlibDefault] {{ let d = self.defaults(); &d[(given + d.len()).saturating_sub(self.params().len()).min(d.len())..] }}"
            );
            let _ = writeln!(w, "    /// Declared return type, as the table spells it.");
            let _ = writeln!(
                w,
                "    pub fn returns(self) -> &'static str {{ match self {{"
            );
            for f in &schema.stdlib {
                let _ = writeln!(
                    w,
                    "        Stdlib::{} => \"{}\",",
                    pascal(&f.name),
                    f.returns
                );
            }
            let _ = writeln!(w, "    }} }}");
        }
        let _ = writeln!(w, "}}");
        let _ = writeln!(w);
        if name == "Stdlib" {
            let _ = writeln!(
                w,
                "/// The constant a trailing optional parameter takes when a call omits it\n/// (LLP 1088 D2): a number, or the empty string no call can write for a\n/// literal choice (LLP 1116 D8).\n#[derive(Debug, Clone, Copy, PartialEq)]\npub enum StdlibDefault {{\n    /// A number constant.\n    Number(f64),\n    /// A string constant.\n    Str(&'static str),\n}}\n"
            );
        }
    }

    // ---- opcodes ----------------------------------------------------------
    let _ = writeln!(
        w,
        "/// The expression VM's opcodes; the wire byte is the index."
    );
    let _ = writeln!(w, "#[repr(u8)]");
    let _ = writeln!(w, "#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]");
    let _ = writeln!(w, "pub enum Opcode {{");
    for (i, op) in schema.opcodes.iter().enumerate() {
        let _ = writeln!(w, "    /// `{}` {:?}", op.name, op.operands);
        let _ = writeln!(w, "    {} = {i},", op.name);
    }
    let _ = writeln!(w, "}}");
    let _ = writeln!(w, "/// One operand's layout.");
    let _ = writeln!(w, "#[derive(Debug, Clone, Copy, PartialEq, Eq)]");
    let _ = writeln!(
        w,
        "pub enum Operand {{ U8, U16, U32, F64, Str, Enum(&'static str), Idx(&'static str) }}"
    );
    let _ = writeln!(w, "impl Opcode {{");
    let _ = writeln!(w, "    /// Every opcode, in wire order.");
    let _ = writeln!(
        w,
        "    pub const ALL: [Opcode; {}] = [{}];",
        schema.opcodes.len(),
        schema
            .opcodes
            .iter()
            .map(|o| format!("Opcode::{}", o.name))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let _ = writeln!(w, "    /// From the wire byte.");
    let _ = writeln!(
        w,
        "    pub fn from_wire(v: u8) -> Option<Self> {{ Self::ALL.get(v as usize).copied() }}"
    );
    let _ = writeln!(w, "    /// The operand layout.");
    let _ = writeln!(
        w,
        "    pub fn operands(self) -> &'static [Operand] {{ match self {{"
    );
    for op in &schema.opcodes {
        let ops: Vec<String> = op
            .operands
            .iter()
            .map(|o| match parse_codec(o) {
                Codec::U8 => "Operand::U8".into(),
                Codec::U16 => "Operand::U16".into(),
                Codec::U32 => "Operand::U32".into(),
                Codec::F64 => "Operand::F64".into(),
                Codec::Str => "Operand::Str".into(),
                Codec::Enum(e) => format!("Operand::Enum(\"{e}\")"),
                Codec::Idx(t) => format!("Operand::Idx(\"{t}\")"),
                _ => unreachable!(),
            })
            .collect();
        let _ = writeln!(w, "        Opcode::{} => &[{}],", op.name, ops.join(", "));
    }
    let _ = writeln!(w, "    }} }}");
    let _ = writeln!(w, "}}");
    let _ = writeln!(w);
    verify_meta::write_metadata(&mut w, &schema);

    rows(&mut w);

    // ---- ids, ranges, rows ------------------------------------------------
    for t in &schema.tables {
        let p = pascal(&t.name);
        let _ = writeln!(w, "/// Validated row index into `{}`.", t.name);
        let _ = writeln!(
            w,
            "#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]"
        );
        let _ = writeln!(w, "pub struct {p}Id(pub u32);");
        let _ = writeln!(w, "/// Validated contiguous run of `{}` rows.", t.name);
        let _ = writeln!(
            w,
            "#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]"
        );
        let _ = writeln!(w, "pub struct {p}Range {{ pub start: u32, pub len: u32 }}");
        let _ = writeln!(w, "impl {p}Range {{");
        let _ = writeln!(w, "    /// The row ids in the run.");
        let _ = writeln!(w, "    pub fn iter(self) -> impl Iterator<Item = {p}Id> {{ (self.start..self.start + self.len).map({p}Id) }}");
        let _ = writeln!(w, "    /// Whether the run is empty.");
        let _ = writeln!(w, "    pub fn is_empty(self) -> bool {{ self.len == 0 }}");
        let _ = writeln!(w, "}}");
        let _ = writeln!(w, "/// One `{}` row.", t.name);
        let copy = if LENT_TABLES.contains(&t.name.as_str()) {
            ", Copy"
        } else {
            ""
        };
        let _ = writeln!(w, "#[derive(Debug, Clone{copy}, PartialEq)]");
        let _ = writeln!(w, "pub struct {p}Row {{");
        for f in &t.fields {
            let _ = writeln!(w, "    /// `{}`", f.name);
            let _ = writeln!(w, "    pub {}: {},", f.name, field_type(&t.name, f));
        }
        let _ = writeln!(w, "}}");
        if LENT_TABLES.contains(&t.name.as_str()) {
            let width = row_width(t);
            let _ = writeln!(
                w,
                "impl rows::Row for {p}Row {{ const WIDTH: usize = {width};"
            );
            let _ = writeln!(w, "    #[inline] fn read(bytes: &[u8]) -> Self {{ Self {{");
            let mut offset = 0;
            for f in &t.fields {
                let codec = parse_codec(&f.codec);
                let read = match icon_path(&t.name, &f.name) {
                    true => read_at(&codec, offset).replacen("StrId(", "IconPathId(", 1),
                    false => read_at(&codec, offset),
                };
                let _ = writeln!(w, "        {}: {read},", f.name);
                offset += codec_width(&codec);
            }
            let _ = writeln!(w, "    }} }} }}");
        }
        let _ = writeln!(w);
    }

    // ---- Plan -------------------------------------------------------------
    let _ = writeln!(w, "/// A plan: pools plus tables. Constructed by a compiler or decoded from bytes; a decoded plan is validated whole before any row is readable.");
    let _ = writeln!(w, "#[derive(Debug, Clone, PartialEq, Default)]");
    let _ = writeln!(w, "pub struct Plan {{");
    let _ = writeln!(
        w,
        "    /// The kernel schema digest the plan's ordinals were emitted against."
    );
    let _ = writeln!(w, "    pub kernel_schema_digest: u64,");
    for f in &schema.header {
        let _ = writeln!(
            w,
            "    /// Header field `{}` (declared in format.json's `header`).",
            f.name
        );
        let ty = if f.codec == "string" {
            "String".into()
        } else {
            rust_type(&parse_codec(&f.codec))
        };
        let _ = writeln!(w, "    pub {}: {ty},", f.name);
    }
    let _ = writeln!(w, "    /// Interned strings.");
    let _ = writeln!(w, "    pub strings: crate::pool::Strings,");
    let _ = writeln!(
        w,
        "    /// Bytecode pool: borrowed from a static plan's bytes, else owned."
    );
    let _ = writeln!(w, "    pub code: alloc::borrow::Cow<'static, [u8]>,");
    let _ = writeln!(
        w,
        "    /// Data pool (compiled values): borrowed from a static plan's bytes, else owned."
    );
    let _ = writeln!(w, "    pub data: alloc::borrow::Cow<'static, [u8]>,");
    for t in &schema.tables {
        let _ = writeln!(w, "    /// `{}` rows.", t.name);
        let container = if LENT_TABLES.contains(&t.name.as_str()) {
            "Rows"
        } else {
            "Vec"
        };
        let _ = writeln!(
            w,
            "    pub {}: {container}<{}Row>,",
            t.name,
            pascal(&t.name)
        );
    }
    let _ = writeln!(w, "}}");
    let _ = writeln!(w);
    let _ = writeln!(w, "/// Magic at byte 0 of an encoded plan.");
    let _ = writeln!(w, "pub const MAGIC: &[u8; 4] = b\"EXPL\";");
    let _ = writeln!(w);
    codec::write_table_ids(&mut w, &schema);
    let _ = writeln!(w, "impl Plan {{");
    for t in &schema.tables {
        let p = pascal(&t.name);
        let _ = writeln!(w, "    /// One `{}` row by validated id.", t.name);
        let singular = t.name.trim_end_matches('s');
        let accessor = if t.name == "view" {
            "view_entry".to_string()
        } else if matches!(singular, "type" | "match" | "ref" | "fn" | "mod") {
            format!("{singular}_")
        } else {
            singular.to_string()
        };
        if LENT_TABLES.contains(&t.name.as_str()) {
            let _ = writeln!(w, "    #[inline] pub fn {accessor}(&self, id: {p}Id) -> {p}Row {{ self.{}.get(id.0 as usize).expect(\"validated row id\") }}", t.name);
        } else {
            let _ = writeln!(
                w,
                "    pub fn {accessor}(&self, id: {p}Id) -> &{p}Row {{ &self.{}[id.0 as usize] }}",
                t.name
            );
        }
    }
    let _ = writeln!(w, "    /// One interned string.");
    let _ = writeln!(
        w,
        "    pub fn str(&self, id: StrId) -> &str {{ &self.strings[id.0 as usize] }}"
    );
    let _ = writeln!(w, "    /// The bytes of one code range.");
    let _ = writeln!(w, "    pub fn code(&self, c: Code) -> &[u8] {{ &self.code[c.offset as usize..(c.offset + c.len) as usize] }}");
    let _ = writeln!(w, "    /// The bytes of one data range.");
    let _ = writeln!(w, "    pub fn bytes(&self, b: Bytes) -> &[u8] {{ &self.data[b.offset as usize..(b.offset + b.len) as usize] }}");
    // Every code range a row names: what a scan of the plan's calls walks,
    // one validated body at a time (LLP 1054.000.003 D8). Plain loops and a
    // `dyn` callback: this is in every web core, and an iterator chain or a
    // generic callback is compiled once per table.
    let _ = writeln!(w, "    /// Call `f` with every code range a table row names, table by table: each one a validated body, so a walk of each is a walk of every instruction a run can reach.");
    let _ = write!(w, "    pub fn each_code(&self, f: &mut dyn FnMut(Code)) {{");
    for t in &schema.tables {
        for fl in t
            .fields
            .iter()
            .filter(|fl| matches!(parse_codec(&fl.codec), Codec::Code))
        {
            if t.name == "component_event_bindings" && fl.name == "guard_expr" {
                let _ = write!(
                    w,
                    " for r in self.{}.iter() {{ if r.has_guard {{ f(r.{}); }} }}",
                    t.name, fl.name
                );
            } else {
                let _ = write!(
                    w,
                    " for r in self.{}.iter() {{ f(r.{}); }}",
                    t.name, fl.name
                );
            }
        }
    }
    let _ = writeln!(w, " }}");
    verify_meta::write_each_code_site(&mut w, &schema);
    // Every data range a row names: the data pool's only references (no
    // opcode operand addresses it), so a rewrite of the pool remaps these.
    let _ = writeln!(w, "    /// Call `f` with every data range a table row names, table by table: the data pool's only references.");
    let _ = write!(
        w,
        "    pub fn each_bytes_mut(&mut self, f: &mut dyn FnMut(&mut Bytes)) {{"
    );
    for t in &schema.tables {
        for fl in t
            .fields
            .iter()
            .filter(|fl| matches!(parse_codec(&fl.codec), Codec::Bytes))
        {
            let mutable = if LENT_TABLES.contains(&t.name.as_str()) {
                ".to_mut()"
            } else {
                ""
            };
            let _ = write!(
                w,
                " for r in self.{}{mutable}.iter_mut() {{ f(&mut r.{}); }}",
                t.name, fl.name
            );
        }
    }
    let _ = writeln!(w, " }}");

    // encode (Format-7: 24 B prefix, app_id, header_mask, pool_mask, packed directory, rows).
    let _ = writeln!(w, "    /// Canonical Format-7 encoding: 24-byte prefix, `app_id`, typed `header_mask` and `pool_mask`, strictly ascending packed `(table_id:8, row_count:24)` directory, then fixed-width rows for present tables only. Deterministic for equal plans.");
    let _ = writeln!(w, "    pub fn encode(&self) -> Vec<u8> {{");
    let _ = writeln!(w, "        let mut w = Writer::default();");
    let _ = writeln!(w, "        w.bytes(MAGIC); w.u32(FORMAT_VERSION); w.u64(FORMAT_DIGEST); w.u64(self.kernel_schema_digest);");
    let _ = writeln!(w, "        w.string(&self.app_id);");
    let opt_headers = &schema.header[1..];
    let _ = writeln!(w, "        let mut header_mask = 0u8;");
    for (bit, f) in opt_headers.iter().enumerate() {
        let mask = 1u8 << bit;
        if f.codec == "string" {
            let _ = writeln!(
                w,
                "        if !self.{}.is_empty() {{ header_mask |= {mask:#04x}u8; }}",
                f.name
            );
        } else {
            let _ = writeln!(
                w,
                "        if self.{}.is_some() {{ header_mask |= {mask:#04x}u8; }}",
                f.name
            );
        }
    }
    let _ = writeln!(w, "        w.u8(header_mask);");
    for f in opt_headers {
        if f.codec == "string" {
            let _ = writeln!(
                w,
                "        if !self.{}.is_empty() {{ w.string(&self.{}); }}",
                f.name, f.name
            );
        } else {
            let _ = writeln!(
                w,
                "        if let Some(v) = self.{} {{ w.u32(v.0); }}",
                f.name
            );
        }
    }
    let _ = writeln!(w, "        let pool_mask = (!self.strings.is_empty() as u8) | ((!self.code.is_empty() as u8) << 1) | ((!self.data.is_empty() as u8) << 2);");
    let _ = writeln!(w, "        w.u8(pool_mask);");
    let _ = writeln!(w, "        if !self.strings.is_empty() {{ w.u32(self.strings.len() as u32); for s in &self.strings {{ w.string(s); }} }}");
    let _ = writeln!(w, "        if !self.code.is_empty() {{ w.u32(self.code.len() as u32); w.bytes(&self.code); }}");
    let _ = writeln!(w, "        if !self.data.is_empty() {{ w.u32(self.data.len() as u32); w.bytes(&self.data); }}");
    let _ = writeln!(w, "        let mut table_count = 0u8;");
    for t in &schema.tables {
        let _ = writeln!(
            w,
            "        if !self.{}.is_empty() {{ table_count += 1; }}",
            t.name
        );
    }
    let _ = writeln!(w, "        w.u8(table_count);");
    for (i, t) in schema.tables.iter().enumerate() {
        let _ = writeln!(
            w,
            "        if !self.{}.is_empty() {{ let n = self.{}.len(); assert!(n <= MAX_TABLE_ROWS as usize, \"table `{}` exceeds Format-7 24-bit row limit\"); w.u32((({i}u32) << 24) | (n as u32)); }}",
            t.name, t.name, t.name
        );
    }
    for t in &schema.tables {
        let _ = writeln!(w, "        if !self.{}.is_empty() {{", t.name);
        let _ = writeln!(w, "        for r in self.{}.iter() {{", t.name);
        for f in &t.fields {
            let stmt = match parse_codec(&f.codec) {
                Codec::U8 => format!("w.u8(r.{});", f.name),
                Codec::U16 => format!("w.u16(r.{});", f.name),
                Codec::U32 => format!("w.u32(r.{});", f.name),
                Codec::I32 => format!("w.i32(r.{});", f.name),
                Codec::U64 => format!("w.u64(r.{});", f.name),
                Codec::F64 => format!("w.f64(r.{});", f.name),
                Codec::Bool => format!("w.u8(r.{} as u8);", f.name),
                Codec::Str => format!("w.u32(r.{}.0);", f.name),
                Codec::OptStr => format!("w.u32(r.{}.map_or(u32::MAX, |v| v.0));", f.name),
                Codec::Enum(_) => format!("w.u8(r.{} as u8);", f.name),
                Codec::Idx(_) => format!("w.u32(r.{}.0);", f.name),
                Codec::Opt(_) => format!("w.u32(r.{}.map_or(u32::MAX, |v| v.0));", f.name),
                Codec::Range(_) => format!("w.u32(r.{f}.start); w.u32(r.{f}.len);", f = f.name),
                Codec::Code | Codec::Bytes => {
                    format!("w.u32(r.{f}.offset); w.u32(r.{f}.len);", f = f.name)
                }
            };
            let _ = writeln!(w, "            {stmt}");
        }
        let _ = writeln!(w, "        }}");
        let _ = writeln!(w, "        }}");
    }
    let _ = writeln!(w, "        w.into_vec()");
    let _ = writeln!(w, "    }}");

    // structure: the canonical bytes without the design's values
    let _ = writeln!(
        w,
        "    /// The plan's structure (LLP 1121 stage 4): its canonical bytes without"
    );
    let _ = writeln!(
        w,
        "    /// token and role-override values; profile colours stay because hosts"
    );
    let _ = writeln!(
        w,
        "    /// take them at boot. Strings are sorted and references remapped, so"
    );
    let _ = writeln!(
        w,
        "    /// values cannot reorder strings the app pass interns after them."
    );
    let _ = writeln!(
        w,
        "    /// A dev loop compares structures to send value-only edits as batches."
    );
    let _ = writeln!(w, "    pub fn structure(&self) -> Vec<u8> {{");
    let _ = writeln!(
        w,
        "        if !self.pic_defs.is_empty() {{ return self.encode(); }}"
    );
    let _ = writeln!(
        w,
        "        let design = |r: &ThemeRow| !self.str(r.value).contains(\"(--\");"
    );
    let _ = writeln!(
        w,
        "        let mut values = vec![false; self.strings.len()];"
    );
    let _ = writeln!(
        w,
        "        for r in &self.theme {{ if design(r) {{ values[r.value.0 as usize] = true; }} }}"
    );
    let _ = writeln!(w, "        for r in &self.theme_slices {{ if !self.str(r.value).contains(\"(--\") {{ values[r.value.0 as usize] = true; }} }}");
    for t in &schema.tables {
        for f in &t.fields {
            match parse_codec(&f.codec) {
                Codec::Str
                    if !(f.name == "value" && (t.name == "theme" || t.name == "theme_slices")) =>
                {
                    let _ = writeln!(
                        w,
                        "        for r in self.{}.iter() {{ values[r.{}.0 as usize] = false; }}",
                        t.name, f.name
                    );
                }
                Codec::OptStr => {
                    let _ = writeln!(
                        w,
                        "        for r in self.{}.iter() {{ if let Some(s) = r.{} {{ values[s.0 as usize] = false; }} }}",
                        t.name, f.name
                    );
                }
                _ => {}
            }
        }
    }
    let _ = writeln!(w, "        for r in &self.theme {{ if !design(r) {{ values[r.value.0 as usize] = false; }} }}");
    // And every string the bytecode names: code that pushes a design value's
    // text keeps it. Incomplete code keeps every string and its original id.
    w.push_str(
        r#"        let mut r = Reader::new(&self.code);
        let mut whole = true;
        let mut code_strings = Vec::new();
        'code: while !r.is_empty() {
            let Some(op) = r.u8().ok().and_then(Opcode::from_wire) else {
                whole = false;
                break;
            };
            for operand in op.operands() {
                let at = r.position();
                let ok = match operand {
                    Operand::U8 | Operand::Enum(_) => r.u8().is_ok(),
                    Operand::U16 => r.u16().is_ok(),
                    Operand::U32 | Operand::Idx(_) => r.u32().is_ok(),
                    Operand::F64 => r.f64().is_ok(),
                    Operand::Str => match r.u32() {
                        Ok(v) => match values.get_mut(v as usize) {
                            Some(value) => {
                                *value = false;
                                code_strings.push((at, v as usize));
                                true
                            }
                            None => false,
                        },
                        Err(_) => false,
                    },
                };
                if !ok {
                    whole = false;
                    break 'code;
                }
            }
        }
"#,
    );
    let _ = writeln!(
        w,
        "        if !whole {{ values.iter_mut().for_each(|v| *v = false); }}"
    );
    let _ = writeln!(w, "        let mut w = Writer::default();");
    let _ = writeln!(w, "        w.bytes(MAGIC); w.u32(FORMAT_VERSION); w.u64(FORMAT_DIGEST); w.u64(self.kernel_schema_digest);");
    let _ = writeln!(w, "        w.string(&self.app_id);");
    let _ = writeln!(w, "        let mut header_mask = 0u8;");
    for (bit, f) in opt_headers.iter().enumerate() {
        let mask = 1u8 << bit;
        if f.codec == "string" {
            let _ = writeln!(
                w,
                "        if !self.{}.is_empty() {{ header_mask |= {mask:#04x}u8; }}",
                f.name
            );
        } else {
            let _ = writeln!(
                w,
                "        if self.{}.is_some() {{ header_mask |= {mask:#04x}u8; }}",
                f.name
            );
        }
    }
    let _ = writeln!(w, "        w.u8(header_mask);");
    for f in opt_headers {
        if f.codec == "string" {
            let _ = writeln!(
                w,
                "        if !self.{}.is_empty() {{ w.string(&self.{}); }}",
                f.name, f.name
            );
        } else {
            let _ = writeln!(
                w,
                "        if let Some(v) = self.{} {{ w.u32(v.0); }}",
                f.name
            );
        }
    }
    let _ = writeln!(w, "        let mut ids = vec![0u32; self.strings.len()];");
    w.push_str(
        r#"        let mut strings: Vec<_> = self.strings.iter().enumerate()
            .filter(|(i, _)| !values[*i]).collect();
        if whole {
            strings.sort_unstable_by(|(_, a), (_, b)| a.cmp(b));
        }
        for (rank, (id, _)) in strings.iter().enumerate() {
            ids[*id] = rank as u32;
        }
        let mut code = self.code.to_vec();
        if whole {
            for (at, id) in code_strings {
                code[at..at + 4].copy_from_slice(&ids[id].to_le_bytes());
            }
        }
        let pool_mask = (!strings.is_empty() as u8)
            | ((!code.is_empty() as u8) << 1)
            | ((!self.data.is_empty() as u8) << 2);
        w.u8(pool_mask);
        if !strings.is_empty() {
            w.u32(strings.len() as u32);
            for (_, text) in &strings {
                w.string(text);
            }
        }
        if !code.is_empty() {
            w.u32(code.len() as u32);
            w.bytes(&code);
        }
        if !self.data.is_empty() {
            w.u32(self.data.len() as u32);
            w.bytes(&self.data);
        }
"#,
    );
    let _ = writeln!(w, "        let mut table_count = 0u8;");
    for t in &schema.tables {
        let _ = writeln!(
            w,
            "        if !self.{}.is_empty() {{ table_count += 1; }}",
            t.name
        );
    }
    let _ = writeln!(w, "        w.u8(table_count);");
    for (i, t) in schema.tables.iter().enumerate() {
        let _ = writeln!(
            w,
            "        if !self.{}.is_empty() {{ w.u32((({i}u32) << 24) | (self.{}.len() as u32)); }}",
            t.name, t.name
        );
    }
    for t in &schema.tables {
        let _ = writeln!(w, "        if !self.{}.is_empty() {{", t.name);
        let _ = writeln!(w, "        for r in self.{}.iter() {{", t.name);
        for f in &t.fields {
            // A token's value is the design's, a role override's too (LLP
            // 1121 stage 5), unless it names a profile's colour.
            if f.name == "value" && t.name == "theme" {
                let _ = writeln!(w, "            if self.str(r.value).contains(\"(--\") {{ w.string(self.str(r.value)); }}");
                continue;
            }
            if f.name == "value" && t.name == "theme_slices" {
                let _ = writeln!(
                    w,
                    "            if self.str(r.value).contains(\"(--\") {{ w.string(self.str(r.value)); }}"
                );
                continue;
            }
            let stmt = match parse_codec(&f.codec) {
                Codec::U8 => format!("w.u8(r.{});", f.name),
                Codec::U16 => format!("w.u16(r.{});", f.name),
                Codec::U32 => format!("w.u32(r.{});", f.name),
                Codec::I32 => format!("w.i32(r.{});", f.name),
                Codec::U64 => format!("w.u64(r.{});", f.name),
                Codec::F64 => format!("w.f64(r.{});", f.name),
                Codec::Bool => format!("w.u8(r.{} as u8);", f.name),
                Codec::Str => format!("w.u32(ids[r.{}.0 as usize]);", f.name),
                Codec::OptStr => format!(
                    "w.u32(r.{}.map_or(u32::MAX, |v| ids[v.0 as usize]));",
                    f.name
                ),
                Codec::Enum(_) => format!("w.u8(r.{} as u8);", f.name),
                Codec::Idx(_) => format!("w.u32(r.{}.0);", f.name),
                Codec::Opt(_) => format!("w.u32(r.{}.map_or(u32::MAX, |v| v.0));", f.name),
                Codec::Range(_) => format!("w.u32(r.{f}.start); w.u32(r.{f}.len);", f = f.name),
                Codec::Code | Codec::Bytes => {
                    format!("w.u32(r.{f}.offset); w.u32(r.{f}.len);", f = f.name)
                }
            };
            let _ = writeln!(w, "            {stmt}");
        }
        let _ = writeln!(w, "        }}");
        let _ = writeln!(w, "        }}");
    }
    let _ = writeln!(w, "        w.into_vec()");
    let _ = writeln!(w, "    }}");

    codec::write_decode_and_validate(&mut w, &schema, &all_enums);
    let out = Path::new(&std::env::var("OUT_DIR").unwrap()).join("format.rs");
    std::fs::write(out, w).unwrap();
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AccountOrigin {
    account_origin_frame: [String; 3],
    account_origin_policies: BTreeMap<String, u8>,
    account_origin_part: Vec<Field>,
}

fn generate_account_origin(dir: &Path, table: AccountOrigin, digest: u64) {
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
    collection::write_codec(
        &mut out,
        "AccountPartition",
        &table.account_origin_part,
        &[],
    );
    std::fs::write(dir.join("account_collection.rs"), out)
        .expect("write the account origin format");
}
