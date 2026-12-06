//! Build-time drawing layouts derived from checked Contract surface calls.
use contract::SourceMap;
use contract_lower::SurfaceType;
use exact_plan::{Plan, SurfaceArgsMode, SurfacesId};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    path::Path,
};

const FRAME_BYTES: usize = 24;
const VERSION: u32 = 3;
pub(crate) const SECTION: &str = "exact.drawer.layout";

#[derive(Serialize, Deserialize)]
enum Shape {
    Scalar(Scalar),
    Record(Vec<(String, Scalar)>),
    List(#[serde(deserialize_with = "read_list_item")] Box<Shape>),
}

fn read_list_item<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Box<Shape>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum ListItem {
        Item(Box<Shape>),
        VersionTwo(Box<Shape>, serde::de::IgnoredAny),
    }
    Ok(match ListItem::deserialize(input)? {
        ListItem::Item(item) | ListItem::VersionTwo(item, _) => item,
    })
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
enum Scalar {
    Number,
    Text,
    Boolean,
    Enum(Vec<String>),
}

impl Scalar {
    fn read(ty: &SurfaceType) -> Option<Self> {
        match ty {
            SurfaceType::Number => Some(Self::Number),
            SurfaceType::String => Some(Self::Text),
            SurfaceType::Bool => Some(Self::Boolean),
            SurfaceType::Enum(words) => Some(Self::Enum(words.clone())),
            _ => None,
        }
    }

    fn kind(&self) -> &str {
        match self {
            Self::Number => "number",
            Self::Text => "string",
            Self::Boolean => "bool",
            Self::Enum(_) => "enum",
        }
    }

    fn rust(&self) -> &'static str {
        match self {
            Self::Number => "f64",
            Self::Text | Self::Enum(_) => "Text",
            Self::Boolean => "Boolean",
        }
    }

    fn writer(&self) -> Writer {
        match self {
            Self::Number => Writer::Number,
            Self::Text | Self::Enum(_) => Writer::Text,
            Self::Boolean => Writer::Boolean,
        }
    }

    fn write(&self, js: &mut String, at: &str, value: &str) {
        let put = self.writer().name();
        write!(js, "{put}({at},{value});").unwrap();
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Writer {
    Number,
    Text,
    Boolean,
    List,
    Record,
}

impl Writer {
    fn name(self) -> &'static str {
        match self {
            Self::Number => "number",
            Self::Text => "text",
            Self::Boolean => "boolean",
            Self::List => "list",
            Self::Record => "record",
        }
    }

    pub(crate) fn arguments(writers: &BTreeSet<Self>) -> String {
        writers
            .iter()
            .map(|writer| writer.name())
            .collect::<Vec<_>>()
            .join(",")
    }

    pub(crate) fn emit(js: &mut String, writers: &BTreeSet<Self>, arguments: &str) {
        let text = writers.contains(&Self::Text);
        if text {
            js.push_str("const drawEncoder = new TextEncoder();\n");
        }
        js.push_str(include_str!("drawing-pack.js"));
        if text || writers.contains(&Self::List) {
            js.push_str(SPAN_WRITER);
        }
        for writer in writers {
            js.push_str(match writer {
                Self::Number => "",
                Self::Text => TEXT_WRITER,
                Self::Boolean => BOOLEAN_WRITER,
                Self::List => LIST_WRITER,
                Self::Record => RECORD_WRITER,
            });
        }
        write!(
            js,
            "    reserve(fixed);\n    write({arguments});\n    return buffer.slice(0,end);\n}}\n"
        )
        .unwrap();
    }
}

const BOOLEAN_WRITER: &str = r#"    function boolean(at, b) {
        if (typeof b !== 'boolean') throw drawingShapeError('drawer boolean needs true or false');
        view.setUint32(at,+b,true);
    }
"#;

const SPAN_WRITER: &str = r#"    function span(at, start, length) {
        view.setUint32(at,start,true);
        view.setUint32(at+4,length,true);
    }
"#;

const TEXT_WRITER: &str = r#"    function text(at, s) {
        if (typeof s !== 'string') throw drawingShapeError('drawer string needs text');
        if (s.length > limit-end) throw new DrawingValueError('drawer arguments exceed 1 MiB');
        const bytes = drawEncoder.encode(s);
        const start = reserve((bytes.length+7)&~7);
        new Uint8Array(buffer,start,bytes.length).set(bytes);
        span(at,start,bytes.length);
    }
