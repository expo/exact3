//! Rust's side of the data seam, derived from the plan's types as
//! `typescript` derives TypeScript's (LLP 1054.000 R4): a data crate builds
//! its records from these structs, so a field's position is the compiler's,
//! not a comment's. Two same-typed fields swapped in a hand-written
//! `Value::record` pass the runner's shape check; a named field cannot swap.

use exact_plan::{Plan, TypeKind, TypesId};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::path::Path;

const KEYWORDS: &[&str] = &[
    "as", "async", "await", "box", "break", "const", "continue", "dyn", "else", "enum", "extern",
    "false", "fn", "for", "gen", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut",
    "pub", "ref", "return", "static", "struct", "trait", "true", "try", "type", "unsafe", "use",
    "where", "while", "yield", "abstract", "become", "do", "final", "macro", "override", "priv",
    "typeof", "unsized", "virtual", "union",
];

/// `camelCase` or `kebab-case` as a snake_case field name, escaped where it
/// is a Rust keyword.
pub(crate) fn field_name(name: &str) -> String {
    let mut out = String::new();
    for (i, c) in name.chars().enumerate() {
        if c.is_ascii_uppercase() {
            if i != 0 && !out.ends_with('_') {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        } else if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    match out.as_str() {
        "self" | "super" | "crate" | "Self" => format!("{out}_"),
        k if KEYWORDS.contains(&k) => format!("r#{out}"),
        _ if out.is_empty() || out.starts_with(|c: char| c.is_ascii_digit()) || out == "_" => {
            format!("_{out}_")
        }
        _ => out,
    }
}

pub(crate) fn type_name(name: &str) -> String {
    // The loader scopes shapes with `__<file>`; module calls use the same
    // separator for their options and platform records.
    if name.contains("__") {
        let name: String = name
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|part| !part.is_empty())
            .map(|part| part[..1].to_ascii_uppercase() + &part[1..])
            .collect();
        return type_name(&name);
    }
    let mut out: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if out.is_empty() || out.starts_with(|c: char| c.is_ascii_digit()) || out == "_" {
        out = format!("_{out}_");
    }
    match out.as_str() {
        "self" | "Self" | "super" | "crate" => format!("{out}_"),
        k if KEYWORDS.contains(&k) => format!("r#{out}"),
        _ => out,
    }
}

pub(crate) fn check_fields<'a>(
    shape: &str,
    names: impl Iterator<Item = &'a str>,
) -> Result<(), String> {
    let mut mapped = BTreeMap::new();
    for name in names {
        let rust = field_name(name);
        if let Some(previous) = mapped.insert(rust.clone(), name) {
            return Err(format!(
                "shape `{shape}`: fields `{previous}` and `{name}` both become Rust `{rust}`"
            ));
        }
    }
    Ok(())
}

/// Compile the data seam's plan and its generated call-record names. The names
/// stay beside the plan: its module signatures do not distinguish authored
/// option types from generated platform-word records with the same spelling.
/// Like `contract rust`, this does not check GPU surface arguments.
pub fn compile_path_for_rust(
    path: &Path,
) -> Result<(Plan, BTreeSet<String>), Vec<crate::CompileError>> {
    let src = crate::read_source(path)?;
    let app_root = crate::app_root(path)?;
    let (file, sources) = crate::sources::load(path, &src, &app_root)?;
    let call_records = file
        .modules
        .iter()
        .flat_map(crate::modules::records)
        .map(|shape| shape.name)
        .collect();
    let (plan, _) = crate::compile_loaded(
        path,
        &app_root,
        file,
        sources,
        contract_lower::CaptureSites::None,
        false,
        contract_lower::Profile::Web,
        None,
    )?;
    Ok((plan, call_records))
}

/// Crate providing `Value` for generated `ContractValue` impls (`LLP 1260.000`).
/// `exact_data_seam::Value` re-exports `exact_plan::Value`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ValueCrate {
    /// Emit `::exact_data_seam::Value`.
    DataSeam,
    /// Emit `::exact_plan::Value`.
    Plan,
}

