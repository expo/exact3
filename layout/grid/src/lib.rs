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
mod lanes;
mod named_lines;
mod oof;
mod placement;
mod position;
mod repeat;
mod simple_inline;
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
use simple_inline::support::ChildFragments;
use sizing::{AxisSizing, Progress};
use style::{as_self, resolve_alignment, ContentAlign};
use tracks::{unit, Contribution};

pub fn register_grid(registry: &mut SolverRegistry) {
    registry.grid = |_, kind| Ok(Box::new(GridFrame::new(kind)));
}

pub fn register_measured_grid(registry: &mut SolverRegistry) {
    registry.grid = |_, kind| {
        Ok(Box::new(GridFrame::with_children(
            kind,
            BoxChildren::measured,
        )))
    };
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

struct RowMeasureSpec {
    space: ConstraintSpace,
    exact_only: bool,
    fit_offer: Option<Available>,
}

struct RowMeasured {
    id: FragmentId,
    space: ConstraintSpace,
    exact_only: bool,
    fit_offer: Option<Available>,
}

enum Pending {
    Contribution(usize, usize, Option<RowMeasureSpec>),
    FitInline(usize, ItemGeometry, bool, Available),
    Layout(usize, ItemGeometry),
    PositionedIntrinsic(Positioned),
    PositionedLayout(Positioned),
}

#[derive(Default)]
struct GridBaselines {
    first: Option<((usize, usize), LayoutUnit)>,
    last: Option<((usize, usize), LayoutUnit)>,
    shared: [BTreeMap<usize, i64>; 2],
    shared_last: [BTreeMap<usize, i64>; 2],
}

struct LaidOutItem {
    id: FragmentId,
    geometry: ItemGeometry,
}

#[derive(Clone, Copy)]
struct InlineContribution {
    initial: Contribution,
    revised: Option<(bool, Contribution)>,
}

pub struct GridFrame {
    children_of: fn(NodeKey) -> BoxChildren,
    kind: QuestionKind,
    phase: Phase,
    pending: Option<Pending>,
    geometry: Option<BoxGeometry>,
    placement: Option<Placement>,
    repeats: [RepeatPlan; 2],
    axes: [Option<AxisSizing>; 2],
    intrinsic_min: Option<LayoutUnit>,
    inline_contributions: Vec<(usize, InlineContribution)>,
    inline_cursor: usize,
    row_dependent_columns: bool,
    reviewed_columns: bool,
    repeat_columns: bool,
    repeated_for_intrinsic: bool,
    index: usize,
    refs: ChildFragments,
    laid_out: Vec<LaidOutItem>,
    laid_out_held_from: usize,
    row_measured: Vec<Option<RowMeasured>>,
    children: ChildList,
    out_of_flow: Vec<OutOfFlow>,
    positioned: VecDeque<OutOfFlow>,
    baselines: GridBaselines,
    overflow: LayoutRect,
    scroll_content: Option<ScrollContent>,
    measured_block: bool,
    lanes: Option<Box<lanes::LanesFrame>>,
}

/// The maps a frame keeps an entry of for each item or occupied cell go to the arena
/// when the frame ends, an entry a step.
impl Drop for GridFrame {
    fn drop(&mut self) {
        let Some(arena) = &self.refs.arena else {
            return;
        };
        if self.laid_out_held_from < self.laid_out.len() {
            let held = arena.clone();
            let ids: Vec<FragmentId> = self
                .laid_out
                .drain(self.laid_out_held_from..)
                .map(|item| item.id)
                .collect();
            arena.retire_values(ids.into_iter().map(move |id| held.release(id)));
        }
        if !self.row_measured.is_empty() {
            let held = arena.clone();
            let ids: Vec<FragmentId> = core::mem::take(&mut self.row_measured)
                .into_iter()
                .flatten()
                .map(|rm| rm.id)
                .collect();
            if !ids.is_empty() {
                arena.retire_values(ids.into_iter().map(move |id| held.release(id)));
            }
        }
        if let Some(placement) = &mut self.placement {
            placement.retire(arena);
        }
    }
}

impl GridFrame {
    pub fn new(kind: &QuestionKind) -> Self {
        Self::with_children(kind, BoxChildren::new)
    }

    fn with_children(kind: &QuestionKind, children_of: fn(NodeKey) -> BoxChildren) -> Self {
        Self {
            children_of,
            kind: kind.clone(),
            phase: Phase::Initialize,
            pending: None,
            geometry: None,
            placement: None,
            repeats: Default::default(),
            axes: [None, None],
            intrinsic_min: None,
            inline_contributions: Vec::new(),
            inline_cursor: 0,
            row_dependent_columns: false,
            reviewed_columns: false,
            repeat_columns: false,
            repeated_for_intrinsic: false,
            index: 0,
            refs: ChildFragments::default(),
            laid_out: Vec::new(),
            laid_out_held_from: 0,
            row_measured: Vec::new(),
            children: ChildList::default(),
            out_of_flow: Vec::new(),
            positioned: VecDeque::new(),
            baselines: GridBaselines::default(),
            overflow: LayoutRect::default(),
            scroll_content: None,
            measured_block: true,
            lanes: None,
        }
    }

    fn start_layout(&mut self) {
        if let Some(p) = &self.placement {
            self.children = ChildList::with_hint(p.items.len() + p.out_of_flow.len());
        }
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

    #[inline(never)]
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

    #[cold]
    #[inline(never)]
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
            (self.children_of)(ctx.node),
            ctx.tree.children(ctx.node).len(),
            style.grid_container.track_limit,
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

    #[inline(never)]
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
        if axis == 0 {
            self.inline_cursor = 0;
        } else if retry.is_none() && !self.row_measured.is_empty() {
            if let Some(arena) = &self.refs.arena {
                let held = arena.clone();
                let ids: Vec<FragmentId> = core::mem::take(&mut self.row_measured)
                    .into_iter()
                    .flatten()
                    .map(|rm| rm.id)
                    .collect();
                if !ids.is_empty() {
                    arena.retire_values(ids.into_iter().map(move |id| held.release(id)));
                }
            }
        }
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
            Display::Grid | Display::InlineGrid | Display::GridLanes | Display::InlineGridLanes => {
                Solver::Grid
            }
            Display::Table => Solver::Table,
            _ => Solver::Block,
        };
        FrameStep::Ask(Question { solver, node, kind })
    }

    #[inline(never)]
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
        let child = ctx.tree.style(item.node);
        ItemGeometry::new(
            (parent, ctx.tree.style(ctx.node)),
            (child, ctx.tree.has_measured_leaf(item.node)),
            areas,
            measure,
            ctx.tree.calc_table(),
        )
    }

    #[inline(never)]
    fn ask_in_flow(
        &mut self,
        ctx: &StepContext<'_>,
        index: usize,
        geometry: ItemGeometry,
        measure: bool,
        fit_offer: Option<Available>,
    ) -> FrameStep {
        let node = self.item(index).node;
        if geometry.fit_inline {
            let space = &geometry.space;
            let offer = space.available[0];
            let style = ctx.tree.style(node);
            let has_kw = style.size[0].is_intrinsic_keyword()
                || style.min_size[0].is_intrinsic_keyword()
                || style.max_size[0].is_intrinsic_keyword();
            let kind = QuestionKind::Intrinsic(IntrinsicInput {
                writing: space.writing,
                epoch: ctx.tree.epoch(node),
                env: space.env,
                percent_basis: space.percent_basis,
                definite_block: space.fixed[1].filter(|v| v.1 .0).map(|v| v.0),
                ignore_preferred_inline_size: has_kw,
                ignore_inline_bounds: has_kw,
            });
            self.pending = Some(Pending::FitInline(index, geometry, measure, offer));
            return Self::child_question(ctx, node, kind);
        }
        let kind = if measure {
            let can_save = !matches!(self.kind, QuestionKind::Intrinsic(_))
                && (!self.row_dependent_columns || self.reviewed_columns);
            let spec = if can_save {
                let style = ctx.tree.style(node);
                let deps = ctx.tree.deps(node);
                let block_independent = deps.percentage[1] == 0
                    && deps.calc[1] == 0
                    && style.aspect_ratio.is_none()
                    && !style.establishes_columns()
                    && !style.is_scroll_container()
                    && style.writing.mode == WritingMode::HorizontalTb;
                if block_independent {
                    let natural_ok = natural_grid_item(ctx.tree, node, style);
                    let fixed_or_non_stretch = deps.available_block == 0
                        && (style.size[1] != LengthValue::Auto
                            || !matches!(
                                geometry.align[1],
                                AlignSelf::Normal | AlignSelf::Stretch
                            )
                            || style.leaf_sizing.is_replaced()
                            || !geometry.margin[1].iter().all(Option::is_some));
                    (natural_ok || fixed_or_non_stretch).then_some(RowMeasureSpec {
                        space: geometry.space,
                        exact_only: !natural_ok,
                        fit_offer,
                    })
                } else {
                    None
                }
            } else {
                None
            };
            let ask_layout = spec.is_some() && matches!(self.kind, QuestionKind::Layout(_));
            self.pending = Some(Pending::Contribution(1, index, spec));
            if ask_layout {
                QuestionKind::Layout(geometry.space)
            } else {
                QuestionKind::Measure(geometry.space)
            }
        } else {
            let kind = QuestionKind::Layout(geometry.space.clone());
            self.pending = Some(Pending::Layout(index, geometry));
            kind
        };
        Self::child_question(ctx, node, kind)
    }

    #[inline(never)]
    fn collect(
        &mut self,
        ctx: &StepContext<'_>,
        axis: usize,
        index: usize,
    ) -> Result<Option<FrameStep>, UnitDiagnostic> {
        let item = self.item(index);
        let range = self.range(item, axis);
        let need = self.axes[axis].as_ref().unwrap().contribution_need(&range);
        if need == sizing::ContributionNeed::None {
            return Ok(None);
        }
        if axis == 1 {
            let geometry = self.item_geometry(ctx, item, true)?;
            let parent = self.geometry.as_ref().unwrap();
            let child = ctx.tree.style(item.node);
            if parent.writing.mode.is_vertical() != child.writing.mode.is_vertical() {
                // CSS Grid §11.5: orthogonal items contribute their own inline min/max-content
                // sizes to row sizing (with the grid's block basis as their inline percent basis).
                let kind = QuestionKind::Intrinsic(IntrinsicInput {
                    writing: child.writing,
                    epoch: ctx.tree.epoch(item.node),
                    env: parent.env,
                    percent_basis: [parent.basis[1], geometry.space.percent_basis[1]],
                    definite_block: geometry.space.fixed[1].map(|(v, _)| v),
                    ignore_preferred_inline_size: false,
                    ignore_inline_bounds: false,
                });
                self.pending = Some(Pending::Contribution(1, index, None));
                return Ok(Some(Self::child_question(ctx, item.node, kind)));
            }
            if let Some(saved) = self.row_measured.get(index).and_then(Option::as_ref) {
                if self.try_reuse_row_measured(ctx, saved, &geometry) {
                    let id = saved.id;
                    self.record_contribution(ctx, 1, index, FrameAnswer::Layout(id), None)?;
                    return Ok(None);
                }
                if let Some(old) = self.row_measured[index].take() {
                    ctx.arena.release(old.id);
                }
            }
            return Ok(Some(self.ask_in_flow(ctx, index, geometry, true, None)));
        }
        let parent = self.geometry.as_ref().unwrap();
        let child = ctx.tree.style(item.node);
        let orthogonal = parent.writing.mode.is_vertical() != child.writing.mode.is_vertical();
        while self.inline_cursor < self.inline_contributions.len()
            && self.inline_contributions[self.inline_cursor].0 < index
        {
            self.inline_cursor += 1;
        }
        if let Some(&(k, contribution)) = self.inline_contributions.get(self.inline_cursor) {
            if k == index {
                self.inline_cursor += 1;
                let part = match contribution.revised {
                    Some((max_pass, revised))
                        if self.reviewed_columns && max_pass == self.intrinsic_min.is_some() =>
                    {
                        revised
                    }
                    _ => contribution.initial,
                };
                self.axes[axis].as_mut().unwrap().contribution(range, part);
                return Ok(None);
            }
        }
        let calc = ctx.tree.calc_table();
        let specified = resolve_length(child.size[0], None, calc)?;
        let authored_min = resolve_length(child.min_size[0], None, calc)?;
        let can_skip_intrinsic = child.writing == parent.writing
            && child.aspect_ratio.is_none()
            && child.leaf_sizing == LeafSizing::Intrinsic
            && !ctx.tree.has_measured_leaf(item.node)
            && ctx.tree.hints(item.node).intrinsic_depends_on_block == 0
            && child.flex_item_keywords == FlexItemKeywords::default()
            && !child.size[0].is_intrinsic_keyword()
            && !child.min_size[0].is_intrinsic_keyword()
            && !child.max_size[0].is_intrinsic_keyword()
            && (specified.is_some()
                || (need == sizing::ContributionNeed::MinOnly
                    && (authored_min.is_some()
                        || !matches!(child.overflow[0], Overflow::Visible | Overflow::Clip))));
        if can_skip_intrinsic {
            self.record_contribution(
                ctx,
                0,
                index,
                FrameAnswer::Intrinsic(MinMaxSizes::default()),
                None,
            )?;
            return Ok(None);
        }
        if orthogonal {
            let parent_style = ctx.tree.style(ctx.node);
            let item_align_block = item_alignment(parent_style, child, 1).0;
            let row_stretch = matches!(item_align_block, AlignSelf::Normal | AlignSelf::Stretch)
                && child.size[0] == LengthValue::Auto;
            let row_area_h = self.axes[1]
                .as_ref()
                .map(|rows| rows.area(self.range(item, 1)).1)
                .or(parent.basis[1]);
            let margin_v = logical_sides(
                parent.writing,
                sides(
                    resolve_lengths(child.margin, [None; 4], calc)?.map(Option::unwrap_or_default),
                ),
            )[1];
            let avail_inline =
                row_area_h.map(|h| (h - margin_v[0] - margin_v[1]).max(LayoutUnit::ZERO));
            let space = ConstraintSpace {
                available: [
                    avail_inline.map_or(Available::MaxContent, Available::Definite),
                    Available::MaxContent,
                ],
                fixed: [
                    avail_inline
                        .filter(|_| row_stretch && self.axes[1].is_some())
                        .map(|h| (h, Definite(true))),
                    None,
                ],
                percent_basis: [row_area_h, None],
                new_formatting_context: true,
                writing: child.writing,
                env: parent.env,
                ..Default::default()
            };
            self.pending = Some(Pending::Contribution(axis, index, None));
            return Ok(Some(Self::child_question(
                ctx,
                item.node,
                QuestionKind::Measure(space),
            )));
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
        self.pending = Some(Pending::Contribution(axis, index, None));
        Ok(Some(Self::child_question(ctx, item.node, kind)))
    }

    #[inline(never)]
    fn record_contribution(
        &mut self,
        ctx: &StepContext<'_>,
        axis: usize,
        index: usize,
        answer: FrameAnswer,
        saved_spec: Option<RowMeasureSpec>,
    ) -> Result<(), UnitDiagnostic> {
        let item = self.item(index);
        let parent = self.geometry.as_ref().unwrap();
        let style = ctx.tree.style(item.node);
        let inline_basis = if axis == 0 {
            None
        } else {
            Some(self.axes[0].as_ref().unwrap().area(self.range(item, 0)).1)
        };
        let margin = logical_edges(
            parent.writing,
            resolve_lengths(style.margin, [inline_basis; 4], ctx.tree.calc_table())?
                .map(Option::unwrap_or_default),
        )[axis];
        let margins = margin[0] + margin[1];
        let (min_content, mut max_content, measured_baseline) = match answer {
            FrameAnswer::Intrinsic(sizes) => (sizes.min_content, sizes.max_content, None),
            FrameAnswer::Layout(id) => {
                let (proof, f_size, f_baselines, can_reuse) = ctx.arena.with(id, |fragment| {
                    (
                        fragment.proof,
                        fragment.size,
                        fragment.baselines,
                        fragment.proof != HeightProof::Unproved
                            && fragment.out_of_flow.is_empty()
                            && (fragment.scroll.is_none() || non_scrolling_overflow(style)),
                    )
                });
                self.measured_block &= proof != HeightProof::Unproved;
                if let Some(spec) = saved_spec.filter(|_| can_reuse) {
                    if self.row_measured.is_empty() {
                        let count = self.placement.as_ref().unwrap().items.len();
                        self.row_measured.resize_with(count, || None);
                    }
                    ctx.arena.retain(id);
                    self.row_measured[index] = Some(RowMeasured {
                        id,
                        space: spec.space,
                        exact_only: spec.exact_only,
                        fit_offer: spec.fit_offer,
                    });
                }
                let size = logical_size(parent.writing, f_size)[axis];
                (size, size, Some(f_baselines))
            }
        };
        let calc = ctx.tree.calc_table();
        let orthogonal = parent.writing.mode.is_vertical() != style.writing.mode.is_vertical();
        if axis == 1 && orthogonal {
            // CSS Writing Modes 3 §7.3.1 / CSS Grid 2 §11.5: an orthogonal item's row
            // contribution fits the definite grid block size when constrained by it (min of
            // max-content and available block size, floored at min-content).
            if let Some(basis_b) = parent.basis[1] {
                let avail = (basis_b - margins).max(LayoutUnit::ZERO);
                max_content = max_content.min(avail).max(min_content);
            }
        }
        let child_axis = axis ^ usize::from(orthogonal);
        let has_kw_bounds = style.min_size[child_axis].is_intrinsic_keyword()
            || style.max_size[child_axis].is_intrinsic_keyword();
        let preferred = resolve_length(style.size[child_axis], None, calc)?;
        // The child's measurement already includes its intrinsic bounds.
        let specified = preferred.filter(|_| !has_kw_bounds);
        let authored_min = resolve_length(style.min_size[child_axis], None, calc)?;
        let mut min_size = authored_min;
        let max_size = resolve_length(style.max_size[child_axis], None, calc)?;
        let padding = resolve_nonneg_edges(&style.padding, inline_basis, calc)?;
        // A posted gutter lies between border and padding (CSS Overflow 3 §3).
        let axis_edges = |a: usize| {
            logical_sides(style.writing, style.padding_edge_inset())[a]
                .into_iter()
                .chain(logical_sides(style.writing, sides(padding))[a])
                .fold(LayoutUnit::ZERO, |sum, value| sum + value)
        };
        let edges = axis_edges(child_axis);
        if axis == 0 && !orthogonal && specified.is_none() {
            if let Some(ratio) = AspectRatio::preferred(style.aspect_ratio)? {
                if let Some(block_min) = resolve_length(style.min_size[1], None, calc)? {
                    let transferred =
                        style.transfer_sized(ratio, block_min, 1, [axis_edges(0), axis_edges(1)]);
                    let transferred = transferred.min(max_size.unwrap_or(LayoutUnit::MAX));
                    min_size = Some(min_size.unwrap_or_default().max(transferred));
                }
            }
        }
        let outer_size = |v: LayoutUnit| style.specified_border_size(v, child_axis, edges);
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
        let span = self.range(item, axis);
        let horizontal = axis == usize::from(!parent.writing.mode.is_vertical());
        let mut baseline = None;
        if span.len() == 1 && (horizontal || (axis == 1 && measured_baseline.is_some())) {
            let align = item_alignment(ctx.tree.style(ctx.node), style, axis).0;
            let last = align == AlignSelf::LastBaseline;
            let lines = measured_baseline.unwrap_or_default();
            if (last || align == AlignSelf::Baseline)
                && !logical_edges(parent.writing, style.margin)[axis].contains(&LengthValue::Auto)
                && !(horizontal && cyclic_baseline(style, lines, last, calc))
            {
                let end = last ^ (horizontal && parent.writing.reversed_physical_axes()[1]);
                let distances = [min_content, max_content].map(|size| {
                    let offset = if horizontal {
                        lines.horizontal(parent.writing.mode, style.writing.mode, size, last)
                    } else {
                        lines.for_alignment(last).unwrap_or(size)
                    };
                    let distance = if last { size - offset } else { offset };
                    distance + margin[usize::from(end)]
                });
                baseline = Some((end, distances));
            }
        }
        let content_minimum = matches!(
            style.overflow[child_axis],
            Overflow::Visible | Overflow::Clip
        );
        let automatic = content_minimum
            && preferred.is_none()
            && style.min_size[child_axis] == LengthValue::Auto;
        let intrinsic_inline_min = child_axis == 0 && style.min_size[0].is_intrinsic_keyword();
        let explicit_minimum = if preferred.is_some() || intrinsic_inline_min {
            min_content
        } else {
            min_bound
        };
        let minimum = if automatic && min_size.is_none() {
            min_content
        } else {
            explicit_minimum
        };
        let contribution = Contribution {
            baseline,
            specified_size: preferred.is_some(),
            cap_automatic_minimum: automatic,
            minimum: minimum + margins,
            authored_minimum: authored_min.map_or(edges, outer_size) + margins,
            explicit_minimum: explicit_minimum + margins,
            min_content: min_content + margins,
            max_content: max_content + margins,
            ..Default::default()
        };
        if axis == 0 && !self.reviewed_columns {
            if self.inline_contributions.capacity() == 0 {
                self.inline_contributions =
                    Vec::with_capacity(self.placement.as_ref().unwrap().items.len());
            }
            self.inline_contributions.push((
                index,
                InlineContribution {
                    initial: contribution,
                    revised: None,
                },
            ));
            self.row_dependent_columns |= row_dependent_ratio(style) || orthogonal;
        }
        self.axes[axis]
            .as_mut()
            .unwrap()
            .contribution(span, contribution);
        Ok(())
    }

    #[cold]
    #[inline(never)]
    fn review_ratio_column(
        &mut self,
        ctx: &StepContext<'_>,
        slot: usize,
    ) -> Result<(), UnitDiagnostic> {
        let index = self.inline_contributions[slot].0;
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
        let to_width = !style.writing.mode.is_vertical();
        let inline = ratio.transfer(block - ratio_edges[1], to_width) + ratio_edges[0];
        // Percent margins depend on the column being sized (CSS Sizing 3 §5.2.1).
        let parent = self.geometry.as_ref().unwrap().writing;
        let margins = logical_edges(
            parent,
            resolve_lengths(style.margin, [None; 4], calc)?.map(Option::unwrap_or_default),
        )[0];
        let minimum =
            clamp_stretch(style, 0, inline, basis[0], basis[0], calc)? + margins[0] + margins[1];
        let contributions = &mut self.inline_contributions[slot].1;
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
        if contribution.baseline.is_some() {
            let size = contribution.min_content - margins[0] - margins[1];
            contribution.baseline =
                area.baseline(parent, 0, size, Baselines::default())
                    .map(|(offset, end)| {
                        let distance = if end { size - offset } else { offset };
                        (end, [distance + margins[usize::from(end)]; 2])
                    });
        }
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

    #[inline(never)]
    fn intrinsic_answer(
        &mut self,
        ctx: &StepContext<'_>,
    ) -> Result<Option<FrameAnswer>, UnitDiagnostic> {
        let size = self.axes[0].as_ref().unwrap().inner + self.geometry.as_ref().unwrap().edges[0];
        if let Some(min_content) = self.intrinsic_min {
            let raw = MinMaxSizes {
                min_content,
                max_content: size.max(min_content),
            };
            let out = if let QuestionKind::Intrinsic(ref input) = self.kind {
                let geom = self.geometry.as_ref().unwrap();
                apply_container_inline_keywords(
                    ctx.tree.style(ctx.node),
                    input,
                    raw,
                    geom.limits[0],
                    geom.edges[0],
                )
            } else {
                raw
            };
            return Ok(Some(FrameAnswer::Intrinsic(out)));
        }
        self.intrinsic_min = Some(size);
        self.reviewed_columns = false;
        self.repeat_columns = false;
        self.start_axis(ctx, 0, None)?;
        Ok(None)
    }

    #[inline(never)]
    fn finish_axis(
        &mut self,
        ctx: &StepContext<'_>,
        axis: usize,
    ) -> Result<Option<FrameAnswer>, UnitDiagnostic> {
        let intrinsic = matches!(self.kind, QuestionKind::Intrinsic(_));
        let style = ctx.tree.style(ctx.node);
        let needs_intrinsic_repeat = !intrinsic
            && axis == 0
            && !self.repeated_for_intrinsic
            && style.grid_container.auto_repeat[0].is_some()
            && self.geometry.as_ref().unwrap().basis[0].is_none()
            && style.size[0].is_intrinsic_keyword();
        if needs_intrinsic_repeat {
            let resolved = self.axes[axis].as_ref().unwrap().inner;
            self.repeated_for_intrinsic = true;
            self.geometry.as_mut().unwrap().basis[0] = Some(resolved);
            self.repeats[0] = RepeatPlan::default();
            self.inline_contributions.clear();
            self.inline_cursor = 0;
            self.axes = [None, None];
            self.placement = None;
            self.phase = Phase::PrepareRepeat(0);
            return Ok(None);
        }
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

    #[inline(never)]
    fn record_layout(
        &mut self,
        ctx: &StepContext<'_>,
        index: usize,
        mut geometry: ItemGeometry,
        id: FragmentId,
        already_retained: bool,
    ) {
        let parent = self.geometry.as_ref().unwrap();
        let item = self.item(index);
        let (size, lines) = ctx
            .arena
            .with(id, |f| (logical_size(parent.writing, f.size), f.baselines));
        let axis = usize::from(!parent.writing.mode.is_vertical());
        let align = geometry.align[axis];
        let last = align == AlignSelf::LastBaseline;
        if (last || align == AlignSelf::Baseline)
            && cyclic_baseline(
                ctx.tree.style(item.node),
                lines,
                last,
                ctx.tree.calc_table(),
            )
            && self.axes[axis]
                .as_ref()
                .unwrap()
                .intrinsic_or_flexible(&self.range(item, axis))
        {
            geometry.align[axis] = if last ^ parent.writing.reversed_physical_axes()[1] {
                AlignSelf::End
            } else {
                AlignSelf::Start
            };
            geometry.safe[axis] = true;
        }
        for (axis, sz) in size.into_iter().enumerate() {
            let Some((b, use_end)) = geometry.baseline(parent.writing, axis, sz, lines) else {
                continue;
            };
            let track = self.range(item, axis);
            if !use_end {
                let ascent = i64::from(b.raw())
                    + i64::from(geometry.margin[axis][0].unwrap_or_default().raw());
                self.baselines.shared[axis]
                    .entry(track.start)
                    .and_modify(|cur| *cur = (*cur).max(ascent))
                    .or_insert(ascent);
            } else {
                let descent = i64::from((sz - b).raw())
                    + i64::from(geometry.margin[axis][1].unwrap_or_default().raw());
                let key = track.end.saturating_sub(1);
                self.baselines.shared_last[axis]
                    .entry(key)
                    .and_modify(|cur| *cur = (*cur).max(descent))
                    .or_insert(descent);
            }
        }
        if !already_retained {
            ctx.arena.retain(id);
        }
        // The list takes its room once: one that doubled would move half the items in a
        // step.
        if self.laid_out.capacity() == 0 {
            self.laid_out = Vec::with_capacity(self.placement.as_ref().unwrap().items.len());
        }
        self.laid_out.push(LaidOutItem { id, geometry });
    }

    fn try_reuse_row_measured(
        &self,
        ctx: &StepContext<'_>,
        saved: &RowMeasured,
        layout_geo: &ItemGeometry,
    ) -> bool {
        if saved.space.writing != layout_geo.space.writing
            || saved.space.percent_basis[0] != layout_geo.space.percent_basis[0]
        {
            return false;
        }
        if layout_geo.fit_inline {
            if saved.fit_offer != Some(layout_geo.space.available[0]) {
                return false;
            }
        } else if saved.fit_offer.is_some()
            || saved.space.available[0] != layout_geo.space.available[0]
            || saved.space.fixed[0] != layout_geo.space.fixed[0]
        {
            return false;
        }
        if layout_geo.space.fixed[1] == saved.space.fixed[1] {
            return true;
        }
        if saved.exact_only {
            return false;
        }
        let Some((target_h, definite)) = layout_geo.space.fixed[1] else {
            return false;
        };
        if !definite.0 {
            return false;
        }
        let writing = self.geometry.as_ref().unwrap().writing;
        ctx.arena
            .with(saved.id, |f| logical_size(writing, f.size)[1] == target_h)
    }

    fn logical_size(&self) -> [LayoutUnit; 2] {
        let edges = self.geometry.as_ref().unwrap().edges;
        core::array::from_fn(|axis| self.axes[axis].as_ref().unwrap().inner + edges[axis])
    }

    // `place_child`, `position_next`, `ask_positioned`, and `publish` live in `oof.rs`.

    /// A grid scroll container's reversed physical axes; content alignment
    /// opens no start side (the pinned browser's `scroll-content-alignment`
    /// controls).
    fn scroll_axes(style: &BoxStyle) -> [bool; 2] {
        style.writing.reversed_physical_axes()
    }

    #[inline(never)]
    fn place_fragment(
        &mut self,
        ctx: &StepContext<'_>,
        id: FragmentId,
        offset: LayoutPoint,
        in_flow: bool,
    ) {
        let (overflow, f_size, has_oof) = ctx.arena.with(id, |f| {
            (
                f.overflow_for_parent(ctx.tree.style(f.node)),
                f.size,
                !f.out_of_flow.is_empty(),
            )
        });
        self.place_fragment_with(ctx, id, offset, overflow, f_size, has_oof, in_flow, false);
    }

    #[allow(clippy::too_many_arguments)]
    fn place_fragment_with(
        &mut self,
        ctx: &StepContext<'_>,
        id: FragmentId,
        offset: LayoutPoint,
        overflow: LayoutRect,
        f_size: LayoutSize,
        has_oof: bool,
        in_flow: bool,
        owned: bool,
    ) {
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
                f_size,
                style.scrollport(size),
                Self::scroll_axes(style),
            );
        }
        let placed = PlacedChild {
            offset,
            fragment: id,
        };
        if owned {
            self.children.push_retained(ctx.arena, placed);
        } else {
            self.children.push(ctx.arena, placed);
        }
        if has_oof {
            self.phase = Phase::Forward(0, in_flow);
        }
    }

    // `position_next`, `ask_positioned`, and `publish` live in `oof.rs`.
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
                    Pending::Contribution(axis, index, saved_spec) => {
                        if let Err(error) =
                            self.record_contribution(ctx, axis, index, answer, saved_spec)
                        {
                            return error.into();
                        }
                    }
                    Pending::FitInline(index, mut geometry, measure, offer) => {
                        let FrameAnswer::Intrinsic(sizes) = answer else {
                            unreachable!("fit-content question returns inline sizes")
                        };
                        let Available::Definite(offer_u) = offer else {
                            unreachable!("fit-content question has a definite offer")
                        };
                        let basis = geometry.space.percent_basis[0];
                        let style = ctx.tree.style(self.item(index).node);
                        let width = match resolve_fit_inline_width(
                            style,
                            offer_u,
                            basis,
                            sizes,
                            ctx.tree.calc_table(),
                        ) {
                            Ok(width) => width,
                            Err(error) => return error.into(),
                        };
                        geometry.space.available[0] = Available::Definite(width);
                        geometry.space.fixed[0] = Some((width, Definite(true)));
                        geometry.fit_inline = false;
                        return self.ask_in_flow(ctx, index, geometry, measure, Some(offer));
                    }
                    Pending::Layout(index, geometry) => {
                        let FrameAnswer::Layout(id) = answer else {
                            panic!("grid child layout returned intrinsic sizes")
                        };
                        self.record_layout(ctx, index, geometry, id, false);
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
                        let offset = position.offset(ctx.arena.with(id, |f| f.size));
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
                    if self.index < self.inline_contributions.len() {
                        #[cfg(debug_assertions)]
                        {
                            budget.layout_work.grid_ratio_items += 1;
                        }
                        let slot = self.index;
                        self.index += 1;
                        let item_idx = self.inline_contributions[slot].0;
                        let child_style = ctx.tree.style(self.item(item_idx).node);
                        let parent_writing = self.geometry.as_ref().unwrap().writing;
                        if parent_writing.mode.is_vertical()
                            != child_style.writing.mode.is_vertical()
                        {
                            self.repeat_columns = true;
                        } else if let Err(error) = self.review_ratio_column(ctx, slot) {
                            return error.into();
                        }
                    } else {
                        self.index = 0;
                        self.reviewed_columns = true;
                        let result = if self.repeat_columns {
                            let parent_writing = self.geometry.as_ref().unwrap().writing;
                            let items = &self.placement.as_ref().unwrap().items;
                            self.inline_contributions.retain(|&(idx, _)| {
                                ctx.tree.style(items[idx].node).writing.mode.is_vertical()
                                    == parent_writing.mode.is_vertical()
                            });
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
                        if let Some(saved) = self.row_measured.get_mut(index).and_then(Option::take)
                        {
                            if self.try_reuse_row_measured(ctx, &saved, &geometry) {
                                self.record_layout(ctx, index, geometry, saved.id, true);
                                continue;
                            }
                            ctx.arena.release(saved.id);
                        }
                        return self.ask_in_flow(ctx, index, geometry, false, None);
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
                        let has_oof = !self.placement.as_ref().unwrap().out_of_flow.is_empty()
                            || !self.positioned.is_empty();
                        self.phase = if has_oof {
                            Phase::OutOfFlow
                        } else {
                            Phase::Publish
                        };
                    }
                }
                Phase::Forward(index, in_flow) => {
                    let child = self.children.get(self.children.len() - 1).unwrap();
                    let (entry, oof_len) = ctx.arena.with(child.fragment, |fragment| {
                        (
                            fragment.out_of_flow[index].forwarded(child.offset, fragment, ctx.tree),
                            fragment.out_of_flow.len(),
                        )
                    });
                    self.positioned.push_back(entry);
                    self.phase = if index + 1 < oof_len {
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
                Phase::Publish => {
                    self.publish(ctx);
                    if self.refs.retained.is_empty() {
                        return FrameStep::Finish(FrameAnswer::Layout(
                            self.refs.root.take().unwrap(),
                        ));
                    }
                }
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
    fn prepare_for_pool(&mut self) -> bool {
        simple_inline::support::prepare_grid_frame_for_pool(self)
    }

    fn recycle(&mut self, _node: NodeKey, kind: &QuestionKind) -> bool {
        simple_inline::support::recycle_grid_frame(self, kind)
    }

    fn allows_cold_inline_dispatch(&self) -> bool {
        true
    }

    fn try_answer_cold_inline(
        &self,
        kind: &QuestionKind,
        ctx: &StepContext<'_>,
        cold: &mut ColdContext<'_>,
        budget: &mut Budget,
    ) -> Option<Result<FrameAnswer, LayoutRefusal>> {
        simple_inline::try_answer_cold_grid(kind, ctx, cold, budget)
    }

    fn finished_children(&self, kept: CompletedChildren<'_>) {
        if self.lanes.as_ref().is_some_and(|lf| lf.can_bookmark()) {
            kept.keep();
        }
    }

    fn step(&mut self, ctx: &mut StepContext<'_>, budget: &mut Budget) -> FrameStep {
        if self.lanes.is_some()
            || (matches!(self.phase, Phase::Initialize)
                && ctx.tree.style(ctx.node).display.is_grid_lanes())
        {
            let lf = self.lanes.get_or_insert_with(|| {
                Box::new(lanes::LanesFrame::new(self.kind.clone(), self.children_of))
            });
            return lf.step(ctx, budget);
        }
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
