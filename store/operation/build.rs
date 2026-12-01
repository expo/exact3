use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fmt::Write;
use std::{env, fs, path::PathBuf};

const TABLE: &str = "tables/operation.json";

fn rust_type(wire: &str) -> &str {
    match wire {
        "text16" => "&'a str",
        "fields8" => "Fields<'a>",
        scalar => scalar,
    }
}

fn read(wire: &str) -> String {
    match wire {
        "Type" | "Compare" => format!("{wire}::read(input)?"),
        scalar => format!("input.{scalar}()?"),
    }
}

fn write_arg(out: &mut String, wire: &str, name: &str) {
    match wire {
        "Type" | "Compare" => writeln!(out, "{name}.write(output);"),
        scalar => writeln!(out, "output.{scalar}({name});"),
    }
    .unwrap();
}

fn byte_enum(out: &mut String, name: &str, variants: &serde_json::Map<String, Value>) {
    writeln!(
        out,
        "#[derive(Clone, Copy, Debug, PartialEq, Eq)]\n pub enum {name} {{"
    )
    .unwrap();
    let mut tags = [false; 256];
    for (variant, tag) in variants {
        reserve(&mut tags, tag);
        writeln!(out, "{variant},").unwrap();
    }
    writeln!(
        out,
        "}} impl {name} {{
        fn read(input: &mut Reader<'_>) -> Result<Self, Kind> {{ Ok(match input.u8()? {{"
    )
    .unwrap();
    for (variant, tag) in variants {
        writeln!(out, "{tag} => Self::{variant},").unwrap();
    }
    out.push_str("_ => return Err(Kind::Encoding), }) }\n");
    out.push_str("fn write(self, output: &mut Writer) { output.u8(match self {\n");
    for (variant, tag) in variants {
        writeln!(out, "Self::{variant} => {tag},").unwrap();
    }
    out.push_str("}); } }\n");
}

fn header(out: &mut String, layout: &[Value]) {
    out.push_str("fn read_header(input: &mut Reader<'_>) -> Result<(Params, u8, u16), Kind> {\n");
    for entry in layout {
        let field = entry[0].as_str().unwrap();
        let wire = entry[1].as_str().unwrap();
        match (field, wire) {
            ("magic", "magic") => out.push_str(
                "if input.take(MAGIC.len()).map_err(|_| Kind::Header)? != MAGIC {
                    return Err(Kind::Magic);
                }\n",
            ),
            ("digest", "u64") => out.push_str(
                "if input.u64().map_err(|_| Kind::Header)? != DIGEST {
                    return Err(Kind::Digest);
                }\n",
            ),
            ("params", "types8") => out.push_str("let params = input.types8()?;\n"),
            ("codes", "u8") | ("instructions", "u16") => {
                writeln!(
                    out,
                    "let {field} = input.{wire}().map_err(|_| Kind::Header)?;"
                )
                .unwrap();
            }
            _ => panic!("unknown header field or layout {entry}"),
        }
    }
    out.push_str("Ok((params, codes, instructions)) }\n");

    out.push_str("fn write_header(params: &[Type], codes: u8, output: &mut Writer) -> usize {\n");
    for entry in layout {
        match entry[0].as_str().unwrap() {
            "magic" => out.push_str("output.0.extend_from_slice(MAGIC);\n"),
            "digest" => out.push_str("output.u64(DIGEST);\n"),
            "params" => out.push_str("output.types8(params);\n"),
            "codes" => out.push_str("output.u8(codes);\n"),
            "instructions" => out.push_str("let count_at = output.0.len(); output.u16(0);\n"),
            _ => unreachable!(),
        }
    }
    out.push_str("count_at }\n");
}

fn reserve(tags: &mut [bool; 256], tag: &Value) {
    let index = u8::try_from(tag.as_u64().unwrap()).expect("tag is one byte");
    assert!(
        !std::mem::replace(&mut tags[usize::from(index)], true),
        "repeated tag {tag}"
    );
}