impl ValueCrate {
    fn path(self) -> &'static str {
        match self {
            Self::DataSeam => "::exact_data_seam::Value",
            Self::Plan => "::exact_plan::Value",
        }
    }
}

/// Codegen options for [`rust_with_options`] (`LLP 1260.000`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RustOptions {
    /// Crate path for `Value` in generated `ContractValue` impls.
    pub value_crate: ValueCrate,
    /// Emit `ContractValue` + `From`/`TryFrom` conversions.
    pub emit_value: bool,
    /// Emit typed `Sources` trait and `dispatch_source` adapter.
    pub emit_sources: bool,
    /// Emit zero-dependency `ContractJson::write_json` impls.
    pub emit_json: bool,
}

impl Default for RustOptions {
    fn default() -> Self {
        Self {
            value_crate: ValueCrate::DataSeam,
            emit_value: true,
            emit_sources: false,
            emit_json: false,
        }
    }
}

/// Generate Rust structs for authored Contract shapes, data source signatures,
/// and the records their fields reach. Each has `From<&T> for Value` and
/// `TryFrom<&Value> for T` in the declared field order.
/// A build-time artifact: a data crate's `build.rs`
/// writes it into `OUT_DIR` and `include!`s it; it is never committed.
/// Pass the call-record names from [`compile_path_for_rust`], or an empty set
/// for a plan from [`crate::compile`], which cannot import native modules.
pub fn rust(plan: &Plan, call_records: &BTreeSet<String>) -> Result<String, String> {
    rust_with_options(plan, call_records, &RustOptions::default())
}

/// Generate zero-external-dependency Rust structs + `ContractJson::write_json` for game HUDs
/// (`LLP 1260.000`, `P9`). Requires neither `exact_plan` nor `serde`.
pub fn rust_json(plan: &Plan, call_records: &BTreeSet<String>) -> Result<String, String> {
    rust_with_options(
        plan,
        call_records,
        &RustOptions {
            value_crate: ValueCrate::Plan,
            emit_value: false,
            emit_sources: false,
            emit_json: true,
        },
    )
}

