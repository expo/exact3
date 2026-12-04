//! A contiguous inline run shares a paragraph and asks the frame stack for its atomics.
use super::{geometry::*, shaper::BatchShaper, *};
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use core::task::Poll as Ready;
use exact_layout::no_std_collections::HashMap;
use exact_text::{
    items::{ItemKind, Items},
    lines::{BalancedLines, LineJob, Preparation, Prepared, Settings},
};

const STYLE_CHUNK_SHIFT: usize = 8;
const STYLE_CHUNK_LEN: usize = 1 << STYLE_CHUNK_SHIFT;
const STYLE_CHUNK_MASK: usize = STYLE_CHUNK_LEN - 1;

struct Span {
    node: NodeKey,
    next: usize,
    style: Option<usize>,
}
pub(crate) struct Paragraph {
    items: Items,
    minimum_items: Option<Items>,
    style_chunks: Vec<Vec<TextStyle>>,
    style_gather: usize,
    styles: alloc::rc::Rc<Vec<TextStyle>>,
    stack: Vec<Span>,
    atomic: Option<(NodeKey, usize)>,
    shrink: Option<(NodeKey, usize)>,
    float: Option<Child>,
    text_cursor: Option<(NodeKey, usize, usize)>,
    fragments: SlabMap<FragmentId>,
    piece_indices: SlabMap<u32>,
    prepared: Option<Prepared>,
    preparing: Option<(
        Preparation<BatchShaper>,
        alloc::rc::Rc<crate::shaper::PreparationReply>,
    )>,
    job: LineJob,
    min_pass: bool,
    intrinsic_width: U,
    shaper: BatchShaper,
    waiting: bool,
    configured: usize,
    source: usize,
    committed: usize,
    replay: usize,
    start: LayoutPoint,
    initialized: bool,
    bands: bands::Bands,
    indexed: usize,
    emit: Option<crate::line_output::LineOutput>,
    balanced: Option<Box<BalancedLines>>,
    /// By text style index: the inline boxes with block-axis padding or
    /// border that enclose its text, each as the text style that gives its
    /// content area and the padding plus border above and below it.
    box_edges: HashMap<usize, Vec<(usize, [U; 2])>>,
    shifts: Option<crate::line_output::Shifts>,
    /// The `calc()` vertical alignments, renumbered for the paragraph.
    vertical_calc: Vec<CalcExpression>,
    /// Floats with content before them in the paragraph, by source offset:
    /// each enters the exclusion space when the line holding it is broken.
    deferred: alloc::collections::VecDeque<(usize, NodeKey)>,
    /// A deferred float being laid out, and whether the line job restarts
    /// after it.
    placing: Option<(Child, bool)>,
    /// The run was opened by its first box, which it takes whatever follows.
    opener: bool,
    /// In-flow inline content has been met in the run.
    inline_met: bool,
}
pub(crate) enum InlineStep {
    Work(FrameStep),
    Done,
}

/// The inline phase a frame built with inline formatting starts.
/// What a frame with an inline phase keeps between its runs.
#[derive(Default)]
pub(crate) struct Held {
    pub(crate) balance: Option<exact_text::lines::BalancePolicy>,
    /// The look-ahead of the positioned boxes before a run, made and read
    /// only by a frame registered with it.
    pub(crate) lookahead: Option<Box<dyn core::any::Any>>,
}

/// The paragraph of a run that starts at the frame's cursor.
fn start(f: &mut BlockFrame, ctx: &StepContext<'_>, text: Option<NodeKey>) -> Paragraph {
    let y = if f.adjoins {
        f.cursor()
    } else {
        f.cursor() + sum(f.pending)
    };
    f.own_text = false;
    f.phase = Phase::Inline;
    Paragraph::new(ctx, point(f.metrics.start.x, y), text, f.intrinsic())
}

pub(crate) fn paragraph(f: &mut BlockFrame, ctx: &StepContext<'_>, text: Option<NodeKey>) {
    f.paragraph = Some(Box::new(start(f, ctx, text)));
}

struct ClampedParagraph(Paragraph, core::num::NonZeroU32);

