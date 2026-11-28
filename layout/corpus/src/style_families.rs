use super::{Family, Random};
use crate::{
    document::{Element, Node},
    property::{Extent, Kind, LengthMath, Property::*, Size},
};
use exact_layout::{BoxSizing::ContentBox, Display as D, Overflow, TextAlign as TA};
use std::num::NonZeroU8;

pub(super) const CLAMP: &[&str] = &[
    "standard",
    "legacy",
    "flex item",
    "nested block",
    "grid item",
    "float beside",
    "atomic inline",
    "edges",
];
pub(super) const BUTTON: &[&str] = &["default", "block", "flex", "grid"];
pub(super) const GRID: &[&str] = &[
    "named start",
    "named start with span",
    "named area",
    "implicit area lines",
    "block justify",
    "positioned justify",
];
pub(super) const MATH: &[&str] = &["block", "flex item", "grid item"];

pub fn probe_refusal(node: &Node) -> Option<&'static str> {
    if node.element == Element::Button
        && !matches!(
            node.display(),
            D::Block | D::InlineBlock | D::Flex | D::Grid | D::InlineFlex | D::InlineGrid
        )
    {
        return Some("button-content-layout");
    }
    // A button gives its content its own control font, which the corpus's
    // fonts do not model: its text and the strut of every line box in it. A
    // button whose content forms lines is refused until that font is.
    if node.element == Element::Button && node.children.iter().any(forms_lines)
        || node.element == Element::Button && !node.text.is_empty()
    {
        return Some("button-text-font");
    }
    // The pinned browser lays out the legacy spelling of a line clamp and
    // ignores the standard property; a legacy box without a clamp is the
    // legacy flexible box.
    let legacy = [Kind::LegacyBox, Kind::LegacyVertical, Kind::LegacyClamp]
        .map(|kind| node.get(kind).is_some());
    if node.get(Kind::Clamp).is_some() {
        return Some("line-clamp");
    }
    match legacy {
        [false, false, false] => (),
        [true, true, true] if scroll_container(node) => (),
        [true, true, true] => return Some("line-clamp-visible"),
        [true, ..] => return Some("webkit-box"),
        _ => return Some("line-clamp"),
    }
    // A float after inline content waits for a line it fits beside (CSS 2
    // §9.5.1), which needs its used width before the line is placed; the
    // solver places it after the run instead, so the shape is refused.
    // Checked after the boxes inside, so a clamp's own key comes first.
    node.children
        .iter()
        .find_map(probe_refusal)
        .or_else(|| float_after_inline(node).then_some("float-after-inline"))
}

/// Whether a block container has a float child after inline content of its
/// own; a float inside an inline box is placed where it occurs.
fn float_after_inline(node: &Node) -> bool {
    if matches!(node.display(), D::Inline) || node.element == Element::Span {
        return false;
    }
    let mut inline = !node.text.is_empty();
    for child in &node.children {
        let floated = matches!(
            child.get(Kind::Float),
            Some(Float(side)) if *side != exact_layout::FloatSide::None
        );
        if floated && inline {
            return true;
        }
        inline |= !floated
            && matches!(
                child.display(),
                D::Inline | D::InlineBlock | D::InlineFlex | D::InlineGrid
            );
    }
    false
}

/// Whether a box, or a box in it, holds text or is inline-level.
fn forms_lines(node: &Node) -> bool {
    !node.text.is_empty()
        || node.element.is_replaced()
        || matches!(
            node.display(),
            D::Inline | D::InlineBlock | D::InlineFlex | D::InlineGrid
        )
        || node.children.iter().any(forms_lines)
}

/// Whether the box's own declarations make it a scroll container, which
/// establishes the formatting context the clamped box needs.
fn scroll_container(node: &Node) -> bool {
    node.properties.iter().any(|property| {
        matches!(
            property,
            Overflow(o) | OverflowX(o) | OverflowY(o)
                if matches!(o, exact_layout::Overflow::Hidden | exact_layout::Overflow::Auto | exact_layout::Overflow::Scroll)
        )
    })
}

fn box_with_size(w: u16, h: u16) -> Node {
    Node::default()
        .with(Width(Size::Px(w)))
        .with(Height(Size::Px(h)))
}

