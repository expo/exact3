use crate::alignment::*;
use crate::distribution::{Resolution, Target};
use crate::fast_path::{in_flow, Admission, Bases, Stack};
use crate::geometry::*;
use crate::item::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use alloc::collections::{BTreeMap, VecDeque};
use exact_layout::*;
use exact_layout_block::positioned::{PositionedBox, PositionedStep};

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
    ResumeCheck,
    InlineSize,
    InlineSizeAnswer,
    Collect,
    Base,
    BaseFitAnswer(U, bool),
    BaseAnswer(bool),
    Line,
    Minimum,
    MinimumFitAnswer(U),
    MinimumAnswer,
    Resolve,
    Cross,
    CrossFitAnswer(Available),
    CrossAnswer(bool),
    Pack,
    Place,
    PlaceAnswer,
    Descendants,
    Positioned,
    ResolvePositioned,
    PositionedDescendants,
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
    children: BoxChildren,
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
    placed: ChildList,
    pending_oof: VecDeque<OutOfFlow>,
    oof: Vec<OutOfFlow>,
    position: Option<PositionedBox>,
    positioned_refs: Vec<OwnedFragment>,
    arena: FragmentArena,
    bounds: ScrollContent,
    baselines: Baselines,
    first_aligned: bool,
    last_aligned: bool,
    proved: bool,
    pub independent: bool,
    resume: Option<Box<dyn crate::resume::Resuming>>,
}

/// A frame holds a fragment for each item it laid out: the arena takes the items of a
/// frame that ends, one a step.
impl Drop for Layout {
    fn drop(&mut self) {
        self.arena.retire_list(core::mem::take(&mut self.items));
        self.arena
            .retire_list(core::mem::take(&mut self.positioned_refs));
    }
}
impl Layout {
    #[cfg(debug_assertions)]
    pub fn scroll_visits(&self) -> u32 {
        self.bounds.visits()
    }