/// Generate Rust bindings according to `opts` (`LLP 1260.000`).
pub fn rust_with_options(
    plan: &Plan,
    call_records: &BTreeSet<String>,
    opts: &RustOptions,
) -> Result<String, String> {
    if opts.emit_sources && !opts.emit_value {
        return Err("emit_sources requires emit_value".into());
    }
    plan.redecode()
        .map_err(|e| format!("invalid plan: {e:?}"))?;
    // One struct per shape name; the plan may hold a shape more than once.
    let mut named = BTreeMap::new();
    for (i, row) in plan.types.iter().enumerate() {
        let name = plan.str(row.name);
        if row.kind == TypeKind::Record && !name.is_empty() && !call_records.contains(name) {
            reach(plan, TypesId(i as u32), &mut named)?;
        }
    }
    let mut app_sources = Vec::new();
    for row in &plan.sources {
        let name = plan.str(row.name);
        if exact_plan::runner_owned_source(name)
            || plan.module_named(name).is_some()
            || plan.fetch_named(name).is_some()
        {
            continue;
        }
        reach(plan, row.ty, &mut named)?;
        for param in row.params.iter() {
            reach(plan, plan.source_params[param.0 as usize].ty, &mut named)?;
        }
        app_sources.push(row);
    }
    let mut reserved = Vec::new();
    if opts.emit_value {
        reserved.push("ContractValue");
    }
    if opts.emit_sources && !app_sources.is_empty() {
        reserved.push("Sources");
        reserved.push("dispatch_source");
    }
    if opts.emit_json {
        reserved.push("ContractJson");
    }
    for &item in &reserved {
        if let Some(ty) = named.get(item) {
            let name = plan.str(plan.types[ty.0 as usize].name);
            return Err(format!(
                "shape `{name}` takes the name of the generated item `{item}`; rename the shape"
            ));
        }
    }
    let ty = |i: TypesId| -> Result<String, String> { rust_type(plan, i) };
    let v = opts.value_crate.path();
    let mut out = String::from(
        "// @generated by `contract rust` from Contract shapes; do not edit.\n\
         // Declaration order is the record's field order.\n",
    );
    if opts.emit_value {
        write!(
            out,
            "\n/// A value the data seam carries, with its conversion both ways.\n\
             pub trait ContractValue: ::core::marker::Sized {{\n    \
                 fn to_value(&self) -> {v};\n    \
                 fn from_value(value: &{v}) -> ::core::option::Option<Self>;\n\
             }}\n\
             impl ContractValue for ::core::primitive::f64 {{\n    \
                 fn to_value(&self) -> {v} {{ {v}::Number(*self) }}\n    \
                 fn from_value(value: &{v}) -> ::core::option::Option<Self> {{ value.as_number() }}\n\
             }}\n\
             impl ContractValue for ::core::primitive::bool {{\n    \
                 fn to_value(&self) -> {v} {{ {v}::Bool(*self) }}\n    \
                 fn from_value(value: &{v}) -> ::core::option::Option<Self> {{ value.as_bool() }}\n\
             }}\n\
             impl ContractValue for ::std::string::String {{\n    \
                 fn to_value(&self) -> {v} {{ {v}::str(self) }}\n    \
                 fn from_value(value: &{v}) -> ::core::option::Option<Self> {{ value.as_str().map(::std::string::ToString::to_string) }}\n\
             }}\n\
             impl ContractValue for () {{\n    \
                 fn to_value(&self) -> {v} {{ {v}::Unit }}\n    \
                 fn from_value(value: &{v}) -> ::core::option::Option<Self> {{ matches!(value, {v}::Unit).then_some(()) }}\n\
             }}\n\
             impl<T: ContractValue> ContractValue for ::core::option::Option<T> {{\n    \
                 fn to_value(&self) -> {v} {{\n        \
                     self.as_ref().map_or({v}::Option(None), |v| {v}::some(v.to_value()))\n    \
                 }}\n    \
                 fn from_value(value: &{v}) -> ::core::option::Option<Self> {{\n        \
                     match value {{\n            \
                         {v}::Option(None) => Some(None),\n            \
                         {v}::Option(Some(v)) => T::from_value(v).map(Some),\n            \
                         _ => None,\n        \
                     }}\n    \
                 }}\n\
             }}\n\
             impl<T: ContractValue> ContractValue for ::std::vec::Vec<T> {{\n    \
                 fn to_value(&self) -> {v} {{ {v}::list(self.iter().map(T::to_value).collect()) }}\n    \
                 fn from_value(value: &{v}) -> ::core::option::Option<Self> {{\n        \
                     match value {{\n            \
                         {v}::List(items) => items.iter().map(T::from_value).collect(),\n            \
                         _ => None,\n        \
                     }}\n    \
                 }}\n\
             }}\n"
        )
        .unwrap();
    }
    if opts.emit_json {
        emit_json_prelude(&mut out);
    }
    for (name, &i) in &named {
        let row = &plan.types[i.0 as usize];
        let shape = plan.str(row.name);
        let fields = &plan.fields
            [row.fields.start as usize..row.fields.start as usize + row.fields.len as usize];
        check_fields(shape, fields.iter().map(|f| plan.str(f.name)))?;
        writeln!(out, "\n/// Contract `shape {shape}`.").unwrap();
        writeln!(
            out,
            "#[derive(Debug, Clone, PartialEq, Default)]\npub struct {name} {{"
        )
        .unwrap();
        for f in fields {
            writeln!(
                out,
                "    pub {}: {},",
                field_name(plan.str(f.name)),
                ty(f.ty)?
            )
            .unwrap();
        }
        out.push_str("}\n");
        if opts.emit_value {
            writeln!(out, "impl ContractValue for {name} {{").unwrap();
            writeln!(
                out,
                "    fn to_value(&self) -> {v} {{\n        {v}::Record(["
            )
            .unwrap();
            for f in fields {
                writeln!(
                    out,
                    "            self.{}.to_value(),",
                    field_name(plan.str(f.name))
                )
                .unwrap();
            }
            out.push_str("        ].into())\n    }\n");
            writeln!(
                out,
                "    fn from_value(value: &{v}) -> ::core::option::Option<Self> {{"
            )
            .unwrap();
            writeln!(
                out,
                "        let {v}::Record(fields) = value else {{ return None }};\n        \
                 if fields.len() != {} {{ return None; }}\n        Some(Self {{",
                fields.len()
            )
            .unwrap();
            for (k, f) in fields.iter().enumerate() {
                writeln!(
                    out,
                    "            {}: ContractValue::from_value(&fields[{k}])?,",
                    field_name(plan.str(f.name))
                )
                .unwrap();
            }
            out.push_str("        })\n    }\n}\n");
            writeln!(
                out,
                "impl ::core::convert::From<&{name}> for {v} {{\n    \
                     fn from(v: &{name}) -> Self {{ v.to_value() }}\n\
                 }}\n\
                 impl ::core::convert::TryFrom<&{v}> for {name} {{\n    \
                     type Error = &'static ::core::primitive::str;\n    \
                     fn try_from(v: &{v}) -> ::core::result::Result<Self, Self::Error> {{\n        \
                         Self::from_value(v).ok_or(\"not a {name}\")\n    \
                     }}\n\
                 }}"
            )
            .unwrap();
        }
        if opts.emit_json {
            writeln!(out, "impl ContractJson for {name} {{").unwrap();
            out.push_str(
                "    fn write_json(&self, out: &mut impl ::core::fmt::Write) -> ::core::fmt::Result {\n        out.write_str(\"{\")?;\n",
            );
            for (k, f) in fields.iter().enumerate() {
                let raw = plan.str(f.name);
                let escaped = serde_json::to_string(raw).unwrap();
                let sep = if k == 0 { "" } else { "," };
                writeln!(
                    out,
                    "        out.write_str({:?})?;\n        ContractJson::write_json(&self.{}, out)?;",
                    format!("{sep}{escaped}:"),
                    field_name(raw)
                )
                .unwrap();
            }
            out.push_str("        out.write_str(\"}\")\n    }\n}\n");
        }
    }
    if opts.emit_sources && !app_sources.is_empty() {
        emit_sources_trait(plan, &app_sources, v, &mut out)?;
    }
    Ok(out)
}

