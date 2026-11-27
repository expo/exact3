use crate::{
    bidi,
    itemize::{self, Itemization},
    items::*,
    linebreak::{for_flow, BreakKind, BreakState, CssBreak},
    shaping::{self, CachedRun, Joining},
    whitespace,
};
use exact_layout::*;
use exact_text_tables::line_break_class;
use std::{ops::Range, task::Poll};
mod balance;
mod paint;
pub use balance::{BalancePolicy, BalanceSelector};
pub const FIT_ALLOWANCE: f64 = 0.005;
pub type Exclusions<'a> = dyn Fn(LayoutUnit, LayoutUnit) -> Vec<(LayoutUnit, LayoutUnit)> + 'a;
pub(crate) fn unit(px: f64, r: Rounding) -> LayoutUnit {
    LayoutUnit::saturating_from_f64(px, r).expect("defined layout length")
}
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub width: LayoutUnit,
    pub indent: LayoutUnit,
    pub tab_size: f64,
    pub direction: Direction,
    pub joining: Joining,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            width: LayoutUnit::MAX,
            indent: LayoutUnit::ZERO,
            tab_size: 8.,
            direction: Direction::Ltr,
            joining: Joining::WholeRun,
        }
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct PlacedGlyph {
    pub glyph: Glyph,
    pub source: Range<usize>,
    pub font: FontId,
    pub inline: LayoutUnit,
    pub baseline: LayoutUnit,
}
#[derive(Clone, Debug, PartialEq)]
pub struct PlacedAtomic {
    pub node: NodeKey,
    pub source: Range<usize>,
    pub inline: LayoutUnit,
    pub top: LayoutUnit,
    pub size: LayoutSize,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub bytes: Range<usize>,
    pub source: Range<usize>,
    pub block: LayoutUnit,
    pub origin: LayoutUnit,
    pub height: LayoutUnit,
    pub baseline: LayoutUnit,
    pub used: LayoutUnit,
    pub forced: bool,
    pub glyphs: Vec<PlacedGlyph>,
    pub atomics: Vec<PlacedAtomic>,
    pub shape_failure: Option<ShapeFailure>,
}
#[derive(Clone, Debug)]
pub struct Prepared {
    pub items: Items,
    pub flow: Flow,
    pub styles: Vec<TextStyle>,
    pub bidi: bidi::Paragraph,
    pub breaks: Vec<CssBreak>,
    pub word_segmentations: Vec<Segmentation>,
    pub itemization: Itemization,
    pub runs: Vec<CachedRun>,
    pub settings: Settings,
    pub shape_failure: Option<ShapeFailure>,
    pub(crate) cluster_starts: Vec<usize>,
    bases: Vec<u8>,
    prefix: Vec<f64>,
    tabs: Vec<(usize, f64)>,
    trim_end: Vec<usize>,
    trim_start: Vec<usize>,
    edge_width: Vec<(f64, f64)>,
    metrics: Vec<FontMetrics>,
    strut: FontMetrics,
}
pub(crate) fn height(m: FontMetrics, s: &TextStyle) -> f64 {
    s.line_height.map_or(
        f64::from(m.ascent) + f64::from(m.descent) + f64::from(m.line_gap),
        LayoutUnit::to_f64,
    )
}
impl Prepared {
    pub fn new(
        items: &Items,
        styles: &[TextStyle],
        settings: Settings,
        shaper: &mut dyn Shaper,
    ) -> Self {
        Self::from_checkpoint(items, styles, settings, shaper, None)
    }
    pub(crate) fn from_checkpoint(
        items: &Items,
        styles: &[TextStyle],
        settings: Settings,
        shaper: &mut dyn Shaper,
        seed: Option<(&bidi::Checkpoint, BreakState)>,
    ) -> Self {
        let flow = whitespace::phase_one(items, styles);
        let mut merged = bidi::resolve("", Some(u8::from(settings.direction == Direction::Rtl)));
        let mut bases = vec![];
        for part in flow.text.split_inclusive(|c| {
            crate::linebreak::mandatory(line_break_class(c))
                || exact_text_tables::bidi_class(c) == exact_text_tables::BidiClass::B
        }) {
            let offset = flow.byte(bases.len());
            let style = &styles[0];
            let base = (style.unicode_bidi != UnicodeBidi::Plaintext).then_some(merged.base);
            let (open, close) = if matches!(
                style.unicode_bidi,
                UnicodeBidi::BidiOverride | UnicodeBidi::IsolateOverride
            ) {
                bidi::controls(UnicodeBidi::BidiOverride, settings.direction)
            } else {
                ("", "")
            };
            let wrapped = if open.is_empty() {
                String::new()
            } else {
                format!("{open}{part}{close}")
            };
            let p = if let Some((checkpoint, _)) = seed.filter(|_| offset == 0) {
                bidi::resume(part, checkpoint)
            } else {
                bidi::resolve(if open.is_empty() { part } else { &wrapped }, base)
            };
            let skip = usize::from(!open.is_empty());
            let r = skip..p.levels.len() - skip;
            bases.extend(std::iter::repeat_n(p.base, r.len()));
            merged.levels.extend_from_slice(&p.levels[r.clone()]);
            merged.original.extend_from_slice(&p.original[r.clone()]);
            merged.classes.extend_from_slice(&p.classes[r]);
            merged
                .checkpoints
                .extend(p.checkpoints.into_iter().map(|mut c| {
                    c.byte += offset;
                    c
                }));
        }
        merged.base = bases.first().copied().unwrap_or(merged.base);
        let mut itemization = itemize::itemize(&flow, styles, &merged, shaper);
        let cluster_starts = crate::grapheme::boundaries(&flow.text);
        let (breaks, word_segmentations) = for_flow(
            &flow,
            styles,
            shaper,
            &cluster_starts,
            seed.map(|s| s.1).unwrap_or_default(),
        );
        let mut runs = vec![];
        let mut advances = vec![0.; flow.cells.len()];
        let mut metrics = vec![];
        let mut tabs = vec![];
        let mut shape_failure = None;
        let mut accepted = |result: Result<ShapedRun, ShapeFailure>, font| {
            result.unwrap_or_else(|error| {
                shape_failure = Some(error);
                shaping::empty_run(font)
            })
        };
        for run in &mut itemization.runs {
            let style = &styles[run.style];
            let mut shaped = accepted(
                shaping::isolated(
                    shaper,
                    &flow.text,
                    run,
                    style,
                    run.bytes.clone(),
                    Default::default(),
                ),
                run.font,
            );
            let span = flow.index(run.bytes.start)..flow.index(run.bytes.end);
            if span.len() == 1 {
                match flow.cells[span.start].kind {
                    ItemKind::AtomicInline { width, .. } => {
                        advances[span.start] = width.to_f64();
                        shaped.glyphs = Box::default();
                    }
                    ItemKind::ForcedBreak => shaped.glyphs = Box::default(),
                    ItemKind::Tab => {
                        let mut space = run.clone();
                        space.bytes = 0..1;
                        let width = accepted(
                            shaping::isolated(shaper, " ", &space, style, 0..1, Default::default()),
                            space.font,
                        )
                        .glyphs
                        .iter()
                        .map(|g| f64::from(g.advance))
                        .sum::<f64>();
                        tabs.push((span.start, width * settings.tab_size));
                        shaped.glyphs = Box::default();
                    }
                    _ => (),
                }
            }
            for g in &shaped.glyphs {
                advances[flow.index(g.cluster as usize)] += f64::from(g.advance);
            }
            run.font = shaped.font;
            let m = shaper.metrics(shaped.font);
            metrics.push(m);
            runs.push(CachedRun::new(run.clone(), shaped));
        }
        let strut = shaper.metrics(styles[0].font.font);
        let mut edge_width = vec![(0., 0.); flow.cells.len()];
        for e in &itemization.edges {
            let i = flow.index(e.byte);
            if e.start {
                if let Some(v) = edge_width.get_mut(i) {
                    v.0 += e.width
                }
            } else if i > 0 {
                edge_width[i - 1].1 += e.width
            }
        }
        let mut prefix = vec![0.];
        let mut trim_end = vec![0];
        let mut trim_start = vec![0; flow.cells.len() + 1];
        for (i, c) in flow.cells.iter().enumerate() {
            advances[i] += edge_width[i].0 + edge_width[i].1;
            if matches!(c.kind, ItemKind::Text) {
                advances[i] += styles[c.style].letter_spacing.to_f64();
                if c.ch == ' ' {
                    advances[i] += styles[c.style].word_spacing.to_f64()
                }
            }
            prefix.push(prefix[i] + advances[i]);
            let trim = matches!(c.ch, ' ' | '\t')
                && whitespace::phase_two(styles[c.style].white_space) != whitespace::Trailing::Keep;
            trim_end.push(
                if (trim || c.kind == ItemKind::ForcedBreak) && edge_width[i] == (0., 0.) {
                    trim_end[i]
                } else {
                    i + 1
                },
            );
        }
        trim_start[flow.cells.len()] = flow.cells.len();
        for (i, c) in flow.cells.iter().enumerate().rev() {
            trim_start[i] = if c.ch == ' '
                && whitespace::collapses(styles[c.style].white_space)
                && edge_width[i] == (0., 0.)
            {
                trim_start[i + 1]
            } else {
                i
            }
        }
        Self {
            cluster_starts,
            word_segmentations,
            items: items.clone(),
            flow,
            styles: styles.to_vec(),
            bidi: merged,
            breaks,
            itemization,
            runs,
            settings,
            shape_failure,
            prefix,
            tabs,
            trim_end,
            trim_start,
            edge_width,
            metrics,
            bases,
            strut,
        }
    }
    fn measured(&self, start: usize, end: usize, origin: f64) -> f64 {
        Measure::new(self, start, origin)
            .through(self, end, &mut Budget::new(u32::MAX))
            .expect("the tab count fits the paragraph index range")
    }
    pub fn max_content_width(&self, shaper: &mut dyn Shaper) -> LayoutUnit {
        self.intrinsic(false, shaper)
    }
    pub fn min_content_width(&self, shaper: &mut dyn Shaper) -> LayoutUnit {
        self.intrinsic(true, shaper)
    }
    fn intrinsic(&self, min: bool, shaper: &mut dyn Shaper) -> LayoutUnit {
        let mut width: f64 = 0.;
        let mut start = 0;
        for &b in &self.breaks {
            let end = self.flow.index(b.byte);
            let style = &self.styles[self.flow.cells[end - 1].style];
            let ordinary = b.kind != BreakKind::Emergency
                || style.overflow_wrap == OverflowWrap::Anywhere
                || style.word_break == WordBreak::BreakWord;
            if !(matches!(b.kind, BreakKind::Forced | BreakKind::End)
                || min && ordinary && self.allowed(&b))
            {
                continue;
            }
            let indent = if start == 0 {
                self.settings.indent.to_f64()
            } else {
                0.
            };
            let (_, used) = self.paint(start, b, LayoutUnit::ZERO, indent, 0., shaper);
            width = width.max(indent + used);
            start = end;
        }
        unit(width, Rounding::Ceil)
    }
    fn allowed(&self, b: &CssBreak) -> bool {
        if self.settings.joining != Joining::WholeRun {
            return true;
        }
        let j = self.runs.partition_point(|r| r.run.bytes.end <= b.byte);
        self.runs.get(j).is_none_or(|r| {
            !shaping::joining_run(&r.run)
                || r.run.bytes.start == b.byte
                || r.cluster_start(b.byte) == b.byte
        })
    }
    pub fn job(&self) -> LineJob {
        LineJob::default()
    }
    pub fn layout(
        &self,
        shaper: &mut dyn Shaper,
        exclusions: Option<&Exclusions<'_>>,
    ) -> Vec<Line> {
        let mut job = self.job();
        let mut out = vec![];
        loop {
            match job.next(self, shaper, exclusions, &mut Budget::new(u32::MAX)) {
                Poll::Ready(Some(line)) => out.push(line),
                Poll::Ready(None) => break,
                Poll::Pending => continue,
            }
        }
        out
    }
}
fn tab_advance(x: f64, stop: f64) -> f64 {
    if stop > 0. {
        stop - x.rem_euclid(stop)
    } else {
        0.
    }
}
/// Candidate ends increase monotonically. Each preserved tab is visited once per line.
struct Measure {
    start: usize,
    settled: usize,
    next_tab: usize,
    x: f64,
    origin: f64,
}
impl Measure {
    fn new(p: &Prepared, start: usize, origin: f64) -> Self {
        let start = p.trim_start[start];
        Self {
            start,
            settled: start,
            next_tab: p.tabs.partition_point(|t| t.0 < start),
            x: origin,
            origin,
        }
    }
    fn through(&mut self, p: &Prepared, end: usize, budget: &mut Budget) -> Option<f64> {
        let end = p.trim_end[end].max(self.start);
        while let Some(&(i, stop)) = p.tabs.get(self.next_tab) {
            if i >= end {
                break;
            }
            if !budget.charge(1) {
                return None;
            }
            self.x += p.prefix[i] - p.prefix[self.settled] + p.edge_width[i].0;
            self.x += tab_advance(self.x, stop) + p.edge_width[i].1;
            self.settled = i + 1;
            self.next_tab += 1;
        }
        Some(self.x + (p.prefix[end] - p.prefix[self.settled]) - self.origin)
    }
}
#[derive(Default)]
pub struct LineJob {
    pub(crate) start: usize,
    pub block: LayoutUnit,
    pub continuation: bool,
    scan: Option<Scan>,
    render: Option<Render>,
    probe_height: LayoutUnit,
    #[cfg(test)]
    paint_steps: usize,
}
struct Scan {
    measure: Measure,
    origin: f64,
    width: f64,
    next: usize,
    measuring: bool,
    regular: Vec<usize>,
    emergency: Vec<usize>,
}
impl LineJob {
    pub fn next(
        &mut self,
        p: &Prepared,
        shaper: &mut dyn Shaper,
        bands: Option<&Exclusions<'_>>,
        budget: &mut Budget,
    ) -> Poll<Option<Line>> {
        loop {
            let candidate = self.candidate(p, shaper, bands, budget);
            let Poll::Ready(Some(line)) = candidate else {
                return candidate;
            };
            if bands.is_some() && line.height > self.probe_height {
                self.probe_height = line.height;
                continue;
            }
            self.probe_height = LayoutUnit::ZERO;
            self.start = p.flow.index(line.bytes.end);
            self.block = self.block.add(line.height);
            self.continuation = true;
            return Poll::Ready(Some(line));
        }
    }
    fn candidate(
        &mut self,
        p: &Prepared,
        shaper: &mut dyn Shaper,
        bands: Option<&Exclusions<'_>>,
        budget: &mut Budget,
    ) -> Poll<Option<Line>> {
        if self.start == p.flow.cells.len() {
            return Poll::Ready(None);
        }
        if self.render.is_some() {
            return self.render(p, shaper, budget);
        }
        let byte = p.flow.byte(self.start);
        while self.scan.is_none() {
            if !budget.charge(1) {
                return Poll::Pending;
            }
            let next = p.breaks.partition_point(|b| b.byte <= byte);
            let indent = if self.continuation {
                0.
            } else {
                p.settings.indent.to_f64()
            };
            let mut segment = (LayoutUnit::ZERO, p.settings.width);
            if let Some(bands) = bands {
                let h = unit(height(p.strut, &p.styles[0]), Rounding::Ceil)
                    .max(LayoutUnit::from_raw(1))
                    .max(self.probe_height);
                self.probe_height = h;
                let available = bands(self.block, self.block.add(h));
                let end = p.flow.index(p.breaks[next].byte);
                if let Some(b) = available.into_iter().find(|&(left, right)| {
                    let width = right.to_f64() - left.to_f64();
                    width >= p.settings.width.to_f64()
                        || p.measured(self.start, end, left.to_f64() + indent) + indent
                            <= width + FIT_ALLOWANCE
                }) {
                    segment = b
                } else {
                    self.block = self.block.add(h);
                    continue;
                }
            }
            self.scan = Some(Scan {
                measure: Measure::new(p, self.start, segment.0.to_f64() + indent),
                origin: segment.0.to_f64() + indent,
                width: segment.1.to_f64() - segment.0.to_f64() - indent,
                next,
                measuring: false,
                regular: vec![],
                emergency: vec![],
            });
        }
        let scan = self.scan.as_mut().unwrap();
        loop {
            let b = &p.breaks[scan.next];
            let end = p.flow.index(b.byte);
            let i = scan.next;
            if !scan.measuring {
                if !budget.charge(1) {
                    return Poll::Pending;
                }
                if (end <= p.trim_start[self.start]
                    && matches!(b.kind, BreakKind::Emergency | BreakKind::Soft))
                    || !p.allowed(b)
                {
                    scan.next += 1;
                    continue;
                }
                scan.measuring = true;
            }
            let Some(used) = scan.measure.through(p, end, budget) else {
                return Poll::Pending;
            };
            scan.measuring = false;
            scan.next += 1;
            let fits = used <= scan.width + FIT_ALLOWANCE;
            if !fits && (!scan.regular.is_empty() || !scan.emergency.is_empty()) {
                break;
            }
            if b.kind == BreakKind::Emergency {
                scan.emergency.push(i)
            } else {
                scan.regular.push(i)
            }
            if !fits || matches!(b.kind, BreakKind::Forced | BreakKind::End) {
                break;
            }
        }
        let scan = self.scan.take().unwrap();
        let (choices, mut earlier) = if scan.regular.is_empty() {
            (scan.emergency, Vec::new())
        } else {
            (scan.regular, scan.emergency)
        };
        earlier.truncate(earlier.partition_point(|&j| j < choices[0]));
        self.render = Some(Render {
            origin: scan.origin,
            width: scan.width,
            choices,
            earlier,
            attempt: Attempt::Last,
            paint: None,
        });
        self.render(p, shaper, budget)
    }

