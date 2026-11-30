//! The static position of a grid's and a flex container's absolutely
//! positioned child under every alignment the style admits, captured from
//! the pinned browser (CSS Position 3 §4, CSS Grid 2 §10.2, CSS Flexbox 1
//! §4.1): each position with its `safe` form on a grid's inline axis, the
//! positions of `align-self` on its block axis, and a flex container's
//! packing and cross alignment, where the container is the containing block
//! and where a block of either direction around it is, with a box narrower
//! and wider than the space it is aligned in. A second family holds a
//! positioned box that ends an inline run or a `display: contents` element,
//! with and without inline content after it.
use super::inline::{browser_matches_capture, compare, span};
use crate::{
    document::{Element, Node},
    property::{Border, Extent, Justify, JustifySelf, Length, Place, Property as P, Size},
};
use exact_layout::{
    AlignSelf, Direction, Display, FlexDirection, JustifyContent, Position, WhiteSpace,
};

const ALIGNMENTS: &str = "static-position-alignments";
const ENDS: &str = "positioned-box-ending-a-run";
const WRAPPERS: &str = "positioned-contents-wrapper";

fn other(direction: Direction) -> Direction {
    match direction {
        Direction::Ltr => Direction::Rtl,
        Direction::Rtl => Direction::Ltr,
    }
}

/// A padded, bordered container that stands off both sides of a padded
/// relative block of the direction `outer`, holding one in-flow item and
/// the positioned child.
fn document(outer: Direction, container: Node, position: Position, child: Node) -> Node {
    let container = Node {
        children: vec![
            Node::default()
                .with(P::Width(Size::Px(20)))
                .with(P::Height(Size::Px(10))),
            child.with(P::Position(Position::Absolute)),
        ],
        ..container
    }
    .with(P::Position(position))
    .with(P::Width(Size::Px(120)))
    .with(P::Height(Size::Px(60)))
    .with(P::MarginLeft(Length::Px(70)))
    .with(P::MarginRight(Length::Px(50)))
    .with(P::MarginTop(Length::Px(20)))
    .with(P::PaddingTop(Extent::Px(3)))
    .with(P::PaddingRight(Extent::Px(9)))
    .with(P::PaddingBottom(Extent::Px(4)))
    .with(P::PaddingLeft(Extent::Px(5)))
    .with(P::BorderLeft(Border(2)))
    .with(P::BorderTop(Border(1)));
    Node {
        children: vec![container],
        ..Node::default()
    }
    .with(P::Direction(outer))
    .with(P::Position(Position::Relative))
    .with(P::Width(Size::Px(300)))
    .with(P::Height(Size::Px(120)))
    .with(P::PaddingLeft(Extent::Px(9)))
    .with(P::PaddingRight(Extent::Px(14)))
    .with(P::PaddingTop(Extent::Px(6)))
}

fn sized(width: u16, height: u16) -> Node {
    Node::default()
        .with(P::Width(Size::Px(width)))
        .with(P::Height(Size::Px(height)))
}

/// A box narrower than every space of `document` and one wider, or taller,
/// than each of them.
const SIZES: [(&str, u16, u16); 2] = [("narrower", 30, 14), ("wider", 250, 150)];

pub(super) fn alignments() -> Vec<(String, Node)> {
    let mut cases = in_spaces();
    cases.extend(midpoints());
    cases
}

