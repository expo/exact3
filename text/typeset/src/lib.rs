//! Who breaks a paragraph's lines (LLP 1186 §5.7). Layout reads lines through
//! this boundary and cannot tell which implementation wrote them.
#![forbid(unsafe_code)]
use exact_layout::{Budget, Direction, LayoutRefusal, Shaper, TextIndent, TextStyle};
use exact_text::{
    items::{Flow, Items},
    lines::{Exclusions, Line, LineJob, Prepared, Settings},
    shaping::hidden,
    whitespace::{collapses, phase_two, Trailing},
};
use std::{cell::RefCell, ops::Range, rc::Rc, task::Poll};

/// A paragraph the typesetter cannot break as its styles ask, named by the
/// property that asks it. The fix is to select the engine for that paragraph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Refusal(pub &'static str);

/// One paragraph being broken into lines. It is its reader's to keep: what
/// its text and styles decided stays, and a new offer lays it out again.
pub trait ParagraphLines {
    /// The next line below the lines already read, in the free segments
    /// `exclusions` gives for its band; `None` after the last line. A caller
    /// that keeps a line limit stops asking.
    fn next_line(&mut self, exclusions: Option<&Exclusions<'_>>) -> Result<Option<Line>, Refusal>;
    /// Begins again at the first line under `settings`: another width or
    /// indent for the same text, styles, direction and tab size.
    fn rewind(&mut self, settings: &Settings);
}

/// A host's selection of who breaks lines.
pub trait Typesetter {
    fn paragraph(
        &mut self,
        items: &Items,
        styles: &[TextStyle],
        settings: &Settings,
    ) -> Result<Box<dyn ParagraphLines>, Refusal>;
}

/// Every line of one paragraph.
pub fn lines(
    typesetter: &mut dyn Typesetter,
    items: &Items,
    styles: &[TextStyle],
    settings: &Settings,
    exclusions: Option<&Exclusions<'_>>,
) -> Result<Vec<Line>, Refusal> {
    rest(
        typesetter.paragraph(items, styles, settings)?.as_mut(),
        exclusions,
    )
}

/// The lines of a paragraph that it has not given yet.
pub fn rest(
    paragraph: &mut dyn ParagraphLines,
    exclusions: Option<&Exclusions<'_>>,
) -> Result<Vec<Line>, Refusal> {
    let mut out = vec![];
    while let Some(line) = paragraph.next_line(exclusions)? {
        out.push(line);
    }
    Ok(out)
}

/// The engine as the breaker, over a session's shaper.
pub struct EngineTypesetter<S>(pub Rc<RefCell<S>>);

impl<S> EngineTypesetter<S> {
    pub fn new(shaper: S) -> Self {
        Self(Rc::new(RefCell::new(shaper)))
    }
}

struct EngineLines<S> {
    prepared: Prepared,
    job: Result<LineJob, Refusal>,
    shaper: Rc<RefCell<S>>,
}

impl<S: Shaper + 'static> Typesetter for EngineTypesetter<S> {
    fn paragraph(
        &mut self,
        items: &Items,
        styles: &[TextStyle],
        settings: &Settings,
    ) -> Result<Box<dyn ParagraphLines>, Refusal> {
        let shaper = &mut *self.0.borrow_mut();
        let prepared = Prepared::new(items, styles, settings.clone(), shaper).map_err(|why| {
            match why {
                LayoutRefusal::UnlinkedSolver(name) => Refusal(name),
                // Only the resolved first-line offset carries a length diagnostic here.
                LayoutRefusal::InvalidLength(_) => Refusal("text-indent"),
                _ => Refusal("paragraph preparation"),
            }
        })?;
        Ok(Box::new(EngineLines {
            job: Ok(prepared.job()),
            prepared,
            shaper: self.0.clone(),
        }))
    }
}

