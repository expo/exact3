//! Generates pure CSS style enums, `StyleId`, `StyleCodec`, `StyleMask`,
//! `COLOR_ROLES`, `Material`, and `ButtonStyle` from `kernel/tables/schema.json`
//! (P15 single table; LLP 1210.000 D1).

use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

const SCHEMA_PATH: &str = "../../../kernel/tables/schema.json";

#[derive(Deserialize)]
struct Schema {
    enums: BTreeMap<String, EnumDef>,
    styles: Vec<StyleRow>,
    materials: Vec<[String; 7]>,
    #[serde(rename = "buttonStyles")]
    button_styles: Vec<[String; 5]>,
    colors: Vec<[String; 8]>,
    #[serde(rename = "textStyleBodies")]
    text_style_bodies: Vec<f32>,
    #[serde(rename = "textStyles")]
    text_styles: Vec<TextStyleRow>,
    lengths: Vec<String>,
    #[serde(rename = "lengthRamps")]
    length_ramps: Vec<(String, Vec<f32>)>,
    metrics: Vec<MetricRow>,
    scale: Vec<Vec<serde_json::Value>>,
    #[serde(default)]
    symbols: Vec<[String; 3]>,
    #[serde(rename = "symbolAliases", default)]
    symbol_aliases: Vec<[String; 2]>,
    #[serde(rename = "symbolGlyphs", default)]
    symbol_glyphs: Vec<(String, String, String, bool)>,
}

type TextStyleRow = (
    String,
    String,
    String,
    String,
    [u16; 4],
    Vec<f32>,
    [Option<f32>; 4],
);

#[derive(Deserialize)]
#[serde(untagged)]
enum MetricCell {
    Number(f64),
    Text(String),
}

type MetricRow = Vec<MetricCell>;

#[derive(Deserialize)]
struct EnumDef {
    values: Vec<String>,
    default: String,
    #[serde(default)]
    refused: Vec<String>,
}

#[derive(Deserialize)]
struct StyleRow {
    bit: u32,
    field: String,
    codec: String,
    #[serde(rename = "admitsAuto", default)]
    admits_auto: bool,
    #[serde(rename = "refusesPercent", default)]
    refuses_percent: bool,
    #[serde(default)]
    layout: bool,
    #[serde(default)]
    text: bool,
    #[serde(default)]
    inherited: bool,
    #[serde(default)]
    default: serde_json::Value,
    #[serde(default)]
    ends: bool,
    #[serde(default)]
    rare: bool,
    #[serde(default)]
    cold: bool,
    #[serde(default)]
    separate: bool,
    #[serde(default)]
    keywords: Option<String>,
    #[serde(default)]
    capability: Option<String>,
}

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

fn packed_table(ty: &str, rows: &[(u64, &str)]) -> (String, Vec<usize>) {
    let max = rows.iter().map(|(id, _)| *id).max().unwrap_or(0) as usize;
    assert!(
        max < 2 * rows.len() + 8,
        "{ty}: discriminants too sparse to pack"
    );
    let mut names = vec![""; max + 1];
    for (id, name) in rows {
        assert!(
            name.is_ascii() && !name.contains(['"', '\\']),
            "{ty}: {name}"
        );
        assert!(
            names[*id as usize].is_empty(),
            "{ty}: discriminant {id} twice"
        );
        names[*id as usize] = name;
    }
    let (mut packed, mut ends) = (String::new(), Vec::new());
    for name in names {
        packed.push_str(name);
        ends.push(packed.len());
    }
    assert!(
        packed.len() <= usize::from(u16::MAX),
        "{ty}: names past u16 offsets"
    );
    (packed, ends)
}

fn debug_from_name(w: &mut String, ty: &str, rows: &[(&str, &str)]) {
    let body = if rows.iter().all(|(ident, name)| ident == name) {
        "f.write_str(self.name())"
    } else {
        assert!(
            rows.iter().all(|(ident, name)| *ident == pascal(name)),
            "{ty}: a variant is spelled neither as its name nor as pascal(name)"
        );
        "debug_pascal(self.name(), f)"
    };
    writeln!(w, "impl ::core::fmt::Debug for {ty} {{").unwrap();
    writeln!(
        w,
        "    fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {{ {body} }}"
    )
    .unwrap();
    writeln!(w, "}}").unwrap();
}

fn hex_rgba(hex: &str) -> [u8; 4] {
    let h = hex
        .strip_prefix('#')
        .expect("schema: a tint is #rrggbb[aa]");
    assert!(matches!(h.len(), 6 | 8), "schema: a tint is #rrggbb[aa]");
    let byte = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).expect("schema: a tint is hex");
    [
        byte(0),
        byte(2),
        byte(4),
        if h.len() == 8 { byte(6) } else { 255 },
    ]
}

fn codec_variant(s: &str) -> (&'static str, Option<&str>) {
    match s {
        "dimension" => ("Dimension", None),
        "line-height" => ("LineHeight", None),
        "f32" => ("F32", None),
        "u8" => ("U8", None),
        "u16" => ("U16", None),
        "u32" => ("U32", None),
        "i32" => ("I32", None),
        "auto-i32" => ("AutoI32", None),
        "color" => ("ColorValue", None),
        "auto-color" | "current-color" => ("KeywordColor", None),
        "vec2" => ("Vec2", None),
        "tracks" => ("Tracks", None),
        "placement" => ("Placement", None),
        "transitions" => ("Transitions", None),
        "animations" => ("Animations", None),
        "paint" => ("Paint", None),
        "dasharray" => ("DashArray", None),
        "transform" => ("Transform", None),
        "transform-origin" => ("TransformOrigin", None),
        "paint-order" => ("PaintOrder", None),
        "marker" => ("Marker", None),
        "filter" => ("Filter", None),
        "clip-path" => ("ClipPath", None),
        "aspect-ratio" => ("AspectRatio", None),
        "shape-outside" => ("ShapeOutside", None),
        "background-image" => ("BackgroundImage", None),
        "symbol-palette" => ("SymbolPalette", None),
        "rotate-axis" => ("RotateAxis", None),
        "backdrop-filter" => ("BackdropFilter", None),
        "box-shadow" => ("BoxShadow", None),
        "font-variations" => ("FontVariations", None),
        "font-features" => ("FontFeatures", None),
        "text-shadow" => ("TextShadow", None),
        "mask-image" => ("MaskImage", None),
        "corner-shape" => ("CornerShape", None),
        "drag-timeline" => ("DragTimeline", None),
        "animation-timeline" => ("AnimationTimeline", None),
        "animation-range" => ("AnimationRange", None),
        "timeline-name" => ("TimelineName", None),
        "view-timeline-inset" => ("ViewTimelineInset", None),
        "position-try-fallbacks" => ("PositionTryFallbacks", None),
        "timeline-scope" => ("TimelineScope", None),
        other => match other.strip_prefix("enum:") {
            Some(name) => ("Enum", Some(name)),
            None => panic!("unknown style codec `{other}`"),
        },
    }
}

