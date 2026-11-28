//! Inputs the specifications treat as the same must lay out the same. Each
//! rule rewrites a document into an equivalent form and requires the engine's
//! geometry of the rewrite to equal the original's (mirrored where the rule
//! mirrors). The documents are the development half of the generated corpus
//! and the control families; a rule that does not apply to a document leaves
//! it out and says how many it compared.
use crate::document::{Element, Node};
use crate::engine::{read_seeded, Reading, Seeds};
use crate::geometry::{Frame, Frames};
use crate::property::{Justify, JustifySelf, Kind, Maximum, Place, Property as P, Size};
use exact_layout::{
    AlignItems, AlignSelf, BoxSizing, ClearSide, Direction, Display, FlexDirection, FloatSide,
    Position, TextAlign, WhiteSpace,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Rule {
    /// Every percentage reaches the engine as `calc()` of itself.
    PercentAsCalc,
    /// A box's own text moves into an undecorated span.
    UndecoratedSpan,
    /// Directions and physical sides swap; block-level geometry mirrors.
    Mirror,
    /// `box-sizing` swaps and each pixel size moves by the padding and border.
    BoxSizingSwap,
}

pub(super) const RULES: [Rule; 4] = [
    Rule::PercentAsCalc,
    Rule::UndecoratedSpan,
    Rule::Mirror,
    Rule::BoxSizingSwap,
];

fn frames(document: &Node, percent_calc: bool) -> Option<Frames> {
    let seeds = Seeds {
        current: true,
        percent_calc,
        ..Seeds::default()
    };
    match read_seeded(document, &seeds) {
        Ok(Reading::Frames(frames)) => Some(frames),
        _ => None,
    }
}

/// `None` when the rule does not apply; otherwise the first difference.
pub(super) fn check(rule: Rule, document: &Node) -> Option<Result<(), String>> {
    let original = frames(document, false)?;
    let differ =
        |box_index: usize, what: &str, a: &dyn std::fmt::Debug, b: &dyn std::fmt::Debug| {
            Err(format!("box {box_index} {what}: {a:?} became {b:?}"))
        };
    match rule {
        Rule::PercentAsCalc => {
            if !has_percentage(document) {
                return None;
            }
            let rewritten = frames(document, true)?;
            Some(first_difference(
                &original,
                &rewritten,
                &identity(original.len()),
            ))
        }
        Rule::BoxSizingSwap => {
            let mut swapped = document.clone();
            if swap_box_sizing(&mut swapped) == 0 {
                return None;
            }
            let rewritten = frames(&swapped, false)?;
            Some(first_difference(
                &original,
                &rewritten,
                &identity(original.len()),
            ))
        }
        Rule::UndecoratedSpan => {
            let mut wrapped = document.clone();
            let mut map = Vec::new();
            let mut next = 0;
            let mut owners = Vec::new();
            if wrap_text(&mut wrapped, &mut map, &mut next, &mut owners) == 0 {
                return None;
            }
            let rewritten = frames(&wrapped, false)?;
            // Text is compared below, with the span that now holds it.
            let without_text = |frames: &Frames| -> Frames {
                frames
                    .iter()
                    .map(|f| f.clone().map(|f| Frame { text: None, ..f }))
                    .collect()
            };
            if let Err(why) =
                first_difference(&without_text(&original), &without_text(&rewritten), &map)
            {
                return Some(Err(why));
            }
            // The original box's text is now the span's.
            for (owner, span) in owners {
                let before = original[owner].as_ref().and_then(|f| f.text.clone());
                let after = rewritten[span].as_ref().and_then(|f| f.text.clone());
                if before != after {
                    return Some(differ(owner, "text lines", &before, &after));
                }
            }
            Some(Ok(()))
        }
        Rule::Mirror => {
            if fixed_or_unrooted(document, true)
                || any(document, &line_left_baseline)
                || positioned_left_or_right(document, None)
            {
                return None;
            }
            // Preserved spaces at a line's edges resolve to the paragraph's
            // direction, so left-to-right words with them do not mirror.
            let mirrored_text = !any(document, &|n: &Node| {
                matches!(n.get(Kind::WhiteSpace), Some(P::WhiteSpace(w)) if !matches!(w, WhiteSpace::Normal | WhiteSpace::Nowrap))
                    // Centred and justified lines place their free space from
                    // line-left, rounding the same way in both directions.
                    || matches!(n.get(Kind::TextAlign), Some(P::TextAlign(TextAlign::Center | TextAlign::Justify)))
            });
            let mut mirrored = document.clone();
            mirror(&mut mirrored, true);
            let rewritten = frames(&mirrored, false)?;
            let root = original[0].as_ref()?.rect;
            let axis = 2 * root[0] + root[2];
            let mut compared = Vec::new();
            block_level(document, Display::Block, true, &mut 0, &mut compared);
            for (index, own_text_only, textless) in compared {
                let (a, b) = match (&original[index], &rewritten[index]) {
                    (None, None) => continue,
                    (Some(a), Some(b)) => (a, b),
                    (a, b) => return Some(differ(index, "presence", a, b)),
                };
                let flip = |r: [i32; 4]| [axis - r[0] - r[2], r[1], r[2], r[3]];
                if flip(a.rect) != b.rect {
                    return Some(differ(index, "border box", &flip(a.rect), &b.rect));
                }
                let pieces = a
                    .fragments
                    .as_ref()
                    .map(|pieces| pieces.iter().copied().map(flip).collect::<Vec<_>>());
                if pieces != b.fragments {
                    return Some(differ(index, "column fragments", &pieces, &b.fragments));
                }
                // Inline content's extent is not mirrored unless its text is.
                if (textless || own_text_only && mirrored_text) && a.scroll != b.scroll {
                    return Some(differ(index, "scroll extent", &a.scroll, &b.scroll));
                }
                // A scrollport is relative to its own border box.
                let inner = |r: [i32; 4]| [a.rect[2] - r[0] - r[2], r[1], r[2], r[3]];
                if a.port.map(inner) != b.port {
                    return Some(differ(index, "scrollport", &a.port.map(inner), &b.port));
                }
                if own_text_only && mirrored_text {
                    let text = a
                        .text
                        .as_ref()
                        .map(|t| t.iter().map(|&r| flip(r)).collect::<Vec<_>>());
                    if text != b.text {
                        return Some(differ(index, "text lines", &text, &b.text));
                    }
                }
            }
            Some(Ok(()))
        }
    }
}

fn any(node: &Node, test: &dyn Fn(&Node) -> bool) -> bool {
    test(node) || node.children.iter().any(|c| any(c, test))
}

/// A column flex container's baseline alignment uses line-left, which is
/// physical left whatever the direction (CSS Writing Modes 3 §6.2).
fn line_left_baseline(node: &Node) -> bool {
    let column = matches!(
        node.get(Kind::FlexDirection),
        Some(P::FlexDirection(
            FlexDirection::Column | FlexDirection::ColumnReverse
        ))
    );
    let baseline = |n: &Node| {
        matches!(
            n.get(Kind::AlignItems),
            Some(P::AlignItems(AlignItems::Baseline))
        ) || matches!(
            n.get(Kind::AlignSelf),
            Some(P::AlignSelf(AlignSelf::Baseline))
        )
    };
    column && (baseline(node) || node.children.iter().any(baseline))
}

fn identity(n: usize) -> Vec<usize> {
    (0..n).collect()
}

fn first_difference(original: &Frames, rewritten: &Frames, map: &[usize]) -> Result<(), String> {
    for (index, frame) in original.iter().enumerate() {
        let other = &rewritten[map[index]];
        if frame != other {
            let field = match (frame, other) {
                (Some(a), Some(b)) => describe(a, b),
                _ => "presence",
            };
            return Err(format!("box {index} {field}: {frame:?} became {other:?}"));
        }
    }
    Ok(())
}

fn describe(a: &Frame, b: &Frame) -> &'static str {
    if a.rect != b.rect {
        "border box"
    } else if a.port != b.port {
        "scrollport"
    } else if a.scroll != b.scroll {
        "scroll extent"
    } else if a.text != b.text {
        "text lines"
    } else if a.fragments != b.fragments {
        "column fragments"
    } else {
        "inline pieces"
    }
}

