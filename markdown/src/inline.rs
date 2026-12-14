//! The inline pass: emphasis, code, links, images, footnote references.
//!
//! One scan over a block's content produces marks (what to draw), the marker
//! ranges to hide, and the constructs an editing command toggles.

use std::borrow::Cow;

use crate::block::B;
use crate::{BOLD, CODE, IMAGE, ITALIC, LINK, STRIKE};

const NO_CODE: usize = usize::MAX - 1;
// Beyond this depth a link label stays literal; source text is never discarded.
const MAX_LABEL_DEPTH: usize = 32;
// CommonMark 0.31.2 §6.3 asks for at least three levels.
const MAX_DESTINATION_DEPTH: usize = 32;
// RFC 3986 userinfo punctuation minus emphasis/strikethrough delimiters (`*`, `_`, `~`).
const USER: &[u8] = b"-.:%!$&'()+,;=";
// CommonMark 0.31.2 §6.5 email autolink local-part punctuation.
const EMAIL_LOCAL: &[u8] = b".!#$%&'*+/=?^_`{|}~-";

pub(crate) struct Mark {
    pub range: B,
    pub flags: u8,
    pub href: Option<String>,
}

/// A marked-up stretch: `outer` includes its markers, `inner` does not.
pub(crate) struct Construct {
    pub kind: u8,
    pub outer: B,
    pub inner: B,
    pub href: Option<String>,
}

#[derive(Default)]
pub(crate) struct Out {
    pub marks: Vec<Mark>,
    /// (marker, the construct that reveals it)
    pub hidden: Vec<(B, B)>,
    /// (range, footnote label, the construct that reveals it)
    pub footnotes: Vec<(B, String)>,
    pub constructs: Vec<Construct>,
}

#[derive(Clone, Copy)]
struct Delim {
    ch: char,
    start: usize,
    len: usize,
    total: usize,
    open: bool,
    close: bool,
}

#[derive(Default)]
struct AutolinkEnd {
    close: usize,
    last_at: Option<usize>,
}

fn strict_email(t: &str) -> bool {
    let Some((local, dom)) = t.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && local
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || EMAIL_LOCAL.contains(&b))
        && !dom.is_empty()
        && dom.split('.').all(|l| {
            let b = l.as_bytes();
            !b.is_empty()
                && b.len() <= 63
                && b[0].is_ascii_alphanumeric()
                && b[b.len() - 1].is_ascii_alphanumeric()
                && b.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'-')
        })
}

/// CommonMark 0.31.2 §6.5 strict URI or email autolink closing `>`.
/// Stops at `<`, so calling this at distinct `<` indices is O(n) total with no cursor state.
fn strict_autolink(src: &str, cs: &[(usize, char)], i: usize) -> Option<usize> {
    debug_assert_eq!(cs[i].1, '<');
    let mut end = i + 1;
    while end < cs.len() {
        let c = cs[end].1;
        if matches!(c, '>' | '<' | ' ') || c.is_ascii_control() {
            break;
        }
        end += 1;
    }
    if end == cs.len() || end == i + 1 || cs[end].1 != '>' {
        return None;
    }
    let t = &src[cs[i + 1].0..cs[end].0];
    let b = t.as_bytes();
    let uri = b[0].is_ascii_alphabetic()
        && b.iter()
            .position(|c| !c.is_ascii_alphanumeric() && !b"+.-".contains(c))
            .is_some_and(|colon| b[colon] == b':' && (2..=32).contains(&colon));
    (uri || strict_email(t)).then_some(end)
}

impl AutolinkEnd {
    /// Exact's permissive angle autolink closing `>` and whether it has a scheme.
    fn find(&mut self, src: &str, cs: &[(usize, char)], i: usize) -> Option<(usize, bool)> {
        debug_assert_eq!(cs[i].1, '<');
        if self.close <= i {
            (self.close, self.last_at) = (i + 1, None);
            while self.close < cs.len() {
                match cs[self.close].1 {
                    c if c == '>' || c.is_whitespace() => break,
                    '@' => self.last_at = Some(self.close),
                    _ => {}
                }
                self.close += 1;
            }
        }
        let close = self.close;
        let t = (close < cs.len() && close > i + 1 && cs[close].1 == '>')
            .then(|| &src[cs[i + 1].0..cs[close].0])?;
        // Stop at the first invalid scheme byte so later '<' do not rescan.
        let scheme = t
            .bytes()
            .position(|c| !c.is_ascii_alphanumeric() && !b"+.-".contains(&c))
            .is_some_and(|c| t.as_bytes()[c] == b':' && c >= 2 && c + 1 < t.len());
        let email =
            self.last_at.is_some_and(|at| at > i) && !t.starts_with('@') && !t.ends_with('@');
        (scheme || email).then_some((close, scheme))
    }
}

#[derive(Default)]
struct CmBrackets {
    /// Open CommonMark brackets: `(opener_index, is_image)`.
    stack: Vec<(usize, bool)>,
    /// Non-image brackets below this index were deactivated by a link or strict autolink.
    link_floor: usize,
}

#[derive(Default)]
struct UrlEnd {
    end: usize,
    floor: usize,
    is_fn: bool,
    next_ws: usize,
    cm: CmBrackets,
    code_end: usize,
    url_auto: AutolinkEnd,
    cm_links: Option<Vec<u64>>,
}

