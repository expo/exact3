enum GridSeam {
    Decode,
    Dynamic,
}

fn emit_grid_seam(w: &mut String, id: &str, seam: GridSeam) -> bool {
    if !matches!(
        id,
        "GridAutoFlow"
            | "GridTemplateColumns"
            | "GridTemplateRows"
            | "GridColumn"
            | "GridRow"
            | "JustifyItems"
    ) {
        return false;
    }
    if id == "GridAutoFlow" {
        let line = match seam {
            GridSeam::Decode => "crate::css::decode_grid_rows(&mut out, mask, r)?;",
            GridSeam::Dynamic => "StyleId::GridAutoFlow | StyleId::GridTemplateColumns | StyleId::GridTemplateRows | StyleId::GridColumn | StyleId::GridRow | StyleId::JustifyItems => crate::css::set_grid_dynamic(self, id, value)?,",
        };
        writeln!(w, "            {line}").unwrap();
    }
    true
}

fn emit_style_encoding(w: &mut String, schema: &Schema) {
    w.push_str(
        "    /// Encode value rows and the resulting declaration mask, taking patched values from `patch`.\n\
         pub fn encode_overlaid(&self, mask: StyleMask, written: StyleMask, patch: &StyleProps, w: &mut Writer) {\n\
             w.style_mask(mask);\n\
             w.style_mask(written);\n\
             for id in mask.iter() {\n\
                 let source = if patch.mask.has(id) { patch } else { self };\n\
                 match id {\n",
    );
    for row in &schema.styles {
        let id = pascal(&row.field);
        // Keep grid's optional wasm codec behind its existing linked seam.
        let encode = if matches!(
            id.as_str(),
            "GridAutoFlow"
                | "GridTemplateColumns"
                | "GridTemplateRows"
                | "GridColumn"
                | "GridRow"
                | "JustifyItems"
        ) {
            "crate::css::encode_grid_rows(source, StyleMask::of(id), w);".into()
        } else {
            parse_codec(&row.codec).encode_stmt(&format!("source.{}", at(row)))
        };
        writeln!(w, "                    StyleId::{id} => {{ {encode} }}").unwrap();
    }
    w.push_str("                }\n            }\n        }\n");
}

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
            path: "crate::css::svg::Paint",
            variant: "Paint",
            error: "BadPaint",
        },
        "dasharray" => Codec::CssValue {
            path: "crate::css::svg::DashArray",
            variant: "DashArray",
            error: "BadDashArray",
        },
        // @ref LLP 1055.000 D5 — CSS transforms on SVG elements, as CSS text.
        "transform" => Codec::CssValue {
            path: "crate::css::svg::TransformList",
            variant: "Transform",
            error: "BadTransform",
        },
        "transform-origin" => Codec::CssValue {
            path: "crate::css::svg::TransformOrigin",
            variant: "TransformOrigin",
            error: "BadTransformOrigin",
        },
        "paint-order" => Codec::CssValue {
            path: "crate::css::svg::PaintOrder",
            variant: "PaintOrder",
            error: "BadPaintOrder",
        },
        "marker" => Codec::CssValue {
            path: "crate::css::svg::MarkerRef",
            variant: "Marker",
            error: "BadMarker",
        },
        "filter" => Codec::CssValue {
            path: "crate::css::svg::filter::FilterList",
            variant: "Filter",
            error: "BadFilter",
        },
        // @ref LLP 1043.000 §3 D1 — one parse/css/default codec for both shapes.
        "clip-path" => Codec::CssValue {
            path: "crate::css::clip::ClipPath",
            variant: "ClipPath",
            error: "BadClipPath",
        },
        "aspect-ratio" => Codec::CssValue {
            path: "crate::css::ratio::AspectRatio",
            variant: "AspectRatio",
            error: "BadAspectRatio",
        },
        "shape-outside" => Codec::CssValue {
            path: "crate::css::shape_outside::ShapeOutside",
            variant: "ShapeOutside",
            error: "BadShapeOutside",
        },
        // @ref LLP 1066 D1
        "background-image" => Codec::CssValue {
            path: "crate::css::gradient::BackgroundImage",
            variant: "BackgroundImage",
            error: "BadBackgroundImage",
        },
        // @ref LLP 1077 D1–D4
        "symbol-palette" => Codec::CssValue {
            path: "crate::css::symbols::SymbolPalette",
            variant: "SymbolPalette",
            error: "BadSymbolPalette",
        },
        "rotate-axis" => Codec::CssValue {
            path: "crate::css::space::RotateAxis",
            variant: "RotateAxis",
            error: "BadRotateAxis",
        },
        "backdrop-filter" => Codec::CssValue {
            path: "crate::css::BackdropFilter",
            variant: "BackdropFilter",
            error: "BadBackdropFilter",
        },
        "box-shadow" => Codec::CssValue {
            path: "crate::css::BoxShadows",
            variant: "BoxShadow",
            error: "BadBoxShadow",
        },
        "font-variations" => Codec::CssValue {
            path: "crate::css::FontVariations",
            variant: "FontVariations",
            error: "BadFontVariations",
        },
        "font-features" => Codec::CssValue {
            path: "crate::css::FontFeatures",
            variant: "FontFeatures",
            error: "BadFontFeatures",
        },
        "text-shadow" => Codec::CssValue {
            path: "crate::css::TextShadow",
            variant: "TextShadow",
            error: "BadTextShadow",
        },
        "mask-image" => Codec::CssValue {
            path: "crate::css::gradient::BackgroundImage",
            variant: "MaskImage",
            error: "BadMaskImage",
        },
        "corner-shape" => Codec::CssValue {
            path: "crate::css::corner::CornerShape",
            variant: "CornerShape",
            error: "BadCornerShape",
        },
        // @ref LLP 1057.003 D1 — drag timelines, CSS scroll-timeline's shape.
        "drag-timeline" => Codec::CssValue {
            path: "crate::css::timeline::DragTimeline",
            variant: "DragTimeline",
            error: "BadDragTimeline",
        },
        "animation-timeline" => Codec::CssValue {
            path: "crate::css::timeline::AnimationTimeline",
            variant: "AnimationTimeline",
            error: "BadAnimationTimeline",
        },
        "animation-range" => Codec::CssValue {
            path: "crate::css::timeline::AnimationRange",
            variant: "AnimationRange",
            error: "BadAnimationRange",
        },
        // @ref LLP 1057.003 D5 — scroll and view timelines, CSS's own rows.
        "timeline-name" => Codec::CssValue {
            path: "crate::css::timeline::TimelineName",
            variant: "TimelineName",
            error: "BadTimelineName",
        },
        "view-timeline-inset" => Codec::CssValue {
            path: "crate::css::timeline::ViewTimelineInset",
            variant: "ViewTimelineInset",
            error: "BadViewTimelineInset",
        },
        "position-try-fallbacks" => Codec::CssValue {
            path: "crate::css::position_try::PositionTryFallbacks",
            variant: "PositionTryFallbacks",
            error: "BadPositionTryFallbacks",
        },
        "timeline-scope" => Codec::CssValue {
            path: "crate::css::timeline::TimelineScope",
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
    fn rust_type(&self) -> String {
        match self {
            Codec::Dimension => "Dimension".into(),
            Codec::LineHeight => "LineHeight".into(),
            Codec::F32 => "f32".into(),
            Codec::U8 => "u8".into(),
            Codec::U16 => "u16".into(),
            Codec::U32 => "u32".into(),
            Codec::I32 => "i32".into(),
            Codec::AutoI32 => "Option<i32>".into(),
            Codec::ColorValue => "ColorValue".into(),
            Codec::KeywordColor(_) => "Option<ColorValue>".into(),
            Codec::Vec2 => "Vec2".into(),
            Codec::Tracks => "GridTracks".into(),
            Codec::Placement => "GridPlacement".into(),
            Codec::Transitions => "Transitions".into(),
            Codec::Animations => "Animations".into(),
            Codec::CssValue { path, .. } => (*path).into(),
            Codec::Enum(name) => name.clone(),
        }
    }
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
    fn default_expr(&self, value: &serde_json::Value, field: &str) -> String {
        let num = |v: &serde_json::Value| -> f64 {
            v.as_f64()
                .unwrap_or_else(|| panic!("schema: style `{field}` default must be a number"))
        };
        // Refuse out-of-range defaults instead of silently saturating.
        let int = |v: &serde_json::Value, lo: f64, hi: f64| -> i64 {
            let n = num(v);
            assert!(
                n.fract() == 0.0 && n >= lo && n <= hi,
                "schema: style `{field}` default {n} is not an integer in range"
            );
            n as i64
        };
        match self {
            Codec::Dimension => match value {
                serde_json::Value::String(s) if s == "auto" => "Dimension::Auto".into(),
                serde_json::Value::Number(_) => format!("Dimension::Points({}f32)", num(value)),
                serde_json::Value::Null => {
                    panic!("schema: dimension style `{field}` needs a default")
                }
                _ => panic!("schema: bad dimension default on `{field}`"),
            },
            Codec::LineHeight => {
                assert_eq!(value.as_str(), Some("normal"));
                "LineHeight::Normal".into()
            }
            Codec::F32 => format!("{}f32", num(value)),
            Codec::U8 => format!("{}u8", int(value, 0.0, u8::MAX as f64)),
            Codec::U16 => format!("{}u16", int(value, 0.0, u16::MAX as f64)),
            Codec::U32 => format!("{}u32", int(value, 0.0, u32::MAX as f64)),
            Codec::I32 => format!("{}i32", int(value, i32::MIN as f64, i32::MAX as f64)),
            Codec::AutoI32 => {
                assert_eq!(value.as_str(), Some("auto"));
                "None".into()
            }
            Codec::ColorValue => format!(
                "ColorValue::Fixed(Color({}u32))",
                int(value, 0.0, u32::MAX as f64)
            ),
            // The keyword itself, or a colour (`background-color` is
            // transparent initially and still takes `currentcolor`).
            Codec::KeywordColor(keyword) if value.is_number() => format!(
                "Some(ColorValue::Fixed(Color({}u32)))",
                int(value, 0.0, u32::MAX as f64)
            ),
            Codec::KeywordColor(keyword) => {
                assert_eq!(value.as_str(), Some(*keyword));
                "None".into()
            }
            Codec::Vec2 => {
                let arr = value
                    .as_array()
                    .unwrap_or_else(|| panic!("schema: vec2 default on `{field}` must be [x, y]"));
                format!("Vec2 {{ x: {}f32, y: {}f32 }}", num(&arr[0]), num(&arr[1]))
            }
            Codec::Tracks => {
                assert!(
                    value.is_null(),
                    "schema: `{field}` (tracks) cannot declare a default"
                );
                "GridTracks::default()".into()
            }
            // Paint's initial value differs by row: `fill` the text's colour
            // (LLP 1115.000 D3.8), `stroke` none, a gradient stop black.
            Codec::CssValue {
                variant: "Paint", ..
            } => match value.as_str() {
                Some("currentcolor") => "crate::css::svg::Paint::CurrentColor".into(),
                Some("black") => "crate::css::svg::Paint::BLACK".into(),
                Some("none") => "crate::css::svg::Paint::None".into(),
                Some("white") => "crate::css::svg::Paint::WHITE".into(),
                _ => panic!(
                    "schema: paint default on `{field}` must be currentcolor, black, white or none"
                ),
            },
            Codec::CssValue { path, .. } => format!("{path}::default()"),
            Codec::Transitions => {
                assert!(
                    value.is_null(),
                    "schema: `{field}` (transitions) cannot declare a default"
                );
                "Transitions::default()".into()
            }
            Codec::Animations => {
                assert!(
                    value.is_null(),
                    "schema: `{field}` (animations) cannot declare a default"
                );
                "Animations::default()".into()
            }
            Codec::Placement => {
                assert!(
                    value.is_null(),
                    "schema: `{field}` (placement) cannot declare a default"
                );
                "GridPlacement::default()".into()
            }
            Codec::Enum(name) => match value {
                serde_json::Value::Null => format!("{name}::default()"),
                serde_json::Value::String(s) => format!("{name}::{}", pascal(s)),
                _ => panic!("schema: enum default on `{field}` must be a string"),
            },
        }
    }
    fn decode_expr(&self, style_id: &str, _admits_auto: bool) -> String {
        match self {
            // Row-specific admission is checked once by StyleProps::validate_domain.
            Codec::Dimension => format!("r.dimension(StyleId::{style_id}, true)?"),
            Codec::LineHeight => "r.line_height()?".into(),
            Codec::F32 => "r.f32()?".into(),
            Codec::U8 => "r.u8()?".into(),
            Codec::U16 => "r.u16()?".into(),
            Codec::U32 => "r.u32()?".into(),
            Codec::I32 => "r.i32()?".into(),
            Codec::AutoI32 => "r.auto_i32()?".into(),
            Codec::ColorValue => "r.color_value()?".into(),
            Codec::KeywordColor(_) => "r.optional_color()?".into(),
            Codec::Vec2 => "r.vec2()?".into(),
            Codec::Tracks => "r.tracks_for_style()?".into(),
            Codec::Placement => "r.placement_for_style()?".into(),
            Codec::Transitions => "r.transitions()?".into(),
            Codec::Animations => "r.animations()?".into(),
            Codec::CssValue { path, error, .. } => format!("{path}::parse(r.string()?).ok_or(crate::css::error::DecodeError::{error})?"),
            Codec::Enum(name) => format!(
                "{{ let v = r.u8()?; {name}::from_wire(v).ok_or(DecodeError::UnknownEnumValue {{ style: StyleId::{style_id}, value: v }})? }}"
            ),
        }
    }
    fn encode_stmt(&self, access: &str) -> String {
        match self {
            Codec::Dimension => format!("w.dimension({access}.clone());"),
            Codec::LineHeight => format!("w.line_height({access});"),
            Codec::F32 => format!("w.f32({access});"),
            Codec::U8 => format!("w.u8({access});"),
            Codec::U16 => format!("w.u16({access});"),
            Codec::U32 => format!("w.u32({access});"),
            Codec::I32 => format!("w.i32({access});"),
            Codec::AutoI32 => format!("w.auto_i32({access});"),
            Codec::ColorValue => format!("w.color_value({access});"),
            Codec::KeywordColor(_) => format!("w.optional_color({access});"),
            Codec::Vec2 => format!("w.vec2({access});"),
            Codec::Tracks => format!("w.tracks(&{access});"),
            Codec::Placement => format!("w.placement(&{access});"),
            Codec::Transitions => format!("w.transitions(&{access});"),
            Codec::Animations => format!("w.animations(&{access});"),
            // @ref LLP 1095 D1 — a colour-carrying value keeps its references.
            Codec::CssValue {
                variant:
                    "Paint" | "Filter" | "BackgroundImage" | "MaskImage" | "BoxShadow" | "TextShadow"
                    | "SymbolPalette",
                ..
            } => format!("w.string(&{access}.wire());"),
            Codec::CssValue { .. } => format!("w.string(&{access}.css());"),
            Codec::Enum(_) => format!("w.u8({access} as u8);"),
        }
    }
    /// Whether the field type is `Copy` (so encode can pass by value).
    fn is_copy(&self) -> bool {
        !matches!(
            self,
            Codec::Dimension
                | Codec::Tracks
                | Codec::Placement
                | Codec::Transitions
                | Codec::Animations
                | Codec::CssValue { .. }
        )
    }
}

