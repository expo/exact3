use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;

enum Stage {
    Clear,
    Intrinsic,
    Band,
    Layout,
    Receive,
    Export,
}
type Assumption = (U, Option<ExclusionSpaceId>, bool);

pub(super) struct Child {
    node: NodeKey,
    stage: Stage,
    space: ConstraintSpace,
    m: LayoutSides,
    strut: MarginStrut,
    bfc: bool,
    float: bool,
    adjoins: bool,
    clearance: Option<U>,
    /// The box clears a float on its side, whether or not it moves.
    clears: bool,
    base: U,
    y: U,
    x: U,
    scan: usize,
    l: U,
    r: U,
    next: Option<U>,
    required: U,
    preferred: Option<U>,
    inline_limits: [U; 2],
    probe_height: U,
    assumed: Option<Assumption>,
    attempts: usize,
    export_origin: LayoutPoint,
    exports: Vec<ExclusionRect>,
    /// The box's inline alignment and whether it is safe (CSS Box
    /// Alignment 3 §6.1); none for `normal` and `stretch`.
    justify: Option<(Justify, bool)>,
}
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Justify {
    Start,
    Center,
    End,
}
/// The inline alignment rules, linked only by a frame built with them
/// (`BlockFrame::with_block_alignment`).
pub(crate) struct Alignment {
    pub(crate) block: fn(&BoxStyle, &BoxStyle) -> Option<(Justify, bool)>,
    /// The static-position rectangle of a positioned child, given the
    /// parent's inner inline size.
    /// A positioned box between two inline insets is aligned in its
    /// inset-modified containing block, which this rule does not do: it is
    /// refused by name.
    pub(crate) positioned:
        fn(&BoxStyle, &BoxStyle, U) -> Result<Option<StaticPositionRect>, LayoutRefusal>,
    /// The inline start offset of an aligned box from its spare space.
    pub(crate) offset: fn((Justify, bool), U, U) -> U,
}
pub(crate) static ALIGNMENT: Alignment = Alignment {
    block: block_justify,
    positioned: |child, parent, width| {
        let Some(align) = positioned_justify(child, parent) else {
            return Ok(None);
        };
        Ok(Some(StaticPositionRect {
            size: LayoutSize { width, height: Z },
            align: [align, StaticAlignment::Near],
        }))
    },
    offset: |(justify, safe), start, spare| match justify {
        _ if safe && spare < Z => start,
        Justify::Center => start + U::from_raw(spare.raw() / 2),
        Justify::End => start + spare,
        Justify::Start => start,
    },
};
/// Whether a box asks its block container for an inline position, or a
/// positioned box for a block-axis one: a frame without the alignment rules
/// refuses it by name.
#[inline(never)]
pub fn requests_alignment(child: &BoxStyle, parent: &BoxStyle) -> bool {
    let plain = |a: GridAlignment| {
        matches!(
            a,
            GridAlignment::Standard(AlignSelf::Auto | AlignSelf::Normal | AlignSelf::Stretch)
        )
    };
    !plain(child.grid_item.justify_self)
        || !plain(parent.grid_container.justify_items)
        || positioned(child) && !plain(child.grid_item.align_self)
}
/// `justify-self` of an in-flow block-level box, `auto` taking its parent's
/// `justify-items`, in the parent's inline direction. An aligned box fits its
/// content; auto inline margins then place it instead of the alignment, and
/// `baseline` falls back to `start`.
fn block_justify(child: &BoxStyle, parent: &BoxStyle) -> Option<(Justify, bool)> {
    if positioned(child) || child.float != FloatSide::None {
        return None;
    }
    resolve_justify(child, parent)
}
fn resolve_justify(child: &BoxStyle, parent: &BoxStyle) -> Option<(Justify, bool)> {
    use GridAlignment as G;
    let alignment = resolved_alignment(child, parent);
    let physical = usize::from(parent.writing.mode.is_vertical());
    let parent_rev = parent.writing.reversed_physical_axes()[physical];
    let child_rev = child.writing.reversed_physical_axes()[physical];
    let same = parent_rev == child_rev;
    let flip = |edge: bool| if edge { Justify::Start } else { Justify::End };
    Some(match alignment {
        G::Standard(a) | G::Safe(a) => (
            match a {
                AlignSelf::Start | AlignSelf::FlexStart | AlignSelf::Baseline => Justify::Start,
                AlignSelf::End | AlignSelf::FlexEnd | AlignSelf::LastBaseline => Justify::End,
                AlignSelf::Center => Justify::Center,
                _ => return None,
            },
            matches!(alignment, G::Safe(_)),
        ),
        G::SelfStart { safe } => (flip(same), safe),
        G::SelfEnd { safe } => (flip(!same), safe),
        G::Left { safe } => (flip(!parent_rev), safe),
        G::Right { safe } => (flip(parent_rev), safe),
    })
}
/// The physical inline alignment of an absolutely positioned box in its
/// static parent's content box: its `justify-self`, `auto` taking that
/// parent's `justify-items`. The pinned browser reads `left` and `right` as
/// the parent's start and end for such a box, and holds an overflowing box
/// at the start only for a `safe` in the box's own `justify-self`, not for
/// one its parent's `justify-items` supplies.
fn positioned_justify(child: &BoxStyle, parent: &BoxStyle) -> Option<StaticAlignment> {
    let rtl = parent.writing.direction == Direction::Rtl;
    let own = child.grid_item.justify_self != GridAlignment::Standard(AlignSelf::Auto);
    let (edge, safe) = match resolve_justify(child, parent)? {
        (_, safe) if is_left(child, parent) => (Justify::Start, safe),
        (_, safe) if is_right(child, parent) => (Justify::End, safe),
        edge => edge,
    };
    let safe = safe && own;
    use StaticAlignment as A;
    Some(match (edge, rtl, safe) {
        (Justify::Center, false, true) => A::SafeCenterNear,
        (Justify::Center, true, true) => A::SafeCenterFar,
        (Justify::Center, ..) => A::Center,
        (Justify::Start, false, _) => A::Near,
        (Justify::Start, true, _) => A::Far,
        (Justify::End, false, true) => A::SafeFar,
        (Justify::End, true, true) => A::SafeNear,
        (Justify::End, false, false) => A::Far,
        (Justify::End, true, false) => A::Near,
    })
}
fn resolved_alignment(child: &BoxStyle, parent: &BoxStyle) -> GridAlignment {
    let own = child.grid_item.justify_self;
    if own == GridAlignment::Standard(AlignSelf::Auto) {
        parent.grid_container.justify_items
    } else {
        own
    }
}
fn is_left(child: &BoxStyle, parent: &BoxStyle) -> bool {
    matches!(
        resolved_alignment(child, parent),
        GridAlignment::Left { .. }
    )
}
fn is_right(child: &BoxStyle, parent: &BoxStyle) -> bool {
    matches!(
        resolved_alignment(child, parent),
        GridAlignment::Right { .. }
    )
}
/// Whether a block carries an alignment: its own or its parent's inline
/// alignment, a block-axis `align-self` or a `text-align` other than start.
/// Read only by a development frame that leaves out the rule that such a
/// block's margins adjoin as any block's do.
fn aligned(s: &BoxStyle, text: &TextStyle, justify: Option<(Justify, bool)>) -> bool {
    justify.is_some()
        || !matches!(
            s.grid_item.align_self,
            GridAlignment::Standard(AlignSelf::Auto | AlignSelf::Normal | AlignSelf::Stretch)
        )
        || text.text_align != TextAlign::Start
}
impl Child {
    pub fn new(
        f: &MeasuredBlockFrame,
        ctx: &StepContext<'_>,
        node: NodeKey,
    ) -> Result<Self, UnitDiagnostic> {
        let s = ctx.tree.style(node);
        let mut space = f.child_space(ctx, node);
        let parent_style = ctx.tree.style(ctx.node);
        let parent_writing = parent_style.writing;
        let m = block_margins(s, space.percent_basis[0], ctx.tree.calc_table())?;
        let lm = logical::LogicalMargins::from_physical(parent_writing, m);
        let float = s.float != FloatSide::None;
        let strut = if float {
            MarginStrut::default()
        } else {
            margin(f.pending, lm.block_start)
        };
        let adjoins = f.adjoins && !float;
        let base = f.cursor();
        let y = if adjoins { base } else { base + sum(strut) };
        let justify = f.justify.and_then(|rules| (rules.block)(s, parent_style));
        let orthogonal = logical::is_orthogonal(parent_writing, s.writing);
        // Replaced elements, orthogonal flows, and measured controls have an independent flow box.
        let bfc = separate(s)
            || orthogonal
            || ctx.tree.has_measured_leaf(node)
            || !f.applies(BlockRule::AlignedBlockMargins)
                && aligned(s, ctx.tree.text_style(node), justify);
        space.new_formatting_context = bfc;
        let need_metrics = float || justify.is_some() || !f.rects().is_empty();
        let (required, preferred, inline_limits, probe_height) = if need_metrics && !orthogonal {
            let mut measure = space.clone();
            measure.available[0] = Available::MaxContent;
            let metrics = Metrics::new(s, &measure, ctx.tree.calc_table())?;
            let width = metrics.size[0];
            (
                width.unwrap_or(metrics.min[0]),
                width,
                [metrics.clamp(0, U::MIN), metrics.clamp(0, U::MAX)],
                metrics.size[1].unwrap_or(Z),
            )
        } else {
            (Z, None, [Z, U::MAX], Z)
        };
        Ok(Self {
            node,
            stage: Stage::Clear,
            space,
            m,
            strut,
            bfc,
            float,
            adjoins,
            clearance: None,
            clears: false,
            base,
            y,
            x: Z,
            scan: 0,
            l: Z,
            r: Z,
            next: None,
            required,
            preferred,
            inline_limits,
            probe_height,
            assumed: None,
            attempts: 0,
            export_origin: LayoutPoint::default(),
            exports: vec![],
            justify,
        })
    }
    fn reset_band(&mut self, f: &MeasuredBlockFrame) {
        self.scan = 0;
        self.l = f.metrics.start.x;
        self.r = self.l + f.metrics.inner(0).unwrap_or(U::MAX);
        self.next = None;
        self.stage = Stage::Band;
    }
    /// CSS 2 §10.3.3: auto inline margins share the space the band leaves,
    /// never below zero, and the offset runs from the container's
    /// inline-start edge, the right one when its direction is rtl.
    fn inline_offset(&self, f: &MeasuredBlockFrame, ctx: &StepContext<'_>, width: U) -> U {
        let s = ctx.tree.style(self.node);
        let parent_writing = ctx.tree.style(ctx.node).writing;
        let rtl = parent_writing.direction == Direction::Rtl
            && f.applies(BlockRule::RightToLeftPlacement);
        if f.metrics.inner(0).is_none() {
            return self.x;
        }
        let [[lo_idx, hi_idx], _] = logical::axis_side_indices(parent_writing);
        let lm = logical::LogicalMargins::from_physical(parent_writing, self.m);
        let auto = |i: usize| s.margin[i] == LengthValue::Auto;
        let (start, end, start_auto, end_auto) = if rtl {
            (lm.inline_high, lm.inline_low, auto(hi_idx), auto(lo_idx))
        } else {
            (lm.inline_low, lm.inline_high, auto(lo_idx), auto(hi_idx))
        };
        let spare = self.r - self.l - width - start - end;
        let start = match (start_auto, end_auto, self.justify) {
            (true, true, _) => U::from_raw(spare.raw() / 2).max(Z),
            (true, false, _) => spare.max(Z),
            (false, false, Some(justify)) => match f.justify {
                Some(rules) => (rules.offset)(justify, start, spare),
                None => start,
            },
            _ => start,
        };
        if rtl {
            // A box narrower than its padding, borders and gutters keeps its
            // inline-end content edge where those edges put it, left of the
            // clamped content box (CSS 2 §10.3.3 measures from that edge).
            let end = match f.metrics.size[0] {
                Some(w) if w < f.metrics.edges[0] && self.r == self.l => {
                    self.l + w - f.metrics.edges[0]
                }
                _ => self.r,
            };
            end - start - width
        } else {
            self.l + start
        }
    }
    fn answer(&mut self, f: &mut MeasuredBlockFrame, ctx: &StepContext<'_>) -> FrameStep {
        let FrameAnswer::Layout(id) = ctx.child.unwrap().expect("completed block child answer")
        else {
            unreachable!()
        };
        let (
            frag_size,
            frag_bfc_block_offset,
            frag_exclusions_out,
            frag_self_collapsing,
            frag_proof,
            frag_baselines,
            frag_end_margin_strut,
        ) = ctx.arena.with(id, |frag| {
            (
                frag.size,
                frag.bfc_block_offset,
                frag.exclusions_out,
                frag.self_collapsing,
                frag.proof,
                frag.baselines,
                frag.end_margin_strut,
            )
        });
        let style = ctx.tree.style(self.node);
        let parent_writing = ctx.tree.style(ctx.node).writing;
        let lm = logical::LogicalMargins::from_physical(parent_writing, self.m);
        let [child_inline, child_block] = logical::logical_size(parent_writing, frag_size);
        let has_rects = !f.rects().is_empty();
        if self.bfc && child_block > self.probe_height && has_rects {
            let origin = f.origin();
            let y = origin.y + self.y - if self.float { lm.block_start } else { Z };
            let outer_height = if self.float {
                child_block + lm.block_start + lm.block_end
            } else {
                child_block
            };
            let bottom = y + outer_height.max(U::from_raw(1));
            #[cfg(debug_assertions)]
            {
                f.exclusion_visits += 1;
            }
            let ex = f.extras.as_deref_mut().unwrap();
            while ex.indexed_edges < ex.rects.len() {
                let rect = ex.rects[ex.indexed_edges];
                ex.exclusion_bands.add(rect);
                ex.indexed_edges += 1;
            }
            let bands = &ex.exclusion_bands;
            let [bl, br] = bands.edges(y, bottom);
            let mut new_l = f.metrics.start.x;
            let mut new_r = new_l + f.metrics.inner(0).unwrap_or(U::MAX);
            if let Some(l) = bl {
                new_l = new_l.max(l - origin.x);
            }
            if let Some(r) = br {
                new_r = new_r.min(r - origin.x);
            }
            self.probe_height = child_block;
            if new_l != self.l || new_r != self.r {
                self.reset_band(f);
                return FrameStep::Continue;
            }
            if bl.is_some() || br.is_some() {
                self.next = bands
                    .next_bottom(y)
                    .map(|end| end - origin.y + if self.float { lm.block_start } else { Z });
            }
        }
        // CSS 2 §9.5: an independent formatting context's used border box
        // fits beside the floats or moves below them; a leaf may answer
        // wider than its minimum, so the band is checked again.
        let band = (self.r - self.l - lm.inline_low - lm.inline_high).max(Z);
        if self.bfc && !self.float && child_inline > band && has_rects {
            if let Some(next) = self.next {
                self.required = self.required.max(child_inline);
                self.y = next;
                self.reset_band(f);
                return FrameStep::Continue;
            }
        }
        let origin = f.origin();
        let mut lead = sum(self.strut);
        if !self.bfc && self.assumed.is_none() {
            lead = frag_bfc_block_offset.unwrap_or(lead)
        }
        let mut offset = if self.bfc {
            self.y
        } else if self.adjoins {
            self.base
        } else if self.assumed.is_some() {
            frag_bfc_block_offset.expect("resolved float placement") - origin.y
        } else {
            (self.base + lead).max(self.clearance.unwrap_or(U::MIN))
        };
        if !self.bfc {
            if let (Some(floor), Some(at)) = (f.space.clearance_floor, f.space.bfc_offset) {
                offset = offset.max(floor - at.y);
            }
        }
        if !self.bfc && has_rects {
            let empty_leaf = ctx.tree.children(self.node).is_empty()
                && ctx.tree.text(self.node).is_empty()
                && !ctx.tree.has_measured_leaf(self.node);
            if !empty_leaf {
                let produced = (origin.y + offset, frag_exclusions_out, frag_self_collapsing);
                if self.assumed != Some(produced) {
                    self.attempts += 1;
                    let bands = f
                        .extras
                        .as_deref()
                        .map_or(0, |e| e.rects.len().saturating_mul(2))
                        + 1;
                    let limit = bands + 2;
                    debug_assert!(self.attempts < limit, "float layout did not converge");
                    if self.attempts < limit {
                        if self.adjoins && self.assumed.is_none() {
                            f.resolved_leading = lead
                        }
                        self.assumed = Some(produced);
                        self.space.bfc_offset = Some(point(origin.x + self.x, produced.0));
                        self.stage = Stage::Layout;
                        return FrameStep::Continue;
                    }
                }
            }
        }
        let x = if self.float {
            self.x
        } else {
            self.inline_offset(f, ctx, child_inline)
        };
        let p = point(x, offset);
        let mut visual = p;
        if style.position == Position::Relative {
            let basis = f.child_percent_basis();
            let calc = ctx.tree.calc_table();
            let shift = match relative_offset(style.inset, basis, parent_writing, calc) {
                Ok(shift) => shift,
                Err(error) => return error.into(),
            };
            visual = translate(p, logical::physical_shift_to_logical(parent_writing, shift));
        }
        f.place(ctx, id, visual);
        let parent_padding = f.metrics.padding;
        if !parent_writing.mode.is_vertical() {
            if let Some(scroll) = f.scroll_content_mut() {
                let margin = if frag_self_collapsing && !self.float {
                    LayoutSides {
                        top: Z,
                        bottom: Z,
                        ..self.m
                    }
                } else {
                    self.m
                };
                scroll.include_flow(
                    p,
                    frag_size,
                    margin,
                    parent_padding,
                    parent_writing.reversed_physical_axes(),
                );
            }
        }
        f.width = f
            .width
            .max(self.x + child_inline + lm.inline_high - f.metrics.start.x);
        if self.float {
            let rect = LayoutRect {
                x: origin.x + p.x - lm.inline_low,
                y: origin.y + p.y - lm.block_start,
                width: (child_inline + lm.inline_low + lm.inline_high).max(Z),
                height: (child_block + lm.block_start + lm.block_end).max(Z),
            };
            let ex = f.extras();
            let side = if left(style.float, parent_writing.direction) {
                FloatSide::Left
            } else {
                FloatSide::Right
            };
            let side_idx = usize::from(side != FloatSide::Left);
            let bottom = rect.y + rect.height;
            ex.clear_bottom[side_idx] =
                Some(ex.clear_bottom[side_idx].map_or(bottom, |b| b.max(bottom)));
            ex.rects.push(ExclusionRect { rect, side });
            ex.float_bottom = ex.float_bottom.max(rect.y + rect.height - origin.y);
            ex.float_top = Some(rect.y - origin.y);
            ex.dirty_exclusions = true;
        } else {
            if f.independent {
                let inner_w = f.metrics.inner(0).unwrap_or(Z);
                let left_edge = f.metrics.start.x;
                f.independent = ctx.arena.with(id, |frag| {
                    super::resume::child_placed_ok(frag, style, self.m, x, inner_w, left_edge)
                });
            }
            f.measured &= frag_proof != HeightProof::Unproved;
            let last = super::alignment_baseline(style.display, frag_baselines);
            if !logical::is_orthogonal(parent_writing, style.writing) {
                f.baseline(frag_baselines.first, last, visual.y);
            }
            // A self-collapsing box that clears a float, moved or not, ends
            // the collapse at its border edge (the pinned browser's margins
            // seeds 10142 and 10374).
            let cleared = self.clearance.is_some() || self.clears;
            if frag_self_collapsing && !cleared {
                f.pending = margin(join(self.strut, frag_end_margin_strut), lm.block_end);
                if self.adjoins {
                    f.leading = f.pending;
                    f.resolved_leading = sum(f.leading);
                }
            } else {
                if self.adjoins && self.assumed.is_none() {
                    f.resolved_leading = lead;
                }
                f.has_content = true;
                f.adjoins = false;
                // A self-collapsing box with clearance has its border edge at
                // the clearance. The margins collapsed through it (its own top
                // and its descendants') are measured back from that edge, and
                // they and its bottom margin follow it collapsed together
                // (CSS 2 §8.3.1; the pinned browser's cleared-empty-block
                // controls and margins seed 10094).
                f.cleared_end_margin = frag_self_collapsing && cleared;
                f.cursor = f
                    .cursor
                    .add_unit(offset - self.base)
                    .add_unit(child_block)
                    .sub_unit(if f.cleared_end_margin {
                        sum(frag_end_margin_strut)
                    } else {
                        Z
                    });
                f.pending = margin(frag_end_margin_strut, lm.block_end);
            }
            if !self.bfc && frag_exclusions_out != self.space.exclusions {
                if let Some(e) = frag_exclusions_out {
                    self.exports = ctx.arena.exclusions(e).rects.into_vec();
                    self.scan = if self.space.exclusions.is_some() {
                        f.rects().len()
                    } else {
                        0
                    };
                    self.export_origin = translate(origin, p);
                    self.stage = Stage::Export;
                    return FrameStep::Continue;
                }
            }
        }
        f.phase = Phase::Children;
        FrameStep::Continue
    }
    pub fn step(&mut self, f: &mut MeasuredBlockFrame, ctx: &StepContext<'_>) -> FrameStep {
        let s = ctx.tree.style(self.node);
        let parent_writing = ctx.tree.style(ctx.node).writing;
        let orthogonal = logical::is_orthogonal(parent_writing, s.writing);
        let lm = logical::LogicalMargins::from_physical(parent_writing, self.m);
        let origin = f.origin();
        match self.stage {
            Stage::Clear => {
                if !self.float && self.justify.is_none() && f.rects().is_empty() {
                    self.l = f.metrics.start.x;
                    self.r = self.l + f.metrics.inner(0).unwrap_or(U::MAX);
                    let available = (self.r - self.l - lm.inline_low - lm.inline_high).max(Z);
                    if !orthogonal && matches!(self.space.available[0], Available::Definite(_)) {
                        self.space.available[0] = Available::Definite(available);
                    } else if orthogonal
                        && matches!(
                            resolved_alignment(s, ctx.tree.style(ctx.node)),
                            GridAlignment::Standard(AlignSelf::Stretch)
                        )
                        && s.size[1] == LengthValue::Auto
                    {
                        let [[lo_idx, hi_idx], _] = logical::axis_side_indices(parent_writing);
                        if s.margin[lo_idx] != LengthValue::Auto
                            && s.margin[hi_idx] != LengthValue::Auto
                        {
                            self.space.fixed[1] = Some((available, Definite(true)));
                        }
                    }
                    self.x = self.l + lm.inline_low;
                    if !self.bfc {
                        self.space.exclusions = f.exclusion_id(ctx);
                        self.space.clearance_floor = f.space.clearance_floor;
                        self.space.margin_strut = self.strut;
                    }
                    self.stage = Stage::Receive;
                    return f.ask_box(ctx, self.node, self.space.clone());
                }
                if s.clear != ClearSide::None {
                    if let Some(ex) = f.extras.as_deref() {
                        let clear_left = clears(s.clear, true, parent_writing.direction);
                        let clear_right = clears(s.clear, false, parent_writing.direction);
                        for (want, max_bottom) in [
                            (clear_left, ex.clear_bottom[0]),
                            (clear_right, ex.clear_bottom[1]),
                        ] {
                            if want {
                                if let Some(abs_bottom) = max_bottom {
                                    self.clears = true;
                                    let bottom = abs_bottom - origin.y;
                                    if bottom > self.y {
                                        self.clearance =
                                            Some(self.clearance.map_or(bottom, |v| v.max(bottom)));
                                    }
                                }
                            }
                        }
                    }
                }
                if let Some(clear) = self.clearance {
                    self.y = clear;
                    self.adjoins = false;
                }
                if self.float {
                    let float_top = f.extras.as_deref().and_then(|e| e.float_top);
                    self.y = (self.base + if f.adjoins { Z } else { sum(f.pending) })
                        .max(self.clearance.unwrap_or(U::MIN))
                        .max(float_top.unwrap_or(U::MIN))
                        + lm.block_start;
                }
                // A normal in-flow box takes the free band's width. Its
                // own used border box decides whether it has to move down.
                // A float and an aligned box fit their content.
                if (self.float || self.justify.is_some()) && self.preferred.is_none() && !orthogonal
                {
                    self.stage = Stage::Intrinsic;
                    return f.ask_intrinsic(ctx, self.node);
                }
                self.reset_band(f);
            }
            Stage::Intrinsic => {
                let v = match ctx.child.unwrap().unwrap() {
                    FrameAnswer::Intrinsic(v) => v,
                    FrameAnswer::Layout(id) => {
                        let inline_sz = ctx.arena.with(id, |frag| {
                            logical::logical_size(parent_writing, frag.size)[0]
                        });
                        MinMaxSizes {
                            min_content: inline_sz,
                            max_content: inline_sz,
                        }
                    }
                };
                let [min, max] = self.inline_limits;
                self.required = v.min_content.clamp(min, max);
                self.preferred = Some(v.max_content.clamp(min, max));
                self.reset_band(f)
            }
            Stage::Band => {
                if self.bfc && !f.rects().is_empty() {
                    // One query of the interval index: the innermost float
                    // edges over the box's block extent, and the next float
                    // bottom below its top when a float narrows the band.
                    let y = origin.y + self.y - if self.float { lm.block_start } else { Z };
                    let outer_height = if self.float {
                        self.probe_height + lm.block_start + lm.block_end
                    } else {
                        self.probe_height
                    };
                    let bottom = y + outer_height.max(U::from_raw(1));
                    #[cfg(debug_assertions)]
                    {
                        f.exclusion_visits += 1;
                    }
                    let ex = f.extras.as_deref_mut().unwrap();
                    if ex.indexed_edges < ex.rects.len() {
                        let end = (ex.indexed_edges + 16).min(ex.rects.len());
                        for i in ex.indexed_edges..end {
                            ex.exclusion_bands.add(ex.rects[i]);
                        }
                        ex.indexed_edges = end;
                        if ex.indexed_edges < ex.rects.len() {
                            return FrameStep::Continue;
                        }
                    }
                    let bands = &ex.exclusion_bands;
                    let [l, r] = bands.edges(y, bottom);
                    if let Some(l) = l {
                        self.l = self.l.max(l - origin.x);
                    }
                    if let Some(r) = r {
                        self.r = self.r.min(r - origin.x);
                    }
                    if l.is_some() || r.is_some() {
                        self.next = bands.next_bottom(y).map(|end| {
                            end - origin.y + if self.float { lm.block_start } else { Z }
                        });
                    }
                }
                let available = (self.r - self.l - lm.inline_low - lm.inline_high).max(Z);
                if self.required > available {
                    if let Some(next) = self.next {
                        self.y = next;
                        self.reset_band(f);
                        return FrameStep::Continue;
                    }
                }
                let has_kw = s.size[0].is_intrinsic_keyword()
                    || s.min_size[0].is_intrinsic_keyword()
                    || s.max_size[0].is_intrinsic_keyword();
                let fits = self.float || self.justify.is_some();
                let width = if fits && !has_kw && !orthogonal {
                    self.preferred
                        .unwrap_or(Z)
                        .min(available)
                        .max(self.required)
                } else {
                    available
                };
                if !orthogonal && fits && s.size[0] == LengthValue::Auto && !has_kw {
                    self.space.fixed[0] = Some((width, Definite(true)))
                }
                if orthogonal
                    && matches!(
                        resolved_alignment(s, ctx.tree.style(ctx.node)),
                        GridAlignment::Standard(AlignSelf::Stretch)
                    )
                    && s.size[1] == LengthValue::Auto
                {
                    let [[lo_idx, hi_idx], _] = logical::axis_side_indices(parent_writing);
                    if s.margin[lo_idx] != LengthValue::Auto
                        && s.margin[hi_idx] != LengthValue::Auto
                    {
                        self.space.fixed[1] = Some((available, Definite(true)));
                    }
                }
                if !orthogonal
                    && (self.float || matches!(self.space.available[0], Available::Definite(_)))
                {
                    self.space.available[0] = Available::Definite(width);
                }
                let right_float = self.float && !left(s.float, parent_writing.direction);
                self.x = if right_float {
                    self.r
                        - lm.inline_high
                        - self
                            .preferred
                            .unwrap_or(width)
                            .min(width)
                            .max(self.required)
                } else {
                    self.l + lm.inline_low
                };
                if !self.bfc {
                    let empty_leaf = !f.rects().is_empty()
                        && ctx.tree.children(self.node).is_empty()
                        && ctx.tree.text(self.node).is_empty()
                        && !ctx.tree.has_measured_leaf(self.node);
                    self.space.exclusions = if empty_leaf {
                        None
                    } else {
                        f.exclusion_id(ctx)
                    };
                    self.space.clearance_floor = if let Some(clearance) = self.clearance {
                        Some((origin.y + clearance).max(f.space.clearance_floor.unwrap_or(U::MIN)))
                    } else {
                        f.space.clearance_floor
                    };
                    self.space.margin_strut = if self.clearance.is_some() {
                        margin(MarginStrut::default(), lm.block_start)
                    } else {
                        self.strut
                    };
                }
                self.stage = Stage::Layout
            }
            Stage::Layout => {
                self.stage = Stage::Receive;
                return f.ask_box(ctx, self.node, self.space.clone());
            }
            Stage::Receive => return self.answer(f, ctx),
            Stage::Export => {
                if let Some(mut e) = self.exports.get(self.scan).copied() {
                    self.scan += 1;
                    if self.space.exclusions.is_none() {
                        let p = self.export_origin;
                        e.rect.x = e.rect.x + p.x;
                        e.rect.y = e.rect.y + p.y;
                    }
                    let ex = f.extras();
                    ex.float_bottom = ex.float_bottom.max(e.rect.y + e.rect.height - origin.y);
                    ex.float_top = Some(ex.float_top.unwrap_or(U::MIN).max(e.rect.y - origin.y));
                    let side_idx = usize::from(e.side != FloatSide::Left);
                    let bottom = e.rect.y + e.rect.height;
                    ex.clear_bottom[side_idx] =
                        Some(ex.clear_bottom[side_idx].map_or(bottom, |b| b.max(bottom)));
                    ex.rects.push(e);
                    ex.dirty_exclusions = true;
                } else {
                    f.phase = Phase::Children;
                }
            }
        }
        FrameStep::Continue
    }
}

