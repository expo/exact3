#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use crate::{
    bidi,
    itemize::{self, Itemization},
    items::*,
    linebreak::{for_flow, BreakKind, BreakState, CssBreak},
    shaping::{self, CachedRun, Joining},
    whitespace,
};
use core::{ops::Range, task::Poll};
use exact_layout::*;
use exact_text_tables::line_break_class;
mod balance;
mod prepare;
pub use prepare::Preparation;
mod hyphen;
use hyphen::SpacedHyphen;
mod paint;
mod pieces;
pub use balance::{BalancePolicy, BalanceSearch, BalanceSelector, BalancedLines};
pub use exact_layout::{fits, FIT_ALLOWANCE};
pub use hyphen::{following, Following};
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
    /// The `calc()` expressions of the paragraph's vertical alignments, by
    /// the `CalcId` its styles carry.
    pub vertical_calc: alloc::rc::Rc<[CalcExpression]>,
    /// A part of the place rule this development paragraph leaves out.
    #[cfg(debug_assertions)]
    pub omitted: Option<PlaceRule>,
}
impl Settings {
    /// Whether the paragraph applies a part of the place rule: always, but
    /// in a development paragraph that leaves it out.
    #[inline(always)]
    pub(crate) fn applies(&self, rule: PlaceRule) -> bool {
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
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            width: LayoutUnit::MAX,
            indent: LayoutUnit::ZERO,
            tab_size: 8.,
            direction: Direction::Ltr,
            joining: Joining::WholeRun,
            vertical_calc: alloc::rc::Rc::new([]),
            #[cfg(debug_assertions)]
            omitted: None,
        }
    }
}
impl Settings {
    fn admit(
        &mut self,
        styles: &[TextStyle],
        basis: Option<LayoutUnit>,
        calc: Option<&CalcTable>,
    ) -> Result<(), LayoutRefusal> {
        for (i, style) in styles.iter().enumerate() {
            self.admit_style(style, i == 0)?;
        }
        self.resolve_indent(styles, basis, calc)
    }
    fn admit_style(&self, style: &TextStyle, root: bool) -> Result<(), LayoutRefusal> {
        let writing = Writing {
            direction: self.direction,
            ..Default::default()
        };
        if let Some(name) = style
            .properties
            .as_ref()
            .and_then(|p| p.unsupported(style, root.then_some(writing)))
        {
            return Err(LayoutRefusal::UnlinkedSolver(name));
        }
        Ok(())
    }
    fn resolve_indent(
        &mut self,
        styles: &[TextStyle],
        basis: Option<LayoutUnit>,
        calc: Option<&CalcTable>,
    ) -> Result<(), LayoutRefusal> {
        if let Some(properties) = styles.first().and_then(|s| s.properties.as_ref()) {
            if properties.indent != TextIndent::default() {
                self.indent = properties.resolve_indent(basis, calc)?;
            }
        }
        Ok(())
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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlacedInline {
    pub node: NodeKey,
    pub style: usize,
    pub inline: LayoutUnit,
    pub width: LayoutUnit,
    pub baseline: LayoutUnit,
    /// The piece carries the box's physical left and right decorations.
    pub edges: [bool; 2],
    /// A culled box's rectangle that is a descendant box's border area:
    /// that box, whose padding and border give the block-axis extent.
    pub extent_of: Option<NodeKey>,
    /// A culled box's rectangle that is an atomic inline's border box: its
    /// top from the line box's top and its height.
    pub atomic: Option<[LayoutUnit; 2]>,
}
/// A selection interval anchored to the visual pen that precedes it.
#[derive(Clone, Debug, PartialEq)]
pub struct PlacedTextRange {
    pub byte: usize,
    pub range: LineTextRange,
    /// Number of glyphs already painted at this point in visual order.
    pub glyphs_before: usize,
    /// Advance from the previous glyph or interval end, or from the line origin.
    pub gap: LayoutUnit,
    /// Advance assigned by the logical tab stop before visual reordering.
    pub advance: LayoutUnit,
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
    /// Available inline advance after exclusions and indent.
    pub available: LayoutUnit,
    /// Inline extent including the shaped ranges' outward snapping.
    pub scrollable_width: LayoutUnit,
    /// Full-fragment selection and the signed scroll advance of its text run.
    pub selection_extension: Option<(LineSelectionExtension, LayoutUnit)>,
    /// Flow byte of the soft hyphen for which paint chose a glyph.
    pub discretionary: Option<usize>,
    pub forced: bool,
    pub empty_inline_line: bool,
    /// The inline interval of the line's hanging white space (CSS Text 3
    /// §4.1.3), which takes no part in scrollable overflow.
    pub hanging: Option<[LayoutUnit; 2]>,
    pub shifted_baselines: bool,
    pub glyphs: Vec<PlacedGlyph>,
    /// Glyphless selection intervals and their flow bytes for relative positioning.
    pub text_ranges: Vec<PlacedTextRange>,
    pub atomics: Vec<PlacedAtomic>,
    pub pieces: Vec<PlacedInline>,
    pub shape_failure: Option<ShapeFailure>,
}
/// The partially prepared runs have the same release owner as a completed paragraph.
#[derive(Clone)]
pub struct CachedRuns {
    values: Vec<CachedRun>,
    releases: Option<exact_layout::FragmentArena>,
}
impl<'a> IntoIterator for &'a CachedRuns {
    type Item = &'a CachedRun;
    type IntoIter = core::slice::Iter<'a, CachedRun>;
    fn into_iter(self) -> Self::IntoIter {
        self.values.iter()
    }
}
impl core::fmt::Debug for CachedRuns {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.values.fmt(f)
    }
}
impl core::ops::Deref for CachedRuns {
    type Target = Vec<CachedRun>;
    fn deref(&self) -> &Self::Target {
        &self.values
    }
}
impl core::ops::DerefMut for CachedRuns {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.values
    }
}
impl Drop for CachedRuns {
    fn drop(&mut self) {
        if let Some(arena) = &self.releases {
            arena.retire_values(core::mem::take(&mut self.values));
        }
    }
}