fn in_spaces() -> Vec<(String, Node)> {
    use Direction::{Ltr, Rtl};
    let mut cases = Vec::new();
    let places = [
        ("start", Place::Start),
        ("end", Place::End),
        ("center", Place::Center),
        ("self-start", Place::SelfStart),
        ("self-end", Place::SelfEnd),
        ("left", Place::Left),
        ("right", Place::Right),
    ];
    let block = [
        ("start", AlignSelf::Start),
        ("end", AlignSelf::End),
        ("center", AlignSelf::Center),
        ("flex-start", AlignSelf::FlexStart),
        ("flex-end", AlignSelf::FlexEnd),
    ];
    for outer in [Ltr, Rtl] {
        for direction in [Ltr, Rtl] {
            for position in [Position::Static, Position::Relative] {
                let grid = || {
                    Node::default()
                        .with(P::Display(Display::Grid))
                        .with(P::Direction(direction))
                };
                for own in [direction, other(direction)] {
                    for (size, width, height) in SIZES {
                        for (name, place) in places {
                            for safe in [false, true] {
                                let justify =
                                    JustifySelf::Justify(Justify::Position { place, safe });
                                let child = sized(width, 14)
                                    .with(P::Direction(own))
                                    .with(P::JustifySelf(justify));
                                let safe = if safe { "safe " } else { "" };
                                cases.push((
                                    format!(
                                        "grid {direction:?} in {outer:?} {position:?}, {own:?} child, inline {safe}{name}, {size}"
                                    ),
                                    document(outer, grid(), position, child),
                                ));
                            }
                        }
                        for (name, align) in block {
                            let child = sized(30, height)
                                .with(P::Direction(own))
                                .with(P::AlignSelf(align));
                            cases.push((
                                format!(
                                    "grid {direction:?} in {outer:?} {position:?}, {own:?} child, block {name}, {size}"
                                ),
                                document(outer, grid(), position, child),
                            ));
                        }
                    }
                }
                for axis in [FlexDirection::Row, FlexDirection::Column] {
                    let flex = || {
                        Node::default()
                            .with(P::Display(Display::Flex))
                            .with(P::FlexDirection(axis))
                            .with(P::Direction(direction))
                    };
                    for (size, width, height) in SIZES {
                        for (name, justify) in [
                            ("flex-start", JustifyContent::FlexStart),
                            ("flex-end", JustifyContent::FlexEnd),
                            ("start", JustifyContent::Start),
                            ("end", JustifyContent::End),
                            ("center", JustifyContent::Center),
                        ] {
                            let child = match axis {
                                FlexDirection::Row => sized(width, 14),
                                _ => sized(30, height),
                            };
                            cases.push((
                                format!(
                                    "flex {axis:?} {direction:?} in {outer:?} {position:?}, main {name}, {size}"
                                ),
                                document(
                                    outer,
                                    flex().with(P::JustifyContent(justify)),
                                    position,
                                    child,
                                ),
                            ));
                        }
                        for (name, align) in block {
                            let child = match axis {
                                FlexDirection::Row => sized(30, height),
                                _ => sized(width, 14),
                            };
                            cases.push((
                                format!(
                                    "flex {axis:?} {direction:?} in {outer:?} {position:?}, cross {name}, {size}"
                                ),
                                document(outer, flex(), position, child.with(P::AlignSelf(align))),
                            ));
                        }
                    }
                }
            }
        }
    }
    cases
}

/// Where the midpoint of a static container stands in its containing
/// block: the container's extent and its margin before it. The containing
/// block's padding box is 100 px wide and, with its 6 px of padding at the
/// top, 106 px high.
const MIDPOINTS: [(&str, u16, i16, i16); 5] = [
    ("inside", 60, 10, 10),
    ("on the far edge", 100, 50, 50),
    ("past the far edge", 200, 50, 50),
    ("on the near edge", 100, -50, -56),
    ("before the near edge", 200, -150, -150),
];

/// A static container whose midpoint on `axis` stands at `midpoint` in a
/// relative block of the direction `outer`, holding the positioned child.
fn midpoint_document(
    outer: Direction,
    container: Node,
    axis: usize,
    midpoint: usize,
    child: Node,
) -> Node {
    let (_, extent, inline_margin, block_margin) = MIDPOINTS[midpoint];
    let (width, left, height, top) = match axis {
        0 => (extent, inline_margin, 60, 10),
        _ => (60, 10, extent, block_margin),
    };
    let container = Node {
        children: vec![child.with(P::Position(Position::Absolute))],
        ..container
    }
    .with(P::Width(Size::Px(width)))
    .with(P::Height(Size::Px(height)))
    .with(P::MarginLeft(Length::Px(left)))
    .with(P::MarginRight(Length::Px(100 - left - width as i16)))
    .with(P::MarginTop(Length::Px(top)));
    Node {
        children: vec![container],
        ..Node::default()
    }
    .with(P::Direction(outer))
    .with(P::Position(Position::Relative))
    .with(P::Width(Size::Px(100)))
    .with(P::Height(Size::Px(100)))
    .with(P::PaddingTop(Extent::Px(6)))
}

