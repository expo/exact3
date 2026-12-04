//! Resumable block and inline formatting (LLP 1186).
#![cfg_attr(exact_core_no_std, no_std)]
#![forbid(unsafe_code)]
extern crate alloc;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
pub(crate) mod no_std_prelude {
    pub use alloc::{
        borrow::ToOwned,
        boxed::Box,
        format,
        string::{String, ToString},
        vec,
        vec::Vec,
    };
}
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use no_std_prelude::*;
mod bands;
mod button;
mod button_scope;
pub use button_scope::check_button_contents;

// CSS Box Alignment 3 §9.1: flex and grid containers contribute their first
// baseline to the surrounding flow when one is available.
fn alignment_baseline(display: Display, baselines: Baselines) -> Option<LayoutUnit> {
    match display {
        Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid => {
            baselines.first.or(baselines.last)
        }
        _ => baselines.last,
    }
}

mod clamp;
mod content_alignment;
mod flow;
mod geometry;
mod inline;
mod line_output;
mod lookahead;
#[cfg(all(test, debug_assertions))]
mod overflow_seed;
#[cfg(all(test, debug_assertions))]
mod place_seed;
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
    pub use super::line_output::{
        cut_lines, cut_lines_with_baselines, line_boxes, line_inline_extents,
    };
}
use alloc::{
    collections::{BTreeSet, VecDeque},
    rc::Rc,
};
use inline::InlineStep;
use positioned::{PositionedBox, PositionedStep};

/// A block rule a development build can leave out, so that a control family
/// captured from the pinned browser shows which of its matched controls
/// depend on it (LLP 1177.010 W1). A release build cannot leave one out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockRule {
    /// A block-level child of a right-to-left container is placed from its
    /// right content edge, an over-constrained one resolving on the left.
    RightToLeftPlacement,
    /// A right-to-left scroll container's scrollable overflow extends left
    /// from its right padding edge.
    RightToLeftOverflow,
    /// Margins adjoin through a block with an alignment as through any
    /// other block.
    AlignedBlockMargins,
    /// A positioned box that was inline-level takes its place in a line.
    InlineStaticPosition,
    /// A line of only positioned boxes' places is a phantom line.
    PlaceholderPhantomLine,
    /// A block-level positioned box on a line starts below it only when
    /// in-flow content precedes it from the line's inline-start side.
    BlockStaticPositionOnLine,
    /// An empty inline box before a block-level positioned box on a line
    /// is content before it: the box starts below the line.
    BoxBeforeBlockPlace,
    /// A positioned box's place is marked out of flow for the text engine,
    /// so a collapsible space before it at a line's end is trailing.
    SpaceBeforePlaceTrails,
    /// What follows the last child of a `display: contents` element is
    /// what follows the element.
    InlineFollowsContents,
    /// A block-level positioned box stays in the inline run whose in-flow
    /// inline content stands before it.
    InlineBeforePlaceKeepsIt,
    /// A block-level positioned box opens the inline run of the inline
    /// content that follows it.
    PlaceOpensItsRun,
    /// A `display: contents` sibling is inline content only where it holds
    /// some.
    InlineInsideContents,
    /// A `display: contents` element makes no box, so its own `position`
    /// places nothing: what it holds is read as its parent's content.
    ContentsMakesNoPlace,
    /// Once a block-level box in flow stands before it in its container,
    /// only the last positioned box before inline content opens that
    /// content's run.
    LastPlaceOpensItsRun,
    /// A block-level positioned box in an inline run is aligned about its
    /// static position.
    PlaceAlignedAboutItsPoint,
    /// A part of the text engine's place rule, in this frame's paragraphs.
    Place(exact_text::items::PlaceRule),
    /// A safe start exported to this containing block is held at the start
    /// of the space when the box overflows it.
    SafeStartHeld,
    /// A static midpoint outside this containing block leaves an empty
    /// space at the midpoint.
    CentredSpaceInContainingBlock,
    /// A static rectangle exported to this containing block is read from
    /// its exporter's inline start.
    StaticRectangleFromItsStart,
    /// A static position exported with an alignment to resolve is resolved
    /// in the space this containing block leaves around it, with this
    /// box's padding box and direction.
    StaticPositionInContainingBlock,
}

