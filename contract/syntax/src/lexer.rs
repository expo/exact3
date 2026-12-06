//! An indent-aware lexer.
//!
//! Lines become `Newline`; a deeper indent emits `Indent`, a shallower one
//! emits as many `Dedent`s as levels closed. Blank lines and `//` comments
//! are skipped. Inside brackets, newlines and indentation are ignored, so a
//! call may span lines. Template strings are lexed whole (backtick to
//! backtick); the parser re-lexes their `${…}` parts.

use crate::Span;

/// A token kind.
#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    /// An identifier or keyword.
    Ident(String),
    /// A number literal.
    Number(f64),
    /// A `"…"` string literal, unescaped.
    Str(String),
    /// A `` `…` `` template, raw (escapes preserved for the parser).
    Template(String),
    /// Punctuation or an operator, as written.
    Punct(&'static str),
    /// End of a logical line.
    Newline,
    /// Indentation increased.
    Indent,
    /// Indentation decreased by one level.
    Dedent,
    /// End of input.
    Eof,
}

/// A token with its position.
#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    /// What.
    pub kind: TokenKind,
    /// Where.
    pub span: Span,
}

/// A lexing failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LexError {
    /// Stable id.
    pub id: &'static str,
    /// What went wrong.
    pub message: String,
    /// Where.
    pub span: Span,
}

const PUNCT: &[&str] = &[
    "...", "==", "!=", "<=", ">=", "&&", "||", "=>", "->", "??", "?.", "(", ")", "{", "}", "[",
    "]", ",", ":", "?", ".", "=", "+", "-", "*", "/", "%", "<", ">", "!", "&", "|",
];

/// Tokenizes one source text.
pub struct Lexer;

impl Lexer {
    /// Tokenize `src`, starting line numbers at `first_line`.
    pub fn tokenize(src: &str, first_line: u32) -> Result<Vec<Token>, LexError> {
        Self::tokenize_at(src, Span::point(first_line, 1))
    }

    /// Tokenize source starting at `origin`, retaining its file identity.
    pub fn tokenize_at(src: &str, origin: Span) -> Result<Vec<Token>, LexError> {
        Self::tokenize_all(src, origin).map_err(|mut all| all.swap_remove(0))
    }

    /// Tokenize, reporting a refusal on every line that has one (at most
    /// [`crate::parser::MAX_REFUSALS`]).
    pub fn tokenize_all(src: &str, origin: Span) -> Result<Vec<Token>, Vec<LexError>> {
        match Self::tokenize_recovering(src, origin) {
            (tokens, errors) if errors.is_empty() => Ok(tokens),
            (_, errors) => Err(errors),
        }
    }

    /// Whether the innermost open block holds only `name=` lines: an
    /// element's continued attributes, with no nested block of its own.
    fn attributes_only(out: &[Token]) -> bool {
        let Some(open) = out
            .iter()
            .rposition(|t| matches!(t.kind, TokenKind::Indent))
        else {
            return false;
        };
        let block = &out[open + 1..];
        !block.iter().any(|t| matches!(t.kind, TokenKind::Dedent))
            && block
                .split(|t| matches!(t.kind, TokenKind::Newline))
                .filter(|line| !line.is_empty())
                .all(|line| {
                    matches!(
                        (line.first().map(|t| &t.kind), line.get(1).map(|t| &t.kind)),
                        (Some(TokenKind::Ident(_)), Some(TokenKind::Punct("=")))
                    )
                })
    }

