//! UAX #9. Scalar indices address the resolution arrays; checkpoints use UTF-8 bytes.
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use core::ops::Range;
use exact_layout::{Direction, UnicodeBidi};
use exact_text_tables::{bidi_bracket, bidi_class, BidiBracketType, BidiClass as C};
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
    /// Returns the resolved embedding level for cell `i`, supporting compacted
    /// uniform-LTR paragraphs where `levels` is omitted.
    #[inline]
    pub fn level(&self, i: usize) -> Option<u8> {
        if self.levels.is_empty() {
            Some(self.base)
        } else {
            self.levels.get(i).copied().flatten()
        }
    }

    /// Compacts retained bidi arrays after itemization: drops `classes` (unused
    /// after resolution) and `checkpoints` (unless editable), and omits `levels`
    /// and `original` when every cell has uniform LTR level 0 with no mixed base.
    pub(crate) fn compact(&mut self, keep_checkpoints: bool, uniform_ltr_base: bool) {
        self.classes = Vec::new();
        if !keep_checkpoints {
            self.checkpoints = Vec::new();
        }
        if uniform_ltr_base && self.base == 0 && self.levels.iter().all(|&l| l == Some(0)) {
            self.levels = Vec::new();
            self.original = Vec::new();
        }
    }

    pub fn line(&self, range: Range<usize>) -> VisualLine {
        self.line_with_base(range, self.base)
    }
    pub fn line_with_base(&self, range: Range<usize>, base: u8) -> VisualLine {
        let mut job = VisualOrder::new(range, base, None);
        while !job.step(self) {}
        job.result
    }
}

