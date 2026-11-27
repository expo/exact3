//! A contiguous inline run shares a paragraph and asks the frame stack for its atomics.
use super::{geometry::*, shaper::BatchShaper, *};
use exact_text::{
    items::{ItemKind, Items},
    linebreak::BreakKind,
    lines::{Line, LineJob, Prepared, Settings},
};
use std::{collections::HashMap, task::Poll as Ready};

struct Span {
    node: NodeKey,
    next: usize,
    style: Option<usize>,
}
pub(crate) struct Paragraph {
    items: Items,
    minimum_items: Option<Items>,
    styles: Vec<TextStyle>,
    stack: Vec<Span>,
    atomic: Option<(NodeKey, usize)>,
    shrink: Option<(NodeKey, usize)>,
    float: Option<Child>,
    text_cursor: Option<(NodeKey, usize, usize)>,
    fragments: HashMap<NodeKey, FragmentId>,
    prepared: Option<Prepared>,
    job: LineJob,
    min_pass: bool,
    intrinsic_width: U,
    shaper: BatchShaper,
    waiting: bool,
    configured: bool,
    source: usize,
    committed: usize,
    replay: usize,
    start: LayoutPoint,
    initialized: bool,
    bands: bands::Bands,
    indexed: usize,
    emit: Option<crate::line_output::LineOutput>,
    balanced: Option<std::vec::IntoIter<Line>>,
}
pub(crate) enum InlineStep {
    Work(FrameStep),
    Done,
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
            styles: vec![baseline(ctx.tree.text_style(ctx.node))],
            stack: vec![],
            atomic: None,
            shrink: None,
            float: None,
            text_cursor: None,
            fragments: HashMap::new(),
            prepared: None,
            job: LineJob::default(),
            min_pass: false,
            intrinsic_width: Z,
            shaper: BatchShaper::default(),
            waiting: false,
            configured: false,
            source: 0,
            committed: 0,
            replay: 0,
            start,
            initialized: false,
            bands: bands::Bands::default(),
            indexed: 0,
            emit: None,
            balanced: None,
        };
        if let Some(node) = text {
            p.anonymous_text(ctx, node);
        }
        p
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
        let mode = self.styles[style].unicode_bidi;
        let dir = ctx.tree.style(n).writing.direction;
        self.items
            .push_bidi_edge(mode, dir, opening, self.source, style);
        if let Some(m) = &mut self.minimum_items {
            m.push_bidi_edge(mode, dir, opening, self.source, style)
        }
    }
    fn anonymous_text(&mut self, ctx: &StepContext<'_>, node: NodeKey) {
        let style = if node == ctx.node {
            0
        } else {
            let style = self.styles.len();
            self.styles.push(baseline(ctx.tree.text_style(node)));
            style
        };
        self.text_cursor = Some((node, 0, style));
    }
    fn next_node(&mut self, f: &mut BlockFrame, ctx: &StepContext<'_>) -> FlowChild {
        if let Some(top) = self.stack.last_mut() {
            let n = ctx.tree.children(top.node).get(top.next).copied();
            top.next += 1;
            return n.map_or(FlowChild::End, FlowChild::Box);
        }
        match f.peek(ctx) {
            FlowChild::Box(n) => {
                if !is_inline(ctx.tree.style(n)) && ctx.tree.style(n).display != Display::None {
                    return FlowChild::End;
                }
                f.bump();
                FlowChild::Box(n)
            }
            other => other,
        }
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
                    self.fragments.insert(n, id);
                    let h = a.size.height + m.top + m.bottom;
                    let base = if s.overflow == [Overflow::Visible; 2] {
                        a.baselines.last.map_or(h, |v| m.top + v)
                    } else {
                        h
                    };
                    (a.size.width, h, base, a.size.width)
                }
                FrameAnswer::Intrinsic(s) => (s.max_content, Z, Z, s.min_content),
            };
            let kind = |width| ItemKind::AtomicInline {
                node: n,
                width: width + m.left + m.right,
                height: h,
                baseline: base,
                vertical_align: self.styles[style].vertical_align,
            };
            self.items
                .push(kind(w), self.source..self.source + 1, style);
            if let Some(m) = &mut self.minimum_items {
                m.push(kind(min), self.source..self.source + 1, style)
            }
            self.source += 1;
        }
        let node = match self.next_node(f, ctx) {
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
            let style = self.styles.len();
            self.styles.push(ctx.tree.text_style(n).clone());
            if positioned(s) {
                if !f.intrinsic() {
                    self.push(
                        ItemKind::AtomicInline {
                            node: n,
                            width: Z,
                            height: Z,
                            baseline: Z,
                            vertical_align: VerticalAlign::Baseline,
                        },
                        style,
                    );
                }
                return Ok(Some(FrameStep::Continue));
            }
            if s.float != FloatSide::None && !f.intrinsic() {
                self.float = Some(Child::new(f, ctx, n)?);
                return Ok(Some(FrameStep::Continue));
            }
            if s.display != Display::Inline {
                if f.intrinsic() {
                    self.atomic = Some((n, style));
                    return Ok(Some(f.ask_intrinsic(ctx, n)));
                }
                if s.size[0] == LengthValue::Auto {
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
            self.bidi(ctx, n, style, true);
            self.push(
                ItemKind::InlineBoxStart {
                    node: n,
                    padding_start: p.left,
                    border_start: s.border.left,
                    margin_start: m.left,
                    vertical_align: self.styles[style].vertical_align,
                    paint_only: p.left == Z
                        && s.border.left == Z
                        && m.left == Z
                        && p.right == Z
                        && s.border.right == Z
                        && m.right == Z,
                },
                style,
            );
            // vertical-align is not inherited: the box shifts its text.
            let mut text = style;
            if self.styles[style].vertical_align != VerticalAlign::Baseline {
                text = self.styles.len();
                self.styles.push(baseline(&self.styles[style]));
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
            self.push(
                ItemKind::InlineBoxEnd {
                    node: top.node,
                    padding_end: sides(s.padding, basis, calc)?.right,
                    border_end: s.border.right,
                    margin_end: sides(s.margin, basis, calc)?.right,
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
        if let Some(output) = &mut self.emit {
            match output.step(f, ctx, &self.fragments) {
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
        if !self.configured {
            self.shaper.services = f.font_services.take();
            self.shaper
                .configure(&self.styles, f.space.env, ctx.tree.epoch(ctx.node));
            self.configured = true;
        }
        if self.waiting {
            self.shaper.deliver(ctx.shaping);
            self.waiting = false;
        }
        if self.prepared.is_none() {
            let settings = Settings {
                width: f.metrics.inner(0).unwrap_or(match f.space.available[0] {
                    Available::MinContent => Z,
                    _ => U::MAX,
                }),
                direction: ctx.tree.style(ctx.node).writing.direction,
                ..Default::default()
            };
            let items = if self.min_pass {
                self.minimum_items.as_ref().unwrap()
            } else {
                &self.items
            };
            let mut p = Prepared::new(items, &self.styles, settings, &mut self.shaper);
            if !self.shaper.pending.is_empty() {
                return self.request(ctx);
            }
            if f.intrinsic() {
                // The same line cursor visits forced lines in the maximum pass and
                // each intrinsic break opportunity in the minimum pass.
                p.settings.width = if self.min_pass { Z } else { U::MAX };
                p.breaks.retain_mut(|b| match b.kind {
                    BreakKind::End | BreakKind::Forced => true,
                    BreakKind::Soft => self.min_pass,
                    BreakKind::Emergency if self.min_pass => {
                        let style = &p.styles[p.flow.cells[p.flow.index(b.byte) - 1].style];
                        if style.overflow_wrap == OverflowWrap::Anywhere
                            || style.word_break == WordBreak::BreakWord
                        {
                            b.kind = BreakKind::Soft;
                            true
                        } else {
                            false
                        }
                    }
                    _ => false,
                });
            }
            self.prepared = Some(p);
        }
        let p = self.prepared.as_ref().unwrap();
        let origin = translate(f.origin(), self.start);
        if let Some(&rect) = f.rects.get(self.indexed) {
            self.bands.add(rect);
            self.indexed += 1;
            return InlineStep::Work(FrameStep::Continue);
        }
        let bands = |top: U, bottom: U| match f.shape_bands {
            Some(policy) => policy(&f.rects, origin, top, bottom, p.settings.width),
            None => self.bands.free(origin, top, bottom, p.settings.width),
        };
        let policy = f.balance.filter(|_| {
            !f.intrinsic() && self.styles[0].text_wrap == TextWrap::Balance && f.rects.is_empty()
        });
        let result = if let Some(policy) = policy {
            if self.balanced.is_none() {
                self.balanced = Some(p.balanced(&mut self.shaper, policy).into_iter());
            }
            Ready::Ready(self.balanced.as_mut().unwrap().next())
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
                } else {
                    self.committed += 1;
                    if f.intrinsic() {
                        self.intrinsic_width = self.intrinsic_width.max(line.used);
                    } else {
                        self.emit = Some(crate::line_output::LineOutput::new(f, line, self.start));
                    }
                }
                InlineStep::Work(FrameStep::Continue)
            }
            Ready::Ready(None) if f.intrinsic() && !self.min_pass => {
                f.intrinsics.max_content = f.intrinsics.max_content.max(self.intrinsic_width);
                self.min_pass = true;
                self.intrinsic_width = Z;
                self.committed = 0;
                self.prepared = None;
                self.job = LineJob::default();
                InlineStep::Work(FrameStep::Continue)
            }
            Ready::Ready(None) => {
                if f.intrinsic() {
                    f.intrinsics.min_content = f.intrinsics.min_content.max(self.intrinsic_width);
                }
                f.font_services = self.shaper.services.take();
                InlineStep::Done
            }
        }
    }
}
fn baseline(style: &TextStyle) -> TextStyle {
    TextStyle {
        vertical_align: VerticalAlign::Baseline,
        ..style.clone()
    }
}
