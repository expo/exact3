use crate::NodeType;

impl NodeType {
    /// Whether `SetChildren` may target this type. A `Text` holds only inline
    /// runs (its `Text` children), which are measured with it, never laid out.
    /// A `Canvas` holds children laid out in its box — the web's
    /// `layoutsubtree` — that never size it (LLP 1014 D1). A `Control` holds
    /// a `select`'s options, which a closed select never lays out (LLP
    /// 1069.001 D2), or a native button's title and image, its face (LLP
    /// 1069.011 D5).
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

    /// Whether a `Text` may hold the node: a run, or an image in its text
    /// (LLP 1011.002).
    pub fn in_text(self) -> bool {
        matches!(self, NodeType::Text | NodeType::Image)
    }

    /// Whether the node is measured by the text measurer.
    pub fn is_text_leaf(self) -> bool {
        matches!(self, NodeType::Text | NodeType::TextInput)
    }

    /// Whether the node's size comes from a measure — text, a replaced
    /// element sized from its natural or default object size (a canvas's
    /// children then laid out in the measured box, Taffy patch 16), or a
    /// form control whose size the platform decides (LLP 1069.001 D3), or a
    /// native module reporting preferred content size (LLP 1024 D4).
    pub fn is_measured_leaf(self) -> bool {
        self.is_text_leaf()
            || self.is_replaced()
            || matches!(self, NodeType::Control | NodeType::NativeView)
    }

    /// An image, video, `svg`, canvas or iframe: a replaced element, sized
    /// from what it shows, never from children. An `svg`'s children are its
    /// content, never laid out (LLP 1055 D3); a canvas's are laid out in its
    /// box and never size it (LLP 1014 D1).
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

    /// The size a replaced element has before (or without) a host-reported
    /// one, and whether it is natural. CSS Images 3 §5's default object
    /// size is 300×150, with no natural ratio, for an iframe, a video before
    /// its metadata and an `svg` without a view box. A canvas's natural size
    /// is its bitmap's, whose `width`/`height` attributes default to 300×150
    /// (HTML §4.12.5), so it has the natural ratio 2:1. A broken image has
    /// neither and is 0×0.
    pub fn default_object_size(self) -> Option<((f32, f32), bool)> {
        match self {
            NodeType::Canvas => Some(((300.0, 150.0), true)),
            NodeType::Video | NodeType::Svg | NodeType::WebView => Some(((300.0, 150.0), false)),
            _ => None,
        }
    }

    /// Whether this node's children are laid out as boxes: not a paragraph's
    /// inline runs, not an `svg`'s content (LLP 1055 D3), and not a
    /// `select`'s options (LLP 1069.001 D2) or a native button's face (LLP
    /// 1069.011 D5).
    pub fn lays_out_children(self) -> bool {
        !matches!(self, NodeType::Text | NodeType::Svg | NodeType::Control)
            && !self.is_svg_element()
    }

    /// Whether the node is a scroll container by default (overflow on its
    /// block axis is `scroll` unless the producer says otherwise).
    pub fn scrolls_by_default(self) -> bool {
        matches!(self, NodeType::ScrollView | NodeType::List)
    }

    /// Whether the node describes the document rather than drawing in it
    /// (`head`, LLP 1048.003 D1): it takes no space, whatever its rows say,
    /// and holds no children.
    pub fn is_metadata(self) -> bool {
        matches!(self, NodeType::Head)
    }

    /// An element inside an `svg`: `g` or a shape (LLP 1055 D3). Never laid
    /// out as a box.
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

    /// Whether the element renders where it stands: definitions (`defs`,
    /// gradients, `stop`, `symbol`) render only through a reference, and a
    /// `foreignObject` only on the web (LLP 1055.000 D13): a native host's
    /// scene has none.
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

    /// An SVG element that holds SVG elements: `svg` (root or nested) and `g`.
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

impl crate::PropId {
    /// Grammar descriptor `(is_list, keywords)` for SVG attribute-only lengths
    /// covered by LLP 1055.000 D4 and D11; `None` for every other property.
    pub fn svg_attribute_length_spec(self) -> Option<(bool, &'static [&'static str])> {
        use crate::PropId;
        let list = match self {
            PropId::TextX | PropId::TextY | PropId::TextDx | PropId::TextDy => true,
            PropId::X1
            | PropId::Y1
            | PropId::X2
            | PropId::Y2
            | PropId::Fx
            | PropId::Fy
            | PropId::Fr
            | PropId::MarkerWidth
            | PropId::MarkerHeight
            | PropId::RefX
            | PropId::RefY => false,
            _ => return None,
        };
        let keywords: &[_] = match self {
            PropId::RefX => &["left", "center", "right"],
            PropId::RefY => &["top", "center", "bottom"],
            _ => &[],
        };
        Some((list, keywords))
    }
}
