use super::inline::{browser_matches_capture, compare};
use crate::{
    document::{Element, Node},
    property::{ColumnCount, Extent, Factor, Length, Maximum, Property as P, Ratio, Size},
};
use exact_layout::{
    AlignContent, AlignItems as A, Direction, Display, FlexDirection as F, FlexWrap,
    JustifyContent as J, Position,
};

type Cases = Vec<(String, Node)>;

fn parent(children: Vec<Node>) -> Node {
    Node {
        children,
        ..Node::default()
    }
}

fn text(s: &str) -> Node {
    Node {
        text: s.into(),
        ..Node::default()
    }
}

fn box_of(w: u16, h: u16) -> Node {
    Node::default()
        .with(P::Width(Size::Px(w)))
        .with(P::Height(Size::Px(h)))
}

const AXES: [F; 4] = [F::Row, F::Column, F::RowReverse, F::ColumnReverse];
const ALIGNS: [A; 8] = [
    A::Normal,
    A::Start,
    A::End,
    A::FlexStart,
    A::FlexEnd,
    A::Center,
    A::Stretch,
    A::Baseline,
];
const JUSTIFY: [J; 10] = [
    J::Normal,
    J::Start,
    J::End,
    J::FlexStart,
    J::FlexEnd,
    J::Center,
    J::Stretch,
    J::SpaceBetween,
    J::SpaceAround,
    J::SpaceEvenly,
];

/// Hold the perpendicular alignment fixed while crossing the inline alignment with
/// direction, overflow, text and line wrapping. Both inset pairs stay automatic.
fn inline_alignments(positioned: bool) -> Cases {
    let mut cases = vec![];
    let row = JUSTIFY.map(|j| (F::Row, j, A::Baseline));
    let column = ALIGNS.map(|a| (F::Column, J::Center, a));
    for (axis, justify, align) in row.into_iter().chain(column) {
        for direction in [Direction::Ltr, Direction::Rtl] {
            for width in [26, 123] {
                for words in [false, true] {
                    for wrap in [FlexWrap::Nowrap, FlexWrap::Wrap, FlexWrap::WrapReverse] {
                        let mut item = box_of(width, 18)
                            .with(P::MarginLeft(Length::Px(5)))
                            .with(P::MarginRight(Length::Px(-2)))
                            .with(P::FlexShrink(Factor(0)));
                        if words {
                            item.children.push(text("XX"));
                        }
                        if positioned {
                            item.set(P::Position(Position::Absolute));
                        }
                        let peer = text("X").with(P::FontSize(16));
                        let root = parent(vec![peer, item])
                            .with(P::Display(Display::Flex))
                            .with(P::Position(Position::Relative))
                            .with(P::FlexDirection(axis))
                            .with(P::Direction(direction))
                            .with(P::FlexWrap(wrap))
                            .with(P::JustifyContent(justify))
                            .with(P::AlignItems(align))
                            .with(P::Width(Size::Px(97)))
                            .with(P::Height(Size::Px(65)))
                            .with(P::FontSize(10));
                        cases.push((format!("inline {axis:?} {justify:?} {align:?} {direction:?} width {width} text {words} {wrap:?}"), root));
                    }
                }
            }
        }
    }
    cases
}

/// The same crossing on the block axis: the alignment that acts on it against
/// direction, a tall item that overflows, text and line wrapping, each varied
/// alone, with margins on the block sides.
fn block_alignments(positioned: bool) -> Cases {
    let mut cases = vec![];
    let column = JUSTIFY.map(|j| (F::Column, j, A::Center));
    let row = ALIGNS.map(|a| (F::Row, J::Center, a));
    for (axis, justify, align) in column.into_iter().chain(row) {
        for direction in [Direction::Ltr, Direction::Rtl] {
            for height in [18, 91] {
                for words in [false, true] {
                    for wrap in [FlexWrap::Nowrap, FlexWrap::Wrap, FlexWrap::WrapReverse] {
                        let mut item = box_of(26, height)
                            .with(P::MarginTop(Length::Px(5)))
                            .with(P::MarginBottom(Length::Px(-2)))
                            .with(P::FlexShrink(Factor(0)));
                        if words {
                            item.children.push(text("XX"));
                        }
                        if positioned {
                            item.set(P::Position(Position::Absolute));
                        }
                        let peer = text("X").with(P::FontSize(16));
                        let root = parent(vec![peer, item])
                            .with(P::Display(Display::Flex))
                            .with(P::Position(Position::Relative))
                            .with(P::FlexDirection(axis))
                            .with(P::Direction(direction))
                            .with(P::FlexWrap(wrap))
                            .with(P::JustifyContent(justify))
                            .with(P::AlignItems(align))
                            .with(P::Width(Size::Px(97)))
                            .with(P::Height(Size::Px(65)))
                            .with(P::FontSize(10));
                        cases.push((format!("block {axis:?} {justify:?} {align:?} {direction:?} height {height} text {words} {wrap:?}"), root));
                    }
                }
            }
        }
    }
    cases
}

