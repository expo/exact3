//! Resumable grid placement, sizing and alignment (LLP 1186 E3, E4).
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
mod geometry;
mod named_lines;
mod placement;
mod position;
mod repeat;
mod sizing;
mod style;
mod tracks;

use alloc::collections::{BTreeMap, VecDeque};
use exact_layout::*;
use geometry::*;
pub use named_lines::GridLineNames;
pub use placement::MAX_GRID_TRACKS;
use placement::{Item, Placement};
use position::Positioned;
use repeat::RepeatPlan;
use sizing::{AxisSizing, Progress};
use style::{as_self, resolve_alignment, ContentAlign};
use tracks::{unit, Contribution};

pub fn register_grid(registry: &mut SolverRegistry) {
    registry.grid = |_, kind| Ok(Box::new(GridFrame::new(kind)));
}

enum Phase {
    Initialize,
    PrepareRepeat(usize),
    Place,
    Size(usize),
    ReviewInline,
    Layout,
    Position,
    Forward(usize, bool),
    OutOfFlow,
    Publish,
    Release,
}

enum Pending {
    Contribution(usize, usize),
    FitInline(usize, ItemGeometry, bool),
    Layout(usize, ItemGeometry),
    PositionedIntrinsic(Positioned),
    PositionedLayout(Positioned),
}

#[derive(Default)]
struct ChildFragments {
    arena: Option<FragmentArena>,
    retained: Vec<FragmentId>,
    root: Option<FragmentId>,
}

impl Drop for ChildFragments {
    fn drop(&mut self) {
        if let Some(arena) = &self.arena {
            // A frame that ends before its release phase: the arena takes its
            // references, one a step.
            let held = arena.clone();
            let retained = core::mem::take(&mut self.retained).into_iter();
            arena.retire_values(retained.map(move |id| held.release(id)));
            if let Some(id) = self.root.take() {
                arena.release(id);
            }
        }
    }
}

#[derive(Default)]
struct GridBaselines {
    first: Option<((usize, usize), LayoutUnit)>,
    last: Option<((usize, usize), LayoutUnit)>,
    shared: BTreeMap<usize, i64>,
}

struct LaidOutItem {
    id: FragmentId,
    geometry: ItemGeometry,
}

struct InlineContribution {
    initial: Contribution,
    revised: Option<(bool, Contribution)>,
}

pub struct GridFrame {
    kind: QuestionKind,
    phase: Phase,
    pending: Option<Pending>,
    geometry: Option<BoxGeometry>,
    placement: Option<Placement>,
    repeats: [RepeatPlan; 2],
    axes: [Option<AxisSizing>; 2],
    intrinsic_min: Option<LayoutUnit>,
    inline_contributions: BTreeMap<usize, InlineContribution>,
    row_dependent_columns: bool,
    reviewed_columns: bool,
    repeat_columns: bool,
    index: usize,
    refs: ChildFragments,
    laid_out: Vec<LaidOutItem>,
    children: ChildList,
    out_of_flow: Vec<OutOfFlow>,
    positioned: VecDeque<OutOfFlow>,
    baselines: GridBaselines,
    overflow: LayoutRect,
    scroll_content: Option<ScrollContent>,
    measured_block: bool,
}

/// The maps a frame keeps an entry of for each item or occupied cell go to the arena
/// when the frame ends, an entry a step.
impl Drop for GridFrame {
    fn drop(&mut self) {
        let Some(arena) = &self.refs.arena else {
            return;
        };
        arena.retire_values(core::mem::take(&mut self.inline_contributions));
        if let Some(placement) = &mut self.placement {
            placement.retire(arena);
        }
    }
}

impl GridFrame {
    pub fn new(kind: &QuestionKind) -> Self {
        Self {
            kind: kind.clone(),
            phase: Phase::Initialize,
            pending: None,
            geometry: None,
            placement: None,
            repeats: Default::default(),
            axes: [None, None],
            intrinsic_min: None,
            inline_contributions: BTreeMap::new(),
            row_dependent_columns: false,
            reviewed_columns: false,
            repeat_columns: false,
            index: 0,
            refs: ChildFragments::default(),
            laid_out: Vec::new(),
            children: ChildList::default(),
            out_of_flow: Vec::new(),
            positioned: VecDeque::new(),
            baselines: GridBaselines::default(),
            overflow: LayoutRect::default(),
            scroll_content: None,
            measured_block: true,
        }
    }

    fn start_layout(&mut self) {
        self.overflow = border_box(physical_size(
            self.geometry.as_ref().unwrap().writing,
            self.logical_size(),
        ));
        self.phase = Phase::Layout;
    }

    fn minimum_pass(&self, axis: usize) -> bool {
        if matches!(self.kind, QuestionKind::Intrinsic(_)) {
            self.intrinsic_min.is_none()
        } else {
            self.geometry.as_ref().unwrap().available[axis] == Available::MinContent
        }
    }

