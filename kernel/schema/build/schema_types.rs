// Shared schema deserialization and codec descriptors used by both
// `kernel/schema/build.rs` and `kernel/build.rs` (single table authority, P15).

#[allow(dead_code)]
#[derive(Deserialize)]
struct Schema {
    #[serde(rename = "schemaVersion")]
    schema_version: u32,
    #[serde(rename = "nodeTypes")]
    node_types: Vec<NodeTypeRow>,
    #[serde(rename = "ariaRoles")]
    aria_roles: Vec<String>,
    props: Vec<PropRow>,
    enums: std::collections::BTreeMap<String, EnumDef>,
    styles: Vec<StyleRow>,
    opcodes: Vec<OpcodeRow>,
    symbols: Vec<[String; 3]>,
    #[serde(rename = "symbolAliases")]
    symbol_aliases: Vec<[String; 2]>,
    #[serde(rename = "symbolGlyphs")]
    symbol_glyphs: Vec<(String, String, String, bool)>,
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
    controls: Vec<[String; 9]>,
    roles: Vec<RoleRow>,
}

#[allow(dead_code)]
#[derive(Deserialize)]
struct NodeTypeRow {
    id: u8,
    name: String,
}

#[allow(dead_code)]
#[derive(Deserialize)]
struct PropRow {
    #[serde(default)]
    image_hint: Option<(Vec<String>, String)>,
    id: u16,
    name: String,
    kind: String,
    #[serde(default)]
    measure: bool,
    #[serde(default)]
    styleable: bool,
}

#[allow(dead_code)]
#[derive(Deserialize)]
struct EnumDef {
    values: Vec<String>,
    default: String,
    #[serde(default)]
    refused: Vec<String>,
}

/// One entry of a style row's `hosts` (LLP 1159.000 D2).
#[allow(dead_code)]
#[derive(Deserialize)]
struct StyleHostRow {
    host: String,
    #[serde(default)]
    on: Option<String>,
    fidelity: String,
    why: String,
}

#[allow(dead_code)]
#[derive(Deserialize)]
struct StyleRow {
    bit: u32,
    field: String,
    codec: String,
    #[serde(rename = "admitsAuto", default)]
    admits_auto: bool,
    /// A dimension row CSS gives no percentage (`column-width`).
    #[serde(rename = "refusesPercent", default)]
    refuses_percent: bool,
    #[serde(default)]
    layout: bool,
    #[serde(default)]
    text: bool,
    /// The row follows CSS inheritance (LLP 1035.000 D1).
    #[serde(default)]
    inherited: bool,
    #[serde(default)]
    default: serde_json::Value,
    /// A `u8` row authored as CSS keywords: the named vocabulary's first value
    /// is the empty set (0), a `none` is every `no-` value, and each other
    /// value is one bit in vocabulary order (`KEYWORD_BITS`).
    #[serde(default)]
    keywords: Option<String>,
    /// An `animations` row whose every animation must end (LLP 1063).
    #[serde(default)]
    ends: bool,
    /// Few nodes set it: kept apart, behind `build/rare.rs`'s pointer.
    #[serde(default)]
    rare: bool,
    #[serde(default)]
    cold: bool,
    /// Kept outside the ordinary rows so a per-node value does not duplicate them.
    #[serde(default)]
    separate: bool,
    /// A parser family linked when a plan binds this row (LLP 1047 D2).
    #[serde(default)]
    capability: Option<String>,
    /// What a native host does with the row other than draw it (LLP 1159.000 D2).
    #[serde(default)]
    hosts: Vec<StyleHostRow>,
}

#[allow(dead_code)]
#[derive(Deserialize)]
struct OpcodeRow {
    id: u16,
    name: String,
}

#[allow(dead_code)]
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RoleRow {
    role: String,
    member_roles: Vec<String>,
    member_tags: Vec<String>,
    scope: String,
    axis: String,
    orientation: bool,
    wraps: bool,
    press: bool,
    ends: bool,
    tab_entry: Option<String>,
}

/// A `textStyles` row: name, WebKit alias, UIFont's and NSFont's text
/// style, the weight in each metric column, the size at each of
/// `textStyleBodies`, and the leading in each column (`None`: `normal`).
type TextStyleRow = (
    String,
    String,
    String,
    String,
    [u16; 4],
    Vec<f32>,
    [Option<f32>; 4],
);

