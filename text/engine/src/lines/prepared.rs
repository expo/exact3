//! Width-independent immutable `PreparedCore`, detached `EditState`, and
//! read-only `BreakFilter` / `LineOffer` query descriptors (LLP 1186.004 S1).
use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;

/// Compact 8-byte break opportunity stored on `PreparedCore::breaks`.
/// Incremental-edit `BreakState`s live in optional `EditState` so non-editable
/// paragraphs pay zero bytes for them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BreakPoint {
    pub byte: u32,
    pub kind: BreakKind,
}

impl BreakPoint {
    #[inline(always)]
    pub fn new(byte: usize, kind: BreakKind) -> Self {
        Self {
            byte: u32::try_from(byte).expect("paragraph exceeds u32 byte range"),
            kind,
        }
    }

    #[inline(always)]
    pub fn byte(self) -> usize {
        self.byte as usize
    }
}

/// Read-only break filter applied during line walking without mutating
/// `PreparedCore::breaks` (replaces in-place `switch_to_min_intrinsic_step`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BreakFilter {
    #[default]
    Layout,
    MaxContent,
    MinContent,
}

/// Width-dependent line query offer passed alongside `&PreparedCore`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LineOffer {
    pub width: LayoutUnit,
    pub indent: LayoutUnit,
    pub filter: BreakFilter,
}

impl LineOffer {
    #[inline(always)]
    pub fn width(width: LayoutUnit) -> Self {
        Self {
            width,
            indent: LayoutUnit::ZERO,
            filter: BreakFilter::Layout,
        }
    }
}

impl Default for LineOffer {
    fn default() -> Self {
        Self {
            width: LayoutUnit::MAX,
            indent: LayoutUnit::ZERO,
            filter: BreakFilter::Layout,
        }
    }
}

/// Edit-only restart state detached from non-editable `PreparedCore`.
#[derive(Clone, Debug)]
pub struct EditState {
    pub checkpoints: Vec<bidi::Checkpoint>,
    pub break_states: Vec<(BreakState, BreakState)>,
    pub cluster_starts: Vec<u32>,
}

/// Rare per-paragraph tables boxed out of `PreparedCore` so plain single-style
/// paragraphs pay only an 8-byte `None` pointer instead of ~240 bytes of empty
/// `Vec` headers (LLP 1186.004 S1).
#[derive(Clone, Debug, Default)]
pub(super) struct RareData {
    pub(super) bases: Vec<u8>,
    pub(super) break_space_items: Vec<Range<usize>>,
    pub(super) spaced_hyphens: Vec<SpacedHyphen>,
    pub(super) tabs: Vec<(usize, TabStop)>,
    pub(super) edge_width: Vec<(f64, f64)>,
    pub(super) edge_prefix: Vec<f64>,
    pub(super) removed_edge_prefix: Vec<f64>,
    pub(super) box_fonts: Vec<FontMetrics>,
    pub(super) word_segmentations: Vec<Segmentation>,
    pub(super) vertical_calc: alloc::rc::Rc<[CalcExpression]>,
}

/// Compact, immutable, width-independent prepared paragraph core shareable via
/// `Rc<PreparedCore>` across intrinsic probes, layout, resizes, and glyphless
/// line walking (LLP 1186.004 S1).
#[derive(Clone, Debug)]
pub struct PreparedCore {
    pub flow: Flow,
    pub styles: alloc::rc::Rc<Vec<TextStyle>>,
    pub bidi: bidi::Paragraph,
    pub breaks: Vec<BreakPoint>,
    pub itemization: Itemization,
    pub runs: CachedRuns,
    pub shape_failure: Option<ShapeFailure>,
    pub default_base: u8,
    pub direction: Direction,
    pub joining: Joining,
    pub shaper_caps: ShaperCapabilities,
    /// True iff every break boundary in this paragraph satisfies the proven
    /// plain cached LTR/pure-RTL invariants under `shaper_caps` (`LLP 1186.004` D1/D2).
    pub all_breaks_prefix_exact: bool,
    /// True iff every non-emergency break boundary (`Soft | Forced | End`) and
    /// paragraph start satisfies the proven plain cached LTR/pure-RTL invariants.
    pub(crate) soft_breaks_prefix_exact: bool,
    /// True iff paragraph-level invariants hold for per-line O(1) prefix walking
    /// (single style, plain text without boxes/tabs/edges/shy/justify, uniform
    /// base level `0` or pure-RTL `1`).
    pub(crate) plain_prefix_header: bool,
    /// True iff at least one run belongs to a cursive joining script (`Arabic`, etc.).
    pub(crate) has_joining_runs: bool,
    pub(crate) estimated_heap_bytes: u32,
    pub tab_size: f64,
    pub(super) prefix: Vec<f64>,
    /// Empty when computed inline (plain `<= 1024` cells) or identity.
    pub(super) trim_end: Vec<u32>,
    /// Empty when computed inline (plain `<= 1024` cells) or identity.
    pub(super) trim_start: Vec<u32>,
    /// Empty when every run shares `strut` metrics.
    pub(super) metrics: Vec<FontMetrics>,
    pub(super) strut: FontMetrics,
    /// Rare tables (tabs, hyphens, inline edges, non-uniform bases, word segs).
    pub(super) rare: Option<Box<RareData>>,
    /// Optional detached incremental-edit restart tables (`None` for layout).
    pub edit: Option<Box<EditState>>,
}

