//! Contract Slate 2-space indentation lexer (`LLP 1225.000` D1).

use crate::cst::{CstSink, SlateDiag, Token, TokenKind};
use crate::props_table::is_known_unit;
use contract_hir_api::{ModuleId, Span};

pub(crate) fn lex(
    module: ModuleId,
    src: &str,
    sink: &mut Option<&mut CstSink>,
    diags: &mut Vec<SlateDiag>,
) -> Vec<Token> {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut out = Vec::new();
    let mut indents: Vec<usize> = vec![0];
    let mut bracket_depth: usize = 0;
    let mut i = 0usize;
    let mut at_line_start = true;
    let mut spaced = false;

    let mut push_tok = |kind: TokenKind, text: String, start: usize, end: usize, sp: bool| {
        let span = Span::new(module, start as u32, end as u32);
        if let Some(s) = sink.as_deref_mut() {
            s.tokens.push((kind, text.clone(), span));
        }
        out.push(Token {
            kind,
            text,
            span,
            spaced: sp,
        });
    };

    while i < len {
        if at_line_start {
            let line_start = i;
            let mut spaces = 0usize;
            let mut saw_tab = false;
            while i < len && (bytes[i] == b' ' || bytes[i] == b'\t') {
                if bytes[i] == b'\t' {
                    saw_tab = true;
                } else {
                    spaces += 1;
                }
                i += 1;
            }
            // Blank line or comment-only line does not alter indentation.
            if i >= len || bytes[i] == b'\n' || bytes[i] == b'\r' {
                if i < len && bytes[i] == b'\r' {
                    i += 1;
                }
                if i < len && bytes[i] == b'\n' {
                    i += 1;
                }
                continue;
            }
            if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'/' {
                while i < len && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            if bytes[i] == b'#' && bracket_depth == 0 {
                diags.push(
                    SlateDiag::new(
                        "S002",
                        "comments in Contract Slate use `//`, not `#`",
                        Span::new(module, i as u32, (i + 1) as u32),
                    )
                    .with_fix("replace `#` with `//`"),
                );
                while i < len && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            if bracket_depth == 0 {
                if saw_tab {
                    diags.push(SlateDiag::new(
                        "S001",
                        "tabs are forbidden in indentation; use 2 ASCII spaces per level",
                        Span::new(module, line_start as u32, i as u32),
                    ));
                } else if spaces % 2 != 0 {
                    diags.push(SlateDiag::new(
                        "S001",
                        format!("odd indentation ({spaces} spaces); use 2 ASCII spaces per level"),
                        Span::new(module, line_start as u32, i as u32),
                    ));
                } else {
                    let cur = *indents.last().unwrap();
                    if spaces > cur {
                        if spaces != cur + 2 {
                            diags.push(SlateDiag::new(
                                "S001",
                                format!("indentation jumped from {cur} to {spaces} spaces; indent by 2 spaces"),
                                Span::new(module, line_start as u32, i as u32),
                            ));
                        }
                        indents.push(spaces);
                        push_tok(TokenKind::Indent, String::new(), line_start, i, false);
                    } else if spaces < cur {
                        while indents.len() > 1 && *indents.last().unwrap() > spaces {
                            indents.pop();
                            push_tok(TokenKind::Dedent, String::new(), line_start, i, false);
                        }
                        if *indents.last().unwrap() != spaces {
                            diags.push(SlateDiag::new(
                                "S001",
                                format!("dedent to column {spaces} does not match any open block"),
                                Span::new(module, line_start as u32, i as u32),
                            ));
                        }
                    }
                }
            }
            at_line_start = false;
            spaced = false;
            continue;
        }

        let b = bytes[i];
        if b == b' ' || b == b'\t' {
            spaced = true;
            i += 1;
            continue;
        }
        if b == b'\r' || b == b'\n' {
            let start = i;
            if b == b'\r' {
                i += 1;
            }
            if i < len && bytes[i] == b'\n' {
                i += 1;
            }
            if bracket_depth == 0 {
                push_tok(TokenKind::Newline, "\n".into(), start, i, false);
            }
            at_line_start = true;
            spaced = false;
            continue;
        }
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'-' {
            push_tok(TokenKind::SlashDash, "/-".into(), i, i + 2, spaced);
            i += 2;
            spaced = false;
            continue;
        }
        if b == b'@' && i + 1 < len && bytes[i + 1].is_ascii_digit() {
            let start = i;
            i += 1;
            while i < len && bytes[i].is_ascii_digit() {
                i += 1;
            }
            push_tok(
                TokenKind::FieldNum,
                src[start + 1..i].into(),
                start,
                i,
                spaced,
            );
            spaced = false;
            continue;
        }
        if matches!(b, b'@' | b'$' | b'~' | b'^' | b'`' | b'\\') {
            diags.push(SlateDiag::new(
                "S008",
                format!(
                    "reserved punctuation `{}` is not valid in Contract Slate",
                    b as char
                ),
                Span::new(module, i as u32, (i + 1) as u32),
            ));
            i += 1;
            spaced = false;
            continue;
        }
        if b == b'"' {
            let start = i;
            i += 1;
            let mut buf = String::new();
            let mut closed = false;
            while i < len {
                let c = bytes[i];
                if c == b'\\' && i + 1 < len {
                    let next = bytes[i + 1];
                    match next {
                        b'"' => buf.push('"'),
                        b'\\' => buf.push('\\'),
                        b'n' => buf.push('\n'),
                        b't' => buf.push('\t'),
                        b'r' => buf.push('\r'),
                        b'$' => buf.push('$'),
                        b'{' => buf.push_str("\\{"),
                        b'}' => buf.push_str("\\}"),
                        other => {
                            diags.push(
                                SlateDiag::new(
                                    "S003",
                                    format!(
                                        "unknown string escape `\\{}` in Contract Slate",
                                        other as char
                                    ),
                                    Span::new(module, i as u32, (i + 2) as u32),
                                )
                                .with_fix(format!(
                                    "use a valid escape (`\\n`, `\\t`, `\\r`, `\\\"`, `\\\\`, `\\{{`, `\\}}`) or escape the backslash as `\\\\{}`",
                                    other as char
                                )),
                            );
                            buf.push(other as char);
                        }
                    }
                    i += 2;
                    continue;
                }
                if c == b'$' && i + 1 < len && bytes[i + 1] == b'{' {
                    diags.push(
                        SlateDiag::new(
                            "S009",
                            "unescaped `${` in string literal; Contract Slate uses `{expr}` interpolation",
                            Span::new(module, i as u32, (i + 2) as u32),
                        )
                        .with_fix("replace `${expr}` with `{expr}` or escape as `\\${`"),
                    );
                    i += 2;
                    continue;
                }
                if c == b'"' {
                    i += 1;
                    closed = true;
                    break;
                }
                let ch = src[i..].chars().next().unwrap();
                buf.push(ch);
                i += ch.len_utf8();
            }
            if !closed {
                diags.push(SlateDiag::new(
                    "S003",
                    "unterminated string literal",
                    Span::new(module, start as u32, i as u32),
                ));
            }
            push_tok(TokenKind::Str, buf, start, i, spaced);
            spaced = false;
            continue;
        }
        if b == b'#' {
            let start = i;
            i += 1;
            while i < len
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'-')
            {
                i += 1;
            }
            let word = src[start + 1..i].to_string();
            push_tok(TokenKind::HashWord, word, start, i, spaced);
            spaced = false;
            continue;
        }
        if b.is_ascii_digit() {
            let start = i;
            while i < len && bytes[i].is_ascii_digit() {
                i += 1;
            }
            let mut is_float = false;
            if i < len && bytes[i] == b'.' && i + 1 < len && bytes[i + 1].is_ascii_digit() {
                is_float = true;
                i += 1;
                while i < len && bytes[i].is_ascii_digit() {
                    i += 1;
                }
            }
            if i < len
                && matches!(bytes[i], b'e' | b'E')
                && (bytes.get(i + 1).is_some_and(|c| c.is_ascii_digit())
                    || (bytes.get(i + 1).is_some_and(|c| *c == b'+' || *c == b'-')
                        && bytes.get(i + 2).is_some_and(|c| c.is_ascii_digit())))
            {
                is_float = true;
                i += 1;
                if matches!(bytes[i], b'+' | b'-') {
                    i += 1;
                }
                while i < len && bytes[i].is_ascii_digit() {
                    i += 1;
                }
            }
            let num_end = i;
            let text = src[start..num_end].to_string();
            if !is_float && text.len() > 1 && text.starts_with('0') {
                diags.push(
                    SlateDiag::new(
                        "S004",
                        format!("leading-zero integer literal `{text}` is refused"),
                        Span::new(module, start as u32, num_end as u32),
                    )
                    .with_fix("remove leading zeros"),
                );
            }
            if i < len && bytes[i].is_ascii_alphabetic() {
                let unit_start = i;
                while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                let unit = &src[unit_start..i];
                let full = src[start..i].to_string();
                if !is_known_unit(unit) {
                    diags.push(
                        SlateDiag::new(
                            "S004",
                            format!("invalid numeric unit `{full}` (`{unit}` is not a valid unit)"),
                            Span::new(module, start as u32, i as u32),
                        )
                        .with_fix(
                            "use a valid unit (`px`, `rem`, `em`, `ms`, `s`, `deg`, `ch`, `lh`, `vh`, `vw`, `dvh`, `dvw`, `fr`, `%`) or insert whitespace",
                        ),
                    );
                }
                push_tok(TokenKind::UnitLit, full, start, i, spaced);
                spaced = false;
                continue;
            }
            if i < len
                && bytes[i] == b'%'
                && !bytes
                    .get(i + 1)
                    .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'(' || *c == b'_')
            {
                i += 1;
                push_tok(
                    TokenKind::UnitLit,
                    src[start..i].to_string(),
                    start,
                    i,
                    spaced,
                );
                spaced = false;
                continue;
            }
            push_tok(
                if is_float {
                    TokenKind::Float
                } else {
                    TokenKind::Int
                },
                text,
                start,
                num_end,
                spaced,
            );
            spaced = false;
            continue;
        }
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            while i < len
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'-')
            {
                // Hyphen is part of kebab-case CSS/HTML identifiers only when followed by ascii_alphabetic.
                if bytes[i] == b'-' && !(i + 1 < len && bytes[i + 1].is_ascii_alphabetic()) {
                    break;
                }
                i += 1;
            }
            let text = src[start..i].to_string();
            push_tok(TokenKind::Ident, text, start, i, spaced);
            spaced = false;
            continue;
        }

        // Three- and two-character operators and forbidden `++` / `--` / `===` / `!==`.
        let next = bytes.get(i + 1).copied();
        let next2 = bytes.get(i + 2).copied();
        if (b == b'=' && next == Some(b'=') && next2 == Some(b'='))
            || (b == b'!' && next == Some(b'=') && next2 == Some(b'='))
        {
            let replacement = if b == b'=' { "==" } else { "!=" };
            diags.push(
                SlateDiag::new(
                    "S005",
                    format!(
                        "operator `{}=` is refused in Contract Slate; use `{replacement}`",
                        &src[i..i + 2]
                    ),
                    Span::new(module, i as u32, (i + 3) as u32),
                )
                .with_fix(format!("replace with `{replacement}`")),
            );
            i += 3;
            spaced = false;
            continue;
        }
        if (b == b'+' && next == Some(b'+')) || (b == b'-' && next == Some(b'-')) {
            diags.push(
                SlateDiag::new(
                    "S005",
                    format!(
                        "operator `{}{}` is refused in Contract Slate",
                        b as char, b as char
                    ),
                    Span::new(module, i as u32, (i + 2) as u32),
                )
                .with_fix("use `x = x + 1` or `x = x - 1`"),
            );
            i += 2;
            spaced = false;
            continue;
        }
        let two = match (b, next) {
            (b'=', Some(b'=')) => Some((TokenKind::EqEq, "==")),
            (b'!', Some(b'=')) => Some((TokenKind::BangEq, "!=")),
            (b'<', Some(b'=')) => Some((TokenKind::Le, "<=")),
            (b'>', Some(b'=')) => Some((TokenKind::Ge, ">=")),
            (b'&', Some(b'&')) => Some((TokenKind::AmpAmp, "&&")),
            (b'|', Some(b'|')) => Some((TokenKind::PipePipe, "||")),
            (b'-', Some(b'>')) => Some((TokenKind::Arrow, "->")),
            (b'=', Some(b'>')) => Some((TokenKind::FatArrow, "=>")),
            (b'?', Some(b'?')) => Some((TokenKind::QuestionQuestion, "??")),
            (b'?', Some(b'.')) => Some((TokenKind::QuestionDot, "?.")),
            (b'.', Some(b'.')) => Some((TokenKind::DotDot, "..")),
            _ => None,
        };
        if let Some((kind, text)) = two {
            push_tok(kind, text.into(), i, i + 2, spaced);
            i += 2;
            spaced = false;
            continue;
        }

        let one = match b {
            b'(' => {
                bracket_depth += 1;
                Some(TokenKind::LParen)
            }
            b')' => {
                bracket_depth = bracket_depth.saturating_sub(1);
                Some(TokenKind::RParen)
            }
            b'[' => {
                bracket_depth += 1;
                Some(TokenKind::LBracket)
            }
            b']' => {
                bracket_depth = bracket_depth.saturating_sub(1);
                Some(TokenKind::RBracket)
            }
            b'{' => {
                bracket_depth += 1;
                Some(TokenKind::LBrace)
            }
            b'}' => {
                bracket_depth = bracket_depth.saturating_sub(1);
                Some(TokenKind::RBrace)
            }
            b':' => Some(TokenKind::Colon),
            b',' => Some(TokenKind::Comma),
            b'.' => Some(TokenKind::Dot),
            b'?' => Some(TokenKind::Question),
            b'=' => Some(TokenKind::Eq),
            b'<' => Some(TokenKind::Lt),
            b'>' => Some(TokenKind::Gt),
            b'+' => Some(TokenKind::Plus),
            b'-' => Some(TokenKind::Minus),
            b'*' => Some(TokenKind::Star),
            b'/' => Some(TokenKind::Slash),
            b'%' => Some(TokenKind::Percent),
            b'!' => Some(TokenKind::Bang),
            b'|' => Some(TokenKind::Pipe),
            _ => None,
        };
        if let Some(kind) = one {
            push_tok(kind, (b as char).to_string(), i, i + 1, spaced);
        } else if matches!(b, b';' | b'$' | b'~' | b'@' | b'`' | b'\\') {
            diags.push(
                SlateDiag::new(
                    "S008",
                    format!(
                        "reserved punctuation `{}` is not valid in Contract Slate",
                        b as char
                    ),
                    Span::new(module, i as u32, (i + 1) as u32),
                )
                .with_fix("remove reserved punctuation"),
            );
        } else {
            diags.push(SlateDiag::new(
                "S006",
                format!("unexpected character `{}`", b as char),
                Span::new(module, i as u32, (i + 1) as u32),
            ));
        }
        i += 1;
        spaced = false;
    }

    while indents.len() > 1 {
        indents.pop();
        push_tok(TokenKind::Dedent, String::new(), len, len, false);
    }
    push_tok(TokenKind::Eof, String::new(), len, len, false);
    drop(push_tok);

    // Refuse empty trailing `:` at EOF (`LLP 1229.001` D1.2).
    if let Some(last) = out.iter().rev().find(|t| {
        !matches!(
            t.kind,
            TokenKind::Newline | TokenKind::Dedent | TokenKind::Eof
        )
    }) {
        if last.kind == TokenKind::Colon {
            diags.push(
                SlateDiag::new(
                    "S001",
                    "block-opening `:` at end of file has no indented body",
                    last.span,
                )
                .with_fix("add a 2-space indented body after `:` or remove `:`"),
            );
        }
    }
    out
}