/// A `metrics` cell: a number (px on a length row), or the CSS text of the
/// row it is written on.
#[allow(dead_code)]
#[derive(Deserialize)]
#[serde(untagged)]
enum MetricCell {
    Number(f64),
    Text(String),
}

/// A `metrics` row: the name, the kind, then iOS's, the Mac's, the web's and
/// the neutral look's value, and Android's Material look's where it is not
/// the web's; or the name, the kind and the neutral look's value alone.
type MetricRow = Vec<MetricCell>;

/// Convert CSS words, `snake_case`/`kebab-case`/`camelCase` to `PascalCase`.
fn pascal(s: &str) -> String {
    let mut out = String::new();
    let mut upper = true;
    for ch in s.chars() {
        if ch == '_' || ch == '-' || ch.is_ascii_whitespace() {
            upper = true;
        } else if upper {
            out.push(ch.to_ascii_uppercase());
            upper = false;
        } else {
            out.push(ch);
        }
    }
    out
}

#[allow(dead_code)]
enum Codec {
    Dimension,
    LineHeight,
    F32,
    U8,
    U16,
    U32,
    I32,
    AutoI32,
    ColorValue,
    KeywordColor(&'static str),
    Vec2,
    Tracks,
    Placement,
    Transitions,
    Animations,
    CssValue {
        path: &'static str,
        variant: &'static str,
        error: &'static str,
    },
    Enum(String),
}

fn parse_codec(s: &str) -> Codec {
    match s {
        "dimension" => Codec::Dimension,
        "line-height" => Codec::LineHeight,
        "f32" => Codec::F32,
        "u8" => Codec::U8,
        "u16" => Codec::U16,
        "u32" => Codec::U32,
        "i32" => Codec::I32,
        "auto-i32" => Codec::AutoI32,
        "color" => Codec::ColorValue,
        "auto-color" => Codec::KeywordColor("auto"),
        "current-color" => Codec::KeywordColor("currentcolor"),
        "vec2" => Codec::Vec2,
        "tracks" => Codec::Tracks,
        "placement" => Codec::Placement,
        "transitions" => Codec::Transitions,
        "animations" => Codec::Animations,
        // @ref LLP 1055 D2 — SVG paint and dash lists travel as their CSS text.
        "paint" => Codec::CssValue {
            path: "crate::svg::Paint",
            variant: "Paint",
            error: "BadPaint",
        },
        "dasharray" => Codec::CssValue {
            path: "crate::svg::DashArray",
            variant: "DashArray",
            error: "BadDashArray",
        },
        // @ref LLP 1055.000 D5 — CSS transforms on SVG elements, as CSS text.
        "transform" => Codec::CssValue {
            path: "crate::svg::TransformList",
            variant: "Transform",
            error: "BadTransform",
        },
        "transform-origin" => Codec::CssValue {
            path: "crate::svg::TransformOrigin",
            variant: "TransformOrigin",
            error: "BadTransformOrigin",
        },
        "paint-order" => Codec::CssValue {
            path: "crate::svg::PaintOrder",
            variant: "PaintOrder",
            error: "BadPaintOrder",
        },
        "marker" => Codec::CssValue {
            path: "crate::svg::MarkerRef",
            variant: "Marker",
            error: "BadMarker",
        },
        "filter" => Codec::CssValue {
            path: "crate::svg::filter::FilterList",
            variant: "Filter",
            error: "BadFilter",
        },
        // @ref LLP 1043.000 §3 D1 — one parse/css/default codec for both shapes.
        "clip-path" => Codec::CssValue {
            path: "crate::clip::ClipPath",
            variant: "ClipPath",
            error: "BadClipPath",
        },
        "aspect-ratio" => Codec::CssValue {
            path: "crate::ratio::AspectRatio",
            variant: "AspectRatio",
            error: "BadAspectRatio",
        },
        "shape-outside" => Codec::CssValue {
            path: "exact_textflow::ShapeOutside",
            variant: "ShapeOutside",
            error: "BadShapeOutside",
        },
        // @ref LLP 1066 D1
        "background-image" => Codec::CssValue {
            path: "crate::gradient::BackgroundImage",
            variant: "BackgroundImage",
            error: "BadBackgroundImage",
        },
        // @ref LLP 1077 D1–D4
        "symbol-palette" => Codec::CssValue {
            path: "crate::style::symbols::SymbolPalette",
            variant: "SymbolPalette",
            error: "BadSymbolPalette",
        },
        "rotate-axis" => Codec::CssValue {
            path: "crate::style::space::RotateAxis",
            variant: "RotateAxis",
            error: "BadRotateAxis",
        },
        "backdrop-filter" => Codec::CssValue {
            path: "crate::style::BackdropFilter",
            variant: "BackdropFilter",
            error: "BadBackdropFilter",
        },
        "box-shadow" => Codec::CssValue {
            path: "crate::style::BoxShadows",
            variant: "BoxShadow",
            error: "BadBoxShadow",
        },
        "font-variations" => Codec::CssValue {
            path: "crate::style::FontVariations",
            variant: "FontVariations",
            error: "BadFontVariations",
        },
        "font-features" => Codec::CssValue {
            path: "crate::style::FontFeatures",
            variant: "FontFeatures",
            error: "BadFontFeatures",
        },
        "text-shadow" => Codec::CssValue {
            path: "crate::style::TextShadow",
            variant: "TextShadow",
            error: "BadTextShadow",
        },
        "mask-image" => Codec::CssValue {
            path: "crate::gradient::BackgroundImage",
            variant: "MaskImage",
            error: "BadMaskImage",
        },
        "corner-shape" => Codec::CssValue {
            path: "crate::corner::CornerShape",
            variant: "CornerShape",
            error: "BadCornerShape",
        },
        // @ref LLP 1057.003 D1 — drag timelines, CSS scroll-timeline's shape.
        "drag-timeline" => Codec::CssValue {
            path: "crate::timeline::DragTimeline",
            variant: "DragTimeline",
            error: "BadDragTimeline",
        },
        "animation-timeline" => Codec::CssValue {
            path: "crate::timeline::AnimationTimeline",
            variant: "AnimationTimeline",
            error: "BadAnimationTimeline",
        },
        "animation-range" => Codec::CssValue {
            path: "crate::timeline::AnimationRange",
            variant: "AnimationRange",
            error: "BadAnimationRange",
        },
        // @ref LLP 1057.003 D5 — scroll and view timelines, CSS's own rows.
        "timeline-name" => Codec::CssValue {
            path: "crate::timeline::TimelineName",
            variant: "TimelineName",
            error: "BadTimelineName",
        },
        "view-timeline-inset" => Codec::CssValue {
            path: "crate::timeline::ViewTimelineInset",
            variant: "ViewTimelineInset",
            error: "BadViewTimelineInset",
        },
        "position-try-fallbacks" => Codec::CssValue {
            path: "crate::position_try::PositionTryFallbacks",
            variant: "PositionTryFallbacks",
            error: "BadPositionTryFallbacks",
        },
        "timeline-scope" => Codec::CssValue {
            path: "crate::timeline::TimelineScope",
            variant: "TimelineScope",
            error: "BadTimelineScope",
        },
        other => match other.strip_prefix("enum:") {
            Some(name) => Codec::Enum(name.to_string()),
            None => panic!("schema: unknown codec `{other}`"),
        },
    }
}

impl Codec {
    #[allow(dead_code)]
    fn variant(&self) -> &'static str {
        match self {
            Codec::Dimension => "Dimension",
            Codec::LineHeight => "LineHeight",
            Codec::F32 => "F32",
            Codec::U8 => "U8",
            Codec::U16 => "U16",
            Codec::U32 => "U32",
            Codec::I32 => "I32",
            Codec::AutoI32 => "AutoI32",
            Codec::ColorValue => "ColorValue",
            Codec::KeywordColor(_) => "KeywordColor",
            Codec::Vec2 => "Vec2",
            Codec::Tracks => "Tracks",
            Codec::Placement => "Placement",
            Codec::Transitions => "Transitions",
            Codec::Animations => "Animations",
            Codec::CssValue { variant, .. } => variant,
            Codec::Enum(_) => "Enum",
        }
    }
}