    fn initialize(&mut self, ctx: &StepContext<'_>) -> Result<(), LayoutRefusal> {
        self.scroll_content = ctx
            .tree
            .style(ctx.node)
            .is_scroll_container()
            .then(ScrollContent::default);
        let style = ctx.tree.style(ctx.node);
        self.geometry = Some(
            BoxGeometry::new(style, &self.kind, ctx.tree.calc_table())
                .map_err(LayoutRefusal::InvalidLength)?,
        );
        if style.grid_container.auto_repeat.iter().any(Option::is_some) {
            self.phase = Phase::PrepareRepeat(0);
            Ok(())
        } else {
            self.start_placement(ctx)
        }
    }

    fn prepare_repeat(&mut self, ctx: &StepContext<'_>, axis: usize) -> Result<(), LayoutRefusal> {
        let style = ctx.tree.style(ctx.node);
        let geometry = self.geometry.as_ref().unwrap();
        if let Some(repeat) = &style.grid_container.auto_repeat[axis] {
            let calc = ctx.tree.calc_table();
            let basis = geometry.basis[axis];
            let fixed = [&style.grid.columns, &style.grid.rows][axis];
            if !self.repeats[axis].step(
                fixed,
                repeat,
                basis,
                geometry.limits[axis],
                style.gap[axis],
                calc,
            )? {
                return Ok(());
            }
        }
        if axis == 0 {
            self.phase = Phase::PrepareRepeat(1);
            Ok(())
        } else {
            self.start_placement(ctx)
        }
    }

    fn start_placement(&mut self, ctx: &StepContext<'_>) -> Result<(), LayoutRefusal> {
        let style = ctx.tree.style(ctx.node);
        let explicit = [style.grid.columns.len(), style.grid.rows.len()];
        let mut placement = Placement::new(
            core::array::from_fn(|axis| self.repeats[axis].count(explicit[axis])),
            style.grid_container.auto_flow,
            ctx.node,
            ctx.tree.children(ctx.node).len(),
        )?;
        placement.coverage = core::array::from_fn(|axis| {
            style.grid_container.auto_repeat[axis]
                .as_ref()
                .filter(|r| r.fit)
                .map(|_| BTreeMap::new())
        });
        self.placement = Some(placement);
        self.phase = Phase::Place;
        Ok(())
    }

    fn start_axis(
        &mut self,
        ctx: &StepContext<'_>,
        axis: usize,
        retry: Option<LayoutUnit>,
    ) -> Result<(), UnitDiagnostic> {
        let placement = self.placement.as_ref().unwrap();
        let geometry = self.geometry.as_ref().unwrap();
        let basis = retry.or(geometry.basis[axis]);
        let style = ctx.tree.style(ctx.node);
        let calc = ctx.tree.calc_table();
        let gap_value = style.gap[axis];
        let gap = resolve_length(gap_value, basis, calc)?
            .unwrap_or_default()
            .max(LayoutUnit::ZERO);
        let mut sizing = AxisSizing::new(
            placement.first[axis]..placement.end[axis],
            gap,
            basis,
            geometry.limits[axis],
            basis.is_none() && self.minimum_pass(axis),
            geometry.align[axis],
        );
        sizing.ratio_minimum = geometry.ratio_minimum[axis];
        sizing.fit_range =
            self.repeats[axis].fit_range(style.grid_container.auto_repeat[axis].as_ref());
        sizing.cyclic_percentages = basis.is_none() && gap_value.reads_basis(calc);
        self.axes[axis] = Some(sizing);
        self.phase = Phase::Size(axis);
        Ok(())
    }

    fn item(&self, index: usize) -> Item {
        self.placement.as_ref().unwrap().items[index]
    }

    fn range(&self, item: Item, axis: usize) -> core::ops::Range<usize> {
        item.range(axis, self.placement.as_ref().unwrap().first[axis])
    }

    fn child_question(ctx: &StepContext<'_>, node: NodeKey, kind: QuestionKind) -> FrameStep {
        let solver = match ctx.tree.style(node).display {
            Display::Flex | Display::InlineFlex => Solver::Flex,
            Display::Grid | Display::InlineGrid => Solver::Grid,
            Display::Table => Solver::Table,
            _ => Solver::Block,
        };
        FrameStep::Ask(Question { solver, node, kind })
    }

    fn item_geometry(
        &self,
        ctx: &StepContext<'_>,
        item: Item,
        measure: bool,
    ) -> Result<ItemGeometry, UnitDiagnostic> {
        let parent = self.geometry.as_ref().unwrap();
        let areas = core::array::from_fn(|axis| {
            if axis == 1 && measure {
                return (0, LayoutUnit::ZERO);
            }
            let (offset, width) = self.axes[axis]
                .as_ref()
                .unwrap()
                .area(self.range(item, axis));
            (offset + i64::from(parent.start[axis].raw()), width)
        });
        ItemGeometry::new(
            (parent, ctx.tree.style(ctx.node)),
            (
                ctx.tree.style(item.node),
                ctx.tree.has_measured_leaf(item.node),
            ),
            areas,
            measure,
            ctx.tree.calc_table(),
        )
    }

