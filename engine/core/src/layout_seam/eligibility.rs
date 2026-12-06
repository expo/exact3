//! What admission reads of a plan's boxes before a session is built: declarations a
//! box cannot carry, parents that cannot hold children, borders without a colour and
//! the depth limit. Which geometry a box takes is the solvers' question, not admission's.
use crate::style_ir::{ComputedStyle, StyleOperand, StylePropId as P, StyleRule, StyleValue as V};

#[derive(Default)]
pub struct BoxStyle {
    style: ComputedStyle,
    pub text: bool,
    pub button: bool,
    image: bool,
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
    computed_block_offset: bool,
    computed_limit: bool,
    /// A size, margin, padding or border that can change after mount: a root carrying
    /// one cannot be proven to keep the viewport's geometry.
    computed_root_edge: bool,
    grid_columns: Option<u32>,
}

pub struct BindingUse<'a> {
    pub name: &'a str,
    pub style: Option<(P, Option<V>)>,
    /// Whether this box, text or paint declaration can change after mount.
    pub computed: Option<bool>,
    pub computed_block_offset: bool,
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
    pub metadata: bool,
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
            // A Head carries metadata, not boxes: nothing is laid out or painted under it.
            leaf: kind.text || kind.image || kind.metadata,
            text: kind.text,
            button: kind.button,
            image: kind.image,
            captioned: kind.button || kind.button_box,
            ..Self::default()
        };
        let initial = StyleRule::initial_content_box();
        if let StyleOperand::Implied(v) = initial.operand {
            result.apply(initial.property, v);
        }
        let mut styles = alloc::collections::BTreeMap::new();
        for b in bindings {
            result.computed_block_offset |= b.computed_block_offset;
            if let Some(computed) = b.computed {
                if styles
                    .insert(b.name, computed)
                    .is_some_and(|old| old || computed)
                {
                    gap("style-binding.duplicate-computed".into());
                }
            }
            if let Some((p, v)) = b.style {
                result.computed_limit |= p.limit().is_some() && b.computed == Some(true);
                result.computed_root_edge |= b.computed == Some(true) && viewport_edge(p);
                if p == P::COLOR {
                    result.literal_colour = Some(matches!(v, Some(V::Color(_) | V::ColorPair(_))));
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
        if kind.metadata {
            result.style.display = crate::style_ir::Display::None;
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
        if let (P::GRID_COLUMNS, V::GridColumns(id)) = (property, value) {
            self.grid_columns = Some(id);
        }
        if matches!(property, P::TOP | P::RIGHT | P::BOTTOM | P::LEFT) {
            self.style.insets[usize::from(property.0 - P::TOP.0)] = value;
        }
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
pub enum PositionedGap {
    PaintOrder,
    ViewportGeometry { constrained: bool },
}

pub fn paint_gaps(
    boxes: &[BoxStyle],
    layout_parent: impl Fn(usize) -> Option<usize>,
    mut gap: impl FnMut(usize, PositionedGap),
) {
    for (node, b) in boxes.iter().enumerate() {
        if !b.style.relative {
            continue;
        }
        let geometry = viewport_containing_block(boxes, node, &layout_parent);
        if matches!(
            geometry,
            Some(PositionedGap::ViewportGeometry { constrained: true })
        ) || layout_parent(node)
            .is_some_and(|p| layout_parent(p).is_some() && !boxes[p].style.relative)
        {
            gap(node, geometry.unwrap_or(PositionedGap::PaintOrder));
        }
    }
}

/// The declarations the viewport geometry test reads of a root.
fn viewport_edge(p: P) -> bool {
    matches!(p, P::WIDTH | P::HEIGHT | P::PADDING | P::BORDER)
        || p.margin_side().is_some()
        || p.padding_side().is_some()
        || p.border_width_side().is_some()
        || p.border_style_side().is_some()
}

/// The solvers use the viewport for an absolute box with no positioned ancestor.
/// The current engine uses the document root. This gap is geometry, independent
/// of the ranks the scene can express for either layout.
fn viewport_containing_block(
    boxes: &[BoxStyle],
    node: usize,
    parent: impl Fn(usize) -> Option<usize>,
) -> Option<PositionedGap> {
    if boxes[node].style.position != 2 {
        return None;
    }
    let mut at = parent(node);
    for _ in 0..=super::MAX_LAYOUT_DEPTH {
        let id = at?;
        let root = &boxes[id];
        let style = &root.style;
        if style.relative {
            return None;
        }
        at = parent(id);
        if at.is_none() {
            // An edge or limit that can change after mount cannot be proven to keep
            // the viewport's geometry, even along a chain of only children.
            let constrained =
                root.computed_limit || root.computed_root_edge || style.limits != [[V::Auto; 2]; 2];
            let viewport = !constrained
                && style.width == V::Percent(10_000)
                && style.height == V::Percent(10_000)
                && style.margin == [V::Length(0); 4]
                && style.padding == [V::Length(0); 4]
                && style.painted_border() == [0.; 4];
            return (!viewport).then_some(PositionedGap::ViewportGeometry { constrained });
        }
    }
    None
}

/// The boxes a solver refuses, where the plan states them, under the key the
/// solver's refusal carries across the seam: a grid whose auto-placement exceeds an
/// axis's track limit, and an absolutely positioned box with its own
/// block-axis alignment in a block, which no block frame aligns. Children a region
/// repeats are counted when they are made, by the solver.
pub fn solver_gaps(
    boxes: &[BoxStyle],
    layout_parent: impl Fn(usize) -> Option<usize>,
    grid_columns: impl Fn(u32) -> Option<usize>,
    mut gap: impl FnMut(&'static str),
) {
    use super::driver::LayoutRefusalKey as Key;
    use crate::style_ir::Display;
    let mut in_flow = alloc::vec![0usize; boxes.len()];
    for (node, b) in boxes.iter().enumerate() {
        let parent = layout_parent(node);
        let absolute = b.style.position == 2;
        if b.style.position == 1
            && b.computed_block_offset
            && parent.is_some_and(|p| boxes[p].style.height == V::Auto)
        {
            gap("layout.positioned-percent-block-offset");
        }
        if let Some(p) = parent.filter(|_| !absolute && b.style.display != Display::None) {
            in_flow[p] += 1;
        }
        // Automatic, normal and stretch ask for no alignment.
        let aligned = !matches!(b.style.align_self, 0 | 1 | 7);
        let in_block = parent.is_none_or(|p| boxes[p].style.display == Display::Block);
        if absolute && aligned && in_block {
            gap(Key::PositionedBlockAlignment.key());
        }
        if b.image
            && !(definite_axis(boxes, &layout_parent, node, false)
                && definite_axis(boxes, &layout_parent, node, true))
        {
            gap("layout.image-intrinsics");
        }
    }
    for (node, b) in boxes.iter().enumerate() {
        if b.style.display == Display::Grid {
            // The admitted grid subset auto-flows in rows and can declare columns.
            let columns = b.grid_columns.and_then(&grid_columns).unwrap_or(0);
            if grid_track_limit(in_flow[node], [columns, 0], 0) {
                gap(Key::GridTrackLimit.key());
            }
        }
    }
}

fn definite_axis(
    boxes: &[BoxStyle],
    layout_parent: &impl Fn(usize) -> Option<usize>,
    node: usize,
    vertical: bool,
) -> bool {
    let mut at = node;
    for _ in 0..=super::MAX_LAYOUT_DEPTH {
        let style = &boxes[at].style;
        let size = if vertical { style.height } else { style.width };
        if matches!(size, V::Length(_)) {
            return true;
        }
        let (a, b) = if vertical {
            (style.insets[0], style.insets[2])
        } else {
            (style.insets[3], style.insets[1])
        };
        let positioned_fill = style.position == 2
            && matches!(a, V::Length(_) | V::Percent(_))
            && matches!(b, V::Length(_) | V::Percent(_));
        if positioned_fill {
            let mut cb = layout_parent(at);
            for _ in 0..=super::MAX_LAYOUT_DEPTH {
                let Some(p) = cb else {
                    return true;
                };
                if boxes[p].style.relative {
                    at = p;
                    break;
                }
                cb = layout_parent(p);
            }
            if cb.is_some() {
                continue;
            }
            return false;
        }
        if matches!(size, V::Percent(_)) {
            let Some(parent) = layout_parent(at) else {
                return true;
            };
            at = parent;
            continue;
        }
        return false;
    }
    false
}

fn grid_track_limit(children: usize, mut tracks: [usize; 2], minor: usize) -> bool {
    if children != 0 {
        tracks[minor] = tracks[minor].max(1);
        tracks[1 - minor] = tracks[1 - minor].max(children.div_ceil(tracks[minor]));
    }
    tracks
        .into_iter()
        .any(|count| count > super::GRID_TRACK_LIMIT)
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
        solved.apply(initial.property, v, 16.0).unwrap();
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
            metadata: false,
        };
        BoxStyle::inspect(kind, true, core::iter::empty(), |_| {}).style
    }

    fn solver_keys(
        boxes: &[BoxStyle],
        parent: impl Fn(usize) -> Option<usize>,
    ) -> Vec<&'static str> {
        let mut keys = Vec::new();
        solver_gaps(boxes, parent, |_| None, |key| keys.push(key));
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
    fn auto_placement_wraps_on_the_explicit_tracks_of_the_minor_axis() {
        let limit = super::super::GRID_TRACK_LIMIT;
        for (tracks, minor) in [([2, 0], 0), ([0, 2], 1)] {
            assert!(!grid_track_limit(limit * 2, tracks, minor));
            assert!(grid_track_limit(limit * 2 + 1, tracks, minor));
        }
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