    pub fn new(
        node: NodeKey,
        space: ConstraintSpace,
        ctx: &StepContext<'_>,
        enable_fast: bool,
    ) -> Result<Self, UnitDiagnostic> {
        let s = ctx.tree.style(node);
        let c = Container::new(s, &space, ctx.tree.calc_table())?;
        let admission = Admission::new(node, s, &c, &space, ctx.tree.calc_table());
        let empty = ctx.tree.children(node).is_empty() && !rendered_text(ctx.tree, node);
        let intrinsic_ratio = s.aspect_ratio.is_some()
            && c.inner[1].is_none()
            && !space.ignore_own_size[0]
            && !space.ignore_own_size[1];
        let ratio_inline_floor = c.ratio_axis == Some(0)
            && s.min_size[0] == LengthValue::Auto
            && matches!(s.overflow[0], Overflow::Visible | Overflow::Clip)
            && !s.leaf_sizing.is_replaced();
        Ok(Self {
            c,
            space,
            phase: if empty {
                Phase::Finish
            } else if ratio_inline_floor
                || (c.inner[0].is_none() && (c.main == 0 || intrinsic_ratio))
            {
                Phase::InlineSize
            } else {
                Phase::Collect
            },
            children: BoxChildren::new(node),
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
                && !s.leaf_sizing.is_replaced(),
            cross_sum: 0,
            resolution: None,
            main_cursor: 0,
            cross_cursor: 0,
            line_offset: 0,
            auto_index: 0,
            descendants: 0,
            placed: ChildList::default(),
            pending_oof: VecDeque::new(),
            oof: vec![],
            position: None,
            positioned_refs: vec![],
            arena: ctx.arena.clone(),
            bounds: ScrollContent::default(),
            baselines: Baselines::default(),
            first_aligned: false,
            last_aligned: false,
            proved: true,
            independent: enable_fast
                && ctx.prior.is_some()
                && crate::resume::column(&c, s)
                && !rendered_text(ctx.tree, node),
            resume: None,
        })
    }
    pub fn resume(&mut self, resume: Box<dyn crate::resume::Resuming>) {
        self.resume = Some(resume);
        self.phase = Phase::ResumeCheck;
        self.fast = false;
    }
    fn restart(&mut self, ctx: &StepContext<'_>) -> FrameStep {
        *self = match Self::new(ctx.node, self.space.clone(), ctx, true) {
            Ok(layout) => layout,
            Err(e) => return e.into(),
        };
        FrameStep::Continue
    }
    fn add_to_line(&mut self, ctx: &StepContext<'_>) {
        let item = self.items.last().unwrap();
        let s = ctx.tree.style(item.node);
        let c = &self.c;
        let a = c.main;
        let mut target = Target::new(item.target(s));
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
        target.through = l.bases.grows;
        l.auto_margins += c.sides(a).iter().filter(|&&i| item.auto[i]).count();
        self.targets.push(target);
    }
    fn measure_base(&mut self, ctx: &StepContext<'_>, fitted_inline: Option<U>) -> FrameStep {
        let item = self.items.last().unwrap();
        if item.base.is_none() || (item.minimum.is_none() && !item.deferred) {
            let style = ctx.tree.style(item.node);
            let mut q = item.content_question(style, &self.c, ctx, self.space.env, fitted_inline);
            let single_pass_column = self.c.main == 1
                && self.c.definite[0]
                && ctx.tree.style(ctx.node).flex_wrap == FlexWrap::Nowrap
                && self.space.fragmentainer.is_none();
            let natural = single_pass_column
                && item.stretch
                && item.cross.is_none()
                && !item.basis_definite
                && fitted_inline.is_none()
                && style.flex_grow == 0.
                && style.writing.mode == WritingMode::HorizontalTb
                && style.aspect_ratio.is_none()
                && style.size[1] == LengthValue::Auto
                && style.min_size[1] == LengthValue::Auto
                && style.max_size[1] == LengthValue::Auto
                && (ctx
                    .tree
                    .leaf_source(item.node)
                    .flatten()
                    .is_some_and(|s| s.natural_block_is_final())
                    || natural_block_row(ctx.tree, item.node, style, 4));
            if natural {
                let QuestionKind::Measure(mut space) = q.kind else {
                    unreachable!()
                };
                space.ignore_own_size[1] = false;
                q.kind = QuestionKind::Layout(space);
            }
            self.phase = Phase::BaseAnswer(natural);
            return FrameStep::Ask(q);
        }
        self.add_to_line(ctx);
        self.phase = Phase::Base;
        FrameStep::Continue
    }
    fn wrap_limit(&self) -> Option<U> {
        let a = self.c.main;
        self.c.inner[a].or_else(|| {
            let available = match self.space.available[a] {
                Available::Definite(v) if a == 0 => Some(v),
                Available::MinContent => Some(ZERO),
                _ => self.c.metrics.max[a],
            }?;
            Some((self.c.metrics.clamp(a, available) - self.c.metrics.edges[a]).max(ZERO))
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
        if axis == 1 && self.c.ratio_axis == Some(1) && self.ratio_block_floor {
            let m = self.c.metrics;
            used.max(m.clamp(axis, content + m.edges[axis]) - m.edges[axis])
        } else {
            used
        }
    }
    fn collect_cross(
        &mut self,
        ctx: &StepContext<'_>,
        id: FragmentId,
        measure: bool,
        #[cfg(debug_assertions)] budget: &mut Budget,
    ) {
        let f = ctx.arena.get(id);
        let c = &self.c;
        let b = 1 - c.main;
        let item = &mut self.items[self.i];
        let l = &mut self.lines[self.line];
        self.proved &= b != 1 || f.proof != HeightProof::Unproved;
        item.natural = dimensions(f.size, c.writing)[b];
        let [before, after] = c.sides(b);
        let outer = item.natural + item.margin[before] + item.margin[after];
        l.cross = l.cross.max(outer);
        if item.align == AlignItems::Baseline && !item.auto[before] && !item.auto[after] {
            #[cfg(debug_assertions)]
            {
                budget.layout_work.flex_baseline_items += 1;
            }
            item.baseline = if c.main == 0 {
                let baseline = f.baselines.first.unwrap_or(item.natural);
                if c.flex_reverse[b] {
                    item.natural - baseline
                } else {
                    baseline
                }
            } else if c.reverse[b] {
                item.natural
            } else {
                ZERO
            };
            let ascent = item.baseline + item.margin[before];
            let descent = item.natural - item.baseline + item.margin[after];
            l.descent = l.ascent.map_or(descent, |_| l.descent.max(descent));
            l.ascent = Some(l.ascent.map_or(ascent, |old| old.max(ascent)));
        }
        if !measure {
            item.final_id = Some(OwnedFragment::borrow(ctx.arena, id));
        }
        l.main_used += i64::from(self.targets[self.i].size.raw());
        self.i += 1;
        self.phase = Phase::Cross;
    }
    fn pack(&mut self, s: &BoxStyle) {
        let c = &self.c;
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
            let share = |i| share_prefix(free, i, n, c.flex_reverse[b]);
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
        let c = &self.c;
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
                share_prefix(free, self.auto_index, l.auto_margins, c.flex_reverse[a])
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
        } else if item.align == AlignItems::Baseline {
            i64::from((l.ascent.unwrap_or(ZERO) - item.baseline - item.margin[before]).raw())
        } else {
            cross_offset(item.align, c.flex_reverse[b], free_cross)
        };
        pos[b] = self.line_offset + i64::from(item.margin[before].raw()) + delta;
        let flow_offset = c.point(pos, size, self.inner());
        let style = ctx.tree.style(item.node);
        let mut offset = flow_offset;
        if style.position == Position::Relative {
            match relative_offset(
                style.inset,
                [
                    Some(self.inner()[0]),
                    c.definite[1].then_some(self.inner()[1]),
                ],
                c.writing,
                ctx.tree.calc_table(),
            ) {
                Ok(shift) => {
                    offset.x = offset.x + shift.x;
                    offset.y = offset.y + shift.y;
                }
                Err(error) => return error.into(),
            }
        }
        self.independent = self.independent && crate::resume::contained(&f, style, offset.x, c);
        let placed = PlacedChild {
            offset,
            fragment: id,
        };
        self.placed.extend([(ctx.arena, placed)]);
        let aligned = item.align == AlignItems::Baseline && !item.auto[before] && !item.auto[after];
        let block_start = flow_offset.y;
        // With no aligned participant, a reversed row exports the
        // fallback of the item at its inline start, visited last.
        let reverse_row = c.main == 0 && c.flex_reverse[0];
        let reverse_lines = c.main == 0 && c.flex_reverse[1];
        let first_line = if reverse_lines {
            self.lines.len() - 1
        } else {
            0
        };
        let last_line = self.lines.len() - 1 - first_line;
        if self.line == first_line
            && (self.baselines.first.is_none() || !self.first_aligned && (aligned || reverse_row))
        {
            self.baselines.first = Some(block_start + f.baselines.first.unwrap_or(size[1]));
            self.first_aligned = aligned;
        }
        if self.line == last_line && (!self.last_aligned || aligned) {
            self.baselines.last = Some(block_start + f.baselines.last.unwrap_or(size[1]));
            self.last_aligned = aligned;
        }
        self.proved &= f.proof != HeightProof::Unproved;
        let parent = ctx.tree.style(ctx.node);
        let scrolling = parent.is_scroll_container();
        if scrolling {
            let port = parent.scrollport(self.border_size());
            let axes = self.scroll_axes();
            self.bounds
                .include_in_flow(f.overflow_for_parent(style), offset, port, axes);
        } else {
            self.bounds.include(f.overflow_for_parent(style), offset);
        }
        // Only a scroll container's area holds the in-flow rectangle with
        // its margins and end padding (CSS Overflow 3 §2.2). Any other flex
        // container projects what its items show: a relatively shifted item
        // where it is drawn.
        if scrolling {
            self.bounds.include_flow(
                flow_offset,
                f.size,
                outer(item.margin),
                c.metrics.padding,
                c.physical_reverse(),
            );
        }
        self.descendants = 0;
        self.phase = Phase::Descendants;
        FrameStep::Continue
    }
    fn position(&mut self, node: NodeKey, ctx: &StepContext<'_>) {
        let c = &self.c;
        let parent = ctx.tree.style(ctx.node);
        let a = c.main;
        let b = 1 - a;
        let mut sides = [StaticAlignment::Near; 2];
        sides[physical(a, c.writing)] = Packing::justify(parent.justify_content, c.flex_reverse[a])
            .static_alignment(c.flex_reverse[a], c.reverse[a]);
        let alignment = match align(parent, ctx.tree.style(node)) {
            AlignItems::Baseline => AlignItems::Start,
            other => other,
        };
        sides[physical(b, c.writing)] = cross_packing(alignment, c.flex_reverse[b])
            .static_alignment(c.flex_reverse[b], c.reverse[b]);
        self.pending_oof.push_back(OutOfFlow {
            node,
            static_position: LayoutPoint {
                x: c.metrics.padding.left + c.metrics.border.left,
                y: c.metrics.padding.top + c.metrics.border.top,
            },
            static_writing: c.writing,
            static_rect: Some(StaticPositionRect {
                size: physical_size(self.inner(), c.writing),
                align: sides,
            }),
            containing_block: None,
        });
        self.i += 1;
    }
    fn forward_descendant(&mut self, ctx: &StepContext<'_>) -> bool {
        let last = *self.placed.get(self.placed.len() - 1).unwrap();
        let child = ctx.arena.get(last.fragment);
        if let Some(entry) = child.out_of_flow.get(self.descendants) {
            self.pending_oof
                .push_back(entry.forwarded(last.offset, &child, ctx.tree));
            self.descendants += 1;
            return true;
        }
        false
    }
    fn resolve_positioned(&mut self, ctx: &StepContext<'_>) -> FrameStep {
        if self.position.is_none() {
            let Some(entry) = self.pending_oof.pop_front() else {
                self.phase = Phase::Finish;
                return FrameStep::Continue;
            };
            let style = ctx.tree.style(ctx.node);
            let child = ctx.tree.style(entry.node);
            if !self.space.layout_root
                && entry.containing_block.is_none()
                && (style.position == Position::Static || child.position == Position::Fixed)
            {
                self.oof.push(entry);
                return FrameStep::Continue;
            }
            let c = &self.c;
            let b = c.metrics.border;
            let size = self.border_size();
            let cb = PositioningContainer {
                padding_box: LayoutRect {
                    x: b.left,
                    y: b.top,
                    width: size.width - b.left - b.right,
                    height: size.height - b.top - b.bottom,
                },
                writing: c.writing,
            };
            match PositionedBox::new(entry, solver(child), cb, self.space.env, ctx.tree) {
                Ok(position) => self.position = Some(position),
                Err(error) => return error.into(),
            }
        }
        match self.position.as_mut().unwrap().step(ctx) {
            PositionedStep::Ask(question) => FrameStep::Ask(question),
            PositionedStep::Place(id, offset) => {
                self.position = None;
                let fragment = ctx.arena.get(id);
                let overflow = fragment.overflow_for_parent(ctx.tree.style(fragment.node));
                let parent = ctx.tree.style(ctx.node);
                if parent.is_scroll_container() {
                    let port = parent.scrollport(self.border_size());
                    let axes = self.scroll_axes();
                    self.bounds
                        .include_positioned(overflow, offset, fragment.size, port, axes);
                } else {
                    self.bounds.include(overflow, offset);
                }
                self.positioned_refs
                    .push(OwnedFragment::borrow(ctx.arena, id));
                let placed = PlacedChild {
                    fragment: id,
                    offset,
                };
                self.placed.extend([(ctx.arena, placed)]);
                self.descendants = 0;
                self.phase = Phase::PositionedDescendants;
                FrameStep::Continue
            }
        }
    }
    fn border_size(&self) -> LayoutSize {
        let c = &self.c;
        let inner = self.inner();
        physical_size(
            [inner[0] + c.metrics.edges[0], inner[1] + c.metrics.edges[1]],
            c.writing,
        )
    }
    /// A flex scroll container's reversed physical axes.
    fn scroll_axes(&self) -> [bool; 2] {
        self.c.physical_reverse()
    }
    pub fn step(
        &mut self,
        ctx: &mut StepContext<'_>,
        #[cfg(debug_assertions)] budget: &mut Budget,
    ) -> FrameStep {
        let c = &self.c;
        let a = c.main;
        let b = 1 - a;
        let parent = ctx.tree.style(ctx.node);
        match self.phase {
            Phase::ResumeCheck => {
                match self
                    .resume
                    .as_mut()
                    .unwrap()
                    .check(ctx, c, &mut self.in_source_order)
                {
                    None => return self.restart(ctx),
                    Some(true) => {
                        self.phase = if self.in_source_order.is_empty() {
                            Phase::Finish
                        } else {
                            Phase::Base
                        }
                    }
                    Some(false) => (),
                }
            }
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
                let border = if let Some(inline) = c.inner[0] {
                    // A transferred preferred inline size uses the min-content
                    // floor before line collection (CSS Sizing 4 §4.3).
                    (inline + c.metrics.edges[0]).max(sizes.min_content)
                } else {
                    match self.space.available[0] {
                        Available::MinContent => sizes.min_content,
                        Available::MaxContent => sizes.max_content,
                        Available::Definite(v) => v.min(sizes.max_content).max(sizes.min_content),
                    }
                };
                if let Err(error) = self.c.set_intrinsic_inline(
                    parent,
                    border,
                    !self.space.ignore_own_size[1],
                    ctx.tree.calc_table(),
                ) {
                    return error.into();
                }
                // Chrome re-resolves percentage bases on wrapped rows
                // after determining the used min-content width.
                if a == 0
                    && parent.flex_wrap != FlexWrap::Nowrap
                    && self.space.available[0] == Available::MinContent
                {
                    let width = self.c.inner[0].unwrap();
                    self.c.definite[0] = true;
                    self.space.available[0] = Available::Definite(width + self.c.metrics.edges[0]);
                }
                if self.c.definite[0] {
                    self.c.gap[0] =
                        match resolve_length(parent.gap[0], self.c.inner[0], ctx.tree.calc_table())
                        {
                            Ok(gap) => gap.unwrap_or(ZERO).max(ZERO),
                            Err(error) => return error.into(),
                        };
                }
                self.phase = Phase::Collect;
            }
            Phase::Collect => match self.children.step(ctx.tree) {
                Some(Some(node)) => {
                    #[cfg(debug_assertions)]
                    {
                        budget.layout_work.flex_items += 1;
                    }
                    let s = ctx.tree.style(node);
                    self.independent = self.independent
                        && ctx.tree.parent(node) == Some(ctx.node)
                        && crate::resume::item(s, parent);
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
                // The lists of items take their room once: a list that doubled would
                // move half the items in one step.
                if self.items.capacity() == 0 {
                    let items = self.in_source_order.len() + self.ordered.len();
                    self.items = Vec::with_capacity(items);
                    self.targets = Vec::with_capacity(items);
                }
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
                    let mut fitted_minimum = false;
                    let mut fit = item.fit_inline_question(s, c, ctx, self.space.env, false);
                    if fit.is_none()
                        && (item.base.is_none() || (item.minimum.is_none() && !item.deferred))
                        && !s.leaf_sizing.is_replaced()
                    {
                        fit = item.fit_inline_question(s, c, ctx, self.space.env, true);
                        fitted_minimum = fit.is_some();
                    }
                    self.items.push(item);
                    if let Some((offer, question)) = fit {
                        self.phase = Phase::BaseFitAnswer(offer, fitted_minimum);
                        return FrameStep::Ask(question);
                    }
                    return self.measure_base(ctx, None);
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
            Phase::BaseFitAnswer(offer, fitted_minimum) => {
                let FrameAnswer::Intrinsic(sizes) = child_answer(ctx) else {
                    panic!("expected the flex item's intrinsic inline sizes")
                };
                let item = self.items.last_mut().unwrap();
                let inline = item.fitted_inline(offer, sizes);
                if !fitted_minimum {
                    item.cross = Some(inline);
                }
                return self.measure_base(ctx, fitted_minimum.then_some(inline));
            }
            Phase::BaseAnswer(natural) => {
                if natural {
                    let FrameAnswer::Layout(id) = child_answer(ctx) else {
                        unreachable!()
                    };
                    self.items.last_mut().unwrap().final_id =
                        Some(OwnedFragment::borrow(ctx.arena, id));
                }
                self.proved &= a != 1 || ctx.child_proof != Some(HeightProof::Unproved);
                self.items
                    .last_mut()
                    .unwrap()
                    .read_content(ctx, self.space.available[a], c);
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
                        let style = ctx.tree.style(item.node);
                        // A replaced item's host measurement supplies its
                        // content suggestion without a fitted inline probe.
                        if !style.leaf_sizing.is_replaced() {
                            if let Some((offer, question)) =
                                item.fit_inline_question(style, c, ctx, self.space.env, true)
                            {
                                self.phase = Phase::MinimumFitAnswer(offer);
                                return FrameStep::Ask(question);
                            }
                        }
                        self.phase = Phase::MinimumAnswer;
                        return FrameStep::Ask(item.content_question(
                            style,
                            c,
                            ctx,
                            self.space.env,
                            None,
                        ));
                    }
                    self.i += 1;
                }
            }
            Phase::MinimumFitAnswer(offer) => {
                let FrameAnswer::Intrinsic(sizes) = child_answer(ctx) else {
                    panic!("expected the flex item's intrinsic inline sizes");
                };
                let item = &self.items[self.i];
                self.phase = Phase::MinimumAnswer;
                return FrameStep::Ask(item.content_question(
                    ctx.tree.style(item.node),
                    c,
                    ctx,
                    self.space.env,
                    Some(item.fitted_inline(offer, sizes)),
                ));
            }
            Phase::MinimumAnswer => {
                self.proved &= a != 1 || ctx.child_proof != Some(HeightProof::Unproved);
                let item = &mut self.items[self.i];
                item.read_content(ctx, self.space.available[a], c);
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
                    let item = &mut self.items[self.i];
                    if let Some(natural) = item.final_id.take() {
                        let target = self.targets[self.i].size + item.metrics.edges[1];
                        let frag = ctx.arena.get(natural.id);
                        if target == frag.size.height
                            && frag.proof != HeightProof::Unproved
                            && frag.out_of_flow.is_empty()
                            && frag.scroll.is_none()
                        {
                            self.collect_cross(
                                ctx,
                                natural.id,
                                false,
                                #[cfg(debug_assertions)]
                                budget,
                            );
                            return FrameStep::Continue;
                        }
                    }
                    let style = ctx.tree.style(item.node);
                    let growing_ratio_cross =
                        b == 1 && c.ratio_axis == Some(1) && self.ratio_block_floor;
                    let known = if parent.flex_wrap == FlexWrap::Nowrap {
                        c.inner[b]
                    } else {
                        None
                    };
                    let stretch = known.filter(|_| item.stretch).map(|v| (v, c.definite[b]));
                    let measure =
                        item.stretch && (growing_ratio_cross || (stretch.is_none() && !self.fast));
                    self.phase = Phase::CrossAnswer(measure);
                    let mut question = item.layout_question(
                        style,
                        c,
                        self.space.env,
                        self.targets[self.i].size,
                        stretch,
                        measure,
                        item.uses_ratio_content_floor(style) && !style.leaf_sizing.is_replaced(),
                    );
                    if let Some(offer) =
                        item.wrapped_cross_fit(style, c, ctx.tree, &self.space, &mut question.kind)
                    {
                        self.phase = Phase::CrossFitAnswer(offer);
                    }
                    return FrameStep::Ask(question);
                }
            }
            Phase::CrossFitAnswer(offer) => {
                let FrameAnswer::Intrinsic(sizes) = child_answer(ctx) else {
                    panic!("expected hypothetical cross contributions")
                };
                let item = &mut self.items[self.i];
                let style = ctx.tree.style(item.node);
                let fitted = item.fitted_inline(
                    match offer {
                        Available::Definite(width) => width,
                        Available::MaxContent => sizes.max_content,
                        Available::MinContent => sizes.min_content,
                    },
                    sizes,
                );
                // A stretched item is measured and stretched later; any other
                // keeps the fit-content size as its final cross size.
                let measure = item.stretch;
                if !measure {
                    item.cross = Some(fitted);
                }
                let mut question = item.layout_question(
                    style,
                    c,
                    self.space.env,
                    self.targets[self.i].size,
                    None,
                    measure,
                    item.uses_ratio_content_floor(style) && !style.leaf_sizing.is_replaced(),
                );
                let (QuestionKind::Measure(space) | QuestionKind::Layout(space)) =
                    &mut question.kind
                else {
                    unreachable!()
                };
                space.fixed[0] = Some((fitted, Definite(true)));
                space.available[0] = Available::Definite(fitted);
                self.phase = Phase::CrossAnswer(measure);
                return FrameStep::Ask(question);
            }
            Phase::CrossAnswer(measure) => {
                let FrameAnswer::Layout(id) = child_answer(ctx) else {
                    unreachable!()
                };
                self.collect_cross(
                    ctx,
                    id,
                    measure,
                    #[cfg(debug_assertions)]
                    budget,
                );
            }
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
                        let style = ctx.tree.style(item.node);
                        let ratio_content_floor = item.uses_ratio_content_floor(style)
                            && !style.leaf_sizing.is_replaced();
                        // Chrome keeps the preferred percentage basis when
                        // stretching leaves the measured ratio item unchanged.
                        let measured_auto =
                            parent.flex_wrap != FlexWrap::Nowrap || c.inner[b].is_none();
                        let unchanged_ratio_size = ratio_content_floor
                            && item.axis == 0
                            && measured_auto
                            && item.stretched(c, l.cross) == item.natural;
                        self.phase = Phase::PlaceAnswer;
                        return FrameStep::Ask(item.layout_question(
                            style,
                            c,
                            self.space.env,
                            self.targets[self.i].size,
                            (!unchanged_ratio_size).then_some((l.cross, true)),
                            false,
                            ratio_content_floor,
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
                if !self.forward_descendant(ctx) {
                    self.i += 1;
                    self.phase = Phase::Place;
                }
            }
            Phase::Positioned => {
                if let Some(&node) = self.positioned.get(self.i) {
                    self.position(node, ctx);
                } else {
                    self.phase = Phase::ResolvePositioned;
                }
            }
            Phase::ResolvePositioned => return self.resolve_positioned(ctx),
            Phase::PositionedDescendants => {
                if !self.forward_descendant(ctx) {
                    self.phase = Phase::ResolvePositioned;
                }
            }
            Phase::Finish => {
                if let Some(resume) = self.resume.as_mut() {
                    if !self.independent {
                        return self.restart(ctx);
                    }
                    match resume.place(ctx, c, &self.placed) {
                        None => return self.restart(ctx),
                        Some(false) => return FrameStep::Continue,
                        Some(true) => (),
                    }
                    let Some((joined, height, baselines)) =
                        self.resume.take().unwrap().finish(ctx, c)
                    else {
                        return self.restart(ctx);
                    };
                    self.main = height;
                    self.cross = c.inner[0].unwrap();
                    self.baselines = baselines;
                    // The rows solved give way to the column's list.
                    self.placed = joined;
                } else {
                    self.independent &= self.placed.len() == ctx.tree.children(ctx.node).len()
                        && self.main < U::MAX - c.metrics.edges[1]
                        && self.proved;
                }
                let inner = self.inner();
                let size = self.border_size();
                let scroll = self.bounds.finish(parent, size, self.scroll_axes());
                let overflow = scroll.map_or_else(
                    || self.bounds.border_overflow(size),
                    |scroll| scroll.border_overflow(size),
                );
                let definite = c.definite[1] && (c.ratio_axis != Some(1) || c.definite[0]);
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
                    scroll,
                    proof,
                    padding: c.metrics.padding,
                    border: parent.border,
                    baselines: self.baselines,
                    children: core::mem::take(&mut self.placed),
                    out_of_flow: core::mem::take(&mut self.oof).into(),
                    provisional: ctx.provisional,
                    ..Default::default()
                });
                return FrameStep::Finish(FrameAnswer::Layout(id));
            }
        }
        FrameStep::Continue
    }
}

