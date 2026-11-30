//! What admission reads of a plan's boxes before a session is built: declarations a
//! box cannot carry, parents that cannot hold children, borders without a colour and
//! the depth limit. Which geometry a box takes is the solvers' question, not admission's.
use crate::style_ir::{ComputedStyle, StyleOperand, StylePropId as P, StyleRule, StyleValue as V};

#[derive(Default)]
pub struct BoxStyle {
    style: ComputedStyle,
    pub text: bool,
    pub button: bool,
    leaf: bool,
    literal_colour: Option<bool>,
    /// Sides with a represented colour of their own.
    pub fixed_border_colours: u8,
    /// A button whose caption the host centres: a native button, or a button box
    /// that keeps a native face.
    captioned: bool,
    /// Declares a direction, or a text alignment.
    directed: bool,
    aligned: bool,
}

pub struct BindingUse<'a> {
    pub name: &'a str,
    pub style: Option<(P, Option<V>)>,
    /// Whether this box, text or paint declaration can change after mount.
    pub computed: Option<bool>,
    pub text: bool,
    /// The declaration is authored, not a default the compiler wrote.
    pub written: bool,
}
pub struct BoxKind {
    pub plain_text: bool,
    pub text: bool,
    pub button: bool,
    pub button_box: bool,
    pub control: bool,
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
            button: kind.button,
            captioned: kind.button || kind.button_box,
            ..Self::default()
        };
        let initial = StyleRule::initial_content_box();
        if let StyleOperand::Implied(v) = initial.operand {
            result.apply(initial.property, v);
        }
        let mut styles = alloc::collections::BTreeMap::new();
        for b in bindings {
            if let Some(computed) = b.computed {
                if styles
                    .insert(b.name, computed)
                    .is_some_and(|old| old || computed)
                {
                    gap("style-binding.duplicate-computed".into());
                }
            }
            if let Some((p, v)) = b.style {
                if p == P::COLOR {
                    result.literal_colour = Some(matches!(v, Some(V::Color(_))));
                }
                result.aligned |= p == P::TEXT_ALIGN && b.written;
                result.directed |= p == P::DIRECTION;
                // A button box with no native face is a plain box: its caption is its own.
                if p == P::APPEARANCE && kind.button_box && v == Some(V::Keyword(2)) {
                    result.captioned = false;
                }
                if let Some(v) = v {
                    result.apply(p, v);
                    if let Some(key) = p.admission_gap(v, kind.control && !kind.button) {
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
        // The solvers lay out in sixty-fourths: a border between two of them is
        // painted at a width no box is laid out with.
        if result
            .style
            .painted_border()
            .iter()
            .any(|&v| (v * 64.) != (v * 64.) as i32 as f32 || v >= i32::MAX as f32 / 64.)
        {
            gap("layout.border-width-grid".into());
        }
        result
    }

    pub fn apply(&mut self, property: P, value: V) {
        self.style.apply_box(property, value);
    }

    pub fn sized_image(&self) -> bool {
        matches!(self.style.width, V::Length(_)) && matches!(self.style.height, V::Length(_))
    }
}

/// The buttons whose caption the core would align wrongly. The host centres a
/// button's caption unless the button declares its own direction or alignment; the
/// core resolves a direction the button inherits to its start.
pub fn caption_gaps(
    boxes: &[BoxStyle],
    layout_parent: impl Fn(usize) -> Option<usize>,
    mut gap: impl FnMut(usize),
) {
    for (id, b) in boxes.iter().enumerate() {
        if !b.captioned || b.directed || b.aligned {
            continue;
        }
        let holds_text = (0..boxes.len()).any(|t| boxes[t].text && layout_parent(t) == Some(id));
        let mut at = layout_parent(id);
        for _ in 0..=super::MAX_LAYOUT_DEPTH {
            let Some(j) = at else { break };
            if boxes[j].directed {
                if holds_text {
                    gap(id);
                }
                break;
            }
            at = layout_parent(j);
        }
    }
}

/// The positioned boxes the scene cannot order. A positioned box paints above the
/// unpositioned boxes of its stacking context, and the scene orders a box among its
/// siblings only: under a parent that is neither a root nor positioned, a later box
/// outside that parent would paint over it.
pub fn paint_gaps(
    boxes: &[BoxStyle],
    layout_parent: impl Fn(usize) -> Option<usize>,
    mut gap: impl FnMut(usize),
) {
    for (node, b) in boxes.iter().enumerate() {
        if !b.style.relative {
            continue;
        }
        if let Some(p) = layout_parent(node) {
            if layout_parent(p).is_some() && !boxes[p].style.relative {
                gap(node);
            }
        }
    }
}

/// The boxes a solver refuses, where the plan states them, under the key the
/// solver's refusal carries across the seam: a grid with more in-flow children than
/// the grid solver has tracks, and an absolutely positioned box with its own
/// block-axis alignment in a block, which no block frame aligns. Children a region
/// repeats are counted when they are made, by the solver.
pub fn solver_gaps(
    boxes: &[BoxStyle],
    layout_parent: impl Fn(usize) -> Option<usize>,
    mut gap: impl FnMut(&'static str),
) {
    use super::{driver::LayoutRefusalKey as Key, GRID_TRACK_LIMIT};
    use crate::style_ir::Display;
    let mut in_flow = alloc::vec![0usize; boxes.len()];
    for (node, b) in boxes.iter().enumerate() {
        let parent = layout_parent(node);
        let absolute = b.style.position == 2;
        if let Some(p) = parent.filter(|_| !absolute && b.style.display != Display::None) {
            in_flow[p] += 1;
        }
        // Automatic, normal and stretch ask for no alignment.
        let aligned = !matches!(b.style.align_self, 0 | 1 | 7);
        let in_block = parent.is_none_or(|p| boxes[p].style.display == Display::Block);
        if absolute && aligned && in_block {
            gap(Key::PositionedBlockAlignment.key());
        }
    }
    for (node, b) in boxes.iter().enumerate() {
        if b.style.display == Display::Grid && in_flow[node] > GRID_TRACK_LIMIT {
            gap(Key::GridTrackLimit.key());
        }
    }
}

/// Check a validated acyclic tree, including parents with repeated children.
pub fn tree_gaps(
    boxes: &[BoxStyle],
    parent: impl Fn(usize) -> Option<usize>,
    repeated_parents: impl Iterator<Item = usize>,
    role_paint: bool,
    mut gap: impl FnMut(&str),
) {
    use super::MAX_LAYOUT_DEPTH;
    use alloc::{vec, vec::Vec};
    for id in repeated_parents {
        if boxes[id].leaf {
            gap("regions.container");
        }
    }
    for (node, _) in boxes.iter().enumerate() {
        if let Some(i) = parent(node) {
            if boxes[i].leaf {
                gap("nodes.parent.non-container");
            }
        }
    }
    let mut depths = vec![0; boxes.len()];
    let mut colours = if role_paint {
        Vec::new()
    } else {
        vec![false; boxes.len()]
    };
    let mut path = Vec::new();
    for (i, style) in boxes.iter().enumerate() {
        let mut at = Some(i);
        while let Some(j) = at.filter(|&j| depths[j] == 0) {
            path.push(j);
            at = parent(j);
        }
        let mut depth = at.map_or(0, |j| depths[j]);
        while let Some(j) = path.pop() {
            depth += 1;
            depths[j] = depth;
            if !role_paint {
                colours[j] = boxes[j]
                    .literal_colour
                    .unwrap_or_else(|| parent(j).is_some_and(|p| colours[p]));
            }
        }
        if !role_paint
            && !colours[i]
            && style
                .style
                .painted_border()
                .iter()
                .zip(style.style.border_style)
                .enumerate()
                .any(|(side, (&width, kind))| {
                    width > 0. && kind != 3 && style.fixed_border_colours & (1 << side) == 0
                })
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
    use alloc::{vec, vec::Vec};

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
            button_box: false,
            control: false,
            field: false,
            image: false,
        };
        BoxStyle::inspect(kind, true, core::iter::empty(), |_| {}).style
    }

    fn solver_keys(
        boxes: &[BoxStyle],
        parent: impl Fn(usize) -> Option<usize>,
    ) -> Vec<&'static str> {
        let mut keys = Vec::new();
        solver_gaps(boxes, parent, |key| keys.push(key));
        keys
    }

    fn boxed(declared: &[(P, V)]) -> BoxStyle {
        let mut b = BoxStyle::default();
        declared.iter().for_each(|&(p, v)| b.apply(p, v));
        b
    }

    #[test]
    fn a_grid_past_the_track_limit_is_refused_at_admission_by_the_solvers_key() {
        use crate::style_ir::Display;
        let limit = crate::layout_seam::GRID_TRACK_LIMIT;
        let grid = |children: usize| {
            let mut boxes = vec![boxed(&[(P::DISPLAY, V::Display(Display::Grid))])];
            boxes.extend((0..children).map(|_| boxed(&[])));
            solver_keys(&boxes, |node| (node != 0).then_some(0))
        };
        assert_eq!(grid(limit), Vec::<&str>::new());
        assert_eq!(grid(limit + 1), ["layout.grid-track-limit"]);
        // A block of as many children has no tracks to run out of.
        let mut block = vec![boxed(&[])];
        block.extend((0..=limit).map(|_| boxed(&[])));
        assert!(solver_keys(&block, |node| (node != 0).then_some(0)).is_empty());
    }

    #[test]
    fn a_positioned_boxs_own_alignment_in_a_block_is_refused_at_admission() {
        use crate::style_ir::Display;
        let end = [(P::POSITION, V::Keyword(2)), (P::ALIGN_SELF, V::Keyword(3))];
        let within = |parent: &[(P, V)], child: &[(P, V)]| {
            let boxes = [boxed(parent), boxed(child)];
            solver_keys(&boxes, |node| (node != 0).then_some(0))
        };
        assert_eq!(within(&[], &end), ["layout.positioned-block-alignment"]);
        // A flex container aligns its positioned children itself.
        let flex = [(P::DISPLAY, V::Display(Display::Flex))];
        assert!(within(&flex, &end).is_empty());
        // In flow, or with no alignment of its own, a box asks a block for nothing.
        assert!(within(&[], &[(P::ALIGN_SELF, V::Keyword(3))]).is_empty());
        assert!(within(&[], &[(P::POSITION, V::Keyword(2))]).is_empty());
    }

    #[test]
    fn admission_and_translation_start_from_one_box() {
        assert!(one_box(&admitted()));
    }

    #[test]
    fn a_box_other_than_the_translated_one_is_refused() {
        assert!(!one_box(&ComputedStyle::default()));
    }
}