pub fn block_factory(
    _: NodeKey,
    kind: &QuestionKind,
) -> Result<Box<dyn SolverFrame>, LayoutRefusal> {
    Ok(Box::new(BlockFrame::new(kind)))
}
pub fn register_block(registry: &mut SolverRegistry) {
    registry.block = block_factory;
}

/// Block flow with inline formatting and without the look-ahead that places
/// a positioned box beside inline content: a product whose plan lays out
/// text and positions no box registers this and links none of that
/// look-ahead. A positioned box whose place the look-ahead would decide is
/// refused as `UnlinkedSolver("place")`.
pub fn block_factory_without_places(
    _: NodeKey,
    kind: &QuestionKind,
) -> Result<Box<dyn SolverFrame>, LayoutRefusal> {
    Ok(Box::new(BlockFrame::without_places(kind)))
}

/// Block flow without inline formatting: a product whose plan lays out no
/// text registers this and links none of the text crates. A box with text
/// or inline content is refused as `UnlinkedSolver("inline")`.
pub fn block_factory_without_inline(
    _: NodeKey,
    kind: &QuestionKind,
) -> Result<Box<dyn SolverFrame>, LayoutRefusal> {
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
    fn retire(&mut self, arena: &FragmentArena);
}

/// Starts the inline phase of a run at the frame's cursor and leaves the
/// frame in it: the box whose own text the run is, if any.
type InlineEntry = fn(&mut BlockFrame, &StepContext<'_>, Option<NodeKey>);

/// Whether inline content follows the positioned child at the walk's
/// position, once its scan has ended (`BlockFrame::inline_follows`): the
/// look-ahead, linked only by a frame registered with it.
type Follows = fn(&mut BlockFrame, &StepContext<'_>) -> Option<bool>;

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
    /// What the inline phase keeps for the frame between its runs, held
    /// opaquely: the frame's type names nothing of the text crates.
    held: Option<Box<dyn core::any::Any>>,
    /// The inline phase; none in a frame built without inline formatting.
    inline: Option<InlineEntry>,
    /// The look-ahead that places a positioned box beside inline content;
    /// none in a frame whose plan positions no box.
    follows: Option<Follows>,
    font_services: Option<Box<dyn Shaper>>,
    kind: QuestionKind,
    space: ConstraintSpace,
    metrics: Metrics,
    phase: Phase,
    index: usize,
    /// display: contents children being walked, with the next index in each.
    walk: Vec<(NodeKey, usize)>,
    /// A block-level box in flow stands before the walk's position.
    after_block: bool,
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
    children: ChildList,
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
    preceding_block: bool,
    own_text: bool,
    text_scan: usize,
    contents_text: Option<(NodeKey, usize)>,
    width: U,
    height: U,
    float_bottom: U,
    float_top: Option<U>,
    baselines: Baselines,
    intrinsics: MinMaxSizes,
    lines: Option<Box<dyn line_output::PendingLines>>,
    alignment: content_alignment::Alignment,
    overflow: LayoutRect,
    scroll_content: Option<ScrollContent>,
    #[cfg(debug_assertions)]
    unused_overflow_folds: u32,
    measured: bool,
    /// Records translated by content alignment, counted where each moves.
    #[cfg(debug_assertions)]
    aligned_records: u32,
    /// A rule this development frame leaves out.
    #[cfg(debug_assertions)]
    omitted: Option<BlockRule>,
    /// Reads made to place positioned boxes in inline runs, not yet reported.
    #[cfg(debug_assertions)]
    place_reads: u32,
    #[cfg(all(test, debug_assertions))]
    place_excess: Option<place_seed::Excess>,
}
impl BlockFrame {
    pub fn new(kind: &QuestionKind) -> Self {
        let mut frame = Self::without_places(kind);
        frame.follows = Some(Self::inline_follows);
        frame
    }
    /// A frame with inline formatting whose plan positions no box: it links
    /// none of the look-ahead that places one beside inline content.
    pub fn without_places(kind: &QuestionKind) -> Self {
        let mut frame = Self::without_inline(kind);
        frame.inline = Some(inline::paragraph);
        frame
    }
    /// The recording's integer line limit for a block containing only its own paragraph.
    pub fn with_paragraph_clamping(mut self) -> Self {
        self.inline = Some(inline::clamped_paragraph);
        self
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
            held: None,
            inline: None,
            follows: None,
            font_services: None,
            kind: kind.clone(),
            space,
            metrics: Metrics::default(),
            phase: Phase::Init,
            index: 0,
            walk: vec![],
            after_block: false,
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
            children: ChildList::default(),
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
            preceding_block: false,
            own_text: false,
            text_scan: 0,
            contents_text: None,
            width: Z,
            height: Z,
            float_bottom: Z,
            float_top: None,
            baselines: Baselines::default(),
            intrinsics: MinMaxSizes::default(),
            lines: None,
            alignment: content_alignment::Alignment::default(),
            overflow: LayoutRect::default(),
            scroll_content: None,
            #[cfg(debug_assertions)]
            unused_overflow_folds: 0,
            measured: true,
            #[cfg(debug_assertions)]
            aligned_records: 0,
            #[cfg(debug_assertions)]
            omitted: None,
            #[cfg(debug_assertions)]
            place_reads: 0,
            #[cfg(all(test, debug_assertions))]
            place_excess: None,
        }
    }
    /// Metrics, fallback, segmentation and capabilities for this frame's host.
    /// Glyph requests still cross the job's ticketed batch boundary.
    pub fn with_font_services(mut self, host: Box<dyn Shaper>) -> Self {
        self.font_services = Some(host);
        self
    }
    /// Leaves one rule out of this development frame (a seed).
    #[cfg(debug_assertions)]
    pub fn omitting(mut self, rule: BlockRule) -> Self {
        self.omitted = Some(rule);
        self
    }
    /// The part of the place rule this development frame's paragraphs leave
    /// out.
    #[cfg(debug_assertions)]
    pub(crate) fn omitted_place(&self) -> Option<exact_text::items::PlaceRule> {
        match self.omitted {
            Some(BlockRule::Place(rule)) => Some(rule),
            _ => None,
        }
    }
    /// The static position this development frame resolves with a rule of
    /// its resolution left out (a seed): a safe start read as the
    /// rectangle's start edge, the rectangle read from the physical left,
    /// as a left-to-right exporter states it, or a safely centred box whose
    /// static midpoint lies outside the containing block moved past the
    /// midpoint by its distance from the nearer edge, as a space measured
    /// through that edge places it.
    #[cfg(debug_assertions)]
    pub(crate) fn seeded_static_entry(
        &self,
        mut e: OutOfFlow,
        cb: PositioningContainer,
    ) -> OutOfFlow {
        use StaticAlignment::{Far, Near, SafeSpaceCenter, SafeSpaceStart};
        let reversed = e.static_writing.reversed_physical_axes();
        if !self.applies(BlockRule::CentredSpaceInContainingBlock) {
            let (origin, bound) = (cb.padding_box.x, cb.padding_box.width);
            if let Some(r) = e.static_rect.filter(|r| r.align[0] == SafeSpaceCenter) {
                // The rectangle's start, as the exporter reads it, plus
                // half its size toward zero.
                let half = U::from_raw(r.size.width.raw() / 2);
                let from_start = if reversed[0] {
                    r.size.width - half
                } else {
                    half
                };
                let point = e.static_position.x + from_start;
                let reach = (point - origin).min(origin + bound - point);
                if reach < Z {
                    e.static_position.x = if cb.writing.reversed_physical_axes()[0] {
                        e.static_position.x + reach
                    } else {
                        e.static_position.x - reach
                    };
                }
            }
        }
        let Some(rect) = &mut e.static_rect else {
            return e;
        };
        if !self.applies(BlockRule::SafeStartHeld) {
            for axis in 0..2 {
                if rect.align[axis] == SafeSpaceStart {
                    rect.align[axis] = if reversed[axis] { Far } else { Near };
                }
            }
        }
        if !self.applies(BlockRule::StaticRectangleFromItsStart)
            && e.static_writing.direction == Direction::Rtl
        {
            e.static_writing.direction = Direction::Ltr;
            if rect.align[0] == Far {
                rect.align[0] = Near;
            }
        }
        e
    }
    /// Whether the frame applies a rule: always, but in a development frame
    /// that leaves it out.
    #[inline(always)]
    pub(crate) fn applies(&self, rule: BlockRule) -> bool {
        #[cfg(debug_assertions)]
        {
            self.omitted != Some(rule)
        }
        #[cfg(not(debug_assertions))]
        {
            let _ = rule;
            true
        }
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
        self.held = balance.map(|policy| {
            Box::new(inline::Held {
                balance: Some(policy),
                lookahead: None,
            }) as Box<dyn core::any::Any>
        });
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
        let placed = PlacedChild {
            fragment: id,
            offset,
        };
        self.children.extend([(ctx.arena, placed)]);
        let style = ctx.tree.style(f.node);
        let r = f.overflow_for_parent(style);
        if let Some(scroll) = &mut self.scroll_content {
            let owner = ctx.tree.style(ctx.node);
            let port = owner.scrollport(LayoutSize {
                width: self.metrics.used(0, self.width),
                height: self.height,
            });
            let axes = owner.writing.reversed_physical_axes();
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
        let Some(own_text) = poll_rendered_text(ctx.tree, ctx.node, &mut self.text_scan) else {
            return FrameStep::Continue;
        };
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
        self.own_text = own_text;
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
        if let Some((n, mut cur)) = self.contents_text.take() {
            return match poll_rendered_text(ctx.tree, n, &mut cur) {
                None => {
                    self.contents_text = Some((n, cur));
                    FlowChild::Advanced
                }
                Some(true) => FlowChild::Text(n),
                Some(false) => FlowChild::Advanced,
            };
        }
        let (parent, i) = *self.walk.last().unwrap_or(&(ctx.node, self.index));
        match ctx.tree.children(parent).get(i).copied() {
            Some(n) if ctx.tree.style(n).display == Display::Contents => {
                self.bump();
                self.walk.push((n, 0));
                let mut cur = 0;
                match poll_rendered_text(ctx.tree, n, &mut cur) {
                    None => {
                        self.contents_text = Some((n, cur));
                        FlowChild::Advanced
                    }
                    Some(true) => FlowChild::Text(n),
                    Some(false) => FlowChild::Advanced,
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
    /// Whether a positioned box's hypothetical static box is inline-level
    /// (CSS 2.2 §10.3.7): it opens an inline run where none is open, its
    /// place decided with the run's lines. A line that holds only such
    /// boxes is a phantom line (CSS 2 §9.4.2).
    pub(crate) fn inline_place(&self, s: &BoxStyle) -> bool {
        positioned(s) && s.hypothetical_inline && self.applies(BlockRule::InlineStaticPosition)
    }
    /// The static-position rectangle of a block-level positioned box in an
    /// inline run: none, or the point it stands at with its inline
    /// alignment, which the pinned browser applies about that point. A
    /// frame built without the alignment rules refuses a box that asks for
    /// one, as it does outside a run.
    pub(crate) fn place_alignment(
        &self,
        ctx: &StepContext<'_>,
        n: NodeKey,
    ) -> Result<Option<StaticPositionRect>, LayoutRefusal> {
        let (s, parent) = (ctx.tree.style(n), ctx.tree.style(ctx.node));
        if self.inline_place(s) || !self.applies(BlockRule::PlaceAlignedAboutItsPoint) {
            return Ok(None);
        }
        match self.justify {
            Some(rules) => (rules.positioned)(s, parent, Z),
            None if flow::requests_alignment(s, parent) => {
                Err(LayoutRefusal::UnlinkedSolver("block alignment"))
            }
            None => Ok(None),
        }
    }
    /// Whether a positioned child met outside an inline run opens one: an
    /// inline-level one does, and a block-level one that inline content
    /// follows, which is then in that content's run. The look-ahead is
    /// selected at registration: without it a frame with an inline phase
    /// opens a run whose phase refuses the box by name, and a frame without
    /// one refuses the content that follows where it meets it. Nothing
    /// while the look-ahead has siblings to read.
    fn opens_line(&mut self, ctx: &StepContext<'_>, n: NodeKey) -> Option<bool> {
        let s = ctx.tree.style(n);
        if self.intrinsic() || !positioned(s) {
            return Some(false);
        }
        if self.inline_place(s) {
            return Some(true);
        }
        match self.follows {
            Some(follows) if self.applies(BlockRule::PlaceOpensItsRun) => follows(self, ctx),
            Some(_) => Some(false),
            None => Some(self.inline.is_some()),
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
        let opens = match child {
            FlowChild::Box(n) if !is_inline(ctx.tree.style(n)) => match self.opens_line(ctx, n) {
                Some(opens) => opens,
                None => return FrameStep::Continue,
            },
            FlowChild::Box(_) => true,
            _ => text.is_some(),
        };
        if opens {
            let Some(inline) = self.inline else {
                return FrameStep::Refuse(LayoutRefusal::UnlinkedSolver("inline"));
            };
            inline(self, ctx, text);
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
        self.preceding_block |= !positioned(s) && s.float == FloatSide::None;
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
                let at = point(
                    x,
                    self.cursor() + if self.adjoins { Z } else { sum(self.pending) },
                );
                self.pending_oof.push_back(OutOfFlow {
                    node: n,
                    static_position: at,
                    static_writing: writing,
                    containing_block: None,
                    static_rect: aligned,
                });
            }
        } else if self.intrinsic() {
            self.phase = Phase::Intrinsic(n);
            return self.ask_intrinsic(ctx, n);
        } else {
            self.after_block |= s.float == FloatSide::None;
            match Child::new(self, ctx, n) {
                Ok(child) => self.child = Some(child),
                Err(error) => return error.into(),
            }
            self.phase = Phase::Flow;
        }
        FrameStep::Continue
    }
    fn publish(&mut self, ctx: &StepContext<'_>, budget: &mut Budget) -> FrameStep {
        if self.intrinsic() {
            return FrameStep::Finish(FrameAnswer::Intrinsic(
                self.metrics.inline_contribution(self.intrinsics),
            ));
        }
        let size = LayoutSize {
            width: self.metrics.used(0, self.width),
            height: self.height,
        };
        let lines = if let Some(output) = &mut self.lines {
            let Some(id) = output.publish(ctx.arena, budget) else {
                return FrameStep::Continue;
            };
            self.lines = None;
            Some(id)
        } else {
            None
        };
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
            let reverse = if self.applies(BlockRule::RightToLeftOverflow) {
                style.writing.reversed_physical_axes()
            } else {
                [false; 2]
            };
            content.finish(style, size, reverse)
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
            children: core::mem::take(&mut self.children),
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
            out_of_flow: core::mem::take(&mut self.exported).into(),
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
                    InlineStep::Done => {
                        p.retire(ctx.arena);
                        self.phase = Phase::Children;
                    }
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
                let mut alignment = core::mem::take(&mut self.alignment);
                if alignment.step(self) {
                    self.after_flow();
                }
                self.alignment = alignment;
            }
            Phase::Position => return self.position_step(ctx),
            Phase::Publish => return self.publish(ctx, budget),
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
            budget.layout_work.scroll_rectangles +=
                core::mem::take(&mut self.unused_overflow_folds);
            budget.layout_work.aligned_block_records += self.aligned_records - aligned_before;
            budget.layout_work.exclusion_visits += self.exclusion_visits - self.exclusion_reported;
            self.exclusion_reported = self.exclusion_visits;
            budget.layout_work.positioned_place_reads += core::mem::take(&mut self.place_reads);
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
            // A frame that ends before its release phase holds a reference for each
            // child it placed, and its lines: the arena takes them, one a step.
            let held = arena.clone();
            let refs = core::mem::take(&mut self.refs).into_iter();
            arena.retire_values(refs.map(move |id| held.release(id)));
            if let Some(id) = self.root.take() {
                arena.release(id)
            }
            if let Some(lines) = &mut self.lines {
                lines.retire(arena)
            }
            if let Some(paragraph) = &mut self.paragraph {
                paragraph.retire(arena)
            }
            if let Some(e) = self.owned_exclusions.take() {
                arena.release_exclusions(e)
            }
        }
    }
}