impl PreparedCore {
    /// Approximate retained Rust-heap bytes of this `PreparedCore` in O(1) time,
    /// used for bounded session LRU accounting (`LLP 1186.004` D3).
    #[inline(always)]
    pub fn estimated_bytes(&self) -> usize {
        self.estimated_heap_bytes as usize
    }

    #[inline(always)]
    pub(super) fn vertical_calc(&self) -> alloc::rc::Rc<[CalcExpression]> {
        self.rare
            .as_deref()
            .map_or_else(|| alloc::rc::Rc::from([]), |r| r.vertical_calc.clone())
    }

    pub(super) fn spaced_hyphen(&self, start: usize, end: usize) -> Option<&SpacedHyphen> {
        let hyphens = self.spaced_hyphens();
        let at = hyphens.partition_point(|h| h.end < end);
        hyphens.get(at).filter(|h| {
            start <= h.cell && (h.cell + 1 < end || end == self.flow.cells.len() && h.end == end)
        })
    }

    /// Where the content of a line ends that a forced break or the
    /// paragraph's end closes after out-of-flow places: a collapsible space
    /// before them is removed as if they were not there, so they stay on
    /// the line when it fits without the space. A hanging space is still
    /// measured: the places after one that does not fit leave the line.
    pub(super) fn before_ending_places(&self, start: usize, end: usize) -> usize {
        let cells = &self.flow.cells;
        if end <= start || !cells[end - 1].is_place() {
            return end;
        }
        let mut content = end;
        while content > start {
            let c = cells[content - 1];
            let removed = c.ch() == ' '
                && whitespace::phase_two(self.styles[self.flow.style(content - 1)].white_space)
                    == whitespace::Trailing::Remove;
            if !(c.is_place() || removed || c.is_undecorated_empty()) {
                break;
            }
            content -= 1;
        }
        match cells.get(content.wrapping_sub(1)) {
            Some(c) if content > start && matches!(c.ch(), ' ' | '\t') => end,
            _ => content,
        }
    }

    /// The first cell from `start` that a line's leading trim leaves and
    /// that is no bare paint position: a line holds more than the places
    /// and empty boxes it begins with.
    pub(super) fn leading(&self, start: usize) -> usize {
        let mut i = self.trim_start_at(start);
        while self
            .flow
            .cells
            .get(i)
            .is_some_and(|c| c.is_undecorated_empty())
        {
            i = self.trim_start_at(i + 1);
        }
        i
    }

    /// A place that follows a hanging space and has white space after it:
    /// an overflowing word keeps the group together when the spaces are in
    /// its bidi run. At a different level they can wrap before the place.
    pub(super) fn after_hanging_space_with(&self, end: usize, settings: &Settings) -> bool {
        let cells = &self.flow.cells;
        let space = |c: &crate::items::Cell| matches!(c.ch(), ' ' | '\t');
        let word = self.trim_end_at(end);
        if end == 0
            || !cells.get(end).is_some_and(|c| c.is_place())
            || !space(&cells[end - 1])
            || whitespace::phase_two(self.styles[self.flow.style(end - 1)].white_space)
                != whitespace::Trailing::Hang
        {
            return false;
        }
        let Some(next) = cells[end..].iter().find(|c| !c.is_place()) else {
            return false;
        };
        let separate_level =
            word > 0 && word < end && self.bidi.level(word - 1) != self.bidi.level(end - 1);
        let separate_text = self.itemization.context(end - 1) != self.itemization.context(end)
            || word > 0
                && word < end
                && self.itemization.context(word - 1) != self.itemization.context(end - 1);
        let separated = separate_level || space(next) && separate_text;
        (next.is_forced_break() || space(next))
            && (!separated || !settings.applies(PlaceRule::OverflowingWord))
    }