fn instructions(out: &mut String, table: &Value) {
    let mut tags = [false; 256];
    for tag in table["retired_instruction_tags"].as_array().unwrap() {
        reserve(&mut tags, tag);
    }
    let mut variants = String::new();
    let mut reads = String::new();
    let mut writes = String::new();
    for instruction in table["instructions"].as_array().unwrap() {
        let tag = &instruction["tag"];
        reserve(&mut tags, tag);
        let name = instruction["name"].as_str().unwrap();
        let mut args = Vec::new();
        let delimiters = if let Some(tuple) = instruction["tuple"].as_array() {
            assert_eq!(tuple.len(), 1);
            args.push(("arg", tuple[0].as_str().unwrap()));
            ("(", ")")
        } else if let Some(fields) = instruction["fields"].as_array() {
            args.extend(
                fields
                    .iter()
                    .map(|field| (field[0].as_str().unwrap(), field[1].as_str().unwrap())),
            );
            (" { ", " }")
        } else {
            ("", "")
        };
        let (open, close) = delimiters;
        let mut declaration = Vec::new();
        let mut reading = Vec::new();
        let mut binding = Vec::new();
        let mut writing = String::new();
        for (arg, wire) in args {
            let prefix = if open == "(" {
                String::new()
            } else {
                format!("{arg}: ")
            };
            declaration.push(format!("{prefix}{}", rust_type(wire)));
            reading.push(format!("{prefix}{}", read(wire)));
            binding.push(arg);
            write_arg(&mut writing, wire, arg);
        }
        let declaration = declaration.join(", ");
        let reading = reading.join(", ");
        let binding = binding.join(", ");
        writeln!(variants, "{name}{open}{declaration}{close},").unwrap();
        writeln!(reads, "{tag} => Self::{name}{open}{reading}{close},").unwrap();
        writeln!(
            writes,
            "Self::{name}{open}{binding}{close} => {{ output.u8({tag}); {writing} }},"
        )
        .unwrap();
    }
    writeln!(
        out,
        "#[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Instruction<'a> {{ {variants} }}
        impl<'a> Instruction<'a> {{
            fn read(input: &mut Reader<'a>) -> Result<Self, Kind> {{
                Ok(match input.u8()? {{ {reads} _ => return Err(Kind::Encoding), }})
            }}
            fn write(self, output: &mut Writer) {{ match self {{ {writes} }} }}
        }}"
    )
    .unwrap();
}

fn main() {
    println!("cargo:rerun-if-changed={TABLE}");
    let bytes = fs::read(TABLE).unwrap();
    let table: Value = serde_json::from_slice(&bytes).unwrap();
    let digest = u64::from_le_bytes(Sha256::digest(&bytes)[..8].try_into().unwrap());
    let magic = table["magic"].as_str().unwrap().as_bytes();
    let mut out = format!("pub const DIGEST: u64 = {digest};\nconst MAGIC: &[u8] = &{magic:?};\n");
    for (name, value) in table["limits"].as_object().unwrap() {
        writeln!(
            out,
            "pub const MAX_{}: usize = {value};",
            name.to_ascii_uppercase()
        )
        .unwrap();
    }
    for (kind, expected) in [
        ("u8", "byte"),
        ("u16", "little-endian"),
        ("u32", "little-endian"),
        ("u64", "little-endian"),
        ("i64", "little-endian"),
        ("bool", "0-or-1"),
        ("text16", "u16-byte-length-and-utf8"),
        ("types8", "u8-count-and-Type-tags"),
        ("fields8", "u8-count-and-little-endian-u32-words"),
    ] {
        assert_eq!(
            table["scalars"][kind], expected,
            "unknown scalar codec for {kind}"
        );
    }
    for (name, variants) in table["enums"].as_object().unwrap() {
        byte_enum(&mut out, name, variants.as_object().unwrap());
    }
    header(&mut out, table["header"].as_array().unwrap());
    instructions(&mut out, &table);
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("operation.rs");
    fs::write(output, out).unwrap();
}