    fn ask_in_flow(
        &mut self,
        ctx: &StepContext<'_>,
        index: usize,
        geometry: ItemGeometry,
        measure: bool,
    ) -> FrameStep {
        let node = self.item(index).node;
        if geometry.fit_inline {
            let space = &geometry.space;
            let kind = QuestionKind::Intrinsic(IntrinsicInput {
                writing: space.writing,
                epoch: ctx.tree.epoch(node),
                env: space.env,
                percent_basis: space.percent_basis,
                definite_block: space.fixed[1].filter(|v| v.1 .0).map(|v| v.0),
                ignore_preferred_inline_size: false,
                ignore_inline_bounds: false,
            });
            self.pending = Some(Pending::FitInline(index, geometry, measure));
            return Self::child_question(ctx, node, kind);
        }
        let kind = if measure {
            self.pending = Some(Pending::Contribution(1, index));
            QuestionKind::Measure(geometry.space)
        } else {
            let kind = QuestionKind::Layout(geometry.space.clone());
            self.pending = Some(Pending::Layout(index, geometry));
            kind
        };
        Self::child_question(ctx, node, kind)
    }

    fn collect(
        &mut self,
        ctx: &StepContext<'_>,
        axis: usize,
        index: usize,
    ) -> Result<Option<FrameStep>, UnitDiagnostic> {
        let item = self.item(index);
        let range = self.range(item, axis);
        let sizing = self.axes[axis].as_mut().unwrap();
        if !sizing.needs_contribution(&range) {
            return Ok(None);
        }
        if axis == 1 {
            let geometry = self.item_geometry(ctx, item, true)?;
            return Ok(Some(self.ask_in_flow(ctx, index, geometry, true)));
        }
        let parent = self.geometry.as_ref().unwrap();
        let child = ctx.tree.style(item.node);
        if let Some(contribution) = self.inline_contributions.get(&index) {
            let part = match contribution.revised {
                Some((max_pass, revised))
                    if self.reviewed_columns && max_pass == self.intrinsic_min.is_some() =>
                {
                    revised
                }
                _ => contribution.initial,
            };
            sizing.contribution(range, part);
            return Ok(None);
        }
        let kind = QuestionKind::Intrinsic(IntrinsicInput {
            writing: child.writing,
            epoch: ctx.tree.epoch(item.node),
            env: parent.env,
            percent_basis: [None, parent.basis[1]],
            definite_block: None,
            ignore_preferred_inline_size: false,
            ignore_inline_bounds: false,
        });
        self.pending = Some(Pending::Contribution(axis, index));
        Ok(Some(Self::child_question(ctx, item.node, kind)))
    }