/// Two items aligned by baselines at different heights, in a container whose
/// height is its lines': a line is as tall as the largest ascent and the largest
/// descent together, which no single item need be.
fn baseline_lines() -> Cases {
    let mut cases = vec![];
    for wrap in [FlexWrap::Nowrap, FlexWrap::Wrap, FlexWrap::WrapReverse] {
        for direction in [Direction::Ltr, Direction::Rtl] {
            for bottom in [-2, 4] {
                let mut item = box_of(26, 18)
                    .with(P::MarginTop(Length::Px(5)))
                    .with(P::MarginBottom(Length::Px(bottom)));
                item.children.push(text("XX"));
                let peer = text("X").with(P::FontSize(32));
                let root = parent(vec![peer, item, box_of(80, 9)])
                    .with(P::Display(Display::Flex))
                    .with(P::Direction(direction))
                    .with(P::FlexWrap(wrap))
                    .with(P::AlignItems(A::Baseline))
                    .with(P::Width(Size::Px(97)))
                    .with(P::FontSize(10));
                cases.push((
                    format!("baseline line {wrap:?} {direction:?} bottom {bottom}"),
                    root,
                ));
            }
        }
    }
    cases
}

fn content_row(children: Vec<Node>) -> Node {
    parent(vec![parent(children).with(P::Display(Display::InlineFlex))])
        .with(P::Width(Size::Px(200)))
        .with(P::FontSize(10))
}

fn percentage_items() -> Cases {
    let margin = box_of(50, 10).with(P::MarginLeft(Length::Percent(10)));
    let percentage = |value| {
        text("XX X")
            .with(P::Width(Size::Percent(value)))
            .with(P::FlexShrink(Factor(0)))
            .with(P::MinWidth(Size::Px(0)))
    };
    let basis = text("XX X")
        .with(P::FlexBasis(Size::Percent(10)))
        .with(P::FlexShrink(Factor(0)))
        .with(P::MinWidth(Size::Px(0)));
    vec![
        (
            "content row margin 10%".into(),
            content_row(vec![margin.clone()]),
        ),
        (
            "content row width 0%".into(),
            content_row(vec![percentage(0)]),
        ),
        (
            "content row margin width basis 10%".into(),
            content_row(vec![margin, percentage(10), basis]),
        ),
    ]
}

fn static_content() -> Cases {
    let child = box_of(20, 20).with(P::Position(Position::Absolute));
    let mut cases = vec![];
    for align in [AlignContent::Start, AlignContent::Center, AlignContent::End] {
        let root = parent(vec![child.clone()])
            .with(P::Display(Display::Flex))
            .with(P::Position(Position::Relative))
            .with(P::Width(Size::Px(100)))
            .with(P::Height(Size::Px(100)))
            .with(P::FlexWrap(FlexWrap::Wrap))
            .with(P::AlignContent(align))
            .with(P::AlignItems(A::FlexStart));
        cases.push((format!("static wrapped content {align:?}"), root));
    }
    for direction in [Direction::Ltr, Direction::Rtl] {
        for width in [6399, 6465, 7679, 7681] {
            let root = parent(vec![box_of(0, 10)
                .with(P::Width(Size::Units(width)))
                .with(P::Position(Position::Absolute))])
            .with(P::Display(Display::Flex))
            .with(P::Position(Position::Relative))
            .with(P::Direction(direction))
            .with(P::JustifyContent(J::Center))
            .with(P::Width(Size::Px(100)))
            .with(P::Height(Size::Px(20)))
            .with(P::PaddingLeft(Extent::Px(10)))
            .with(P::PaddingRight(Extent::Px(10)));
            for parent_dir in [Direction::Ltr, Direction::Rtl] {
                let mut inner = root.clone();
                inner.set(P::Position(Position::Static));
                let ancestor = parent(vec![inner])
                    .with(P::Position(Position::Relative))
                    .with(P::Width(Size::Px(120)))
                    .with(P::Direction(parent_dir));
                cases.push((
                    format!("forwarded padded {direction:?} in {parent_dir:?} width {width}"),
                    ancestor,
                ));
            }
            cases.push((format!("static padded {direction:?} width {width}"), root));
        }
    }
    cases.extend(received());
    cases.extend(odd_under_line_packing());
    cases.extend(offers());
    cases
}