const KEYWORD_BITS: &str = r#"    /// This value's bits: 0 for the first, every `no-` value's for `none`
    /// (every value's where none is a `no-` one), else its own bit.
    pub fn keyword_bits(self) -> u8 {
        if self as u8 == 0 { return 0; }
        let (mut bit, mut no, mut all) = (0u32, 0u8, 0u8);
        for v in &Self::ALL[1..] {
            if v.name() == "none" { continue; }
            let own = 1u8 << bit;
            bit += 1;
            if *v == self { return own; }
            if v.name().starts_with("no-") { no |= own; }
            all |= own;
        }
        if no == 0 { all } else { no }
    }
    /// A space-separated keyword list as a row's bits.
    pub fn bits(text: &str) -> Option<u8> {
        let words = text.split_ascii_whitespace().count();
        let mut bits = 0u8;
        for word in text.split_ascii_whitespace() {
            let v = Self::from_name(word)?;
            if (v as u8 == 0 || word == "none") && words > 1 { return None; }
            let b = v.keyword_bits();
            if bits & b != 0 { return None; }
            bits |= b;
        }
        let paired = |v: &Self| v.name().strip_prefix("no-").and_then(Self::from_name).is_some_and(|on| bits & on.keyword_bits() != 0 && bits & v.keyword_bits() != 0);
        if words > 1 && Self::ALL.iter().any(paired) { return None; }
        (words > 0).then_some(bits)
    }
    /// A row's bits as CSS.
    pub fn css(bits: u8) -> String {
        if bits != 0 && Self::from_name("none").is_some_and(|none| none.keyword_bits() == bits) { return "none".to_string(); }
        let words: Vec<&str> = Self::ALL[1..].iter().filter(|v| v.name() != "none" && bits & v.keyword_bits() != 0).map(|v| v.name()).collect();
        if words.is_empty() { Self::ALL[0].name().to_string() } else { words.join(" ") }
    }
"#;