    fn record_contribution(
        &mut self,
        ctx: &StepContext<'_>,
        axis: usize,
        index: usize,
        answer: FrameAnswer,
    ) -> Result<(), UnitDiagnostic> {
        let item = self.item(index);
        let parent = self.geometry.as_ref().unwrap();
        let style = ctx.tree.style(item.node);
        let inline_basis = if axis == 0 {
            None
        } else {
            Some(self.axes[0].as_ref().unwrap().area(self.range(item, 0)).1)
        };
        let margin = logical_sides(
            parent.writing,
            sides(
                resolve_lengths(style.margin, [inline_basis; 4], ctx.tree.calc_table())?
                    .map(Option::unwrap_or_default),
            ),
        );
        let margins = margin[axis][0] + margin[axis][1];
        let (min_content, max_content) =
            match answer {
                FrameAnswer::Intrinsic(sizes) => (sizes.min_content, sizes.max_content),
                FrameAnswer::Layout(id) => {
                    let fragment = ctx.arena.get(id);
                    self.measured_block &= fragment.proof != HeightProof::Unproved;
                    let size = logical_size(parent.writing, fragment.size)[axis];
                    let (align, _) = item_alignment(ctx.tree.style(ctx.node), style, axis);
                    if axis == 1 && align == AlignSelf::Baseline {
                        let row = self.range(item, axis);
                        if row.len() == 1
                            && !logical_sides(
                                parent.writing,
                                sides(style.margin.map(|v| {
                                    LayoutUnit::from_raw(i32::from(v == LengthValue::Auto))
                                })),
                            )[1]
                            .into_iter()
                            .any(|v| v != LayoutUnit::ZERO)
                        {
                            if let Some(first) = fragment.baselines.first {
                                self.axes[axis].as_mut().unwrap().include_baseline(
                                    row.start,
                                    first + margin[axis][0],
                                    size - first + margin[axis][1],
                                );
                            }
                        }
                    }
                    (size, size)
                }
            };
        let calc = ctx.tree.calc_table();
        let specified = resolve_length(style.size[axis], None, calc)?;
        let authored_min = resolve_length(style.min_size[axis], None, calc)?;
        let mut min_size = authored_min;
        let max_size = resolve_length(style.max_size[axis], None, calc)?;
        let padding =
            resolve_lengths(style.padding, [inline_basis; 4], calc)?.map(Option::unwrap_or_default);
        // A posted gutter lies between border and padding (CSS Overflow 3 §3).
        let axis_edges = |a: usize| {
            logical_sides(style.writing, style.padding_edge_inset())[a]
                .into_iter()
                .chain(logical_sides(style.writing, sides(padding))[a])
                .fold(LayoutUnit::ZERO, |sum, value| sum + value)
        };
        let edges = axis_edges(axis);
        if axis == 0 && specified.is_none() {
            if let Some(ratio) = AspectRatio::preferred(style.aspect_ratio)? {
                if let Some(block_min) = resolve_length(style.min_size[1], None, calc)? {
                    let transferred =
                        style.transfer_sized(ratio, block_min, 1, [axis_edges(0), axis_edges(1)]);
                    let transferred = transferred.min(max_size.unwrap_or(LayoutUnit::MAX));
                    min_size = Some(min_size.unwrap_or_default().max(transferred));
                }
            }
        }
        let outer_size = |v: LayoutUnit| style.specified_border_size(v, axis, edges);
        let min_bound = min_size.map_or(edges, outer_size);
        let max_bound = max_size.map_or(LayoutUnit::MAX, outer_size).max(min_bound);
        let clamp = |size| {
            specified
                .map_or(size, outer_size)
                .max(min_bound)
                .min(max_bound)
        };
        let min_content = clamp(min_content);
        let max_content = clamp(max_content).max(min_content);
        let content_minimum = matches!(style.overflow[axis], Overflow::Visible | Overflow::Clip);
        let minimum = if let Some(size) = specified.or(min_size) {
            outer_size(size).min(max_bound)
        } else if content_minimum {
            min_content
        } else {
            edges
        };
        let contribution = Contribution {
            cap_automatic_minimum: content_minimum
                && specified.is_none()
                && style.min_size[axis] == LengthValue::Auto,
            minimum: minimum + margins,
            authored_minimum: authored_min.map_or(edges, outer_size) + margins,
            explicit_minimum: specified
                .or(min_size)
                .map_or(edges, outer_size)
                .min(max_bound)
                + margins,
            min_content: min_content + margins,
            max_content: max_content + margins,
            ..Default::default()
        };
        let span = self.range(item, axis);
        if axis == 0 {
            self.inline_contributions.insert(
                index,
                InlineContribution {
                    initial: contribution,
                    revised: None,
                },
            );
            self.row_dependent_columns |= row_dependent_ratio(style);
        }
        self.axes[axis]
            .as_mut()
            .unwrap()
            .contribution(span, contribution);
        Ok(())
    }

    fn review_ratio_column(
        &mut self,
        ctx: &StepContext<'_>,
        index: usize,
    ) -> Result<(), UnitDiagnostic> {
        let item = self.item(index);
        let style = ctx.tree.style(item.node);
        if !row_dependent_ratio(style) {
            return Ok(());
        }
        let calc = ctx.tree.calc_table();
        let ratio = AspectRatio::preferred(style.aspect_ratio)?.expect("ratio item");
        let area = self.item_geometry(ctx, item, false)?;
        let basis = area.space.percent_basis;
        let edges = box_edges(style, basis[0], calc)?;
        let Some(block) = area.ratio_block_size(style, edges[1], calc)? else {
            return Ok(());
        };
        let ratio_edges = if style.ratio_box_sizing() == BoxSizing::ContentBox {
            [0, 1].map(|axis| edges[axis] - style.gutter_extent(axis))
        } else {
            [LayoutUnit::ZERO; 2]
        };
        let inline = ratio.transfer(block - ratio_edges[1], true) + ratio_edges[0];
        let minimum = clamp_stretch(style, 0, inline, basis[0], basis[0], calc)?
            + area.margin[0][0].unwrap_or_default()
            + area.margin[0][1].unwrap_or_default();
        let contributions = self.inline_contributions.get_mut(&index).unwrap();
        let initial = contributions.initial;
        // The block size the row gives decides the inline size, so the
        // transfer is the contribution at either content keyword. Only an
        // automatic minimum holds it at the content's own minimum (CSS
        // Sizing 4 §5.1; the pinned browser's grid-ratio-heights controls).
        let mut contribution = initial;
        if initial.cap_automatic_minimum {
            contribution.min_content = initial.min_content.max(minimum);
            contribution.minimum = initial.minimum.max(minimum);
        } else {
            contribution.min_content = minimum;
        }
        contribution.max_content = contribution.min_content;
        if (
            contribution.min_content,
            contribution.max_content,
            contribution.minimum,
        ) != (initial.min_content, initial.max_content, initial.minimum)
        {
            contributions.revised = Some((self.intrinsic_min.is_some(), contribution));
            self.repeat_columns = true;
        }
        Ok(())
    }

    fn intrinsic_answer(
        &mut self,
        ctx: &StepContext<'_>,
    ) -> Result<Option<FrameAnswer>, UnitDiagnostic> {
        let size = self.axes[0].as_ref().unwrap().inner + self.geometry.as_ref().unwrap().edges[0];
        if let Some(min_content) = self.intrinsic_min {
            return Ok(Some(FrameAnswer::Intrinsic(MinMaxSizes {
                min_content,
                max_content: size.max(min_content),
            })));
        }
        self.intrinsic_min = Some(size);
        self.reviewed_columns = false;
        self.repeat_columns = false;
        self.start_axis(ctx, 0, None)?;
        Ok(None)
    }

