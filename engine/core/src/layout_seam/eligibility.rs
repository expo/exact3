//! Which solver questions an admitted tree can issue.
use crate::style_ir::{
    ComputedStyle, Display, FlexDirection, StyleOperand, StylePropId as P, StyleRule,
    StyleValue as V,
};

#[derive(Default)]
pub struct BoxStyle {
    style: ComputedStyle,
    inset: bool,
    pub text: bool,
    pub button: bool,
    field: bool,
    plain_text: bool,
    leaf: bool,
    literal_colour: Option<bool>,
}

pub struct BindingUse<'a> {
    pub name: &'a str,
    pub style: Option<(P, Option<V>)>,
    pub text: bool,
}
pub struct BoxKind {
    pub plain_text: bool,
    pub text: bool,
    pub button: bool,
    pub control: bool,
    /// A text input: a hit target whose height the host measures in points.
    pub field: bool,
    pub image: bool,
}
impl BoxStyle {
    /// Check declarations in wire order, before constructing the retained layout.
    pub fn inspect<'a>(
        kind: BoxKind,
        direct_child: bool,
        bindings: impl Iterator<Item = BindingUse<'a>>,
        mut gap: impl FnMut(alloc::string::String),
    ) -> Self {
        let mut result = Self {
            leaf: kind.text || kind.image,
            text: kind.text,
            plain_text: kind.plain_text,
            button: kind.button,
            field: kind.field,
            ..Self::default()
        };
        // A node starts from the rule translation installs before its declarations.
        let initial = StyleRule::initial_content_box();
        if let StyleOperand::Implied(v) = initial.operand {
            result.apply(initial.property, v);
        }
        let mut styles = alloc::collections::BTreeMap::new();
        for b in bindings {
            if let Some((p, v)) = b.style {
                if p == P::COLOR {
                    result.literal_colour = Some(matches!(v, Some(V::Color(_))));
                }
                // A dynamic duplicate needs the last declaration to keep precedence
                // even on turns when only the earlier declaration is invalidated.
                if styles
                    .insert(b.name, v.is_none())
                    .is_some_and(|dynamic| dynamic || v.is_none())
                {
                    gap("style-binding.duplicate-computed".into());
                }
                if let Some(v) = v {
                    result.apply(p, v);
                    if let Some(key) =
                        p.admission_gap(v, kind.control && !kind.button, direct_child)
                    {
                        gap(key.into());
                    }
                }
            }
            if b.text && !kind.text {
                gap("prop.text.non-text-node".into());
            }
            if b.name == "prop.imageSource" {
                if !kind.image {
                    gap("prop.imageSource.non-image-node".into());
                }
                if !direct_child && kind.image {
                    gap("layout.image-paint-order".into());
                }
            }
        }
        if kind.image && !result.sized_image() {
            gap("layout.image-intrinsics".into());
        }
        let border = result.style.painted_border();
        result.inset |= border.iter().any(|&v| v > 0.);
        if border
            .iter()
            .any(|&v| (v * 64.) != (v * 64.) as i32 as f32 || v >= i32::MAX as f32 / 64.)
        {
            gap("layout.border-width-grid".into());
        }
        result
    }
}
impl BoxStyle {
    pub fn apply(&mut self, property: P, value: V) {
        self.inset |= (matches!(property, P::PADDING | P::BORDER)
            || property.padding_side().is_some())
            && value != V::Length(0);
        self.style.apply_box(property, value);
    }

    fn axis(&self, horizontal: bool) -> V {
        if horizontal {
            self.style.width
        } else {
            self.style.height
        }
    }

    fn content_size(&self, horizontal: bool) -> Option<i32> {
        let V::Length(n) = self.axis(horizontal) else {
            return None;
        };
        if !self.style.border_box {
            return Some(n);
        }
        let sides = if horizontal { [1, 3] } else { [0, 2] };
        let V::Length(border) = self.style.border else {
            return None;
        };
        let [V::Length(a), V::Length(b)] = sides.map(|i| self.style.padding[i]) else {
            return None;
        };
        let paint = self.style.painted_border();
        let used = (f64::from(paint[sides[0]]) + f64::from(paint[sides[1]])) * 64.;
        Some(
            n.saturating_sub(
                a.checked_add(b)?
                    .checked_add(border.checked_mul(2)?)?
                    .checked_add(used as i32)?,
            )
            .max(0),
        )
    }