/// A keyword row's vocabulary as bits (`schema.json` `keywords`), emitted into
/// its enum's `impl`: the first value alone is the empty set, a `none` alone is
/// every `no-` value (CSS `font-variant-ligatures`), or every value where the
/// vocabulary has no `no-` one (`-exact-safe-area`), and each other value is
/// one bit in vocabulary order; repeats, a value with its `no-` form, unknown
/// words and the empty list are `None`.

/// A colour row's initial value naming a role (`"CanvasText"`, LLP 1095
/// stage 2): the platform's own colour where a host has it, so an unstyled
/// node follows the system's appearance and contrast.
/// A row's initial value as Rust. @ref LLP 1095 stage 2 — a colour default
/// may name a role.
fn default_of(
    codec: &Codec,
    default: &serde_json::Value,
    field: &str,
    colors: &[[String; 8]],
) -> String {
    match (codec, default.as_str()) {
        (Codec::ColorValue, Some(name)) => role_default(colors, name, field),
        (Codec::KeywordColor(keyword), Some(name)) if name != *keyword => {
            format!("Some({})", role_default(colors, name, field))
        }
        _ => codec.default_expr(default, field),
    }
}

pub fn role_default(colors: &[[String; 8]], name: &str, field: &str) -> String {
    let id = colors
        .iter()
        .position(|c| c[0] == name)
        .unwrap_or_else(|| panic!("schema: style `{field}` default `{name}` is no role"));
    format!("ColorValue::Role({id}u8)")
}