/// A flex container 100px wide between 10px paddings whose positioned child,
/// `width` units wide, takes its main-axis place from `justify`.
fn padded(direction: Direction, justify: J, width: u16) -> Node {
    parent(vec![box_of(0, 10)
        .with(P::Width(Size::Units(width)))
        .with(P::Position(Position::Absolute))])
    .with(P::Display(Display::Flex))
    .with(P::Direction(direction))
    .with(P::JustifyContent(justify))
    .with(P::Width(Size::Px(100)))
    .with(P::Height(Size::Px(20)))
    .with(P::PaddingLeft(Extent::Px(10)))
    .with(P::PaddingRight(Extent::Px(10)))
}

/// The centred child of a static flex container, received by a multi-column
/// container and by a grid as a block receives it, and a child placed by a
/// distributed alignment, contained and received, fitting and overflowing.
fn received() -> Cases {
    let mut cases = vec![];
    for direction in [Direction::Ltr, Direction::Rtl] {
        for width in [6399, 6465, 7679, 7681] {
            for parent_dir in [Direction::Ltr, Direction::Rtl] {
                for receiver in ["columns", "grid"] {
                    let ancestor = parent(vec![padded(direction, J::Center, width)])
                        .with(P::Position(Position::Relative))
                        .with(P::Width(Size::Px(120)))
                        .with(P::Direction(parent_dir));
                    let ancestor = if receiver == "grid" {
                        ancestor.with(P::Display(Display::Grid))
                    } else {
                        ancestor.with(P::ColumnCount(ColumnCount(1.try_into().unwrap())))
                    };
                    cases.push((
                        format!(
                            "forwarded to {receiver} {direction:?} in {parent_dir:?} width {width}"
                        ),
                        ancestor,
                    ));
                }
            }
            for justify in [J::SpaceAround, J::SpaceEvenly] {
                let root = padded(direction, justify, width);
                for parent_dir in [Direction::Ltr, Direction::Rtl] {
                    let ancestor = parent(vec![root.clone()])
                        .with(P::Position(Position::Relative))
                        .with(P::Width(Size::Px(120)))
                        .with(P::Direction(parent_dir));
                    cases.push((
                        format!(
                            "forwarded {justify:?} {direction:?} in {parent_dir:?} width {width}"
                        ),
                        ancestor,
                    ));
                }
                cases.push((
                    format!("static {justify:?} {direction:?} width {width}"),
                    root.with(P::Position(Position::Relative)),
                ));
            }
        }
    }
    cases
}

/// A box of an odd outer size, centred on both axes of a wrapping container
/// whose lines are packed each way: line packing does not move it, and its
/// half unit falls as the container's direction says.
fn odd_under_line_packing() -> Cases {
    let mut cases = vec![];
    for axis in [F::Row, F::Column] {
        for direction in [Direction::Ltr, Direction::Rtl] {
            for content in [
                AlignContent::Start,
                AlignContent::Center,
                AlignContent::End,
                AlignContent::SpaceAround,
            ] {
                let child = Node::default()
                    .with(P::Position(Position::Absolute))
                    .with(P::Width(Size::Units(1281)))
                    .with(P::Height(Size::Units(1281)));
                let root = parent(vec![child])
                    .with(P::Display(Display::Flex))
                    .with(P::Position(Position::Relative))
                    .with(P::Direction(direction))
                    .with(P::FlexDirection(axis))
                    .with(P::FlexWrap(FlexWrap::Wrap))
                    .with(P::AlignContent(content))
                    .with(P::AlignItems(A::Center))
                    .with(P::JustifyContent(J::Center))
                    .with(P::Width(Size::Px(100)))
                    .with(P::Height(Size::Px(100)));
                cases.push((
                    format!("static wrapped odd {axis:?} {direction:?} content {content:?}"),
                    root,
                ));
            }
        }
    }
    cases
}