    /// Tokens and every line's refusal. A refused line ends where it failed
    /// (brackets it opened are closed), so the lines after it lex, and parse,
    /// as they would without it.
    pub(crate) fn tokenize_recovering(src: &str, origin: Span) -> (Vec<Token>, Vec<LexError>) {
        let mut out = Vec::new();
        let mut indents: Vec<usize> = vec![0];
        let mut depth = 0usize; // bracket depth
        let mut errors = Vec::new();
        let mut line_slices: Vec<(usize, &str)> = Vec::new();
        {
            let mut start = 0usize;
            while start < src.len() {
                let rest = &src[start..];
                let (end, next) = match rest.find('\n') {
                    Some(off) => (start + off, start + off + 1),
                    None => (src.len(), src.len()),
                };
                let raw = src[start..end]
                    .strip_suffix('\r')
                    .unwrap_or(&src[start..end]);
                line_slices.push((start, raw));
                start = next;
            }
        }
        let mut line_idx = 0usize;
        while line_idx < line_slices.len() {
            let before = out.len();
            let i = line_idx;
            let (line_byte_start, raw) = line_slices[i];
            let res: Result<Option<(usize, usize)>, LexError> = (|| {
                let line_no = origin.line + i as u32;
                let mut first_col = if i == 0 { origin.col } else { 1 };
                let mut bom_bytes = 0usize;
                let raw = if i == 0 && origin.line == 1 && origin.col == 1 {
                    raw.strip_prefix('\u{feff}').map_or(raw, |rest| {
                        // Spans still index the original source bytes.
                        bom_bytes = '\u{feff}'.len_utf8();
                        first_col += bom_bytes as u32;
                        rest
                    })
                } else {
                    raw
                };
                let line = raw.trim_end();
                let trimmed = line.trim_start();
                if trimmed.is_empty() || trimmed.starts_with("//") {
                    return Ok(None);
                }
                let indent = line.len() - trimmed.len();
                // A declaration keyword in the first column cannot continue an
                // expression (it is never a value): a bracket left open above
                // ends here, so what follows lexes as its own declaration.
                let word = trimmed.split(|c: char| !c.is_ascii_alphanumeric()).next();
                if depth > 0
                    && indent == 0
                    && matches!(
                        word,
                        Some(
                            "component"
                                | "font"
                                | "shape"
                                | "enum"
                                | "style"
                                | "decoration"
                                | "atom"
                                | "fn"
                                | "api"
                                | "source"
                                | "routes"
                                | "test"
                                | "check"
                                | "always"
                                | "after"
                                | "never"
                        )
                    )
                {
                    depth = 0;
                    // The open line ends just after its last token.
                    let span = out.last().map_or(
                        Span {
                            source_id: origin.source_id,
                            ..Span::point(line_no, first_col)
                        },
                        |last: &Token| Span {
                            col: last.span.end_col,
                            ..last.span
                        },
                    );
                    out.push(Token {
                        kind: TokenKind::Newline,
                        span,
                    });
                }
                if depth == 0 {
                    if line[..indent].contains('\t') {
                        return Err(LexError {
                            id: "syntax-tab-indent",
                            message: "indent with spaces, not tabs".into(),
                            span: Span {
                                source_id: origin.source_id,
                                ..Span::point(line_no, first_col)
                            },
                        });
                    }
                    let current = *indents.last().unwrap();
                    if indent > current {
                        indents.push(indent);
                        out.push(Token {
                            kind: TokenKind::Indent,
                            span: Span {
                                source_id: origin.source_id,
                                ..Span::point(line_no, first_col)
                            },
                        });
                    } else {
                        let mut popped = 0;
                        while indent < *indents.last().unwrap() {
                            indents.pop();
                            popped += 1;
                            out.push(Token {
                                kind: TokenKind::Dedent,
                                span: Span {
                                    source_id: origin.source_id,
                                    ..Span::point(line_no, first_col)
                                },
                            });
                        }
                        // An element's continued `name=` lines may sit deeper than
                        // its children: the children then open the same block at
                        // their own level, as if the attributes had been indented to it.
                        if popped == 1
                            && indent > *indents.last().unwrap()
                            && Self::attributes_only(&out[..out.len() - 1])
                        {
                            out.pop();
                            indents.push(indent);
                        }
                        if indent != *indents.last().unwrap() {
                            return Err(LexError {
                                id: "syntax-bad-dedent",
                                message: "indentation does not match any enclosing level".into(),
                                span: Span {
                                    source_id: origin.source_id,
                                    ..Span::point(line_no, first_col)
                                },
                            });
                        }
                    }
                }
                let mut cur_line_idx = i;
                let mut cur_line_no = line_no;
                let mut cur_first_col = first_col;
                let mut cur_bom_bytes = bom_bytes;
                let mut cur_indent = indent;
                let mut cur_trimmed = trimmed;
                let mut cur_bytes = cur_trimmed.as_bytes();
                let mut cur_line_byte_start = line_byte_start;
                let mut pos = 0usize;
                macro_rules! col_of {
                    ($p:expr) => {
                        Span {
                            source_id: origin.source_id,
                            ..Span::point(cur_line_no, cur_first_col + (cur_indent + $p) as u32)
                        }
                    };
                }
                while pos < cur_bytes.len() {
                    let c = cur_bytes[pos] as char;
                    if c == ' ' {
                        pos += 1;
                        continue;
                    }
                    if cur_trimmed[pos..].starts_with("//") {
                        break;
                    }
                    let span = col_of!(pos);
                    let vendor = ["-webkit-", "-apple-", "-exact-", "--exact-"]
                        .iter()
                        .find(|p| {
                            cur_trimmed[pos..].starts_with(*p)
                                && cur_bytes
                                    .get(pos + p.len())
                                    .is_some_and(|n| (*n as char).is_ascii_alphabetic())
                                && {
                                    let rest =
                                        &cur_trimmed[pos + p.find(|c| c != '-').unwrap_or(1)..];
                                    let end = rest
                                        .find(|c: char| {
                                            !(c.is_ascii_alphanumeric() || c == '-' || c == '_')
                                        })
                                        .unwrap_or(rest.len());
                                    let after = rest[end..].trim_start_matches([' ', '\t']);
                                    after.starts_with('=') && !after.starts_with("==")
                                }
                        });
                    let dashes = vendor.map_or(0, |p| p.find(|c| c != '-').unwrap_or(1));
                    if c.is_ascii_alphabetic() || c == '_' || dashes > 0 {
                        let start = pos;
                        pos += dashes;
                        while pos < cur_bytes.len()
                            && ((cur_bytes[pos] as char).is_ascii_alphanumeric()
                                || cur_bytes[pos] == b'_'
                                || (cur_bytes[pos] == b'-'
                                    && cur_bytes
                                        .get(pos + 1)
                                        .is_some_and(|n| (*n as char).is_ascii_alphabetic())))
                        {
                            pos += 1;
                        }
                        out.push(Token {
                            kind: TokenKind::Ident(cur_trimmed[start..pos].to_string()),
                            span: Span {
                                end_col: col_of!(pos).col,
                                ..span
                            },
                        });
                        continue;
                    }
                    if c.is_ascii_digit() {
                        let start = pos;
                        while pos < cur_bytes.len() && (cur_bytes[pos] as char).is_ascii_digit() {
                            pos += 1;
                        }
                        if c == '0' && pos > start + 1 {
                            let line_start = out
                                .iter()
                                .rposition(|t| {
                                    matches!(
                                        t.kind,
                                        TokenKind::Newline | TokenKind::Indent | TokenKind::Dedent
                                    )
                                })
                                .map_or(0, |k| k + 1);
                            let midi_bytes = match &out[line_start..] {
                                [Token { kind: TokenKind::Ident(op), .. }, Token { kind: TokenKind::Ident(midi), .. }, rest @ ..]
                                    if midi == "midi" && matches!(op.as_str(), "tap" | "expect") =>
                                {
                                    rest.iter().any(|t| matches!(t.kind, TokenKind::Str(_)))
                                        && !rest.iter().any(|t| matches!(&t.kind, TokenKind::Ident(s) if s == "at" || s == "clock"))
                                }
                                _ => false,
                            };
                            if !midi_bytes {
                                return Err(LexError {
                                    id: "syntax-bad-number",
                                    message: "a decimal number cannot have leading zeroes; write the decimal value without leading zeroes (10 for decimal ten, 8 for octal 010)".into(),
                                    span,
                                });
                            }
                        }
                        if cur_bytes.get(pos) == Some(&b'.')
                            && cur_bytes
                                .get(pos + 1)
                                .is_some_and(|n| (*n as char).is_ascii_digit())
                        {
                            pos += 1;
                            while pos < cur_bytes.len() && (cur_bytes[pos] as char).is_ascii_digit()
                            {
                                pos += 1;
                            }
                        }
                        if matches!(cur_bytes.get(pos), Some(b'e' | b'E')) {
                            let sign =
                                usize::from(matches!(cur_bytes.get(pos + 1), Some(b'+' | b'-')));
                            if cur_bytes
                                .get(pos + 1 + sign)
                                .is_some_and(|n| (*n as char).is_ascii_digit())
                            {
                                pos += 1 + sign;
                                while pos < cur_bytes.len()
                                    && (cur_bytes[pos] as char).is_ascii_digit()
                                {
                                    pos += 1;
                                }
                            }
                        }
                        let text = &cur_trimmed[start..pos];
                        let n: f64 = text.parse().ok().filter(|n: &f64| n.is_finite()).ok_or_else(|| {
                            let shown = match text.get(..24) {
                                Some(head) if text.len() > 24 => format!("{head}…"),
                                _ => text.to_string(),
                            };
                            LexError {
                                id: "syntax-bad-number",
                                message: format!(
                                    "`{shown}` is too large for a number, whose largest is about 1.8e308"
                                ),
                                span,
                            }
                        })?;
                        out.push(Token {
                            kind: TokenKind::Number(n),
                            span: Span {
                                end_col: col_of!(pos).col,
                                ..span
                            },
                        });
                        continue;
                    }
                    if c == '"' {
                        if cur_trimmed[pos..].starts_with("\"\"\"") {
                            let abs_start = cur_line_byte_start + cur_bom_bytes + cur_indent + pos;
                            let (decoded, abs_end) = Self::multiline_string(src, abs_start, span)?;
                            let (
                                end_idx,
                                end_pos_in_trimmed,
                                next_trimmed,
                                next_indent,
                                next_byte_start,
                            ) = locate_after_span(&line_slices, abs_end);
                            let end_col = if end_idx == cur_line_idx {
                                col_of!(end_pos_in_trimmed).col
                            } else {
                                span.col + 3
                            };
                            out.push(Token {
                                kind: TokenKind::Str(decoded),
                                span: Span { end_col, ..span },
                            });
                            if end_idx > cur_line_idx {
                                cur_line_idx = end_idx;
                                cur_line_no = origin.line + cur_line_idx as u32;
                                cur_first_col = 1;
                                cur_bom_bytes = 0;
                                cur_line_byte_start = next_byte_start;
                                cur_indent = next_indent;
                                cur_trimmed = next_trimmed;
                                cur_bytes = cur_trimmed.as_bytes();
                            }
                            pos = end_pos_in_trimmed;
                            continue;
                        }
                        let (s, end) = Self::string(cur_trimmed, pos, '"', span)?;
                        out.push(Token {
                            kind: TokenKind::Str(s),
                            span: Span {
                                end_col: col_of!(end).col,
                                ..span
                            },
                        });
                        pos = end;
                        continue;
                    }
                    if c == '`' {
                        if let Some(end) = template_literal_end(cur_trimmed, pos) {
                            out.push(Token {
                                kind: TokenKind::Template(cur_trimmed[pos + 1..end].to_string()),
                                span: Span {
                                    end_col: col_of!(end + 1).col,
                                    ..span
                                },
                            });
                            pos = end + 1;
                            continue;
                        }
                        let abs_start = cur_line_byte_start + cur_bom_bytes + cur_indent + pos;
                        let abs_end = template_literal_end(src, abs_start).ok_or(LexError {
                            id: "syntax-unterminated-template",
                            message: "template string never closes".into(),
                            span,
                        })?;
                        let raw_tpl = dedent_multiline(&src[abs_start + 1..abs_end]);
                        let (
                            end_idx,
                            end_pos_in_trimmed,
                            next_trimmed,
                            next_indent,
                            next_byte_start,
                        ) = locate_after_span(&line_slices, abs_end + 1);
                        out.push(Token {
                            kind: TokenKind::Template(raw_tpl),
                            span: Span {
                                end_col: span.col + 1,
                                ..span
                            },
                        });
                        if end_idx > cur_line_idx {
                            cur_line_idx = end_idx;
                            cur_line_no = origin.line + cur_line_idx as u32;
                            cur_first_col = 1;
                            cur_bom_bytes = 0;
                            cur_line_byte_start = next_byte_start;
                            cur_indent = next_indent;
                            cur_trimmed = next_trimmed;
                            cur_bytes = cur_trimmed.as_bytes();
                        }
                        pos = end_pos_in_trimmed;
                        continue;
                    }
                    if c == '#' {
                        let digits = cur_bytes[pos + 1..]
                            .iter()
                            .take_while(|b| b.is_ascii_hexdigit())
                            .count();
                        let end = pos + 1 + digits;
                        let word = cur_bytes
                            .get(end)
                            .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-');
                        if !matches!(digits, 3 | 4 | 6 | 8) || word {
                            return Err(LexError {
                                id: "syntax-unexpected-char",
                                message: "unexpected `#`: a hex color is `#` and 3, 4, 6 or 8 hex digits (`#1f9d62`), and a comment starts with `//`".into(),
                                span,
                            });
                        }
                        out.push(Token {
                            kind: TokenKind::Str(cur_trimmed[pos..end].to_string()),
                            span: Span {
                                end_col: col_of!(end).col,
                                ..span
                            },
                        });
                        pos = end;
                        continue;
                    }
                    let mut matched = None;
                    for p in PUNCT {
                        if cur_trimmed[pos..].starts_with(p) {
                            matched = Some(*p);
                            break;
                        }
                    }
                    let p = matched.ok_or_else(|| {
                        let c = cur_trimmed[pos..].chars().next().unwrap_or(c);
                        LexError {
                            id: "syntax-unexpected-char",
                            message: format!("unexpected `{c}`"),
                            span: Span {
                                end_col: col_of!(pos + c.len_utf8()).col,
                                ..span
                            },
                        }
                    })?;
                    match p {
                        "(" | "[" | "{" => depth += 1,
                        ")" | "]" | "}" => depth = depth.saturating_sub(1),
                        _ => {}
                    }
                    out.push(Token {
                        kind: TokenKind::Punct(p),
                        span: Span {
                            end_col: col_of!(pos + p.len()).col,
                            ..span
                        },
                    });
                    pos += p.len();
                }
                if depth == 0 {
                    out.push(Token {
                        kind: TokenKind::Newline,
                        span: col_of!(cur_bytes.len()),
                    });
                }
                Ok(Some((cur_line_idx, 0)))
            })();
            match res {
                Ok(Some((ended_idx, _))) => line_idx = ended_idx + 1,
                Ok(None) => line_idx += 1,
                Err(e) => {
                    if out.len() > before {
                        depth = 0;
                        out.push(Token {
                            kind: TokenKind::Newline,
                            span: e.span,
                        });
                    }
                    errors.push(e);
                    if errors.len() >= crate::parser::MAX_REFUSALS {
                        break;
                    }
                    line_idx += 1;
                }
            }
        }
        let end = Span {
            source_id: origin.source_id,
            ..Span::point(origin.line + src.lines().count() as u32, 1)
        };
        while indents.len() > 1 {
            indents.pop();
            out.push(Token {
                kind: TokenKind::Dedent,
                span: end,
            });
        }
        out.push(Token {
            kind: TokenKind::Eof,
            span: end,
        });
        (out, errors)
    }