/// Monoid aggregating trim, whitespace, and line-break byte offsets across a `(...)` body.
#[derive(Clone, Copy)]
struct DestSpan {
    first_nw: usize,
    last_nw: usize,
    first_ws: usize,
    ws_after_nw: usize,
    nw_after_ws: usize,
    nw_after_ws_after_nw: usize,
    first_nl: usize,
    nl_after_nw: usize,
}

impl DestSpan {
    const EMPTY: Self = Self {
        first_nw: usize::MAX,
        last_nw: 0,
        first_ws: usize::MAX,
        ws_after_nw: usize::MAX,
        nw_after_ws: usize::MAX,
        nw_after_ws_after_nw: usize::MAX,
        first_nl: usize::MAX,
        nl_after_nw: usize::MAX,
    };

    fn push(&mut self, start: usize, end: usize, c: char) {
        if c.is_whitespace() {
            if self.first_ws == usize::MAX {
                self.first_ws = start;
            }
            if self.first_nw != usize::MAX && self.ws_after_nw == usize::MAX {
                self.ws_after_nw = start;
            }
            if matches!(c, '\n' | '\r') {
                if self.first_nl == usize::MAX {
                    self.first_nl = start;
                }
                if self.first_nw != usize::MAX && self.nl_after_nw == usize::MAX {
                    self.nl_after_nw = start;
                }
            }
        } else {
            if self.first_nw == usize::MAX {
                self.first_nw = start;
            }
            self.last_nw = end;
            if self.first_ws != usize::MAX && self.nw_after_ws == usize::MAX {
                self.nw_after_ws = start;
            }
            if self.ws_after_nw != usize::MAX && self.nw_after_ws_after_nw == usize::MAX {
                self.nw_after_ws_after_nw = start;
            }
        }
    }

    fn extend(&mut self, b: Self) {
        if self.nw_after_ws_after_nw == usize::MAX {
            self.nw_after_ws_after_nw = if self.ws_after_nw != usize::MAX {
                b.first_nw
            } else if self.first_nw != usize::MAX {
                b.nw_after_ws
            } else {
                b.nw_after_ws_after_nw
            };
        }
        if self.ws_after_nw == usize::MAX {
            self.ws_after_nw = if self.first_nw != usize::MAX {
                b.first_ws
            } else {
                b.ws_after_nw
            };
        }
        if self.nw_after_ws == usize::MAX {
            self.nw_after_ws = if self.first_ws != usize::MAX {
                b.first_nw
            } else {
                b.nw_after_ws
            };
        }
        if self.nl_after_nw == usize::MAX {
            self.nl_after_nw = if self.first_nw != usize::MAX {
                b.first_nl
            } else {
                b.nl_after_nw
            };
        }
        if self.first_nw == usize::MAX {
            self.first_nw = b.first_nw;
        }
        if b.last_nw != 0 {
            self.last_nw = b.last_nw;
        }
        if self.first_ws == usize::MAX {
            self.first_ws = b.first_ws;
        }
        if self.first_nl == usize::MAX {
            self.first_nl = b.first_nl;
        }
    }
}

struct Scanner<'a> {
    source: &'a str,
    /// The content's characters at their byte positions, lines joined by `\n`.
    cs: Vec<(usize, char)>,
    end: usize,
    /// Closing brackets (`[`), code runs (`` ` ``), and destination entries (`(`) share
    /// slots at their opening character. `usize::MAX` is unvisited; `NO_CODE` records
    /// a failed code search.
    closes: Vec<usize>,
    destinations: Option<Vec<(usize, B)>>,
    url: UrlEnd,
    out: &'a mut Out,
}

/// Closing brackets and encountered code openers, skipping escapes and code spans.
fn match_brackets(cs: &[(usize, char)]) -> Vec<usize> {
    let mut closes = vec![usize::MAX; cs.len()];
    let mut stack: Vec<usize> = Vec::new();
    let mut i = 0;
    while i < cs.len() {
        match cs[i].1 {
            '\\' => i += 1,
            '`' => {
                let len = (i..cs.len()).take_while(|&j| cs[j].1 == '`').count();
                let close = if closes[i] != usize::MAX {
                    closes[i]
                } else {
                    let (close, other_runs) = find_code(cs, i + len, len, cs.len());
                    closes[i] = close;
                    if close == NO_CODE && other_runs {
                        index_code(cs, &mut closes);
                    }
                    close
                };
                if close < cs.len() {
                    i = close + len - 1;
                } else {
                    i += len - 1;
                }
            }
            '[' => stack.push(i),
            ']' => {
                if let Some(open) = stack.pop() {
                    closes[open] = i;
                }
            }
            _ => {}
        }
        i += 1;
    }
    closes
}

/// The first whole run of this length; backslashes inside code are literal.
fn find_code(cs: &[(usize, char)], mut i: usize, len: usize, hi: usize) -> (usize, bool) {
    let mut other_runs = false;
    while i < hi {
        if cs[i].1 == '`' {
            let run = (i..hi).take_while(|&j| cs[j].1 == '`').count();
            if run == len {
                return (i, false);
            }
            other_runs = true;
            i += run;
        } else {
            i += 1;
        }
    }
    (NO_CODE, other_runs)
}

