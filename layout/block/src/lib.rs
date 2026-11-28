//! Resumable block and inline formatting (LLP 1186).
#![forbid(unsafe_code)]
mod bands;
mod button;
mod clamp;
mod content_alignment;
mod flow;
mod geometry;
mod inline;
mod line_output;
#[cfg(all(test, debug_assertions))]
mod overflow_seed;
mod position;
pub mod positioned;
mod shaper;

pub use button::{button_fits, configure_button_content, ButtonFrame};
pub use clamp::{ClampFrame, ClampSizes};
use exact_layout::*;
pub use flow::requests_alignment;
use flow::Child;
pub use geometry::Metrics as BlockMetrics;
use geometry::*;
pub use geometry::{is_inline, positioned, sides, solver};
/// The published line records, read and cut by the columns crate.
pub mod lines {
    pub use super::line_output::{cut_lines, line_boxes, line_inline_extents};
}
use inline::InlineStep;
use positioned::{PositionedBox, PositionedStep};
use std::{
    collections::{BTreeSet, VecDeque},
    rc::Rc,
};

pub fn block_factory(
    _: NodeKey,
    kind: &QuestionKind,
) -> Result<Box<dyn SolverFrame>, LayoutRefusal> {
    let writing = match kind {
        QuestionKind::Layout(s) | QuestionKind::Measure(s) => s.writing,
        QuestionKind::Intrinsic(i) => i.writing,
    };
    if writing.mode != WritingMode::HorizontalTb {
        return Err(LayoutRefusal::UnsupportedWritingMode);
    }
    Ok(Box::new(BlockFrame::new(kind)))
}
pub fn register_block(registry: &mut SolverRegistry) {
    registry.block = block_factory;
}

/// Block flow without inline formatting: a product whose plan lays out no
/// text registers this and links none of the text crates. A box with text
/// or inline content is refused as `UnlinkedSolver("inline")`.
pub fn block_factory_without_inline(
    _: NodeKey,
    kind: &QuestionKind,
) -> Result<Box<dyn SolverFrame>, LayoutRefusal> {
    let writing = match kind {
        QuestionKind::Layout(s) | QuestionKind::Measure(s) => s.writing,
        QuestionKind::Intrinsic(i) => i.writing,
    };
    if writing.mode != WritingMode::HorizontalTb {
        return Err(LayoutRefusal::UnsupportedWritingMode);
    }
    Ok(Box::new(BlockFrame::without_inline(kind)))
}

/// The inline formatting phase of one run of inline content, linked only by
/// a frame built with it.
pub(crate) trait InlinePhase {
    fn step(
        &mut self,
        f: &mut BlockFrame,
        ctx: &StepContext<'_>,
        budget: &mut Budget,
    ) -> InlineStep;
}