pub(crate) fn clamped_paragraph(f: &mut BlockFrame, ctx: &StepContext<'_>, text: Option<NodeKey>) {
    let paragraph = start(f, ctx, text);
    f.paragraph = Some(match ctx.tree.paragraph_limit(ctx.node) {
        Some(limit) => Box::new(ClampedParagraph(paragraph, limit)),
        None => Box::new(paragraph),
    });
}

impl InlinePhase for ClampedParagraph {
    fn step(
        &mut self,
        frame: &mut BlockFrame,
        ctx: &StepContext<'_>,
        budget: &mut Budget,
    ) -> InlineStep {
        let paragraph = &mut self.0;
        if paragraph.emit.is_none() && paragraph.committed == self.1.get() as usize {
            return paragraph.finish_pass(frame);
        }
        paragraph.step(frame, ctx, budget)
    }
    fn retire(&mut self, arena: &FragmentArena) {
        self.0.retire(arena);
    }
}

impl InlinePhase for Paragraph {
    fn step(
        &mut self,
        f: &mut BlockFrame,
        ctx: &StepContext<'_>,
        budget: &mut Budget,
    ) -> InlineStep {
        Paragraph::step(self, f, ctx, budget)
    }
    fn retire(&mut self, arena: &FragmentArena) {
        self.job.retire(arena);
        if let Some(balanced) = &mut self.balanced {
            balanced.retire(arena);
        }
        self.prepared = None;
        self.preparing = None;
        arena.retire_values(core::mem::take(&mut self.box_edges));
        arena.retire_values(core::mem::take(&mut self.style_chunks));
        if let Some(styles) = alloc::rc::Rc::get_mut(&mut self.styles) {
            arena.retire_values(core::mem::take(styles));
        }
    }
}
impl Paragraph {
    pub fn new(
        ctx: &StepContext<'_>,
        start: LayoutPoint,
        text: Option<NodeKey>,
        intrinsic: bool,
    ) -> Self {
        let mut p = Self {
            items: Items::default(),
            minimum_items: intrinsic.then(Items::default),
            style_chunks: vec![vec![baseline(ctx.tree.text_style(ctx.node))]],
            style_gather: 0,
            styles: alloc::rc::Rc::default(),
            stack: vec![],
            atomic: None,
            shrink: None,
            float: None,
            text_cursor: None,
            fragments: SlabMap::default(),
            piece_indices: SlabMap::default(),
            prepared: None,
            preparing: None,
            job: LineJob::default(),
            min_pass: false,
            intrinsic_width: Z,
            shaper: BatchShaper::default(),
            waiting: false,
            configured: 0,
            source: 0,
            committed: 0,
            replay: 0,
            start,
            initialized: false,
            bands: bands::Bands::default(),
            indexed: 0,
            emit: None,
            box_edges: HashMap::new(),
            shifts: None,
            vertical_calc: Vec::new(),
            deferred: Default::default(),
            placing: None,
            balanced: None,
            opener: text.is_none(),
            inline_met: text.is_some(),
        };
        if let Some(node) = text {
            p.anonymous_text(ctx, node);
        }
        p
    }
    fn style(&self, index: usize) -> &TextStyle {
        if !self.style_chunks.is_empty() {
            &self.style_chunks[index >> STYLE_CHUNK_SHIFT][index & STYLE_CHUNK_MASK]
        } else {
            &self.styles[index]
        }
    }
    fn push_style(&mut self, style: TextStyle) -> usize {
        match self.style_chunks.last_mut() {
            Some(last) if last.len() < STYLE_CHUNK_LEN => {
                let slot = last.len();
                last.push(style);
                ((self.style_chunks.len() - 1) << STYLE_CHUNK_SHIFT) | slot
            }
            _ => {
                let mut chunk = Vec::with_capacity(STYLE_CHUNK_LEN);
                chunk.push(style);
                self.style_chunks.push(chunk);
                (self.style_chunks.len() - 1) << STYLE_CHUNK_SHIFT
            }
        }
    }
    fn gather_styles(&mut self) -> bool {
        if self.style_chunks.is_empty() {
            return true;
        }
        if self.style_chunks.len() == 1 {
            self.styles = alloc::rc::Rc::new(self.style_chunks.pop().unwrap());
            return true;
        }
        if self.style_gather == 0 {
            let total = (self.style_chunks.len() - 1) * STYLE_CHUNK_LEN
                + self.style_chunks.last().unwrap().len();
            self.styles = alloc::rc::Rc::new(Vec::with_capacity(total));
        }
        let chunk = core::mem::take(&mut self.style_chunks[self.style_gather]);
        alloc::rc::Rc::make_mut(&mut self.styles).extend(chunk);
        self.style_gather += 1;
        if self.style_gather < self.style_chunks.len() {
            return false;
        }
        self.style_chunks.clear();
        self.style_gather = 0;
        true
    }
    fn text(&mut self, s: &str, style: usize) {
        self.items.push_text(s, self.source, style);
        if let Some(m) = &mut self.minimum_items {
            m.push_text(s, self.source, style)
        }
        self.source += s.len();
    }
    fn push(&mut self, k: ItemKind, style: usize) {
        self.items.push(k.clone(), self.source..self.source, style);
        if let Some(m) = &mut self.minimum_items {
            m.push(k, self.source..self.source, style)
        }
    }
    fn bidi(&mut self, ctx: &StepContext<'_>, n: NodeKey, style: usize, opening: bool) {
        let mode = self.style(style).unicode_bidi;
        let dir = ctx.tree.style(n).writing.direction;
        self.items
            .push_bidi_edge(mode, dir, opening, self.source, style);
        if let Some(m) = &mut self.minimum_items {
            m.push_bidi_edge(mode, dir, opening, self.source, style)
        }
    }
    fn anonymous_text(&mut self, ctx: &StepContext<'_>, node: NodeKey) {
        let len = ctx.tree.text(node).len();
        self.items.reserve_text(len);
        if let Some(m) = &mut self.minimum_items {
            m.reserve_text(len);
        }
        let style = if node == ctx.node {
            0
        } else {
            self.push_style(baseline(ctx.tree.text_style(node)))
        };
        self.text_cursor = Some((node, 0, style));
    }
    fn next_node(
        &mut self,
        f: &mut BlockFrame,
        ctx: &StepContext<'_>,
    ) -> Result<FlowChild, LayoutRefusal> {
        if let Some(top) = self.stack.last_mut() {
            let n = ctx.tree.children(top.node).get(top.next).copied();
            top.next += 1;
            return Ok(n.map_or(FlowChild::End, FlowChild::Box));
        }
        Ok(match f.peek(ctx) {
            FlowChild::Box(n) => {
                // A positioned box of either level is in the run whose
                // in-flow inline content stands before it or follows it:
                // its hypothetical static box sits on a line (CSS 2.2
                // §10.3.7).
                let s = ctx.tree.style(n);
                let opened = positioned(s) && core::mem::take(&mut self.opener);
                let kept = self.inline_met && f.applies(BlockRule::InlineBeforePlaceKeepsIt);
                let mut placed = positioned(s) && (opened || kept);
                let decided = kept || (opened && (f.follows.is_some() || f.inline_place(s)));
                if positioned(s) && !decided {
                    // The look-ahead decides, reading a sibling a step; a
                    // frame registered without it refuses the box by name.
                    let Some(follows) = f.follows else {
                        return Err(LayoutRefusal::UnlinkedSolver("place"));
                    };
                    let Some(follows) = follows(f, ctx) else {
                        return Ok(FlowChild::Advanced);
                    };
                    placed = follows;
                }
                if !is_inline(s) && !placed && s.display != Display::None {
                    return Ok(FlowChild::End);
                }
                self.inline_met |= is_inline(s);
                f.bump();
                FlowChild::Box(n)
            }
            FlowChild::Text(n) => {
                self.inline_met = true;
                FlowChild::Text(n)
            }
            other => other,
        })
    }
    fn collect(
        &mut self,
        f: &mut BlockFrame,
        ctx: &StepContext<'_>,
    ) -> Result<Option<FrameStep>, UnitDiagnostic> {
        if let Some((n, at, style)) = self.text_cursor.take() {
            let s = ctx.tree.text(n);
            let end = s.floor_char_boundary((at + 1024).min(s.len()));
            self.text(&s[at..end], style);
            if end < s.len() {
                self.text_cursor = Some((n, end, style));
            }
            return Ok(Some(FrameStep::Continue));
        }
        if let Some(mut float) = self.float.take() {
            let step = float.step(f, ctx);
            if matches!(f.phase, Phase::Children) {
                f.phase = Phase::Inline
            } else {
                self.float = Some(float)
            }
            return Ok(Some(step));
        }
        if let Some((n, style)) = self.shrink.take() {
            let FrameAnswer::Intrinsic(intr) = ctx.child.unwrap().unwrap() else {
                unreachable!()
            };
            let mut space = f.child_space(ctx, n);
            space.new_formatting_context = true;
            let m = sides(
                ctx.tree.style(n).margin,
                space.percent_basis[0],
                ctx.tree.calc_table(),
            )?;
            let offer = match space.available[0] {
                Available::Definite(w) => w - m.left - m.right,
                Available::MinContent => intr.min_content,
                Available::MaxContent => intr.max_content,
            };
            space.fixed[0] = Some((
                intr.max_content.min(offer).max(intr.min_content),
                Definite(false),
            ));
            self.atomic = Some((n, style));
            return Ok(Some(f.ask_box(ctx, n, space)));
        }
        if let Some((n, style)) = self.atomic.take() {
            let s = ctx.tree.style(n);
            let m = sides(s.margin, f.metrics.inner(0), ctx.tree.calc_table())?;
            let (w, h, base, min) = match ctx.child.unwrap().expect("completed atomic child answer")
            {
                FrameAnswer::Layout(id) => {
                    let a = ctx.arena.get(id);
                    f.hold(ctx, id);
                    self.fragments.insert(n.slot() as u64, id);
                    let h = a.size.height + m.top + m.bottom;
                    let baseline = super::alignment_baseline(s.display, a.baselines);
                    let base = if s.overflow == [Overflow::Visible; 2] {
                        baseline.map_or(h, |v| m.top + v)
                    } else {
                        h
                    };
                    (a.size.width, h, base, a.size.width)
                }
                FrameAnswer::Intrinsic(s) => (s.max_content, Z, Z, s.min_content),
            };
            let vertical_align = self.style(style).vertical_align;
            let kind = |width| ItemKind::AtomicInline {
                node: n,
                width: width + m.left + m.right,
                height: h,
                baseline: base,
                vertical_align,
                out_of_flow: false,
            };
            self.items
                .push(kind(w), self.source..self.source + 1, style);
            if let Some(m) = &mut self.minimum_items {
                m.push(kind(min), self.source..self.source + 1, style)
            }
            self.source += 1;
        }
        let next = match self.next_node(f, ctx) {
            Ok(next) => next,
            Err(refusal) => return Ok(Some(FrameStep::Refuse(refusal))),
        };
        let node = match next {
            FlowChild::Box(n) => Some(n),
            FlowChild::Text(n) => {
                self.anonymous_text(ctx, n);
                return Ok(Some(FrameStep::Continue));
            }
            FlowChild::Advanced => return Ok(Some(FrameStep::Continue)),
            FlowChild::End => None,
        };
        if let Some(n) = node {
            let s = ctx.tree.style(n);
            if s.display == Display::None {
                return Ok(Some(FrameStep::Continue));
            }
            if s.display == Display::Contents {
                if !ctx.tree.text(n).is_empty() {
                    self.anonymous_text(ctx, n);
                }
                self.stack.push(Span {
                    node: n,
                    next: 0,
                    style: None,
                });
                return Ok(Some(FrameStep::Continue));
            }
            let mut text_style = ctx.tree.text_style(n).clone();
            if let VerticalAlign::Length(LengthValue::Calc(id)) = text_style.vertical_align {
                // The text engine resolves one linear entry against the line
                // height. Other calculation trees need the owning table.
                if ctx.tree.calc_table().get(id).fraction.is_infinite() {
                    return Ok(Some(FrameStep::Refuse(LayoutRefusal::UnlinkedSolver(
                        "vertical-align calculation tree",
                    ))));
                }
                let at = CalcId(self.vertical_calc.len() as u32);
                self.vertical_calc.push(*ctx.tree.calc_table().get(id));
                text_style.vertical_align = VerticalAlign::Length(LengthValue::Calc(at));
            }
            let style = self.push_style(text_style);
            if positioned(s) {
                if !f.intrinsic() {
                    if let Err(refusal) = f.place_alignment(ctx, n) {
                        return Ok(Some(FrameStep::Refuse(refusal)));
                    }
                    self.push(
                        ItemKind::AtomicInline {
                            node: n,
                            width: Z,
                            height: Z,
                            baseline: Z,
                            vertical_align: VerticalAlign::Baseline,
                            out_of_flow: f.applies(BlockRule::SpaceBeforePlaceTrails),
                        },
                        style,
                    );
                }
                return Ok(Some(FrameStep::Continue));
            }
            if s.float != FloatSide::None && !f.intrinsic() {
                // A float is placed no higher than the line holding it
                // (CSS 2 §9.5.1): one after content waits for its line.
                if self.source > 0 {
                    self.deferred.push_back((self.source, n));
                } else {
                    self.float = Some(Child::new(f, ctx, n)?);
                }
                return Ok(Some(FrameStep::Continue));
            }
            if s.display != Display::Inline || ctx.tree.has_measured_leaf(n) {
                if f.intrinsic() {
                    self.atomic = Some((n, style));
                    return Ok(Some(f.ask_intrinsic(ctx, n)));
                }
                if s.size[0] == LengthValue::Auto && !s.leaf_sizing.is_replaced() {
                    self.shrink = Some((n, style));
                    return Ok(Some(f.ask_intrinsic(ctx, n)));
                }
                self.atomic = Some((n, style));
                let mut space = f.child_space(ctx, n);
                space.new_formatting_context = true;
                return Ok(Some(f.ask_box(ctx, n, space)));
            }
            let basis = f.metrics.inner(0);
            let calc = ctx.tree.calc_table();
            let p = sides(s.padding, basis, calc)?;
            let m = sides(s.margin, basis, calc)?;
            let start = |sides: LayoutSides| match s.writing.direction {
                Direction::Ltr => sides.left,
                Direction::Rtl => sides.right,
            };
            self.bidi(ctx, n, style, true);
            self.push(
                ItemKind::InlineBoxStart {
                    node: n,
                    direction: s.writing.direction,
                    continuation: false,
                    padding_start: start(p),
                    border_start: start(s.border),
                    margin_start: start(m),
                    vertical_align: self.style(style).vertical_align,
                    paint_only: culled(ctx, n, p, m)?,
                },
                style,
            );
            // vertical-align is not inherited: the box shifts its text.
            let mut text = style;
            if self.style(style).vertical_align != VerticalAlign::Baseline {
                let inherited = baseline(self.style(style));
                text = self.push_style(inherited);
            }
            // An inline box's border box extends its content area by its
            // block-axis padding and border (CSS Inline 3 §5, CSS Overflow 3
            // §2.2).
            // An enclosing box's edges extend the content inside it too.
            let mut chain = self
                .stack
                .iter()
                .rev()
                .find_map(|span| span.style)
                .and_then(|outer| self.box_edges.get(&outer))
                .cloned()
                .unwrap_or_default();
            let edges = [p.top + s.border.top, p.bottom + s.border.bottom];
            if edges != [Z; 2] {
                chain.push((text, edges));
            }
            if !chain.is_empty() {
                self.box_edges.insert(style, chain.clone());
                self.box_edges.insert(text, chain);
            }
            self.text_cursor = Some((n, 0, text));
            self.stack.push(Span {
                node: n,
                next: 0,
                style: Some(style),
            });
            Ok(Some(FrameStep::Continue))
        } else if let Some(top) = self.stack.pop() {
            let Some(style) = top.style else {
                return Ok(Some(FrameStep::Continue));
            };
            let s = ctx.tree.style(top.node);
            let basis = f.metrics.inner(0);
            let calc = ctx.tree.calc_table();
            let end = |sides: LayoutSides| match s.writing.direction {
                Direction::Ltr => sides.right,
                Direction::Rtl => sides.left,
            };
            self.push(
                ItemKind::InlineBoxEnd {
                    node: top.node,
                    padding_end: end(sides(s.padding, basis, calc)?),
                    border_end: end(s.border),
                    margin_end: end(sides(s.margin, basis, calc)?),
                },
                style,
            );
            self.bidi(ctx, top.node, style, false);
            Ok(Some(FrameStep::Continue))
        } else {
            self.initialized = true;
            Ok(None)
        }
    }
    fn request(&mut self, ctx: &StepContext<'_>) -> InlineStep {
        self.waiting = true;
        InlineStep::Work(self.shaper.batch(ctx.node))
    }
    pub fn step(
        &mut self,
        f: &mut BlockFrame,
        ctx: &StepContext<'_>,
        budget: &mut Budget,
    ) -> InlineStep {
        if let Some((mut float, restart)) = self.placing.take() {
            let step = float.step(f, ctx);
            if matches!(f.phase, Phase::Children) {
                f.phase = Phase::Inline;
                if restart {
                    // Break again from the paragraph start, replaying the
                    // committed lines, with the float in the exclusions.
                    if let Some(p) = &self.prepared {
                        self.job = p.job();
                    }
                    self.balanced = None;
                    self.replay = self.committed;
                }
            } else {
                self.placing = Some((float, restart));
            }
            return InlineStep::Work(step);
        }
        if let Some(output) = &mut self.emit {
            let shifts = self.shifts.get_or_insert_with(Default::default);
            match shifts.advance(f, ctx, self.prepared.as_ref().unwrap()) {
                Ok(true) => (),
                Ok(false) => return InlineStep::Work(FrameStep::Continue),
                Err(error) => return InlineStep::Work(error.into()),
            }
            match output.step(
                f,
                ctx,
                &self.fragments,
                &mut self.piece_indices,
                self.prepared.as_ref().unwrap(),
                &self.box_edges,
                self.shifts.as_ref().unwrap(),
                &mut self.shaper,
                budget,
            ) {
                Ok(true) => self.emit = None,
                Ok(false) => (),
                Err(error) => return InlineStep::Work(error.into()),
            }
            return InlineStep::Work(FrameStep::Continue);
        }
        if !self.initialized {
            match self.collect(f, ctx) {
                Ok(Some(step)) => return InlineStep::Work(step),
                Err(error) => return InlineStep::Work(error.into()),
                Ok(None) => (),
            }
        }
        if !self.gather_styles() {
            return InlineStep::Work(FrameStep::Continue);
        }
        if self.configured < self.styles.len() {
            if self.configured == 0 {
                self.shaper.services = f.font_services.take();
                self.shaper.releases = Some(ctx.arena.clone());
            }
            self.configured = self.shaper.configure(
                &self.styles,
                self.configured,
                f.space.env,
                ctx.tree.epoch(ctx.node),
            );
            if self.configured < self.styles.len() {
                return InlineStep::Work(FrameStep::Continue);
            }
        }
        if self.waiting {
            if let Some((_, io)) = &self.preparing {
                if !io.receive(ctx.shaping) {
                    return InlineStep::Work(FrameStep::Continue);
                }
            } else {
                self.shaper.deliver(ctx.shaping);
            }
            self.waiting = false;
        }
        if self.prepared.is_none() {
            if self.preparing.is_none() {
                if (f.has_content || f.preceding_block)
                    && self.styles[0]
                        .properties
                        .as_ref()
                        .is_some_and(|p| p.indent != TextIndent::default())
                {
                    return InlineStep::Work(FrameStep::Refuse(LayoutRefusal::UnlinkedSolver(
                        "text-indent",
                    )));
                }
                let settings = Settings {
                    width: f.metrics.inner(0).unwrap_or(match f.space.available[0] {
                        Available::MinContent => Z,
                        _ => U::MAX,
                    }),
                    direction: ctx.tree.style(ctx.node).writing.direction,
                    vertical_calc: self.vertical_calc.as_slice().into(),
                    #[cfg(debug_assertions)]
                    omitted: f.omitted_place(),
                    ..Default::default()
                };
                let items = if self.min_pass {
                    self.minimum_items.take().unwrap()
                } else {
                    core::mem::take(&mut self.items)
                };
                let io = alloc::rc::Rc::new(crate::shaper::PreparationReply::new(
                    ctx.node,
                    ctx.arena.clone(),
                ));
                self.shaper.preparation = Some(io.clone());
                let job = Preparation::new(
                    items,
                    self.styles.clone(),
                    settings,
                    core::mem::take(&mut self.shaper),
                    f.metrics.inner(0),
                    ctx.tree.calc_table(),
                    f.intrinsic().then_some(if self.min_pass {
                        Available::MinContent
                    } else {
                        Available::MaxContent
                    }),
                    ctx.arena.clone(),
                );
                match job {
                    Ok(job) => self.preparing = Some((job, io)),
                    Err(reason) => return InlineStep::Work(FrameStep::Refuse(reason)),
                }
            }
            let (job, io) = self.preparing.as_mut().unwrap();
            let Ready::Ready(result) = job.step(budget) else {
                if let Some(request) = io.take_post() {
                    self.waiting = true;
                    return InlineStep::Work(request);
                }
                return InlineStep::Work(FrameStep::Continue);
            };
            self.preparing = None;
            let (p, shaper) = match result {
                Ok(pair) => pair,
                Err(reason) => return InlineStep::Work(FrameStep::Refuse(reason)),
            };
            self.shaper = shaper;
            self.shaper.preparation = None;
            self.prepared = Some(p);
        }
        let p = self.prepared.as_ref().unwrap();
        let origin = translate(f.origin(), self.start);
        if let Some(&rect) = f.rects.get(self.indexed) {
            self.bands.add(rect);
            self.indexed += 1;
            return InlineStep::Work(FrameStep::Continue);
        }
        // A zero-width line's one interval is the float band's edge whichever
        // resolver is linked: a shape resolver has no interval of width zero.
        let bands = |top: U, bottom: U| match f.shape_bands {
            Some(policy) if p.settings.width > Z => {
                policy(&f.rects, origin, top, bottom, p.settings.width)
            }
            _ => self
                .bands
                .free(origin, top, bottom, p.settings.width, p.settings.direction),
        };
        let policy = f
            .held
            .as_ref()
            .and_then(|held| held.downcast_ref::<Held>())
            .and_then(|held| held.balance)
            .filter(|_| {
                !f.intrinsic()
                    && self.styles[0].text_wrap == TextWrap::Balance
                    && f.rects.is_empty()
            });
        let result = if let Some(policy) = policy {
            self.balanced.get_or_insert_with(Default::default).next(
                p,
                &mut self.shaper,
                policy,
                budget,
            )
        } else if f.rects.is_empty() {
            self.job.next(p, &mut self.shaper, None, budget)
        } else {
            // Inspect one band at a time. A word that fits no segment can start
            // at the next float bottom, even midway through the previous strut.
            let old = self.job.block;
            let mut probe = Budget::new(budget.remaining.min(1));
            let result = self.job.next(p, &mut self.shaper, Some(&bands), &mut probe);
            budget.charge(probe.spent);
            if result.is_pending() && self.job.block > old {
                if let Some(next) = self.bands.next_bottom(origin.y + old) {
                    self.job.block = next - origin.y;
                }
            }
            result
        };
        if !self.shaper.pending.is_empty() {
            // The line cursor advances on a provisional fit. Rebuild that cursor using
            // delivered runs before publishing any geometry from the provisional line.
            self.job = p.job();
            self.balanced = None;
            self.replay = self.committed;
            return self.request(ctx);
        }
        match result {
            Ready::Pending => InlineStep::Work(FrameStep::Continue),
            Ready::Ready(Some(line)) => {
                if self.replay > 0 {
                    self.replay -= 1;
                } else if let Some(&(_, node)) = self.deferred.front().filter(|&&(at, _)| {
                    !f.intrinsic()
                        && at >= line.source.start
                        && (at < line.source.end || at == line.source.end && !line.forced)
                }) {
                    self.deferred.pop_front();
                    match Child::new(f, ctx, node) {
                        Ok(child) => self.placing = Some((child, true)),
                        Err(error) => return InlineStep::Work(error.into()),
                    }
                } else {
                    self.committed += 1;
                    if f.intrinsic() {
                        let width = if self.min_pass {
                            p.minimum_line_width(&line)
                        } else {
                            line.used
                        };
                        let indent = if self.committed == 1 {
                            p.settings.indent
                        } else {
                            Z
                        };
                        self.intrinsic_width = self.intrinsic_width.max(indent + width);
                    } else {
                        #[cfg(debug_assertions)]
                        {
                            budget.layout_work.line_boxes += 1;
                        }
                        // An overfull line stays aligned to the start edge of
                        // its paragraph's resolved base, whatever `text-align`
                        // says (CSS Text 3 §6.1). A right-to-left start is the
                        // right end of the line's own offer.
                        let inline_shift = if p.line_direction(&line) == Direction::Rtl {
                            let offer = if f.rects.is_empty() {
                                p.settings.width
                            } else {
                                bands(line.block, line.block + line.height)
                                    .first()
                                    .map_or(p.settings.width, |&(_, right)| right)
                            };
                            (offer - line.origin - line.used).min(Z)
                        } else {
                            Z
                        };
                        // Only positioned boxes' places: no glyph, no forced
                        // break, no box of its own on the line.
                        let placeholders = f.applies(BlockRule::PlaceholderPhantomLine)
                            && !line.forced
                            && line.glyphs.is_empty()
                            && !line.atomics.is_empty()
                            && line
                                .atomics
                                .iter()
                                .all(|a| !self.fragments.contains_key(a.node.slot() as u64))
                            && line.pieces.iter().all(|piece| piece.atomic.is_some());
                        let direction = p.line_direction(&line);
                        self.emit = Some(crate::line_output::LineOutput::new(
                            f,
                            line,
                            self.start,
                            inline_shift,
                            placeholders,
                            direction,
                        ));
                    }
                }
                InlineStep::Work(FrameStep::Continue)
            }
            Ready::Ready(None) if !self.deferred.is_empty() => {
                let (_, node) = self.deferred.pop_front().unwrap();
                match Child::new(f, ctx, node) {
                    Ok(child) => self.placing = Some((child, false)),
                    Err(error) => return InlineStep::Work(error.into()),
                }
                InlineStep::Work(FrameStep::Continue)
            }
            Ready::Ready(None) => self.finish_pass(f),
        }
    }

