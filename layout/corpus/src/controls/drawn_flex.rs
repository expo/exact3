//! Drawn flex containers and their published border boxes. One control
//! writes the page and the solver tree (CSS Flexbox 1 §9.3, §9.7, §9.5 and
//! §9.6: lines, flexible lengths, main-axis and cross-axis distribution).
use super::{
    read::{read_paths, read_with},
    Control, Extra, C,
};
use crate::property::{Extent, Maximum, Property as P, Size};
use exact_layout::{
    AlignContent, BoxSizing, Direction, Display, FlexDirection, FlexWrap, JustifyContent,
};
use serde_json::{json, Value};
use std::io::BufRead;

/// Basis, grow, shrink, minimum, maximum and cross size. Lengths are in
/// sixty-fourths of a pixel; a zero maximum or cross size is not declared.
type Item = (u16, f32, f32, u16, u16, u16);
/// Direction, wrap, right-to-left, main size, cross size, main gap, line
/// gap, `justify-content`, `align-content` and the items.
type Draw = (
    usize,
    usize,
    u8,
    u16,
    u16,
    u16,
    u16,
    usize,
    usize,
    Vec<Item>,
);

const DIRECTIONS: [FlexDirection; 4] = [
    FlexDirection::Row,
    FlexDirection::RowReverse,
    FlexDirection::Column,
    FlexDirection::ColumnReverse,
];

/// A container at the edge of what the pinned browser lays out exactly:
/// direction, main size and the items, each a border-box basis, main-start
/// padding, grow, shrink, and border-box minimum and maximum. A declared
/// length is a single-precision pixel count, so a base wider than 24 bits
/// is a basis less a padding; a zero minimum or maximum is not declared,
/// and a minimum of −1 declares a zero one, which the stack path admits.
type Edge = (usize, i32, Vec<(i32, u16, f32, f32, i32, i32)>);

fn edge((dir, main, items): Edge) -> C {
    let column = dir >= 2;
    let name = |prefix: &'static str| match (prefix, column) {
        ("", false) => "width",
        ("", true) => "height",
        ("min", false) => "min-width",
        ("min", true) => "min-height",
        (_, false) => "max-width",
        (_, true) => "max-height",
    };
    let cross = Size::Units(512);
    C::div()
        .p(P::Display(Display::Flex))
        .p(P::FlexDirection(DIRECTIONS[dir]))
        .x(Extra::Wide(name(""), main))
        .p(if column {
            P::Width(cross)
        } else {
            P::Height(cross)
        })
        .children(
            items
                .into_iter()
                .map(|(basis, pad, grow, shrink, min, max)| {
                    let pad = Extent::Units(pad);
                    let mut item = C::div()
                        .p(P::BoxSizing(BoxSizing::BorderBox))
                        .x(Extra::Wide("flex-basis", basis))
                        .x(Extra::FlexFactor(true, grow))
                        .x(Extra::FlexFactor(false, shrink))
                        .p(if column {
                            P::PaddingTop(pad)
                        } else {
                            P::PaddingLeft(pad)
                        });
                    if min != 0 {
                        item = item.x(Extra::Wide(name("min"), min.max(0)));
                    }
                    if max != 0 {
                        item = item.x(Extra::Wide(name("max"), max));
                    }
                    item
                }),
        )
}

fn document((dir, wrap, rtl, main, cross, gap, line_gap, justify, align, items): Draw) -> C {
    let column = dir >= 2;
    let size = |along: bool, units| {
        if along != column {
            P::Width(Size::Units(units))
        } else {
            P::Height(Size::Units(units))
        }
    };
    let gaps = |along: bool, units| {
        if along != column {
            P::ColumnGap(Extent::Units(units))
        } else {
            P::RowGap(Extent::Units(units))
        }
    };
    let mut root = C::div()
        .p(P::Display(Display::Flex))
        .p(P::FlexDirection(DIRECTIONS[dir]))
        .p(P::FlexWrap(
            [FlexWrap::Nowrap, FlexWrap::Wrap, FlexWrap::WrapReverse][wrap],
        ))
        .p(size(true, main))
        .p(P::JustifyContent(
            [
                JustifyContent::FlexStart,
                JustifyContent::FlexEnd,
                JustifyContent::Center,
                JustifyContent::SpaceBetween,
                JustifyContent::SpaceAround,
                JustifyContent::SpaceEvenly,
            ][justify],
        ))
        .p(P::AlignContent(
            [
                AlignContent::Stretch,
                AlignContent::FlexStart,
                AlignContent::FlexEnd,
                AlignContent::Center,
                AlignContent::SpaceBetween,
                AlignContent::SpaceAround,
                AlignContent::SpaceEvenly,
            ][align],
        ));
    if rtl != 0 {
        root = root.p(P::Direction(Direction::Rtl));
    }
    if cross != 0 {
        root = root.p(size(false, cross));
    }
    if gap != 0 {
        root = root.p(gaps(true, gap));
    }
    if line_gap != 0 {
        root = root.p(gaps(false, line_gap));
    }
    root.children(
        items
            .into_iter()
            .map(|(basis, grow, shrink, min, max, cross)| {
                let mut item = C::div()
                    .p(P::FlexBasis(Size::Units(basis)))
                    .x(Extra::FlexFactor(true, grow))
                    .x(Extra::FlexFactor(false, shrink));
                if min != 0 {
                    item = item.p(if column {
                        P::MinHeight(Size::Units(min))
                    } else {
                        P::MinWidth(Size::Units(min))
                    });
                }
                if max != 0 {
                    let max = Maximum::Length(Extent::Units(max));
                    item = item.p(if column {
                        P::MaxHeight(max)
                    } else {
                        P::MaxWidth(max)
                    });
                }
                if cross != 0 {
                    item = item.p(size(false, cross));
                }
                item
            }),
    )
}

#[test]
#[ignore = "reads the containers supplied by the draw"]
fn drawn_records() {
    for line in std::io::stdin().lock().lines() {
        let line: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let root = if line.as_array().unwrap().len() == 3 {
            edge(serde_json::from_value(line).unwrap())
        } else {
            document(serde_json::from_value(line).unwrap())
        };
        let html = root.browser_html();
        let control = Control {
            family: "drawn-flex",
            name: String::new(),
            root,
            job_root: false,
        };
        // The product's factory takes the stack path where it admits a
        // line; the general path alone must publish the same frames. A
        // build with debug assertions also reports the lines of each path.
        let (product, paths) = read_paths(&control);
        let general = read_with(&control, exact_layout_flex::general_flex_factory);
        let result: Value = match product {
            _ if product != general => json!({ "error": "the stack and general paths differ" }),
            Ok(frames) => json!(frames
                .iter()
                .map(|f| f.as_ref().map(|f| f.rect))
                .collect::<Vec<_>>()),
            Err(error) => json!({ "error": error }),
        };
        println!("DRAW {}", json!([html, result, paths]));
    }
}
