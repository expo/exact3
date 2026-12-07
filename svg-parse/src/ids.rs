//! Schema-generated wire IDs (`NodeType`, `PropId`, `StyleId`) and colour role
//! names from `kernel/tables/schema.json` (P15).

include!(concat!(env!("OUT_DIR"), "/generated.rs"));

impl NodeType {
    /// An element inside an `svg`: `g` or a shape (LLP 1055 D3).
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

    /// The SVG element tag name, if this is an SVG node type.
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