fn emit_json_prelude(out: &mut String) {
    out.push_str(
        "\n/// Write-only zero-dependency JSON encoder for Contract HUD records (`LLP 1260.000`).\n\
         /// On `Err` (e.g. non-finite `f64`), callers must discard the partially written buffer.\n\
         pub trait ContractJson {\n    \
             fn write_json(&self, out: &mut impl ::core::fmt::Write) -> ::core::fmt::Result;\n\
         }\n\
         fn write_json_str(s: &::core::primitive::str, out: &mut impl ::core::fmt::Write) -> ::core::fmt::Result {\n    \
             out.write_str(\"\\\"\")?;\n    \
             for ch in s.chars() {\n        \
                 match ch {\n            \
                     '\"' => out.write_str(\"\\\\\\\"\")?,\n            \
                     '\\\\' => out.write_str(\"\\\\\\\\\")?,\n            \
                     '\\x08' => out.write_str(\"\\\\b\")?,\n            \
                     '\\x0c' => out.write_str(\"\\\\f\")?,\n            \
                     '\\n' => out.write_str(\"\\\\n\")?,\n            \
                     '\\r' => out.write_str(\"\\\\r\")?,\n            \
                     '\\t' => out.write_str(\"\\\\t\")?,\n            \
                     c if (c as ::core::primitive::u32) < 0x20 => {\n                \
                         ::core::write!(out, \"\\\\u{:04x}\", c as ::core::primitive::u32)?;\n            \
                     }\n            \
                     '\\u{2028}' => out.write_str(\"\\\\u2028\")?,\n            \
                     '\\u{2029}' => out.write_str(\"\\\\u2029\")?,\n            \
                     c => out.write_char(c)?,\n        \
                 }\n    \
             }\n    \
             out.write_str(\"\\\"\")\n\
         }\n\
         impl ContractJson for ::core::primitive::f64 {\n    \
             fn write_json(&self, out: &mut impl ::core::fmt::Write) -> ::core::fmt::Result {\n        \
                 if !self.is_finite() { return ::core::result::Result::Err(::core::fmt::Error); }\n        \
                 ::core::write!(out, \"{}\", self)\n    \
             }\n\
         }\n\
         impl ContractJson for ::core::primitive::bool {\n    \
             fn write_json(&self, out: &mut impl ::core::fmt::Write) -> ::core::fmt::Result {\n        \
                 out.write_str(if *self { \"true\" } else { \"false\" })\n    \
             }\n\
         }\n\
         impl ContractJson for ::core::primitive::str {\n    \
             fn write_json(&self, out: &mut impl ::core::fmt::Write) -> ::core::fmt::Result {\n        \
                 write_json_str(self, out)\n    \
             }\n\
         }\n\
         impl ContractJson for ::std::string::String {\n    \
             fn write_json(&self, out: &mut impl ::core::fmt::Write) -> ::core::fmt::Result {\n        \
                 write_json_str(self.as_str(), out)\n    \
             }\n\
         }\n\
         impl ContractJson for () {\n    \
             fn write_json(&self, out: &mut impl ::core::fmt::Write) -> ::core::fmt::Result {\n        \
                 out.write_str(\"null\")\n    \
             }\n\
         }\n\
         impl<T: ContractJson> ContractJson for ::core::option::Option<T> {\n    \
             fn write_json(&self, out: &mut impl ::core::fmt::Write) -> ::core::fmt::Result {\n        \
                 match self {\n            \
                     Some(v) => v.write_json(out),\n            \
                     None => out.write_str(\"null\"),\n        \
                 }\n    \
             }\n\
         }\n\
         impl<T: ContractJson> ContractJson for ::std::vec::Vec<T> {\n    \
             fn write_json(&self, out: &mut impl ::core::fmt::Write) -> ::core::fmt::Result {\n        \
                 out.write_str(\"[\")?;\n        \
                 for (i, item) in self.iter().enumerate() {\n            \
                     if i != 0 { out.write_str(\",\")?; }\n            \
                     item.write_json(out)?;\n        \
                 }\n        \
                 out.write_str(\"]\")\n    \
             }\n\
         }\n",
    );
}

