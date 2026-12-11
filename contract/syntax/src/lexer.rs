//! An indent-aware lexer backed by [`crate::lex_raw`] (`LLP 1223.000` D1, `P11`).
//!
//! Lines become `Newline`; a deeper indent emits `Indent`, a shallower one
//! emits as many `Dedent`s as levels closed. Blank lines and `//` comments
//! are skipped. Inside `(...)` and `[...]`, newlines and indentation are
//! ignored. Inside `{...}` (when not inside `(...)`/`[...]`), `Indent`/`Dedent`
//! are suppressed while `Newline` is preserved so braced blocks are
//! indent-insensitive and terminate statements cleanly on line breaks.

use crate::grammar_table::{is_top_level_keyword, CONTINUATION_OPERATORS, OPERATORS};
use crate::lex_raw::{scan_raw, split_unit_number, RawKind, RawToken};
use crate::Span;

/// A token kind.
#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    /// An identifier or keyword.
    Ident(String),
    /// A number literal.
    Number(f64),
    /// A number literal directly followed by a known physical unit (`14px`, `300ms`).
    Unit(f64, &'static str),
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
    /// Index into the source [`RawToken`] stream for non-synthetic tokens.
    pub(crate) raw_idx: Option<u32>,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Delim {
    Paren,
    Bracket,
    Brace,
}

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

    /// Tokenize `src`, returning both the parser tokens and the underlying lossless raw tokens.
    pub(crate) fn tokenize_with_raw(
        src: &str,
        origin: Span,
    ) -> (Vec<Token>, Vec<RawToken>, Vec<LexError>) {
        let raw = scan_raw(src);
        let (tokens, errors) = Self::from_raw(src, &raw, origin);
        (tokens, raw, errors)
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

    /// Tokens and every line's refusal.
    pub(crate) fn tokenize_recovering(src: &str, origin: Span) -> (Vec<Token>, Vec<LexError>) {
        let (tokens, _, errors) = Self::tokenize_with_raw(src, origin);
        (tokens, errors)
    }

    fn from_raw(src: &str, raw: &[RawToken], origin: Span) -> (Vec<Token>, Vec<LexError>) {
        let mut out = Vec::with_capacity(raw.len() / 2 + 8);
        let mut indents: Vec<usize> = vec![0];
        let mut delims: Vec<Delim> = Vec::new();
        let mut continued = false;
        let mut errors = Vec::new();

        // Partition raw tokens into physical lines.
        let mut line_start_idx = 0usize;
        let mut physical_lines = 0u32;
        while line_start_idx < raw.len() {
            let mut line_end_idx = line_start_idx;
            while line_end_idx < raw.len() && raw[line_end_idx].kind != RawKind::Newline {
                line_end_idx += 1;
            }
            let slice = &raw[line_start_idx..line_end_idx];
            let line_i = physical_lines;
            physical_lines += 1;

            let before = out.len();
            if let Err(e) = Self::lex_line(
                src,
                slice,
                line_start_idx,
                origin,
                line_i,
                &mut out,
                &mut indents,
                &mut delims,
                &mut continued,
            ) {
                if out.len() > before {
                    delims.clear();
                    continued = false;
                    out.push(Token {
                        kind: TokenKind::Newline,
                        span: e.span,
                        raw_idx: None,
                    });
                }
                errors.push(e);
                if errors.len() >= crate::parser::MAX_REFUSALS {
                    break;
                }
            }

            line_start_idx = if line_end_idx < raw.len() {
                line_end_idx + 1
            } else {
                line_end_idx
            };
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
                raw_idx: None,
            });
        }
        out.push(Token {
            kind: TokenKind::Eof,
            span: end,
            raw_idx: None,
        });
        (out, errors)
    }

    #[allow(clippy::too_many_arguments)]
    fn lex_line(
        src: &str,
        line_raw: &[RawToken],
        base_idx: usize,
        origin: Span,
        line_i: u32,
        out: &mut Vec<Token>,
        indents: &mut Vec<usize>,
        delims: &mut Vec<Delim>,
        continued: &mut bool,
    ) -> Result<(), LexError> {
        let line_no = origin.line + line_i;
        let col_offset = if line_i == 0 {
            origin.col.saturating_sub(1)
        } else {
            0
        };
        let mut first_col = if line_i == 0 { origin.col } else { 1 };

        // Strip leading BOM only at line 1, col 1; otherwise reject as unexpected char.
        let mut start_tok = 0usize;
        if line_i == 0 && line_raw.first().is_some_and(|t| t.kind == RawKind::Bom) {
            if origin.line == 1 && origin.col == 1 {
                first_col += '\u{feff}'.len_utf8() as u32;
                start_tok = 1;
            }
        }

        // Measure leading whitespace and find first code token.
        let mut code_start = start_tok;
        let mut indent_bytes = 0usize;
        let mut has_tab = false;
        while code_start < line_raw.len() && line_raw[code_start].kind == RawKind::Whitespace {
            let ws = line_raw[code_start].text(src);
            indent_bytes += ws.len();
            if ws.contains('\t') {
                has_tab = true;
            }
            code_start += 1;
        }

        // Blank or comment-only line.
        if code_start >= line_raw.len() || line_raw[code_start].kind == RawKind::Comment {
            return Ok(());
        }

        // Find last non-whitespace, non-comment token on this line for EOL span.
        let mut code_end = line_raw.len();
        while code_end > code_start
            && matches!(
                line_raw[code_end - 1].kind,
                RawKind::Whitespace | RawKind::Comment
            )
        {
            code_end -= 1;
        }

        let in_brace = delims.contains(&Delim::Brace);
        // Column-0 recovery for unclosed `(` / `[`: never clobber an active `{ ... }` block.
        if !delims.is_empty() && !in_brace && indent_bytes == 0 {
            let first = line_raw[code_start];
            let word = (first.kind == RawKind::Ident).then(|| first.text(src));
            if word.is_some_and(is_top_level_keyword) {
                delims.clear();
                let span = out.last().map_or(
                    Span {
                        source_id: origin.source_id,
                        ..Span::point(line_no, first_col)
                    },
                    |last| Span {
                        col: last.span.end_col,
                        ..last.span
                    },
                );
                out.push(Token {
                    kind: TokenKind::Newline,
                    span,
                    raw_idx: None,
                });
            }
        }

        let was_continued = *continued;
        *continued = false;
        if delims.is_empty() && !was_continued {
            let indent_span = Span {
                source_id: origin.source_id,
                ..Span::point(line_no, first_col)
            };
            if has_tab {
                return Err(LexError {
                    id: "syntax-tab-indent",
                    message: "indent with spaces, not tabs".into(),
                    span: indent_span,
                });
            }
            let current = *indents.last().unwrap();
            if indent_bytes > current {
                indents.push(indent_bytes);
                out.push(Token {
                    kind: TokenKind::Indent,
                    span: indent_span,
                    raw_idx: None,
                });
            } else {
                let mut popped = 0;
                while indent_bytes < *indents.last().unwrap() {
                    indents.pop();
                    popped += 1;
                    out.push(Token {
                        kind: TokenKind::Dedent,
                        span: indent_span,
                        raw_idx: None,
                    });
                }
                if popped == 1
                    && indent_bytes > *indents.last().unwrap()
                    && Self::attributes_only(&out[..out.len() - 1])
                {
                    out.pop();
                    indents.push(indent_bytes);
                }
                if indent_bytes != *indents.last().unwrap() {
                    return Err(LexError {
                        id: "syntax-bad-dedent",
                        message: "indentation does not match any enclosing level".into(),
                        span: indent_span,
                    });
                }
            }
        }

        let span_of = |rt: RawToken| Span {
            line: line_no,
            col: rt.col + col_offset,
            end_col: rt.col + col_offset + (rt.end - rt.start),
            source_id: origin.source_id,
            expression: None,
        };

        for (offset, &rt) in line_raw[code_start..code_end].iter().enumerate() {
            let raw_idx = (base_idx + code_start + offset) as u32;
            match rt.kind {
                RawKind::Bom => {
                    return Err(LexError {
                        id: "syntax-unexpected-char",
                        message: "unexpected `\u{feff}`".into(),
                        span: span_of(rt),
                    });
                }
                RawKind::Whitespace | RawKind::Newline => continue,
                RawKind::Comment => break,
                RawKind::Slashdash => {
                    out.push(Token {
                        kind: TokenKind::Punct("/-"),
                        span: span_of(rt),
                        raw_idx: Some(raw_idx),
                    });
                }
                RawKind::Ident => {
                    out.push(Token {
                        kind: TokenKind::Ident(rt.text(src).to_string()),
                        span: span_of(rt),
                        raw_idx: Some(raw_idx),
                    });
                }
                RawKind::Number => {
                    let text = rt.text(src);
                    let span = span_of(rt);
                    let n = Self::parse_number_literal(text, span, out)?;
                    out.push(Token {
                        kind: TokenKind::Number(n),
                        span,
                        raw_idx: Some(raw_idx),
                    });
                }
                RawKind::UnitNumber => {
                    let text = rt.text(src);
                    let span = span_of(rt);
                    let (num_part, unit) = split_unit_number(text).expect("valid unit number");
                    let n = Self::parse_number_literal(num_part, span, out)?;
                    out.push(Token {
                        kind: TokenKind::Unit(n, unit),
                        span,
                        raw_idx: Some(raw_idx),
                    });
                }
                RawKind::Str => {
                    let raw_text = rt.text(src);
                    let text = if raw_text.ends_with('"') && raw_text.len() >= 2 {
                        raw_text
                    } else {
                        raw_text.trim_end()
                    };
                    let span = span_of(rt);
                    let (s, _) = Self::string(text, 0, '"', span)?;
                    out.push(Token {
                        kind: TokenKind::Str(s),
                        span,
                        raw_idx: Some(raw_idx),
                    });
                }
                RawKind::Template => {
                    let text = rt.text(src);
                    let span = span_of(rt);
                    if text.len() < 2 || !text.ends_with('`') {
                        return Err(LexError {
                            id: "syntax-unterminated-template",
                            message: "template string never closes".into(),
                            span,
                        });
                    }
                    // Verify closing backtick wasn't escaped or inside `${...}`.
                    let closed = template_literal_end(text, 0) == Some(text.len() - 1);
                    if !closed {
                        return Err(LexError {
                            id: "syntax-unterminated-template",
                            message: "template string never closes".into(),
                            span,
                        });
                    }
                    out.push(Token {
                        kind: TokenKind::Template(text[1..text.len() - 1].to_string()),
                        span,
                        raw_idx: Some(raw_idx),
                    });
                }
                RawKind::HexColor => {
                    let text = rt.text(src);
                    let span = span_of(rt);
                    let body = &text[1..];
                    // Slate `tag#id` shorthand: `#id` directly touching a preceding identifier
                    // token emits a `Punct("#")` + `Ident(id)` pair so `button#save(...)` parses
                    // cleanly while standalone `#rrggbb` remains a hex color literal (`LLP 1248` D1).
                    let touching_prev_ident = out.last().is_some_and(|prev| {
                        matches!(prev.kind, TokenKind::Ident(_))
                            && prev.span.line == span.line
                            && prev.span.end_col == span.col
                    });
                    if touching_prev_ident
                        && !body.is_empty()
                        && body
                            .as_bytes()
                            .first()
                            .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
                    {
                        let hash_span = Span {
                            end_col: span.col + 1,
                            ..span
                        };
                        let id_span = Span {
                            col: span.col + 1,
                            ..span
                        };
                        out.push(Token {
                            kind: TokenKind::Punct("#"),
                            span: hash_span,
                            raw_idx: Some(raw_idx),
                        });
                        out.push(Token {
                            kind: TokenKind::Ident(body.to_string()),
                            span: id_span,
                            raw_idx: Some(raw_idx),
                        });
                    } else {
                        let valid = matches!(body.len(), 3 | 4 | 6 | 8)
                            && body.bytes().all(|b| b.is_ascii_hexdigit());
                        if !valid {
                            return Err(LexError {
                                id: "syntax-unexpected-char",
                                message: "unexpected `#`: a hex color is `#` and 3, 4, 6 or 8 hex digits (`#1f9d62`), and a comment starts with `//`".into(),
                                span: Span {
                                    end_col: span.col + 1,
                                    ..span
                                },
                            });
                        }
                        out.push(Token {
                            kind: TokenKind::Str(text.to_string()),
                            span,
                            raw_idx: Some(raw_idx),
                        });
                    }
                }
                RawKind::Punct => {
                    let text = rt.text(src);
                    let op = OPERATORS
                        .iter()
                        .copied()
                        .find(|&p| p == text)
                        .expect("raw punct is an operator");
                    match op {
                        "(" => delims.push(Delim::Paren),
                        "[" => delims.push(Delim::Bracket),
                        "{" => delims.push(Delim::Brace),
                        ")" => pop_delim(delims, Delim::Paren),
                        "]" => pop_delim(delims, Delim::Bracket),
                        "}" => pop_delim(delims, Delim::Brace),
                        _ => {}
                    }
                    out.push(Token {
                        kind: TokenKind::Punct(op),
                        span: span_of(rt),
                        raw_idx: Some(raw_idx),
                    });
                }
                RawKind::Error => {
                    let text = rt.text(src);
                    let c = text.chars().next().unwrap_or('?');
                    return Err(LexError {
                        id: "syntax-unexpected-char",
                        message: format!("unexpected `{c}`"),
                        span: span_of(rt),
                    });
                }
            }
        }

        // Preserve Newline at top level AND directly inside `{ ... }`,
        // suppressing inside `(...)` / `[...]` or after a trailing binary continuation operator (`LLP 1254.000` D2).
        let in_paren_or_bracket = delims
            .iter()
            .any(|d| matches!(d, Delim::Paren | Delim::Bracket));
        let trailing_op = !in_paren_or_bracket
            && delims.is_empty()
            && matches!(
                out.last().map(|t| &t.kind),
                Some(TokenKind::Punct(op)) if CONTINUATION_OPERATORS.contains(op)
            );
        if trailing_op {
            *continued = true;
        } else if !in_paren_or_bracket {
            let eol_col = line_raw[code_end - 1].col
                + col_offset
                + (line_raw[code_end - 1].end - line_raw[code_end - 1].start);
            out.push(Token {
                kind: TokenKind::Newline,
                span: Span {
                    source_id: origin.source_id,
                    ..Span::point(line_no, eol_col)
                },
                raw_idx: None,
            });
        }
        Ok(())
    }

    fn parse_number_literal(text: &str, span: Span, out: &[Token]) -> Result<f64, LexError> {
        let int_len = text.bytes().take_while(u8::is_ascii_digit).count();
        if text.starts_with('0') && int_len > 1 {
            let line_start = out
                .iter()
                .rposition(|t| {
                    matches!(
                        t.kind,
                        TokenKind::Newline | TokenKind::Indent | TokenKind::Dedent
                    )
                })
                .map_or(0, |i| i + 1);
            let midi_bytes = match &out[line_start..] {
                [Token {
                    kind: TokenKind::Ident(op),
                    ..
                }, Token {
                    kind: TokenKind::Ident(midi),
                    ..
                }, rest @ ..]
                    if midi == "midi" && matches!(op.as_str(), "tap" | "expect") =>
                {
                    rest.iter().any(|t| matches!(t.kind, TokenKind::Str(_)))
                        && !rest.iter().any(
                            |t| matches!(&t.kind, TokenKind::Ident(s) if s == "at" || s == "clock"),
                        )
                }
                _ => false,
            };
            if !midi_bytes {
                return Err(LexError {
                    id: "syntax-bad-number",
                    message: "a decimal number cannot have leading zeroes; write the decimal value without leading zeroes (10 for decimal ten, 8 for octal 010)".into(),
                    span: Span {
                        end_col: span.col,
                        ..span
                    },
                });
            }
        }
        text.parse()
            .ok()
            .filter(|n: &f64| n.is_finite())
            .ok_or_else(|| {
                let shown = match text.get(..24) {
                    Some(head) if text.len() > 24 => format!("{head}…"),
                    _ => text.to_string(),
                };
                LexError {
                    id: "syntax-bad-number",
                    message: format!(
                        "`{shown}` is too large for a number, whose largest is about 1.8e308"
                    ),
                    span: Span {
                        end_col: span.col,
                        ..span
                    },
                }
            })
    }

    fn string(
        text: &str,
        start: usize,
        quote: char,
        span: Span,
    ) -> Result<(String, usize), LexError> {
        let bytes = text.as_bytes();
        let quote_byte = quote as u8;
        let body_start = start + 1;
        // Fast path: scan raw bytes for the closing quote or backslash; copy the
        // entire unescaped slice in one allocation instead of char-by-char pushing.
        let mut scan = body_start;
        while scan < bytes.len() {
            let b = bytes[scan];
            if b == quote_byte {
                return Ok((text[body_start..scan].to_owned(), scan + 1));
            }
            if b == b'\\' {
                break;
            }
            scan += 1;
        }
        let mut out = String::with_capacity(text.len().saturating_sub(body_start));
        out.push_str(&text[body_start..scan]);
        let mut pos = scan;
        while pos < bytes.len() {
            let b = bytes[pos];
            if b == b'\\' {
                let (decoded, len) = escape(&text[pos + 1..]).map_err(|message| LexError {
                    id: "syntax-bad-escape",
                    message,
                    span,
                })?;
                out.push(decoded);
                pos += 1 + len;
            } else if b == quote_byte {
                return Ok((out, pos + 1));
            } else {
                let seg_start = pos;
                pos += 1;
                while pos < bytes.len() && bytes[pos] != b'\\' && bytes[pos] != quote_byte {
                    pos += 1;
                }
                out.push_str(&text[seg_start..pos]);
            }
        }
        Err(LexError {
            id: "syntax-unterminated-string",
            message: "string never closes".into(),
            span,
        })
    }
}

fn pop_delim(delims: &mut Vec<Delim>, target: Delim) {
    if let Some(i) = delims.iter().rposition(|&d| d == target) {
        delims.truncate(i);
    } else {
        delims.pop();
    }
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

#[derive(Clone, Copy)]
enum Nest {
    Template,
    Expr(usize),
}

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
