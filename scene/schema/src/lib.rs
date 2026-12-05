//! Pure scene node, property, opcode, and control role schema (LLP 1210.000 D1).
//! Generated from the single schema table with zero runtime dependencies.
#![forbid(unsafe_code)]
#![allow(missing_docs, clippy::all)]
#![cfg_attr(not(feature = "std"), no_std)]
extern crate alloc;
pub mod controls;
#[cfg(feature = "dom")]
pub mod dom;
pub mod header_bars;
include!(concat!(env!("OUT_DIR"), "/scene_schema.rs"));

impl NodeType {
    /// Whether `SetChildren` may target this type.
    pub fn can_hold_children(self) -> bool {
        matches!(
            self,
            NodeType::View
                | NodeType::ScrollView
                | NodeType::List
                | NodeType::Pressable
                | NodeType::Text
                | NodeType::Control
                | NodeType::Canvas
                | NodeType::Svg
                | NodeType::SvgGroup
                | NodeType::SvgViewport
                | NodeType::SvgDefs
                | NodeType::SvgSymbol
                | NodeType::SvgLinearGradient
                | NodeType::SvgRadialGradient
                | NodeType::SvgClipPath
                | NodeType::SvgText
                | NodeType::SvgTSpan
                | NodeType::SvgMarker
                | NodeType::SvgMask
                | NodeType::SvgPattern
                | NodeType::SvgForeignObject
                | NodeType::SvgFilter
                | NodeType::SvgFe
        )
    }

    /// Whether a `Text` may hold the node.
    pub fn in_text(self) -> bool {
        matches!(self, NodeType::Text | NodeType::Image)
    }

    /// Whether the node is measured by the text measurer.
    pub fn is_text_leaf(self) -> bool {
        matches!(self, NodeType::Text | NodeType::TextInput)
    }

    /// Whether the node's size comes from a measure.
    pub fn is_measured_leaf(self) -> bool {
        self.is_text_leaf()
            || self.is_replaced()
            || matches!(self, NodeType::Control | NodeType::NativeView)
    }

    /// Whether the node is a replaced element.
    pub fn is_replaced(self) -> bool {
        matches!(
            self,
            NodeType::Image
                | NodeType::Video
                | NodeType::Svg
                | NodeType::Canvas
                | NodeType::WebView
        )
    }

    /// Default object size and whether it is natural.
    pub fn default_object_size(self) -> Option<((f32, f32), bool)> {
        match self {
            NodeType::Canvas => Some(((300.0, 150.0), true)),
            NodeType::Video | NodeType::Svg | NodeType::WebView => Some(((300.0, 150.0), false)),
            _ => None,
        }
    }

    /// Whether this node's children are laid out as boxes.
    pub fn lays_out_children(self) -> bool {
        !matches!(self, NodeType::Text | NodeType::Svg | NodeType::Control)
            && !self.is_svg_element()
    }

    /// Whether the node is a scroll container by default.
    pub fn scrolls_by_default(self) -> bool {
        matches!(self, NodeType::ScrollView | NodeType::List)
    }

    /// Whether the node describes document metadata (`head`).
    pub fn is_metadata(self) -> bool {
        matches!(self, NodeType::Head)
    }

    /// An element inside an `svg`: `g` or a shape, never laid out as a box.
    pub fn is_svg_element(self) -> bool {
        matches!(
            self,
            NodeType::SvgGroup
                | NodeType::SvgPath
                | NodeType::SvgPolyline
                | NodeType::SvgPolygon
                | NodeType::SvgCircle
                | NodeType::SvgLine
                | NodeType::SvgRect
                | NodeType::SvgEllipse
                | NodeType::SvgViewport
                | NodeType::SvgDefs
                | NodeType::SvgLinearGradient
                | NodeType::SvgRadialGradient
                | NodeType::SvgStop
                | NodeType::SvgUse
                | NodeType::SvgSymbol
                | NodeType::SvgClipPath
                | NodeType::SvgText
                | NodeType::SvgTSpan
                | NodeType::SvgMarker
                | NodeType::SvgMask
                | NodeType::SvgPattern
                | NodeType::SvgForeignObject
                | NodeType::SvgFilter
                | NodeType::SvgFe
        )
    }