    fn render(
        &mut self,
        p: &Prepared,
        shaper: &mut dyn Shaper,
        budget: &mut Budget,
    ) -> Poll<Option<Line>> {
        let render = self.render.as_mut().unwrap();
        loop {
            let index = match render.attempt {
                Attempt::Last => render.choices.len() - 1,
                Attempt::Probe { low, high } => low + (high - low) / 2,
                Attempt::Best(index) => index,
            };
            let paint = render.paint.get_or_insert_with(|| {
                paint::PaintJob::new(
                    p,
                    self.start,
                    p.breaks[render.choices[index]],
                    self.block,
                    render.origin,
                    render.width,
                )
            });
            #[cfg(test)]
            let before = paint.steps;
            let result = paint.poll(p, shaper, budget);
            #[cfg(test)]
            {
                self.paint_steps += paint.steps - before;
            }
            let Poll::Ready((line, used)) = result else {
                return Poll::Pending;
            };
            render.paint = None;
            let fits = used <= render.width + FIT_ALLOWANCE;
            match render.attempt {
                Attempt::Last if !fits && render.choices.len() > 1 => {
                    render.attempt = render.refit();
                }
                Attempt::Probe { low, high } => {
                    let (low, high) = if fits { (index, high) } else { (low, index) };
                    render.attempt = if low + 1 < high {
                        Attempt::Probe { low, high }
                    } else {
                        Attempt::Best(low)
                    };
                }
                _ if !fits && !render.earlier.is_empty() => {
                    render.choices = std::mem::take(&mut render.earlier);
                    render.attempt = render.refit();
                }
                _ => {
                    self.render = None;
                    return Poll::Ready(Some(line));
                }
            }
        }
    }
}