    fn finish_axis(
        &mut self,
        ctx: &StepContext<'_>,
        axis: usize,
    ) -> Result<Option<FrameAnswer>, UnitDiagnostic> {
        let intrinsic = matches!(self.kind, QuestionKind::Intrinsic(_));
        let sizing = self.axes[axis].as_ref().unwrap();
        if !(intrinsic && axis == 0) && sizing.needs_definite_pass() {
            self.start_axis(ctx, axis, Some(sizing.inner))?;
        } else if axis == 0 {
            if intrinsic && (!self.row_dependent_columns || self.reviewed_columns) {
                return self.intrinsic_answer(ctx);
            }
            let geometry = self.geometry.as_mut().unwrap();
            if !intrinsic && geometry.basis[1].is_none() {
                geometry.set_ratio_size(ctx.tree.style(ctx.node), 1, sizing.inner);
            }
            self.start_axis(ctx, 1, None)?;
        } else if self.row_dependent_columns && !self.reviewed_columns {
            self.index = 0;
            self.phase = Phase::ReviewInline;
        } else {
            self.start_layout();
        }
        Ok(None)
    }

    fn record_layout(
        &mut self,
        ctx: &StepContext<'_>,
        index: usize,
        geometry: ItemGeometry,
        id: FragmentId,
    ) {
        let fragment = ctx.arena.get(id);
        let item = self.item(index);
        if geometry.align[1] == AlignSelf::Baseline
            && geometry.margin[1].iter().all(Option::is_some)
        {
            if let Some(baseline) = fragment.baselines.first {
                let row = self.range(item, 1).start;
                let baseline = i64::from(baseline.raw())
                    + i64::from(geometry.margin[1][0].unwrap_or_default().raw());
                self.baselines
                    .shared
                    .entry(row)
                    .and_modify(|b| *b = (*b).max(baseline))
                    .or_insert(baseline);
            }
        }
        ctx.arena.retain(id);
        self.refs.retained.push(id);
        // The list takes its room once: one that doubled would move half the items in a
        // step.
        if self.laid_out.capacity() == 0 {
            self.laid_out = Vec::with_capacity(self.placement.as_ref().unwrap().items.len());
        }
        self.laid_out.push(LaidOutItem { id, geometry });
    }

    fn logical_size(&self) -> [LayoutUnit; 2] {
        let edges = self.geometry.as_ref().unwrap().edges;
        core::array::from_fn(|axis| self.axes[axis].as_ref().unwrap().inner + edges[axis])
    }

    fn place_child(&mut self, ctx: &StepContext<'_>, index: usize) -> Result<(), UnitDiagnostic> {
        let LaidOutItem { id, geometry } = &self.laid_out[index];
        let f = ctx.arena.get(*id);
        let writing = self.geometry.as_ref().unwrap().writing;
        let size = logical_size(writing, f.size);
        let item = self.item(index);
        let row = self.range(item, 1);
        let column = self.range(item, 0).start;
        let mut offset = core::array::from_fn(|axis| geometry.offset(axis, size[axis]));
        if geometry.align[1] == AlignSelf::Baseline
            && geometry.margin[1].iter().all(Option::is_some)
        {
            if let (Some(baseline), Some(shared)) =
                (f.baselines.first, self.baselines.shared.get(&row.start))
            {
                offset[1] = geometry.origin[1] + shared - i64::from(baseline.raw());
            }
        }
        let first = (row.start, column);
        let last = (row.end, column);
        let own_baseline =
            |child: Option<LayoutUnit>| unit(offset[1] + i64::from(child.unwrap_or(size[1]).raw()));
        if self.baselines.first.is_none_or(|(key, _)| first < key) {
            self.baselines.first = Some((first, own_baseline(f.baselines.first)));
        }
        if self.baselines.last.is_none_or(|(key, _)| last >= key) {
            self.baselines.last =
                Some((last, own_baseline(f.baselines.last.or(f.baselines.first))));
        }
        let flow = physical_offset(writing, self.logical_size(), size, offset);
        let style = ctx.tree.style(f.node);
        let mut offset = flow;
        if style.position == Position::Relative {
            let delta = relative_offset(
                style.inset,
                geometry.size.map(Some),
                writing,
                ctx.tree.calc_table(),
            )?;
            offset.x = offset.x + delta.x;
            offset.y = offset.y + delta.y;
        }
        if let Some(scroll) = &mut self.scroll_content {
            let axes = logical_edges(writing, [0, 1, 2, 3]);
            let mut margin = [LayoutUnit::ZERO; 4];
            for axis in 0..2 {
                for side in 0..2 {
                    margin[axes[axis][side]] = geometry.margin[axis][side].unwrap_or_default();
                }
            }
            scroll.include_flow(
                flow,
                f.size,
                sides(margin),
                self.geometry.as_ref().unwrap().padding,
                writing.reversed_physical_axes(),
            );
        }
        self.place_fragment(ctx, *id, offset, true);
        Ok(())
    }