/// The midpoint of a static grid and of a static flex container inside, on
/// each edge of and outside the containing block, on both axes: every
/// inline alignment with its safe form, the block alignments, and a flex
/// container's main and cross alignments, with a box narrower and wider
/// than every space.
fn midpoints() -> Vec<(String, Node)> {
    use Direction::{Ltr, Rtl};
    let mut cases = Vec::new();
    let places = [
        ("start", Place::Start),
        ("end", Place::End),
        ("center", Place::Center),
        ("self-start", Place::SelfStart),
        ("self-end", Place::SelfEnd),
        ("left", Place::Left),
        ("right", Place::Right),
    ];
    let block = [
        ("start", AlignSelf::Start),
        ("end", AlignSelf::End),
        ("center", AlignSelf::Center),
    ];
    for outer in [Ltr, Rtl] {
        for direction in [Ltr, Rtl] {
            let grid = || {
                Node::default()
                    .with(P::Display(Display::Grid))
                    .with(P::Direction(direction))
            };
            for (midpoint, (at, ..)) in MIDPOINTS.into_iter().enumerate() {
                for (size, width, height) in SIZES {
                    for (name, place) in places {
                        for safe in [false, true] {
                            let justify = JustifySelf::Justify(Justify::Position { place, safe });
                            let child = sized(width, 14).with(P::JustifySelf(justify));
                            let safe = if safe { "safe " } else { "" };
                            cases.push((
                                format!(
                                    "midpoint {at}, grid {direction:?} in {outer:?}, inline {safe}{name}, {size}"
                                ),
                                midpoint_document(outer, grid(), 0, midpoint, child),
                            ));
                        }
                    }
                    for (name, align) in block {
                        let child = sized(30, height).with(P::AlignSelf(align));
                        cases.push((
                            format!(
                                "midpoint {at}, grid {direction:?} in {outer:?}, block {name}, {size}"
                            ),
                            midpoint_document(outer, grid(), 1, midpoint, child),
                        ));
                    }
                    for flex_axis in [FlexDirection::Row, FlexDirection::Column] {
                        let flex = || {
                            Node::default()
                                .with(P::Display(Display::Flex))
                                .with(P::FlexDirection(flex_axis))
                                .with(P::Direction(direction))
                        };
                        // The alignment of the inline axis, then of the
                        // block axis: a row's main and cross, a column's
                        // cross and main.
                        for (name, justify, align) in [
                            ("start", JustifyContent::FlexStart, AlignSelf::FlexStart),
                            ("end", JustifyContent::FlexEnd, AlignSelf::FlexEnd),
                            ("center", JustifyContent::Center, AlignSelf::Center),
                        ] {
                            for axis in [0, 1] {
                                let child = match axis {
                                    0 => sized(width, 14),
                                    _ => sized(30, height),
                                };
                                let main = (flex_axis == FlexDirection::Row) == (axis == 0);
                                let (container, child) = match main {
                                    true => (flex().with(P::JustifyContent(justify)), child),
                                    false => (flex(), child.with(P::AlignSelf(align))),
                                };
                                let side = if main { "main" } else { "cross" };
                                let along = ["inline", "block"][axis];
                                cases.push((
                                    format!(
                                        "midpoint {at}, flex {flex_axis:?} {direction:?} in {outer:?}, {along} {side} {name}, {size}"
                                    ),
                                    midpoint_document(outer, container, axis, midpoint, child),
                                ));
                            }
                        }
                    }
                }
            }
        }
    }
    cases
}