/// Whether a block container in a single-line horizontal flex column is guaranteed to
/// produce the exact same fragment when laid out at its natural block size as when laid
/// out with that height fixed (LLP 1190 C9.2): no block-axis percentage or calc in its
/// subtree, static horizontal block flow, visible overflow, no fragmentation, and every
/// participating child is either a leaf whose natural block size is final or recursively
/// such a block container.
fn natural_block_row(tree: &dyn LayoutTree, node: NodeKey, s: &BoxStyle, depth: u8) -> bool {
    if depth == 0
        || s.display != Display::Block
        || s.position != Position::Static
        || s.float != FloatSide::None
        || s.writing.mode != WritingMode::HorizontalTb
        || s.aspect_ratio.is_some()
        || s.size[1] != LengthValue::Auto
        || s.min_size[1] != LengthValue::Auto
        || s.max_size[1] != LengthValue::Auto
        || s.overflow != [Overflow::Visible; 2]
        || s.columns.is_some()
        || !tree.text(node).is_empty()
        || tree.text_style(node).properties.is_some()
    {
        return false;
    }
    let deps = tree.deps(node);
    if deps.percentage[1] != 0 || deps.calc[1] != 0 {
        return false;
    }
    let children = tree.children(node);
    if children.is_empty() {
        return true;
    }
    if children.len() > 8 {
        return false;
    }
    for &c in children {
        let cs = tree.style(c);
        if cs.display == Display::None {
            continue;
        }
        if cs.position != Position::Static
            || cs.float != FloatSide::None
            || cs.writing.mode != WritingMode::HorizontalTb
            || cs.aspect_ratio.is_some()
            || cs.size[1] != LengthValue::Auto
            || cs.min_size[1] != LengthValue::Auto
            || cs.max_size[1] != LengthValue::Auto
        {
            return false;
        }
        let leaf_final = tree
            .leaf_source(c)
            .flatten()
            .is_some_and(|src| src.natural_block_is_final());
        if !leaf_final && !natural_block_row(tree, c, cs, depth - 1) {
            return false;
        }
    }
    true
}