    /// A grid scroll container's reversed physical axes; content alignment
    /// opens no start side (the pinned browser's `scroll-content-alignment`
    /// controls).
    fn scroll_axes(style: &BoxStyle) -> [bool; 2] {
        style.writing.reversed_physical_axes()
    }

    fn place_fragment(
        &mut self,
        ctx: &StepContext<'_>,
        id: FragmentId,
        offset: LayoutPoint,
        in_flow: bool,
    ) {
        let f = ctx.arena.get(id);
        let overflow = f.overflow_for_parent(ctx.tree.style(f.node));
        // One accumulator a contribution: a scroll container publishes its
        // scroll bounds; any other grid its overflow rectangle, which a
        // child's contribution already unites with its border box.
        if self.scroll_content.is_none() {
            self.overflow = union(self.overflow, overflow, offset);
        }
        if in_flow {
            if self.scroll_content.is_some() {
                let style = ctx.tree.style(ctx.node);
                let size = physical_size(style.writing, self.logical_size());
                self.scroll_content.as_mut().unwrap().include_in_flow(
                    overflow,
                    offset,
                    style.scrollport(size),
                    Self::scroll_axes(style),
                );
            }
        } else if self.scroll_content.is_some() {
            let style = ctx.tree.style(ctx.node);
            let size = physical_size(style.writing, self.logical_size());
            self.scroll_content.as_mut().unwrap().include_positioned(
                overflow,
                offset,
                f.size,
                style.scrollport(size),
                Self::scroll_axes(style),
            );
        }
        let placed = PlacedChild {
            offset,
            fragment: id,
        };
        self.children.extend([(ctx.arena, placed)]);
        if !f.out_of_flow.is_empty() {
            self.phase = Phase::Forward(0, in_flow);
        }
    }

    fn position_next(
        &mut self,
        ctx: &StepContext<'_>,
    ) -> Result<Option<FrameStep>, UnitDiagnostic> {
        let direct = self
            .placement
            .as_ref()
            .unwrap()
            .out_of_flow
            .get(self.index)
            .copied();
        let (node, inherited) = if let Some(node) = direct {
            self.index += 1;
            (node, None)
        } else if let Some(entry) = self.positioned.pop_front() {
            (entry.node, Some(entry))
        } else {
            self.phase = Phase::Publish;
            return Ok(None);
        };
        let geometry = self.geometry.as_ref().unwrap();
        let size = self.logical_size();
        let style = ctx.tree.style(node);
        let root = matches!(&self.kind, QuestionKind::Layout(s) | QuestionKind::Measure(s) if s.layout_root);
        // The grid area is the containing block only where the grid
        // establishes it (CSS Grid 2 §10). A root grid also resolves a child
        // nobody above it can, but a static one keeps the child's static
        // position and its own padding box.
        let establishes = inherited.is_some_and(|entry| entry.containing_block.is_some())
            || (ctx.tree.style(ctx.node).position != Position::Static
                && style.position != Position::Fixed);
        let contains = establishes || root || ctx.tree.parent(ctx.node).is_none();
        if !contains {
            if let Some(entry) = inherited {
                self.out_of_flow.push(entry);
                return Ok(None);
            }
        }
        let mut edges = [[None; 2]; 2];
        if establishes
            && style.position == Position::Absolute
            && inherited.is_none_or(|entry| entry.containing_block.is_none())
        {
            let placement = self.placement.as_ref().unwrap();
            edges = core::array::from_fn(|axis| {
                let sizing = self.axes[axis].as_ref().unwrap();
                let lines = placement.positioned_lines(axis, style.grid_item.placement[axis]);
                core::array::from_fn(|side| {
                    lines[side]
                        .and_then(|line| sizing.positioned_edge(line, side == 0))
                        .map(|edge| edge + geometry.start[axis])
                })
            });
        }
        let position = Positioned::new(ctx, geometry, size, node, inherited, establishes, edges)?;
        if !contains {
            self.out_of_flow.push(position.static_entry());
            return Ok(None);
        }
        if position.needs_intrinsic(style) {
            let sp = &position.space;
            let step = Self::child_question(
                ctx,
                node,
                QuestionKind::Intrinsic(IntrinsicInput {
                    writing: sp.writing,
                    epoch: ctx.tree.epoch(node),
                    env: sp.env,
                    percent_basis: sp.percent_basis,
                    definite_block: sp.fixed[1].map(|(size, _)| size),
                    ignore_preferred_inline_size: false,
                    ignore_inline_bounds: false,
                }),
            );
            self.pending = Some(Pending::PositionedIntrinsic(position));
            return Ok(Some(step));
        }
        Ok(Some(self.ask_positioned(ctx, position)))
    }