/// What a `display: contents` sibling after a positioned box holds: block
/// content, inline content, text of its own, nothing, and another such
/// element holding each of the first three.
fn holding(what: &str) -> Node {
    let children = match what {
        "a block" => vec![Node::default().with(P::Height(Size::Px(7)))],
        "a span" => vec![span("ZZ")],
        "text" | "nothing" => vec![],
        "contents holding a block" => vec![holding("a block")],
        "contents holding a span" => vec![holding("a span")],
        "contents holding nothing" => vec![holding("nothing")],
        _ => unreachable!(),
    };
    Node {
        text: if what == "text" { "YY" } else { "" }.into(),
        children,
        ..Node::default()
    }
    .with(P::Display(Display::Contents))
}

/// A positioned box after text or after a block, then a `display:
/// contents` sibling, then what follows that sibling. After text the box
/// is in the text's run whatever the sibling holds; after a block what the
/// sibling holds decides.
fn before_contents() -> Vec<(String, Node)> {
    let mut cases = Vec::new();
    let centre = JustifySelf::Justify(Justify::Position {
        place: Place::Center,
        safe: false,
    });
    for (before, direction) in [
        ("\"XXX\"", Direction::Ltr),
        ("\"XXX\"", Direction::Rtl),
        ("a block", Direction::Ltr),
        ("a block", Direction::Rtl),
    ] {
        for (name, element, centred) in [
            ("span", Element::Span, false),
            ("div", Element::Div, false),
            ("centred div", Element::Div, true),
        ] {
            for what in [
                "a block",
                "a span",
                "text",
                "nothing",
                "contents holding a block",
                "contents holding a span",
                "contents holding nothing",
            ] {
                for after in ["nothing", "a block", "a span"] {
                    let mut positioned = Node {
                        element,
                        ..Node::default()
                    }
                    .with(P::Position(Position::Absolute))
                    .with(P::Width(Size::Px(20)))
                    .with(P::Height(Size::Px(10)));
                    if centred {
                        positioned.set(P::JustifySelf(centre));
                    }
                    let block = || Node::default().with(P::Height(Size::Px(7)));
                    let mut children = vec![positioned, holding(what)];
                    match after {
                        "a block" => children.push(block()),
                        "a span" => children.push(span("WW")),
                        _ => {}
                    }
                    if before == "a block" {
                        children.insert(0, block());
                    }
                    let root = Node {
                        text: if before == "a block" { "" } else { "XXX" }.into(),
                        children,
                        ..Node::default()
                    }
                    .with(P::Width(Size::Px(200)))
                    .with(P::Position(Position::Relative))
                    .with(P::Direction(direction));
                    cases.push((
                        format!(
                            "{direction:?}, {before} then a positioned {name}, then contents holding {what}, then {after}"
                        ),
                        root,
                    ));
                }
            }
        }
    }
    cases
}