impl<S: Shaper> ParagraphLines for EngineLines<S> {
    fn next_line(&mut self, exclusions: Option<&Exclusions<'_>>) -> Result<Option<Line>, Refusal> {
        let job = self.job.as_mut().map_err(|why| *why)?;
        let shaper = &mut *self.shaper.borrow_mut();
        loop {
            let mut budget = Budget::new(u32::MAX);
            if let Poll::Ready(line) = job.next(&self.prepared, shaper, exclusions, &mut budget) {
                return Ok(line);
            }
        }
    }
    fn rewind(&mut self, settings: &Settings) {
        self.prepared.settings = settings.clone();
        if let Some(properties) = self
            .prepared
            .styles
            .first()
            .and_then(|style| style.properties.as_ref())
            .filter(|p| p.indent != TextIndent::default())
        {
            match properties.resolve_indent(Some(settings.width), None) {
                Ok(indent) => self.prepared.settings.indent = indent,
                Err(_) => {
                    self.job = Err(Refusal("text-indent"));
                    return;
                }
            }
        }
        self.job = Ok(self.prepared.job());
    }
}

/// A character that sets its line's text right to left, or orders it.
fn orders(c: char) -> bool {
    matches!(c as u32, 0x590..=0x8ff | 0xfb1d..=0xfdff | 0xfe70..=0xfeff | 0x10800..=0x10fff)
        || matches!(c as u32, 0x1e800..=0x1efff | 0x202a..=0x202e | 0x2066..=0x2069 | 0x200f)
}

/// How far a pen, held in 1/64 px, may stand from the pen and advance
/// before it, in pixels.
const PEN: f64 = 1. / 32.;

fn check_ranges(
    line: &Line,
    flow: &Flow,
    cells: Range<usize>,
    number: usize,
) -> Result<(), String> {
    let intervals = &line.text_ranges;
    let mut previous_glyphs = 0;
    let mut pen = line.origin.to_f64();
    for item in intervals {
        let count = item.glyphs_before;
        if count < previous_glyphs || count > line.glyphs.len() {
            return Err(format!(
                "line {number} has an interval outside its visual glyph order"
            ));
        }
        if count > previous_glyphs {
            let g = &line.glyphs[count - 1];
            pen = g.inline.to_f64() + f64::from(g.glyph.advance);
        }
        let range = &item.range;
        let left = pen + item.gap.to_f64();
        if (range.position.x.to_f64() - left).abs() > PEN
            || (range.width.to_f64() - item.advance.to_f64()).abs() > PEN
        {
            let kind = if range.character == '\t' {
                "tab interval"
            } else {
                "text interval"
            };
            return Err(format!(
                "line {number} has a {kind} outside its visual pen at byte {}",
                item.byte
            ));
        }
        previous_glyphs = count;
        pen = (range.position.x + range.width).to_f64();
    }
    let required = cells
        .filter(|&idx| !flow.source(idx).is_empty() && flow.cells[idx].is_glyphless_interval());
    let mut ranges: Vec<_> = intervals.iter().collect();
    ranges.sort_unstable_by_key(|item| item.byte);
    let mut records = ranges.into_iter();
    for idx in required {
        let cell = flow.cells[idx];
        let Some(item) = records.next() else {
            return Err(format!(
                "line {number} lacks the text range at byte {}",
                cell.byte()
            ));
        };
        let range = &item.range;
        if item.byte != cell.byte()
            || range.source != flow.source(idx)
            || range.character != cell.ch()
            || range.width.raw() < 0
            || !cell.is_tab() && range.width.raw() != 0
            || !line.shifted_baselines
                && !line.empty_inline_line
                && range.position.y != line.baseline
        {
            return Err(format!(
                "line {number} has an invalid text range for byte {}",
                cell.byte()
            ));
        }
    }
    if let Some(item) = records.next() {
        let byte = item.byte;
        return Err(format!(
            "line {number} has an extra text range at byte {byte}"
        ));
    }
    Ok(())
}