    #[inline(always)]
    pub(super) fn allowed_with(&self, b: &BreakPoint, joining: Joining) -> bool {
        if joining != Joining::WholeRun || !self.has_joining_runs {
            return true;
        }
        let byte = b.byte();
        let j = self.runs.partition_point(|r| r.run.bytes.end <= byte);
        self.runs.get(j).is_none_or(|r| {
            !shaping::joining_run(&r.run)
                || r.run.bytes.start == byte
                || r.cluster_start(byte) == byte
        })
    }

    #[inline(always)]
    pub fn word_segmentations(&self) -> &[Segmentation] {
        self.rare
            .as_deref()
            .map_or(&[], |r| r.word_segmentations.as_slice())
    }

    #[inline(always)]
    pub(crate) fn run_metrics(&self, run: usize) -> FontMetrics {
        if self.metrics.is_empty() {
            self.strut
        } else {
            self.metrics[run]
        }
    }

    #[inline(always)]
    pub(crate) fn box_fonts(&self) -> &[FontMetrics] {
        self.rare.as_deref().map_or(&[], |r| r.box_fonts.as_slice())
    }

    #[inline(always)]
    pub(super) fn tabs(&self) -> &[(usize, TabStop)] {
        self.rare.as_deref().map_or(&[], |r| r.tabs.as_slice())
    }

    #[inline(always)]
    pub(super) fn spaced_hyphens(&self) -> &[SpacedHyphen] {
        self.rare
            .as_deref()
            .map_or(&[], |r| r.spaced_hyphens.as_slice())
    }

    #[inline(always)]
    pub(crate) fn break_space_items(&self) -> &[Range<usize>] {
        self.rare
            .as_deref()
            .map_or(&[], |r| r.break_space_items.as_slice())
    }

    #[inline(always)]
    pub(crate) fn edge_prefix(&self) -> &[f64] {
        self.rare
            .as_deref()
            .map_or(&[], |r| r.edge_prefix.as_slice())
    }

    #[inline(always)]
    pub(crate) fn removed_edge_prefix(&self) -> &[f64] {
        self.rare
            .as_deref()
            .map_or(&[], |r| r.removed_edge_prefix.as_slice())
    }

    #[inline(always)]
    pub(crate) fn trim_start_at(&self, mut i: usize) -> usize {
        if !self.trim_start.is_empty() {
            return self.trim_start[i] as usize;
        }
        // Inline path used only when `!has_edges && !has_place && !has_paint_positions`
        // (or when precomputed `trim_start` was strictly identity).
        let cells = &self.flow.cells;
        while i < cells.len()
            && cells[i].ch() == ' '
            && whitespace::collapses(self.styles[self.flow.style(i)].white_space)
        {
            i += 1;
        }
        i
    }

    #[inline(always)]
    pub(crate) fn trim_end_at(&self, mut i: usize) -> usize {
        if !self.trim_end.is_empty() {
            return self.trim_end[i] as usize;
        }
        let cells = &self.flow.cells;
        while i > 0 {
            let c = cells[i - 1];
            let trailing = whitespace::phase_two(self.styles[self.flow.style(i - 1)].white_space);
            if (matches!(c.ch(), ' ' | '\t') && trailing != whitespace::Trailing::Keep)
                || c.is_forced_break()
            {
                i -= 1;
            } else {
                break;
            }
        }
        i
    }

    #[inline(always)]
    pub(crate) fn edge_width_at(&self, i: usize) -> (f64, f64) {
        self.rare
            .as_deref()
            .and_then(|r| r.edge_width.get(i).copied())
            .unwrap_or((0., 0.))
    }

    #[inline(always)]
    pub(crate) fn base_at(&self, i: usize) -> u8 {
        self.rare
            .as_deref()
            .and_then(|r| r.bases.get(i).copied())
            .unwrap_or(self.default_base)
    }

