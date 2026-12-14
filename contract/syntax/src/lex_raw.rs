//! Zero-copy, byte-total raw scanner for Contract (`LLP 1223.000` D1, `P11`).
//!
//! Feeds both [`crate::lexer::Lexer`] and [`crate::cst::parse_cst`] from one scanner.
//! Every UTF-8 byte of input belongs to exactly one [`RawToken`]; invalid characters
//! are preserved verbatim as [`RawKind::Error`] so CST round-tripping never drops bytes.

use crate::grammar_table::{known_unit_static, match_operator};
use crate::lexer::template_literal_end;

/// Category of a lossless raw token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RawKind {
    /// Leading UTF-8 BOM (`\u{feff}`) at byte 0.
    Bom,
    /// Spaces or tabs.
    Whitespace,
    /// `\n` or `\r\n` line ending.
    Newline,
    /// `//...` single-line comment (excluding trailing newline).
    Comment,
    /// Slashdash `/-` disable prefix.
    Slashdash,
    /// Identifier, keyword, hyphenated CSS/ARIA key, or vendor-prefixed attr name.
    Ident,
    /// Numeric literal without a unit suffix.
    Number,
    /// Numeric literal directly followed by a known physical unit (`14px`, `300ms`).
    UnitNumber,
    /// Double-quoted string literal (may be unterminated on line/EOF; validated by `Lexer`).
    Str,
    /// Backtick template literal (verbatim; validated by `Lexer`).
    Template,
    /// `#...` hex color literal (validated by `Lexer`).
    HexColor,
    /// Operator or punctuation token (longest match from [`crate::grammar_table::OPERATORS`]).
    Punct,
    /// Unrecognized byte sequence preserved losslessly for error recovery.
    Error,
}

/// One zero-copy lossless token indexing UTF-8 byte offsets in the source text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawToken {
    /// Token category.
    pub kind: RawKind,
    /// Inclusive UTF-8 byte offset in source.
    pub start: u32,
    /// Exclusive UTF-8 byte offset in source.
    pub end: u32,
    /// 1-based line number of `start`.
    pub line: u32,
    /// 1-based byte column of `start` within its line.
    pub col: u32,
}

impl RawToken {
    /// Skip spacing and comments when locating adjacent syntax for edits.
    pub fn is_trivia(self) -> bool {
        matches!(
            self.kind,
            RawKind::Whitespace | RawKind::Newline | RawKind::Comment
        )
    }

    /// Exact source slice covered by this raw token.
    pub fn text<'a>(self, src: &'a str) -> &'a str {
        &src[self.start as usize..self.end as usize]
    }
}