    fn ask_positioned(&mut self, ctx: &StepContext<'_>, position: Positioned) -> FrameStep {
        let kind = if matches!(self.kind, QuestionKind::Measure(_)) {
            QuestionKind::Measure(position.space.clone())
        } else {
            QuestionKind::Layout(position.space.clone())
        };
        let step = Self::child_question(ctx, position.node, kind);
        self.pending = Some(Pending::PositionedLayout(position));
        step
    }

    fn publish(&mut self, ctx: &StepContext<'_>) {
        let geometry = self.geometry.as_ref().unwrap();
        let proof = if geometry.definite_block
            && geometry.basis[1] == Some(self.axes[1].as_ref().unwrap().inner)
        {
            HeightProof::Definite
        } else if self.measured_block {
            HeightProof::Measured
        } else {
            HeightProof::Unproved
        };
        let style = ctx.tree.style(ctx.node);
        let size = physical_size(geometry.writing, self.logical_size());
        let reverse = Self::scroll_axes(style);
        let spans = [0, 1].map(|axis| self.axes[axis].as_ref().and_then(AxisSizing::track_span));
        let container = self.logical_size();
        if let (Some(scroll), [Some(inline), Some(block)]) = (&mut self.scroll_content, spans) {
            // The grid's tracks, empty or not, and its end padding are
            // scrollable overflow (CSS Grid 2 §5.3).
            let span = [inline, block];
            let logical = span.map(|[start, end]| unit(end - start));
            let offset =
                core::array::from_fn(|axis| i64::from(geometry.start[axis].raw()) + span[axis][0]);
            scroll.include_flow(
                physical_offset(geometry.writing, container, logical, offset),
                physical_size(geometry.writing, logical),
                LayoutSides::default(),
                geometry.padding,
                geometry.writing.reversed_physical_axes(),
            );
        }
        let scroll = self
            .scroll_content
            .and_then(|content| content.finish(style, size, reverse));
        self.refs.root = Some(ctx.arena.insert(Fragment {
            node: ctx.node,
            key: ctx.key.expect("grid layout has a space key"),
            size,
            children: core::mem::take(&mut self.children),
            out_of_flow: core::mem::take(&mut self.out_of_flow).into_boxed_slice(),
            baselines: Baselines {
                first: self.baselines.first.map(|(_, value)| value),
                last: self.baselines.last.map(|(_, value)| value),
            },
            padding: geometry.padding,
            border: style.border,
            overflow: scroll.map_or(self.overflow, |scroll| scroll.border_overflow(size)),
            scroll,
            proof,
            provisional: ctx.provisional,
            ..Default::default()
        }));
        self.phase = Phase::Release;
    }
}