/// Only a failed search with later runs pays for an index. Reuse the buffer, and drop
/// the temporary length map before styling. An escaped first tick leaves the
/// rest of its run as an opener, but only whole runs can close another run.
/// The map is a vector by run length: no longer than the text, and no hash.
fn index_code(cs: &[(usize, char)], closes: &mut [usize]) {
    let mut next: Vec<usize> = Vec::new();
    let at = |next: &[usize], len: usize| next.get(len).copied().unwrap_or(NO_CODE);
    let mut i = cs.len();
    while i > 0 {
        if cs[i - 1].1 != '`' {
            i -= 1;
            continue;
        }
        let end = i;
        while i > 0 && cs[i - 1].1 == '`' {
            i -= 1;
        }
        let len = end - i;
        closes[i] = at(&next, len);
        if len > 1 {
            closes[i + 1] = at(&next, len - 1);
        }
        if next.len() <= len {
            next.resize(len + 1, NO_CODE);
        }
        next[len] = i;
    }
}

/// Scans one block's content ranges as a single run of inline text.
pub(crate) fn scan(source: &str, content: &[B], out: &mut Out) {
    let mut cs = Vec::new();
    for (n, range) in content.iter().enumerate() {
        if n > 0 {
            cs.push((content[n - 1].end, '\n'));
        }
        cs.extend(
            source[range.clone()]
                .char_indices()
                .map(|(i, c)| (range.start + i, c)),
        );
    }
    let Some(end) = content.last().map(|r| r.end) else {
        return;
    };
    let hi = cs.len();
    let closes = match_brackets(&cs);
    Scanner {
        source,
        cs,
        end,
        closes,
        destinations: None,
        url: UrlEnd::default(),
        out,
    }
    .scan(0, hi, 0);
}

fn punctuation(c: char) -> bool {
    c.is_ascii_punctuation() || (!c.is_alphanumeric() && !c.is_whitespace() && !c.is_ascii())
}

pub(crate) fn angle_destination(
    cs: &[(usize, char)],
    start: usize,
    hi: usize,
) -> Option<(usize, B)> {
    // CommonMark 0.31.2 §6.3: parentheses and spaces inside <…> are literal.
    // Stopping at the next unescaped '<' also bounds failed scans across links.
    let mut end = start + 1;
    while end < hi {
        match cs[end].1 {
            '<' | '\n' | '\r' => return None,
            '>' => break,
            '\\' if end + 1 < hi && cs[end + 1].1.is_ascii_punctuation() => end += 1,
            _ => {}
        }
        end += 1;
    }
    if end == hi {
        return None;
    }
    let target = cs[start + 1].0..cs[end].0;
    Some((title_end(cs, end + 1, hi)?, target))
}

/// The link's `)`, and the destination outside `<…>` that white space ends.
/// `None` leaves the link to [`Scanner::dest_index`].
pub(crate) fn titled_destination(
    cs: &[(usize, char)],
    start: usize,
    hi: usize,
) -> Option<(usize, B)> {
    // Each unclosed link before a character is a level open there, so the
    // bound on depth also bounds how many links read that character.
    let mut depth = 0;
    let mut end = start;
    while end < hi && !cs[end].1.is_whitespace() {
        match cs[end].1 {
            '\\' if end + 1 < hi && cs[end + 1].1.is_ascii_punctuation() => end += 1,
            '(' if depth == MAX_DESTINATION_DEPTH => return None,
            '(' => depth += 1,
            ')' if depth == 0 => return None,
            ')' => depth -= 1,
            _ => {}
        }
        end += 1;
    }
    if end == start || end == hi || depth > 0 {
        return None;
    }
    Some((title_end(cs, end, hi)?, cs[start].0..cs[end].0))
}

/// The link's `)`, after white space and a title, if any, from its destination's
/// end. A failed title stops at the next opener of its kind, which bounds failed
/// scans across links.
fn title_end(cs: &[(usize, char)], end: usize, hi: usize) -> Option<usize> {
    let mut close = end;
    while close < hi && matches!(cs[close].1, ' ' | '\t' | '\n' | '\r') {
        close += 1;
    }
    if close < hi && close > end && cs[close].1 != ')' {
        let delimiter = match cs[close].1 {
            '\'' => '\'',
            '"' => '"',
            '(' => ')',
            _ => return None,
        };
        close += 1;
        while close < hi && cs[close].1 != delimiter {
            match cs[close].1 {
                '(' if delimiter == ')' => return None,
                '\\' if close + 1 < hi && cs[close + 1].1.is_ascii_punctuation() => {
                    close += 1;
                }
                _ => {}
            }
            close += 1;
        }
        if close == hi {
            return None;
        }
        close += 1;
        while close < hi && matches!(cs[close].1, ' ' | '\t' | '\n' | '\r') {
            close += 1;
        }
    }
    (close < hi && cs[close].1 == ')').then_some(close)
}

pub(crate) fn decode_destination(target: &str) -> Cow<'_, str> {
    if !target.contains('\\') {
        return Cow::Borrowed(target);
    }
    let mut decoded = String::with_capacity(target.len());
    let mut chars = target.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' && chars.peek().is_some_and(|c| c.is_ascii_punctuation()) {
            decoded.push(chars.next().unwrap());
        } else {
            decoded.push(c);
        }
    }
    Cow::Owned(decoded)
}