/// A positioned child sized by its text: the width it is offered is the space its
/// containing block leaves around the static position, which unequal paddings make
/// wider than the content box and a receiving ancestor wider or narrower again.
fn offers() -> Cases {
    let mut cases = vec![];
    let row = [
        J::FlexStart,
        J::FlexEnd,
        J::Center,
        J::SpaceBetween,
        J::SpaceAround,
        J::SpaceEvenly,
    ]
    .map(|j| (F::Row, j, A::FlexStart));
    let column = [A::FlexStart, A::FlexEnd, A::Center].map(|a| (F::Column, J::FlexStart, a));
    for (axis, justify, align) in row.into_iter().chain(column) {
        for direction in [Direction::Ltr, Direction::Rtl] {
            for receiver in [None, Some(Direction::Ltr), Some(Direction::Rtl)] {
                let child = text("XXXXX XXXXX XX").with(P::Position(Position::Absolute));
                let flex = parent(vec![child])
                    .with(P::Display(Display::Flex))
                    .with(P::Direction(direction))
                    .with(P::FlexDirection(axis))
                    .with(P::JustifyContent(justify))
                    .with(P::AlignItems(align))
                    .with(P::Width(Size::Px(100)))
                    .with(P::Height(Size::Px(30)))
                    .with(P::PaddingLeft(Extent::Px(30)))
                    .with(P::PaddingRight(Extent::Px(10)))
                    .with(P::FontSize(10));
                let (place, root) = match receiver {
                    None => (
                        "contained".into(),
                        flex.with(P::Position(Position::Relative)),
                    ),
                    Some(of) => (
                        format!("received in {of:?}"),
                        parent(vec![flex])
                            .with(P::Position(Position::Relative))
                            .with(P::Direction(of))
                            .with(P::Width(Size::Px(170)))
                            .with(P::PaddingLeft(Extent::Px(20))),
                    ),
                };
                cases.push((
                    format!("offer {axis:?} {justify:?} {align:?} {direction:?} {place}"),
                    root,
                ));
            }
        }
    }
    cases
}

fn alignment(positioned: bool) -> Cases {
    let mut output = vec![];
    for (j, justify) in JUSTIFY.into_iter().enumerate() {
        for (a, align) in ALIGNS.into_iter().enumerate() {
            for (f, axis) in AXES.into_iter().enumerate() {
                let n = j + a + f;
                let dir = [Direction::Ltr, Direction::Rtl][n % 2];
                let wrap = [FlexWrap::Nowrap, FlexWrap::Wrap, FlexWrap::WrapReverse][n % 3];
                let margin = [Length::Px(5), Length::Percent(7), Length::Auto][(j + 2 * a + f) % 3];
                let opposite = [Length::Px(-2), Length::Px(4), Length::Auto][(a + j / 2) % 3];
                let mut item = box_of(
                    if n % 4 == 0 { 123 } else { 26 },
                    if n % 4 == 1 { 91 } else { 18 },
                )
                .with(P::MarginLeft(margin))
                .with(P::MarginTop(margin))
                .with(P::MarginRight(opposite))
                .with(P::MarginBottom(opposite))
                .with(P::FlexShrink(Factor(0)));
                if n % 3 == 1 {
                    item.children.push(text("X"));
                }
                if positioned {
                    item.set(P::Position(Position::Absolute));
                    if a % 3 == 1 {
                        item.set(P::Right(Length::Percent(11)));
                    }
                    if j % 3 == 2 {
                        item.set(P::Top(Length::Px(9)));
                    }
                    if n % 7 == 0 {
                        item.set(P::Left(Length::Px(13)));
                    }
                }
                let mut root = parent(vec![box_of(17, 11), item, box_of(37, 23)])
                    .with(P::Display(Display::Flex))
                    .with(P::FlexDirection(axis))
                    .with(P::FlexWrap(wrap))
                    .with(P::Direction(dir))
                    .with(P::JustifyContent(justify))
                    .with(P::AlignItems(align))
                    .with(P::PaddingLeft(Extent::Px((n % 5) as u16)))
                    .with(P::PaddingTop(Extent::Px((n % 7) as u16)))
                    .with(P::FontSize(10))
                    .with(P::Width(Size::Px(97)))
                    .with(P::Height(Size::Px(65)));
                if positioned {
                    root.set(P::Position(Position::Relative));
                }
                output.push((
                    format!(
                        "{axis:?} {dir:?} {wrap:?} {justify:?} {align:?} {margin:?} {opposite:?}"
                    ),
                    root,
                ));
            }
        }
    }
    if positioned {
        for direction in [Direction::Ltr, Direction::Rtl] {
            for axis in AXES {
                for width in [6400, 6401] {
                    for child in [3200, 3201, 9601] {
                        let root = parent(vec![Node::default()
                            .with(P::Position(Position::Absolute))
                            .with(P::Width(Size::Units(child)))
                            .with(P::Height(Size::Units(child)))
                            .with(P::MarginLeft(Length::Units(2)))
                            .with(P::MarginTop(Length::Units(2)))])
                        .with(P::Direction(direction))
                        .with(P::Display(Display::Flex))
                        .with(P::Position(Position::Relative))
                        .with(P::JustifyContent(J::Center))
                        .with(P::AlignItems(A::Center))
                        .with(P::FlexDirection(axis))
                        .with(P::Width(Size::Units(width)))
                        .with(P::Height(Size::Units(width)));
                        output.push((
                            format!("fraction {direction:?} {axis:?} {width} {child}"),
                            root,
                        ));
                    }
                }
            }
        }
    }
    output.extend(inline_alignments(positioned));
    output.extend(if positioned {
        static_content()
    } else {
        percentage_items()
    });
    output.extend(block_alignments(positioned));
    if !positioned {
        output.extend(baseline_lines());
    }
    output
}