fn has_percentage(node: &Node) -> bool {
    node.properties
        .iter()
        .any(|p| p.declaration().1.contains('%'))
        || node.children.iter().any(has_percentage)
}

/// Moves each box's own nonblank text into an undecorated span, its first
/// child. `map` sends each original box to its index in the rewrite.
fn wrap_text(
    node: &mut Node,
    map: &mut Vec<usize>,
    next: &mut usize,
    owners: &mut Vec<(usize, usize)>,
) -> usize {
    let original = map.len();
    map.push(*next);
    *next += 1;
    let mut wrapped = 0;
    if !node.text.trim().is_empty() && node.element.pixels().is_none() {
        let span = Node {
            element: Element::Span,
            text: std::mem::take(&mut node.text),
            ..Node::default()
        };
        node.children.insert(0, span);
        owners.push((original, *next));
        *next += 1;
        wrapped += 1;
        for child in node.children.iter_mut().skip(1) {
            wrapped += wrap_text(child, map, next, owners);
        }
    } else {
        for child in &mut node.children {
            wrapped += wrap_text(child, map, next, owners);
        }
    }
    wrapped
}

fn px(node: &Node, kind: Kind) -> Option<i32> {
    match node.get(kind) {
        None => Some(0),
        Some(P::PaddingTop(e) | P::PaddingRight(e) | P::PaddingBottom(e) | P::PaddingLeft(e)) => {
            match e {
                crate::property::Extent::Px(n) => Some(i32::from(*n)),
                _ => None,
            }
        }
        Some(P::BorderTop(b) | P::BorderRight(b) | P::BorderBottom(b) | P::BorderLeft(b)) => {
            Some(i32::from(b.0))
        }
        _ => None,
    }
}

