use crate::alignment::*;
use crate::distribution::{Resolution, Target};
use crate::fast_path::{in_flow, Admission, Bases, Children, Stack};
use crate::geometry::*;
use crate::item::*;
use exact_layout::*;
use std::collections::{BTreeMap, VecDeque};

#[derive(Default)]
struct Line {
    start: usize,
    end: usize,
    hypothetical: LayoutSum,
    extras: i64,
    bases: Bases,
    cross: U,
    ascent: Option<U>,
    descent: U,
    main_used: i64,
    auto_margins: usize,
}

#[derive(Clone, Copy)]
enum Phase {
    InlineSize,
    InlineSizeAnswer,
    Collect,
    Base,
    BaseFitAnswer(U),
    BaseAnswer,
    Line,
    Minimum,
    MinimumAnswer,
    Resolve,
    Cross,
    CrossAnswer(bool),
    Pack,
    Place,
    PlaceAnswer,
    Descendants,
    Positioned,
    PositionedAnswer([i64; 2]),
    Finish,
}

enum Lengths {
    Stack(Stack),
    General(Resolution),
}

pub(crate) struct Layout {
    c: Container,
    space: ConstraintSpace,
    phase: Phase,
    children: Children,
    in_source_order: VecDeque<NodeKey>,
    ordered: BTreeMap<(i32, usize), NodeKey>,
    positioned: Vec<NodeKey>,
    admission: Admission,
    fast: bool,
    items: Vec<Item>,
    targets: Vec<Target>,
    lines: Vec<Line>,
    line: usize,
    i: usize,
    natural_main: U,
    main: U,
    cross: U,
    ratio_block_floor: bool,
    cross_sum: i64,
    resolution: Option<Lengths>,
    main_cursor: i64,
    cross_cursor: i64,
    line_offset: i64,
    auto_index: usize,
    descendants: usize,
    placed: Vec<PlacedChild>,
    oof: Vec<OutOfFlow>,
    bounds: [i64; 4],
    baselines: Baselines,
    first_aligned: bool,
    last_aligned: bool,
    proved: bool,
}