enum Attempt {
    Last,
    Probe { low: usize, high: usize },
    Best(usize),
}

struct Render {
    origin: f64,
    width: f64,
    choices: Vec<usize>,
    earlier: Vec<usize>,
    attempt: Attempt,
    paint: Option<paint::PaintJob>,
}

impl Render {
    fn refit(&self) -> Attempt {
        if self.choices.len() == 1 {
            Attempt::Best(0)
        } else {
            Attempt::Probe {
                low: 0,
                high: self.choices.len(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check_paint_law(
        law: std::ops::RangeInclusive<usize>,
        mut poll: impl FnMut() -> (Poll<Option<Line>>, usize),
    ) -> Result<(Line, usize, usize), &'static str> {
        let mut count = 0;
        let mut peak = 0;
        loop {
            let (result, steps) = poll();
            count += steps;
            peak = peak.max(steps);
            if steps > 128 {
                return Err("one poll did more than 128 paint steps");
            }
            if let Poll::Ready(Some(line)) = result {
                if !law.contains(&count) {
                    return Err("one line exceeded its paint work law");
                }
                return Ok((line, count, peak));
            }
        }
    }

    #[test]
    fn paint_progress_refuses_a_deferred_traversal() {
        for len in [512, 4096] {
            let started = std::time::Instant::now();
            let mut shaper = DeterministicShaper { em: 1. };
            let p = Prepared::new(
                &Items::plain(&"x".repeat(len)),
                &[TextStyle::default()],
                Settings {
                    width: LayoutUnit::from_raw(64),
                    ..Settings::default()
                },
                &mut shaper,
            );
            let mut job = p.job();
            let law = len..=11 * len + 32;
            let (line, work, peak) = check_paint_law(law.clone(), || {
                let before = job.paint_steps;
                let result = job.next(&p, &mut shaper, None, &mut Budget::new(1));
                (result, job.paint_steps - before)
            })
            .unwrap();
            assert_eq!(p.layout(&mut shaper, None), [line]);
            assert_eq!(peak, 128);

            assert_eq!(
                check_paint_law(law.clone(), || (Poll::Pending, 129)),
                Err("one poll did more than 128 paint steps"),
            );
            let mut deferred = p.job();
            let mut fake_polls = len.div_ceil(128);
            assert_eq!(
                check_paint_law(law, || {
                    if fake_polls > 0 {
                        fake_polls -= 1;
                        return (Poll::Pending, 0);
                    }
                    let result = deferred.next(&p, &mut shaper, None, &mut Budget::new(u32::MAX));
                    (result, deferred.paint_steps)
                }),
                Err("one poll did more than 128 paint steps"),
            );
            println!(
                "{len} cells: {work} paint steps, peak {peak}, {:?}",
                started.elapsed()
            );
        }
    }
    #[test]
    fn a_whole_joining_run_is_charged_even_when_only_one_glyph_paints() {
        for len in [512, 4096] {
            let started = std::time::Instant::now();
            let mut shaper = DeterministicShaper { em: 1. };
            let mut p = Prepared::new(
                &Items::plain(&format!("{} ب", "ب".repeat(len))),
                &[TextStyle::default()],
                Settings {
                    direction: Direction::Rtl,
                    ..Default::default()
                },
                &mut shaper,
            );
            assert_eq!(p.runs.len(), 1);
            let end = p.flow.byte(len);
            assert!(p.runs[0].run.bytes.contains(&end));
            p.runs[0].shaped.unsafe_to_break = None;
            p.runs[0].shaped.unsafe_to_concat = None;
            let boundary = CssBreak {
                byte: end,
                kind: BreakKind::Soft,
                state: Default::default(),
                after_lookahead: Default::default(),
            };
            let paint = || paint::PaintJob::new(&p, len - 1, boundary, LayoutUnit::ZERO, 0., 1.);
            let law = 3 * len..=3 * len + 64;
            let mut job = paint();
            let (line, total, peak) = check_paint_law(law.clone(), || {
                let before = job.steps;
                let result = job.poll(&p, &mut shaper, &mut Budget::new(1));
                (result.map(|(line, _)| Some(line)), job.steps - before)
            })
            .unwrap();
            assert_eq!(line.glyphs.len(), 1);
            assert_eq!(line.glyphs[0].glyph.cluster as usize, p.flow.byte(len - 1));
            let mut deferred = paint();
            assert_eq!(
                check_paint_law(law, || {
                    let result = deferred.poll(&p, &mut shaper, &mut Budget::new(u32::MAX));
                    (result.map(|(line, _)| Some(line)), deferred.steps)
                }),
                Err("one poll did more than 128 paint steps"),
            );
            p.settings.joining = Joining::VirtualJoiner;
            let mut virtual_job =
                paint::PaintJob::new(&p, len - 1, boundary, LayoutUnit::ZERO, 0., 1.);
            let (virtual_line, virtual_work, _) = check_paint_law(1..=64, || {
                let before = virtual_job.steps;
                let result = virtual_job.poll(&p, &mut shaper, &mut Budget::new(1));
                (
                    result.map(|(line, _)| Some(line)),
                    virtual_job.steps - before,
                )
            })
            .unwrap();
            assert_eq!(line, virtual_line);
            println!("virtual joiner {len}: {virtual_work} paint steps");
            println!(
                "joining run {len}: {total} paint steps, peak {peak}, {:?}",
                started.elapsed()
            );
        }
    }
}
