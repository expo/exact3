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
            result: VisualLine {
                levels: Vec::with_capacity(len),
                order: Vec::with_capacity(len),
            },
        }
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
                self.cursor -= 1;
                let i = self.range.start + self.cursor;
                let mut level = paragraph.levels[i];
                if i + 1 == self.range.end {
                    level = self.hyphen.or(level);
                }
                if level.is_some() {
                    let c = paragraph.original[i];
                    if matches!(c, B | S) {
                        self.reset = true;
                        level = Some(self.base);
                    } else if matches!(c, WS | FSI | RLI | LRI | PDI) {
                        if self.reset {
                            level = Some(self.base);
                        }
                    } else {
                        self.reset = false;
                    }
                }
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