impl Layout {
    pub fn new(
        node: NodeKey,
        space: ConstraintSpace,
        ctx: &StepContext<'_>,
        enable_fast: bool,
        classify: crate::ReplacedItem,
    ) -> Result<Self, UnitDiagnostic> {
        let s = ctx.tree.style(node);
        let c = Container::new(s, &space, ctx.tree.calc_table())?;
        let admission = Admission::new(node, s, c, &space, ctx.tree.calc_table());
        let empty = ctx.tree.children(node).is_empty();
        let intrinsic_ratio =
            s.aspect_ratio.is_some() && c.inner[1].is_none() && !space.ignore_own_size[1];
        Ok(Self {
            c,
            space,
            phase: if empty {
                Phase::Finish
            } else if c.inner[0].is_none() && (c.main == 0 || intrinsic_ratio) {
                Phase::InlineSize
            } else {
                Phase::Collect
            },
            children: Children::new(node),
            in_source_order: VecDeque::new(),
            ordered: BTreeMap::new(),
            positioned: vec![],
            admission,
            fast: enable_fast,
            items: vec![],
            targets: vec![],
            lines: vec![],
            line: 0,
            i: 0,
            natural_main: ZERO,
            main: c.used_inner(c.main, ZERO),
            cross: c.used_inner(1 - c.main, ZERO),
            ratio_block_floor: s.aspect_ratio.is_some()
                && s.min_size[1] == LengthValue::Auto
                && matches!(s.overflow[1], Overflow::Visible | Overflow::Clip)
                && !classify(ctx.tree, node),
            cross_sum: 0,
            resolution: None,
            main_cursor: 0,
            cross_cursor: 0,
            line_offset: 0,
            auto_index: 0,
            descendants: 0,
            placed: vec![],
            oof: vec![],
            bounds: [0; 4],
            baselines: Baselines::default(),
            first_aligned: false,
            last_aligned: false,
            proved: true,
        })
    }
    fn add_to_line(&mut self, ctx: &StepContext<'_>) {
        let item = self.items.last().unwrap();
        let s = ctx.tree.style(item.node);
        let c = self.c;
        let a = c.main;
        let target = Target::new(item.target(s));
        let extras = item.margin_sum(c, a) + i64::from(item.metrics.edges[item.axis].raw());
        let outer = extras + i64::from(target.hypothetical().raw());
        let parent = ctx.tree.style(ctx.node);
        let gap = i64::from(c.gap[a].raw());
        let limit = self.wrap_limit();
        if self.lines.last().is_none_or(|l| {
            parent.flex_wrap != FlexWrap::Nowrap
                && limit.is_some_and(|v| l.hypothetical.raw() + gap + outer > i64::from(v.raw()))
        }) {
            if let Some(l) = self.lines.last() {
                self.natural_main = self.natural_main.max(l.hypothetical.saturate_to_unit());
            }
            self.lines.push(Line {
                start: self.targets.len(),
                end: self.targets.len(),
                ..Default::default()
            });
        }
        let l = self.lines.last_mut().unwrap();
        let gap = if l.start == l.end { 0 } else { gap };
        l.end += 1;
        l.extras += extras + gap;
        l.hypothetical = LayoutSum::from_raw(l.hypothetical.raw() + gap + outer);
        l.bases.add(item.node, target.css.base, s);
        l.auto_margins += c.sides(a).iter().filter(|&&i| item.auto[i]).count();
        self.targets.push(target);
    }
    fn measure_base(&mut self, ctx: &StepContext<'_>) -> FrameStep {
        let item = self.items.last().unwrap();
        if item.base.is_none() || (item.minimum.is_none() && !item.deferred) {
            self.phase = Phase::BaseAnswer;
            return FrameStep::Ask(item.content_question(
                ctx.tree.style(item.node),
                self.c,
                ctx,
                self.space.env,
            ));
        }
        self.add_to_line(ctx);
        self.phase = Phase::Base;
        FrameStep::Continue
    }
    fn wrap_limit(&self) -> Option<U> {
        let a = self.c.main;
        self.c.inner[a].or_else(|| {
            let max = self.c.metrics.max[a];
            let available = match self.space.available[a] {
                Available::Definite(v) if a == 0 => v,
                Available::MinContent => ZERO,
                _ => U::MAX,
            };
            (max.min(available) < U::MAX)
                .then_some((max.min(available) - self.c.metrics.edges[a]).max(ZERO))
        })
    }
    fn begin_cross(&mut self) {
        let l = &self.lines[self.line];
        self.i = l.start;
        self.phase = Phase::Cross;
    }
    fn inner(&self) -> [U; 2] {
        if self.c.main == 0 {
            [self.main, self.cross]
        } else {
            [self.cross, self.main]
        }
    }
    fn used_inner(&self, axis: usize, content: U) -> U {
        let used = self.c.used_inner(axis, content);
        if axis == 1 && self.c.ratio_block && self.ratio_block_floor {
            let m = self.c.metrics;
            used.max(m.clamp(axis, content + m.edges[axis]) - m.edges[axis])
        } else {
            used
        }
    }
    fn collect_cross(&mut self, ctx: &StepContext<'_>, measure: bool) {
        let FrameAnswer::Layout(id) = child_answer(ctx) else {
            panic!("expected a flex item fragment")
        };
        let f = ctx.arena.get(id);
        let c = self.c;
        let b = 1 - c.main;
        let item = &mut self.items[self.i];
        let l = &mut self.lines[self.line];
        self.proved &= b != 1 || f.proof != HeightProof::Unproved;
        item.natural = dimensions(f.size, c.writing)[b];
        let [before, after] = c.sides(b);
        let outer = item.natural + item.margin[before] + item.margin[after];
        l.cross = l.cross.max(outer);
        if c.main == 0
            && item.align == AlignItems::Baseline
            && !item.auto[before]
            && !item.auto[after]
        {
            let baseline = f
                .baselines
                .first
                .filter(|_| item.swap == 0)
                .unwrap_or(item.natural);
            item.baseline = if c.flex_reverse[b] {
                item.natural - baseline
            } else {
                baseline
            };
            let ascent = item.baseline + item.margin[before];
            l.ascent = Some(l.ascent.map_or(ascent, |old| old.max(ascent)));
            l.descent = l
                .descent
                .max(item.natural - item.baseline + item.margin[after]);
        }
        if !measure {
            item.final_id = Some(OwnedFragment::borrow(ctx.arena, id));
        }
        l.main_used += i64::from(self.targets[self.i].size.raw());
        self.i += 1;
        self.phase = Phase::Cross;
    }
    fn pack(&mut self, s: &BoxStyle) {
        let c = self.c;
        let b = 1 - c.main;
        let free = i64::from(self.cross.raw()) - self.cross_sum;
        let n = self.lines.len();
        let l = &mut self.lines[self.line];
        let stretch = matches!(
            s.align_content,
            AlignContent::Stretch | AlignContent::Normal
        ) && free > 0;
        self.line_offset = self.cross_cursor;
        if s.flex_wrap == FlexWrap::Nowrap {
            l.cross = self.cross;
        } else if stretch {
            let share = |i: usize| (i as i128 * i128::from(free) / n as i128) as i64;
            l.cross = l.cross + unit(share(self.line + 1) - share(self.line));
        } else {
            self.line_offset +=
                Packing::lines(s.align_content, c.flex_reverse[b]).before(self.line, n, free);
        }
        self.cross_cursor += i64::from(l.cross.raw()) + i64::from(c.gap[b].raw());
        self.main_cursor = 0;
        self.auto_index = 0;
        self.i = l.start;
        self.phase = Phase::Place;
    }
    fn place(&mut self, ctx: &StepContext<'_>) -> FrameStep {
        let c = self.c;
        let a = c.main;
        let b = 1 - a;
        let l = &self.lines[self.line];
        let item = &self.items[self.i];
        let id = item.final_id.as_ref().unwrap().id;
        let f = ctx.arena.get(id);
        let size = dimensions(f.size, c.writing);
        let free = i64::from(self.main.raw()) - l.extras - l.main_used;
        let [before, after] = c.sides(a);
        self.main_cursor += i64::from(item.margin[before].raw());
        self.auto_index += usize::from(item.auto[before]);
        let distribute_auto = l.auto_margins > 0 && free > 0;
        let offset =
            if distribute_auto {
                (i128::from(free) * self.auto_index as i128 / l.auto_margins as i128) as i64
            } else {
                Packing::justify(ctx.tree.style(ctx.node).justify_content, c.flex_reverse[a])
                    .before(self.i - l.start, l.end - l.start, free)
            };
        let mut pos = [0; 2];
        pos[a] = self.main_cursor + offset;
        self.auto_index += usize::from(item.auto[after]);
        self.main_cursor += i64::from(size[a].raw())
            + i64::from(item.margin[after].raw())
            + i64::from(c.gap[a].raw());
        let [before, after] = c.sides(b);
        let free_cross =
            i64::from(l.cross.raw()) - i64::from(size[b].raw()) - item.margin_sum(c, b);
        let delta = if item.auto[before] || item.auto[after] {
            if item.auto[before] {
                free_cross.max(0) / (1 + i64::from(item.auto[after]))
            } else {
                0
            }
        } else if item.align == AlignItems::Baseline && a == 0 {
            i64::from((l.ascent.unwrap_or(ZERO) - item.baseline - item.margin[before]).raw())
        } else {
            cross_offset(item.align, c.flex_reverse[b], free_cross)
        };
        pos[b] = self.line_offset + i64::from(item.margin[before].raw()) + delta;
        let flow_offset = c.point(pos, size, self.inner());
        let style = ctx.tree.style(item.node);
        let mut offset = flow_offset;
        if style.position == Position::Relative {
            match c.relative_offset(style.inset, self.inner(), ctx.tree.calc_table()) {
                Ok(shift) => {
                    offset.x = offset.x + shift.x;
                    offset.y = offset.y + shift.y;
                }
                Err(error) => return error.into(),
            }
        }
        self.placed.push(PlacedChild {
            offset,
            fragment: id,
        });
        let aligned = item.align == AlignItems::Baseline && !item.auto[before] && !item.auto[after];
        let block_start = match c.writing.mode {
            WritingMode::HorizontalTb => flow_offset.y,
            WritingMode::VerticalLr => flow_offset.x,
            WritingMode::VerticalRl => {
                self.inner()[1] + c.metrics.edges[1] - flow_offset.x - size[1]
            }
        };
        if self.line == 0 && (self.baselines.first.is_none() || aligned && !self.first_aligned) {
            self.baselines.first = Some(
                block_start
                    + f.baselines
                        .first
                        .filter(|_| item.swap == 0)
                        .unwrap_or(size[1]),
            );
            self.first_aligned = aligned;
        }
        if self.line + 1 == self.lines.len() && (!self.last_aligned || aligned) {
            self.baselines.last = Some(
                block_start
                    + f.baselines
                        .last
                        .filter(|_| item.swap == 0)
                        .unwrap_or(size[1]),
            );
            self.last_aligned = aligned;
        }
        self.proved &= f.proof != HeightProof::Unproved;
        let o = f.overflow;
        for (axis, (start, flow_start, extent, overflow_start, overflow_extent)) in [
            (offset.x, flow_offset.x, f.size.width, o.x, o.width),
            (offset.y, flow_offset.y, f.size.height, o.y, o.height),
        ]
        .into_iter()
        .enumerate()
        {
            let visible = style.overflow[physical(axis, style.writing)] == Overflow::Visible;
            let start = i64::from(start.raw());
            let flow_start = i64::from(flow_start.raw());
            let lo = if visible {
                overflow_start.min(ZERO)
            } else {
                ZERO
            };
            let hi = if visible {
                i64::from(overflow_start.raw()) + i64::from(overflow_extent.raw())
            } else {
                0
            };
            let [near, far] = if axis == 0 { [3, 1] } else { [0, 2] };
            let logical = physical(axis, c.writing);
            let padding = side_array(c.metrics.padding);
            let low_margin = i64::from(item.margin[near].max(ZERO).raw());
            let high_margin = i64::from(item.margin[far].max(ZERO).raw());
            let near_padding = if c.reverse[logical] {
                padding[near]
            } else {
                ZERO
            };
            let far_padding = if c.reverse[logical] {
                ZERO
            } else {
                padding[far]
            };
            let margin_start = -low_margin - i64::from(near_padding.raw());
            let margin_end = i64::from(extent.raw()) + high_margin + i64::from(far_padding.raw());
            let visual_start = start + i64::from(lo.raw());
            let visual_end = start + hi.max(i64::from(extent.raw()));
            self.bounds[axis] = self.bounds[axis]
                .min(visual_start)
                .min(flow_start + margin_start);
            self.bounds[axis + 2] = self.bounds[axis + 2]
                .max(visual_end)
                .max(flow_start + margin_end);
        }
        self.descendants = 0;
        self.phase = Phase::Descendants;
        FrameStep::Continue
    }
    fn position(&mut self, node: NodeKey, size: [U; 2], margins: [i64; 2], ctx: &StepContext<'_>) {
        let c = self.c;
        let parent = ctx.tree.style(ctx.node);
        let a = c.main;
        let b = 1 - a;
        let outer = [0, 1].map(|axis| i64::from(size[axis].raw()) + margins[axis]);
        let mut pos = [0; 2];
        pos[a] = Packing::justify(parent.justify_content, c.flex_reverse[a]).before(
            0,
            1,
            i64::from(self.main.raw()) - outer[a],
        );
        pos[b] = cross_offset(
            align(parent, ctx.tree.style(node)),
            c.flex_reverse[b],
            i64::from(self.cross.raw()) - outer[b],
        );
        let outer = outer.map(unit);
        let mut corner = c.point(pos, outer, self.inner());
        let [right, bottom] = c.writing.reversed_physical_axes();
        let physical = physical_size(outer, c.writing);
        if right {
            corner.x = corner.x + physical.width;
        }
        if bottom {
            corner.y = corner.y + physical.height;
        }
        self.oof.push(OutOfFlow {
            node,
            static_position: corner,
            static_writing: c.writing,
            containing_block: None,
        });
        self.i += 1;
        self.phase = Phase::Positioned;
    }
    pub fn step(
        &mut self,
        ctx: &mut StepContext<'_>,
        classify: crate::ReplacedItem,
        #[cfg(debug_assertions)] budget: &mut Budget,
    ) -> FrameStep {
        let c = self.c;
        let a = c.main;
        let b = 1 - a;
        let parent = ctx.tree.style(ctx.node);
        match self.phase {
            Phase::InlineSize => {
                self.phase = Phase::InlineSizeAnswer;
                return FrameStep::Ask(Question {
                    node: ctx.node,
                    solver: Solver::Flex,
                    kind: QuestionKind::Intrinsic(intrinsic_input(ctx.tree, ctx.node, &self.space)),
                });
            }
            Phase::InlineSizeAnswer => {
                let FrameAnswer::Intrinsic(sizes) = child_answer(ctx) else {
                    panic!("expected intrinsic flex sizes")
                };
                let border = match self.space.available[0] {
                    Available::MinContent => sizes.min_content,
                    Available::MaxContent => sizes.max_content,
                    Available::Definite(v) => v.min(sizes.max_content).max(sizes.min_content),
                };
                if let Err(error) = self.c.set_intrinsic_inline(
                    parent,
                    border,
                    !self.space.ignore_own_size[1],
                    ctx.tree.calc_table(),
                ) {
                    return error.into();
                }
                self.phase = Phase::Collect;
            }
            Phase::Collect => match self.children.step(ctx.tree) {
                Some(Some(node)) => {
                    let s = ctx.tree.style(node);
                    if in_flow(s) {
                        if let Err(error) =
                            self.admission
                                .item(node, parent, s, c, ctx.tree.calc_table())
                        {
                            return error.into();
                        }
                        if s.order == 0 {
                            self.in_source_order.push_back(node);
                        } else {
                            self.ordered.insert((s.order, self.ordered.len()), node);
                        }
                    } else {
                        self.positioned.push(node);
                    }
                }
                Some(None) => (),
                None => {
                    self.fast &= self.admission.finish(ctx.node).is_none();
                    self.phase = Phase::Base;
                }
            },
            Phase::Base => {
                let negative_order = self
                    .ordered
                    .first_key_value()
                    .is_some_and(|(&(order, _), _)| order < 0);
                let next = if negative_order {
                    self.ordered.pop_first().map(|(_, n)| n)
                } else {
                    self.in_source_order
                        .pop_front()
                        .or_else(|| self.ordered.pop_first().map(|(_, n)| n))
                };
                if let Some(node) = next {
                    let s = ctx.tree.style(node);
                    let item = match Item::new(node, parent, s, c, ctx.tree.calc_table()) {
                        Ok(item) => item,
                        Err(error) => return error.into(),
                    };
                    let fit = item.fit_inline_question(s, c, ctx, self.space.env);
                    self.items.push(item);
                    if let Some((offer, question)) = fit {
                        self.phase = Phase::BaseFitAnswer(offer);
                        return FrameStep::Ask(question);
                    }
                    return self.measure_base(ctx);
                } else {
                    if let Some(l) = self.lines.last() {
                        self.natural_main =
                            self.natural_main.max(l.hypothetical.saturate_to_unit());
                    }
                    let mut content = self.natural_main;
                    if let (0, Available::Definite(v)) = (a, self.space.available[a]) {
                        content = content.min((v - c.metrics.edges[a]).max(ZERO));
                    }
                    self.main = self.used_inner(a, content);
                    self.phase = Phase::Line;
                }
            }
            Phase::BaseFitAnswer(offer) => {
                let FrameAnswer::Intrinsic(sizes) = child_answer(ctx) else {
                    panic!("expected the flex item's intrinsic inline sizes")
                };
                let item = self.items.last_mut().unwrap();
                item.cross = Some(
                    item.metrics
                        .clamp(0, offer.min(sizes.max_content).max(sizes.min_content)),
                );
                return self.measure_base(ctx);
            }
            Phase::BaseAnswer => {
                self.proved &= a != 1 || ctx.child_proof != Some(HeightProof::Unproved);
                self.items
                    .last_mut()
                    .unwrap()
                    .read_content(ctx, classify, self.space.available[a]);
                self.add_to_line(ctx);
                self.phase = Phase::Base;
            }
            Phase::Line => {
                if self.line == self.lines.len() {
                    self.cross = self.used_inner(b, unit(self.cross_sum));
                    self.line = 0;
                    self.i = 0;
                    self.phase = if self.lines.is_empty() {
                        Phase::Positioned
                    } else {
                        Phase::Pack
                    };
                } else {
                    let l = &self.lines[self.line];
                    let capacity = i64::from(self.main.raw()) - l.extras;
                    self.fast &= l
                        .bases
                        .exit(capacity, l.hypothetical.raw() - l.extras)
                        .is_none();
                    self.i = l.start;
                    let growing = l.hypothetical.raw() < i64::from(self.main.raw());
                    let resolution = if self.fast {
                        Lengths::Stack(Stack::new(
                            capacity,
                            &l.bases,
                            &self.targets[l.start..l.end],
                        ))
                    } else {
                        Lengths::General(Resolution::new(capacity, growing))
                    };
                    #[cfg(debug_assertions)]
                    if let Some(counts) = budget.flex_paths.as_mut().filter(|c| c.node == ctx.node)
                    {
                        match resolution {
                            Lengths::Stack(_) => counts.stack += 1,
                            Lengths::General(_) => counts.general += 1,
                        }
                    }
                    self.resolution = Some(resolution);
                    self.phase = if !growing
                        && l.bases.shrink.is_some()
                        && l.hypothetical.raw() > i64::from(self.main.raw())
                    {
                        Phase::Minimum
                    } else {
                        Phase::Resolve
                    };
                }
            }
            Phase::Minimum => {
                if self.i == self.lines[self.line].end {
                    self.phase = Phase::Resolve;
                } else {
                    let item = &self.items[self.i];
                    if item.minimum.is_none() && self.targets[self.i].css.shrink > 0. {
                        self.phase = Phase::MinimumAnswer;
                        return FrameStep::Ask(item.content_question(
                            ctx.tree.style(item.node),
                            c,
                            ctx,
                            self.space.env,
                        ));
                    }
                    self.i += 1;
                }
            }
            Phase::MinimumAnswer => {
                self.proved &= a != 1 || ctx.child_proof != Some(HeightProof::Unproved);
                let item = &mut self.items[self.i];
                item.read_content(ctx, classify, self.space.available[a]);
                self.targets[self.i].css.min = item.minimum.unwrap();
                self.i += 1;
                self.phase = Phase::Minimum;
            }
            Phase::Resolve => {
                let l = &self.lines[self.line];
                let targets = &mut self.targets[l.start..l.end];
                let done = match self.resolution.as_mut().unwrap() {
                    Lengths::Stack(path) => path.step(targets),
                    Lengths::General(rounds) => rounds.step(targets),
                };
                if done {
                    self.begin_cross();
                }
            }
            Phase::Cross => {
                let l = &mut self.lines[self.line];
                if self.i == l.end {
                    l.cross = l.cross.max(l.ascent.unwrap_or(ZERO) + l.descent);
                    self.cross_sum += i64::from(l.cross.raw());
                    if self.line > 0 {
                        self.cross_sum += i64::from(c.gap[b].raw());
                    }
                    self.line += 1;
                    self.phase = Phase::Line;
                } else {
                    let item = &self.items[self.i];
                    let growing_ratio_cross = b == 1 && c.ratio_block && self.ratio_block_floor;
                    let known = if parent.flex_wrap == FlexWrap::Nowrap {
                        c.inner[b]
                    } else {
                        None
                    };
                    let stretch = known.filter(|_| item.stretch).map(|v| (v, c.definite[b]));
                    let measure =
                        item.stretch && (growing_ratio_cross || (stretch.is_none() && !self.fast));
                    self.phase = Phase::CrossAnswer(measure);
                    return FrameStep::Ask(item.layout_question(
                        ctx.tree.style(item.node),
                        c,
                        self.space.env,
                        self.targets[self.i].size,
                        stretch,
                        measure,
                    ));
                }
            }
            Phase::CrossAnswer(measure) => self.collect_cross(ctx, measure),
            Phase::Pack => self.pack(parent),
            Phase::Place => {
                let l = &self.lines[self.line];
                if self.i == l.end {
                    self.line += 1;
                    if self.line == self.lines.len() {
                        self.i = 0;
                        self.phase = Phase::Positioned;
                    } else {
                        self.phase = Phase::Pack;
                    }
                } else {
                    let item = &self.items[self.i];
                    if item.final_id.is_none() {
                        self.phase = Phase::PlaceAnswer;
                        return FrameStep::Ask(item.layout_question(
                            ctx.tree.style(item.node),
                            c,
                            self.space.env,
                            self.targets[self.i].size,
                            Some((l.cross, true)),
                            false,
                        ));
                    }
                    return self.place(ctx);
                }
            }
            Phase::PlaceAnswer => {
                let FrameAnswer::Layout(id) = child_answer(ctx) else {
                    panic!("expected stretched fragment")
                };
                self.items[self.i].final_id = Some(OwnedFragment::borrow(ctx.arena, id));
                return self.place(ctx);
            }
            Phase::Descendants => {
                let last = self.placed.last().unwrap();
                let child = ctx.arena.get(last.fragment);
                if let Some(o) = child.out_of_flow.get(self.descendants) {
                    self.oof.push(o.forwarded(last.offset, &child, ctx.tree));
                    self.descendants += 1;
                } else {
                    self.i += 1;
                    self.phase = Phase::Place;
                }
            }
            Phase::Positioned => {
                if let Some(&node) = self.positioned.get(self.i) {
                    let s = ctx.tree.style(node);
                    let item = match Item::new(node, parent, s, c, ctx.tree.calc_table()) {
                        Ok(item) => item,
                        Err(error) => return error.into(),
                    };
                    let margins = [0, 1].map(|axis| item.margin_sum(c, axis));
                    if let [Some(w), Some(h)] = item.metrics.size {
                        let sizes = [item.metrics.clamp(0, w), item.metrics.clamp(1, h)];
                        self.position(node, [sizes[item.swap], sizes[1 ^ item.swap]], margins, ctx);
                    } else {
                        let inner = self.inner();
                        let mut space = item.base_space(s, c, self.space.env);
                        space.fixed = [None; 2];
                        space.available = [
                            Available::Definite(inner[item.swap]),
                            Available::Definite(inner[1 ^ item.swap]),
                        ];
                        space.percent_basis = [Some(inner[item.swap]), Some(inner[1 ^ item.swap])];
                        self.phase = Phase::PositionedAnswer(margins);
                        return FrameStep::Ask(Question {
                            node,
                            solver: solver(s),
                            kind: QuestionKind::Measure(space),
                        });
                    }
                } else {
                    self.phase = Phase::Finish;
                }
            }
            Phase::PositionedAnswer(margins) => {
                let FrameAnswer::Layout(id) = child_answer(ctx) else {
                    panic!("expected positioned size")
                };
                self.position(
                    self.positioned[self.i],
                    dimensions(ctx.arena.get(id).size, c.writing),
                    margins,
                    ctx,
                );
            }
            Phase::Finish => {
                let inner = self.inner();
                let size = physical_size(
                    [inner[0] + c.metrics.edges[0], inner[1] + c.metrics.edges[1]],
                    c.writing,
                );
                let [x, y, r, b] = self.bounds;
                let overflow = LayoutRect {
                    x: unit(x),
                    y: unit(y),
                    width: unit(r.max(i64::from(size.width.raw())) - x),
                    height: unit(b.max(i64::from(size.height.raw())) - y),
                };
                let definite = c.definite[1] && (!c.ratio_block || c.definite[0]);
                let proof = if definite && c.inner[1] == Some(inner[1]) {
                    HeightProof::Definite
                } else if self.proved {
                    HeightProof::Measured
                } else {
                    HeightProof::Unproved
                };
                let id = ctx.arena.insert(Fragment {
                    node: ctx.node,
                    key: ctx.key.unwrap(),
                    size,
                    overflow,
                    proof,
                    padding: c.metrics.padding,
                    border: c.metrics.border,
                    baselines: self.baselines,
                    children: std::mem::take(&mut self.placed).into(),
                    out_of_flow: std::mem::take(&mut self.oof).into(),
                    provisional: ctx.provisional,
                    ..Default::default()
                });
                return FrameStep::Finish(FrameAnswer::Layout(id));
            }
        }
        FrameStep::Continue
    }
}