pub(super) fn document(family: Family, r: &mut Random, scenario: usize) -> Node {
    let width = r.between(65, 181);
    let height = r.between(22, 93);
    let mut root = Node::default().with(Width(Size::Px(width + 51)));
    let size = r.between(8, 13);
    let mut subject = match family {
        Family::LineClamp => {
            let mut subject = Node::default()
                .with(Width(Size::Px(width)))
                .with(OverflowX(Overflow::Hidden))
                .with(OverflowY(Overflow::Hidden))
                .with(FontSize(size))
                .with(LineHeight(size + 3));
            let lines = NonZeroU8::new(r.between(1, 5) as u8).unwrap();
            if scenario == 0 {
                subject.set(Clamp(lines));
            } else {
                subject.set(LegacyBox("-webkit-box"));
                subject.set(LegacyVertical("vertical"));
                subject.set(LegacyClamp(lines));
            }
            let text = "XX YYY Z X XX YY ".repeat(r.between(1, 15) as usize);
            match scenario {
                2 => root.set(Display(D::Flex)),
                3 => {
                    // Nested blocks, each with its own lines and end edges:
                    // the clamp counts lines across them.
                    for _ in 0..r.between(1, 3) {
                        let block = Node {
                            text: "XX YYY Z X XX YY ".repeat(r.between(1, 6) as usize),
                            ..Node::default()
                        }
                        .with(PaddingBottom(Extent::Px(r.between(0, 6))))
                        .with(BorderBottom(crate::property::Border(r.between(0, 3))));
                        subject.children.push(block);
                    }
                }
                4 => {
                    root.set(Display(D::Grid));
                    root.set(crate::property::Property::AlignItems(
                        exact_layout::AlignItems::Start,
                    ));
                }
                5 => {
                    let float = Node {
                        text: "XX X ".repeat(r.between(1, 6) as usize),
                        ..Node::default()
                    }
                    .with(Float(exact_layout::FloatSide::Left))
                    .with(Width(Size::Px(r.between(12, 30))));
                    subject.children.push(float);
                }
                6 => {
                    let atomic = Node::default()
                        .with(Display(D::InlineBlock))
                        .with(Width(Size::Px(r.between(5, 20))))
                        .with(Height(Size::Px(r.between(4, 30))));
                    subject.children.push(Node {
                        text: "XX YYY ".into(),
                        ..Node::default()
                    });
                    subject.children.push(atomic);
                }
                7 => {
                    subject.set(PaddingBottom(Extent::Px(r.between(0, 9))));
                    subject.set(BorderBottom(crate::property::Border(r.between(0, 4))));
                    subject.set(BorderTop(crate::property::Border(r.between(0, 4))));
                }
                _ => (),
            }
            // Beside a float, the lines follow it in a block of their own: a
            // float after inline content is refused by key.
            if matches!(scenario, 3 | 5 | 6) {
                subject.children.push(Node {
                    text,
                    ..Node::default()
                });
            } else {
                subject.text = text;
            }
            subject
        }
        Family::ButtonContent => {
            let mut subject = box_with_size(width, height)
                .with(BoxSizing(ContentBox))
                .with(PaddingLeft(Extent::Px(r.between(1, 9))))
                .with(PaddingRight(Extent::Px(r.between(1, 9))))
                .with(crate::property::Property::TextAlign(TA::Center));
            subject.element = Element::Button;
            if let Some(display) = [D::Block, D::Flex, D::Grid].get(scenario.wrapping_sub(1)) {
                subject.set(crate::property::Property::Display(*display));
            }
            subject
                .children
                .push(box_with_size(r.between(7, 33), r.between(4, 19)));
            // Half the buttons have an automatic width, which a block-level
            // button in block flow fits to its content (HTML §15.5.3).
            if r.chance(2) {
                subject.properties.retain(|p| !matches!(p, Width(_)));
                subject.children.push(box_with_size(r.between(30, 260), 3));
            }
            subject
        }
        Family::GridStyle if scenario >= 4 => {
            use crate::property::{Justify, JustifySelf, Place};
            let places = [
                Place::Start,
                Place::End,
                Place::Center,
                Place::FlexStart,
                Place::FlexEnd,
                Place::SelfStart,
                Place::SelfEnd,
                Place::Left,
                Place::Right,
            ];
            let mut place = || Justify::Position {
                place: places[r.below(places.len() as u64) as usize],
                safe: r.chance(3),
            };
            let items = place();
            let own = place();
            let mut subject = Node::default()
                .with(Width(Size::Px(width)))
                .with(crate::property::Property::JustifyItems(items));
            if r.chance(2) {
                subject.set(Direction(exact_layout::Direction::Rtl));
            }
            if scenario == 5 {
                subject.set(Position(exact_layout::Position::Relative));
                subject.set(Height(Size::Px(height)));
            }
            for i in 0..r.between(1, 4) {
                let mut child = if r.chance(2) {
                    box_with_size(r.between(5, 200), r.between(3, 9))
                } else {
                    Node {
                        children: vec![box_with_size(r.between(5, 200), r.between(3, 9))],
                        ..Node::default()
                    }
                };
                if scenario == 5 {
                    child.set(Position(exact_layout::Position::Absolute));
                    child.set(Top(crate::property::Length::Px(3 * i as i16)));
                }
                if r.chance(3) {
                    child.set(crate::property::Property::JustifySelf(
                        JustifySelf::Justify(own),
                    ));
                }
                if r.chance(3) {
                    child.set(MarginLeft(crate::property::Length::Px(
                        r.between(0, 9) as i16
                    )));
                }
                subject.children.push(child);
            }
            subject
        }
        Family::GridStyle => {
            let mut subject = box_with_size(width, height)
                .with(crate::property::Property::Display(D::Grid))
                .with(NamedColumns("[first] 20px [middle] 44px [last] 10px"));
            let areas = ["head", "side", "main", "foot"];
            let mut item = box_with_size(r.between(5, 16), r.between(5, 18));
            match scenario {
                0 | 1 => item.set(NamedColumn("middle")),
                2 => {
                    subject.set(NamedAreas("'head head side' 'main foot foot'"));
                    item.set(NamedArea(areas[r.below(4) as usize]));
                }
                _ => {
                    subject.set(NamedAreas("'head head side' 'main foot foot'"));
                    item.set(NamedColumn(areas[r.below(4) as usize]));
                    item.set(NamedColumnEnd(
                        ["head", "side", "foot", "last"][r.below(4) as usize],
                    ));
                }
            }
            if scenario == 1 {
                item.set(GridColumnEnd(crate::property::Line::span(2)));
            }
            subject.children.push(item);
            subject
        }
        Family::LengthMath => {
            // A quarter of the comparisons take terms small enough that
            // `2px` wins, or wins only below a basis the width crosses.
            let terms = if r.chance(4) {
                LengthMath(r.below(2) as u8, r.below(2) as u16)
            } else {
                LengthMath(r.between(11, 75) as u8, r.between(3, 32))
            };
            let item = Node::default()
                .with(MathWidth(terms))
                .with(Height(Size::Px(height)));
            let mut subject = Node::default().with(Width(Size::Px(width)));
            if let Some(display) = [D::Flex, D::Grid].get(scenario.wrapping_sub(1)) {
                subject.set(crate::property::Property::Display(*display));
            }
            subject.children.push(item);
            subject
        }
        _ => unreachable!(),
    };
    subject.set(PaddingTop(Extent::Px(r.between(0, 5))));
    root.children.push(subject);
    // Following content makes the subject's used size observable. Vary both
    // sibling placement and the depth of the following content.
    let topology = r.below(64);
    for branch in 0..3 {
        let count = (topology >> (2 * branch)) & 3;
        let mut marker = box_with_size(3 + branch, 2 + branch);
        for level in 0..count {
            let child = box_with_size(2, 3 + level as u16);
            marker = if level % 2 == 0 {
                marker.children.push(child);
                marker
            } else {
                Node {
                    children: vec![marker, child],
                    ..Node::default().with(Width(Size::Px(7)))
                }
            };
        }
        root.children.push(marker);
    }
    root
}