    // The allowance in raw units belongs to this particular use of the percentage.
    fn percentage(p: i32, basis: i32, tolerance: f64) -> Option<i32> {
        let css = (f64::from(p) / 100.) as f32;
        let px = (basis as f32 / 64.) * (css / 100.);
        let units = V::Percent(p).length(basis).ok()??;
        ((f64::from(px) * 64. - f64::from(units)).abs() <= tolerance).then_some(units)
    }
    pub fn sized_image(&self) -> bool {
        matches!(self.style.width, V::Length(_)) && matches!(self.style.height, V::Length(_))
    }
    fn main_size(&self, direction: FlexDirection) -> Option<i32> {
        let size = match direction {
            FlexDirection::Row => self.style.width,
            FlexDirection::Column => self.style.height,
        };
        match size {
            V::Length(px) if !self.inset => Some(px),
            V::Auto if self.button && !self.inset => Some(
                crate::style_ir::named::BUTTON_SIZE
                    [usize::from(direction == FlexDirection::Column)],
            ),
            _ => None,
        }
    }
}

#[derive(Default)]
pub struct Children {
    visible: i64,
    size: i64,
    unknown: bool,
    intrinsic_min: bool,
    needs_subtree: bool,
    unbounded_text_block: bool,
}

impl Children {
    pub fn add(&mut self, parent: &BoxStyle, child: &BoxStyle) {
        if child.style.display == Display::None {
            return;
        }

        self.visible += 1;
        let horizontal = parent.style.flex_direction == FlexDirection::Row;
        let main = match child.axis(horizontal) {
            V::Percent(p) if !child.inset => parent
                .content_size(horizontal)
                .and_then(|n| BoxStyle::percentage(p, n, 0.)),
            _ => child.main_size(parent.style.flex_direction),
        };
        match main {
            Some(size) => self.size += i64::from(size),
            None => self.unknown = true,
        }
    }
}
impl BoxStyle {
    /// `in_row`: the parent is a flex row, whose stretch can give an automatic height a
    /// definite size.
    pub fn gaps(&self, kids: &Children, repeated: bool, in_row: bool, mut gap: impl FnMut(&str)) {
        let style = &self.style;
        // A line whose main size is automatic and not stretched takes its content's size
        // and never shrinks.
        let indefinite =
            style.flex_direction == FlexDirection::Column && style.height == V::Auto && !in_row;
        // An automatic column adds its padding and gaps to its items' measured sizes and
        // takes them off again in binary32; a rounding loss shrinks the items there.
        if !self.button
            && indefinite
            && style.display == Display::Flex
            && (self.inset || style.gap[0] != V::Length(0))
            && (kids.unknown || repeated)
        {
            gap("layout.flex-shrink");
        }
        if !self.button
            && !indefinite
            && style.display == Display::Flex
            && (kids.visible > 0 || repeated)
        {
            let fits = !repeated
                && match (
                    self.content_size(style.flex_direction == FlexDirection::Row),
                    style.gap[usize::from(style.flex_direction == FlexDirection::Row)],
                ) {
                    (Some(main), V::Length(spacing)) if !kids.unknown => {
                        kids.size + (kids.visible - 1) * i64::from(spacing) <= i64::from(main)
                    }
                    _ => false,
                };
            if !fits {
                gap("layout.flex-shrink");
                if style.flex_direction == FlexDirection::Row && (kids.intrinsic_min || repeated) {
                    gap("layout.flex-min-content");
                }
            }
        }
    }
}