"#;

const LIST_WRITER: &str = r#"    function list(at, rows, size, writeRow) {
        if (!Array.isArray(rows)) throw drawingShapeError('drawer list needs an array');
        const start = reserve(rows.length*size);
        span(at,start,rows.length);
        for (let i = 0; i < rows.length; i++) writeRow(start+i*size,rows[i]);
    }
"#;

const RECORD_WRITER: &str = r#"    function record(row, length) {
        if (!Array.isArray(row) || row.length !== length)
            throw drawingShapeError('drawer record differs from its declared field count');
    }
"#;

fn rust_field(name: &str) -> String {
    name.replace('-', "_")
}

impl Shape {
    fn read(ty: &SurfaceType, at: &str, in_list: bool) -> Result<Self, String> {
        if let Some(scalar) = Scalar::read(ty) {
            return Ok(Self::Scalar(scalar));
        }
        let refuse = |reason| Err(format!("{at} refuses {reason}"));
        match ty {
            SurfaceType::List(item) if !in_list => Ok(Self::List(Box::new(Self::read(
                item,
                &format!("{at}[]"),
                true,
            )?))),
            SurfaceType::Record(fields) if fields.is_empty() => refuse("empty record"),
            SurfaceType::Record(fields) => {
                let mut mapped = BTreeMap::new();
                let fields = fields
                    .iter()
                    .map(|(name, ty)| {
                        let field = rust_field(name);
                        if matches!(field.as_str(), "_" | "self" | "Self" | "super" | "crate") {
                            return Err(format!("{at}.{name} cannot be a raw Rust identifier"));
                        }
                        if let Some(other) = mapped.insert(field.clone(), name) {
                            return Err(format!(
                                "{at}: fields `{other}` and `{name}` both map to Rust field `{field}`"
                            ));
                        }
                        let reason = match ty {
                            SurfaceType::NestedList if !in_list => "list in a record",
                            ty => unsupported(ty),
                        };
                        Scalar::read(ty)
                            .map(|scalar| (name.clone(), scalar))
                            .ok_or_else(|| format!("{at}.{name} refuses {reason}"))
                    })
                    .collect::<Result<_, _>>()?;
                Ok(Self::Record(fields))
            }
            SurfaceType::List(..) => refuse("nested list"),
            ty => refuse(unsupported(ty)),
        }
    }

    fn kind(&self) -> &str {
        match self {
            Self::Scalar(scalar) => scalar.kind(),
            Self::Record(_) => "record",
            Self::List(..) => "list",
        }
    }

    fn size(&self) -> usize {
        match self {
            Self::Scalar(_) | Self::List(..) => 8,
            Self::Record(fields) => fields.len() * 8,
        }
    }

    fn writers(&self, selected: &mut BTreeSet<Writer>) {
        match self {
            Self::Scalar(scalar) => {
                selected.insert(scalar.writer());
            }
            Self::Record(fields) => {
                selected.insert(Writer::Record);
                selected.extend(fields.iter().map(|(_, scalar)| scalar.writer()));
            }
            Self::List(item) => {
                selected.insert(Writer::List);
                item.writers(selected);
            }
        }
    }

    fn write_js(&self, js: &mut String, at: &str, value: &str) {
        match self {
            Self::Scalar(scalar) => scalar.write(js, at, value),
            Self::Record(fields) => {
                write!(js, "record({value},{});", fields.len()).unwrap();
                for (i, (_, scalar)) in fields.iter().enumerate() {
                    scalar.write(js, &format!("{at}+{}", i * 8), &format!("{value}[{i}]"));
                }
            }
            Self::List(item) => {
                write!(js, "list({at},{value},{},(at,row)=>{{", item.size()).unwrap();
                item.write_js(js, "at", "row");
                js.push_str("});");
            }
        }
    }

