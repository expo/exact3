//! UAX #9. Scalar indices address the resolution arrays; checkpoints use UTF-8 bytes.
use exact_layout::{Direction, UnicodeBidi};
use exact_text_tables::{bidi_bracket, bidi_class, BidiBracketType, BidiClass as C};
use std::ops::Range;
use C::*;
mod sequence;
fn isolate(c: C) -> bool {
    matches!(c, LRI | RLI | FSI)
}
fn removed(c: C) -> bool {
    matches!(c, LRE | RLE | LRO | RLO | PDF | BN)
}
fn direction(level: u8) -> C {
    if level & 1 == 0 {
        L
    } else {
        R
    }
}
pub fn controls(mode: UnicodeBidi, dir: Direction) -> (&'static str, &'static str) {
    let rtl = dir == Direction::Rtl;
    match mode {
        UnicodeBidi::Normal => ("", ""),
        UnicodeBidi::Plaintext => ("\u{2068}", "\u{2069}"),
        UnicodeBidi::Embed => (if rtl { "\u{202b}" } else { "\u{202a}" }, "\u{202c}"),
        UnicodeBidi::Isolate => (if rtl { "\u{2067}" } else { "\u{2066}" }, "\u{2069}"),
        UnicodeBidi::BidiOverride => (if rtl { "\u{202e}" } else { "\u{202d}" }, "\u{202c}"),
        UnicodeBidi::IsolateOverride => (
            if rtl {
                "\u{2068}\u{202e}"
            } else {
                "\u{2068}\u{202d}"
            },
            "\u{202c}\u{2069}",
        ),
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checkpoint {
    pub byte: usize,
    pub base: u8,
    pub strong: C,
    pub level: u8,
    pub resolved: C,
}
impl Checkpoint {
    /// Checkpoints exist only with empty nested stacks and no pending lookahead.
    pub fn compatible(&self, other: &Self) -> bool {
        (self.base, self.strong, self.level, self.resolved)
            == (other.base, other.strong, other.level, other.resolved)
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Paragraph {
    pub base: u8,
    pub original: Vec<C>,
    pub classes: Vec<C>,
    pub levels: Vec<Option<u8>>,
    pub checkpoints: Vec<Checkpoint>,
}
#[derive(Debug, PartialEq, Eq)]
pub struct VisualLine {
    pub levels: Vec<Option<u8>>,
    pub order: Vec<usize>,
}
impl Paragraph {
    pub fn line(&self, range: Range<usize>) -> VisualLine {
        self.line_with_base(range, self.base)
    }
    pub fn line_with_base(&self, range: Range<usize>, base: u8) -> VisualLine {
        self.line_with_hyphen(range, base, false)
    }
    pub(crate) fn line_with_hyphen(
        &self,
        range: Range<usize>,
        base: u8,
        visible_hyphen: bool,
    ) -> VisualLine {
        let mut job = VisualOrder::new(range, base, visible_hyphen);
        while !job.step(self) {}
        job.result
    }
}

enum VisualPhase {
    Hyphen,
    Reset,
    Gather,
    FindRun,
    ExtendRun {
        start: usize,
    },
    ReverseRun {
        left: usize,
        right: usize,
        next: usize,
    },
}

pub(crate) struct VisualOrder {
    range: Range<usize>,
    base: u8,
    hyphen: Option<u8>,
    reset: bool,
    level: u8,
    lowest_odd: u8,
    phase: VisualPhase,
    cursor: usize,
    /// Give each character X9 removed a paint position (the painter's
    /// order); the algorithm's own visual line leaves them out.
    paint_positions: bool,
    /// A removed character is painted at the level of the cell after it.
    beside_next: bool,
    /// Cells from here to the line's end are white space and out-of-flow
    /// places, which do not end the line's trailing white space.
    places: usize,
    /// The search for the level a removed character takes from the
    /// character before it: the lowest cell it has read, and whether that
    /// cell has a level. The removed characters before this one share it.
    seek: Option<(usize, bool)>,
    /// Cells that search has read.
    #[cfg(test)]
    level_reads: usize,
    /// The seed for its step bound: the search run to its end in one step.
    #[cfg(test)]
    whole_seek: bool,
    pub(crate) result: VisualLine,
}

impl VisualOrder {
    pub(crate) fn new(range: Range<usize>, base: u8, visible_hyphen: bool) -> Self {
        let len = range.len();
        Self {
            range,
            base,
            hyphen: None,
            reset: true,
            level: 0,
            lowest_odd: 126,
            phase: if visible_hyphen {
                VisualPhase::Hyphen
            } else {
                VisualPhase::Reset
            },
            cursor: len,
            paint_positions: false,
            beside_next: true,
            places: usize::MAX,
            seek: None,
            #[cfg(test)]
            level_reads: 0,
            #[cfg(test)]
            whole_seek: false,
            result: VisualLine {
                levels: Vec::with_capacity(len),
                order: Vec::with_capacity(len),
            },
        }
    }

    /// The painter's order: a removed character keeps a paint position.
    pub(crate) fn with_paint_positions(mut self, beside_next: bool) -> Self {
        self.paint_positions = true;
        self.beside_next = beside_next;
        self
    }

    /// The line ends in white space and out-of-flow places from this cell on.
    pub(crate) fn with_trailing_places(mut self, from: usize) -> Self {
        self.places = from;
        self
    }

    /// Advances by one level visit or one exchange in visual order.
    pub(crate) fn step(&mut self, paragraph: &Paragraph) -> bool {
        use VisualPhase::*;
        let levels = &mut self.result.levels;
        let order = &mut self.result.order;
        match self.phase {
            Hyphen => {
                if self.cursor > 0 {
                    self.cursor -= 1;
                    self.hyphen = paragraph.levels[self.range.start + self.cursor];
                    if self.hyphen.is_none() {
                        return false;
                    }
                }
                self.hyphen = self.hyphen.or(Some(self.base));
                self.cursor = self.range.len();
                self.phase = Reset;
            }
            Reset if self.cursor > 0 => {
                let i = self.range.start + self.cursor - 1;
                let mut level = paragraph.levels[i];
                if i + 1 == self.range.end {
                    level = self.hyphen.or(level);
                }
                if level.is_none() && self.paint_positions {
                    // A character X9 removed (a word joiner holding an empty
                    // box's place, an untaken soft hyphen, an explicit
                    // embedding control) keeps a paint position beside the
                    // cell after it on the line, at that cell's level. The
                    // last on its line is at the paragraph's level when the
                    // line's trailing white space is its neighbour, and at
                    // the level of the character before it otherwise (UAX
                    // #9 §5.2).
                    level = if i + 1 < self.range.end && self.beside_next {
                        levels.last().copied().flatten().or(Some(self.base))
                    } else if self.reset {
                        Some(self.base)
                    } else {
                        // A search back from the cell, one cell a step.
                        let (mut at, mut found) =
                            self.seek.filter(|&(at, _)| at < i).unwrap_or((i, false));
                        while !found && at > self.range.start {
                            at -= 1;
                            found = paragraph.levels[at].is_some();
                            self.seek = Some((at, found));
                            #[cfg(test)]
                            {
                                self.level_reads += 1;
                                if self.whole_seek {
                                    continue;
                                }
                            }
                            if !found && at > self.range.start {
                                return false;
                            }
                        }
                        match found {
                            true => paragraph.levels[at],
                            false => Some(self.base),
                        }
                    };
                } else if level.is_some() {
                    let c = paragraph.original[i];
                    if matches!(c, B | S) {
                        self.reset = true;
                        level = Some(self.base);
                    } else if matches!(c, WS | FSI | RLI | LRI | PDI) {
                        if self.reset {
                            level = Some(self.base);
                        }
                    } else if i < self.places {
                        self.reset = false;
                    }
                }
                self.cursor -= 1;
                levels.push(level);
            }
            Reset => self.phase = Gather,
            Gather if self.cursor < self.range.len() => {
                let i = self.cursor;
                let j = levels.len() - 1 - i;
                if i < j {
                    levels.swap(i, j);
                }
                if let Some(level) = levels[i] {
                    order.push(self.range.start + i);
                    self.level = self.level.max(level);
                    if level % 2 == 1 {
                        self.lowest_odd = self.lowest_odd.min(level);
                    }
                }
                self.cursor += 1;
            }
            Gather => {
                if self.level < self.lowest_odd {
                    return true;
                }
                self.phase = FindRun;
                self.cursor = 0;
            }
            FindRun => {
                if self.cursor == order.len() {
                    if self.level == self.lowest_odd {
                        return true;
                    }
                    self.level -= 1;
                    self.cursor = 0;
                } else if levels[order[self.cursor] - self.range.start] >= Some(self.level) {
                    self.phase = ExtendRun { start: self.cursor };
                    self.cursor += 1;
                } else {
                    self.cursor += 1;
                }
            }
            ExtendRun { start } => {
                if self.cursor < order.len()
                    && levels[order[self.cursor] - self.range.start] >= Some(self.level)
                {
                    self.cursor += 1;
                } else {
                    self.phase = ReverseRun {
                        left: start,
                        right: self.cursor - 1,
                        next: self.cursor,
                    };
                }
            }
            ReverseRun { left, right, next } => {
                if left < right {
                    order.swap(left, right);
                    self.phase = ReverseRun {
                        left: left + 1,
                        right: right - 1,
                        next,
                    };
                } else {
                    self.cursor = next;
                    self.phase = FindRun;
                }
            }
        }
        false
    }
}

#[derive(Clone, Copy)]
struct Status {
    level: u8,
    override_dir: Option<C>,
    isolate: bool,
}
/// Resolve one P1 paragraph, including its optional terminal separator. None selects P2/P3.
pub fn resolve(text: &str, base: Option<u8>) -> Paragraph {
    resolve_from(text, base, None)
}
pub fn resume(text: &str, checkpoint: &Checkpoint) -> Paragraph {
    resolve_from(text, Some(checkpoint.base), Some(checkpoint.strong))
}
fn resolve_from(text: &str, requested: Option<u8>, restart: Option<C>) -> Paragraph {
    let chars: Vec<char> = text.chars().collect();
    let original: Vec<_> = chars.iter().copied().map(bidi_class).collect();
    let mut types = original.clone();
    let n = chars.len();
    let mut mate = vec![None; n];
    let mut inner: Vec<usize> = vec![];
    let mut fsi = vec![None; n];
    let mut first = None;
    for (i, &c) in original.iter().enumerate() {
        if isolate(c) {
            inner.push(i)
        } else if c == PDI {
            if let Some(j) = inner.pop() {
                mate[j] = Some(i)
            }
        } else if matches!(c, L | R | AL) {
            let slot = inner.last().map_or(&mut first, |&j| &mut fsi[j]);
            slot.get_or_insert(c);
        }
    }
    let base = requested.unwrap_or(u8::from(matches!(first, Some(R | AL))));
    assert!(base <= 1);
    let mut levels = vec![base; n];
    let mut stack = vec![Status {
        level: base,
        override_dir: None,
        isolate: false,
    }];
    let (mut overflow_iso, mut overflow_embed, mut valid_iso) = (0, 0, 0);
    let mut checkpoints = vec![];
    let mut brackets = vec![];
    let mut bracket_overflow = false;
    let mut byte = 0;
    for (i, &c) in original.iter().enumerate() {
        let top = *stack.last().unwrap();
        levels[i] = top.level;
        match c {
            RLE | RLO | RLI | LRE | LRO | LRI | FSI => {
                let iso = isolate(c);
                if iso {
                    types[i] = top.override_dir.unwrap_or(c)
                }
                let rtl =
                    matches!(c, RLE | RLO | RLI) || (c == FSI && matches!(fsi[i], Some(R | AL)));
                let next = if rtl {
                    (top.level + 1) | 1
                } else {
                    (top.level + 2) & !1
                };
                if next <= 125 && overflow_iso == 0 && overflow_embed == 0 {
                    stack.push(Status {
                        level: next,
                        isolate: iso,
                        override_dir: match c {
                            RLO => Some(R),
                            LRO => Some(L),
                            _ => None,
                        },
                    });
                    if iso {
                        valid_iso += 1
                    }
                } else if iso {
                    overflow_iso += 1
                } else if overflow_iso == 0 {
                    overflow_embed += 1
                }
            }
            PDI => {
                if overflow_iso > 0 {
                    overflow_iso -= 1
                } else if valid_iso > 0 {
                    overflow_embed = 0;
                    while !stack.pop().unwrap().isolate {}
                    valid_iso -= 1
                }
                let top = *stack.last().unwrap();
                levels[i] = top.level;
                types[i] = top.override_dir.unwrap_or(c);
            }
            PDF => {
                if overflow_iso == 0 {
                    if overflow_embed > 0 {
                        overflow_embed -= 1
                    } else if stack.len() > 1 && !top.isolate {
                        stack.pop();
                    }
                }
            }
            B => levels[i] = base,
            BN => (),
            _ => types[i] = top.override_dir.unwrap_or(c),
        }
        byte += chars[i].len_utf8();
        if requested.is_some()
            && !bracket_overflow
            && stack.len() == 1
            && overflow_iso == 0
            && overflow_embed == 0
        {
            if let Some((paired, kind)) = bidi_bracket(chars[i]) {
                match kind {
                    BidiBracketType::Open if brackets.len() == 63 => bracket_overflow = true,
                    BidiBracketType::Open => brackets.push(canonical(paired)),
                    BidiBracketType::Close => {
                        if let Some(j) = brackets.iter().rposition(|&v| v == canonical(chars[i])) {
                            brackets.truncate(j)
                        }
                    }
                }
            }
            if brackets.is_empty() && matches!(c, L | R | AL) {
                checkpoints.push((i, byte));
            }
        }
    }
    let active: Vec<_> = (0..n).filter(|&i| !removed(original[i])).collect();
    let mut runs: Vec<Range<usize>> = vec![];
    let mut run_at = vec![0; n];
    for (j, &i) in active.iter().enumerate() {
        if j == 0 || levels[i] != levels[active[j - 1]] {
            runs.push(j..j + 1)
        } else {
            runs.last_mut().unwrap().end = j + 1
        }
        run_at[i] = runs.len() - 1;
    }
    let mut visited = vec![false; runs.len()];
    let mut implicit = levels.clone();
    for k in 0..runs.len() {
        if visited[k] {
            continue;
        }
        let mut seq = vec![];
        let mut run = k;
        let start = runs[k].start;
        let initial = active[start];
        let sos = direction(levels[initial].max(if start > 0 {
            levels[active[start - 1]]
        } else {
            base
        }));
        let end = loop {
            visited[run] = true;
            let r = runs[run].clone();
            seq.extend_from_slice(&active[r.clone()]);
            let last = active[r.end - 1];
            if let Some(next) = mate[last] {
                let j = run_at[next];
                if !visited[j] {
                    run = j;
                    continue;
                }
            }
            break r.end;
        };
        let last = *seq.last().unwrap();
        let eos = direction(
            levels[last].max(if end < active.len() && !isolate(original[last]) {
                levels[active[end]]
            } else {
                base
            }),
        );
        let strong = if start == 0 && levels[initial] == base {
            restart.unwrap_or(sos)
        } else {
            sos
        };
        let classes = sequence::resolve(
            &seq,
            &types,
            &original,
            &chars,
            levels[initial],
            (eos, strong),
        );
        for (&i, c) in seq.iter().zip(classes) {
            types[i] = c;
            implicit[i] += match (levels[i] & 1, c) {
                (0, R) | (1, L | EN | AN) => 1,
                (0, EN | AN) => 2,
                _ => 0,
            }
        }
    }
    let checkpoints = checkpoints
        .into_iter()
        .map(|(i, byte)| Checkpoint {
            byte,
            base,
            strong: original[i],
            level: implicit[i],
            resolved: types[i],
        })
        .collect();
    let levels = implicit
        .into_iter()
        .zip(&original)
        .map(|(v, &c)| (!removed(c)).then_some(v))
        .collect();
    Paragraph {
        base,
        levels,
        classes: types,
        original,
        checkpoints,
    }
}
fn canonical(c: char) -> char {
    match c {
        '\u{2329}' => '〈',
        '\u{232a}' => '〉',
        _ => c,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Cost law (LLP 1177.010 W10, LLP 1186 §3.2): the level a removed
    /// character takes from the character before it is sought a cell a
    /// step, and the removed characters before it share the search. A
    /// strong character, `n` characters the algorithm removes and a strong
    /// one, painted without the rule that puts a removed character beside
    /// the cell after it: `n` cells read, one a step at most, at 512 and
    /// 4,096. Seeded: the search run to its end in one step.
    #[test]
    fn a_removed_characters_level_is_sought_a_cell_a_step() {
        for n in [512usize, 4096] {
            let text: String = std::iter::once('a')
                .chain(std::iter::repeat_n('\u{ad}', n))
                .chain(std::iter::once('b'))
                .collect();
            let paragraph = resolve(&text, Some(0));
            assert_eq!(paragraph.levels.len(), n + 2);
            assert!(paragraph.levels[1..=n].iter().all(Option::is_none));
            let run = |whole: bool| {
                let mut order = VisualOrder::new(0..n + 2, 0, false).with_paint_positions(false);
                order.whole_seek = whole;
                let (mut steps, mut widest) = (0, 0);
                loop {
                    let before = order.level_reads;
                    let done = order.step(&paragraph);
                    steps += 1;
                    widest = widest.max(order.level_reads - before);
                    if done {
                        return (order.level_reads, widest, steps, order.result.levels);
                    }
                }
            };
            let (reads, widest, steps, levels) = run(false);
            assert_eq!(levels, vec![Some(0); n + 2]);
            assert_eq!((reads, widest), (n, 1));
            let (seeded, whole, _, seeded_levels) = run(true);
            assert_eq!((seeded, seeded_levels), (reads, levels));
            assert_eq!(whole, n);
            println!(
                "{n} removed: {reads} cells read in {steps} steps; seeded {whole} in one step"
            );
        }
    }
}