impl Scanner<'_> {
    fn pos(&self, i: usize) -> usize {
        self.cs.get(i).map_or(self.end, |c| c.0)
    }

    fn ch(&self, i: usize) -> char {
        self.cs[i].1
    }

    fn run(&self, i: usize, hi: usize) -> usize {
        let c = self.ch(i);
        (i..hi).take_while(|&j| self.ch(j) == c).count()
    }

    fn construct(&mut self, kind: u8, outer: B, inner: B, href: Option<String>) {
        // A closer that spans a line break (a link's title on the next line)
        // stays shown, its opener with it: hidden, its line break would draw
        // an empty line.
        if !self.source[inner.end..outer.end].contains(['\n', '\r']) {
            self.out
                .hidden
                .push((outer.start..inner.start, outer.clone()));
            self.out.hidden.push((inner.end..outer.end, outer.clone()));
        }
        self.out.marks.push(Mark {
            range: inner.clone(),
            flags: kind,
            href: href.clone(),
        });
        self.out.constructs.push(Construct {
            kind,
            outer,
            inner,
            href,
        });
    }

    fn scan(&mut self, lo: usize, hi: usize, depth: usize) {
        if depth >= MAX_LABEL_DEPTH {
            return;
        }
        let (mut delims, mut autolink_end) = (Vec::new(), AutolinkEnd::default());
        let mut i = lo;
        while i < hi {
            let c = self.ch(i);
            let prev = if i == lo { ' ' } else { self.ch(i - 1) };
            let next = match c {
                '\\' if i + 1 < hi && self.ch(i + 1).is_ascii_punctuation() => {
                    self.out
                        .hidden
                        .push((self.pos(i)..self.pos(i + 1), self.pos(i)..self.pos(i + 2)));
                    Some(i + 2)
                }
                '`' => self.code(i, hi),
                '<' => self.autolink(i, hi, &mut autolink_end),
                '!' if i + 1 < hi && self.ch(i + 1) == '[' => self.bracket(i + 1, hi, true, depth),
                '[' => self.bracket(i, hi, false, depth),
                // Past depth 0 is a link's label, where GFM links no bare URL.
                'h' if depth == 0 && (prev.is_whitespace() || prev == '(') => self.bare_url(i, hi),
                'h' if depth == 0
                    && self.url.cm.stack.is_empty()
                    && i >= self.url.code_end
                    && matches!(prev, '*' | '_' | '~') =>
                {
                    self.gfm_url_end(i, hi).map(|j| self.push_link(i, j))
                }
                '*' | '_' | '~' => {
                    let len = self.run(i, hi);
                    if c != '~' || len == 2 {
                        delims.push(self.delimiter(i, len, lo, hi));
                    }
                    Some(i + len)
                }
                _ => None,
            };
            if depth == 0 {
                let to = next.unwrap_or(i + 1);
                if i < self.url.code_end {
                    if to > self.url.code_end {
                        self.track_fallback(self.url.code_end, to);
                    }
                } else if matches!(c, '<' | '[' | ']')
                    || (c == '!' && i + 1 < hi && self.ch(i + 1) == '[')
                {
                    self.track_fallback(i, to);
                }
            }
            i = next.unwrap_or(i + 1);
        }
        self.emphasis(delims);
    }

    fn code_close(&mut self, i: usize, len: usize, hi: usize) -> Option<usize> {
        if self.closes[i] == usize::MAX {
            // URLs and link targets can skip an opener seen by the bracket
            // pass, leaving its closer to open code here instead. Search the
            // full block so an inner label's `hi` cannot poison `self.closes`.
            let (close, other_runs) = find_code(&self.cs, i + len, len, self.cs.len());
            self.closes[i] = close;
            if close == NO_CODE && other_runs {
                index_code(&self.cs, &mut self.closes);
            }
        }
        let j = self.closes[i];
        (j < hi && len <= hi - j).then_some(j)
    }

    fn code(&mut self, i: usize, hi: usize) -> Option<usize> {
        let len = self.run(i, hi);
        if let Some(j) = self.code_close(i, len, hi) {
            let (mut from, mut to) = (i + len, j);
            // CommonMark 0.31.2 §6.1 strips one space from each end when both
            // are spaces and the content is not all spaces; `construct` hides
            // them with the backticks. A line ending is not a space here.
            if self.ch(from) == ' '
                && self.ch(to - 1) == ' '
                && (from..to).any(|k| self.ch(k) != ' ')
            {
                from += 1;
                to -= 1;
            }
            let outer = self.pos(i)..self.pos(j + len);
            self.construct(CODE, outer, self.pos(from)..self.pos(to), None);
            return Some(j + len);
        }
        Some(i + len)
    }

    fn autolink(&mut self, i: usize, hi: usize, end: &mut AutolinkEnd) -> Option<usize> {
        let (c, scheme) = end.find(self.source, &self.cs[..hi], i)?;
        let (inner, outer) = (self.pos(i + 1)..self.pos(c), self.pos(i)..self.pos(c + 1));
        let t = &self.source[inner.clone()];
        let href = format!("{}{t}", if scheme { "" } else { "mailto:" });
        self.construct(LINK, outer, inner, Some(href));
        Some(c + 1)
    }

    fn bare_url(&mut self, i: usize, hi: usize) -> Option<usize> {
        let h = i + self.url_scheme(i, hi)?;
        let end = (h..hi)
            .find(|&k| self.ch(k).is_whitespace() || matches!(self.ch(k), '<' | '>'))
            .unwrap_or(hi);
        let j = self.trim(false, h, end, false);
        (j > h).then(|| {
            if i >= self.url.code_end
                && (!self.url.cm.stack.is_empty() || self.gfm_url_end(i, hi) != Some(j))
            {
                self.track_fallback(i, j);
            }
            self.push_link(i, j)
        })
    }

    fn push_link(&mut self, i: usize, j: usize) -> usize {
        debug_assert!(!matches!(self.ch(j - 1), '*' | '_' | '~'));
        let range = self.pos(i)..self.pos(j);
        self.out.marks.push(Mark {
            href: Some(self.source[range.clone()].to_string()),
            range,
            flags: LINK,
        });
        j
    }

    /// Exact's displayed link `)` and destination byte range from the `]` at `j`.
    fn exact_link_dest(&mut self, j: usize, hi: usize) -> Option<(usize, B)> {
        if j >= hi || j + 1 == hi || self.ch(j + 1) != '(' {
            return None;
        }
        debug_assert_eq!(self.ch(j), ']');
        let start = (j + 2..hi)
            .find(|&k| !matches!(self.ch(k), ' ' | '\t' | '\n' | '\r'))
            .unwrap_or(hi);
        if start < hi && self.ch(start) == '<' {
            return angle_destination(&self.cs, start, hi);
        }
        if let Some(hit) = titled_destination(&self.cs, start, hi) {
            return Some(hit);
        }
        self.dest_entry(j + 1).filter(|(k, _)| *k < hi)
    }

    /// CommonMark 0.31.2 §6.3 strict inline link destination + optional title closing `)`.
    fn strict_link_dest(&self, j: usize, hi: usize) -> Option<usize> {
        if j + 1 >= hi || self.ch(j + 1) != '(' {
            return None;
        }
        let mut start = j + 2;
        while start < hi && matches!(self.ch(start), ' ' | '\t' | '\n' | '\r') {
            start += 1;
        }
        if start == hi {
            return None;
        }
        if self.ch(start) == ')' {
            return Some(start);
        }
        if self.ch(start) == '<' {
            return angle_destination(&self.cs, start, hi).map(|(k, _)| k);
        }
        let (mut depth, mut end) = (0usize, start);
        while end < hi {
            let c = self.ch(end);
            if c == ' ' || c.is_ascii_control() {
                break;
            }
            match c {
                '\\' if end + 1 < hi && self.ch(end + 1).is_ascii_punctuation() => end += 1,
                '(' if depth == MAX_DESTINATION_DEPTH => return None,
                '(' => depth += 1,
                ')' if depth == 0 => return Some(end),
                ')' => depth -= 1,
                _ => {}
            }
            end += 1;
        }
        if end == start
            || end == hi
            || depth > 0
            || !matches!(self.ch(end), ' ' | '\t' | '\n' | '\r')
        {
            return None;
        }
        title_end(&self.cs, end, hi)
    }

    /// `[label](target)`, `![alt](src)` or `[^label]`, from the `[` at `i`.
    fn bracket(&mut self, i: usize, hi: usize, img: bool, depth: usize) -> Option<usize> {
        let j = *self.closes.get(i).filter(|&&j| j < hi)?;
        if !img && (j + 1 == hi || self.ch(j + 1) != '(') && j > i + 2 && self.ch(i + 1) == '^' {
            let label = &self.source[self.pos(i + 2)..self.pos(j)];
            if !label.contains(char::is_whitespace) {
                self.out
                    .footnotes
                    .push((self.pos(i)..self.pos(j + 1), label.into()));
                return Some(j + 1);
            }
        }
        let (k, target) = self.exact_link_dest(j, hi)?;
        let href = decode_destination(&self.source[target]).into_owned();
        let (start, kind) = if img { (i - 1, IMAGE) } else { (i, LINK) };
        if !img {
            self.scan(i + 1, j, depth + 1);
        }
        let outer = self.pos(start)..self.pos(k + 1);
        self.construct(kind, outer, self.pos(i + 1)..self.pos(j), Some(href));
        Some(k + 1)
    }

    fn dest_entry(&mut self, open: usize) -> Option<(usize, B)> {
        debug_assert_eq!(self.ch(open), '(');
        if self.destinations.is_none() {
            // Pair raw parentheses and aggregate trim, whitespace, and newline offsets
            // in one linear pass, caching only valid `](` entries in unused `(` slots of `closes`.
            let mut entries: Vec<(usize, B)> = Vec::new();
            let mut opens: Vec<(usize, DestSpan)> = Vec::new();
            let feed =
                |top: &mut DestSpan, cs: &[(usize, char)], src: &str, end: usize, at: usize| {
                    let (p, c) = cs[at];
                    let next = cs.get(at + 1).map_or(end, |x| x.0);
                    debug_assert!(next >= p && next <= end);
                    if next == p + c.len_utf8() {
                        top.push(p, next, c);
                    } else {
                        for (rel, ch) in src[p..next].char_indices() {
                            top.push(p + rel, p + rel + ch.len_utf8(), ch);
                        }
                    }
                };
            let mut at = 0;
            while at < self.cs.len() {
                match self.cs[at].1 {
                    '\\' => {
                        if let Some((_, top)) = opens.last_mut() {
                            feed(top, &self.cs, self.source, self.end, at);
                            if at + 1 < self.cs.len() {
                                feed(top, &self.cs, self.source, self.end, at + 1);
                            }
                        }
                        at += usize::from(at + 1 < self.cs.len());
                    }
                    '(' => opens.push((at, DestSpan::EMPTY)),
                    ')' => {
                        if let Some((op, inner)) = opens.pop() {
                            if op > 0 && self.cs[op - 1].1 == ']' {
                                let close_pos = self.pos(at);
                                let t_lo = inner.first_nw.min(close_pos);
                                let t_hi = inner.last_nw.max(t_lo);
                                let href_hi = inner.ws_after_nw.min(t_hi);
                                debug_assert!(href_hi == t_hi || inner.nw_after_ws_after_nw < t_hi);
                                let bad = href_hi < t_hi
                                    && inner.nl_after_nw < t_hi
                                    && !matches!(
                                        self.source.as_bytes()[inner.nw_after_ws_after_nw],
                                        b'"' | b'\'' | b'('
                                    );
                                if !bad {
                                    debug_assert_eq!(self.closes[op], usize::MAX);
                                    self.closes[op] = entries.len();
                                    entries.push((at, t_lo..href_hi));
                                }
                            }
                            if let Some((_, parent)) = opens.last_mut() {
                                let (p_op, p_cl) = (self.pos(op), self.pos(at));
                                debug_assert_eq!(self.pos(op + 1), p_op + 1);
                                debug_assert_eq!(self.pos(at + 1), p_cl + 1);
                                parent.push(p_op, p_op + 1, '(');
                                parent.extend(inner);
                                parent.push(p_cl, p_cl + 1, ')');
                            }
                        }
                    }
                    _ => {
                        if let Some((_, top)) = opens.last_mut() {
                            feed(top, &self.cs, self.source, self.end, at);
                        }
                    }
                }
                at += 1;
            }
            self.destinations = Some(entries);
        }
        self.destinations
            .as_ref()
            .unwrap()
            .get(self.closes[open])
            .cloned()
    }

    fn delimiter(&self, i: usize, len: usize, lo: usize, hi: usize) -> Delim {
        let c = self.ch(i);
        let before = if i > lo { self.ch(i - 1) } else { ' ' };
        let after = if i + len < hi { self.ch(i + len) } else { ' ' };
        let left = !after.is_whitespace()
            && (!punctuation(after) || before.is_whitespace() || punctuation(before));
        let right = !before.is_whitespace()
            && (!punctuation(before) || after.is_whitespace() || punctuation(after));
        let (open, close) = if c == '_' {
            (
                left && (!right || punctuation(before)),
                right && (!left || punctuation(after)),
            )
        } else {
            (left, right)
        };
        Delim {
            ch: c,
            start: i,
            len,
            total: len,
            open,
            close,
        }
    }

    /// CommonMark's delimiter algorithm: each closer takes its nearest opener.
    /// CommonMark's `openers_bottom`: once a closer of this shape finds no
    /// opener, no later closer of the same shape searches below it.
    fn emphasis(&mut self, mut d: Vec<Delim>) {
        let mut active = 0;
        let shape = |c: &Delim| {
            (match c.ch {
                '*' => 0,
                '_' => 1,
                _ => 2,
            }) * 6
                + usize::from(c.open) * 3
                + c.total % 3
        };
        let mut bottoms = [0usize; 18];
        // Processed delimiters occupy a compact prefix. The unread tail stays
        // in place; a match retires intervening entries by shortening the prefix.
        for read in 0..d.len() {
            d[active] = d[read];
            loop {
                let ci = active;
                if !d[ci].close || d[ci].len == 0 {
                    break;
                }
                let bottom = bottoms[shape(&d[ci])];
                let found = (bottom..ci).rev().find(|&oi| {
                    let (o, c) = (&d[oi], &d[ci]);
                    let thirds = (o.open && o.close || c.open && c.close)
                        && (o.total + c.total) % 3 == 0
                        && !(o.total % 3 == 0 && c.total % 3 == 0);
                    o.ch == c.ch && o.open && o.len > 0 && !thirds
                });
                let Some(oi) = found else {
                    bottoms[shape(&d[ci])] = ci;
                    break;
                };
                let take = if d[oi].len >= 2 && d[ci].len >= 2 {
                    2
                } else {
                    1
                };
                let kind = match (d[ci].ch, take) {
                    ('~', _) => STRIKE,
                    (_, 2) => BOLD,
                    _ => ITALIC,
                };
                let open_end = d[oi].start + d[oi].len;
                let close_start = d[ci].start;
                let outer = self.pos(open_end - take)..self.pos(close_start + take);
                self.construct(kind, outer, self.pos(open_end)..self.pos(close_start), None);
                d[oi].len -= take;
                d[ci].start += take;
                d[ci].len -= take;
                active = oi + usize::from(d[oi].len != 0);
                d[active] = d[ci];
                for b in &mut bottoms {
                    *b = (*b).min(active);
                }
            }
            active += 1;
        }
    }

    /// Trims trailing URL punctuation (`gfm` also strips `&[A-Za-z0-9]+;` entities).
    fn trim(&self, gfm: bool, lo: usize, mut end: usize, all: bool) -> usize {
        let d = |c: &(usize, char)| isize::from(c.1 == ')') - isize::from(c.1 == '(');
        let mut parens = usize::MAX;
        if !all {
            parens = self.cs[lo..end].iter().map(d).sum::<isize>().max(0) as usize;
        }
        while end > lo {
            match self.ch(end - 1) {
                ';' if gfm => {
                    let s = end - 1;
                    end = match (lo..s).rev().find(|&k| !self.ch(k).is_ascii_alphanumeric()) {
                        Some(k) if k + 1 < s && self.ch(k) == '&' => k,
                        _ => s,
                    };
                }
                '?' | '!' | '.' | ',' | ':' | ';' | '*' | '_' | '~' | '\'' | '"' => end -= 1,
                ')' if parens > 0 => (parens, end) = (parens - 1, end - 1),
                _ => break,
            }
        }
        end
    }

    fn url_scheme(&self, i: usize, hi: usize) -> Option<usize> {
        let t = &self.source[self.pos(i)..self.pos(hi)];
        t.starts_with("https://")
            .then_some(8)
            .or_else(|| t.starts_with("http://").then_some(7))
    }

    /// Validates a GFM §6.5 authority (`[userinfo@]host[:digits]`, `allow_short = true`).
    fn valid_auth(&self, start: usize, hi: usize, floor: usize) -> bool {
        debug_assert!(start <= hi && floor <= hi);
        let cs = &self.cs;
        let alnum = |k: usize| cs[k].1.is_ascii_alphanumeric();
        if start == hi || !alnum(start) {
            return false;
        }
        let u = (start..hi)
            .find(|&k| {
                let c = cs[k].1;
                !(c.is_ascii_alphanumeric()
                    || (c.is_ascii() && USER.contains(&(c as u8)))
                    || (c == '_' && k > start && k + 1 < hi && alnum(k - 1) && alnum(k + 1)))
            })
            .unwrap_or(hi);
        let mut host = start;
        if u < hi && cs[u].1 == '@' {
            host = u + 1;
        }
        let host_port = |h: usize, mark: bool| -> Option<usize> {
            let mut d = (h..hi)
                .find(|&k| !cs[k].1.is_ascii_alphanumeric() && !matches!(cs[k].1, '-' | '_' | '.'))
                .unwrap_or(hi);
            while d > h && d > floor && cs[d - 1].1 == '.' {
                d -= 1;
            }
            let (mut len, mut prev_u, mut curr_u) = (0usize, false, false);
            for &(_, c) in &cs[h..d] {
                match c {
                    '.' if len > 0 => (prev_u, curr_u, len) = (curr_u, false, 0),
                    '.' => return None,
                    c if len == 0 && !c.is_ascii_alphanumeric() => return None,
                    c => (curr_u, len) = (curr_u || c == '_', len + 1),
                }
            }
            if len == 0 || prev_u || curr_u {
                return None;
            }
            let term = |k: usize| {
                let m = (k..hi).find(|&m| cs[m].1 != '\\').unwrap_or(hi);
                (m >= floor
                    || matches!(cs[m].1, '/' | '?' | '#')
                    || (mark && matches!(cs[m].1, '*' | '~')))
                .then_some(m)
            };
            if let Some(m) = term(d) {
                return Some(m);
            }
            let p = (d < hi && cs[d].1 == ':').then(|| {
                (d + 1..hi)
                    .find(|&k| !cs[k].1.is_ascii_digit())
                    .unwrap_or(hi)
            })?;
            (p > d + 1).then(|| term(p))?
        };
        let Some(m) = host_port(host, host == start) else {
            return false;
        };
        if m >= floor || !matches!(cs[m].1, '*' | '~') {
            return true;
        }
        let ae = (m..floor)
            .find(|&k| matches!(cs[k].1, '/' | '?' | '#'))
            .unwrap_or(floor);
        (m..ae)
            .find(|&k| cs[k].1 == '@')
            .is_none_or(|at| host == start && host_port(at + 1, false).is_some())
    }

    /// `Some(true)` for a footnote reference, `Some(false)` for a link or image.
    fn is_bracket(&mut self, i: usize, hi: usize, img: bool, ws: &mut usize) -> Option<bool> {
        let j = *self.closes.get(i).filter(|&&j| j < hi)?;
        if !img && (j + 1 == hi || self.ch(j + 1) != '(') && j > i + 2 && self.ch(i + 1) == '^' {
            if *ws <= i {
                *ws = (i..hi).find(|&m| self.ch(m).is_whitespace()).unwrap_or(hi);
            }
            return (*ws >= j).then_some(true);
        }
        self.exact_link_dest(j, hi).map(|_| false)
    }

    /// Advances `k` by one CommonMark 0.31.2 §6.5 structural token, returning the opener index
    /// when a strict link or image closes.
    fn step_cm(&mut self, k: usize, st: &mut CmBrackets) -> (usize, Option<usize>) {
        let hi = self.cs.len();
        match self.ch(k) {
            '\\' if k + 1 < hi && self.ch(k + 1).is_ascii_punctuation() => (k + 2, None),
            '`' => {
                let len = self.run(k, hi);
                (self.code_close(k, len, hi).unwrap_or(k) + len, None)
            }
            '<' => match strict_autolink(self.source, &self.cs, k) {
                Some(c) => {
                    st.link_floor = st.stack.len();
                    (c + 1, None)
                }
                None => (k + 1, None),
            },
            '!' if k + 1 < hi && self.ch(k + 1) == '[' => {
                st.stack.push((k, true));
                (k + 2, None)
            }
            '[' => {
                st.stack.push((k, false));
                (k + 1, None)
            }
            ']' => {
                if let Some((op, is_img)) = st.stack.pop() {
                    let active = is_img || st.stack.len() >= st.link_floor;
                    st.link_floor = st.link_floor.min(st.stack.len());
                    if active {
                        if let Some(d) = self.strict_link_dest(k, hi) {
                            if !is_img {
                                st.link_floor = st.stack.len();
                            }
                            return (d + 1, Some(op));
                        }
                    }
                }
                (k + 1, None)
            }
            _ => (k + 1, None),
        }
    }

    /// CommonMark 0.31.2 §6.5: whether `open` (`[` or `![`) starts a strict link or image,
    /// computed once lazily with destinations, angle autolinks, code spans, and escapes skipped.
    fn cm_link(&mut self, open: usize) -> bool {
        if self.url.cm_links.is_none() {
            let hi = self.cs.len();
            let mut bits = vec![0u64; hi.div_ceil(64)];
            let (mut st, mut k) = (CmBrackets::default(), 0);
            while k < hi {
                let (next, matched) = self.step_cm(k, &mut st);
                if let Some(op) = matched {
                    bits[op >> 6] |= 1u64 << (op & 63);
                }
                k = next;
            }
            debug_assert!(st.link_floor <= st.stack.len());
            self.url.cm_links = Some(bits);
        }
        (self.url.cm_links.as_ref().unwrap()[open >> 6] >> (open & 63)) & 1 != 0
    }

    /// Walks `lo..end` in the CommonMark/GFM fallback stream, updating bracket stack and `code_end`.
    fn track_fallback(&mut self, lo: usize, end: usize) {
        let (hi, mut k) = (self.cs.len(), lo.max(self.url.code_end));
        while k < end {
            let prev = if k == 0 { ' ' } else { self.ch(k - 1) };
            if self.ch(k) == 'h'
                && self.url.cm.stack.is_empty()
                && (prev.is_whitespace() || matches!(prev, '(' | '*' | '_' | '~'))
            {
                k = self.gfm_url_end(k, hi).unwrap_or(k + 1);
            } else {
                let mut cm = std::mem::take(&mut self.url.cm);
                let (next, _) = self.step_cm(k, &mut cm);
                self.url.cm = cm;
                k = next;
            }
        }
        debug_assert!(self.url.cm.link_floor <= self.url.cm.stack.len());
        self.url.code_end = self.url.code_end.max(k);
    }

    /// End of a GFM §6.5 bare `http(s)` URL at `i`, advancing `self.url` monotonically.
    fn gfm_url_end(&mut self, i: usize, hi: usize) -> Option<usize> {
        debug_assert_eq!(hi, self.cs.len());
        let h = i + self.url_scheme(i, hi)?;
        if self.url.end <= i {
            let (mut k, mut is_fn, mut ws) = (h, false, self.url.next_ws);
            while k < hi {
                match self.ch(k) {
                    c if c.is_whitespace() || matches!(c, '<' | '>') => break,
                    '\\' if k + 1 < hi && matches!(self.ch(k + 1), '\\' | '!' | '`' | '<') => {
                        let (nc, n) = (self.ch(k + 1), k + 2);
                        if match (nc, (n < hi).then(|| self.ch(n))) {
                            ('<', _) => {
                                self.url
                                    .url_auto
                                    .find(self.source, &self.cs[..hi], k + 1)
                                    .is_some()
                                    || strict_autolink(self.source, &self.cs[..hi], k + 1).is_some()
                            }
                            ('!', Some('[')) => {
                                self.is_bracket(n, hi, false, &mut ws)
                                    .inspect(|&f| is_fn = f)
                                    .is_some()
                                    || self.cm_link(n)
                            }
                            ('`', Some('`')) => self.code_close(n, self.run(n, hi), hi).is_some(),
                            _ => false,
                        } {
                            break;
                        }
                        k = if nc == '<' { k + 1 } else { n };
                    }
                    '`' => match self.run(k, hi) {
                        len if self.code_close(k, len, hi).is_some() => break,
                        len => k += len,
                    },
                    '[' | '!' if self.ch(k) == '[' || (k + 1 < hi && self.ch(k + 1) == '[') => {
                        let img = self.ch(k) == '!';
                        if let Some(f) = self.is_bracket(k + usize::from(img), hi, img, &mut ws) {
                            is_fn = f;
                            break;
                        }
                        if self.cm_link(k) {
                            break;
                        }
                        k += 1;
                    }
                    _ => k += 1,
                }
            }
            let fl = self.trim(true, h, k, true);
            let u = &mut self.url;
            (u.end, u.is_fn, u.floor, u.next_ws) = (k, is_fn, fl, ws);
        }
        let (tok_hi, fl) = (self.url.end, self.url.floor);
        debug_assert!(tok_hi >= h && fl >= h);
        let auth_hi = |bound: usize| if self.url.is_fn { tok_hi } else { bound };
        let j = (fl > h && self.valid_auth(h, auth_hi(fl), fl))
            .then(|| self.trim(true, h, tok_hi, false))?;
        debug_assert!(j >= fl && j <= tok_hi && !matches!(self.ch(j - 1), '*' | '_' | '~'));
        (j == fl || self.valid_auth(h, auth_hi(j), j)).then_some(j)
    }
}
