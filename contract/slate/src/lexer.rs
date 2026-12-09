//! Contract Slate 2-space indentation lexer (`LLP 1225.000` D1, `LLP 1230.000` D1/D3).

use crate::cst::{ByteEdit, CstSink, SlateDiag, Token, TokenKind};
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
    let mut prev_ended_with_colon = false;

    macro_rules! push_trivia {
        ($kind:expr, $start:expr, $end:expr) => {
            if ($end) > ($start) {
                if let Some(s) = sink.as_deref_mut() {
                    s.tokens.push((
                        $kind,
                        src[$start..$end].to_string(),
                        Span::new(module, ($start) as u32, ($end) as u32),
                    ));
                }
            }
        };
    }

    macro_rules! push_tok {
        ($kind:expr, $text:expr, $start:expr, $end:expr, $sp:expr $(,)?) => {{
            let kind: TokenKind = $kind;
            let text: String = $text;
            let start: usize = $start;
            let end: usize = $end;
            let sp: bool = $sp;
            let span = Span::new(module, start as u32, end as u32);
            if let Some(s) = sink.as_deref_mut() {
                if !matches!(
                    kind,
                    TokenKind::Indent | TokenKind::Dedent | TokenKind::Newline | TokenKind::Eof
                ) {
                    let raw = src.get(start..end).unwrap_or(&text).to_string();
                    s.tokens.push((kind, raw, span));
                }
            }
            if !matches!(
                kind,
                TokenKind::Indent | TokenKind::Dedent | TokenKind::Newline | TokenKind::Eof
            ) {
                prev_ended_with_colon = kind == TokenKind::Colon;
            }
            out.push(Token {
                kind,
                text,
                span,
                spaced: sp,
            });
        }};
    }

    while i < len {
        if at_line_start {
            let line_start = i;
            let mut spaces = 0usize;
            let mut tabs = 0usize;
            while i < len && (bytes[i] == b' ' || bytes[i] == b'\t') {
                if bytes[i] == b'\t' {
                    tabs += 1;
                } else {
                    spaces += 1;
                }
                i += 1;
            }
            push_trivia!(TokenKind::TriviaSpace, line_start, i);

            // Blank line or comment-only line does not alter indentation.
            if i >= len || bytes[i] == b'\n' || bytes[i] == b'\r' {
                let nl_start = i;
                if i < len && bytes[i] == b'\r' {
                    i += 1;
                }
                if i < len && bytes[i] == b'\n' {
                    i += 1;
                }
                push_trivia!(TokenKind::TriviaNewline, nl_start, i);
                continue;
            }
            if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'/' {
                let c_start = i;
                while i < len && bytes[i] != b'\n' && bytes[i] != b'\r' {
                    i += 1;
                }
                push_trivia!(TokenKind::TriviaComment, c_start, i);
                let nl_start = i;
                if i < len && bytes[i] == b'\r' {
                    i += 1;
                }
                if i < len && bytes[i] == b'\n' {
                    i += 1;
                }
                push_trivia!(TokenKind::TriviaNewline, nl_start, i);
                continue;
            }
            if bytes[i] == b'#' && bracket_depth == 0 {
                let hash_pos = i;
                diags.push(
                    SlateDiag::new(
                        "S002",
                        "comments in Contract Slate use `//`, not `#`",
                        Span::new(module, hash_pos as u32, (hash_pos + 1) as u32),
                    )
                    .with_fix("replace `#` with `//`")
                    .with_machine_fix(
                        "Replace `#` comment with `//`",
                        hash_pos as u32,
                        (hash_pos + 1) as u32,
                        "//",
                    ),
                );
                while i < len && bytes[i] != b'\n' && bytes[i] != b'\r' {
                    i += 1;
                }
                push_trivia!(TokenKind::TriviaComment, hash_pos, i);
                let nl_start = i;
                if i < len && bytes[i] == b'\r' {
                    i += 1;
                }
                if i < len && bytes[i] == b'\n' {
                    i += 1;
                }
                push_trivia!(TokenKind::TriviaNewline, nl_start, i);
                continue;
            }
            if bracket_depth == 0 {
                let cur = *indents.last().unwrap();
                if tabs > 0 {
                    let expanded = spaces + tabs * 2;
                    let replacement = " ".repeat(expanded);
                    diags.push(
                        SlateDiag::new(
                            "S001",
                            "tabs are forbidden in indentation; use 2 ASCII spaces per level",
                            Span::new(module, line_start as u32, i as u32),
                        )
                        .with_fix("replace each tab with 2 ASCII spaces")
                        .with_machine_fix(
                            "Replace tabs with 2-space indentation",
                            line_start as u32,
                            i as u32,
                            replacement,
                        ),
                    );
                    // Recover indent stack so `parse_module_recovering` keeps parsing.
                    if expanded > cur {
                        indents.push(expanded);
                        push_tok!(TokenKind::Indent, String::new(), line_start, i, false);
                    } else if expanded < cur {
                        while indents.len() > 1 && *indents.last().unwrap() > expanded {
                            indents.pop();
                            push_tok!(TokenKind::Dedent, String::new(), line_start, i, false);
                        }
                    }
                } else if spaces % 2 != 0 {
                    let mut diag = SlateDiag::new(
                        "S001",
                        format!("odd indentation ({spaces} spaces); use 2 ASCII spaces per level"),
                        Span::new(module, line_start as u32, i as u32),
                    );
                    if prev_ended_with_colon && spaces > cur && spaces <= cur + 3 {
                        let target = cur + 2;
                        diag = diag
                            .with_fix(format!("indent to {target} spaces"))
                            .with_machine_fix(
                                format!("Snap indentation to {target} spaces"),
                                line_start as u32,
                                i as u32,
                                " ".repeat(target),
                            );
                        indents.push(target);
                        push_tok!(TokenKind::Indent, String::new(), line_start, i, false);
                    } else {
                        let snapped = nearest_open_column(&indents, spaces);
                        diag = diag
                            .with_fix(format!("align indentation to {snapped} spaces"))
                            .with_possible_fix(
                                format!("Align indentation to {snapped} spaces"),
                                line_start as u32,
                                i as u32,
                                " ".repeat(snapped),
                            );
                        if spaces > cur {
                            indents.push(spaces + 1);
                            push_tok!(TokenKind::Indent, String::new(), line_start, i, false);
                        } else if spaces < cur {
                            while indents.len() > 1 && *indents.last().unwrap() > snapped {
                                indents.pop();
                                push_tok!(TokenKind::Dedent, String::new(), line_start, i, false);
                            }
                        }
                    }
                    diags.push(diag);
                } else if spaces > cur {
                    if spaces != cur + 2 {
                        let shift = spaces - (cur + 2);
                        let mut diag = SlateDiag::new(
                            "S001",
                            format!(
                                "indentation jumped from {cur} to {spaces} spaces; indent by 2 spaces"
                            ),
                            Span::new(module, line_start as u32, i as u32),
                        )
                        .with_fix(format!("shift wrapped block left by {shift} spaces"));
                        if prev_ended_with_colon {
                            let (edits, all_clean) =
                                collect_wrapped_subtree_shift_edits(src, line_start, spaces, shift);
                            if !edits.is_empty() {
                                if all_clean {
                                    diag = diag.with_machine_edits(
                                        format!("Realign wrapped block left by {shift} spaces"),
                                        edits,
                                    );
                                } else {
                                    diag = diag.with_possible_edits(
                                        format!("Realign wrapped block left by {shift} spaces"),
                                        edits,
                                    );
                                }
                            }
                        }
                        diags.push(diag);
                    }
                    indents.push(spaces);
                    push_tok!(TokenKind::Indent, String::new(), line_start, i, false);
                } else if spaces < cur {
                    while indents.len() > 1 && *indents.last().unwrap() > spaces {
                        indents.pop();
                        push_tok!(TokenKind::Dedent, String::new(), line_start, i, false);
                    }
                    if *indents.last().unwrap() != spaces {
                        let nearest = nearest_open_column(&indents, spaces);
                        diags.push(
                            SlateDiag::new(
                                "S001",
                                format!("dedent to column {spaces} does not match any open block"),
                                Span::new(module, line_start as u32, i as u32),
                            )
                            .with_fix(format!("align dedent to column {nearest}"))
                            .with_possible_fix(
                                format!("Align dedent to open block column {nearest}"),
                                line_start as u32,
                                i as u32,
                                " ".repeat(nearest),
                            ),
                        );
                    }
                }
            }
            at_line_start = false;
            spaced = false;
            continue;
        }

        let b = bytes[i];
        if b == b' ' || b == b'\t' {
            let ws_start = i;
            while i < len && (bytes[i] == b' ' || bytes[i] == b'\t') {
                i += 1;
            }
            push_trivia!(TokenKind::TriviaSpace, ws_start, i);
            spaced = true;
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
            push_trivia!(TokenKind::TriviaNewline, start, i);
            if bracket_depth == 0 {
                push_tok!(TokenKind::Newline, "\n".into(), start, i, false);
            }
            at_line_start = true;
            spaced = false;
            continue;
        }
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            let c_start = i;
            while i < len && bytes[i] != b'\n' && bytes[i] != b'\r' {
                i += 1;
            }
            push_trivia!(TokenKind::TriviaComment, c_start, i);
            continue;
        }
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'-' {
            push_tok!(TokenKind::SlashDash, "/-".into(), i, i + 2, spaced);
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
            push_tok!(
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
            push_trivia!(TokenKind::TriviaSpace, i, i + 1);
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
                    let dollar = i as u32;
                    diags.push(
                        SlateDiag::new(
                            "S009",
                            "unescaped `${` in string literal; Contract Slate uses `{expr}` interpolation",
                            Span::new(module, dollar, dollar + 2),
                        )
                        .with_fix("replace `${expr}` with `{expr}` or escape as `\\${`")
                        .with_possible_fix(
                            "Interpolate as `{expr}` (remove `$`)",
                            dollar,
                            dollar + 1,
                            "",
                        )
                        .with_possible_fix(
                            "Escape literal `$` as `\\${`",
                            dollar,
                            dollar,
                            "\\",
                        ),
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
            push_tok!(TokenKind::Str, buf, start, i, spaced);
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
            push_tok!(TokenKind::HashWord, word, start, i, spaced);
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
                let stripped = text.trim_start_matches('0');
                let clean = if stripped.is_empty() { "0" } else { stripped };
                diags.push(
                    SlateDiag::new(
                        "S004",
                        format!("leading-zero integer literal `{text}` is refused"),
                        Span::new(module, start as u32, num_end as u32),
                    )
                    .with_fix("remove leading zeros")
                    .with_machine_fix(
                        format!("Replace `{text}` with `{clean}`"),
                        start as u32,
                        num_end as u32,
                        clean,
                    ),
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
                push_tok!(TokenKind::UnitLit, full, start, i, spaced);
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
                push_tok!(
                    TokenKind::UnitLit,
                    src[start..i].to_string(),
                    start,
                    i,
                    spaced,
                );
                spaced = false;
                continue;
            }
            push_tok!(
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
            push_tok!(TokenKind::Ident, text, start, i, spaced);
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
            let recovered = if b == b'=' {
                TokenKind::EqEq
            } else {
                TokenKind::BangEq
            };
            diags.push(
                SlateDiag::new(
                    "S005",
                    format!(
                        "operator `{}=` is refused in Contract Slate; use `{replacement}`",
                        &src[i..i + 2]
                    ),
                    Span::new(module, i as u32, (i + 3) as u32),
                )
                .with_fix(format!("replace with `{replacement}`"))
                .with_machine_fix(
                    format!("Replace `{}` with `{replacement}`", &src[i..i + 3]),
                    i as u32,
                    (i + 3) as u32,
                    replacement,
                ),
            );
            push_tok!(recovered, replacement.into(), i, i + 3, spaced);
            i += 3;
            spaced = false;
            continue;
        }
        if (b == b'+' && next == Some(b'+')) || (b == b'-' && next == Some(b'-')) {
            push_trivia!(TokenKind::TriviaSpace, i, i + 2);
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
            push_tok!(kind, text.into(), i, i + 2, spaced);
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
            push_tok!(kind, (b as char).to_string(), i, i + 1, spaced);
        } else if matches!(b, b';' | b'$' | b'~' | b'@' | b'`' | b'\\') {
            push_trivia!(TokenKind::TriviaSpace, i, i + 1);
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
            let ch = src[i..].chars().next().unwrap();
            let end = i + ch.len_utf8();
            push_trivia!(TokenKind::TriviaSpace, i, end);
            diags.push(SlateDiag::new(
                "S006",
                format!("unexpected character `{ch}`"),
                Span::new(module, i as u32, end as u32),
            ));
            i = end;
            spaced = false;
            continue;
        }
        i += 1;
        spaced = false;
    }

    while indents.len() > 1 {
        indents.pop();
        out.push(Token {
            kind: TokenKind::Dedent,
            text: String::new(),
            span: Span::new(module, len as u32, len as u32),
            spaced: false,
        });
    }
    out.push(Token {
        kind: TokenKind::Eof,
        text: String::new(),
        span: Span::new(module, len as u32, len as u32),
        spaced: false,
    });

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

fn nearest_open_column(indents: &[usize], spaces: usize) -> usize {
    indents
        .iter()
        .copied()
        .min_by_key(|&c| c.abs_diff(spaces))
        .unwrap_or(0)
}

/// Scan a contiguous over-indented subtree starting at `first_line_start` (with indent `min_indent`)
/// and return byte edits shifting each non-blank line in the subtree left by `shift` spaces.
/// Returns `(edits, all_clean)` where `all_clean` is true iff every non-blank, non-comment line
/// in the subtree has no tabs and even indentation `>= min_indent`.
fn collect_wrapped_subtree_shift_edits(
    src: &str,
    first_line_start: usize,
    min_indent: usize,
    shift: usize,
) -> (Vec<ByteEdit>, bool) {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut edits = Vec::new();
    let mut all_clean = shift > 0 && shift % 2 == 0;
    let mut pos = first_line_start;

    while pos < len {
        let ls = pos;
        let mut sp = 0usize;
        let mut has_tab = false;
        while pos < len && (bytes[pos] == b' ' || bytes[pos] == b'\t') {
            if bytes[pos] == b'\t' {
                has_tab = true;
            } else {
                sp += 1;
            }
            pos += 1;
        }
        let line_end = src[pos..].find('\n').map_or(len, |rel| pos + rel + 1);
        let is_blank = pos >= len || bytes[pos] == b'\n' || bytes[pos] == b'\r';
        let is_comment = pos + 1 < len && bytes[pos] == b'/' && bytes[pos + 1] == b'/';
        if is_blank {
            pos = line_end;
            continue;
        }
        if !has_tab && sp < min_indent {
            break;
        }
        if has_tab || (!is_comment && sp % 2 != 0) {
            all_clean = false;
        }
        if !has_tab && sp >= shift {
            edits.push(ByteEdit {
                start: ls as u32,
                end: (ls + shift) as u32,
                text: String::new(),
            });
        }
        pos = line_end;
    }

    (edits, all_clean)
}