/// A wrapped text leaf contributes one independent block to the parent's
/// intrinsic question. Its own declarations cannot require another formatting pass.
pub(super) fn bounded_text_block(style: &ComputedStyle) -> bool {
    style.display == Display::Block && matches!(style.width, V::Length(_) | V::Percent(_))
}
pub(super) fn intrinsic_text_child(style: &ComputedStyle) -> bool {
    style.display == Display::Block
        && style.width == V::Auto
        && style.height == V::Auto
        && style.padding == [V::Length(0); 4]
        && style.painted_border() == [0.; 4]
        && style.border == V::Length(0)
        && style.limits == [[V::Auto; 2]; 2]
        && !style.relative
}
/// A box as the item rule reads it.
#[derive(Clone, Copy)]
pub(super) struct Item<'a> {
    pub style: &'a ComputedStyle,
    pub text: bool,
    pub button: bool,
    /// A text node with its own content.
    pub plain_text: bool,
}
/// Whether a selected job lays out `child` as an item of a parent that is a flex row
/// (`row`) or a block (`block`), where `sole` says the child is the parent's only one.
/// `children` says the child has children, and `content` is its only child when that
/// child has none and is not repeated. Admission and the runtime apply this one rule.
pub(super) fn job_item(
    row: bool,
    block: bool,
    sole: bool,
    child: Item<'_>,
    children: bool,
    content: Option<Item<'_>>,
) -> bool {
    let style = child.style;
    let text_block = block && sole && child.plain_text && intrinsic_text_child(style);
    style.display != Display::None
        && !((child.text || child.button) && !row && !text_block)
        && !(child.text && style.width != V::Auto)
        && (child.button
            || !children
            || row
                && bounded_text_block(style)
                && content.is_some_and(|c| c.plain_text && intrinsic_text_child(c.style)))
}
/// Check a validated acyclic tree, including parents with repeated children.
pub fn tree_gaps(
    boxes: &[BoxStyle],
    linked: bool,
    parent: impl Fn(usize) -> Option<usize>,
    document_root: impl Fn(usize) -> bool,
    repeated_parents: impl Iterator<Item = usize>,
    mut gap: impl FnMut(&str),
) {
    use super::MAX_LAYOUT_DEPTH;
    use alloc::{vec, vec::Vec};
    let mut children: Vec<_> = (0..boxes.len()).map(|_| Children::default()).collect();
    let mut contains = vec![false; boxes.len()];
    let mut counts = vec![0usize; boxes.len()];
    let mut only = vec![None; boxes.len()];
    for (child, i) in (0..boxes.len()).filter_map(|c| Some((c, parent(c)?))) {
        counts[i] += 1;
        contains[i] = true;
        only[i] = Some(child);
    }
    let mut repeated = vec![false; boxes.len()];
    for id in repeated_parents {
        repeated[id] = true;
        if boxes[id].leaf {
            gap("regions.container");
        }
    }
    let mut text_child = vec![false; boxes.len()];
    for (id, child) in boxes.iter().enumerate() {
        if let Some(p) = parent(id) {
            text_child[p] = counts[p] == 1
                && child.plain_text
                && !contains[id]
                && !repeated[id]
                && intrinsic_text_child(&child.style);
        }
    }
    for (node, child) in boxes.iter().enumerate() {
        let pads = child.style.padding;
        if pads.iter().any(|v| *v != pads[0])
            && child.style.width == V::Auto
            && [pads[1], pads[3]]
                .iter()
                .any(|v| matches!(v, V::Percent(_)))
            && (child.button || child.text)
        {
            gap("layout.intrinsic-percentage-padding");
        }
        for p in child.style.padding.iter().filter_map(|v| match *v {
            V::Percent(p) => Some(p),
            _ => None,
        }) {
            if parent(node)
                .and_then(|i| boxes[i].content_size(true))
                .and_then(|size| BoxStyle::percentage(p, size, 0.))
                .is_none()
            {
                gap("layout.percentage");
                break;
            }
        }
        for horizontal in [true, false] {
            if let V::Percent(p) = child.axis(horizontal) {
                // A document root's whole percentage is the viewport's size in any
                // arithmetic. A node without a parent that is not one, such as a region
                // arm's first node, sits in a container whose size it must prove.
                let whole_root = parent(node).is_none() && document_root(node) && p == 100_00;
                let safe = whole_root
                    || parent(node).is_some_and(|i| {
                        let container = &boxes[i];
                        if let Some(size) = container.content_size(horizontal) {
                            // Bound a single fractional contribution; a line of several
                            // percentages can accumulate more than one unit of error.
                            let isolated = linked
                                && !repeated[i]
                                && counts[i] == 1
                                && !contains[node]
                                && !child.text
                                && !child.button;
                            return BoxStyle::percentage(p, size, if isolated { 1. } else { 0. })
                                .is_some();
                        }
                        // An automatic column or block height is indefinite unless its row
                        // parent can stretch it. The child's percentage then behaves as auto.
                        !horizontal
                            && container.style.height == V::Auto
                            && !container.button
                            && parent(i).is_none_or(|g| {
                                boxes[g].style.display != Display::Flex
                                    || boxes[g].style.flex_direction != FlexDirection::Row
                            })
                    });
                if !safe {
                    gap("layout.percentage");
                }
            }
        }
        if let Some(i) = parent(node) {
            if boxes[i].leaf {
                gap("nodes.parent.non-container");
            }
            // The current engine gives a hidden box's descendants empty frames.
            if boxes[i].style.display == Display::None {
                gap("layout.hidden-subtree");
            }
            children[i].add(&boxes[i], child);
            let row = boxes[i].style.display == Display::Flex
                && boxes[i].style.flex_direction == FlexDirection::Row;
            if row
                && text_child[node]
                && !bounded_text_block(&child.style)
                && child.style.display == Display::Block
                && child.style.width == V::Auto
            {
                // Keep the retained path when admission already proved the line fits.
                children[i].unbounded_text_block = true;
            }
            fn item(b: &BoxStyle) -> Item<'_> {
                Item {
                    style: &b.style,
                    text: b.text,
                    button: b.button,
                    plain_text: b.plain_text,
                }
            }
            // The child's only child, where that has no children of its own.
            let content = only[node]
                .filter(|&c| counts[node] == 1 && !contains[c] && !repeated[c])
                .map(|c| item(&boxes[c]));
            children[i].needs_subtree |= !job_item(
                row,
                boxes[i].style.display == Display::Block,
                counts[i] == 1,
                item(child),
                contains[node] || repeated[node],
                content.filter(|_| !repeated[node]),
            );
            if child.style.display != Display::None && child.style.shrink() != 0. {
                children[i].intrinsic_min |=
                    !child.button && (child.text || contains[node] || repeated[node]);
            }
        }
    }
    // Only a selected parent job applies item bounds. A root or an item in the
    // retained subtree solver must keep its own refusal.
    for (id, child) in boxes.iter().enumerate() {
        if child.style.align_self != 0
            && parent(id).is_some_and(|p| {
                boxes[p].style.display == Display::Flex
                    && (!linked || repeated[p] || children[p].needs_subtree)
            })
        {
            gap("layout.item-alignment-subtree");
        }
        // A selected row places an item by its grid height. A field's edge is then
        // within a unit of the host's but can change which node a hit selects.
        if child.field
            && parent(id).is_some_and(|p| {
                let s = &boxes[p].style;
                let own = [0, 0, 0, 3, 4, 0, 6, 0, 0][usize::from(child.style.align_self.min(8))];
                let used = match (own, s.align) {
                    (0, crate::style_ir::Align::Center) => 4,
                    (0, crate::style_ir::Align::End | crate::style_ir::Align::FlexEnd) => 3,
                    (own, _) => own,
                };
                s.display == Display::Flex
                    && s.flex_direction == FlexDirection::Row
                    && linked
                    && !repeated[p]
                    && !children[p].needs_subtree
                    && used != 0
            })
        {
            gap("layout.field-cross-alignment");
        }
        if child.style.limits.iter().flatten().all(|&v| v == V::Auto) {
            continue;
        }
        let p = parent(id);
        if !linked || p.is_none_or(|i| repeated[i] || children[i].needs_subtree) {
            gap("layout.minmax-subtree");
        }
        for limit in child.style.limits {
            for (axis, v) in limit.into_iter().enumerate() {
                if let V::Percent(percent) = v {
                    if p.and_then(|i| boxes[i].content_size(axis == 0))
                        .and_then(|basis| BoxStyle::percentage(percent, basis, 0.))
                        .is_none()
                    {
                        gap("layout.percentage-limit");
                    }
                }
            }
        }
    }
    let mut depths = vec![0; boxes.len()];
    let mut colours = vec![false; boxes.len()];
    let mut path = Vec::new();
    for (i, (style, kids)) in boxes.iter().zip(children).enumerate() {
        let in_row = parent(i).is_some_and(|p| {
            let s = &boxes[p].style;
            s.display == Display::Flex && s.flex_direction == FlexDirection::Row
        });
        if style.style.display == Display::Block
            && style.style.align_content != 0
            && (kids.visible > 0 || repeated[i])
        {
            gap("layout.block-content-alignment");
        }
        if !(linked && !repeated[i] && !kids.needs_subtree) {
            if style.style.display == Display::Flex
                && style.style.align == crate::style_ir::Align::Baseline
                && (kids.visible > 0 || repeated[i])
            {
                gap("layout.baseline-subtree");
            }
            if (style.style.display == Display::Flex && style.style.justify != 0
                || style.style.align_content != 0)
                && (kids.visible != 0 || repeated[i])
            {
                gap("layout.alignment-subtree");
            }
            if style.style.display == Display::Flex
                && style.style.wrap != 0
                && (kids.visible != 0 || repeated[i])
            {
                gap("layout.wrap-subtree");
            }
            style.gaps(&kids, repeated[i], in_row, |key| {
                if key == "layout.flex-min-content" && kids.unbounded_text_block {
                    gap("layout.intrinsic-text-wrap");
                }
                gap(key);
            });
        } else {
            // Beyond 2^23 raw units, a binary32 ulp consumes at least one layout unit.
            // A subtraction and distribution can then lose the comparison allowance.
            let large = kids.size >= 1 << 23
                || style
                    .content_size(style.style.flex_direction == FlexDirection::Row)
                    .is_some_and(|n| n >= 1 << 23);
            if kids.visible > 3 || large {
                style.gaps(&kids, repeated[i], in_row, |key| {
                    if key == "layout.flex-shrink" {
                        if kids.visible > 3 {
                            gap("layout.flex-prefix");
                        }
                        if large {
                            gap("layout.flex-share-range");
                        }
                    }
                });
            }
        }
        // Validation has already established an acyclic parent chain. Cache
        // each depth once, including when parents follow children on the wire.
        let mut at = Some(i);
        while let Some(j) = at.filter(|&j| depths[j] == 0) {
            path.push(j);
            at = parent(j);
        }
        let mut depth = at.map_or(0, |j| depths[j]);
        while let Some(j) = path.pop() {
            depth += 1;
            depths[j] = depth;
            colours[j] = boxes[j]
                .literal_colour
                .unwrap_or_else(|| parent(j).is_some_and(|p| colours[p]));
        }
        if !colours[i]
            && style
                .style
                .painted_border()
                .iter()
                .zip(style.style.border_style)
                .any(|(&width, kind)| width > 0. && kind != 3)
        {
            gap("paint.border-current-colour");
        }
        if depths[i] > MAX_LAYOUT_DEPTH {
            gap("layout.depth");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether an admitted box and the solver's box, built from the rules translation
    /// installs on every node, size padding and borders alike.
    fn one_box(admitted: &ComputedStyle) -> bool {
        let mut solved = ComputedStyle::default();
        let initial = StyleRule::initial_content_box();
        let StyleOperand::Implied(v) = initial.operand else {
            return false;
        };
        solved.apply(initial.property, v, 16 * 64).unwrap();
        admitted.border_box == solved.border_box && !solved.border_box
    }

    fn admitted() -> ComputedStyle {
        let kind = BoxKind {
            plain_text: false,
            text: false,
            button: false,
            control: false,
            field: false,
            image: false,
        };
        BoxStyle::inspect(kind, true, core::iter::empty(), |_| {}).style
    }

    /// The one item rule: which children a selected job lays out.
    #[test]
    fn the_item_rule_selects_plain_boxes_rows_of_text_and_a_sole_text_block() {
        let plain = admitted();
        let mut sized = admitted();
        sized.width = V::Length(64);
        let item = |style, text, plain_text| Item {
            style,
            text,
            button: false,
            plain_text,
        };
        let text = item(&plain, true, true);
        // A box, a text in a row, the sole text of a block.
        assert!(job_item(
            false,
            true,
            false,
            item(&plain, false, false),
            false,
            None
        ));
        assert!(job_item(true, false, false, text, false, None));
        assert!(job_item(false, true, true, text, false, None));
        // A text beside siblings in a block or column, a sized text.
        assert!(!job_item(false, true, false, text, false, None));
        assert!(!job_item(false, false, true, text, false, None));
        assert!(!job_item(
            true,
            false,
            false,
            item(&sized, true, true),
            false,
            None
        ));
        // A sized block of one text in a row; without a width, or with a box inside, not.
        assert!(job_item(
            true,
            false,
            false,
            item(&sized, false, false),
            true,
            Some(text)
        ));
        assert!(!job_item(
            true,
            false,
            false,
            item(&plain, false, false),
            true,
            Some(text)
        ));
        let inner = item(&plain, false, false);
        assert!(!job_item(
            true,
            false,
            false,
            item(&sized, false, false),
            true,
            Some(inner)
        ));
        assert!(!job_item(
            true,
            false,
            false,
            item(&sized, false, false),
            true,
            None
        ));
    }

    #[test]
    fn admission_and_translation_start_from_one_box() {
        assert!(one_box(&admitted()));
    }

    /// Seed: the solver's own default (border-box) standing in for admission's box.
    #[test]
    fn a_box_other_than_the_translated_one_is_refused() {
        assert!(!one_box(&ComputedStyle::default()));
    }
}