fn generate(schema: &Schema) -> String {
    let mut o = String::new();
    let w = &mut o;
    let mask_words = schema.styles.len().div_ceil(64).max(1);
    w.push_str(concat!(
        "fn packed_name(names: &'static str, ends: &'static [u16], i: usize) -> &'static str {\n",
        "    let start = if i == 0 { 0 } else { usize::from(ends[i - 1]) };\n",
        "    &names[start..usize::from(ends[i])]\n",
        "}\n",
        "fn packed_find(names: &'static str, ends: &'static [u16], name: &str) -> Option<usize> {\n",
        "    let mut start = 0;\n",
        "    for (i, &end) in ends.iter().enumerate() {\n",
        "        let end = usize::from(end);\n",
        "        if names[start..end] == *name { return Some(i); }\n",
        "        start = end;\n",
        "    }\n",
        "    None\n",
        "}\n",
        "fn debug_pascal(name: &str, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {\n",
        "    use ::core::fmt::Write as _;\n",
        "    for word in name.split(|c: char| c == '_' || c == '-' || c.is_ascii_whitespace()) {\n",
        "        let mut chars = word.chars();\n",
        "        if let Some(first) = chars.next() {\n",
        "            f.write_char(first.to_ascii_uppercase())?;\n",
        "            f.write_str(chars.as_str())?;\n",
        "        }\n",
        "    }\n",
        "    Ok(())\n",
        "}\n",
    ));
    // ---- Materials -------------------------------------------------------
    writeln!(
        w,
        "pub const MATERIALS: &[&str] = &{:?};",
        schema.materials.iter().map(|r| &r[0]).collect::<Vec<_>>()
    )
    .unwrap();
    w.push_str(concat!(
        "#[derive(Debug, Clone, Copy, PartialEq)]\n",
        "pub struct Material {\n",
        "    pub ios: &'static str,\n",
        "    pub macos: &'static str,\n",
        "    pub blur: f32,\n",
        "    pub saturate: f32,\n",
        "    pub light: [u8; 4],\n",
        "    pub dark: [u8; 4],\n",
        "}\n",
    ));
    writeln!(
        w,
        "pub fn material(name: &str) -> Option<Material> {{ match name {{"
    )
    .unwrap();
    for [name, ios, macos, blur, saturate, light, dark] in &schema.materials {
        writeln!(
            w,
            "{name:?} => Some(Material {{ ios: {ios:?}, macos: {macos:?}, blur: {blur}.0, saturate: {saturate}.0, light: {:?}, dark: {:?} }}),",
            hex_rgba(light),
            hex_rgba(dark)
        )
        .unwrap();
    }
    writeln!(w, "_ => None, }} }}").unwrap();
    // ---- Button styles ---------------------------------------------------
    writeln!(
        w,
        "pub const BUTTON_STYLES: &[&str] = &{:?};",
        schema
            .button_styles
            .iter()
            .map(|r| &r[0])
            .collect::<Vec<_>>()
    )
    .unwrap();
    w.push_str(concat!(
        "#[derive(Debug, Clone, Copy, PartialEq, Eq)]\n",
        "pub struct ButtonStyle {\n",
        "    pub ios: &'static str,\n",
        "    pub ios_before_26: &'static str,\n",
        "    pub macos: &'static str,\n",
        "    pub look: &'static str,\n",
        "}\n",
    ));
    writeln!(
        w,
        "pub fn button_style(name: &str) -> Option<ButtonStyle> {{ match name {{"
    )
    .unwrap();
    for [name, ios, before, macos, look] in &schema.button_styles {
        writeln!(
            w,
            "{name:?} => Some(ButtonStyle {{ ios: {ios:?}, ios_before_26: {before:?}, macos: {macos:?}, look: {look:?} }}),"
        )
        .unwrap();
    }
    writeln!(w, "_ => None, }} }}").unwrap();
    // ---- Color roles -----------------------------------------------------
    w.push_str(concat!(
        "#[derive(Debug, Clone, Copy, PartialEq, Eq)]\n",
        "pub struct ColorRole {\n",
        "    pub name: &'static str,\n",
        "    pub alias: &'static str,\n",
        "    pub ios: &'static str,\n",
        "    pub macos: &'static str,\n",
        "    pub light: u32,\n",
        "    pub dark: u32,\n",
        "    pub neutral_light: u32,\n",
        "    pub neutral_dark: u32,\n",
        "}\n",
        "pub const COLOR_ROLES: &[ColorRole] = &[\n",
    ));
    for [name, alias, ios, macos, light, dark, neutral_light, neutral_dark] in &schema.colors {
        writeln!(
            w,
            "ColorRole {{ name: {name:?}, alias: {alias:?}, ios: {ios:?}, macos: {macos:?}, light: {:#010x}, dark: {:#010x}, neutral_light: {:#010x}, neutral_dark: {:#010x} }},",
            u32::from_be_bytes(hex_rgba(light)),
            u32::from_be_bytes(hex_rgba(dark)),
            u32::from_be_bytes(hex_rgba(neutral_light)),
            u32::from_be_bytes(hex_rgba(neutral_dark)),
        )
        .unwrap();
    }
    w.push_str("];\n");
    // ---- Pure CSS enums --------------------------------------------------
    for (name, def) in &schema.enums {
        writeln!(w, "#[repr(u8)]").unwrap();
        writeln!(w, "#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]").unwrap();
        writeln!(w, "pub enum {name} {{").unwrap();
        for (i, v) in def.values.iter().enumerate() {
            if *v == def.default {
                writeln!(w, "    #[default]").unwrap();
            }
            writeln!(w, "    {} = {},", pascal(v), i).unwrap();
        }
        writeln!(w, "}}").unwrap();
        writeln!(w, "impl {name} {{").unwrap();
        writeln!(
            w,
            "    pub const ALL: [{name}; {}] = [{}];",
            def.values.len(),
            def.values
                .iter()
                .map(|v| format!("{name}::{}", pascal(v)))
                .collect::<Vec<_>>()
                .join(", ")
        )
        .unwrap();
        writeln!(
            w,
            "    pub fn from_wire(value: u8) -> Option<Self> {{ match value {{"
        )
        .unwrap();
        for (i, v) in def.values.iter().enumerate() {
            writeln!(w, "        {i} => Some({name}::{}),", pascal(v)).unwrap();
        }
        writeln!(w, "        _ => None, }} }}").unwrap();
        let rows: Vec<(u64, &str)> = def
            .values
            .iter()
            .enumerate()
            .map(|(i, v)| (i as u64, v.as_str()))
            .collect();
        let (names, ends) = packed_table(name, &rows);
        writeln!(w, "    const NAMES: &'static str = {names:?};").unwrap();
        writeln!(w, "    const ENDS: &'static [u16] = &{ends:?};").unwrap();
        writeln!(
            w,
            "    pub fn name(self) -> &'static str {{ packed_name(Self::NAMES, Self::ENDS, self as usize) }}"
        )
        .unwrap();
        writeln!(
            w,
            "    pub fn from_name(name: &str) -> Option<Self> {{ packed_find(Self::NAMES, Self::ENDS, name).map(|i| Self::ALL[i]) }}"
        )
        .unwrap();
        if schema
            .styles
            .iter()
            .any(|r| r.keywords.as_deref() == Some(name.as_str()))
        {
            w.push_str(KEYWORD_BITS);
        }
        writeln!(w, "}}").unwrap();
        let idents: Vec<String> = def.values.iter().map(|v| pascal(v)).collect();
        let drows: Vec<(&str, &str)> = idents
            .iter()
            .zip(&def.values)
            .map(|(i, v)| (i.as_str(), v.as_str()))
            .collect();
        debug_from_name(w, name, &drows);
    }
    // ---- StyleCodec & StyleId --------------------------------------------
    writeln!(w, "#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]").unwrap();
    writeln!(w, "pub enum StyleCodec {{ Dimension, LineHeight, F32, U8, U16, U32, I32, AutoI32, ColorValue, KeywordColor, Vec2, Tracks, Placement, Transitions, Animations, ClipPath, ShapeOutside, AspectRatio, Paint, DashArray, Transform, TransformOrigin, PaintOrder, Marker, Filter, BackgroundImage, BackdropFilter, BoxShadow, TextShadow, FontVariations, FontFeatures, MaskImage, CornerShape, RotateAxis, SymbolPalette, DragTimeline, AnimationTimeline, AnimationRange, TimelineScope, TimelineName, ViewTimelineInset, PositionTryFallbacks, Enum }}").unwrap();
    writeln!(w, "#[repr(u8)]").unwrap();
    writeln!(
        w,
        "#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]"
    )
    .unwrap();
    writeln!(w, "pub enum StyleId {{").unwrap();
    for row in &schema.styles {
        writeln!(w, "    {} = {},", pascal(&row.field), row.bit).unwrap();
    }
    writeln!(w, "}}").unwrap();
    writeln!(w, "impl StyleId {{").unwrap();
    writeln!(w, "    pub const COUNT: usize = {};", schema.styles.len()).unwrap();
    writeln!(
        w,
        "    pub const ALL: [StyleId; {}] = [{}];",
        schema.styles.len(),
        schema
            .styles
            .iter()
            .map(|r| format!("StyleId::{}", pascal(&r.field)))
            .collect::<Vec<_>>()
            .join(", ")
    )
    .unwrap();
    writeln!(w, "    pub const fn bit(self) -> u32 {{ self as u32 }}").unwrap();
    writeln!(
        w,
        "    pub fn from_bit(bit: u32) -> Option<Self> {{ if (bit as usize) < Self::COUNT {{ Some(Self::ALL[bit as usize]) }} else {{ None }} }}"
    )
    .unwrap();
    let srows: Vec<(u64, &str)> = schema
        .styles
        .iter()
        .map(|r| (u64::from(r.bit), r.field.as_str()))
        .collect();
    let (names, ends) = packed_table("StyleId", &srows);
    assert_eq!(ends.len(), schema.styles.len(), "StyleId: bits are dense");
    writeln!(w, "    const NAMES: &'static str = {names:?};").unwrap();
    writeln!(w, "    const ENDS: &'static [u16] = &{ends:?};").unwrap();
    writeln!(
        w,
        "    pub fn name(self) -> &'static str {{ packed_name(Self::NAMES, Self::ENDS, self as usize) }}"
    )
    .unwrap();
    writeln!(
        w,
        "    pub fn from_name(name: &str) -> Option<Self> {{ packed_find(Self::NAMES, Self::ENDS, name).map(|i| Self::ALL[i]) }}"
    )
    .unwrap();
    w.push_str("    pub fn capability(self) -> Option<&'static str> {\n        match self {\n");
    for row in &schema.styles {
        if let Some(name) = &row.capability {
            writeln!(
                w,
                "            StyleId::{} => Some({name:?}),",
                pascal(&row.field)
            )
            .unwrap();
        }
    }
    w.push_str("            _ => None,\n        }\n    }\n");
    writeln!(w, "    pub fn codec(self) -> StyleCodec {{ match self {{").unwrap();
    for row in &schema.styles {
        let (variant, _) = codec_variant(&row.codec);
        writeln!(
            w,
            "        StyleId::{} => StyleCodec::{variant},",
            pascal(&row.field)
        )
        .unwrap();
    }
    writeln!(w, "    }} }}").unwrap();
    writeln!(
        w,
        "    pub fn enum_from_name(self, name: &str) -> Option<u8> {{ match self {{"
    )
    .unwrap();
    for row in &schema.styles {
        if let (_, Some(enum_name)) = codec_variant(&row.codec) {
            writeln!(
                w,
                "        StyleId::{} => {enum_name}::from_name(name).map(|v| v as u8),",
                pascal(&row.field)
            )
            .unwrap();
        }
    }
    writeln!(w, "        _ => None, }} }}").unwrap();
    writeln!(
        w,
        "    pub fn enum_names(self) -> &'static [&'static str] {{ match self {{"
    )
    .unwrap();
    for row in &schema.styles {
        let ename = match codec_variant(&row.codec) {
            (_, Some(n)) => Some(n),
            _ => row.keywords.as_deref(),
        };
        if let Some(ename) = ename {
            writeln!(
                w,
                "        StyleId::{} => &{:?},",
                pascal(&row.field),
                schema.enums[ename].values
            )
            .unwrap();
        }
    }
    writeln!(w, "        _ => &[], }} }}").unwrap();
    writeln!(
        w,
        "    pub fn refused_enum_names(self) -> &'static [&'static str] {{ match self {{"
    )
    .unwrap();
    for row in &schema.styles {
        if let (_, Some(ename)) = codec_variant(&row.codec) {
            let refused = &schema.enums[ename].refused;
            if !refused.is_empty() {
                writeln!(
                    w,
                    "        StyleId::{} => &{refused:?},",
                    pascal(&row.field)
                )
                .unwrap();
            }
        }
    }
    writeln!(w, "        _ => &[], }} }}").unwrap();
    for (method, pred) in [
        (
            "admits_auto",
            (|r: &StyleRow| r.admits_auto) as fn(&StyleRow) -> bool,
        ),
        ("refuses_percent", |r| r.refuses_percent),
        ("affects_layout", |r| r.layout),
        ("affects_text", |r| r.text),
        ("inherited", |r| r.inherited),
    ] {
        writeln!(w, "    pub fn {method}(self) -> bool {{").unwrap();
        let members: Vec<_> = schema
            .styles
            .iter()
            .filter(|r| pred(r))
            .map(|r| format!("StyleId::{}", pascal(&r.field)))
            .collect();
        if members.is_empty() {
            writeln!(w, "        false").unwrap();
        } else {
            writeln!(w, "        matches!(self, {})", members.join(" | ")).unwrap();
        }
        writeln!(w, "    }}").unwrap();
    }
    writeln!(w, "}}").unwrap();
    let idents: Vec<String> = schema.styles.iter().map(|r| pascal(&r.field)).collect();
    let drows: Vec<(&str, &str)> = idents
        .iter()
        .zip(&schema.styles)
        .map(|(i, r)| (i.as_str(), r.field.as_str()))
        .collect();
    debug_from_name(w, "StyleId", &drows);
    // ---- StyleMask -------------------------------------------------------
    writeln!(w, "pub const STYLE_MASK_WORDS: usize = {mask_words};").unwrap();
    writeln!(
        w,
        "#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]"
    )
    .unwrap();
    writeln!(
        w,
        "pub struct StyleMask {{ pub words: [u64; STYLE_MASK_WORDS] }}"
    )
    .unwrap();
    let word_mask = |pred: &dyn Fn(&StyleRow) -> bool| -> String {
        let mut words = vec![0u64; mask_words];
        for r in schema.styles.iter().filter(|r| pred(r)) {
            words[(r.bit / 64) as usize] |= 1u64 << (r.bit % 64);
        }
        words
            .iter()
            .map(|x| format!("{x:#018x}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let reserved = {
        let mut words = vec![u64::MAX; mask_words];
        for r in &schema.styles {
            words[(r.bit / 64) as usize] &= !(1u64 << (r.bit % 64));
        }
        words
            .iter()
            .map(|x| format!("{x:#018x}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    writeln!(w, "impl StyleMask {{").unwrap();
    writeln!(
        w,
        "    pub const EMPTY: StyleMask = StyleMask {{ words: [0; STYLE_MASK_WORDS] }};"
    )
    .unwrap();
    writeln!(
        w,
        "    pub const ALL: StyleMask = StyleMask {{ words: [{}] }};",
        word_mask(&|_| true)
    )
    .unwrap();
    writeln!(
        w,
        "    pub const LAYOUT: StyleMask = StyleMask {{ words: [{}] }};",
        word_mask(&|r| r.layout)
    )
    .unwrap();
    writeln!(
        w,
        "    pub const TEXT: StyleMask = StyleMask {{ words: [{}] }};",
        word_mask(&|r| r.text)
    )
    .unwrap();
    writeln!(
        w,
        "    pub const INHERITED: StyleMask = StyleMask {{ words: [{}] }};",
        word_mask(&|r| r.inherited)
    )
    .unwrap();
    writeln!(
        w,
        "    pub const RESERVED: StyleMask = StyleMask {{ words: [{reserved}] }};"
    )
    .unwrap();
    writeln!(
        w,
        "    pub fn rare() -> StyleMask {{ StyleMask {{ words: [{}] }} }}",
        word_mask(&|r| r.rare)
    )
    .unwrap();
    writeln!(
        w,
        "    pub fn cold() -> StyleMask {{ StyleMask {{ words: [{}] }} }}",
        word_mask(&|r| r.cold)
    )
    .unwrap();
    writeln!(
        w,
        "    pub fn ordinary() -> StyleMask {{ StyleMask {{ words: [{}] }} }}",
        word_mask(&|r| !r.separate)
    )
    .unwrap();
    w.push_str(concat!(
        "    pub const fn of(id: StyleId) -> StyleMask {\n",
        "        let mut words = [0u64; STYLE_MASK_WORDS];\n",
        "        words[(id as u32 / 64) as usize] |= 1u64 << (id as u32 % 64);\n",
        "        StyleMask { words }\n",
        "    }\n",
        "    pub const fn has(self, id: StyleId) -> bool {\n",
        "        (self.words[(id as u32 / 64) as usize] & (1u64 << (id as u32 % 64))) != 0\n",
        "    }\n",
        "    pub fn set(&mut self, id: StyleId) { self.words[(id as u32 / 64) as usize] |= 1u64 << (id as u32 % 64); }\n",
        "    pub fn clear(&mut self, id: StyleId) { self.words[(id as u32 / 64) as usize] &= !(1u64 << (id as u32 % 64)); }\n",
        "    pub fn is_empty(self) -> bool { self.words.iter().all(|w| *w == 0) }\n",
        "    pub fn intersects(self, other: StyleMask) -> bool { self.words.iter().zip(other.words.iter()).any(|(a, b)| a & b != 0) }\n",
        "    pub fn intersect(self, other: StyleMask) -> StyleMask { let mut out = self; for (a, b) in out.words.iter_mut().zip(other.words.iter()) { *a &= b; } out }\n",
        "    pub fn union(self, other: StyleMask) -> StyleMask { let mut out = self; for (a, b) in out.words.iter_mut().zip(other.words.iter()) { *a |= b; } out }\n",
        "    pub fn minus(self, other: StyleMask) -> StyleMask { let mut out = self; for (a, b) in out.words.iter_mut().zip(other.words.iter()) { *a &= !b; } out }\n",
        "    pub fn count(self) -> u32 { self.words.iter().map(|w| w.count_ones()).sum() }\n",
        "    pub fn iter(self) -> impl Iterator<Item = StyleId> {\n",
        "        let mut words = self.words; let mut i = 0;\n",
        "        core::iter::from_fn(move || {\n",
        "            while i < words.len() {\n",
        "                let word = words[i];\n",
        "                if word == 0 { i += 1; continue; }\n",
        "                let bit = word.trailing_zeros(); words[i] = word & (word - 1);\n",
        "                if let Some(id) = StyleId::from_bit(i as u32 * 64 + bit) { return Some(id); }\n",
        "                i += 1;\n",
        "            }\n",
        "            None\n",
        "        })\n",
        "    }\n",
        "}\n",
    ));
    write_text_styles(&mut o, &schema.text_style_bodies, &schema.text_styles);
    write_lengths(&mut o, &schema.lengths, &schema.length_ramps);
    write_metrics(&mut o, &schema.metrics);
    o
}

fn write_text_styles(w: &mut String, bodies: &[f32], styles: &[TextStyleRow]) {
    assert!(!bodies.is_empty() && bodies.windows(2).all(|p| p[0] < p[1]));
    assert!(styles.len() <= 64);
    w.push_str(concat!(
        "#[derive(Debug, Clone, Copy, PartialEq)]\n",
        "pub struct TextStyleSpec {\n",
        "    pub name: &'static str,\n",
        "    pub alias: &'static str,\n",
        "    pub ios: &'static str,\n",
        "    pub macos: &'static str,\n",
        "    pub weights: [u16; 4],\n",
        "    pub sizes: &'static [f32],\n",
        "    pub leadings: [Option<f32>; 4],\n",
        "}\n",
    ));
    writeln!(w, "pub const TEXT_STYLE_BODIES: &[f32] = &{bodies:?};").unwrap();
    w.push_str("pub const TEXT_STYLES: &[TextStyleSpec] = &[\n");
    for (name, alias, ios, macos, weights, sizes, leadings) in styles {
        assert_eq!(sizes.len(), bodies.len());
        writeln!(
            w,
            "    TextStyleSpec {{ name: {name:?}, alias: {alias:?}, ios: {ios:?}, macos: {macos:?}, weights: {weights:?}, sizes: &{sizes:?}, leadings: {leadings:?} }},",
        )
        .unwrap();
    }
    w.push_str("];\n");
}

fn write_lengths(w: &mut String, lengths: &[String], ramps: &[(String, Vec<f32>)]) {
    writeln!(w, "pub const NAMED_LENGTHS: &[&str] = &{lengths:?};").unwrap();
    w.push_str("pub const LENGTH_RAMPS: &[(&str, &[f32])] = &[\n");
    for (name, sizes) in ramps {
        writeln!(w, "    ({name:?}, &{sizes:?}),").unwrap();
    }
    w.push_str("];\n");
}

fn metric_cell(name: &str, kind: &str, cell: &MetricCell) -> String {
    match (kind, cell) {
        (_, MetricCell::Number(n)) => format!("MetricValue::Number({n:?})"),
        (_, MetricCell::Text(t)) if t == "unset" => "MetricValue::Text(\"unset\")".into(),
        ("style" | "style length", MetricCell::Text(t)) => format!("MetricValue::Text({t:?})"),
        ("length", MetricCell::Text(t)) => {
            let (unit, variant) = if t.ends_with("rem") {
                ("rem", "Rem")
            } else {
                ("em", "Em")
            };
            let n: f64 = t
                .strip_suffix(unit)
                .and_then(|v| v.parse().ok())
                .unwrap_or_else(|| panic!("schema: metric {name}: invalid length {t}"));
            format!("MetricValue::{variant}({n:?})")
        }
        _ => panic!("schema: metric {name}: invalid cell for {kind}"),
    }
}

fn write_metrics(w: &mut String, metrics: &[MetricRow]) {
    w.push_str(concat!(
        "#[derive(Debug, Clone, Copy, PartialEq)]\n",
        "pub enum MetricValue { Number(f64), Text(&'static str), Em(f64), Rem(f64) }\n",
        "#[derive(Debug, Clone, Copy, PartialEq, Eq)]\n",
        "pub enum MetricKind { Style, Length, Number }\n",
        "#[derive(Debug, Clone, Copy, PartialEq)]\n",
        "pub struct Metric {\n",
        "    pub name: &'static str,\n",
        "    pub kind: MetricKind,\n",
        "    pub length: bool,\n",
        "    pub ios: MetricValue,\n",
        "    pub macos: MetricValue,\n",
        "    pub web: MetricValue,\n",
        "    pub neutral: MetricValue,\n",
        "    pub material: MetricValue,\n",
        "    pub terminal: MetricValue,\n",
        "}\n",
    ));
    let mut names = BTreeSet::new();
    let mut rows = String::new();
    let mut ids = String::new();
    for (index, row) in metrics.iter().enumerate() {
        let (MetricCell::Text(name), MetricCell::Text(kind)) = (&row[0], &row[1]) else {
            panic!("schema: metric row opens with name and kind");
        };
        assert!(names.insert(name.as_str()));
        let variant = match kind.as_str() {
            "style" | "style length" => "Style",
            "length" => "Length",
            "number" => "Number",
            _ => panic!("schema: metric {name}: unknown kind {kind}"),
        };
        let length = kind == "length" || kind == "style length";
        let unset = MetricCell::Text("unset".into());
        let [ios, macos, web, neutral, material] = match &row[2..] {
            [neutral] => [&unset, &unset, &unset, neutral, &unset],
            [ios, macos, web, neutral] => [ios, macos, web, neutral, web],
            [ios, macos, web, neutral, material] => [ios, macos, web, neutral, material],
            _ => panic!("schema: metric {name}: unexpected column count"),
        }
        .map(|cell| metric_cell(name, kind, cell));
        writeln!(
            rows,
            "    Metric {{ name: {name:?}, kind: MetricKind::{variant}, length: {length}, ios: {ios}, macos: {macos}, web: {web}, neutral: {neutral}, material: {material}, terminal: {web} }},",
        )
        .unwrap();
        if variant != "Style" {
            writeln!(
                ids,
                "    pub const {}: usize = {index};",
                name.replace('-', "_").to_ascii_uppercase()
            )
            .unwrap();
        }
    }
    w.push_str("pub const METRICS: &[Metric] = &[\n");
    w.push_str(&rows);
    w.push_str("];\n");
    w.push_str("pub mod metric {\n");
    w.push_str(&ids);
    w.push_str("}\n");
}

fn symbol_spellings(schema: &Schema) -> BTreeMap<String, &str> {
    let mut spellings = BTreeMap::new();
    for [role, _, _] in &schema.symbols {
        spellings.insert(role.clone(), role.as_str());
    }
    for [role, apple, _] in &schema.symbols {
        let key = apple.replace(['.', '_'], "-");
        match spellings.get(&key) {
            None => {
                spellings.insert(key, role.as_str());
            }
            Some(prior) if prior == role => {}
            Some(prior) => assert!(
                schema
                    .symbols
                    .iter()
                    .any(|row| row[0] == *prior && row[1] == *apple),
                "schema: symbol spelling `{key}` names both `{role}` and `{prior}`"
            ),
        }
    }
    for [alias, role] in &schema.symbol_aliases {
        assert!(
            alias.starts_with(|c: char| c.is_ascii_lowercase())
                && alias
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-'),
            "schema: invalid symbol alias `{alias}`"
        );
        assert!(
            schema.symbols.iter().any(|row| row[0] == *role),
            "schema: symbol alias `{alias}`: `{role}` is no role"
        );
        assert!(
            spellings.insert(alias.clone(), role.as_str()).is_none(),
            "schema: symbol alias `{alias}` is already a spelling"
        );
    }
    spellings
}

fn generate_symbols(schema: &Schema) -> String {
    let mut o = String::new();
    let w = &mut o;
    writeln!(
        w,
        "pub const SYMBOL_ROLES: &[&str] = &{:?};",
        schema.symbols.iter().map(|row| &row[0]).collect::<Vec<_>>()
    )
    .unwrap();
    writeln!(
        w,
        "pub fn symbol(role: &str) -> Option<(&'static str, &'static str, bool)> {{ match role {{"
    )
    .unwrap();
    for [role, apple, path] in &schema.symbols {
        let filled = role.ends_with("-fill");
        writeln!(w, "    {role:?} => Some(({apple:?}, {path:?}, {filled})),").unwrap();
    }
    writeln!(w, "    _ => None, }} }}").unwrap();
    writeln!(
        w,
        "pub fn symbol_role(name: &str) -> Option<&'static str> {{ match name.replace(['.', '_'], \"-\").as_str() {{"
    )
    .unwrap();
    for (key, role) in symbol_spellings(schema) {
        writeln!(w, "    {key:?} => Some({role:?}),").unwrap();
    }
    writeln!(w, "    _ => None, }} }}").unwrap();
    writeln!(
        w,
        "pub fn symbol_glyph(role: &str, platform: &str) -> Option<(&'static str, bool)> {{ match (role, platform) {{"
    )
    .unwrap();
    for (role, platform, path, filled) in &schema.symbol_glyphs {
        writeln!(
            w,
            "    ({role:?}, {platform:?}) => Some(({path:?}, {filled})),"
        )
        .unwrap();
    }
    writeln!(w, "    _ => None, }} }}").unwrap();
    let pre_wrap = schema.enums["WhiteSpace"]
        .values
        .iter()
        .position(|v| v == "pre-wrap")
        .expect("WhiteSpace::pre-wrap in schema");
    writeln!(w, "pub const WHITE_SPACE_PRE_WRAP: u32 = {pre_wrap};").unwrap();
    o
}

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let schema_path = manifest.join(SCHEMA_PATH);
    println!("cargo:rerun-if-changed={}", schema_path.display());
    println!("cargo:rerun-if-changed=build.rs");
    let raw = fs::read_to_string(&schema_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", schema_path.display()));
    let schema: Schema = serde_json::from_str(&raw).expect("valid schema.json");
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    fs::write(out_dir.join("style_schema.rs"), generate(&schema)).unwrap();
    fs::write(out_dir.join("symbol_schema.rs"), generate_symbols(&schema)).unwrap();
    let mut scale_out = String::new();
    write_scale(&mut scale_out, &manifest, &schema.scale, &schema.metrics);
    fs::write(out_dir.join("scale_schema.rs"), scale_out).unwrap();
    println!("cargo:rerun-if-changed=build");
    if env::var_os("CARGO_FEATURE_CSS").is_some() {
        fs::write(
            out_dir.join("style_props.rs"),
            generate_style_props(&schema),
        )
        .unwrap();
    }
}

include!("build/style_props.rs");

// The base scale (LLP 1121 stage 11 B; `scale` in tables/schema.json): nine
// names an app's views read with no design defining them, a length in each
// column. Each cell names its source, and the build resolves it here, so a
// cell can never drift from the metric it reads. Read by `style/scale.rs`.

/// The base names, in the table's order.
const SCALE_NAMES: [&str; 9] = [
    "space.xs",
    "space.sm",
    "space.md",
    "space.lg",
    "space.xl",
    "radius.sm",
    "radius.md",
    "radius.lg",
    "radius.full",
];
/// The scale's columns, in a row's order after its name.
/// (No web column: the web draws the neutral look, and `style::scale` reads
/// the neutral cell for `Column::Web`, 2026-10-19.)
const SCALE_COLUMNS: [&str; 5] = ["ios", "macos", "neutral", "material", "terminal"];

/// Metric `name`'s value in `column` (`SCALE_COLUMNS`' index), in px: a
/// `length` row's number there, or a `style length` row's (length
/// marker: a `style` row written on a length property; a plain `style` row's
/// bare number may be a weight or a flex factor). The build refuses any
/// other: a reference reads a length, never text, `em`, `rem` or `unset`.
fn scale_metric(metrics: &[MetricRow], cell: &str, column: usize, name: &str) -> f64 {
    let row = metrics
        .iter()
        .find(|r| matches!(&r[0], MetricCell::Text(n) if n == name))
        .unwrap_or_else(|| panic!("schema: scale {cell}: `={name}` names no metric"));
    let MetricCell::Text(kind) = &row[1] else {
        unreachable!()
    };
    assert!(
        kind == "length" || kind == "style length",
        "schema: scale {cell}: `={name}` is a {kind} metric, which holds no length: name a \
         `length` or `style length` one"
    );
    // The metrics row's own column for this scale column (its columns are
    // iOS, the Mac, the web's first look, neutral, Material), as
    // `write_metrics` reads them: a neutral-only row has the neutral cell
    // alone, a four-cell row's Material is the web's, the terminal reads the
    // web's.
    let metric_column = [0, 1, 3, 4, 2][column];
    let at = |i: usize| -> Option<&MetricCell> {
        match (row.len() - 2, i) {
            (1, 3) => row.get(2),
            (1, _) => None,
            (4, 4) => row.get(2 + 2),
            (4 | 5, i) => row.get(2 + i),
            _ => panic!("schema: metric {name}: a row of {} values", row.len() - 2),
        }
    };
    match at(metric_column) {
        Some(MetricCell::Number(n)) if n.is_finite() && *n >= 0.0 => *n,
        _ => panic!(
            "schema: scale {cell}: `={name}` has no length in px in the {} column",
            SCALE_COLUMNS[column]
        ),
    }
}

/// One cell as the generated `ScaleCell`, and its value (`None` for `full`)
/// for the build's own checks.
fn scale_cell(
    metrics: &[MetricRow],
    name: &str,
    column: usize,
    cell: &serde_json::Value,
    doc: &str,
) -> (String, Option<f64>) {
    use serde_json::Value as V;
    let at = format!("{name} ({})", SCALE_COLUMNS[column]);
    let terminal = column == 4;
    let radius = name.starts_with("radius.");
    let px = |n: f64| {
        assert!(
            n.is_finite() && n >= 0.0,
            "schema: scale {at}: a length is a finite px count, at least 0"
        );
        n
    };
    match cell {
        V::String(text) if text.starts_with('@') => panic!(
            "schema: scale {at}: `{text}`: a cell reads its own column's source, never another column's"
        ),
        V::String(text) if text == "full" => {
            assert!(
                name == "radius.full" && !terminal,
                "schema: scale {at}: `full` is radius.full's, in a column that draws corners"
            );
            (
                "ScaleCell { value: ScaleValue::Full, source: ScaleSource::Full }".into(),
                None,
            )
        }
        V::String(text) if text.starts_with('=') => {
            assert!(
                !terminal,
                "schema: scale {at}: the terminal's cells are cells, not a metric"
            );
            let metric = &text[1..];
            assert!(
                !metric.is_empty() && metric.bytes().all(|b| b.is_ascii_lowercase() || b == b'-'),
                "schema: scale {at}: `{text}` is `=` and one metric's name, no arithmetic"
            );
            let n = scale_metric(metrics, &at, column, metric);
            (
                format!(
                    "ScaleCell {{ value: ScaleValue::Px({n:?}), source: ScaleSource::Metric({metric:?}) }}"
                ),
                Some(n),
            )
        }
        V::Number(n) if terminal && radius && n.as_f64() == Some(0.0) => (
            "ScaleCell { value: ScaleValue::Cells(0.0), source: ScaleSource::Terminal }".into(),
            Some(0.0),
        ),
        V::Object(o) if terminal => {
            assert!(
                o.len() == 1 && !radius,
                "schema: scale {at}: a terminal spacing is `{{\"cells\": n}}` alone; its radii are 0"
            );
            let n = px(o
                .get("cells")
                .and_then(V::as_f64)
                .unwrap_or_else(|| panic!("schema: scale {at}: `{{\"cells\": n}}`")));
            (
                format!(
                    "ScaleCell {{ value: ScaleValue::Cells({n:?}), source: ScaleSource::Terminal }}"
                ),
                Some(n),
            )
        }
        // A metric borrowed for a role it doesn't name, where the table permits
        // it (stage 13 D5): read as `=metric` is, with its reason in a line
        // and its entry under kernel/tables/scale-measured.md's Role stretches.
        V::Object(o) if o.contains_key("stretch") => {
            let (Some(V::String(text)), Some(V::String(why))) = (o.get("stretch"), o.get("why"))
            else {
                panic!("schema: scale {at}: a stretch is `{{\"stretch\": \"=metric\", \"why\": \"…\"}}`")
            };
            assert!(
                o.len() == 2 && !terminal,
                "schema: scale {at}: a stretch is its metric and its `why` alone, in a column that reads metrics"
            );
            let metric = text.strip_prefix('=').unwrap_or_else(|| {
                panic!("schema: scale {at}: a stretch names `=` and one metric, not `{text}`")
            });
            assert!(
                !metric.is_empty() && metric.bytes().all(|b| b.is_ascii_lowercase() || b == b'-'),
                "schema: scale {at}: `{text}` is `=` and one metric's name, no arithmetic"
            );
            assert!(
                !why.trim().is_empty() && !why.contains('\n'),
                "schema: scale {at}: a stretch's `why` says why in one line"
            );
            // (by lines, whatever the page's line ends)
            let doc = doc.replace("\r\n", "\n");
            let stretches = doc
                .split("\n## ")
                .find(|s| s.starts_with("Role stretches\n"))
                .unwrap_or_default();
            assert!(
                stretches.contains(&format!("\n### `{text}`")),
                "schema: scale {at}: the stretch `{text}` has no entry under kernel/tables/scale-measured.md's Role stretches"
            );
            let n = scale_metric(metrics, &at, column, metric);
            (
                format!(
                    "ScaleCell {{ value: ScaleValue::Px({n:?}), source: ScaleSource::Stretch {{ metric: {metric:?}, why: {why:?} }} }}"
                ),
                Some(n),
            )
        }
        V::Object(o) => {
            let n = px(o
                .get("px")
                .and_then(V::as_f64)
                .unwrap_or_else(|| panic!("schema: scale {at}: a value cell says its `px`")));
            let (variant, id) = match (o.get("measured"), o.get("guideline")) {
                (Some(V::String(id)), None) => ("Measured", id),
                (None, Some(V::String(id))) => ("Guideline", id),
                _ => panic!(
                    "schema: scale {at}: a value cell names one source, `measured` or `guideline`, by its id in kernel/tables/scale-measured.md"
                ),
            };
            assert!(
                o.len() == 2,
                "schema: scale {at}: a value cell is `px` and its source alone"
            );
            assert!(
                !id.is_empty()
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
                "schema: scale {at}: a source id is kebab-case: {id}"
            );
            // Its entry in kernel/tables/scale-measured.md, binding this step to this value exactly.
            let entry = doc
                .split("\n### ")
                .find(|e| e.starts_with(&format!("`{id}`")))
                .unwrap_or_else(|| {
                    panic!("schema: scale {at}: `{id}` has no entry in kernel/tables/scale-measured.md")
                });
            let binds = entry
                .lines()
                .find(|l| l.starts_with("Binds: "))
                .unwrap_or_default();
            assert!(
                binds.contains(&format!("`{name} = {n}`")),
                "schema: scale {at}: kernel/tables/scale-measured.md's `{id}` entry does not bind `{name} = {n}`"
            );
            (
                format!(
                    "ScaleCell {{ value: ScaleValue::Px({n:?}), source: ScaleSource::{variant}({id:?}) }}"
                ),
                Some(n),
            )
        }
        other => panic!(
            "schema: scale {at}: `{other}` is no cell (a `=metric`, a stretch, a measured or guideline value, `full`, or the terminal's cells): never a bare number"
        ),
    }
}

/// `scale` (LLP 1121 stage 11 B): the base names' lengths, each cell
/// resolved to its source here. Read by `style/scale.rs`.
fn write_scale(
    w: &mut String,
    manifest: &std::path::Path,
    scale: &[Vec<serde_json::Value>],
    metrics: &[MetricRow],
) {
    w.push_str(concat!(
        "/// A base-scale value in one column (LLP 1121 stage 11 B).\n",
        "#[derive(Debug, Clone, Copy, PartialEq)]\n",
        "pub enum ScaleValue {\n",
        "    /// Pixels (points).\n    Px(f64),\n",
        "    /// The terminal's cells, `n ch`.\n    Cells(f64),\n",
        "    /// radius.full: `style::scale::RADIUS_FULL`, clamped into a pill by every host.\n    Full,\n",
        "}\n",
        "/// Where a base-scale cell's value comes from.\n",
        "#[derive(Debug, Clone, Copy, PartialEq, Eq)]\n",
        "pub enum ScaleSource {\n",
        "    /// A metrics row in the same column, read when the kernel was built.\n    Metric(&'static str),\n",
        "    /// A metrics row read for a role it doesn't name, where the table permits the\n    /// stretch (stage 13 D5), and why.\n    Stretch {\n        /// The metrics row.\n        metric: &'static str,\n        /// Why, in a line.\n        why: &'static str,\n    },\n",
        "    /// A measurement, by its entry in kernel/tables/scale-measured.md.\n    Measured(&'static str),\n",
        "    /// A published guideline or the neutral look's own steps, by its entry there.\n    Guideline(&'static str),\n",
        "    /// radius.full's oversized length.\n    Full,\n",
        "    /// The terminal's cells.\n    Terminal,\n",
        "}\n",
        "/// One cell: its value and its source.\n",
        "#[derive(Debug, Clone, Copy, PartialEq)]\n",
        "pub struct ScaleCell {\n    /// The value.\n    pub value: ScaleValue,\n    /// Its source.\n    pub source: ScaleSource,\n}\n",
        "/// One base name and its cell in each column.\n",
        "#[derive(Debug, Clone, Copy, PartialEq)]\n",
        "pub struct ScaleRow {\n    /// The name an app writes.\n    pub name: &'static str,\n",
        "    /// iOS's.\n    pub ios: ScaleCell,\n    /// The Mac's.\n    pub macos: ScaleCell,\n",
        "    /// The neutral look's.\n    pub neutral: ScaleCell,\n    /// Android's Material look's.\n    pub material: ScaleCell,\n    /// The terminal's.\n    pub terminal: ScaleCell,\n}\n",
    ));
    let names: Vec<&str> = scale
        .iter()
        .map(|r| {
            r.first()
                .and_then(serde_json::Value::as_str)
                .expect("schema: a scale row opens with its name")
        })
        .collect();
    assert_eq!(
        names, SCALE_NAMES,
        "schema: the scale's rows are the nine base names, in order"
    );
    // Every measured or guideline cell's entry, read here; the build reruns
    // when the page changes (said here, not in build.rs, which the schema
    // digest hashes).
    let doc_path = manifest.join("../../../kernel/tables/scale-measured.md");
    println!("cargo:rerun-if-changed={}", doc_path.display());
    let doc = fs::read_to_string(&doc_path).expect("read kernel/tables/scale-measured.md");
    w.push_str("/// The base scale, in the schema's order.\npub const SCALE: &[ScaleRow] = &[\n");
    for (row, name) in scale.iter().zip(names) {
        assert_eq!(
            row.len(),
            6,
            "schema: scale {name}: its name and a cell for iOS, the Mac, the neutral look, Material and the terminal (the web reads the neutral one)"
        );
        let mut cells: Vec<(String, Option<f64>)> = Vec::new();
        for (column, cell) in row[1..].iter().enumerate() {
            cells.push(scale_cell(metrics, name, column, cell, &doc));
        }
        let code: Vec<String> = SCALE_COLUMNS
            .iter()
            .zip(&cells)
            .map(|(c, (code, _))| format!("{c}: {code}"))
            .collect();
        w.push_str(&format!(
            "    ScaleRow {{ name: {name:?}, {} }},\n",
            code.join(", ")
        ));
    }
    w.push_str("];\n");
}