/// Scan `src` completely into byte-contiguous [`RawToken`]s (`concat == src`).
pub fn scan_raw(src: &str) -> Vec<RawToken> {
    let bytes = src.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 4 + 8);
    let mut pos = 0usize;
    let mut line = 1u32;
    let mut col = 1u32;

    if src.starts_with('\u{feff}') {
        let len = '\u{feff}'.len_utf8();
        out.push(RawToken {
            kind: RawKind::Bom,
            start: 0,
            end: len as u32,
            line: 1,
            col: 1,
        });
        pos = len;
        col += len as u32;
    }

    while pos < bytes.len() {
        let start = pos;
        let s_line = line;
        let s_col = col;
        let b = bytes[pos];

        let kind = if b == b'\n' {
            pos += 1;
            line += 1;
            col = 1;
            RawKind::Newline
        } else if b == b'\r' && bytes.get(pos + 1) == Some(&b'\n') {
            pos += 2;
            line += 1;
            col = 1;
            RawKind::Newline
        } else if b == b' ' || b == b'\t' {
            while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
                pos += 1;
            }
            col += (pos - start) as u32;
            RawKind::Whitespace
        } else if b == b'/' && bytes.get(pos + 1) == Some(&b'/') {
            while pos < bytes.len()
                && bytes[pos] != b'\n'
                && !(bytes[pos] == b'\r' && bytes.get(pos + 1) == Some(&b'\n'))
            {
                pos += 1;
            }
            col += (pos - start) as u32;
            RawKind::Comment
        } else if b == b'/' && bytes.get(pos + 1) == Some(&b'-') {
            pos += 2;
            col += 2;
            RawKind::Slashdash
        } else if let Some(dashes) = vendor_attr_dashes(src, pos) {
            pos += dashes;
            scan_ident_tail(bytes, &mut pos);
            col += (pos - start) as u32;
            RawKind::Ident
        } else if b.is_ascii_alphabetic() || b == b'_' {
            pos += 1;
            scan_ident_tail(bytes, &mut pos);
            col += (pos - start) as u32;
            RawKind::Ident
        } else if b.is_ascii_digit() {
            // A number right after `.` is a list index, digits only, so
            // `rows.1.0` is two indexes, not `rows` and the number `1.0`.
            let index = out
                .iter()
                .rev()
                .find(|t| !matches!(t.kind, RawKind::Whitespace | RawKind::Bom))
                .is_some_and(|t| t.kind == RawKind::Punct && t.text(src) == ".");
            while pos < bytes.len() && bytes[pos].is_ascii_digit() {
                pos += 1;
            }
            if !index
                && bytes.get(pos) == Some(&b'.')
                && bytes.get(pos + 1).is_some_and(u8::is_ascii_digit)
            {
                pos += 1;
                while pos < bytes.len() && bytes[pos].is_ascii_digit() {
                    pos += 1;
                }
            }
            if !index && matches!(bytes.get(pos), Some(b'e' | b'E')) {
                let sign = usize::from(matches!(bytes.get(pos + 1), Some(b'+' | b'-')));
                if bytes.get(pos + 1 + sign).is_some_and(u8::is_ascii_digit) {
                    pos += 1 + sign;
                    while pos < bytes.len() && bytes[pos].is_ascii_digit() {
                        pos += 1;
                    }
                }
            }
            // Touching known physical unit suffix followed by a non-identifier boundary.
            // Leaves `1200x800`, `10pt`, and MIDI hex (`3c`) as separate tokens.
            let kind = if bytes.get(pos).is_some_and(u8::is_ascii_alphabetic) {
                let unit_start = pos;
                let mut uend = pos;
                while uend < bytes.len() && bytes[uend].is_ascii_alphabetic() {
                    uend += 1;
                }
                let boundary_ok = !bytes.get(uend).is_some_and(|next| {
                    next.is_ascii_alphanumeric() || matches!(next, b'_' | b'-')
                });
                if boundary_ok && known_unit_static(&src[unit_start..uend]).is_some() {
                    pos = uend;
                    RawKind::UnitNumber
                } else {
                    RawKind::Number
                }
            } else {
                RawKind::Number
            };
            col += (pos - start) as u32;
            kind
        } else if b == b'"' {
            pos += 1;
            while pos < bytes.len() {
                let cur = bytes[pos];
                if cur == b'\\' && pos + 1 < bytes.len() {
                    let next = bytes[pos + 1];
                    if next == b'\n' || (next == b'\r' && bytes.get(pos + 2) == Some(&b'\n')) {
                        pos += 1;
                        break;
                    }
                    pos += if next < 0x80 {
                        2
                    } else {
                        1 + src[pos + 1..].chars().next().map_or(1, char::len_utf8)
                    };
                } else if cur == b'"' {
                    pos += 1;
                    break;
                } else if cur == b'\n' || (cur == b'\r' && bytes.get(pos + 1) == Some(&b'\n')) {
                    break;
                } else if cur < 0x80 {
                    pos += 1;
                } else {
                    pos += src[pos..].chars().next().map_or(1, char::len_utf8);
                }
            }
            col += (pos - start) as u32;
            RawKind::Str
        } else if b == b'`' {
            let line_end = {
                let mut e = start;
                while e < bytes.len()
                    && bytes[e] != b'\n'
                    && !(bytes[e] == b'\r' && bytes.get(e + 1) == Some(&b'\n'))
                {
                    e += 1;
                }
                e
            };
            pos = template_literal_end(&src[..line_end], start).map_or(line_end, |end| end + 1);
            col += (pos - start) as u32;
            RawKind::Template
        } else if b == b'#' {
            pos += 1;
            while pos < bytes.len()
                && (bytes[pos].is_ascii_alphanumeric() || matches!(bytes[pos], b'_' | b'-'))
            {
                pos += 1;
            }
            col += (pos - start) as u32;
            RawKind::HexColor
        } else if let Some(op) = match_operator(&src[pos..]) {
            pos += op.len();
            col += op.len() as u32;
            RawKind::Punct
        } else {
            let len = src[pos..].chars().next().map_or(1, char::len_utf8);
            pos += len;
            col += len as u32;
            RawKind::Error
        };

        out.push(RawToken {
            kind,
            start: start as u32,
            end: pos as u32,
            line: s_line,
            col: s_col,
        });
    }

    out
}

/// Split a [`RawKind::UnitNumber`] slice into `(number_text, unit_static)`.
pub fn split_unit_number(slice: &str) -> Option<(&str, &'static str)> {
    let split = slice.rfind(|c: char| !c.is_ascii_alphabetic())? + 1;
    let unit = known_unit_static(&slice[split..])?;
    Some((&slice[..split], unit))
}

pub(crate) fn vendor_attr_dashes(src: &str, pos: usize) -> Option<usize> {
    let rest_all = &src[pos..];
    let bytes = src.as_bytes();
    for p in ["-webkit-", "-apple-", "-exact-", "--"] {
        if rest_all.starts_with(p)
            && bytes
                .get(pos + p.len())
                .is_some_and(|n| (*n as char).is_ascii_alphabetic())
        {
            let dashes = p.find(|c| c != '-').unwrap_or(p.len());
            let tail = &rest_all[dashes..];
            let end = tail
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
                .unwrap_or(tail.len());
            let after = tail[end..].trim_start_matches([' ', '\t']);
            if after.starts_with('=') && !after.starts_with("==") {
                return Some(dashes);
            }
        }
    }
    None
}

fn scan_ident_tail(bytes: &[u8], pos: &mut usize) {
    while *pos < bytes.len()
        && (bytes[*pos].is_ascii_alphanumeric()
            || bytes[*pos] == b'_'
            || (bytes[*pos] == b'-'
                && bytes
                    .get(*pos + 1)
                    .is_some_and(|n| (*n as char).is_ascii_alphabetic())))
    {
        *pos += 1;
    }
}