fn emit_sources_trait(
    plan: &Plan,
    sources: &[&exact_plan::SourcesRow],
    v: &str,
    out: &mut String,
) -> Result<(), String> {
    check_fields("Sources", sources.iter().map(|s| plan.str(s.name)))?;
    out.push_str("\n/// Typed dispatch interface for app-owned Contract sources (`LLP 1260.000`).\npub trait Sources {\n");
    for row in sources {
        let mname = field_name(plan.str(row.name));
        let ret = rust_type(plan, row.ty)?;
        write!(out, "    fn {mname}(&mut self").unwrap();
        for (idx, param) in row.params.iter().enumerate() {
            let pty = rust_type(plan, plan.source_params[param.0 as usize].ty)?;
            write!(out, ", arg{idx}: {pty}").unwrap();
        }
        writeln!(
            out,
            ") -> ::core::result::Result<{ret}, ::std::string::String>;"
        )
        .unwrap();
    }
    out.push_str("}\n");
    writeln!(
        out,
        "pub fn dispatch_source<S: Sources>(\n    \
             sources: &mut S,\n    \
             name: &::core::primitive::str,\n    \
             args: &[{v}],\n\
         ) -> ::core::result::Result<{v}, ::std::string::String> {{\n    \
             match name {{"
    )
    .unwrap();
    for row in sources {
        let raw = plan.str(row.name);
        let mname = field_name(raw);
        let arity = row.params.len as usize;
        writeln!(out, "        {raw:?} => {{").unwrap();
        writeln!(
            out,
            "            if args.len() != {arity} {{\n                \
                 return ::core::result::Result::Err(::std::format!(\"source `{raw}` expects {arity} args, got {{}}\", args.len()));\n            \
             }}"
        )
        .unwrap();
        for (idx, param) in row.params.iter().enumerate() {
            let pty = rust_type(plan, plan.source_params[param.0 as usize].ty)?;
            writeln!(
                out,
                "            let arg{idx}: {pty} = ContractValue::from_value(&args[{idx}])\n                \
                 .ok_or_else(|| ::std::string::String::from(\"source `{raw}` arg {idx} type mismatch\"))?;"
            )
            .unwrap();
        }
        write!(out, "            let answer = sources.{mname}(").unwrap();
        for idx in 0..arity {
            if idx != 0 {
                out.push_str(", ");
            }
            write!(out, "arg{idx}").unwrap();
        }
        out.push_str(")?;\n            ::core::result::Result::Ok(ContractValue::to_value(&answer))\n        }\n");
    }
    out.push_str(
        "        other => ::core::result::Result::Err(::std::format!(\"unknown source `{other}`\")),\n    }\n}\n",
    );
    Ok(())
}