    /// Applies `filter` to a raw break opportunity without mutating `breaks`.
    #[inline]
    pub(crate) fn filter_break(
        &self,
        mut b: BreakPoint,
        filter: BreakFilter,
    ) -> Option<BreakPoint> {
        match filter {
            BreakFilter::Layout => Some(b),
            BreakFilter::MaxContent => {
                matches!(b.kind, BreakKind::Forced | BreakKind::End).then_some(b)
            }
            BreakFilter::MinContent => match b.kind {
                BreakKind::End | BreakKind::Forced | BreakKind::Soft => Some(b),
                BreakKind::Emergency => {
                    let end = self.flow.index(b.byte());
                    let style = &self.styles[self.flow.style(end - 1)];
                    if style.overflow_wrap == OverflowWrap::Anywhere
                        || style.word_break == WordBreak::BreakWord
                    {
                        b.kind = BreakKind::Soft;
                        Some(b)
                    } else {
                        None
                    }
                }
            },
        }
    }

    /// Returns the first break index `>= idx` accepted by `filter`.
    #[inline]
    pub(crate) fn next_filtered_break(&self, mut idx: usize, filter: BreakFilter) -> usize {
        if filter == BreakFilter::Layout {
            return idx;
        }
        while let Some(&b) = self.breaks.get(idx) {
            if self.filter_break(b, filter).is_some() {
                break;
            }
            idx += 1;
        }
        idx
    }
}

/// Borrowed view pairing `&PreparedCore` with `&Settings` and `BreakFilter` so
/// `PaintJob`, `LineJob`, and `PreparedCore` line walking share one core
/// without cloning `Rc<PreparedCore>` (`LLP 1186.004` D2).
#[derive(Clone, Copy)]
pub(crate) struct PreparedRef<'a> {
    pub(crate) core: &'a PreparedCore,
    pub(crate) settings: &'a Settings,
    pub(crate) filter: BreakFilter,
}

impl core::ops::Deref for PreparedRef<'_> {
    type Target = PreparedCore;
    #[inline(always)]
    fn deref(&self) -> &Self::Target {
        self.core
    }
}

/// Prepared paragraph binding an immutable shared `Rc<PreparedCore>` to a
/// width/indent `Settings` and read-only `BreakFilter`.
#[derive(Clone, Debug)]
pub struct Prepared {
    pub core: alloc::rc::Rc<PreparedCore>,
    pub settings: Settings,
    pub filter: BreakFilter,
}

impl core::ops::Deref for Prepared {
    type Target = PreparedCore;
    #[inline(always)]
    fn deref(&self) -> &Self::Target {
        &self.core
    }
}

impl Prepared {
    #[inline(always)]
    pub(crate) fn as_ref(&self) -> PreparedRef<'_> {
        PreparedRef {
            core: &self.core,
            settings: &self.settings,
            filter: self.filter,
        }
    }

    /// Validates styles and resolves width-dependent `text-indent` for a cached
    /// `Rc<PreparedCore>` without re-preparing (`LLP 1186.004` D3).
    pub fn resolve_settings(
        styles: &[TextStyle],
        mut settings: Settings,
        basis: Option<LayoutUnit>,
        calc: Option<&CalcTable>,
    ) -> Result<Settings, LayoutRefusal> {
        settings.admit(styles, basis, calc)?;
        Ok(settings)
    }

    /// Constructs a `Prepared` view over an existing shared `Rc<PreparedCore>`
    /// at a new width/indent offer with zero re-preparation.
    pub fn from_core(
        core: alloc::rc::Rc<PreparedCore>,
        settings: Settings,
        filter: BreakFilter,
    ) -> Self {
        Self {
            core,
            settings,
            filter,
        }
    }

    /// Returns the current width/indent/filter query offer for this view.
    #[inline]
    pub fn offer(&self) -> LineOffer {
        LineOffer {
            width: self.settings.width,
            indent: self.settings.indent,
            filter: self.filter,
        }
    }

    /// Updates the active read-only break filter without mutating `PreparedCore`.
    #[inline]
    pub fn set_filter(&mut self, filter: BreakFilter) {
        self.filter = filter;
        match filter {
            BreakFilter::MinContent => self.settings.width = LayoutUnit::ZERO,
            BreakFilter::MaxContent => self.settings.width = LayoutUnit::MAX,
            BreakFilter::Layout => {}
        }
    }
}