/// A block-level positioned box, aligned or not, between what stands
/// before it and what stands after it: nothing, a block, inline content.
fn between() -> Vec<(String, Node)> {
    let mut cases = Vec::new();
    for direction in [Direction::Ltr, Direction::Rtl] {
        for (name, place, safe) in [
            ("div", None, false),
            ("centred div", Some(Place::Center), false),
            ("end-aligned div", Some(Place::End), false),
            ("safely centred div", Some(Place::Center), true),
        ] {
            for before in [
                "nothing",
                "text",
                "a block",
                "a block and a span",
                "a positioned span",
            ] {
                for after in [
                    "nothing",
                    "a block",
                    "a span",
                    "a span and a block",
                    "a positioned span",
                    "a positioned span and a block",
                ] {
                    let mut positioned = Node::default()
                        .with(P::Position(Position::Absolute))
                        .with(P::Width(Size::Px(20)))
                        .with(P::Height(Size::Px(10)));
                    if let Some(place) = place {
                        positioned.set(P::JustifySelf(JustifySelf::Justify(Justify::Position {
                            place,
                            safe,
                        })));
                    }
                    let block = || Node::default().with(P::Height(Size::Px(7)));
                    let placed = || {
                        span("")
                            .with(P::Position(Position::Absolute))
                            .with(P::Width(Size::Px(6)))
                            .with(P::Height(Size::Px(6)))
                    };
                    let mut children = Vec::new();
                    if before.starts_with("a block") {
                        children.push(block());
                    }
                    if before == "a positioned span" {
                        children.push(placed());
                    } else if before.ends_with("a span") {
                        children.push(span("YY"));
                    }
                    children.push(positioned);
                    if after.starts_with("a positioned span") {
                        children.push(placed());
                    } else if after.starts_with("a span") {
                        children.push(span("WW"));
                    }
                    if after.ends_with("a block") {
                        children.push(block());
                    }
                    let root = Node {
                        text: if before == "text" { "XXX" } else { "" }.into(),
                        children,
                        ..Node::default()
                    }
                    .with(P::Width(Size::Px(200)))
                    .with(P::Position(Position::Relative))
                    .with(P::Direction(direction));
                    cases.push((
                        format!("{direction:?}, {before}, then a positioned {name}, then {after}"),
                        root,
                    ));
                }
            }
        }
    }
    cases
}

/// A centred block-level positioned box that is the last child of a
/// `display: contents` element with no inline content before it: what
/// follows the element decides whether the box is in a run.
fn wrapped() -> Vec<(String, Node)> {
    let mut cases = Vec::new();
    for direction in [Direction::Ltr, Direction::Rtl] {
        for before in ["nothing", "a block"] {
            for after in ["nothing", "a block", "a span", "a span and a block"] {
                let block = || Node::default().with(P::Height(Size::Px(7)));
                let positioned = Node::default()
                    .with(P::Position(Position::Absolute))
                    .with(P::Width(Size::Px(20)))
                    .with(P::Height(Size::Px(10)))
                    .with(P::JustifySelf(JustifySelf::Justify(Justify::Position {
                        place: Place::Center,
                        safe: false,
                    })));
                let mut children = Vec::new();
                if before == "a block" {
                    children.push(block());
                }
                children.push(
                    Node {
                        children: vec![positioned],
                        ..Node::default()
                    }
                    .with(P::Display(Display::Contents)),
                );
                if after.starts_with("a span") {
                    children.push(span("WW"));
                }
                if after.ends_with("a block") {
                    children.push(block());
                }
                let root = Node {
                    children,
                    ..Node::default()
                }
                .with(P::Width(Size::Px(200)))
                .with(P::Position(Position::Relative))
                .with(P::Direction(direction));
                cases.push((
                    format!(
                        "{direction:?}, {before}, then a positioned centred div in a wrapper, then {after}"
                    ),
                    root,
                ));
            }
        }
    }
    cases
}

