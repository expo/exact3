//! Which solver questions an admitted tree can issue.
use crate::style_ir::{ComputedStyle, Display, FlexDirection, StylePropId as P, StyleValue as V};

#[derive(Default)]
pub struct BoxStyle {
    style: ComputedStyle,
    inset: bool,
    pub text: bool,
    pub button: bool,
    leaf: bool,
}

pub struct BindingUse<'a> {
    pub name: &'a str,
    pub style: Option<(P, Option<V>)>,
    pub edge: Option<(P, usize)>,
    pub text: bool,
}
pub struct BoxKind {
    pub text: bool,
    pub button: bool,
    pub control: bool,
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
            button: kind.button,
            ..Self::default()
        };
        let mut edges = Edges::default();
        let mut styles = alloc::collections::BTreeMap::new();
        for b in bindings {
            let value = b.style.and_then(|(_, v)| v);
            if let Some((p, v)) = b.style {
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
                    // The current engine resolves a percentage in binary32 and treats one
                    // against an automatic size as automatic; the core's are fixed-point.
                    if matches!(v, V::Percent(_)) {
                        gap("layout.percentage".into());
                    }
                    // With no border style, which the core does not carry, the current
                    // engine draws and sizes no border.
                    if p == P::BORDER && v != V::Length(0) {
                        gap("layout.border-without-style".into());
                    }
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
            if let Some((p, side)) = b.edge {
                edges.set(p, side, b.name, value);
            }
        }
        if kind.image && !result.sized_image() {
            gap("layout.image-intrinsics".into());
        }
        for key in edges.nonuniform() {
            gap(alloc::format!("nonuniform.{key}"));
        }
        result
    }
}
impl BoxStyle {
    pub fn apply(&mut self, property: P, value: V) {
        match (property, value) {
            (P::SHRINK, V::Factor(bits)) => self.style.shrink_bits = bits,
            (P::WIDTH, v) => self.style.width = v,
            (P::HEIGHT, v) => self.style.height = v,
            (P::DISPLAY, V::Display(v)) => self.style.display = v,
            (P::FLEX_DIRECTION, V::FlexDirection(v)) => self.style.flex_direction = v,
            (P::ALIGN, V::Align(v)) => self.style.align = v,
            (P::GAP, v) => self.style.gap = v,
            (P::PADDING | P::BORDER, v) => self.inset |= v != V::Length(0),
            _ => {}
        }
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

/// Uniform edge groups in the small solver. Absent sides have the initial zero length.
#[derive(Default)]
pub struct Edges<'a>(
    alloc::collections::BTreeMap<P, (alloc::vec::Vec<Option<V>>, alloc::vec::Vec<&'a str>)>,
);
impl<'a> Edges<'a> {
    pub fn set(&mut self, property: P, side: usize, key: &'a str, value: Option<V>) {
        let count = if property == P::GAP { 2 } else { 4 };
        let group = self
            .0
            .entry(property)
            .or_insert_with(|| (alloc::vec![Some(V::Length(0)); count], Default::default()));
        group.0[side] = value;
        group.1.push(key);
    }
    pub fn nonuniform(self) -> impl Iterator<Item = &'a str> {
        self.0
            .into_values()
            .filter_map(|(values, keys)| {
                let mut known = values.into_iter().flatten();
                known
                    .next()
                    .is_some_and(|v| known.any(|other| other != v))
                    .then_some(keys)
            })
            .flatten()
    }
}

#[derive(Default)]
pub struct Children {
    visible: i64,
    size: i64,
    unknown: bool,
    intrinsic_min: bool,
}

impl Children {
    pub fn add(&mut self, parent: &BoxStyle, child: &BoxStyle) {
        if child.style.display == Display::None {
            return;
        }

        self.visible += 1;
        match child.main_size(parent.style.flex_direction) {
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
        if !self.button
            && !indefinite
            && style.display == Display::Flex
            && (kids.visible > 0 || repeated)
        {
            let fits = !repeated
                && match (self.main_size(style.flex_direction), style.gap) {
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

/// Check a validated acyclic tree, including parents with repeated children.
pub fn tree_gaps(
    boxes: &[BoxStyle],
    parent: impl Fn(usize) -> Option<usize>,
    repeated_parents: impl Iterator<Item = usize>,
    mut gap: impl FnMut(&str),
) {
    use super::MAX_LAYOUT_DEPTH;
    use alloc::{vec, vec::Vec};
    let mut children: Vec<_> = (0..boxes.len()).map(|_| Children::default()).collect();
    let mut contains = vec![false; boxes.len()];
    for i in (0..boxes.len()).filter_map(&parent) {
        contains[i] = true;
    }
    let mut repeated = vec![false; boxes.len()];
    for id in repeated_parents {
        repeated[id] = true;
        if boxes[id].leaf {
            gap("regions.container");
        }
    }
    for (node, child) in boxes.iter().enumerate() {
        if let Some(i) = parent(node) {
            if boxes[i].leaf {
                gap("nodes.parent.non-container");
            }
            // The current engine gives a hidden box's descendants empty frames.
            if boxes[i].style.display == Display::None {
                gap("layout.hidden-subtree");
            }
            children[i].add(&boxes[i], child);
            if child.style.display != Display::None && child.style.shrink() != 0. {
                children[i].intrinsic_min |=
                    !child.button && (child.text || contains[node] || repeated[node]);
            }
        }
    }
    let mut depths = vec![0; boxes.len()];
    let mut path = Vec::new();
    for (i, (style, kids)) in boxes.iter().zip(children).enumerate() {
        let in_row = parent(i).is_some_and(|p| {
            let s = &boxes[p].style;
            s.display == Display::Flex && s.flex_direction == FlexDirection::Row
        });
        style.gaps(&kids, repeated[i], in_row, &mut gap);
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
        }
        if depths[i] > MAX_LAYOUT_DEPTH {
            gap("layout.depth");
        }
    }
}