/// Swaps `box-sizing` where every size of the box is `auto` or pixels and
/// its padding and border are pixels, moving each size by the edges of its
/// axis. A box with a ratio, an image or a flex basis is left alone.
fn swap_box_sizing(node: &mut Node) -> usize {
    use crate::property::Extent;
    let mut swapped = 0;
    for child in &mut node.children {
        swapped += swap_box_sizing(child);
    }
    let edges = [
        [
            Kind::PaddingLeft,
            Kind::PaddingRight,
            Kind::BorderLeft,
            Kind::BorderRight,
        ],
        [
            Kind::PaddingTop,
            Kind::PaddingBottom,
            Kind::BorderTop,
            Kind::BorderBottom,
        ],
    ]
    .map(|kinds| kinds.iter().map(|&k| px(node, k)).sum::<Option<i32>>());
    let edges = if node.element == Element::Button {
        let (style, _) = node.computed(
            Direction::Ltr,
            &exact_layout::TextStyle::default(),
            Display::Block,
        );
        let pixels = |value| match value {
            exact_layout::LengthValue::Px(px) if px.fract() == 0. => Some(px as i32),
            _ => None,
        };
        let [top, right, bottom, left] = style.padding.map(pixels);
        let border = style.border;
        [
            left.zip(right)
                .map(|(l, r)| l + r + (border.left + border.right).raw() / 64),
            top.zip(bottom)
                .map(|(t, b)| t + b + (border.top + border.bottom).raw() / 64),
        ]
    } else {
        edges
    };
    let [Some(inline), Some(block)] = edges else {
        return swapped;
    };
    if node.get(Kind::AspectRatio).is_some()
        || node.element.pixels().is_some()
        || !matches!(
            node.get(Kind::FlexBasis),
            None | Some(P::FlexBasis(Size::Auto))
        )
    {
        return swapped;
    }
    let border_box = matches!(
        node.get(Kind::BoxSizing),
        Some(P::BoxSizing(BoxSizing::BorderBox))
    ) || node.element == Element::Button && node.get(Kind::BoxSizing).is_none();
    let delta = |axis: usize| {
        let d = [inline, block][axis];
        if border_box {
            -d
        } else {
            d
        }
    };
    let moved = |n: u16, axis: usize| u16::try_from(i32::from(n) + delta(axis)).ok();
    let mut replaced = Vec::new();
    for property in &node.properties {
        let replacement = match *property {
            P::Width(Size::Auto)
            | P::Height(Size::Auto)
            | P::MinWidth(Size::Auto)
            | P::MinHeight(Size::Auto) => continue,
            P::MaxWidth(Maximum::None) | P::MaxHeight(Maximum::None) => continue,
            P::Width(Size::Px(n)) => moved(n, 0).map(|n| P::Width(Size::Px(n))),
            P::MinWidth(Size::Px(n)) => moved(n, 0).map(|n| P::MinWidth(Size::Px(n))),
            P::Height(Size::Px(n)) => moved(n, 1).map(|n| P::Height(Size::Px(n))),
            P::MinHeight(Size::Px(n)) => moved(n, 1).map(|n| P::MinHeight(Size::Px(n))),
            P::MaxWidth(Maximum::Length(Extent::Px(n))) => {
                moved(n, 0).map(|n| P::MaxWidth(Maximum::Length(Extent::Px(n))))
            }
            P::MaxHeight(Maximum::Length(Extent::Px(n))) => {
                moved(n, 1).map(|n| P::MaxHeight(Maximum::Length(Extent::Px(n))))
            }
            P::Width(_)
            | P::Height(_)
            | P::MinWidth(_)
            | P::MinHeight(_)
            | P::MaxWidth(_)
            | P::MaxHeight(_) => None,
            _ => continue,
        };
        let Some(replacement) = replacement else {
            return swapped;
        };
        replaced.push(replacement);
    }
    for property in replaced {
        node.set(property);
    }
    node.set(P::BoxSizing(if border_box {
        BoxSizing::ContentBox
    } else {
        BoxSizing::BorderBox
    }));
    swapped + 1
}