/// A `display: contents` element that is itself positioned generates no
/// box, so its `position` places nothing (CSS Display 3 §2.5): what it
/// holds is still its parent's content. A positioned box, centred or not,
/// before such an element one or three deep that holds inline content,
/// a block, only another positioned box or that box and then inline
/// content; and the box inside the element, with or without inline content
/// after it.
pub(super) fn positioned_wrappers() -> Vec<(String, Node)> {
    let mut cases = Vec::new();
    let block = || Node::default().with(P::Height(Size::Px(7)));
    let placed = |centred: bool| {
        let mut positioned = Node::default()
            .with(P::Position(Position::Absolute))
            .with(P::Width(Size::Px(20)))
            .with(P::Height(Size::Px(10)));
        if centred {
            positioned.set(P::JustifySelf(JustifySelf::Justify(Justify::Position {
                place: Place::Center,
                safe: false,
            })));
        }
        positioned
    };
    let wrap = |position: Position, depth: usize, mut children: Vec<Node>| {
        for _ in 0..depth {
            children = vec![Node {
                children,
                ..Node::default()
            }
            .with(P::Display(Display::Contents))
            .with(P::Position(position))];
        }
        children.remove(0)
    };
    let root = |direction: Direction, before: &str, mut children: Vec<Node>| {
        if before == "a block" {
            children.insert(0, block());
        }
        Node {
            children,
            ..Node::default()
        }
        .with(P::Width(Size::Px(200)))
        .with(P::Position(Position::Relative))
        .with(P::Direction(direction))
    };
    for direction in [Direction::Ltr, Direction::Rtl] {
        for before in ["a block", "nothing"] {
            for position in [
                Position::Static,
                Position::Relative,
                Position::Absolute,
                Position::Fixed,
                Position::Sticky,
            ] {
                for depth in [1, 3] {
                    for (name, centred) in [("centred div", true), ("div", false)] {
                        for what in [
                            "a span",
                            "a block",
                            "a positioned box",
                            "a positioned box and a span",
                        ] {
                            let small = || {
                                span("")
                                    .with(P::Position(Position::Absolute))
                                    .with(P::Width(Size::Px(6)))
                                    .with(P::Height(Size::Px(6)))
                            };
                            let held = match what {
                                "a span" => vec![span("ZZ")],
                                "a block" => vec![block()],
                                "a positioned box" => vec![small()],
                                _ => vec![small(), span("ZZ")],
                            };
                            cases.push((
                                format!(
                                    "{direction:?}, {before}, then a positioned {name}, then {position:?} contents {depth} deep holding {what}"
                                ),
                                root(
                                    direction,
                                    before,
                                    vec![placed(centred), wrap(position, depth, held)],
                                ),
                            ));
                        }
                        for after in ["a span", "nothing"] {
                            let mut children = vec![wrap(position, depth, vec![placed(centred)])];
                            if after == "a span" {
                                children.push(span("WW"));
                            }
                            cases.push((
                                format!(
                                    "{direction:?}, {before}, then a positioned {name} in {position:?} contents {depth} deep, then {after}"
                                ),
                                root(direction, before, children),
                            ));
                        }
                    }
                }
            }
        }
    }
    cases.extend(sequences());
    cases
}

/// Several positioned boxes before inline content. Once a block-level box
/// in flow stands before them in their container, only the last of them is
/// in the content's run; with none before, every one is. The boxes are
/// centred block-level ones (`D`) and inline-level ones (`s`), siblings or
/// inside `display: contents` elements, with an element that makes no box
/// between them; the content is a span or such an element's own text. A
/// float before them is no block-level box in flow.
fn sequences() -> Vec<(String, Node)> {
    let mut cases = Vec::new();
    let block = || Node::default().with(P::Height(Size::Px(7)));
    let div = || {
        Node::default()
            .with(P::Position(Position::Absolute))
            .with(P::Width(Size::Px(20)))
            .with(P::Height(Size::Px(10)))
            .with(P::JustifySelf(JustifySelf::Justify(Justify::Position {
                place: Place::Center,
                safe: false,
            })))
    };
    let small = || {
        span("")
            .with(P::Position(Position::Absolute))
            .with(P::Width(Size::Px(6)))
            .with(P::Height(Size::Px(6)))
    };
    let contents = |text: &str, children: Vec<Node>| {
        Node {
            text: text.into(),
            children,
            ..Node::default()
        }
        .with(P::Display(Display::Contents))
    };
    let none = || Node::default().with(P::Display(Display::None));
    let float = || {
        Node::default()
            .with(P::Float(exact_layout::FloatSide::Left))
            .with(P::Width(Size::Px(8)))
            .with(P::Height(Size::Px(5)))
    };
    for direction in [Direction::Ltr, Direction::Rtl] {
        for before in [
            "nothing",
            "a block",
            "a block in contents",
            "a float",
            "a span and a block",
            "a positioned box and a block",
            "an empty block",
            "a hidden block",
        ] {
            for boxes in [
                "D",
                "D D",
                "D s",
                "s D",
                "D D D",
                "D none D",
                "D c{} D",
                "D c{D}",
                "c{D D}",
                "c{D} c{D}",
            ] {
                for content in ["a span", "text in contents", "a block"] {
                    for after in ["nothing", "a block"] {
                        let mut children = match before {
                            "a block" => vec![block()],
                            "a block in contents" => vec![contents("", vec![block()])],
                            "a float" => vec![float()],
                            "a span and a block" => vec![span("YY"), block()],
                            "a positioned box and a block" => vec![div(), block()],
                            "an empty block" => vec![Node::default()],
                            "a hidden block" => vec![none()],
                            _ => vec![],
                        };
                        children.extend(match boxes {
                            "D" => vec![div()],
                            "D D" => vec![div(), div()],
                            "D s" => vec![div(), small()],
                            "s D" => vec![small(), div()],
                            "D D D" => vec![div(), div(), div()],
                            "D none D" => vec![div(), none(), div()],
                            "D c{} D" => vec![div(), contents("", vec![]), div()],
                            "D c{D}" => vec![div(), contents("", vec![div()])],
                            "c{D D}" => vec![contents("", vec![div(), div()])],
                            _ => vec![contents("", vec![div()]), contents("", vec![div()])],
                        });
                        children.push(match content {
                            "a span" => span("ZZ"),
                            "text in contents" => contents("ZZ", vec![]),
                            _ => block(),
                        });
                        if after == "a block" {
                            children.push(block());
                        }
                        let root = Node {
                            children,
                            ..Node::default()
                        }
                        .with(P::Width(Size::Px(200)))
                        .with(P::Position(Position::Relative))
                        .with(P::Direction(direction));
                        cases.push((
                            format!("{direction:?}, {before}, then {boxes}, then {content}, then {after}"),
                            root,
                        ));
                    }
                }
            }
        }
    }
    cases
}