#[cfg(all(test, debug_assertions))]
mod work_seed {
    use super::*;
    use alloc::rc::Rc;

    /// Restarts a linear scan of every exclusion at each band probe, as a
    /// scan without the interval index would.
    struct Rescan {
        frame: BlockFrame,
        seeded: bool,
    }

    impl SolverFrame for Rescan {
        fn step(&mut self, ctx: &mut StepContext<'_>, budget: &mut Budget) -> FrameStep {
            let held = budget.remaining.saturating_sub(1);
            budget.remaining -= held;
            let probing = matches!(self.frame.flow.phase, Phase::Flow)
                && self
                    .frame
                    .flow
                    .child
                    .as_ref()
                    .is_some_and(|c| c.bfc && matches!(c.stage, Stage::Band));
            if self.seeded && probing {
                let mut visits = 0u32;
                for e in self.frame.flow.rects() {
                    core::hint::black_box(e.rect);
                    visits += 1;
                }
                self.frame.flow.exclusion_visits += visits;
            }
            let step = self.frame.step(ctx, budget);
            budget.remaining += held;
            step
        }
    }

    fn leaf() -> LeafMetrics {
        let px = |v: i32| U::from_raw(v * 64);
        LeafMetrics {
            size: [px(80), px(10)],
            has_natural_size: true,
            contributions: [
                MinMaxSizes {
                    min_content: px(20),
                    max_content: px(80),
                },
                MinMaxSizes {
                    min_content: px(10),
                    max_content: px(10),
                },
            ],
            ratio: None,
            baseline: None,
        }
    }