/// Starts the inline phase of a run: its block-start point, the box whose
/// own text it is, and whether the question is intrinsic.
type InlineEntry = fn(&StepContext<'_>, LayoutPoint, Option<NodeKey>, bool) -> Box<dyn InlinePhase>;

enum Phase {
    Init,
    Children,
    MaxMeasure,
    NaturalWidth,
    Inline,
    Flow,
    Intrinsic(NodeKey),
    AlignContent,
    Position,
    Publish,
    Release,
}
enum FlowChild {
    Box(NodeKey),
    Text(NodeKey),
    Advanced,
    End,
}
struct Bubble {
    fragment: Rc<Fragment>,
    offset: LayoutPoint,
    index: usize,
}
/// Optional line policies supplied by the plan that links them.
pub type BandResolver = fn(
    &[ExclusionRect],
    LayoutPoint,
    LayoutUnit,
    LayoutUnit,
    LayoutUnit,
) -> Vec<(LayoutUnit, LayoutUnit)>;
pub struct BlockFrame {
    shape_bands: Option<BandResolver>,
    /// The text crates' balance policy, held opaquely: the frame's type
    /// names nothing of the text crates.
    balance: Option<Box<dyn std::any::Any>>,
    /// The inline phase; none in a frame built without inline formatting.
    inline: Option<InlineEntry>,
    font_services: Option<Box<dyn Shaper>>,
    kind: QuestionKind,
    space: ConstraintSpace,
    metrics: Metrics,
    phase: Phase,
    index: usize,
    /// display: contents children being walked, with the next index in each.
    walk: Vec<(NodeKey, usize)>,
    child: Option<Child>,
    paragraph: Option<Box<dyn InlinePhase>>,
    /// Inline alignment of block-level and positioned children, when built in.
    justify: Option<&'static flow::Alignment>,
    arena: Option<FragmentArena>,
    refs: Vec<FragmentId>,
    root: Option<FragmentId>,
    owned_exclusions: Option<ExclusionSpaceId>,
    dirty_exclusions: bool,
    rects: Vec<ExclusionRect>,
    band_edges: BTreeSet<U>,
    indexed_edges: usize,
    /// The exclusions indexed by block interval, for independent boxes.
    exclusion_bands: bands::Bands,
    /// Exclusion probes of independent boxes: one per index query, one per
    /// rectangle a linear scan would read.
    #[cfg(debug_assertions)]
    exclusion_visits: u32,
    #[cfg(debug_assertions)]
    exclusion_reported: u32,
    children: Vec<PlacedChild>,
    pending_oof: VecDeque<OutOfFlow>,
    exported: Vec<OutOfFlow>,
    position: Option<PositionedBox>,
    bubbles: VecDeque<Bubble>,
    cursor: LayoutSum,
    leading: MarginStrut,
    resolved_leading: U,
    pending: MarginStrut,
    cleared_end_margin: bool,
    adjoins: bool,
    separate: bool,
    has_content: bool,
    own_text: bool,
    width: U,
    height: U,
    float_bottom: U,
    float_top: Option<U>,
    baselines: Baselines,
    intrinsics: MinMaxSizes,
    lines: Vec<u8>,
    alignment: content_alignment::Alignment,
    overflow: LayoutRect,
    scroll_content: Option<ScrollContent>,
    #[cfg(debug_assertions)]
    unused_overflow_folds: u32,
    measured: bool,
    /// Records translated by content alignment, counted where each moves.
    #[cfg(debug_assertions)]
    aligned_records: u32,
}
impl BlockFrame {
    pub fn new(kind: &QuestionKind) -> Self {
        let mut frame = Self::without_inline(kind);
        frame.inline = Some(inline::paragraph);
        frame
    }
    /// A frame that refuses inline content: it links no text crate.
    pub fn without_inline(kind: &QuestionKind) -> Self {
        let space = match kind {
            QuestionKind::Intrinsic(i) => ConstraintSpace {
                writing: i.writing,
                env: i.env,
                percent_basis: i.percent_basis,
                fixed: [None, i.definite_block.map(|v| (v, Definite(true)))],
                ignore_own_size: [i.ignore_preferred_inline_size, false],
                ignore_own_bounds: [i.ignore_inline_bounds, false],
                ..Default::default()
            },
            QuestionKind::Layout(s) | QuestionKind::Measure(s) => s.clone(),
        };
        Self {
            justify: None,
            shape_bands: None,
            balance: None,
            inline: None,
            font_services: None,
            kind: kind.clone(),
            space,
            metrics: Metrics::default(),
            phase: Phase::Init,
            index: 0,
            walk: vec![],
            child: None,
            paragraph: None,
            arena: None,
            refs: vec![],
            root: None,
            owned_exclusions: None,
            dirty_exclusions: false,
            rects: vec![],
            band_edges: BTreeSet::new(),
            indexed_edges: 0,
            exclusion_bands: bands::Bands::default(),
            #[cfg(debug_assertions)]
            exclusion_visits: 0,
            #[cfg(debug_assertions)]
            exclusion_reported: 0,
            children: vec![],
            pending_oof: VecDeque::new(),
            exported: vec![],
            position: None,
            bubbles: VecDeque::new(),
            cursor: LayoutSum::ZERO,
            leading: MarginStrut::default(),
            resolved_leading: Z,
            pending: MarginStrut::default(),
            cleared_end_margin: false,
            adjoins: false,
            separate: false,
            has_content: false,
            own_text: false,
            width: Z,
            height: Z,
            float_bottom: Z,
            float_top: None,
            baselines: Baselines::default(),
            intrinsics: MinMaxSizes::default(),
            lines: vec![],
            alignment: content_alignment::Alignment::default(),
            overflow: LayoutRect::default(),
            scroll_content: None,
            #[cfg(debug_assertions)]
            unused_overflow_folds: 0,
            measured: true,
            #[cfg(debug_assertions)]
            aligned_records: 0,
        }
    }
    /// Metrics, fallback, segmentation and capabilities for this frame's host.
    /// Glyph requests still cross the job's ticketed batch boundary.
    pub fn with_font_services(mut self, host: Box<dyn Shaper>) -> Self {
        self.font_services = Some(host);
        self
    }
    /// Aligns block-level and absolutely positioned children inline from
    /// `justify-self` and `justify-items` (CSS Box Alignment 3 §6.1). A frame
    /// built without it refuses such a child as `UnlinkedSolver("block alignment")`.
    pub fn with_block_alignment(mut self) -> Self {
        self.justify = Some(&flow::ALIGNMENT);
        self
    }
    pub fn with_inline_policies(
        mut self,
        bands: Option<BandResolver>,
        balance: Option<exact_text::lines::BalancePolicy>,
    ) -> Self {
        self.shape_bands = bands;
        self.balance = balance.map(|policy| Box::new(policy) as Box<dyn std::any::Any>);
        self
    }
    fn intrinsic(&self) -> bool {
        matches!(self.kind, QuestionKind::Intrinsic(_))
    }
    fn origin(&self) -> LayoutPoint {
        self.space.bfc_offset.unwrap_or_default()
    }
    fn cursor(&self) -> U {
        self.cursor.saturate_to_unit()
    }
    fn hold(&mut self, ctx: &StepContext<'_>, id: FragmentId) {
        ctx.arena.retain(id);
        self.refs.push(id);
    }
    fn child_percent_basis(&self) -> [Option<U>; 2] {
        [
            self.metrics.inner(0),
            if self.column_content() {
                self.space.percent_basis[1]
            } else {
                self.metrics.inner(1).filter(|_| self.metrics.definite[1])
            },
        ]
    }
    fn column_content(&self) -> bool {
        self.space
            .fragmentainer
            .is_some_and(|offer| offer.break_rules == BreakRules::COLUMN_CONTENT)
    }
    fn child_space(&self, ctx: &StepContext<'_>, n: NodeKey) -> ConstraintSpace {
        let basis = self.child_percent_basis();
        ConstraintSpace {
            available: [
                basis[0].map_or(self.space.available[0], Available::Definite),
                basis[1].map_or(Available::MaxContent, Available::Definite),
            ],
            percent_basis: basis,
            writing: ctx.tree.style(n).writing,
            env: self.space.env,
            ..Default::default()
        }
    }
    fn ask_box(&self, ctx: &StepContext<'_>, node: NodeKey, space: ConstraintSpace) -> FrameStep {
        let kind = if matches!(self.kind, QuestionKind::Measure(_)) {
            QuestionKind::Measure(space)
        } else {
            QuestionKind::Layout(space)
        };
        FrameStep::Ask(Question {
            node,
            solver: solver(ctx.tree.style(node)),
            kind,
        })
    }
    fn ask_intrinsic(&self, ctx: &StepContext<'_>, node: NodeKey) -> FrameStep {
        Self::intrinsic_question(ctx, node, &self.child_space(ctx, node))
    }
    fn intrinsic_question(
        ctx: &StepContext<'_>,
        node: NodeKey,
        space: &ConstraintSpace,
    ) -> FrameStep {
        FrameStep::Ask(Question {
            node,
            solver: solver(ctx.tree.style(node)),
            kind: QuestionKind::Intrinsic(IntrinsicInput {
                writing: space.writing,
                epoch: ctx.tree.epoch(node),
                env: space.env,
                percent_basis: space.normalize(ctx.tree.deps(node)).percent_basis,
                definite_block: space.fixed[1].filter(|v| v.1 .0).map(|v| v.0),
                ignore_preferred_inline_size: space.ignore_own_size[0],
                ignore_inline_bounds: space.ignore_own_bounds[0],
            }),
        })
    }
    fn exclusion_id(&mut self, ctx: &StepContext<'_>) -> Option<ExclusionSpaceId> {
        if self.dirty_exclusions {
            if let Some(id) = self.owned_exclusions.take() {
                ctx.arena.release_exclusions(id)
            }
            self.owned_exclusions = ctx.arena.intern_exclusions(ExclusionSpace {
                rects: self.rects.clone().into(),
            });
            self.dirty_exclusions = false;
        }
        self.owned_exclusions.or(self.space.exclusions)
    }
    fn place(&mut self, ctx: &StepContext<'_>, id: FragmentId, offset: LayoutPoint) {
        let f = ctx.arena.get(id);
        self.children.push(PlacedChild {
            fragment: id,
            offset,
        });
        let style = ctx.tree.style(f.node);
        let r = f.overflow_for_parent(style);
        if let Some(scroll) = &mut self.scroll_content {
            let owner = ctx.tree.style(ctx.node);
            let port = owner.scrollport(LayoutSize {
                width: self.metrics.used(0, self.width),
                height: self.height,
            });
            let axes = [owner.writing.reversed_physical_axes(), [false; 2]];
            if positioned(style) {
                scroll.include_positioned(r, offset, f.size, port, axes);
            } else {
                scroll.include_in_flow(r, offset, port, axes);
            }
        }
        // One accumulator a contribution: a scroll container publishes its
        // scroll bounds, any other box its overflow rectangle.
        if self.scroll_content.is_none() && has_scrollable_area(r) {
            self.include_overflow(r, offset);
        }
        if !f.out_of_flow.is_empty() {
            self.bubbles.push_back(Bubble {
                fragment: f,
                offset,
                index: 0,
            });
        }
    }
    fn include_overflow(&mut self, r: LayoutRect, offset: LayoutPoint) {
        // A scroll container discards this rectangle; a fold into it is
        // counted with the scroll work, so the work law sees it.
        #[cfg(debug_assertions)]
        if self.scroll_content.is_some() {
            self.unused_overflow_folds += 1;
        }
        let left = offset.x + r.x;
        let top = offset.y + r.y;
        let before = self.overflow;
        let x = before.x.min(left);
        let y = before.y.min(top);
        self.overflow = LayoutRect {
            x,
            y,
            width: (before.x + before.width).max(left + r.width) - x,
            height: (before.y + before.height).max(top + r.height) - y,
        };
    }
    fn baseline(&mut self, first: Option<U>, last: Option<U>, y: U) {
        if self.baselines.first.is_none() {
            self.baselines.first = first.map(|n| y + n);
        }
        if let Some(n) = last {
            self.baselines.last = Some(y + n);
        }
    }
    fn init(&mut self, ctx: &StepContext<'_>) -> FrameStep {
        self.arena = Some(ctx.arena.clone());
        // Block flow lays out anonymous column contents unbroken, at the
        // column width; the columns crate cuts the columns from it.
        if let Some(offer) = self.space.fragmentainer {
            if offer.break_rules != BreakRules::COLUMN_CONTENT
                || offer.available_block != U::MAX
                || self.space.incoming_break.is_some()
            {
                return FrameStep::Refuse(LayoutRefusal::UnsupportedSpace);
            }
        } else if self.space.incoming_break.is_some() {
            return FrameStep::Refuse(LayoutRefusal::UnsupportedSpace);
        }
        let s = ctx.tree.style(ctx.node);
        if s.display == Display::None {
            // CSS Display 3 §2.6: no box; reached only as a job's root.
            self.phase = Phase::Publish;
            return FrameStep::Continue;
        }
        let column_content = self.column_content();
        let metrics = if column_content {
            let Available::Definite(width) = self.space.available[0] else {
                return FrameStep::Refuse(LayoutRefusal::UnsupportedSpace);
            };
            Ok(Metrics::column_content(width))
        } else {
            Metrics::new(s, &self.space, ctx.tree.calc_table())
        };
        match metrics {
            Ok(metrics) => self.metrics = metrics,
            Err(error) => return error.into(),
        }
        self.separate = ctx.tree.parent(ctx.node).is_none()
            || self.space.new_formatting_context
            || column_content
            || separate(s);
        if !self.separate {
            if let Some(id) = self.space.exclusions {
                self.rects = ctx.arena.exclusions(id).rects.into_vec();
            }
        }
        self.leading = self.space.margin_strut;
        self.resolved_leading = sum(self.leading);
        self.cursor = LayoutSum::ZERO.add_unit(self.metrics.start.y);
        self.adjoins = !self.separate && self.metrics.start.y == Z;
        if self.adjoins {
            self.pending = self.leading;
        }
        // White space alone that collapses starts no anonymous block: at a
        // paragraph's start it is removed (CSS Text 3 §4.1.1).
        self.own_text = rendered_text(ctx.tree, ctx.node);
        if !column_content {
            self.scroll_content = s.is_scroll_container().then(ScrollContent::default);
            self.alignment = content_alignment::Alignment::new(s);
        }
        let leaf = ctx.tree.children(ctx.node).is_empty();
        self.phase = Phase::Children;
        if leaf && !self.own_text {
            self.complete_flow();
        } else if leaf
            && self.own_text
            && matches!(self.kind, QuestionKind::Measure(_))
            && matches!(self.space.available[0], Available::Definite(_))
            && self.space.exclusions.is_none()
            && s.size[0] == LengthValue::Auto
            && self.space.fixed[0].is_none()
            && s.aspect_ratio.is_none()
        {
            let mut max = self.space.clone();
            max.available[0] = Available::MaxContent;
            self.phase = Phase::MaxMeasure;
            return self.ask_box(ctx, ctx.node, max);
        } else if !self.intrinsic() && (self.metrics.size[0].is_none() || self.metrics.grows[0]) {
            self.phase = Phase::NaturalWidth;
            return FrameStep::Ask(Question {
                node: ctx.node,
                solver: Solver::Block,
                kind: QuestionKind::Intrinsic(IntrinsicInput {
                    writing: self.space.writing,
                    env: self.space.env,
                    epoch: ctx.tree.epoch(ctx.node),
                    percent_basis: self.space.percent_basis,
                    definite_block: self.space.fixed[1].map(|p| p.0),
                    ignore_preferred_inline_size: self.space.ignore_own_size[0],
                    ignore_inline_bounds: self.space.ignore_own_bounds[0],
                }),
            });
        }
        FrameStep::Continue
    }
    fn complete_flow(&mut self) {
        let mut end = self.cursor;
        if (self.separate || !self.metrics.can_collapse_end() || self.cleared_end_margin)
            && !self.adjoins
        {
            end = end.add_unit(sum(self.pending));
            if let Some(scroll) = self
                .scroll_content
                .as_mut()
                .filter(|_| self.pending != MarginStrut::default())
            {
                scroll.include_block_flow_end(end.add_unit(self.metrics.padding.bottom));
            }
        }
        if self.separate {
            end = end.max(LayoutSum::ZERO.add_unit(self.float_bottom))
        }
        self.height = self
            .metrics
            .used(1, end.sub_unit(self.metrics.start.y).saturate_to_unit());
        let free = LayoutSum::ZERO
            .add_unit(self.height)
            .sub_unit(self.metrics.edges[1])
            .sub_unit(end.sub_unit(self.metrics.start.y).saturate_to_unit())
            .saturate_to_unit();
        if self.alignment.begin(free) {
            self.phase = Phase::AlignContent;
        } else {
            self.after_flow();
        }
    }
    fn after_flow(&mut self) {
        self.phase = if !self.pending_oof.is_empty() {
            Phase::Position
        } else {
            Phase::Publish
        };
    }
    /// Visit at most one contents edge per frame step. Its anonymous text
    /// precedes its element children in the parent's flow (CSS Display 3 §2.5).
    fn peek(&mut self, ctx: &StepContext<'_>) -> FlowChild {
        let (parent, i) = *self.walk.last().unwrap_or(&(ctx.node, self.index));
        match ctx.tree.children(parent).get(i).copied() {
            Some(n) if ctx.tree.style(n).display == Display::Contents => {
                self.bump();
                self.walk.push((n, 0));
                if !rendered_text(ctx.tree, n) {
                    FlowChild::Advanced
                } else {
                    FlowChild::Text(n)
                }
            }
            Some(n) => FlowChild::Box(n),
            None if !self.walk.is_empty() => {
                self.walk.pop();
                FlowChild::Advanced
            }
            None => FlowChild::End,
        }
    }
    fn bump(&mut self) {
        match self.walk.last_mut() {
            Some((_, i)) => *i += 1,
            None => self.index += 1,
        }
    }
    fn next(&mut self, ctx: &StepContext<'_>) -> FrameStep {
        let child = if self.own_text {
            FlowChild::Text(ctx.node)
        } else {
            self.peek(ctx)
        };
        let text = match child {
            FlowChild::Text(n) => Some(n),
            _ => None,
        };
        if text.is_some() || matches!(child, FlowChild::Box(n) if is_inline(ctx.tree.style(n))) {
            let y = if self.adjoins {
                self.cursor()
            } else {
                self.cursor() + sum(self.pending)
            };
            let Some(inline) = self.inline else {
                return FrameStep::Refuse(LayoutRefusal::UnlinkedSolver("inline"));
            };
            self.paragraph = Some(inline(
                ctx,
                point(self.metrics.start.x, y),
                text,
                self.intrinsic(),
            ));
            self.own_text = false;
            self.phase = Phase::Inline;
            return FrameStep::Continue;
        }
        let n = match child {
            FlowChild::Box(n) => n,
            FlowChild::End => {
                self.complete_flow();
                return FrameStep::Continue;
            }
            FlowChild::Advanced => return FrameStep::Continue,
            FlowChild::Text(_) => unreachable!(),
        };
        let s = ctx.tree.style(n);
        self.bump();
        if s.display == Display::None {
            return FrameStep::Continue;
        }
        if self.justify.is_none()
            && !self.intrinsic()
            && flow::requests_alignment(s, ctx.tree.style(ctx.node))
        {
            return FrameStep::Refuse(LayoutRefusal::UnlinkedSolver("block alignment"));
        }
        if positioned(s) {
            if !self.intrinsic() {
                let writing = ctx.tree.style(ctx.node).writing;
                // An aligned box with automatic inline insets is aligned in
                // its parent's content box (CSS Box Alignment 3 §6.1).
                let aligned = match (self.justify, self.metrics.inner(0)) {
                    (Some(rules), Some(inner)) => {
                        match (rules.positioned)(s, ctx.tree.style(ctx.node), inner) {
                            Ok(aligned) => aligned,
                            Err(refusal) => return FrameStep::Refuse(refusal),
                        }
                    }
                    _ => None,
                };
                let x = match self.metrics.inner(0) {
                    Some(inner) if writing.direction == Direction::Rtl && aligned.is_none() => {
                        self.metrics.start.x + inner
                    }
                    _ => self.metrics.start.x,
                };
                self.pending_oof.push_back(OutOfFlow {
                    node: n,
                    static_position: point(
                        x,
                        self.cursor() + if self.adjoins { Z } else { sum(self.pending) },
                    ),
                    static_writing: writing,
                    containing_block: None,
                    static_rect: aligned,
                });
            }
        } else if self.intrinsic() {
            self.phase = Phase::Intrinsic(n);
            return self.ask_intrinsic(ctx, n);
        } else {
            match Child::new(self, ctx, n) {
                Ok(child) => self.child = Some(child),
                Err(error) => return error.into(),
            }
            self.phase = Phase::Flow;
        }
        FrameStep::Continue
    }
    fn publish(&mut self, ctx: &StepContext<'_>) -> FrameStep {
        if self.intrinsic() {
            return FrameStep::Finish(FrameAnswer::Intrinsic(
                self.metrics.inline_contribution(self.intrinsics),
            ));
        }
        let size = LayoutSize {
            width: self.metrics.used(0, self.width),
            height: self.height,
        };
        let lines = (!self.lines.is_empty())
            .then(|| ctx.arena.intern_lines(std::mem::take(&mut self.lines)));
        let collapsing = !self.separate && !self.has_content && self.metrics.empty();
        let end = if collapsing {
            join(self.leading, self.pending)
        } else if !self.separate
            && !self.cleared_end_margin
            && self.metrics.can_collapse_end()
            && (self.metrics.min[1] == self.metrics.edges[1]
                || self.cursor.saturate_to_unit() >= self.metrics.min[1])
        {
            self.pending
        } else {
            MarginStrut::default()
        };
        let out = if self.separate {
            None
        } else {
            self.exclusion_id(ctx)
        };
        let style = ctx.tree.style(ctx.node);
        let scroll = self.scroll_content.and_then(|content| {
            content.finish(
                style,
                size,
                style.writing.reversed_physical_axes(),
                [false; 2],
            )
        });
        if scroll.is_none() {
            self.include_overflow(
                LayoutRect {
                    width: size.width,
                    height: size.height,
                    ..Default::default()
                },
                LayoutPoint::default(),
            );
        }
        let overflow = scroll.map_or(self.overflow, |scroll| scroll.border_overflow(size));
        let id = ctx.arena.insert(Fragment {
            node: ctx.node,
            key: ctx.key.unwrap(),
            size,
            lines,
            children: std::mem::take(&mut self.children).into(),
            padding: self.metrics.padding,
            border: Some(style)
                .filter(|s| s.display != Display::None)
                .map_or_else(LayoutSides::default, |s| s.border),
            baselines: self.baselines,
            overflow,
            scroll,
            bfc_block_offset: Some(self.space.bfc_offset.map_or(self.resolved_leading, |p| p.y)),
            self_collapsing: collapsing,
            end_margin_strut: end,
            exclusions_out: out,
            out_of_flow: std::mem::take(&mut self.exported).into(),
            proof: if self.metrics.size[1].is_some_and(|h| h == self.height)
                && self.metrics.definite[1]
            {
                HeightProof::Definite
            } else if self.measured {
                HeightProof::Measured
            } else {
                HeightProof::Unproved
            },
            provisional: ctx.provisional,
            ..Default::default()
        });
        if let Some(l) = lines {
            ctx.arena.release_lines(l)
        }
        self.root = Some(id);
        self.phase = Phase::Release;
        FrameStep::Continue
    }
}
impl BlockFrame {
    fn advance(&mut self, ctx: &mut StepContext<'_>, budget: &mut Budget) -> FrameStep {
        if let Some(rect) = self.rects.get(self.indexed_edges) {
            let r = rect.rect;
            if r.height > Z {
                self.band_edges.insert(r.y);
                self.band_edges.insert(r.y + r.height);
            }
            self.exclusion_bands.add(*rect);
            self.indexed_edges += 1;
            return FrameStep::Continue;
        }
        if let Some(b) = self.bubbles.front_mut() {
            self.pending_oof
                .push_back(b.fragment.out_of_flow[b.index].forwarded(
                    b.offset,
                    &b.fragment,
                    ctx.tree,
                ));
            b.index += 1;
            if b.index == b.fragment.out_of_flow.len() {
                self.bubbles.pop_front();
            }
            return FrameStep::Continue;
        }
        match self.phase {
            Phase::Init => return self.init(ctx),
            Phase::NaturalWidth => {
                let FrameAnswer::Intrinsic(s) = ctx.child.unwrap().unwrap() else {
                    unreachable!()
                };
                let w = if self.space.available[0] == Available::MinContent {
                    s.min_content
                } else {
                    s.max_content
                };
                let mut space = self.space.clone();
                space.fixed[0] = Some((w, Definite(self.metrics.definite[0])));
                match Metrics::new(ctx.tree.style(ctx.node), &space, ctx.tree.calc_table()) {
                    Ok(metrics) => self.metrics = metrics,
                    Err(error) => return error.into(),
                }
                self.phase = Phase::Children;
            }
            Phase::MaxMeasure => {
                let FrameAnswer::Layout(id) = ctx.child.unwrap().unwrap() else {
                    unreachable!()
                };
                let natural = ctx.arena.get(id);
                if natural.size.width <= self.metrics.used(0, Z) {
                    return FrameStep::Finish(FrameAnswer::Layout(ctx.arena.insert(Fragment {
                        key: ctx.key.unwrap(),
                        ..(*natural).clone()
                    })));
                }
                self.phase = Phase::Children;
            }
            Phase::Children => return self.next(ctx),
            Phase::Flow => {
                let mut child = self.child.take().unwrap();
                let step = child.step(self, ctx);
                if matches!(self.phase, Phase::Flow) {
                    self.child = Some(child)
                }
                return step;
            }
            Phase::Inline => {
                let mut p = self.paragraph.take().unwrap();
                match p.step(self, ctx, budget) {
                    InlineStep::Done => self.phase = Phase::Children,
                    InlineStep::Work(step) => {
                        self.paragraph = Some(p);
                        return step;
                    }
                }
            }
            Phase::Intrinsic(n) => {
                let FrameAnswer::Intrinsic(v) = ctx.child.unwrap().unwrap() else {
                    unreachable!()
                };
                let style = ctx.tree.style(n);
                let calc = ctx.tree.calc_table();
                let m = match sides(style.margin, self.metrics.inner(0), calc) {
                    Ok(margin) => margin,
                    Err(error) => return error.into(),
                };
                // A replaced leaf's answer already includes its CSS sizing.
                // Resolving the preferred width again loses the cyclic
                // maximum used in its min-content contribution.
                let contribution = if style.leaf_sizing.is_replaced() {
                    v
                } else {
                    let mut space = self.child_space(ctx, n);
                    space.available = [Available::MaxContent; 2];
                    let metrics = match Metrics::new(style, &space, calc) {
                        Ok(metrics) => metrics,
                        Err(error) => return error.into(),
                    };
                    metrics.inline_contribution(MinMaxSizes {
                        min_content: v.min_content - metrics.edges[0],
                        max_content: v.max_content - metrics.edges[0],
                    })
                };
                let margins = m.left + m.right;
                self.intrinsics.min_content = self
                    .intrinsics
                    .min_content
                    .max(contribution.min_content + margins);
                self.intrinsics.max_content = self
                    .intrinsics
                    .max_content
                    .max(contribution.max_content + margins);
                self.phase = Phase::Children
            }
            Phase::AlignContent => {
                let mut alignment = std::mem::take(&mut self.alignment);
                if alignment.step(self) {
                    self.after_flow();
                }
                self.alignment = alignment;
            }
            Phase::Position => return self.position_step(ctx),
            Phase::Publish => return self.publish(ctx),
            Phase::Release => {
                if let Some(id) = self.refs.pop() {
                    ctx.arena.release(id)
                } else {
                    return FrameStep::Finish(FrameAnswer::Layout(self.root.take().unwrap()));
                }
            }
        }
        FrameStep::Continue
    }
}
impl SolverFrame for BlockFrame {
    fn step(&mut self, ctx: &mut StepContext<'_>, budget: &mut Budget) -> FrameStep {
        if budget.remaining == 0 {
            return FrameStep::Continue;
        }
        let before = budget.remaining;
        #[cfg(debug_assertions)]
        let scroll_before = self.scroll_content.map_or(0, ScrollContent::visits);
        #[cfg(debug_assertions)]
        let aligned_before = self.aligned_records;
        let result = self.advance(ctx, budget);
        #[cfg(debug_assertions)]
        {
            budget.layout_work.scroll_rectangles +=
                self.scroll_content.map_or(0, ScrollContent::visits) - scroll_before;
            budget.layout_work.scroll_rectangles += std::mem::take(&mut self.unused_overflow_folds);
            budget.layout_work.aligned_block_records += self.aligned_records - aligned_before;
            budget.layout_work.exclusion_visits += self.exclusion_visits - self.exclusion_reported;
            self.exclusion_reported = self.exclusion_visits;
        }
        if before == budget.remaining {
            budget.charge(1);
        }
        result
    }
}
impl Drop for BlockFrame {
    fn drop(&mut self) {
        if let Some(arena) = &self.arena {
            for id in self.refs.drain(..).chain(self.root.take()) {
                arena.release(id)
            }
            if let Some(e) = self.owned_exclusions.take() {
                arena.release_exclusions(e)
            }
        }
    }
}