pub(super) fn ends() -> Vec<(String, Node)> {
    let mut cases = run_ends();
    cases.extend(before_contents());
    cases.extend(between());
    cases.extend(wrapped());
    cases
}

fn run_ends() -> Vec<(String, Node)> {
    let mut cases = Vec::new();
    for direction in [Direction::Ltr, Direction::Rtl] {
        for white_space in [WhiteSpace::Normal, WhiteSpace::PreWrap] {
            for element in [Element::Span, Element::Div] {
                for before in ["XXX", "XXX "] {
                    for wrapper in ["no wrapper", "a wrapper", "a wrapper with text"] {
                        for after in ["nothing", "a block", "a span", "a space and a span"] {
                            for width in [200, 60] {
                                let positioned = Node {
                                    element,
                                    ..Node::default()
                                }
                                .with(P::Position(Position::Absolute))
                                .with(P::Width(Size::Px(40)))
                                .with(P::Height(Size::Px(10)));
                                let mut children = match wrapper {
                                    "no wrapper" => vec![positioned],
                                    _ => vec![Node {
                                        text: if wrapper == "a wrapper" { "" } else { "YY " }
                                            .into(),
                                        children: vec![positioned],
                                        ..Node::default()
                                    }
                                    .with(P::Display(Display::Contents))],
                                };
                                match after {
                                    "a block" => {
                                        children.push(Node::default().with(P::Height(Size::Px(7))))
                                    }
                                    "a span" => children.push(span("ZZ")),
                                    "a space and a span" => children.push(span(" ZZ")),
                                    _ => {}
                                }
                                let root = Node {
                                    text: before.into(),
                                    children,
                                    ..Node::default()
                                }
                                .with(P::Width(Size::Px(width)))
                                .with(P::Position(Position::Relative))
                                .with(P::WhiteSpace(white_space))
                                .with(P::Direction(direction));
                                cases.push((
                                    format!(
                                        "{direction:?} {white_space:?} {width}px, {before:?} then a positioned {} in {wrapper}, then {after}",
                                        element.tag()
                                    ),
                                    root,
                                ));
                            }
                        }
                    }
                }
            }
        }
    }
    cases
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn browser_static_position_alignments_match_their_capture() {
    browser_matches_capture(ALIGNMENTS, &alignments());
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn browser_positioned_box_ending_a_run_matches_its_capture() {
    browser_matches_capture(ENDS, &ends());
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn browser_positioned_contents_wrapper_matches_its_capture() {
    browser_matches_capture(WRAPPERS, &positioned_wrappers());
}

fn matches(family: &str, cases: &[(String, Node)]) {
    let differing = compare(family, cases, |_| {});
    assert!(differing.is_empty(), "{differing:?}");
}

#[test]
fn static_position_alignments_match_the_browser() {
    matches(ALIGNMENTS, &alignments());
}

#[test]
fn positioned_box_ending_a_run_matches_the_browser() {
    matches(ENDS, &ends());
}

#[test]
fn positioned_contents_wrapper_matches_the_browser() {
    matches(WRAPPERS, &positioned_wrappers());
}

/// Each rule of a positioned box's place in or beside an inline run, and of
/// the space a static position is resolved in, turns exactly the controls
/// kept for it when it is left out, each by a differing edge.
#[cfg(debug_assertions)]
#[test]
fn seeded_block_rules_of_a_place_turn_their_controls() {
    use exact_layout_block::BlockRule as R;
    let ends = ends();
    for (rule, file) in [
        (R::InlineFollowsContents, "inline-follows-contents"),
        (R::InlineBeforePlaceKeepsIt, "inline-before-place-keeps-it"),
        (R::PlaceOpensItsRun, "place-opens-its-run"),
        (R::InlineInsideContents, "inline-inside-contents"),
        (
            R::PlaceAlignedAboutItsPoint,
            "place-aligned-about-its-point",
        ),
    ] {
        super::seeds::turns_exactly(ENDS, &ends, rule, file);
    }
    let wrappers = positioned_wrappers();
    for (rule, file) in [
        (R::ContentsMakesNoPlace, "contents-makes-no-place"),
        (R::LastPlaceOpensItsRun, "last-place-opens-its-run"),
    ] {
        super::seeds::turns_exactly(WRAPPERS, &wrappers, rule, file);
    }
    let alignments = alignments();
    for (rule, file) in [
        (R::SafeStartHeld, "safe-start-held"),
        (
            R::CentredSpaceInContainingBlock,
            "centred-space-in-containing-block",
        ),
    ] {
        super::seeds::turns_exactly(ALIGNMENTS, &alignments, rule, file);
    }
}

/// A seed that also loses a fragment is refused wherever the fragment
/// stands. With `InlineInsideContents` left out this control first differs
/// at its positioned box, and the seed here also drops the pieces of the
/// text span after that box: the list kept for the rule still holds the
/// control's row, and the seed is refused for the span.
#[cfg(debug_assertions)]
#[test]
fn seeded_block_rule_that_also_loses_a_later_fragment_is_refused() {
    use exact_layout_block::BlockRule as R;
    let control =
        "Ltr, a block then a positioned centred div, then contents holding a block, then a span";
    let kept = std::fs::read_to_string(crate::captures::data_path(
        "block-seeds/inline-inside-contents.tsv",
    ))
    .unwrap();
    assert!(kept.contains(&format!("{ENDS}\t{control}\t2 x ")));
    let lost = std::cell::Cell::new(0);
    let refusal =
        super::seeds::turned_rows(ENDS, &ends(), R::InlineInsideContents, |name, frames| {
            if name != control {
                return;
            }
            let span = frames[3..]
                .iter_mut()
                .flatten()
                .rfind(|frame| {
                    frame
                        .pieces
                        .as_ref()
                        .is_some_and(|pieces| !pieces.is_empty())
                })
                .unwrap();
            span.pieces = Some(Vec::new());
            lost.set(lost.get() + 1);
        })
        .unwrap_err();
    assert_eq!(lost.get(), 1);
    assert_eq!(
        refusal,
        format!("{control} is left unpublished with InlineInsideContents left out")
    );
}