fn text_items() -> Cases {
    let mut out = vec![];
    for axis in AXES {
        for align in [A::Start, A::Center, A::Stretch] {
            for width in [38, 123] {
                for (i, content) in ["XXXXX", "XX XXX", "XXXXXXXXXXX"].into_iter().enumerate() {
                    for shrink in [0, 4] {
                        let item = text(content)
                            .with(P::FlexShrink(Factor(shrink)))
                            .with(P::PaddingLeft(Extent::Px(i as u16 * 2)));
                        let root = parent(vec![box_of(19, 7), item])
                            .with(P::Display(Display::Flex))
                            .with(P::FlexDirection(axis))
                            .with(P::AlignItems(align))
                            .with(P::Width(Size::Px(width)))
                            .with(P::Height(Size::Px(43)))
                            .with(P::FontSize(9));
                        out.push((
                            format!("{axis:?} {align:?} {width} {content} {shrink}"),
                            root,
                        ));
                    }
                }
            }
        }
    }
    out
}

fn nested_basis() -> Cases {
    let mut out = vec![];
    for basis in [Size::Px(0), Size::Percent(0)] {
        for grow in [0, 4] {
            for shrink in [0, 4] {
                for minimum in [Size::Auto, Size::Px(0), Size::Px(17)] {
                    for (i, content) in ["XX X", "XXXXXXXX"].into_iter().enumerate() {
                        for width in [1, 41, 137] {
                            let item = text(content)
                                .with(P::FlexBasis(basis))
                                .with(P::FlexGrow(Factor(grow)))
                                .with(P::FlexShrink(Factor(shrink)))
                                .with(P::MinWidth(minimum))
                                .with(P::PaddingLeft(Extent::Px(i as u16 * 3)));
                            let peer = if width == 1 {
                                text("XXX XX")
                                    .with(P::FlexGrow(Factor(4)))
                                    .with(P::FlexBasis(Size::Percent(0)))
                            } else {
                                box_of(9, 5)
                            };
                            let inner = parent(vec![item, peer]).with(P::Display(Display::Flex));
                            let outer = parent(vec![inner, box_of(11, 7)])
                                .with(P::Display(Display::InlineFlex));
                            let root = parent(vec![outer])
                                .with(P::Width(Size::Px(width)))
                                .with(P::FontSize(10));
                            out.push((format!("{basis:?} grow {grow} shrink {shrink} {minimum:?} {content} {width}"), root));
                        }
                    }
                }
            }
        }
    }
    for basis in [Size::Px(0), Size::Percent(0)] {
        for minimum in [Size::Auto, Size::Px(0)] {
            let item = text("XX X")
                .with(P::FlexBasis(basis))
                .with(P::MinHeight(minimum))
                .with(P::FlexShrink(Factor(0)));
            let column = parent(vec![item, box_of(9, 5)])
                .with(P::Display(Display::Flex))
                .with(P::FlexDirection(F::Column));
            let outer = parent(vec![column, box_of(11, 7)])
                .with(P::Display(Display::InlineFlex))
                .with(P::FlexDirection(F::Column));
            out.push((
                format!("content column {basis:?} minimum {minimum:?}"),
                parent(vec![outer])
                    .with(P::Width(Size::Px(137)))
                    .with(P::FontSize(10)),
            ));
        }
    }
    let item = text("XX X")
        .with(P::Width(Size::Percent(0)))
        .with(P::MinWidth(Size::Px(0)))
        .with(P::FlexShrink(Factor(0)));
    let inner = parent(vec![item, box_of(9, 5)]).with(P::Display(Display::Flex));
    let outer = parent(vec![inner, box_of(11, 7)]).with(P::Display(Display::InlineFlex));
    out.push((
        "nested width 0% basis auto".into(),
        parent(vec![outer])
            .with(P::Width(Size::Px(137)))
            .with(P::FontSize(10)),
    ));
    // A basis wider than the content: it floors what an item that cannot shrink
    // contributes and caps what one that cannot grow does (CSS Flexbox 1 §9.9.1).
    for grow in [0, 4] {
        for shrink in [0, 4] {
            for minimum in [Size::Auto, Size::Px(0)] {
                for content in ["XX X", "XXXXXXXX"] {
                    for width in [41, 137] {
                        let item = text(content)
                            .with(P::FlexBasis(Size::Px(60)))
                            .with(P::FlexGrow(Factor(grow)))
                            .with(P::FlexShrink(Factor(shrink)))
                            .with(P::MinWidth(minimum));
                        let inner =
                            parent(vec![item, box_of(9, 5)]).with(P::Display(Display::Flex));
                        let outer = parent(vec![inner, box_of(11, 7)])
                            .with(P::Display(Display::InlineFlex));
                        let root = parent(vec![outer])
                            .with(P::Width(Size::Px(width)))
                            .with(P::FontSize(10));
                        out.push((
                            format!(
                                "Px(60) grow {grow} shrink {shrink} {minimum:?} {content} {width}"
                            ),
                            root,
                        ));
                    }
                }
            }
        }
    }
    out
}