    /// Exclusion probes of `n` stacked floats followed by `n` measured blocks
    /// too wide to sit beside them.
    fn probes(n: usize, seeded: bool) -> (u32, U) {
        let px = |v: f32| LengthValue::Px(v);
        let mut tree = SimpleTree::default();
        let root = tree.insert(
            None,
            BoxStyle {
                display: Display::Block,
                size: [px(100.), LengthValue::Auto],
                ..Default::default()
            },
        );
        for _ in 0..n {
            let float = BoxStyle {
                display: Display::Block,
                float: FloatSide::Left,
                size: [px(60.), px(10.)],
                ..Default::default()
            };
            tree.insert(Some(root), float);
        }
        for _ in 0..n {
            let node = tree.insert(
                Some(root),
                BoxStyle {
                    display: Display::Block,
                    ..Default::default()
                },
            );
            tree.set_measured_leaf(node, tree.epoch(node), Some(Rc::new(leaf())))
                .unwrap();
        }
        let mut registry = SolverRegistry::new(block_factory);
        registry.register_measured_leaves();
        let registry = registry.with_configured_factory(move |q| {
            let frame = BlockFrame::new(&q.kind);
            let rescan = Rescan { frame, seeded };
            (q.solver == Solver::Block).then(|| Ok(Box::new(rescan) as Box<dyn SolverFrame>))
        });
        let releases = LayoutReleases::default();
        let mut job = releases.job(1, 1, tree, registry);
        let available = [
            Available::Definite(U::from_raw(100 * 64)),
            Available::MaxContent,
        ];
        job.start(
            root,
            ConstraintSpace::root(available, EnvRevision(1)),
            Solver::Block,
        )
        .unwrap();
        let mut visits = 0;
        loop {
            let mut budget = Budget::new(8);
            let poll = job.step(&mut budget);
            visits += budget.layout_work.exclusion_visits;
            match poll {
                Poll::Done(accepted) => {
                    return (visits, job.arena().get(accepted.root).size.height);
                }
                Poll::Yielded => (),
                other => panic!("{other:?}"),
            }
        }
    }

    /// Each float and each measured block probes the index at most twice,
    /// and the first block once more for each float bottom it passes:
    /// at most 5n probes for n floats and n blocks, at two sizes eightfold
    /// apart. Rescanning every rectangle at each probe is refused.
    #[test]
    fn band_probes_are_linear_in_floats_and_measured_blocks() {
        for n in [8, 64] {
            let start = std::time::Instant::now();
            let (visits, height) = probes(n, false);
            println!(
                "{n} floats and blocks: {visits} probes, {:?}",
                start.elapsed()
            );
            // The blocks stack below the floats.
            assert_eq!(height, U::from_raw((10 * n + 10 * n) as i32 * 64));
            let bound = 5 * n as u32;
            assert!(visits <= bound, "{n}: {visits} > {bound}");
            let (seeded, _) = probes(n, true);
            println!("{n} floats and blocks, rescanned: {seeded} probes");
            assert!(seeded > bound, "{n}: seed {seeded} within {bound}");
        }
    }
}