impl GridFrame {
    fn advance(&mut self, ctx: &mut StepContext<'_>, budget: &mut Budget) -> FrameStep {
        while budget.charge(1) {
            if let Some(pending) = self.pending.take() {
                let answer = ctx
                    .child
                    .expect("grid child answer expected")
                    .expect("grid child solver refused its question");
                match pending {
                    Pending::Contribution(axis, index) => {
                        if let Err(error) = self.record_contribution(ctx, axis, index, answer) {
                            return error.into();
                        }
                    }
                    Pending::FitInline(index, mut geometry, measure) => {
                        let FrameAnswer::Intrinsic(sizes) = answer else {
                            unreachable!("fit-content question returns inline sizes")
                        };
                        let Available::Definite(offer) = geometry.space.available[0] else {
                            unreachable!("fit-content question has a definite offer")
                        };
                        let width = sizes.max_content.min(offer).max(sizes.min_content);
                        let basis = geometry.space.percent_basis[0];
                        let style = ctx.tree.style(self.item(index).node);
                        let width = match clamp_stretch(
                            style,
                            0,
                            width,
                            basis,
                            basis,
                            ctx.tree.calc_table(),
                        ) {
                            Ok(width) => width,
                            Err(error) => return error.into(),
                        };
                        geometry.space.available[0] = Available::Definite(width);
                        geometry.space.fixed[0] = Some((width, Definite(true)));
                        geometry.fit_inline = false;
                        return self.ask_in_flow(ctx, index, geometry, measure);
                    }
                    Pending::Layout(index, geometry) => {
                        let FrameAnswer::Layout(id) = answer else {
                            panic!("grid child layout returned intrinsic sizes")
                        };
                        self.record_layout(ctx, index, geometry, id);
                    }
                    Pending::PositionedIntrinsic(mut position) => {
                        let FrameAnswer::Intrinsic(sizes) = answer else {
                            unreachable!("positioned intrinsic question returns inline sizes")
                        };
                        position.shrink(sizes);
                        return self.ask_positioned(ctx, position);
                    }
                    Pending::PositionedLayout(position) => {
                        let FrameAnswer::Layout(id) = answer else {
                            unreachable!("positioned layout returns a fragment")
                        };
                        let offset = position.offset(ctx.arena.get(id).size);
                        ctx.arena.retain(id);
                        self.refs.retained.push(id);
                        self.place_fragment(ctx, id, offset, false);
                    }
                }
                continue;
            }

            match self.phase {
                Phase::Initialize => {
                    self.refs.arena = Some(ctx.arena.clone());
                    if let Err(error) = self.initialize(ctx) {
                        return FrameStep::Refuse(error);
                    }
                }
                Phase::PrepareRepeat(axis) => {
                    if let Err(error) = self.prepare_repeat(ctx, axis) {
                        return FrameStep::Refuse(error);
                    }
                }
                Phase::Place => match self.placement.as_mut().unwrap().step(ctx) {
                    Ok(true) => {
                        if let Err(error) = self.start_axis(ctx, 0, None) {
                            return error.into();
                        }
                    }
                    Ok(false) => {}
                    Err(error) => return FrameStep::Refuse(error),
                },
                Phase::Size(axis) => {
                    let count = self.placement.as_ref().unwrap().items.len();
                    let sizing = self.axes[axis].as_mut().unwrap();
                    let coverage = self.placement.as_ref().unwrap().coverage[axis].as_ref();
                    match sizing.step(
                        ctx,
                        axis,
                        count,
                        &self.repeats[axis],
                        coverage,
                        #[cfg(debug_assertions)]
                        budget,
                    ) {
                        Progress::Continue => {}
                        Progress::Refused(error) => return FrameStep::Refuse(error),
                        Progress::Collect(index) => match self.collect(ctx, axis, index) {
                            Ok(Some(question)) => return question,
                            Ok(None) => (),
                            Err(error) => return error.into(),
                        },
                        Progress::Done => match self.finish_axis(ctx, axis) {
                            Ok(Some(answer)) => return FrameStep::Finish(answer),
                            Ok(None) => {}
                            Err(error) => return error.into(),
                        },
                    }
                }
                Phase::ReviewInline => {
                    // CSS Grid §12.1 allows one column repeat per size question.
                    let next = self.inline_contributions.range(self.index..).next();
                    if let Some((&index, _)) = next {
                        #[cfg(debug_assertions)]
                        {
                            budget.layout_work.grid_ratio_items += 1;
                        }
                        self.index = index + 1;
                        if let Err(error) = self.review_ratio_column(ctx, index) {
                            return error.into();
                        }
                    } else {
                        self.index = 0;
                        self.reviewed_columns = true;
                        let result = if self.repeat_columns {
                            self.start_axis(ctx, 0, None).map(|_| None)
                        } else if matches!(self.kind, QuestionKind::Intrinsic(_)) {
                            self.intrinsic_answer(ctx)
                        } else {
                            self.start_layout();
                            Ok(None)
                        };
                        match result {
                            Ok(Some(answer)) => return FrameStep::Finish(answer),
                            Ok(None) => {}
                            Err(error) => return error.into(),
                        }
                    }
                }
                Phase::Layout => {
                    if let Some(&item) = self.placement.as_ref().unwrap().items.get(self.index) {
                        let geometry = match self.item_geometry(ctx, item, false) {
                            Ok(geometry) => geometry,
                            Err(error) => return error.into(),
                        };
                        let index = self.index;
                        self.index += 1;
                        return self.ask_in_flow(ctx, index, geometry, false);
                    }
                    self.index = 0;
                    self.phase = Phase::Position;
                }
                Phase::Position => {
                    if self.index < self.laid_out.len() {
                        if let Err(error) = self.place_child(ctx, self.index) {
                            return error.into();
                        }
                        self.index += 1;
                    } else {
                        self.index = 0;
                        self.phase = Phase::OutOfFlow;
                    }
                }
                Phase::Forward(index, in_flow) => {
                    let child = self.children.get(self.children.len() - 1).unwrap();
                    let fragment = ctx.arena.get(child.fragment);
                    let entry =
                        fragment.out_of_flow[index].forwarded(child.offset, &fragment, ctx.tree);
                    self.positioned.push_back(entry);
                    self.phase = if index + 1 < fragment.out_of_flow.len() {
                        Phase::Forward(index + 1, in_flow)
                    } else if in_flow {
                        Phase::Position
                    } else {
                        Phase::OutOfFlow
                    };
                }
                Phase::OutOfFlow => match self.position_next(ctx) {
                    Ok(Some(step)) => return step,
                    Ok(None) => {}
                    Err(error) => return error.into(),
                },
                Phase::Publish => self.publish(ctx),
                Phase::Release => {
                    if let Some(id) = self.refs.retained.pop() {
                        ctx.arena.release(id);
                    } else {
                        return FrameStep::Finish(FrameAnswer::Layout(
                            self.refs.root.take().unwrap(),
                        ));
                    }
                }
            }
        }
        FrameStep::Continue
    }
}

impl SolverFrame for GridFrame {
    fn step(&mut self, ctx: &mut StepContext<'_>, budget: &mut Budget) -> FrameStep {
        #[cfg(debug_assertions)]
        let before = self.scroll_content.map_or(0, ScrollContent::visits);
        let step = self.advance(ctx, budget);
        #[cfg(debug_assertions)]
        {
            budget.layout_work.scroll_rectangles +=
                self.scroll_content.map_or(0, ScrollContent::visits) - before;
        }
        step
    }
}