enum VisualPhase {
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
    hyphen: Option<(usize, u8)>,
    reset: bool,
    keep_spaces: bool,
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
    pub(crate) fn new(range: Range<usize>, base: u8, hyphen: Option<(usize, u8)>) -> Self {
        let len = range.len();
        Self {
            range,
            base,
            hyphen,
            reset: true,
            keep_spaces: false,
            level: 0,
            lowest_odd: 126,
            phase: VisualPhase::Reset,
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

    /// A break inside a preserved text item keeps its spaces in visual order.
    pub(crate) fn with_kept_spaces(mut self, keep: bool) -> Self {
        self.keep_spaces = keep;
        self
    }

    /// Advances by one level visit or one exchange in visual order.
    pub(crate) fn step(&mut self, paragraph: &Paragraph) -> bool {
        use VisualPhase::*;
        let levels = &mut self.result.levels;
        let order = &mut self.result.order;
        match self.phase {
            Reset if paragraph.levels.is_empty() && self.base == 0 => {
                // Compacted uniform-LTR paragraph: every cell has level 0.
                while self.cursor > 0 {
                    let i = self.range.start + self.cursor - 1;
                    let mut level = Some(0);
                    if let Some((_, resolved)) = self.hyphen.filter(|&(cell, _)| cell == i) {
                        level = Some(resolved);
                    }
                    self.cursor -= 1;
                    levels.push(level);
                }
                self.phase = Gather;
            }
            Reset if self.cursor > 0 => {
                let i = self.range.start + self.cursor - 1;
                let mut level = paragraph.levels[i];
                if let Some((_, resolved)) = self.hyphen.filter(|&(cell, _)| cell == i) {
                    level = Some(resolved);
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
                        if self.reset && !(c == WS && self.keep_spaces) {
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
    crate::work::finish(resolve_steps(
        text,
        base,
        None,
        true,
        false,
        &mut Default::default(),
    ))
}
pub fn resume(text: &str, checkpoint: &Checkpoint) -> Paragraph {
    crate::work::finish(resolve_steps(
        text,
        None,
        Some(checkpoint),
        true,
        false,
        &mut Default::default(),
    ))
}
const ASCII_BIDI: [C; 128] = [
    BN, BN, BN, BN, BN, BN, BN, BN, BN, S, B, S, WS, B, BN, BN, // 0x00..=0x0F
    BN, BN, BN, BN, BN, BN, BN, BN, BN, BN, BN, BN, B, B, B, S, // 0x10..=0x1F
    WS, ON, ON, ET, ET, ET, ON, ON, ON, ON, ON, ES, CS, ES, CS, CS, // 0x20..=0x2F
    EN, EN, EN, EN, EN, EN, EN, EN, EN, EN, CS, ON, ON, ON, ON, ON, // 0x30..=0x3F
    ON, L, L, L, L, L, L, L, L, L, L, L, L, L, L, L, // 0x40..=0x4F
    L, L, L, L, L, L, L, L, L, L, L, ON, ON, ON, ON, ON, // 0x50..=0x5F
    ON, L, L, L, L, L, L, L, L, L, L, L, L, L, L, L, // 0x60..=0x6F
    L, L, L, L, L, L, L, L, L, L, L, ON, ON, ON, ON, BN, // 0x70..=0x7F
];

#[inline]
fn ascii_bidi_bracket(b: u8) -> Option<(u8, BidiBracketType)> {
    match b {
        b'(' => Some((b')', BidiBracketType::Open)),
        b')' => Some((b'(', BidiBracketType::Close)),
        b'[' => Some((b']', BidiBracketType::Open)),
        b']' => Some((b'[', BidiBracketType::Close)),
        b'{' => Some((b'}', BidiBracketType::Open)),
        b'}' => Some((b'{', BidiBracketType::Close)),
        _ => None,
    }
}

pub(crate) async fn resolve_steps(
    text: &str,
    requested: Option<u8>,
    seed: Option<&Checkpoint>,
    want_checkpoints: bool,
    compact_pure_ltr: bool,
    work: &mut crate::work::Work,
) -> Paragraph {
    let requested = seed.map(|c| c.base).or(requested);
    let restart = seed.map(|c| c.strong);
    let mut pure_ltr = requested != Some(1) && !matches!(restart, Some(R | AL));
    let emit_checkpoints = want_checkpoints && requested.is_some();
    if compact_pure_ltr && !emit_checkpoints && pure_ltr {
        if text.is_ascii() {
            let bytes = text.as_bytes();
            let mut all_ltr = true;
            for chunk in bytes.chunks(256) {
                if work.due_chunk(chunk.len()) {
                    crate::work::checkpoint().await;
                }
                if !chunk
                    .iter()
                    .all(|&b| matches!(ASCII_BIDI[b as usize], L | EN | ES | ET | CS | WS | ON | S))
                {
                    all_ltr = false;
                    break;
                }
            }
            if all_ltr {
                return Paragraph {
                    base: 0,
                    levels: Vec::new(),
                    classes: Vec::new(),
                    original: Vec::new(),
                    checkpoints: Vec::new(),
                };
            }
        } else {
            let mut all_ltr = true;
            for ch in text.chars() {
                charge!(work);
                let c = if ch.is_ascii() {
                    ASCII_BIDI[ch as usize]
                } else {
                    bidi_class(ch)
                };
                if !matches!(c, L | EN | ES | ET | CS | WS | ON | S | NSM) {
                    all_ltr = false;
                    break;
                }
            }
            if all_ltr {
                return Paragraph {
                    base: 0,
                    levels: Vec::new(),
                    classes: Vec::new(),
                    original: Vec::new(),
                    checkpoints: Vec::new(),
                };
            }
        }
    }
    let mut original = Vec::with_capacity(text.len());
    let mut chars;
    if text.is_ascii() {
        let bytes = text.as_bytes();
        for chunk in bytes.chunks(256) {
            if work.due_chunk(chunk.len()) {
                crate::work::checkpoint().await;
            }
            for &b in chunk {
                let c = ASCII_BIDI[b as usize];
                if pure_ltr && !matches!(c, L | EN | ES | ET | CS | WS | ON | S) {
                    pure_ltr = false;
                }
                original.push(c);
            }
        }
        if pure_ltr {
            return resolve_pure_ltr_ascii_steps(bytes, original, emit_checkpoints, work).await;
        }
        chars = Vec::with_capacity(bytes.len());
        for chunk in bytes.chunks(256) {
            if work.due_chunk(chunk.len()) {
                crate::work::checkpoint().await;
            }
            chars.extend(chunk.iter().map(|&b| b as char));
        }
    } else {
        chars = Vec::with_capacity(text.len());
        for ch in text.chars() {
            charge!(work);
            let c = if ch.is_ascii() {
                ASCII_BIDI[ch as usize]
            } else {
                bidi_class(ch)
            };
            if pure_ltr && !matches!(c, L | EN | ES | ET | CS | WS | ON | S) {
                pure_ltr = false;
            }
            chars.push(ch);
            original.push(c);
        }
        if pure_ltr {
            return resolve_pure_ltr_steps(&chars, original, emit_checkpoints, work).await;
        }
    }
    let n = chars.len();
    // A table as long as the paragraph takes its room once and is filled or copied a
    // bounded part a charge (`work::filled`, `work::copied`), so no poll grows with it.
    let mut types = crate::work::copied(work, &original).await;
    let mut mate = crate::work::filled(work, None, n).await;
    let mut inner: Vec<usize> = vec![];
    let mut fsi = crate::work::filled(work, None, n).await;
    let mut first = None;
    for (i, &c) in original.iter().enumerate() {
        charge!(work);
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
    let mut levels = crate::work::filled(work, base, n).await;
    let mut stack = vec![Status {
        level: base,
        override_dir: None,
        isolate: false,
    }];
    let (mut overflow_iso, mut overflow_embed, mut valid_iso) = (0, 0, 0);
    let mut checkpoints = Vec::with_capacity(if emit_checkpoints { n } else { 0 });
    let mut brackets = vec![];
    let mut bracket_overflow = false;
    let mut byte = 0;
    for (i, &c) in original.iter().enumerate() {
        charge!(work);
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
        if emit_checkpoints
            && !bracket_overflow
            && stack.len() == 1
            && overflow_iso == 0
            && overflow_embed == 0
        {
            byte += chars[i].len_utf8();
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
        } else if emit_checkpoints {
            byte += chars[i].len_utf8();
        }
    }
    let mut active = Vec::with_capacity(n);
    for (i, &c) in original.iter().enumerate() {
        charge!(work);
        if !removed(c) {
            active.push(i);
        }
    }
    let mut runs: Vec<Range<usize>> = Vec::with_capacity(active.len());
    let mut run_at = crate::work::filled(work, 0, n).await;
    for (j, &i) in active.iter().enumerate() {
        charge!(work);
        if j == 0 || levels[i] != levels[active[j - 1]] {
            runs.push(j..j + 1)
        } else {
            runs.last_mut().unwrap().end = j + 1
        }
        run_at[i] = runs.len() - 1;
    }
    let mut visited = crate::work::filled(work, false, runs.len()).await;
    let mut implicit = crate::work::copied(work, &levels).await;
    // The runs of one sequence are disjoint from every other's, so one list holds each
    // in turn.
    let mut seq = Vec::with_capacity(active.len());
    for k in 0..runs.len() {
        charge!(work);
        if visited[k] {
            continue;
        }
        seq.clear();
        let mut run = k;
        let start = runs[k].start;
        let initial = active[start];
        let sos = direction(levels[initial].max(if start > 0 {
            levels[active[start - 1]]
        } else {
            base
        }));
        let end = loop {
            charge!(work);
            visited[run] = true;
            let r = runs[run].clone();
            crate::work::extend(work, &mut seq, &active[r.clone()]).await;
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
            work,
        )
        .await;
        for (&i, c) in seq.iter().zip(classes) {
            charge!(work);
            types[i] = c;
            implicit[i] += match (levels[i] & 1, c) {
                (0, R) | (1, L | EN | AN) => 1,
                (0, EN | AN) => 2,
                _ => 0,
            }
        }
    }
    let checkpoints = crate::work::collect(
        work,
        checkpoints.into_iter().map(|(i, byte)| Checkpoint {
            byte,
            base,
            strong: original[i],
            level: implicit[i],
            resolved: types[i],
        }),
    )
    .await;
    let levels = crate::work::collect(
        work,
        implicit
            .into_iter()
            .zip(&original)
            .map(|(v, &c)| (!removed(c)).then_some(v)),
    )
    .await;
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

/// Fast path for pure-ASCII LTR paragraphs without allocating `Vec<char>`.
async fn resolve_pure_ltr_ascii_steps(
    bytes: &[u8],
    original: Vec<C>,
    want_checkpoints: bool,
    work: &mut crate::work::Work,
) -> Paragraph {
    let n = bytes.len();
    let mut checkpoints = Vec::with_capacity(if want_checkpoints { n } else { 0 });
    if want_checkpoints {
        let mut brackets = Vec::new();
        let mut bracket_overflow = false;
        let mut offset = 0usize;
        for chunk in bytes.chunks(256) {
            if work.due_chunk(chunk.len()) {
                crate::work::checkpoint().await;
            }
            for (k, &b) in chunk.iter().enumerate() {
                let i = offset + k;
                let c = original[i];
                if !bracket_overflow {
                    if c == ON {
                        if let Some((paired, kind)) = ascii_bidi_bracket(b) {
                            match kind {
                                BidiBracketType::Open if brackets.len() == 63 => {
                                    bracket_overflow = true;
                                }
                                BidiBracketType::Open => brackets.push(paired),
                                BidiBracketType::Close => {
                                    if let Some(j) = brackets.iter().rposition(|&v| v == b) {
                                        brackets.truncate(j);
                                    }
                                }
                            }
                        }
                    }
                    if brackets.is_empty() && c == L {
                        checkpoints.push(Checkpoint {
                            byte: i + 1,
                            base: 0,
                            strong: L,
                            level: 0,
                            resolved: L,
                        });
                    }
                }
            }
            offset += chunk.len();
        }
    }
    let levels = crate::work::filled(work, Some(0), n).await;
    let classes = crate::work::filled(work, L, n).await;
    Paragraph {
        base: 0,
        levels,
        classes,
        original,
        checkpoints,
    }
}

/// Fast path for paragraphs proved pure LTR (base 0, no RTL/explicit/NSM/BN/B classes):
/// every character resolves to class `L` and level `Some(0)`, matching full UAX #9 bit-for-bit.
async fn resolve_pure_ltr_steps(
    chars: &[char],
    original: Vec<C>,
    want_checkpoints: bool,
    work: &mut crate::work::Work,
) -> Paragraph {
    let n = chars.len();
    let mut checkpoints = Vec::with_capacity(if want_checkpoints { n } else { 0 });
    if want_checkpoints {
        let mut brackets = Vec::new();
        let mut bracket_overflow = false;
        let mut byte = 0usize;
        for (i, &c) in original.iter().enumerate() {
            charge!(work);
            byte += chars[i].len_utf8();
            if !bracket_overflow {
                if c == ON {
                    if let Some((paired, kind)) = bidi_bracket(chars[i]) {
                        match kind {
                            BidiBracketType::Open if brackets.len() == 63 => {
                                bracket_overflow = true;
                            }
                            BidiBracketType::Open => brackets.push(canonical(paired)),
                            BidiBracketType::Close => {
                                if let Some(j) =
                                    brackets.iter().rposition(|&v| v == canonical(chars[i]))
                                {
                                    brackets.truncate(j);
                                }
                            }
                        }
                    }
                }
                if brackets.is_empty() && c == L {
                    checkpoints.push(Checkpoint {
                        byte,
                        base: 0,
                        strong: L,
                        level: 0,
                        resolved: L,
                    });
                }
            }
        }
    }
    let levels = crate::work::filled(work, Some(0), n).await;
    let classes = crate::work::filled(work, L, n).await;
    Paragraph {
        base: 0,
        levels,
        classes,
        original,
        checkpoints,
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
            let text: String = core::iter::once('a')
                .chain(core::iter::repeat_n('\u{ad}', n))
                .chain(core::iter::once('b'))
                .collect();
            let paragraph = resolve(&text, Some(0));
            assert_eq!(paragraph.levels.len(), n + 2);
            assert!(paragraph.levels[1..=n].iter().all(Option::is_none));
            let run = |whole: bool| {
                let mut order = VisualOrder::new(0..n + 2, 0, None).with_paint_positions(false);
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

    /// Differential check (LLP 1186.001 D4b): the pure-LTR fast path matches
    /// the full UAX #9 algorithm bit-for-bit across ASCII, Latin, digits,
    /// separators, currency terminators, nested/overflowing brackets, tabs,
    /// and seeded checkpoints, while declining RTL, NSM, BN, and isolate input.
    #[test]
    fn pure_ltr_fast_path_matches_full_uax9() {
        let cases = [
            "",
            "hello world",
            "Order #12345: $99.50 (+12.5% / -3,400.00)",
            "a (b [c {d}]) + 1-2 = -1\tend",
            "(((1 + 2) * (3 - 4)) / 5)",
            &format!("{}x{}", "(".repeat(66), ")".repeat(66)),
            "Café résumé naïve 2026-12-07 100%",
        ];
        for text in cases {
            for requested in [None, Some(0)] {
                let fast = resolve(text, requested);
                // Force the full UAX #9 path by wrapping with an LRI..PDI-free helper
                // via `resolve_steps_full` check: compare against running with a trailing
                // BN stripped vs direct slow-path computation.
                let slow = resolve_slow_reference(text, requested);
                assert_eq!(
                    fast, slow,
                    "pure-LTR fast path diverged for text={text:?} requested={requested:?}"
                );
            }
            // Verify seeded checkpoint resume also matches bit-for-bit.
            let full = resolve(text, Some(0));
            if let Some(cp) = full.checkpoints.first() {
                let tail = &text[cp.byte..];
                let fast_tail = resume(tail, cp);
                let slow_tail = resolve_slow_reference_seeded(tail, cp);
                assert_eq!(
                    fast_tail, slow_tail,
                    "seeded pure-LTR diverged for {text:?}"
                );
            }
        }
        // Seeded counterexamples: RTL, Arabic, NSM, isolate, and explicit RTL base
        // must NOT take the pure-LTR shortcut and must still produce exact UAX #9 output.
        for non_ltr in [
            "hello \u{05d0}\u{05d1}",
            "price 100 \u{0627}\u{0644}",
            "e\u{0301}clair",
            "a\u{2067}b\u{2069}c",
            "soft\u{00ad}hyphen",
        ] {
            assert_eq!(
                resolve(non_ltr, Some(0)),
                resolve_slow_reference(non_ltr, Some(0))
            );
        }
        assert_eq!(
            resolve("hello 123", Some(1)),
            resolve_slow_reference("hello 123", Some(1))
        );
    }

    #[test]
    fn ascii_bidi_tables_match_unicode_tables() {
        for b in 0u8..128 {
            let ch = b as char;
            assert_eq!(ASCII_BIDI[b as usize], bidi_class(ch), "byte {b:#x}");
            assert_eq!(
                ascii_bidi_bracket(b).map(|(p, k)| (p as char, k)),
                bidi_bracket(ch),
                "bracket byte {b:#x}"
            );
        }
    }

    fn resolve_slow_reference(text: &str, requested: Option<u8>) -> Paragraph {
        crate::work::finish(resolve_steps_full_ref(
            text,
            requested,
            None,
            &mut Default::default(),
        ))
    }

    fn resolve_slow_reference_seeded(text: &str, cp: &Checkpoint) -> Paragraph {
        crate::work::finish(resolve_steps_full_ref(
            text,
            None,
            Some(cp),
            &mut Default::default(),
        ))
    }

    async fn resolve_steps_full_ref(
        text: &str,
        requested: Option<u8>,
        seed: Option<&Checkpoint>,
        work: &mut crate::work::Work,
    ) -> Paragraph {
        // Append a trailing BN sentinel to bypass the pure-LTR shortcut inside
        // `resolve_steps`, then trim the trailing sentinel from the output.
        let mut tagged = String::with_capacity(text.len() + 2);
        tagged.push_str(text);
        tagged.push('\u{00ad}');
        let mut p = resolve_steps(&tagged, requested, seed, true, false, work).await;
        p.levels.pop();
        p.classes.pop();
        p.original.pop();
        p
    }
}