fn ratios() -> Cases {
    let mut out = vec![];
    for axis in AXES {
        let row = matches!(axis, F::Row | F::RowReverse);
        for (p, q) in [(2, 1), (3, 4)] {
            for source in ["stretch", "cross", "flexed"] {
                for limits in 0..5 {
                    for content in ["", "XXX"] {
                        let mut item = text(content).with(P::AspectRatio(Ratio::new(p, q)));
                        if source == "cross" {
                            item.set(if row {
                                P::Height(Size::Px(31))
                            } else {
                                P::Width(Size::Px(39))
                            });
                        }
                        if source == "flexed" {
                            item.set(P::FlexGrow(Factor(4)));
                            item.set(P::FlexBasis(Size::Px(16)));
                        }
                        match limits {
                            1 => item.set(P::MinWidth(Size::Px(51))),
                            2 => item.set(P::MaxWidth(Maximum::Length(Extent::Px(33)))),
                            3 => item.set(P::MinHeight(Size::Px(47))),
                            4 => item.set(P::MaxHeight(Maximum::Length(Extent::Px(21)))),
                            _ => (),
                        }
                        let root = parent(vec![box_of(23, 13), item])
                            .with(P::Width(Size::Px(109)))
                            .with(P::Height(Size::Px(61)))
                            .with(P::FontSize(9))
                            .with(P::Display(Display::Flex))
                            .with(P::FlexDirection(axis))
                            .with(P::AlignItems(if source == "stretch" {
                                A::Stretch
                            } else {
                                A::Start
                            }));
                        out.push((
                            format!("{axis:?} {p}/{q} {source} limit {limits} '{content}'"),
                            root,
                        ));
                    }
                }
            }
        }
    }
    for axis in [F::Row, F::Column] {
        for wrap in [FlexWrap::Nowrap, FlexWrap::Wrap, FlexWrap::WrapReverse] {
            for offer in [42, 119] {
                for (min, max) in [(21, 52), (51, 33)] {
                    for both in [false, true] {
                        let mut item = text("XX XXX").with(P::AspectRatio(Ratio::new(2, 1)));
                        if axis == F::Row {
                            item.set(P::Height(Size::Px(27)));
                            item.set(P::MinWidth(Size::Px(min)));
                            item.set(P::MaxWidth(Maximum::Length(Extent::Px(max))));
                            if both {
                                item.set(P::MinHeight(Size::Px(12)));
                                item.set(P::MaxHeight(Maximum::Length(Extent::Px(23))));
                            }
                        } else {
                            item.set(P::Width(Size::Px(74)));
                            item.set(P::MinHeight(Size::Px(min)));
                            item.set(P::MaxHeight(Maximum::Length(Extent::Px(max))));
                            if both {
                                item.set(P::MinWidth(Size::Px(38)));
                                item.set(P::MaxWidth(Maximum::Length(Extent::Px(62))));
                            }
                        }
                        let flex = parent(vec![box_of(23, 13), item])
                            .with(P::Display(Display::InlineFlex))
                            .with(P::FlexDirection(axis))
                            .with(P::AlignItems(A::Start))
                            .with(P::FlexWrap(wrap));
                        out.push((format!("intrinsic {axis:?} {wrap:?} offer {offer} bounds {min} {max} both {both}"),
                            parent(vec![flex]).with(P::Width(Size::Px(offer))).with(P::FontSize(9))));
                    }
                }
            }
        }
    }
    for wrap in [FlexWrap::Nowrap, FlexWrap::Wrap, FlexWrap::WrapReverse] {
        for axis in [F::Row, F::Column] {
            for (min, max) in [(12, 32), (20, 16)] {
                for basis in [14, 36] {
                    let mut item = text("X")
                        .with(P::AspectRatio(Ratio::new(2, 1)))
                        .with(P::FlexBasis(Size::Px(basis)))
                        .with(P::FlexGrow(Factor(4)));
                    let mut flex = Node::default()
                        .with(P::Display(Display::InlineFlex))
                        .with(P::FlexDirection(axis))
                        .with(P::FlexWrap(wrap))
                        .with(P::AlignItems(A::Start));
                    if axis == F::Column {
                        item.set(P::MinWidth(Size::Px(min)));
                        item.set(P::MaxWidth(Maximum::Length(Extent::Px(max))));
                        item.set(P::MinHeight(Size::Px(8)));
                        item.set(P::MaxHeight(Maximum::Length(Extent::Px(34))));
                        flex.set(P::MinHeight(Size::Px(27)));
                        flex.set(P::MaxHeight(Maximum::Length(Extent::Px(39))));
                    } else {
                        item.set(P::MinHeight(Size::Px(min)));
                        item.set(P::MaxHeight(Maximum::Length(Extent::Px(max))));
                        item.set(P::MinWidth(Size::Px(8)));
                        item.set(P::MaxWidth(Maximum::Length(Extent::Px(34))));
                        flex.set(P::MinWidth(Size::Px(27)));
                        flex.set(P::MaxWidth(Maximum::Length(Extent::Px(39))));
                    }
                    flex.children = vec![box_of(19, 13), item];
                    out.push((
                        format!("bounded flexed {axis:?} {wrap:?} basis {basis} cross {min} {max}"),
                        parent(vec![flex])
                            .with(P::Width(Size::Px(57)))
                            .with(P::FontSize(9)),
                    ));
                }
            }
        }
    }
    // A definite cross size against content and a basis that differ from the size
    // it transfers: the base with an automatic basis, and the automatic minimum
    // between the cross limits' transfers with a small one.
    for axis in [F::Row, F::Column] {
        let row = axis == F::Row;
        for source in ["stretch", "cross"] {
            for basis in [None, Some(16)] {
                for minimum in ["auto", "0"] {
                    for limit in ["none", "min", "max"] {
                        for content in ["XXX", "wide", "image"] {
                            let mut item = match (content, row) {
                                ("image", _) => Node {
                                    element: Element::image(90, 40),
                                    ..Node::default()
                                },
                                ("XXX", _) => text("XXX"),
                                (_, true) => text("XXXXXXXXXXXX"),
                                (_, false) => text("XX XX XX XX"),
                            }
                            .with(P::AspectRatio(Ratio::new(2, 1)))
                            .with(P::FlexShrink(Factor(0)));
                            if source == "cross" {
                                item.set(if row {
                                    P::Height(Size::Px(31))
                                } else {
                                    P::Width(Size::Px(39))
                                });
                            }
                            if let Some(basis) = basis {
                                item.set(P::FlexBasis(Size::Px(basis)));
                            }
                            if minimum == "0" {
                                item.set(if row {
                                    P::MinWidth(Size::Px(0))
                                } else {
                                    P::MinHeight(Size::Px(0))
                                });
                            }
                            match (limit, row) {
                                ("min", true) => item.set(P::MinHeight(Size::Px(47))),
                                ("max", true) => {
                                    item.set(P::MaxHeight(Maximum::Length(Extent::Px(21))))
                                }
                                ("min", false) => item.set(P::MinWidth(Size::Px(51))),
                                ("max", false) => {
                                    item.set(P::MaxWidth(Maximum::Length(Extent::Px(33))))
                                }
                                _ => (),
                            }
                            let root = parent(vec![box_of(23, 13), item])
                                .with(P::Width(Size::Px(109)))
                                .with(P::Height(Size::Px(61)))
                                .with(P::FontSize(9))
                                .with(P::Display(Display::Flex))
                                .with(P::FlexDirection(axis))
                                .with(P::AlignItems(if source == "stretch" {
                                    A::Stretch
                                } else {
                                    A::Start
                                }));
                            out.push((
                                format!("transfer {axis:?} {source} basis {basis:?} minimum {minimum} cross {limit} '{content}'"),
                                root,
                            ));
                        }
                    }
                }
            }
        }
    }
    // An authored main size below the size a stretched cross size transfers, in a
    // line that must shrink: the automatic minimum holds the item at its main size.
    for axis in [F::Row, F::Column] {
        let row = axis == F::Row;
        for limit in ["none", "min", "max"] {
            for content in ["", "XXX"] {
                let mut item = text(content).with(P::AspectRatio(Ratio::new(2, 1)));
                item.set(if row {
                    P::Width(Size::Px(75))
                } else {
                    P::Height(Size::Px(45))
                });
                match (limit, row) {
                    ("min", true) => item.set(P::MinHeight(Size::Px(47))),
                    ("max", true) => item.set(P::MaxHeight(Maximum::Length(Extent::Px(21)))),
                    ("min", false) => item.set(P::MinWidth(Size::Px(51))),
                    ("max", false) => item.set(P::MaxWidth(Maximum::Length(Extent::Px(33)))),
                    _ => (),
                }
                let root = parent(vec![box_of(23, 13), item, box_of(60, 30)])
                    .with(P::Width(Size::Px(109)))
                    .with(P::Height(Size::Px(61)))
                    .with(P::FontSize(9))
                    .with(P::Display(Display::Flex))
                    .with(P::FlexDirection(axis));
                out.push((
                    format!("transfer {axis:?} stretch sized cross {limit} '{content}'"),
                    root,
                ));
            }
        }
    }
    out
}

