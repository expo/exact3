//! Resumable block and inline formatting (LLP 1186).
#![forbid(unsafe_code)]
mod bands;
mod flow;
mod geometry;
mod inline;
mod line_output;
mod position;
mod shaper;

use exact_layout::*;
use flow::Child;
use geometry::*;
use inline::{InlineStep, Paragraph};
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

enum Phase {
    Init,
    Children,
    MaxMeasure,
    NaturalWidth,
    Inline,
    Flow,
    Intrinsic(NodeKey),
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
    balance: Option<exact_text::lines::BalancePolicy>,
    font_services: Option<Box<dyn Shaper>>,
    kind: QuestionKind,
    space: ConstraintSpace,
    metrics: Metrics,
    phase: Phase,
    index: usize,
    /// display: contents children being walked, with the next index in each.
    walk: Vec<(NodeKey, usize)>,
    child: Option<Child>,
    paragraph: Option<Paragraph>,
    arena: Option<FragmentArena>,
    refs: Vec<FragmentId>,
    root: Option<FragmentId>,
    owned_exclusions: Option<ExclusionSpaceId>,
    dirty_exclusions: bool,
    rects: Vec<ExclusionRect>,
    band_edges: BTreeSet<U>,
    indexed_edges: usize,
    children: Vec<PlacedChild>,
    pending_oof: VecDeque<OutOfFlow>,
    exported: Vec<OutOfFlow>,
    position: Option<position::Positioned>,
    bubbles: VecDeque<Bubble>,
    cursor: LayoutSum,
    leading: MarginStrut,
    resolved_leading: U,
    pending: MarginStrut,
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
    overflow: LayoutRect,
    measured: bool,
}
impl BlockFrame {
    pub fn new(kind: &QuestionKind) -> Self {
        let space = match kind {
            QuestionKind::Intrinsic(i) => ConstraintSpace {
                writing: i.writing,
                env: i.env,
                percent_basis: i.percent_basis,
                fixed: [None, i.definite_block.map(|v| (v, Definite(true)))],
                ignore_own_size: [i.ignore_preferred_inline_size, false],
                ..Default::default()
            },
            QuestionKind::Layout(s) | QuestionKind::Measure(s) => s.clone(),
        };
        Self {
            shape_bands: None,
            balance: None,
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
            children: vec![],
            pending_oof: VecDeque::new(),
            exported: vec![],
            position: None,
            bubbles: VecDeque::new(),
            cursor: LayoutSum::ZERO,
            leading: MarginStrut::default(),
            resolved_leading: Z,
            pending: MarginStrut::default(),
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
            overflow: LayoutRect::default(),
            measured: true,
        }
    }
    /// Metrics, fallback, segmentation and capabilities for this frame's host.
    /// Glyph requests still cross the job's ticketed batch boundary.
    pub fn with_font_services(mut self, host: Box<dyn Shaper>) -> Self {
        self.font_services = Some(host);
        self
    }
    pub fn with_inline_policies(
        mut self,
        bands: Option<BandResolver>,
        balance: Option<exact_text::lines::BalancePolicy>,
    ) -> Self {
        self.shape_bands = bands;
        self.balance = balance;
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
    fn child_space(&self, ctx: &StepContext<'_>, n: NodeKey) -> ConstraintSpace {
        let basis = [
            self.metrics.inner(0),
            self.metrics.inner(1).filter(|_| self.metrics.definite[1]),
        ];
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
        let r = f.overflow;
        let x = self.overflow.x.min(offset.x + r.x);
        let y = self.overflow.y.min(offset.y + r.y);
        self.overflow = LayoutRect {
            x,
            y,
            width: (self.overflow.x + self.overflow.width).max(offset.x + r.x + r.width) - x,
            height: (self.overflow.y + self.overflow.height).max(offset.y + r.y + r.height) - y,
        };
        if !f.out_of_flow.is_empty() {
            self.bubbles.push_back(Bubble {
                fragment: f,
                offset,
                index: 0,
            });
        }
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
        let s = ctx.tree.style(ctx.node);
        if s.display == Display::None {
            // CSS Display 3 §2.6: no box; reached only as a job's root.
            self.phase = Phase::Publish;
            return FrameStep::Continue;
        }
        match Metrics::new(s, &self.space, ctx.tree.calc_table()) {
            Ok(metrics) => self.metrics = metrics,
            Err(error) => return error.into(),
        }
        self.separate =
            ctx.tree.parent(ctx.node).is_none() || self.space.new_formatting_context || separate(s);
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
        self.own_text = !ctx.tree.text(ctx.node).is_empty();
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
        } else if !self.intrinsic() && self.metrics.size[0].is_none() {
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
                }),
            });
        }
        FrameStep::Continue
    }
    fn complete_flow(&mut self) {
        let mut end = self.cursor;
        if (self.separate || !self.metrics.collapses_end()) && !self.adjoins {
            end = end.add_unit(sum(self.pending));
        }
        if self.separate {
            end = end.max(LayoutSum::ZERO.add_unit(self.float_bottom))
        }
        self.height = self
            .metrics
            .used(1, end.sub_unit(self.metrics.start.y).saturate_to_unit());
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
                if ctx.tree.text(n).is_empty() {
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
            self.paragraph = Some(Paragraph::new(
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
        self.bump();
        let s = ctx.tree.style(n);
        if s.display == Display::None {
            return FrameStep::Continue;
        }
        if positioned(s) {
            if !self.intrinsic() {
                let writing = ctx.tree.style(ctx.node).writing;
                let x = match self.metrics.inner(0) {
                    Some(inner) if writing.direction == Direction::Rtl => {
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
            // A contribution keeps a ratio-derived width; only the box's own
            // used width yields to wider content.
            return FrameStep::Finish(FrameAnswer::Intrinsic(MinMaxSizes {
                min_content: self.metrics.preferred(0, self.intrinsics.min_content),
                max_content: self.metrics.preferred(0, self.intrinsics.max_content),
            }));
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
        } else if !self.separate && self.metrics.collapses_end() {
            self.pending
        } else {
            MarginStrut::default()
        };
        let out = if self.separate {
            None
        } else {
            self.exclusion_id(ctx)
        };
        self.overflow.width = self
            .overflow
            .width
            .max(size.width - self.overflow.x)
            .max(self.width + self.metrics.start.x - self.overflow.x);
        self.overflow.height = self.overflow.height.max(size.height - self.overflow.y);
        let id = ctx.arena.insert(Fragment {
            node: ctx.node,
            key: ctx.key.unwrap(),
            size,
            lines,
            children: std::mem::take(&mut self.children).into(),
            padding: self.metrics.padding,
            border: Some(ctx.tree.style(ctx.node))
                .filter(|s| s.display != Display::None)
                .map_or_else(LayoutSides::default, |s| s.border),
            baselines: self.baselines,
            overflow: self.overflow,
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
                space.fixed[0] = Some((w, Definite(false)));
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
                let m = match sides(
                    ctx.tree.style(n).margin,
                    self.metrics.inner(0),
                    ctx.tree.calc_table(),
                ) {
                    Ok(margin) => margin,
                    Err(error) => return error.into(),
                };
                self.intrinsics.min_content = self
                    .intrinsics
                    .min_content
                    .max(v.min_content + m.left + m.right);
                self.intrinsics.max_content = self
                    .intrinsics
                    .max_content
                    .max(v.max_content + m.left + m.right);
                self.phase = Phase::Children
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
        let result = self.advance(ctx, budget);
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