    fn string(
        text: &str,
        start: usize,
        quote: char,
        span: Span,
    ) -> Result<(String, usize), LexError> {
        let mut out = String::new();
        let mut pos = start + 1;
        while let Some(c) = text[pos..].chars().next() {
            match c {
                '\\' => {
                    let (decoded, len) = escape(&text[pos + 1..]).map_err(|message| LexError {
                        id: "syntax-bad-escape",
                        message,
                        span,
                    })?;
                    out.push(decoded);
                    pos += 1 + len;
                }
                c if c == quote => return Ok((out, pos + 1)),
                c => {
                    out.push(c);
                    pos += c.len_utf8();
                }
            }
        }
        Err(LexError {
            id: "syntax-unterminated-string",
            message: "string never closes".into(),
            span,
        })
    }

    fn multiline_string(src: &str, start: usize, span: Span) -> Result<(String, usize), LexError> {
        let mut raw = String::new();
        let mut pos = start + 3;
        let mut closed = None;
        while pos < src.len() {
            if src[pos..].starts_with("\"\"\"") {
                closed = Some(pos + 3);
                break;
            }
            let c = src[pos..].chars().next().unwrap();
            if c == '\\' {
                let (decoded, len) = escape(&src[pos + 1..]).map_err(|message| LexError {
                    id: "syntax-bad-escape",
                    message,
                    span,
                })?;
                raw.push(decoded);
                pos += 1 + len;
            } else {
                raw.push(c);
                pos += c.len_utf8();
            }
        }
        let end = closed.ok_or(LexError {
            id: "syntax-unterminated-string",
            message: "multiline string `\"\"\"` never closes".into(),
            span,
        })?;
        Ok((dedent_multiline(&raw), end))
    }
}

