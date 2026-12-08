use exact_plan::RegionKind;
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Shape {
    If,
    Switch,
    MatchKeep,
    MatchSwap,
    Value,
    Index,
    Duplicate,
    Window,
    Reuse,
    Nested,
    Owned,
    Mount,
}
pub(super) fn regions(kind: RegionKind) -> &'static [Shape] {
    match kind {
        RegionKind::When => &[Shape::If, Shape::Switch, Shape::Mount],
        RegionKind::Match => &[Shape::MatchKeep, Shape::MatchSwap],
        RegionKind::Each | RegionKind::CollectionEach => &[
            Shape::Value,
            Shape::Index,
            Shape::Duplicate,
            Shape::Window,
            Shape::Reuse,
            Shape::Nested,
            Shape::Owned,
        ],
        RegionKind::WithContext => &[],
    }
}
pub(super) fn shapes() -> Vec<Shape> {
    [RegionKind::When, RegionKind::Match, RegionKind::Each]
        .into_iter()
        .flat_map(regions)
        .copied()
        .collect()
}
// Node kinds with distinct host protocols have named exclusions rather than a default arm.
fn node(kind: exact_kernel::NodeType) -> &'static str {
    use exact_kernel::NodeType::*;
    match kind {
        View | Text | List | Pressable => "generated: containers, bindings, windows, row actions",
        ScrollView => {
            "window protocol exercised by List; standalone scroll geometry has no row ownership"
        }
        Image | TextInput | Control | NativeView | Canvas | WebView | Video => {
            "host capability lifecycle outside retained-region refusal"
        }
        Head => "document metadata outside the region product",
        Svg | SvgGroup | SvgPath | SvgPolyline | SvgPolygon | SvgCircle | SvgLine | SvgRect
        | SvgEllipse | SvgViewport | SvgDefs | SvgLinearGradient | SvgRadialGradient | SvgStop
        | SvgUse | SvgSymbol | SvgClipPath | SvgText | SvgTSpan | SvgMarker | SvgMask
        | SvgPattern | SvgForeignObject | SvgFilter | SvgFe => {
            "SVG grammar and rendering outside retained-region refusal"
        }
    }
}
#[test]
fn helper_catalog_names_every_node_kind() {
    for kind in exact_kernel::NodeType::ALL {
        eprintln!("kind {kind:?}: {}", node(kind));
    }
    assert_eq!(shapes().len(), 12);
}