/// A fixed box, or an absolute box whose containing block is the viewport,
/// mirrors about the viewport and not the root: those documents are left out.
fn fixed_or_unrooted(node: &Node, root: bool) -> bool {
    let position = match node.get(Kind::Position) {
        Some(P::Position(p)) => *p,
        _ => Position::Static,
    };
    if position == Position::Fixed
        || root && position == Position::Static && contains_absolute(node)
    {
        return true;
    }
    node.children.iter().any(|c| fixed_or_unrooted(c, false))
}

/// An absolutely positioned box aligned `left` or `right`, itself or by its
/// parent's `justify-items`: the browser reads those as the parent's start
/// and end for such a box, so mirroring is no equivalence there.
fn positioned_left_or_right(node: &Node, parent_items: Option<Place>) -> bool {
    let place = |justify: Option<&P>| match justify {
        Some(P::JustifyItems(Justify::Position { place, .. }))
        | Some(P::JustifySelf(JustifySelf::Justify(Justify::Position { place, .. }))) => {
            Some(*place)
        }
        _ => None,
    };
    let own = place(node.get(Kind::JustifySelf)).or(parent_items);
    if matches!(
        node.get(Kind::Position),
        Some(P::Position(Position::Absolute))
    ) && matches!(own, Some(Place::Left | Place::Right))
    {
        return true;
    }
    let items = place(node.get(Kind::JustifyItems));
    node.children
        .iter()
        .any(|c| positioned_left_or_right(c, items))
}

fn contains_absolute(node: &Node) -> bool {
    node.children.iter().any(|c| {
        matches!(c.get(Kind::Position), Some(P::Position(Position::Absolute)))
            || !matches!(c.get(Kind::Position), Some(P::Position(Position::Relative)))
                && contains_absolute(c)
    })
}

pub(super) fn mirror(node: &mut Node, root: bool) {
    let direction = match node.get(Kind::Direction) {
        Some(P::Direction(Direction::Rtl)) => Direction::Ltr,
        Some(P::Direction(Direction::Ltr)) => Direction::Rtl,
        _ if root => Direction::Rtl,
        _ => {
            mirror_sides(node, root);
            node.children.iter_mut().for_each(|c| mirror(c, false));
            return;
        }
    };
    node.set(P::Direction(direction));
    mirror_sides(node, root);
    node.children.iter_mut().for_each(|c| mirror(c, false));
}