/// The record's law: what every reader may assume of the lines of `flow` in
/// `styles`, whoever broke them. The first failure is named.
/// - In order the lines hold the whole flow with no gap and no overlap. A
///   line begins and ends at a character of the flow's text, and its source
///   is its cells'. Its baseline lies in its box.
/// - A line is `forced` exactly when a hard break is its last cell, and no
///   hard break lies inside a line.
/// - Each glyph lies in its line, and its source begins where the cell its
///   cluster names does. The glyphs' source ranges, one for each cluster,
///   end at cells and do not overlap. A tab and a hard break lie in none,
///   and neither does a space the line removes: a collapsible one that
///   begins it, or one that ends it in a style that removes those. Every
///   other cell lies in one, unless it is a soft hyphen or a control, which
///   draw nothing. A space a style preserves is indentation, or hangs, and
///   has its glyph. Where the flow has inline boxes, a space that begins a
///   line may be either: a box's edge on it keeps it.
/// - Paint records the source byte of the chosen discretionary glyph. Its
///   cluster and complete source agree with that decision on a soft wrap.
/// - Every writer publishes one interval for each preserved tab and hard
///   break and each authored LRM, RLM or ALM, anchored to the visual pen
///   before it. Its flow byte, source bytes, character and placed baseline
///   belong to that cell. A tab spans the advance to its stop; the others
///   have zero width at their visual position. Synthetic controls have
///   empty source and no range.
/// - The glyphs of one cluster follow one another by their advances.
/// - Where the paragraph has no right-to-left character, the clusters stand
///   in visual order as in the source. Elsewhere they stand in runs, each
///   one way, which the rule above keeps apart.
pub fn law(
    lines: &[Line],
    flow: &Flow,
    styles: &[TextStyle],
    direction: Direction,
) -> Result<(), String> {
    let one_way = direction == Direction::Ltr && !flow.text.chars().any(orders);
    let (mut at, mut source_end) = (0, 0);
    for (i, line) in lines.iter().enumerate() {
        if line.bytes.start != at || line.bytes.end <= at || line.bytes.end > flow.text.len() {
            return Err(format!(
                "line {i} holds bytes {:?} where byte {at} begins the next line",
                line.bytes
            ));
        }
        at = line.bytes.end;
        // Before either end is read as a cell: a byte inside a character
        // reads as the cell after it.
        let ends = [line.bytes.start, line.bytes.end];
        if let Some(byte) = ends.iter().find(|byte| !flow.text.is_char_boundary(**byte)) {
            return Err(format!("line {i} ends at byte {byte}, inside a character"));
        }
        if line.baseline > line.height && !line.empty_inline_line {
            return Err(format!("line {i} has its baseline below its box"));
        }
        let range = flow.index(line.bytes.start)..flow.index(line.bytes.end);
        let cells = &flow.cells[range.clone()];
        let last = cells[cells.len() - 1];
        let source = flow.source(range.start).start..flow.source(range.end - 1).end;
        if line.source != source || source.start < source_end {
            let found = &line.source;
            return Err(format!(
                "line {i} has source {found:?} where its cells' is {source:?}"
            ));
        }
        source_end = source.end;
        let inside = cells[..cells.len() - 1].iter().any(|c| c.is_forced_break());
        if line.forced != last.is_forced_break() || inside {
            let forced = line.forced;
            return Err(format!(
                "line {i} is forced: {forced}, and its hard breaks say otherwise"
            ));
        }
        check_ranges(line, flow, range.clone(), i)?;
        let discretionary = line.discretionary;
        if let Some(byte) = discretionary {
            if line.forced
                || line.bytes.end == flow.text.len()
                || !line.bytes.contains(&byte)
                || !flow
                    .cells
                    .get(flow.index(byte))
                    .is_some_and(|c| c.byte() == byte && c.is_soft_hyphen())
            {
                return Err(format!(
                    "line {i} records a discretionary break outside a soft hyphen at byte {byte}"
                ));
            }
        }
        let mut has_hyphen = false;
        let mut clusters: Vec<Range<usize>> = vec![];
        let mut pen = None;
        for glyph in &line.glyphs {
            let cluster = glyph.glyph.cluster as usize;
            // A cluster's glyphs follow one another by their advances: a
            // glyph that stands where the one before it stands, and moves
            // the pen, is that glyph twice.
            let at = glyph.inline.to_f64();
            if pen.is_some_and(|(of, pen): (usize, f64)| of == cluster && (at - pen).abs() > PEN) {
                return Err(format!(
                    "line {i} sets a glyph of byte {cluster} at {at}, where the glyph before \
                     it does not leave the pen"
                ));
            }
            pen = Some((cluster, at + f64::from(glyph.glyph.advance)));
            if !line.bytes.contains(&cluster) {
                return Err(format!(
                    "line {i} holds a glyph of byte {cluster} outside {:?}",
                    line.bytes
                ));
            }
            let glyph = &glyph.source;
            if glyph.start < source.start || glyph.end > source.end || glyph.start >= glyph.end {
                return Err(format!(
                    "line {i} maps a glyph to source {glyph:?} outside {source:?}"
                ));
            }
            // Each glyph by its own cell, before the ranges are put in
            // order: ranges that are another glyph's are in order too.
            let cell_idx = flow.index(cluster);
            let own = flow.cells.get(cell_idx).filter(|cell| {
                cell.byte() == cluster && flow.source(cell_idx).start == glyph.start
            });
            let Some(cell) = own else {
                return Err(format!(
                    "line {i} maps the glyph of byte {cluster} to source {glyph:?}, which does \
                     not begin where its cluster's cell does"
                ));
            };
            if cell.is_soft_hyphen() {
                has_hyphen = true;
                if discretionary != Some(cluster) {
                    return Err(format!(
                        "line {i} shows a hyphen for the soft hyphen at byte {cluster}, outside a discretionary break"
                    ));
                }
                if glyph != &flow.source(cell_idx) {
                    return Err(format!(
                        "line {i} extends a discretionary glyph beyond its source"
                    ));
                }
            }
            if clusters.last() != Some(glyph) {
                clusters.push(glyph.clone());
            }
        }
        if one_way && clusters.windows(2).any(|pair| pair[0].end > pair[1].start) {
            return Err(format!(
                "line {i} has clusters out of visual order: {clusters:?}"
            ));
        }
        if let Some(byte) = discretionary.filter(|_| !has_hyphen) {
            return Err(format!(
                "line {i} has no discretionary glyph at byte {byte}"
            ));
        }
        clusters.sort_by_key(|cluster| cluster.start);
        if let Some(pair) = clusters.windows(2).find(|pair| pair[0].end > pair[1].start) {
            let (a, b) = (&pair[0], &pair[1]);
            return Err(format!("line {i} has glyphs of {a:?} and of {b:?}"));
        }
        // The clusters are in order and apart, so the one that holds a cell
        // is found by its end, and each must end where a cell it holds does.
        let mut ended = vec![false; clusters.len()];
        let mode = |idx: usize| styles[flow.style(idx)].white_space;
        let leading = range
            .clone()
            .take_while(|&idx| flow.cells[idx].ch() == ' ' && collapses(mode(idx)))
            .count();
        let blank = cells
            .iter()
            .rev()
            .take_while(|c| c.ch() == ' ' || c.is_forced_break())
            .count();
        for (n, idx) in range.clone().enumerate() {
            let cell = flow.cells[idx];
            let cell_source = flow.source(idx);
            let start = cell_source.start;
            let holder = clusters.partition_point(|c| c.end <= start);
            let held = clusters.get(holder).filter(|c| c.start <= start);
            let covered = held.is_some() && !cell_source.is_empty();
            if held.is_some_and(|c| c.end == cell_source.end) {
                ended[holder] = true;
            }
            let alone = cell.is_glyphless_interval();
            let trailing = n >= cells.len() - blank && phase_two(mode(idx)) == Trailing::Remove;
            let removed = cell.ch() == ' ' && (n < leading || trailing);
            // An inline box's edge on a space that begins a line keeps the
            // space: where the flow has boxes, such a space may be either.
            let either = n < leading && !flow.edges.is_empty();
            let text = cell.is_text() && !hidden(cell.ch()) && !cell.ch().is_control();
            let draws = text && !removed || discretionary == Some(cell.byte());
            if covered && (alone || removed && !either) {
                return Err(format!(
                    "line {i} has a glyph whose source holds {:?} at {start}",
                    cell.ch()
                ));
            }
            if !covered && draws {
                return Err(format!(
                    "line {i} has no glyph for {:?} at {start}",
                    cell.ch()
                ));
            }
        }
        if let Some(cluster) = ended.iter().position(|ended| !ended) {
            return Err(format!(
                "line {i} has a glyph of {:?}, which is not its cells'",
                clusters[cluster]
            ));
        }
    }
    if at != flow.text.len() {
        return Err(format!("the lines end at byte {at} of {}", flow.text.len()));
    }
    Ok(())
}