fn families() -> [(&'static str, Cases); 5] {
    [
        ("flex-item-margins", alignment(false)),
        ("flex-static-insets", alignment(true)),
        ("flex-item-text", text_items()),
        ("flex-nested-zero-basis", nested_basis()),
        ("flex-item-ratio-transfer", ratios()),
    ]
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn pinned_flex_item_families() {
    for (family, cases) in families() {
        browser_matches_capture(family, &cases);
    }
}

fn replay(family: &str, cases: &Cases) {
    let mut differences = String::new();
    for (name, result) in compare(family, cases, |_| {}) {
        assert_eq!(result.unpublished, 0, "{name} has unpublished geometry");
        let edge = result.difference.unwrap();
        differences.push_str(&format!("{family}\t{name}\t{edge}\n"));
    }
    assert!(differences.is_empty(), "\n{differences}");
}

#[test]
fn flex_item_margins_match() {
    replay("flex-item-margins", &alignment(false));
}

#[test]
fn flex_static_insets_match() {
    replay("flex-static-insets", &alignment(true));
}

#[test]
fn flex_item_text_matches() {
    replay("flex-item-text", &text_items());
}

#[test]
fn flex_nested_zero_basis_matches() {
    replay("flex-nested-zero-basis", &nested_basis());
}

#[test]
fn flex_item_ratio_transfer_matches() {
    replay("flex-item-ratio-transfer", &ratios());
}