/// Every record `ty` holds, by its Rust name.
pub(crate) fn reach(
    plan: &Plan,
    ty: TypesId,
    out: &mut BTreeMap<String, TypesId>,
) -> Result<(), String> {
    let row = plan.types.get(ty.0 as usize).ok_or("a type out of range")?;
    match row.kind {
        TypeKind::Option | TypeKind::List => {
            reach(plan, row.elem.ok_or("a type with no element")?, out)
        }
        TypeKind::Record => {
            let name = plan.str(row.name);
            let rust = type_name(name);
            if let Some(previous) = out.get(&rust) {
                let previous = plan.str(plan.types[previous.0 as usize].name);
                return if previous == name {
                    Ok(())
                } else {
                    Err(format!(
                        "shapes `{previous}` and `{name}` both become Rust `{rust}`"
                    ))
                };
            }
            out.insert(rust, ty);
            for f in row.fields.iter().map(|id| &plan.fields[id.0 as usize]) {
                reach(plan, f.ty, out)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn rust_type(plan: &Plan, i: TypesId) -> Result<String, String> {
    let row = plan
        .types
        .get(i.0 as usize)
        .ok_or_else(|| format!("type {} out of range", i.0))?;
    let elem = || {
        row.elem
            .ok_or_else(|| format!("type {} has no element", i.0))
    };
    Ok(match row.kind {
        TypeKind::Number => "::core::primitive::f64".into(),
        TypeKind::Bool => "::core::primitive::bool".into(),
        TypeKind::String => "::std::string::String".into(),
        TypeKind::Unit => "()".into(),
        TypeKind::Option => format!("::core::option::Option<{}>", rust_type(plan, elem()?)?),
        TypeKind::List => format!("::std::vec::Vec<{}>", rust_type(plan, elem()?)?),
        TypeKind::Record => {
            let name = plan.str(row.name);
            if name.is_empty() {
                return Err(format!("type {} is a record with no shape name", i.0));
            }
            type_name(name)
        }
    })
}
