//! Resumable grid placement, sizing and alignment (LLP 1186 E3, E4).
#![forbid(unsafe_code)]

mod geometry;
mod placement;
mod sizing;
mod style;
mod tracks;

use exact_layout::*;
use geometry::*;
pub use placement::MAX_GRID_TRACKS;
use placement::{Item, Placement};
use sizing::{AxisSizing, Progress};
use std::collections::BTreeMap;
use style::{as_self, reads_basis, ContentAlign};
pub use style::{
    AutoFlow, FlowAxis, GridItemStyle, GridOptions, GridPlacement, Packing, TrackSize,
};
use tracks::{unit, Contribution};

pub fn register_grid(registry: &mut SolverRegistry) {
    registry.grid = |_, kind| Ok(Box::new(GridFrame::new(kind, GridOptions::default())));
}

enum Phase {
    Initialize,
    Place,
    Size(usize),
    Layout,
    Position,
    OutOfFlow,
    Publish,
    Release,
}

enum Pending {
    Contribution(usize, usize),
    Layout(usize, ItemGeometry),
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
            for id in self.retained.drain(..).chain(self.root.take()) {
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

pub struct GridFrame {
    kind: QuestionKind,
    options: GridOptions,
    phase: Phase,
    pending: Option<Pending>,
    geometry: Option<BoxGeometry>,
    placement: Option<Placement>,
    axes: [Option<AxisSizing>; 2],
    intrinsic_min: Option<LayoutUnit>,
    inline_contributions: BTreeMap<usize, Contribution>,
    index: usize,
    refs: ChildFragments,
    laid_out: Vec<LaidOutItem>,
    children: Vec<PlacedChild>,
    out_of_flow: Vec<OutOfFlow>,
    baselines: GridBaselines,
    overflow: LayoutRect,
    measured_block: bool,
}

impl GridFrame {
    /// A factory can supply computed grid fields beyond the shared BoxStyle.
    pub fn new(kind: &QuestionKind, options: GridOptions) -> Self {
        Self {
            kind: kind.clone(),
            options,
            phase: Phase::Initialize,
            pending: None,
            geometry: None,
            placement: None,
            axes: [None, None],
            intrinsic_min: None,
            inline_contributions: BTreeMap::new(),
            index: 0,
            refs: ChildFragments::default(),
            laid_out: Vec::new(),
            children: Vec::new(),
            out_of_flow: Vec::new(),
            baselines: GridBaselines::default(),
            overflow: LayoutRect::default(),
            measured_block: true,
        }
    }

    fn minimum_pass(&self, axis: usize) -> bool {
        if matches!(self.kind, QuestionKind::Intrinsic(_)) {
            self.intrinsic_min.is_none()
        } else {
            self.geometry.as_ref().unwrap().available[axis] == Available::MinContent
        }
    }

    fn initialize(&mut self, ctx: &StepContext<'_>) -> Result<(), LayoutRefusal> {
        let style = ctx.tree.style(ctx.node);
        let explicit = [&style.grid.columns, &style.grid.rows];
        let track_count = std::array::from_fn(|a| {
            self.options.tracks[a]
                .as_ref()
                .map_or(explicit[a].len(), Vec::len)
        });
        self.placement = Some(Placement::new(
            track_count,
            self.options.auto_flow,
            ctx.tree.children(ctx.node).len(),
        )?);
        self.geometry = Some(
            BoxGeometry::new(style, &self.kind, ctx.tree.calc_table())
                .map_err(LayoutRefusal::InvalidLength)?,
        );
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
        let gap_value = ctx.tree.style(ctx.node).gap[axis];
        let gap = resolve_length(gap_value, basis, ctx.tree.calc_table())?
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
        sizing.cyclic_percentages =
            basis.is_none() && reads_basis(gap_value, ctx.tree.calc_table());
        self.axes[axis] = Some(sizing);
        self.phase = Phase::Size(axis);
        Ok(())
    }

    fn item(&self, index: usize) -> Item {
        self.placement.as_ref().unwrap().items[index]
    }

    fn range(&self, item: Item, axis: usize) -> std::ops::Range<usize> {
        item.range(axis, self.placement.as_ref().unwrap().first[axis])
    }

    fn child_question(ctx: &StepContext<'_>, item: Item, kind: QuestionKind) -> FrameStep {
        let solver = match ctx.tree.style(item.node).display {
            Display::Flex | Display::InlineFlex => Solver::Flex,
            Display::Grid | Display::InlineGrid => Solver::Grid,
            Display::Table => Solver::Table,
            _ => Solver::Block,
        };
        FrameStep::Ask(Question {
            solver,
            node: item.node,
            kind,
        })
    }

    fn item_geometry(
        &self,
        ctx: &StepContext<'_>,
        item: Item,
        measure: bool,
    ) -> Result<ItemGeometry, UnitDiagnostic> {
        let parent = self.geometry.as_ref().unwrap();
        let areas = std::array::from_fn(|axis| {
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
            (parent, ctx.tree.style(ctx.node), &self.options),
            (item.style, ctx.tree.style(item.node)),
            areas,
            measure,
            ctx.tree.calc_table(),
        )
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
        let parent = self.geometry.as_ref().unwrap();
        let child = ctx.tree.style(item.node);
        let kind = if axis == 0 {
            if let Some(&contribution) = self.inline_contributions.get(&index) {
                sizing.contribution(range, contribution);
                return Ok(None);
            }
            QuestionKind::Intrinsic(IntrinsicInput {
                writing: child.writing,
                epoch: ctx.tree.epoch(item.node),
                env: parent.env,
                percent_basis: [None, parent.basis[1]],
                definite_block: None,
            })
        } else {
            QuestionKind::Measure(self.item_geometry(ctx, item, true)?.space)
        };
        self.pending = Some(Pending::Contribution(axis, index));
        Ok(Some(Self::child_question(ctx, item, kind)))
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
        let orthogonal = (parent.writing.mode == WritingMode::HorizontalTb)
            != (style.writing.mode == WritingMode::HorizontalTb);
        let child_axis = if orthogonal { 1 - axis } else { axis };
        let (min_content, max_content) =
            match answer {
                FrameAnswer::Intrinsic(sizes) => (sizes.min_content, sizes.max_content),
                FrameAnswer::Layout(id) => {
                    let fragment = ctx.arena.get(id);
                    self.measured_block &= fragment.proof != HeightProof::Unproved;
                    let size = logical_size(parent.writing, fragment.size)[axis];
                    let align = if style.align_self == AlignSelf::Auto {
                        as_self(ctx.tree.style(ctx.node).align_items)
                    } else {
                        style.align_self
                    };
                    if axis == 1 && !orthogonal && align == AlignSelf::Baseline {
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
        let specified = resolve_length(style.size[child_axis], None, calc)?;
        let min_size = resolve_length(style.min_size[child_axis], None, calc)?;
        let max_size = resolve_length(style.max_size[child_axis], None, calc)?;
        let padding =
            resolve_lengths(style.padding, [inline_basis; 4], calc)?.map(Option::unwrap_or_default);
        let edges = logical_sides(style.writing, style.border)[child_axis]
            .into_iter()
            .chain(logical_sides(style.writing, sides(padding))[child_axis])
            .fold(LayoutUnit::ZERO, |sum, value| sum + value);
        let outer_size = |v: LayoutUnit| {
            if style.box_sizing == BoxSizing::ContentBox {
                v + edges
            } else {
                v.max(edges)
            }
        };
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
        let minimum = if let Some(size) = specified.or(min_size) {
            outer_size(size).min(max_bound)
        } else if matches!(
            style.overflow[child_axis],
            Overflow::Visible | Overflow::Clip
        ) {
            min_content
        } else {
            edges
        };
        let contribution = Contribution {
            minimum: minimum + margins,
            explicit_minimum: specified
                .or(min_size)
                .map_or(edges, outer_size)
                .min(max_bound)
                + margins,
            min_content: min_content + margins,
            max_content: max_content + margins,
        };
        let span = self.range(item, axis);
        if axis == 0 {
            self.inline_contributions.insert(index, contribution);
        }
        self.axes[axis]
            .as_mut()
            .unwrap()
            .contribution(span, contribution);
        Ok(())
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
        self.laid_out.push(LaidOutItem { id, geometry });
    }

    fn logical_size(&self) -> [LayoutUnit; 2] {
        let edges = self.geometry.as_ref().unwrap().edges;
        std::array::from_fn(|axis| self.axes[axis].as_ref().unwrap().inner + edges[axis])
    }

    fn place_child(&mut self, ctx: &StepContext<'_>, index: usize) {
        let LaidOutItem { id, geometry } = &self.laid_out[index];
        let f = ctx.arena.get(*id);
        let writing = self.geometry.as_ref().unwrap().writing;
        let size = logical_size(writing, f.size);
        let item = self.item(index);
        let row = self.range(item, 1);
        let column = self.range(item, 0).start;
        let mut offset = std::array::from_fn(|axis| geometry.offset(axis, size[axis]));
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
        let offset = physical_offset(writing, self.logical_size(), size, offset);
        self.overflow = union(self.overflow, border_box(f.size), offset);
        self.overflow = union(self.overflow, f.overflow, offset);
        self.children.push(PlacedChild {
            offset,
            fragment: *id,
        });
    }

    fn publish(&mut self, ctx: &StepContext<'_>) {
        let geometry = self.geometry.as_ref().unwrap();
        let proof = if geometry.definite_block {
            HeightProof::Definite
        } else if self.measured_block {
            HeightProof::Measured
        } else {
            HeightProof::Unproved
        };
        self.refs.root = Some(ctx.arena.insert(Fragment {
            node: ctx.node,
            key: ctx.key.expect("grid layout has a space key"),
            size: physical_size(geometry.writing, self.logical_size()),
            children: std::mem::take(&mut self.children).into(),
            out_of_flow: std::mem::take(&mut self.out_of_flow).into_boxed_slice(),
            baselines: Baselines {
                first: self.baselines.first.map(|(_, value)| value),
                last: self.baselines.last.map(|(_, value)| value),
            },
            padding: geometry.padding,
            border: geometry.border,
            overflow: self.overflow,
            proof,
            provisional: ctx.provisional,
            ..Default::default()
        }));
        self.phase = Phase::Release;
    }
}

impl SolverFrame for GridFrame {
    fn step(&mut self, ctx: &mut StepContext<'_>, budget: &mut Budget) -> FrameStep {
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
                    Pending::Layout(index, geometry) => {
                        let FrameAnswer::Layout(id) = answer else {
                            panic!("grid child layout returned intrinsic sizes")
                        };
                        self.record_layout(ctx, index, geometry, id);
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
                Phase::Place => match self.placement.as_mut().unwrap().step(ctx, &self.options) {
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
                    match sizing.step(ctx, &self.options, axis, count) {
                        Progress::Continue => {}
                        Progress::Refused(error) => return FrameStep::Refuse(error),
                        Progress::Collect(index) => match self.collect(ctx, axis, index) {
                            Ok(Some(question)) => return question,
                            Ok(None) => (),
                            Err(error) => return error.into(),
                        },
                        Progress::Done if matches!(self.kind, QuestionKind::Intrinsic(_)) => {
                            let size = sizing.inner + self.geometry.as_ref().unwrap().edges[0];
                            if let Some(min_content) = self.intrinsic_min {
                                return FrameStep::Finish(FrameAnswer::Intrinsic(MinMaxSizes {
                                    min_content,
                                    max_content: size.max(min_content),
                                }));
                            }
                            self.intrinsic_min = Some(size);
                            if let Err(error) = self.start_axis(ctx, 0, None) {
                                return error.into();
                            }
                        }
                        Progress::Done if sizing.needs_definite_pass() => {
                            let inner = sizing.inner;
                            if let Err(error) = self.start_axis(ctx, axis, Some(inner)) {
                                return error.into();
                            }
                        }
                        Progress::Done if axis == 0 => {
                            if let Err(error) = self.start_axis(ctx, 1, None) {
                                return error.into();
                            }
                        }
                        Progress::Done => {
                            self.overflow = border_box(physical_size(
                                self.geometry.as_ref().unwrap().writing,
                                self.logical_size(),
                            ));
                            self.phase = Phase::Layout;
                        }
                    }
                }
                Phase::Layout => {
                    if let Some(&item) = self.placement.as_ref().unwrap().items.get(self.index) {
                        let geometry = match self.item_geometry(ctx, item, false) {
                            Ok(geometry) => geometry,
                            Err(error) => return error.into(),
                        };
                        let question = Self::child_question(
                            ctx,
                            item,
                            QuestionKind::Layout(geometry.space.clone()),
                        );
                        self.pending = Some(Pending::Layout(self.index, geometry));
                        self.index += 1;
                        return question;
                    }
                    self.index = 0;
                    self.phase = Phase::Position;
                }
                Phase::Position => {
                    if self.index < self.laid_out.len() {
                        self.place_child(ctx, self.index);
                        self.index += 1;
                    } else {
                        self.index = 0;
                        self.phase = Phase::OutOfFlow;
                    }
                }
                Phase::OutOfFlow => {
                    if let Some(&node) =
                        self.placement.as_ref().unwrap().out_of_flow.get(self.index)
                    {
                        let geometry = self.geometry.as_ref().unwrap();
                        self.out_of_flow.push(OutOfFlow {
                            node,
                            static_position: physical_offset(
                                geometry.writing,
                                self.logical_size(),
                                [LayoutUnit::ZERO; 2],
                                geometry.start.map(|v| i64::from(v.raw())),
                            ),
                        });
                        self.index += 1;
                    } else {
                        self.phase = Phase::Publish;
                    }
                }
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