    fn rust_type(&self, index: usize, definitions: &mut String) -> String {
        match self {
            Self::Scalar(scalar) => scalar.rust().to_owned(),
            Self::Record(fields) => {
                writeln!(
                    definitions,
                    "#[repr(C)]\n#[derive(Clone, Copy)]\n#[allow(non_snake_case)]\nstruct Arg{index}Row {{"
                )
                .unwrap();
                for (name, scalar) in fields {
                    writeln!(
                        definitions,
                        "    r#{}: {},",
                        rust_field(name),
                        scalar.rust()
                    )
                    .unwrap();
                }
                definitions.push_str("}\n");
                format!("Arg{index}Row")
            }
            Self::List(item) => format!("List<{}>", item.rust_type(index, definitions)),
        }
    }

    fn difference(&self, other: &Self, at: &str, call: &str, module: &str) -> Option<String> {
        match (self, other) {
            (Self::List(item), Self::List(other_item)) => {
                item.difference(other_item, &format!("{at}[]"), call, module)
            }
            (Self::Record(fields), Self::Record(other_fields)) => {
                for ((name, ty), (other_name, other_ty)) in fields.iter().zip(other_fields) {
                    if name != other_name {
                        return Some(format!(
                            "{at}.{other_name}: {call} field `{name}`, {module} field `{other_name}`"
                        ));
                    }
                    if let Some(difference) =
                        scalar_difference(ty, other_ty, &format!("{at}.{name}"), call, module)
                    {
                        return Some(difference);
                    }
                }
                match fields.get(other_fields.len()) {
                    Some((name, _)) => Some(format!(
                        "{at}.{name}: {call} field `{name}`, {module} has no field"
                    )),
                    None => other_fields.get(fields.len()).map(|(name, _)| {
                        format!("{at}.{name}: {call} has no field, {module} field `{name}`")
                    }),
                }
            }
            (Self::Scalar(ty), Self::Scalar(other_ty)) => {
                scalar_difference(ty, other_ty, at, call, module)
            }
            _ => Some(format!(
                "{at}: {call} type {}, {module} type {}",
                self.kind(),
                other.kind()
            )),
        }
    }
}

fn scalar_difference(
    ty: &Scalar,
    other: &Scalar,
    at: &str,
    call: &str,
    module: &str,
) -> Option<String> {
    match (ty, other) {
        _ if ty == other => None,
        (Scalar::Enum(words), Scalar::Enum(other)) => Some(format!(
            "{at}: {call} enum {words:?}, {module} enum {other:?}"
        )),
        _ => Some(format!(
            "{at}: {call} type {}, {module} type {}",
            ty.kind(),
            other.kind()
        )),
    }
}

fn unsupported(ty: &SurfaceType) -> &'static str {
    match ty {
        SurfaceType::Option => "option",
        SurfaceType::NestedRecord => "nested record",
        SurfaceType::NestedList => "nested list",
        SurfaceType::Unit => "unit",
        SurfaceType::Action => "action reference",
        SurfaceType::Unknown => "unknown type",
        _ => "expected number, string, bool, list or flat record",
    }
}

/// The per-surface layout used to generate the browser writer and the drawer's Rust types.
#[derive(Serialize, Deserialize)]
pub struct Layout {
    version: u32,
    args: Vec<Shape>,
}