    /// A shape that draws a path.
    pub fn is_svg_shape(self) -> bool {
        matches!(
            self,
            NodeType::SvgPath
                | NodeType::SvgPolyline
                | NodeType::SvgPolygon
                | NodeType::SvgCircle
                | NodeType::SvgLine
                | NodeType::SvgRect
                | NodeType::SvgEllipse
        )
    }

    /// Whether the element renders where it stands.
    pub fn renders(self) -> bool {
        !matches!(
            self,
            NodeType::SvgDefs
                | NodeType::SvgLinearGradient
                | NodeType::SvgRadialGradient
                | NodeType::SvgStop
                | NodeType::SvgSymbol
                | NodeType::SvgClipPath
                | NodeType::SvgTSpan
                | NodeType::SvgMarker
                | NodeType::SvgMask
                | NodeType::SvgPattern
                | NodeType::SvgForeignObject
                | NodeType::SvgFilter
                | NodeType::SvgFe
        )
    }

    /// An SVG element that holds SVG elements.
    pub fn is_svg_container(self) -> bool {
        matches!(
            self,
            NodeType::Svg
                | NodeType::SvgGroup
                | NodeType::SvgViewport
                | NodeType::SvgDefs
                | NodeType::SvgSymbol
                | NodeType::SvgLinearGradient
                | NodeType::SvgRadialGradient
                | NodeType::SvgClipPath
                | NodeType::SvgText
                | NodeType::SvgTSpan
                | NodeType::SvgMarker
                | NodeType::SvgMask
                | NodeType::SvgPattern
                | NodeType::SvgFilter
                | NodeType::SvgFe
        )
    }

    /// The SVG element name.
    pub fn svg_tag(self) -> Option<&'static str> {
        Some(match self {
            NodeType::Svg => "svg",
            NodeType::SvgGroup => "g",
            NodeType::SvgPath => "path",
            NodeType::SvgPolyline => "polyline",
            NodeType::SvgPolygon => "polygon",
            NodeType::SvgCircle => "circle",
            NodeType::SvgLine => "line",
            NodeType::SvgRect => "rect",
            NodeType::SvgEllipse => "ellipse",
            NodeType::SvgViewport => "svg",
            NodeType::SvgDefs => "defs",
            NodeType::SvgLinearGradient => "linearGradient",
            NodeType::SvgRadialGradient => "radialGradient",
            NodeType::SvgStop => "stop",
            NodeType::SvgUse => "use",
            NodeType::SvgSymbol => "symbol",
            NodeType::SvgClipPath => "clipPath",
            NodeType::SvgText => "text",
            NodeType::SvgTSpan => "tspan",
            NodeType::SvgMarker => "marker",
            NodeType::SvgMask => "mask",
            NodeType::SvgPattern => "pattern",
            NodeType::SvgForeignObject => "foreignObject",
            NodeType::SvgFilter => "filter",
            NodeType::SvgFe => "fe",
            _ => return None,
        })
    }
}

/// Whether `prop` is an SVG attribute-only length (LLP 1055.000 D4, D11).
pub const fn is_svg_attribute_length(prop: PropId) -> bool {
    matches!(
        prop,
        PropId::TextX
            | PropId::TextY
            | PropId::TextDx
            | PropId::TextDy
            | PropId::X1
            | PropId::Y1
            | PropId::X2
            | PropId::Y2
            | PropId::Fx
            | PropId::Fy
            | PropId::Fr
            | PropId::MarkerWidth
            | PropId::MarkerHeight
            | PropId::RefX
            | PropId::RefY
    )
}