/// `left` and `right` swapped; other alignments are logical.
fn mirrored(justify: Justify) -> Justify {
    match justify {
        Justify::Position {
            place: Place::Left,
            safe,
        } => Justify::Position {
            place: Place::Right,
            safe,
        },
        Justify::Position {
            place: Place::Right,
            safe,
        } => Justify::Position {
            place: Place::Left,
            safe,
        },
        other => other,
    }
}

/// Swaps each physical left and right declaration. The root keeps its own
/// margins and insets: it is placed by the left-to-right viewport.
fn mirror_sides(node: &mut Node, root: bool) {
    let old = node.properties.clone();
    let mut swapped = Vec::new();
    for property in &old {
        let p = match property.clone() {
            P::MarginLeft(v) if !root => P::MarginRight(v),
            P::MarginRight(v) if !root => P::MarginLeft(v),
            P::Left(v) if !root => P::Right(v),
            P::Right(v) if !root => P::Left(v),
            P::PaddingLeft(v) => P::PaddingRight(v),
            P::PaddingRight(v) => P::PaddingLeft(v),
            P::BorderLeft(v) => P::BorderRight(v),
            P::BorderRight(v) => P::BorderLeft(v),
            P::Float(FloatSide::Left) if !root => P::Float(FloatSide::Right),
            P::Float(FloatSide::Right) if !root => P::Float(FloatSide::Left),
            P::Clear(ClearSide::Left) => P::Clear(ClearSide::Right),
            P::Clear(ClearSide::Right) => P::Clear(ClearSide::Left),
            P::TextAlign(TextAlign::Left) => P::TextAlign(TextAlign::Right),
            P::TextAlign(TextAlign::Right) => P::TextAlign(TextAlign::Left),
            P::JustifyItems(j) => P::JustifyItems(mirrored(j)),
            P::JustifySelf(JustifySelf::Justify(j)) => {
                P::JustifySelf(JustifySelf::Justify(mirrored(j)))
            }
            other => other,
        };
        swapped.push(p);
    }
    let removed: Vec<Kind> = old.iter().map(P::kind).collect();
    node.properties.retain(|p| !removed.contains(&p.kind()));
    for p in swapped {
        node.set(p);
    }
}

/// The boxes a mirror moves as boxes: block-level boxes whose ancestors are
/// all block-level. Left-to-right text inside a right-to-left paragraph is
/// one left-to-right run, so an inline-level box is not mirrored. The flag
/// says whether the box's text is its only inline content.
fn block_level(
    node: &Node,
    parent: Display,
    chain: bool,
    index: &mut usize,
    out: &mut Vec<(usize, bool, bool)>,
) {
    let own = *index;
    *index += 1;
    let display = node.display();
    let blockified = matches!(parent, Display::Flex | Display::Grid)
        || !matches!(
            node.get(Kind::Float),
            None | Some(P::Float(FloatSide::None))
        )
        || matches!(
            node.get(Kind::Position),
            Some(P::Position(Position::Absolute | Position::Fixed))
        );
    let block = blockified || matches!(display, Display::Block | Display::Flex | Display::Grid);
    let chain = chain && block;
    let inline_children = node.children.iter().any(|c| {
        matches!(
            c.display(),
            Display::Inline | Display::InlineBlock | Display::InlineFlex | Display::InlineGrid
        ) && !matches!(display, Display::Flex | Display::Grid)
    });
    if chain {
        out.push((
            own,
            !inline_children && !matches!(display, Display::Flex | Display::Grid),
            !any(node, &|n: &Node| !n.text.is_empty()),
        ));
        // A descendant's inline content counts too: only a subtree whose
        // text is all in block containers without inline children mirrors.
        if let Some(last) = out.last_mut() {
            last.1 = last.1
                && !node.children.iter().any(|c| {
                    any(c, &|n: &Node| {
                        n.children.iter().any(|c| {
                            matches!(
                                c.display(),
                                Display::Inline
                                    | Display::InlineBlock
                                    | Display::InlineFlex
                                    | Display::InlineGrid
                            )
                        })
                    })
                });
        }
    }
    for child in &node.children {
        block_level(child, display, chain, index, out);
    }
}