    fn finish_pass(&mut self, f: &mut BlockFrame) -> InlineStep {
        if f.intrinsic() && !self.min_pass {
            f.intrinsics.max_content = f.intrinsics.max_content.max(self.intrinsic_width);
            self.min_pass = true;
            self.intrinsic_width = Z;
            self.committed = 0;
            self.prepared = None;
            self.shifts = None;
            self.job = LineJob::default();
            InlineStep::Work(FrameStep::Continue)
        } else {
            if f.intrinsic() {
                f.intrinsics.min_content = f.intrinsics.min_content.max(self.intrinsic_width);
            }
            f.font_services = self.shaper.services.take();
            InlineStep::Done
        }
    }
}
/// A box with no padding, border or margin on any side, not positioned,
/// none of whose inline children has an inline margin, another font or a
/// shifted baseline, generates no box of its own: its rectangles are its
/// contents' (the pinned browser's culled-inline controls).
fn culled(
    ctx: &StepContext<'_>,
    n: NodeKey,
    padding: LayoutSides,
    margin: LayoutSides,
) -> Result<bool, UnitDiagnostic> {
    let s = ctx.tree.style(n);
    if padding != LayoutSides::default()
        || s.border != LayoutSides::default()
        || margin != LayoutSides::default()
        || s.position != Position::Static
    {
        return Ok(false);
    }
    let font = &ctx.tree.text_style(n).font;
    for &child in ctx.tree.children(n) {
        let c = ctx.tree.style(child);
        if c.display != Display::Inline || ctx.tree.has_measured_leaf(child) {
            continue;
        }
        let text = ctx.tree.text_style(child);
        let [left, right] = [c.margin[3], c.margin[1]];
        let zero = |v: LengthValue| match v {
            LengthValue::Px(px) => px == 0.,
            LengthValue::Percent(p) => p == 0.,
            LengthValue::Auto => true,
            _ => false,
        };
        if !zero(left)
            || !zero(right)
            || text.font != *font
            || text.vertical_align != VerticalAlign::Baseline
        {
            return Ok(false);
        }
    }
    Ok(true)
}
fn baseline(style: &TextStyle) -> TextStyle {
    TextStyle {
        vertical_align: VerticalAlign::Baseline,
        ..style.clone()
    }
}