/// Strip leading newline and common indentation from a multiline string or template
/// (`LLP 1217.000` D1 §2). Single-line contents are returned untouched.
fn dedent_multiline(raw: &str) -> String {
    let Some(rest) = raw.strip_prefix("\r\n").or_else(|| raw.strip_prefix('\n')) else {
        return raw.to_string();
    };
    let mut lines: Vec<&str> = rest
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    if lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    let strip = lines
        .iter()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.len() - l.trim_start_matches(' ').len())
        .min()
        .unwrap_or(0);
    lines
        .into_iter()
        .map(|l| {
            if l.trim().is_empty() {
                ""
            } else {
                let n = l.bytes().take_while(|&b| b == b' ').count().min(strip);
                &l[n..]
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Find the line index and offset within that line's trimmed slice for byte offset `abs_end`.
fn locate_after_span<'a>(
    lines: &[(usize, &'a str)],
    abs_end: usize,
) -> (usize, usize, &'a str, usize, usize) {
    let idx = lines
        .partition_point(|(start, _)| *start <= abs_end)
        .saturating_sub(1);
    let (byte_start, raw) = lines[idx];
    let line = raw.trim_end();
    let trimmed = line.trim_start();
    let indent = line.len() - trimmed.len();
    let rel = abs_end
        .saturating_sub(byte_start)
        .saturating_sub(indent)
        .min(trimmed.len());
    (idx, rel, trimmed, indent, byte_start)
}

/// The escapes a string accepts, as a refusal names them.
const ACCEPTED: &str = r#"a string accepts \n \t \" \\ \` \$ and \u{…}, a Unicode code point in hex (`\u{2011}`, `\u2011`)"#;

/// The character the escape at the start of `rest` (the text after a `\`)
/// stands for, and the bytes it takes, in a `"…"` string and a template's
/// text alike: `\n`, `\t`, `\"`, `\\`, `` \` ``, `\$` (so `\${` is literal),
/// and `\u{…}`, one to six hex digits naming a Unicode scalar value, as
/// JavaScript and Swift write it (and JavaScript's four-digit `\u2011`).
/// `Err` is the refusal's message.
pub(crate) fn escape(rest: &str) -> Result<(char, usize), String> {
    let Some(c) = rest.chars().next() else {
        return Err(format!(
            "a `\\` ends the line, escaping nothing; {ACCEPTED}"
        ));
    };
    let simple = match c {
        'n' => '\n',
        't' => '\t',
        '"' => '"',
        '\\' => '\\',
        '`' => '`',
        '$' => '$',
        'u' => {
            // `{` one to six digits `}`, or JavaScript's four digits bare.
            let after = &rest[1..];
            let (hex, len) = match after.strip_prefix('{') {
                Some(braced) => match braced.split_once('}') {
                    Some((hex, _)) if (1..=6).contains(&hex.len()) => (hex, hex.len() + 3),
                    _ => ("", 0),
                },
                None => (after.get(..4).unwrap_or(""), 5),
            };
            if hex.is_empty() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(format!(
                    "`\\u` takes a code point in hex, in braces (`\\u{{2011}}`, `\\u{{1F600}}`) or as four digits (`\\u2011`); {ACCEPTED}"
                ));
            }
            return u32::from_str_radix(hex, 16)
                .ok()
                .and_then(char::from_u32)
                .map(|decoded| (decoded, len))
                .ok_or_else(|| format!("`\\u{{{hex}}}` is no Unicode character: a code point is 0 to 10FFFF, and not a surrogate (write `\\u{{1F600}}`, not a surrogate pair)"));
        }
        c => return Err(format!("unknown escape `\\{c}`; {ACCEPTED}")),
    };
    Ok((simple, c.len_utf8()))
}

/// The byte offset of the backtick closing a template literal. Nested
/// `${…}` expressions may themselves contain strings, braces, or templates.
pub(crate) fn template_literal_end(text: &str, start: usize) -> Option<usize> {
    template_end(text, start + 1, Nest::Template)
}

/// The byte offset of the `}` matching an expression immediately after
/// `${`. Braces in strings and nested template literals do not close it.
pub(crate) fn template_expr_end(text: &str) -> Option<usize> {
    template_end(text, 0, Nest::Expr(0))
}

/// What the template scan is inside: a template literal, or a `${…}`
/// expression with the count of braces it has opened.
#[derive(Clone, Copy)]
enum Nest {
    Template,
    Expr(usize),
}

/// The byte offset that closes `outer`, scanning from `pos`. The nesting is
/// kept on a stack of its own, not the native one, so a template nested
/// thousands deep lexes and the parser refuses it (`syntax-expression-depth`)
/// instead of the scan overflowing the stack.
fn template_end(text: &str, mut pos: usize, outer: Nest) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut stack = vec![outer];
    while pos < bytes.len() {
        let top = stack.last_mut()?;
        match (*top, bytes[pos]) {
            (_, b'\\') => pos = skip_escaped(text, pos),
            (Nest::Template, b'`') | (Nest::Expr(0), b'}') => {
                stack.pop();
                if stack.is_empty() {
                    return Some(pos);
                }
                pos += 1;
            }
            (Nest::Template, b'$') if bytes.get(pos + 1) == Some(&b'{') => {
                stack.push(Nest::Expr(0));
                pos += 2;
            }
            (Nest::Expr(_), b'"') => pos = quoted_end(text, pos, b'"')?,
            (Nest::Expr(_), b'`') => {
                stack.push(Nest::Template);
                pos += 1;
            }
            (Nest::Expr(depth), b'{') => {
                *top = Nest::Expr(depth + 1);
                pos += 1;
            }
            (Nest::Expr(depth), b'}') => {
                *top = Nest::Expr(depth - 1);
                pos += 1;
            }
            _ => pos += char_len(text, pos),
        }
    }
    None
}

fn quoted_end(text: &str, start: usize, quote: u8) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut pos = start + 1;
    while pos < bytes.len() {
        match bytes[pos] {
            b'\\' => pos = skip_escaped(text, pos),
            byte if byte == quote => return Some(pos + 1),
            _ => pos += char_len(text, pos),
        }
    }
    None
}

fn skip_escaped(text: &str, slash: usize) -> usize {
    let next = slash + 1;
    if next >= text.len() {
        next
    } else {
        next + char_len(text, next)
    }
}

fn char_len(text: &str, pos: usize) -> usize {
    text[pos..].chars().next().map(char::len_utf8).unwrap_or(1)
}