#[derive(Clone, Debug)]
pub struct Prepared {
    pub items: Items,
    pub flow: Flow,
    pub styles: alloc::rc::Rc<Vec<TextStyle>>,
    pub bidi: bidi::Paragraph,
    pub breaks: Vec<CssBreak>,
    pub(crate) raw_breaks: Option<Vec<CssBreak>>,
    pub word_segmentations: Vec<Segmentation>,
    pub itemization: Itemization,
    pub runs: CachedRuns,
    pub settings: Settings,
    pub shape_failure: Option<ShapeFailure>,
    pub(crate) cluster_starts: Vec<usize>,
    bases: Vec<u8>,
    prefix: Vec<f64>,
    /// Bidi text items whose spaces take part in line fitting.
    break_space_items: Vec<Range<usize>>,
    spaced_hyphens: Vec<SpacedHyphen>,
    tabs: Vec<(usize, TabStop)>,
    trim_end: Vec<usize>,
    trim_start: Vec<usize>,
    edge_width: Vec<(f64, f64)>,
    edge_prefix: Vec<f64>,
    /// The same prefix over only the edges on removable collapsible spaces.
    removed_edge_prefix: Vec<f64>,
    metrics: Vec<FontMetrics>,
    box_fonts: Vec<FontMetrics>,
    strut: FontMetrics,
}
pub(crate) fn height(m: FontMetrics, s: &TextStyle) -> f64 {
    s.used_line_height().map_or(
        f64::from(m.ascent) + f64::from(m.descent) + f64::from(m.line_gap),
        LayoutUnit::to_f64,
    )
}
impl Prepared {
    /// The resolved base direction of the paragraph `line` begins in. Under
    /// `unicode-bidi: plaintext` it is the direction of the paragraph's first
    /// strong character; otherwise it is the container's.
    pub fn line_direction(&self, line: &Line) -> Direction {
        match self.bases.get(self.flow.index(line.bytes.start)) {
            Some(1) => Direction::Rtl,
            Some(_) => Direction::Ltr,
            None => self.settings.direction,
        }
    }
    pub fn new(
        items: &Items,
        styles: &[TextStyle],
        mut settings: Settings,
        shaper: &mut dyn Shaper,
    ) -> Result<Self, LayoutRefusal> {
        settings.admit(styles, Some(settings.width), None)?;
        Self::prepare(items, styles, settings, shaper, None)
    }
    /// Prepare computed paragraph inputs with the owning tree's percentage basis and calculations.
    pub fn try_new(
        items: &Items,
        styles: &[TextStyle],
        mut settings: Settings,
        shaper: &mut dyn Shaper,
        basis: Option<LayoutUnit>,
        calc: &CalcTable,
    ) -> Result<Self, LayoutRefusal> {
        settings.admit(styles, basis, Some(calc))?;
        Self::prepare(items, styles, settings, shaper, None)
    }
    fn spaced_hyphen(&self, start: usize, end: usize) -> Option<&SpacedHyphen> {
        let at = self.spaced_hyphens.partition_point(|h| h.end < end);
        self.spaced_hyphens.get(at).filter(|h| {
            start <= h.cell && (h.cell + 1 < end || end == self.flow.cells.len() && h.end == end)
        })
    }
    /// Where the content of a line ends that a forced break or the
    /// paragraph's end closes after out-of-flow places: a collapsible space
    /// before them is removed as if they were not there, so they stay on
    /// the line when it fits without the space. A hanging space is still
    /// measured: the places after one that does not fit leave the line.
    fn before_ending_places(&self, start: usize, end: usize) -> usize {
        let cells = &self.flow.cells;
        if end <= start || !cells[end - 1].kind.place() {
            return end;
        }
        let mut content = end;
        while content > start {
            let c = &cells[content - 1];
            let removed = c.ch == ' '
                && whitespace::phase_two(self.styles[c.style].white_space)
                    == whitespace::Trailing::Remove;
            if !(c.kind.place()
                || removed
                || matches!(c.kind, ItemKind::EmptyInline { decorated: false }))
            {
                break;
            }
            content -= 1;
        }
        match cells.get(content.wrapping_sub(1)) {
            Some(c) if content > start && matches!(c.ch, ' ' | '\t') => end,
            _ => content,
        }
    }
    /// The first cell from `start` that a line's leading trim leaves and
    /// that is no bare paint position: a line holds more than the places
    /// and empty boxes it begins with.
    fn leading(&self, start: usize) -> usize {
        let mut i = self.trim_start[start];
        while self
            .flow
            .cells
            .get(i)
            .is_some_and(|c| matches!(c.kind, ItemKind::EmptyInline { decorated: false }))
        {
            i = self.trim_start[i + 1];
        }
        i
    }
    /// A place that follows a hanging space and has white space after it:
    /// an overflowing word keeps the group together when the spaces are in
    /// its bidi run. At a different level they can wrap before the place.
    fn after_hanging_space(&self, end: usize) -> bool {
        let cells = &self.flow.cells;
        let space = |c: &crate::items::Cell| matches!(c.ch, ' ' | '\t');
        let word = self.trim_end[end];
        if end == 0
            || !cells.get(end).is_some_and(|c| c.kind.place())
            || !space(&cells[end - 1])
            || whitespace::phase_two(self.styles[cells[end - 1].style].white_space)
                != whitespace::Trailing::Hang
        {
            return false;
        }
        let Some(next) = cells[end..].iter().find(|c| !c.kind.place()) else {
            return false;
        };
        let separate_level =
            word > 0 && word < end && self.bidi.levels[word - 1] != self.bidi.levels[end - 1];
        let owners = &self.itemization.contexts;
        let separate_text = owners[end - 1] != owners[end]
            || word > 0 && word < end && owners[word - 1] != owners[end - 1];
        let separated = separate_level || space(next) && separate_text;
        (next.kind == ItemKind::ForcedBreak || space(next))
            && (!separated || !self.settings.applies(PlaceRule::OverflowingWord))
    }
    fn measured(&self, start: usize, end: usize, origin: f64) -> f64 {
        Measure::new(self, start, origin)
            .through(self, end, false, &mut Budget::new(u32::MAX))
            .expect("the tab count fits the paragraph index range")
    }
    pub fn max_content_width(&self, shaper: &mut dyn Shaper) -> LayoutUnit {
        self.intrinsic(false, shaper)
    }
    pub fn min_content_width(&self, shaper: &mut dyn Shaper) -> LayoutUnit {
        self.intrinsic(true, shaper)
    }
    /// A word cut from one shaped text run uses the distance between
    /// its two rounded advances in that run for its minimum contribution.
    #[inline(always)]
    pub fn minimum_line_width(&self, line: &Line) -> LayoutUnit {
        self.minimum_segment_width(
            self.flow.index(line.bytes.start),
            self.flow.index(line.bytes.end),
            line.used,
        )
    }
    #[inline(always)]
    fn minimum_segment_width(&self, start: usize, end: usize, used_unit: LayoutUnit) -> LayoutUnit {
        let [run] = self.runs.as_slice() else {
            return used_unit;
        };
        let first = self.trim_start[start];
        let end = self.trim_end[end];
        if first >= end
            || self.flow.byte(first) < run.run.bytes.start
            || self.flow.byte(end) > run.run.bytes.end
            || !self.tabs.is_empty()
            || !self.edge_prefix.is_empty()
            || run.run.level.0 & 1 != 0
        {
            return used_unit;
        }
        let scale = f64::from(LayoutUnit::SCALE);
        let run_start = self.prefix[self.flow.index(run.run.bytes.start)];
        let start = (self.prefix[first] - run_start) * scale;
        let end = (self.prefix[end] - run_start) * scale;
        // Rounding the two ends can save one unit. A reshaped segment
        // or a line with another contribution keeps its measured width.
        let measured = f64::from(used_unit.raw());
        #[cfg(not(exact_core_no_std))]
        let ceil = |v: f64| v.ceil();
        #[cfg(exact_core_no_std)]
        let ceil = libm::ceil;
        if ceil(end - start) == measured && ceil(end) - ceil(start) < measured {
            used_unit - LayoutUnit::from_raw(1)
        } else {
            used_unit
        }
    }
    fn try_intrinsic_segment(
        &self,
        start: usize,
        end: usize,
        b: CssBreak,
        indent: f64,
        caps: exact_layout::ShaperCapabilities,
    ) -> Option<f64> {
        if b.byte < self.flow.text.len() && end > start && self.flow.cells[end - 1].ch == '\u{ad}' {
            return None;
        }
        let first = self.trim_start[start].min(end);
        let fit_end = self.trim_end[end].max(first);
        if first >= fit_end {
            return Some(0.);
        }
        let mut ink_end = end;
        while ink_end > fit_end {
            let c = &self.flow.cells[ink_end - 1];
            if c.kind == ItemKind::ForcedBreak
                || whitespace::phase_two(self.styles[c.style].white_space)
                    != whitespace::Trailing::Hang
            {
                ink_end -= 1;
            } else {
                break;
            }
        }
        let first_byte = self.flow.byte(first);
        let last_byte = self.flow.byte(ink_end);
        let fit_end_byte = self.flow.byte(fit_end);
        let mut r = self.runs.partition_point(|r| r.run.bytes.end <= first_byte);
        let mut x = indent;
        while let Some(cache) = self.runs.get(r).filter(|c| c.run.bytes.start < last_byte) {
            r += 1;
            let range = cache.run.bytes.start.max(first_byte)..cache.run.bytes.end.min(last_byte);
            if range.is_empty() {
                continue;
            }
            let run_start = self.flow.index(range.start);
            let run_end = self.flow.index(range.end);
            let alone = run_end == run_start + 1;
            match self.flow.cells[run_start].kind {
                ItemKind::AtomicInline { width, .. } if alone => {
                    if run_start < fit_end {
                        x += width.to_f64();
                    }
                    continue;
                }
                ItemKind::ForcedBreak => continue,
                ItemKind::EmptyInline { .. } if alone => continue,
                ItemKind::Tab => return None,
                _ => {}
            }
            let joining = shaping::joining_run(&cache.run);
            let joined = |at: usize| {
                cache.run.bytes.contains(&at)
                    && at > cache.run.bytes.start
                    && !self.flow.text[..at]
                        .chars()
                        .next_back()
                        .is_some_and(|c| c.is_whitespace() || c == '\u{ad}')
                    && !self.flow.text[at..].starts_with(char::is_whitespace)
            };
            let edges = shaping::Edges {
                join_start: joining && joined(range.start),
                join_end: joining && joined(range.end),
                hyphen: false,
            };
            let shaping::LineSource::Cached(indices) = cache.line_source(
                &self.styles[cache.run.style],
                range,
                self.settings.joining,
                edges,
                caps,
            ) else {
                return None;
            };
            let seg_end = run_end.min(fit_end);
            if run_start >= seg_end {
                continue;
            }
            let glyphs = &cache.shaped.glyphs[indices];
            let style = &self.styles[cache.run.style];
            let has_spacing =
                style.letter_spacing != LayoutUnit::ZERO || style.word_spacing != LayoutUnit::ZERO;
            let ltr = cache.run.level.0 & 1 == 0;
            if ltr {
                let mut g_idx = 0usize;
                for i in run_start..seg_end {
                    let cell = &self.flow.cells[i];
                    let mut adv = 0.;
                    while let Some(g) = glyphs.get(g_idx) {
                        if g.cluster as usize == cell.byte {
                            adv += f64::from(g.advance);
                            g_idx += 1;
                        } else {
                            break;
                        }
                    }
                    if has_spacing && cell.kind == ItemKind::Text {
                        adv += style.letter_spacing.to_f64();
                        if cell.ch == ' ' {
                            adv += style.word_spacing.to_f64();
                        }
                    }
                    x += adv;
                }
                if glyphs
                    .get(g_idx)
                    .is_some_and(|g| (g.cluster as usize) < fit_end_byte)
                {
                    return None;
                }
            } else {
                let mut g_idx = glyphs.len();
                for i in run_start..seg_end {
                    let cell = &self.flow.cells[i];
                    let mut adv = 0.;
                    while g_idx > 0 {
                        let g = &glyphs[g_idx - 1];
                        if g.cluster as usize == cell.byte {
                            adv += f64::from(g.advance);
                            g_idx -= 1;
                        } else {
                            break;
                        }
                    }
                    if has_spacing && cell.kind == ItemKind::Text {
                        adv += style.letter_spacing.to_f64();
                        if cell.ch == ' ' {
                            adv += style.word_spacing.to_f64();
                        }
                    }
                    x += adv;
                }
                if g_idx > 0 && (glyphs[g_idx - 1].cluster as usize) < fit_end_byte {
                    return None;
                }
            }
        }
        Some(x - indent)
    }
    fn intrinsic(&self, min: bool, shaper: &mut dyn Shaper) -> LayoutUnit {
        let fast_ok = self.tabs.is_empty()
            && self.edge_prefix.is_empty()
            && self.spaced_hyphens.is_empty()
            && !self.flow.has_place
            && !self.flow.has_paint_positions
            && self.itemization.boxes.is_empty();
        let caps = shaper.capabilities();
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
            let contribution = if fast_ok {
                if let Some(used) = self.try_intrinsic_segment(start, end, b, indent, caps) {
                    let mut typed = unit(used, Rounding::Ceil);
                    if fits(used, 0.) {
                        typed = typed.min(LayoutUnit::ZERO);
                    }
                    if min && unit(used, Rounding::Ceil) == typed {
                        self.minimum_segment_width(start, end, typed).to_f64()
                    } else {
                        used
                    }
                } else {
                    let (line, used) = self.paint(start, b, LayoutUnit::ZERO, indent, 0., shaper);
                    if min && unit(used, Rounding::Ceil) == line.used {
                        self.minimum_line_width(&line).to_f64()
                    } else {
                        used
                    }
                }
            } else {
                let (line, used) = self.paint(start, b, LayoutUnit::ZERO, indent, 0., shaper);
                if min && unit(used, Rounding::Ceil) == line.used {
                    self.minimum_line_width(&line).to_f64()
                } else {
                    used
                }
            };
            width = width.max(indent + contribution);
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
    pub(crate) fn synchronous_job(&self) -> LineJob {
        LineJob {
            synchronous: true,
            ..self.job()
        }
    }
    pub fn layout(
        &self,
        shaper: &mut dyn Shaper,
        exclusions: Option<&Exclusions<'_>>,
    ) -> Vec<Line> {
        let mut job = self.synchronous_job();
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
#[derive(Clone, Copy, Debug)]
struct TabStop {
    interval: f64,
    minimum: f64,
}
impl TabStop {
    fn advance(self, x: f64) -> f64 {
        let at = unit(x, Rounding::NearestAway).to_f64();
        let mut distance = if self.interval > 0. {
            #[cfg(not(exact_core_no_std))]
            let rem = at.rem_euclid(self.interval);
            #[cfg(exact_core_no_std)]
            let rem = {
                let r = libm::fmod(at, self.interval);
                if r < 0.0 {
                    r + self.interval
                } else {
                    r
                }
            };
            self.interval - rem
        } else {
            0.
        };
        if distance < self.minimum {
            distance += self.interval;
        }
        unit(at + distance, Rounding::NearestAway).to_f64() - x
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

/// A kept separator at a level change can be the only advance that
/// overflows. Its soft opportunity survives a separate forced ending;
/// when the ending belongs to its item they break together.
fn wrap_before_newline(p: &Prepared, start: usize, end: usize, used: f64, width: f64) -> bool {
    if end < start + 3 || !p.settings.applies(PlaceRule::WrapBeforeNewline) {
        return false;
    }
    let newline = &p.flow.cells[end - 1];
    let space = &p.flow.cells[end - 2];
    newline.kind == ItemKind::ForcedBreak
        && p.styles[newline.style].white_space == WhiteSpace::BreakSpaces
        && p.flow.opens_inline_at(newline.byte)
        && space.ch == ' '
        && p.break_space_items
            .binary_search_by_key(&(end - 1), |item| item.end)
            .is_ok()
        && p.styles[space.style].white_space == WhiteSpace::BreakSpaces
        && p.bidi.levels[end - 2] != p.bidi.levels[end - 3]
        && fits(used - (p.prefix[end - 1] - p.prefix[end - 2]), width)
}

/// The atomic item's own fit starts after the closing inline edge. If that
/// edge overflows a separately shaped collapsible space, the break must rewind
/// into the preceding text before the atomic item is considered.
fn closing_edge_overflows_before_atomic(p: &Prepared, end: usize, used: f64, width: f64) -> bool {
    if end < 2
        || p.trim_end[end] != end - 1
        || !p
            .flow
            .cells
            .get(end)
            .is_some_and(|c| matches!(c.kind, ItemKind::AtomicInline { .. }))
    {
        return false;
    }
    let space = &p.flow.cells[end - 1];
    let edge = p.edge_width[end - 1].1;
    if edge <= 0.
        || space.ch != ' '
        || whitespace::phase_two(p.styles[space.style].white_space) != whitespace::Trailing::Remove
        || p.bidi.levels[end - 1] == p.bidi.levels[end - 2]
    {
        return false;
    }
    let through_edge = used + (p.prefix[end] - p.prefix[end - 1]);
    through_edge - edge <= width && through_edge > width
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
    fn through(
        &mut self,
        p: &Prepared,
        end: usize,
        soft: bool,
        budget: &mut Budget,
    ) -> Option<f64> {
        let mut fit_end = p.trim_end[end].max(self.start).min(end);
        if !soft {
            fit_end = p.before_ending_places(self.start, fit_end);
        }
        while let Some(&(i, stop)) = p.tabs.get(self.next_tab) {
            if i >= fit_end {
                break;
            }
            if !budget.charge(1) {
                return None;
            }
            self.x += p.prefix[i] - p.prefix[self.settled] + p.edge_width[i].0;
            self.x += stop.advance(self.x) + p.edge_width[i].1;
            self.settled = i + 1;
            self.next_tab += 1;
        }
        let edges = p
            .edge_prefix
            .get(end)
            .map_or(0., |after| after - p.edge_prefix[fit_end])
            - if soft {
                p.removed_edge_prefix
                    .get(end)
                    .map_or(0., |after| after - p.removed_edge_prefix[fit_end])
            } else {
                0.
            };
        let used = self.x + (p.prefix[fit_end] - p.prefix[self.settled]) + edges - self.origin;
        // The breaker's word offer includes the possible discretionary ending.
        // An earlier word can wrap on that offer even if the settled line
        // removes the space and leaves its soft hyphen invisible.
        Some(match p.spaced_hyphen(self.start, end) {
            Some(h) => used
                .max(self.x - self.origin + (p.prefix[h.cell] - p.prefix[self.settled]) + h.width),
            None => used,
        })
    }
}
#[derive(Default)]
pub struct LineJob {
    pub(crate) start: usize,
    pub block: LayoutUnit,
    pub continuation: bool,
    scan: Option<Scan>,
    synchronous: bool,
    render: Option<Render>,
    probe_height: LayoutUnit,
    #[cfg(test)]
    paint_steps: usize,
    #[cfg(test)]
    atomic_break_work: AtomicBreakWork,
}

#[cfg(test)]
#[derive(Default)]
struct AtomicBreakWork {
    candidates: usize,
    checks: usize,
    repeat_check: bool,
}

struct Scan {
    measure: Measure,
    origin: f64,
    width: f64,
    next: usize,
    /// Where the line's first content begins: no line ends before it.
    leading: usize,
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
            // Tab stops count from the paragraph's inline start. The line's
            // physical origin and its distance from that edge can differ
            // when a float excludes one side of a right-to-left line.
            let tab_origin = |left: LayoutUnit, right: LayoutUnit| {
                let inset = if !p.tabs.is_empty()
                    && p.bases[self.start] == 1
                    && p.settings.applies(PlaceRule::TabRange)
                {
                    p.settings.width - right
                } else {
                    left
                };
                inset.to_f64() + indent
            };
            let mut segment = (LayoutUnit::ZERO, p.settings.width);
            if let Some(bands) = bands {
                let h = unit(height(p.strut, &p.styles[0]), Rounding::Ceil)
                    .max(LayoutUnit::from_raw(1))
                    .max(self.probe_height);
                self.probe_height = h;
                let available = bands(self.block, self.block.add(h));
                let end = p.flow.index(p.breaks[next].byte);
                if let Some(b) = available.iter().copied().find(|&(left, right)| {
                    let width = right.to_f64() - left.to_f64();
                    width >= p.settings.width.to_f64()
                        || fits(
                            p.measured(self.start, end, tab_origin(left, right)) + indent,
                            width,
                        )
                }) {
                    segment = b
                } else {
                    // Empty inline positions can stand beside the exclusion
                    // even when the first word must move below it.
                    let prefix = p.flow.cells[self.start..end]
                        .iter()
                        .take_while(|c| matches!(c.kind, ItemKind::EmptyInline { .. }))
                        .count();
                    let boundary = self.start + prefix;
                    let closed = prefix > 0 && {
                        let mut owner = p.itemization.contexts[boundary - 1];
                        while let Some(index) = owner {
                            let bx = &p.itemization.boxes[index];
                            if bx.cells.end > boundary {
                                break;
                            }
                            owner = bx.parent;
                        }
                        owner.is_none()
                    };
                    if let Some(&(left, right)) = available.first().filter(|_| closed) {
                        let width = (right - left).to_f64().max(0.) - indent;
                        let origin = left.to_f64() + indent;
                        let mut b = p.breaks[next];
                        if whitespace::wraps(p.styles[p.flow.cells[self.start].style].white_space)
                            && self.start + prefix < end
                        {
                            b.byte = p.flow.byte(self.start + prefix);
                            b.kind = BreakKind::Soft;
                        }
                        let mut paint =
                            paint::PaintJob::new(p, self.start, b, self.block, origin, width);
                        paint.synchronous = self.synchronous;
                        paint.tab_offset = tab_origin(left, right) - origin;
                        self.render = Some(Render {
                            wrap_newline: false,
                            tab_offset: paint.tab_offset,
                            origin,
                            width,
                            choices: vec![next],
                            earlier: vec![],
                            attempt: Attempt::Last,
                            paint: Some(paint),
                        });
                        return self.render(p, shaper, budget);
                    }
                    self.block = self.block.add(h);
                    continue;
                }
            }
            self.scan = Some(Scan {
                measure: Measure::new(p, self.start, tab_origin(segment.0, segment.1)),
                origin: segment.0.to_f64() + indent,
                width: segment.1.to_f64() - segment.0.to_f64() - indent,
                next,
                leading: p.leading(self.start),
                measuring: false,
                regular: vec![],
                emergency: vec![],
            });
        }
        let scan = self.scan.as_mut().unwrap();
        let wrap_newline = loop {
            let b = &p.breaks[scan.next];
            let end = p.flow.index(b.byte);
            let i = scan.next;
            if !scan.measuring {
                if !budget.charge(1) {
                    return Poll::Pending;
                }
                if (end <= scan.leading && matches!(b.kind, BreakKind::Emergency | BreakKind::Soft))
                    || !p.allowed(b)
                {
                    scan.next += 1;
                    continue;
                }
                scan.measuring = true;
            }
            let soft = matches!(b.kind, BreakKind::Soft | BreakKind::Emergency);
            let Some(used) = scan.measure.through(p, end, soft, budget) else {
                return Poll::Pending;
            };
            scan.measuring = false;
            scan.next += 1;
            let width = scan.width + FIT_ALLOWANCE;
            let mut fits = fits(used, scan.width);
            if fits && soft {
                #[cfg(test)]
                {
                    self.atomic_break_work.candidates += 1;
                    self.atomic_break_work.checks += 1;
                    if self.atomic_break_work.repeat_check {
                        self.atomic_break_work.checks += 1;
                        core::hint::black_box(closing_edge_overflows_before_atomic(
                            p, end, used, width,
                        ));
                    }
                }
                fits = !closing_edge_overflows_before_atomic(p, end, used, width);
            }
            if !fits && (!scan.regular.is_empty() || !scan.emergency.is_empty()) {
                break false;
            }
            if !fits && p.after_hanging_space(end) {
                continue;
            }
            // A line's candidates are few. A list that has filled 256 places is a line
            // as long as its paragraph: it takes a place for every break left, once, so
            // a candidate found moves none before it.
            let found = if b.kind == BreakKind::Emergency {
                &mut scan.emergency
            } else {
                &mut scan.regular
            };
            if found.len() == found.capacity() && found.len() >= 256 {
                found.reserve_exact(p.breaks.len() - i);
            }
            found.push(i);
            if !fits || matches!(b.kind, BreakKind::Forced | BreakKind::End) {
                break !fits
                    && b.kind == BreakKind::Forced
                    && wrap_before_newline(p, self.start, end, used, scan.width);
            }
        };
        let scan = self.scan.take().unwrap();
        let (choices, mut earlier) = if scan.regular.is_empty() {
            (scan.emergency, Vec::new())
        } else {
            (scan.regular, scan.emergency)
        };
        earlier.truncate(earlier.partition_point(|&j| j < choices[0]));
        self.render = Some(Render {
            wrap_newline,
            tab_offset: scan.measure.origin - scan.origin,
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
                let mut b = p.breaks[render.choices[index]];
                if render.wrap_newline {
                    b.byte = p.flow.byte(p.flow.index(b.byte) - 1);
                    b.kind = BreakKind::Soft;
                }
                let mut paint =
                    paint::PaintJob::new(p, self.start, b, self.block, render.origin, render.width);
                paint.tab_offset = render.tab_offset;
                paint.synchronous = self.synchronous;
                paint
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
            let fits = fits(used, render.width);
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
                    render.choices = core::mem::take(&mut render.earlier);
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
    wrap_newline: bool,
    tab_offset: f64,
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
mod scheduling_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_edge_checks_each_fitting_soft_candidate_once() {
        use exact_layout::{NodeKey, VerticalAlign};
        use std::time::Instant;
        let zero = LayoutUnit::ZERO;
        for paragraphs in [8, 64] {
            for with_atomic in [false, true] {
                let mut items = Items::default();
                for i in 0..paragraphs {
                    let source = 24 * i;
                    let node = NodeKey {
                        index: (2 * i) as u32,
                        generation: 0,
                    };
                    items.push(
                        ItemKind::InlineBoxStart {
                            node,
                            direction: Direction::Rtl,
                            continuation: false,
                            padding_start: zero,
                            border_start: zero,
                            margin_start: zero,
                            vertical_align: VerticalAlign::Baseline,
                            paint_only: false,
                        },
                        source..source,
                        0,
                    );
                    items.push_text("X XXXX XXX ", source, 0);
                    items.push(
                        ItemKind::InlineBoxEnd {
                            node,
                            padding_end: zero,
                            border_end: zero,
                            margin_end: LayoutUnit::from_raw(128),
                        },
                        source + 11..source + 11,
                        0,
                    );
                    if with_atomic {
                        items.push(
                            ItemKind::AtomicInline {
                                node: NodeKey {
                                    index: node.index + 1,
                                    generation: 0,
                                },
                                width: zero,
                                height: zero,
                                baseline: zero,
                                vertical_align: VerticalAlign::Baseline,
                                out_of_flow: false,
                            },
                            source + 11..source + 12,
                            0,
                        );
                    }
                    items.push_text("\n", source + 12, 0);
                }
                let mut shaper = DeterministicShaper { em: 16. };
                let p = Prepared::new(
                    &items,
                    &[TextStyle {
                        white_space: WhiteSpace::PreLine,
                        ..TextStyle::default()
                    }],
                    Settings {
                        width: LayoutUnit::from_raw(177 * 64),
                        direction: Direction::Rtl,
                        ..Settings::default()
                    },
                    &mut shaper,
                )
                .unwrap();
                for seeded in [false, true] {
                    let mut job = p.job();
                    job.atomic_break_work.repeat_check = seeded;
                    let start = Instant::now();
                    while !matches!(
                        job.next(&p, &mut shaper, None, &mut Budget::new(1)),
                        Poll::Ready(None)
                    ) {}
                    let AtomicBreakWork {
                        candidates, checks, ..
                    } = job.atomic_break_work;
                    println!(
                        "{paragraphs} paragraphs, atomic {with_atomic}, seed {seeded}, {checks}/{candidates} checks in {:?}",
                        start.elapsed()
                    );
                    assert!(candidates >= paragraphs);
                    assert_eq!(checks <= candidates, !seeded);
                }
            }
        }
    }

    #[test]
    fn a_line_reports_its_paragraph_base_direction() {
        let mut shaper = DeterministicShaper { em: 1. };
        let mut directions = |text: &str, bidi: UnicodeBidi, direction: Direction| {
            let style = TextStyle {
                unicode_bidi: bidi,
                white_space: WhiteSpace::PreLine,
                ..TextStyle::default()
            };
            let p = Prepared::new(
                &Items::plain(text),
                &[style],
                Settings {
                    width: LayoutUnit::from_raw(64 * 64),
                    direction,
                    ..Settings::default()
                },
                &mut shaper,
            )
            .unwrap();
            let lines = p.layout(&mut shaper, None);
            lines
                .iter()
                .map(|line| p.line_direction(line))
                .collect::<Vec<_>>()
        };
        use Direction::{Ltr, Rtl};
        let plaintext = UnicodeBidi::Plaintext;
        assert_eq!(directions("\u{200f}xx", plaintext, Ltr), [Rtl]);
        assert_eq!(directions("xx", plaintext, Rtl), [Ltr]);
        assert_eq!(directions("\u{200f}xx", UnicodeBidi::Isolate, Ltr), [Ltr]);
        assert_eq!(directions("xx", UnicodeBidi::Isolate, Rtl), [Rtl]);
        // Each paragraph resolves its own base.
        assert_eq!(directions("xx\n\u{5d0}x", plaintext, Ltr), [Ltr, Rtl]);
    }

    fn check_paint_law(
        law: core::ops::RangeInclusive<usize>,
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
            )
            .unwrap();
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
            )
            .unwrap();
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