impl Layout {
    fn read(args: &[SurfaceType]) -> Result<Self, String> {
        let args = args
            .iter()
            .enumerate()
            .map(|(i, ty)| Shape::read(ty, &format!("argument {}", i + 1), false))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            version: VERSION,
            args,
        })
    }

    /// Compile the app entry and derive the Rust layout for the named drawer.
    pub fn from_contract(entry: &Path, name: &str) -> Result<Self, String> {
        let (plan, map) = contract::compile_path_mapped_with_omissions(entry, false)
            .map_err(|errors| contract::format_compile_errors(&errors))?;
        Self::selected(&plan, &map, |surface| surface == name)?
            .remove(name)
            .ok_or_else(|| format!("Drawer {name}: no surface call in {}", entry.display()))
    }

    pub(crate) fn selected<'a>(
        plan: &'a Plan,
        map: &SourceMap,
        selected: impl Fn(&str) -> bool,
    ) -> Result<BTreeMap<&'a str, Self>, String> {
        let mut layouts = BTreeMap::new();
        for (id, surface) in plan.surfaces.iter().enumerate() {
            let name = plan.str(surface.name);
            if !selected(name) {
                continue;
            }
            let read = || {
                if surface.mode == SurfaceArgsMode::Named && surface.args.len != 0 {
                    return Err("use positional surface arguments".into());
                }
                let signature = map
                    .surface_signature(SurfacesId(id as u32))
                    .ok_or("missing a checked Contract signature")?;
                let layout = Self::read(signature)?;
                if let Some(first) = layouts.get(name) {
                    if let Some(diff) = layout.difference(first, "call", "first call") {
                        return Err(diff);
                    }
                    return Ok(None);
                }
                Ok(Some(layout))
            };
            if let Some(layout) = read().map_err(|err: String| format!("Drawer {name}: {err}"))? {
                layouts.insert(name, layout);
            }
        }
        Ok(layouts)
    }

    fn difference(&self, other: &Self, call: &str, module: &str) -> Option<String> {
        if self.version != other.version {
            return Some(format!(
                "ABI version: {call} {}, {module} {}",
                self.version, other.version
            ));
        }
        for (i, (ty, other_ty)) in self.args.iter().zip(&other.args).enumerate() {
            if let Some(diff) =
                ty.difference(other_ty, &format!("argument {}", i + 1), call, module)
            {
                return Some(diff);
            }
        }
        (self.args.len() != other.args.len()).then(|| {
            format!(
                "argument {}: {call} has {} arguments, {module} has {}",
                self.args.len().min(other.args.len()) + 1,
                self.args.len(),
                other.args.len()
            )
        })
    }

    pub(crate) fn verify(&self, signature: &[u8], id: u32) -> Result<(), String> {
        let mut other: Self = serde_json::from_slice(signature)
            .map_err(|err| format!("cannot read the module's layout signature: {err}"))?;
        let expected = if other.version == 2 {
            // Version 2 hashed the serialized list maximum. Match its original seal.
            other.version = VERSION;
            signature_id(signature)
        } else {
            self.id()
        };
        if let Some(diff) = self.difference(&other, "call", "module") {
            return Err(diff);
        }
        if id != expected {
            return Err(format!("layout identifier: call {expected}, module {id}"));
        }
        Ok(())
    }

    fn descriptor(&self) -> String {
        serde_json::to_string(self).unwrap()
    }

    fn id(&self) -> u32 {
        signature_id(self.descriptor().as_bytes())
    }

    pub(crate) fn writers(&self, selected: &mut BTreeSet<Writer>) {
        for arg in &self.args {
            arg.writers(selected);
        }
    }

    pub(crate) fn fixed_input_bytes(&self) -> usize {
        FRAME_BYTES + self.args.iter().map(Shape::size).sum::<usize>()
    }

    pub(crate) fn javascript(&self, writers: &str) -> String {
        let size = self.fixed_input_bytes();
        let mut js = format!("(args,box,scale)=>packDrawing({size},({writers})=>{{number(0,box.width);number(8,box.height);number(16,scale);");
        let mut offset = FRAME_BYTES;
        for (i, shape) in self.args.iter().enumerate() {
            shape.write_js(&mut js, &offset.to_string(), &format!("args[{i}]"));
            offset += shape.size();
        }
        js.push_str("})");
        js
    }

    /// Emit the Rust declarations and build-only Wasm signature included by the drawer crate.
    pub fn rust(&self) -> String {
        let mut fields = String::from("    width: f64,\n    height: f64,\n    scale: f64,\n");
        let descriptor = self.descriptor();
        let mut definitions = format!(
            "const DRAW_LAYOUT: u32 = {};\n#[allow(dead_code)]\n#[unsafe(link_section = {SECTION:?})]\nstatic DRAW_SIGNATURE: [u8; {}] = {:?};\n",
            self.id(), descriptor.len(), descriptor.as_bytes()
        );
        for (i, shape) in self.args.iter().enumerate() {
            let ty = shape.rust_type(i, &mut definitions);
            writeln!(fields, "    a{i}: {ty},").unwrap();
        }
        format!("{definitions}#[repr(C)]\nstruct Args {{\n{fields}}}\n")
    }
}

fn signature_id(descriptor: &[u8]) -> u32 {
    let mut hash = Sha256::new();
    hash.update(b"exact-rectangle-drawer\0");
    hash.update(descriptor);
    u32::from_le_bytes(hash.finalize()[..4].try_into().unwrap())
}
