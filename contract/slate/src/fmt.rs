//! Canonical, idempotent, AST-verified Contract Slate v1 token-stream formatter
//! (`LLP 1229.001` D2.1, `LLP 1231.000` D2, `exact fmt --check`).

use crate::cst::{parse_module, CstSink, SlateDiag, SlateModule, TokenKind};
use contract_hir_api::{ModuleId, Span};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Delim {
    Paren,
    Bracket,
    Brace,
}

struct LineTok<'a> {
    kind: TokenKind,
    text: &'a str,
    had_space_before: bool,
    is_generic_angle: bool,
    is_unary_minus: bool,
    is_ternary_q: bool,
    is_ternary_colon: bool,
    is_compact_eq: bool,
}

/// Format valid Contract Slate v1 source canonically from the lossless [`CstSink`]
/// token stream and verify that the formatted output re-parses with an identical
/// span-erased [`SlateModule`] AST and identical opaque raw blocks (`E_FMT_AST_DRIFT`, `P13`).
///
/// Guarantees strict idempotence: `format_slate(&format_slate(s)?)? == format_slate(s)?`.
pub fn format_slate(src: &str) -> Result<String, Vec<SlateDiag>> {
    // 1. Fail closed if input is not valid Slate v1, capturing lossless trivia + ternary marks.
    let mut sink = CstSink::default();
    let before = parse_module(ModuleId(0), src, Some(&mut sink))?;

    let opaque_ranges = collect_opaque_ranges(&before);
    let result = format_from_sink(src, &sink, &opaque_ranges);

    // 2. Fail closed if formatted output fails to parse or changes AST / opaque raw blocks / tokens.
    verify_formatted_ast(&before, src, &result)?;
    let normalized = src.replace("\r\n", "\n").replace('\r', "\n");
    if let Err(msg) = verify_token_equivalence(&normalized, &result) {
        return Err(vec![SlateDiag::new(
            "F001",
            format!("formatter token equivalence check failed: {msg}"),
            Span::default(),
        )]);
    }
    Ok(result)
}

/// Verify two Slate sources produce the exact same sequence of non-newline tokens and literals
/// (`LLP 1229.005` D5.4).
pub fn verify_token_equivalence(before: &str, after: &str) -> Result<(), String> {
    let mut d1 = Vec::new();
    let mut d2 = Vec::new();
    let mut s1 = None;
    let mut s2 = None;
    let t1: Vec<(TokenKind, String)> = crate::lexer::lex(ModuleId(0), before, &mut s1, &mut d1)
        .into_iter()
        .filter(|t| t.kind != TokenKind::Newline)
        .map(|t| (t.kind, t.text))
        .collect();
    let t2: Vec<(TokenKind, String)> = crate::lexer::lex(ModuleId(0), after, &mut s2, &mut d2)
        .into_iter()
        .filter(|t| t.kind != TokenKind::Newline)
        .map(|t| (t.kind, t.text))
        .collect();
    if !d1.is_empty() || !d2.is_empty() {
        return Err(format!("lex diagnostics: before={d1:?}, after={d2:?}"));
    }
    if t1.len() != t2.len() {
        return Err(format!(
            "token count mismatch: {} vs {}",
            t1.len(),
            t2.len()
        ));
    }
    for (idx, (a, b)) in t1.iter().zip(&t2).enumerate() {
        if a != b {
            return Err(format!("token {idx} diverged: {a:?} vs {b:?}"));
        }
    }
    Ok(())
}

/// Verify that `after_src` parses cleanly and preserves the exact span-erased
/// [`SlateModule`] AST and normalized opaque raw-block content of `before` (`before_src`),
/// failing closed with `E_FMT_AST_DRIFT` on any divergence (`LLP 1231.000` D2).
pub fn verify_formatted_ast(
    before: &SlateModule,
    before_src: &str,
    after_src: &str,
) -> Result<(), Vec<SlateDiag>> {
    let after = parse_module(ModuleId(0), after_src, None).map_err(|mut diags| {
        diags.insert(
            0,
            SlateDiag::new(
                "E_FMT_AST_DRIFT",
                "formatted Slate output failed re-parsing",
                Span::default(),
            ),
        );
        diags
    })?;
    if !before.ast_eq_ignoring_spans(&after, before_src, after_src) {
        return Err(vec![SlateDiag::new(
            "E_FMT_AST_DRIFT",
            "formatted Slate output diverged in AST or opaque raw-block content from input",
            Span::default(),
        )]);
    }
    Ok(())
}

fn collect_opaque_ranges(m: &SlateModule) -> Vec<(u32, u32)> {
    let mut ranges: Vec<(u32, u32)> = Vec::new();
    for t in &m.tests {
        if t.raw_span.end > t.raw_span.start {
            ranges.push((t.raw_span.start, t.raw_span.end));
        }
    }
    for p in &m.properties {
        if p.raw_span.end > p.raw_span.start {
            ranges.push((p.raw_span.start, p.raw_span.end));
        }
    }
    for s in &m.opaque_blocks {
        if s.end > s.start {
            ranges.push((s.start, s.end));
        }
    }
    ranges.sort_by_key(|&(s, e)| (s, e));
    ranges
}

fn format_from_sink(src: &str, sink: &CstSink, opaque_ranges: &[(u32, u32)]) -> String {
    // Split sink tokens into logical source lines on `TriviaNewline`.
    let mut raw_lines: Vec<&[(TokenKind, String, Span)]> = Vec::new();
    let mut start = 0usize;
    for (idx, (kind, _, _)) in sink.tokens.iter().enumerate() {
        if *kind == TokenKind::TriviaNewline {
            raw_lines.push(&sink.tokens[start..idx]);
            start = idx + 1;
        }
    }
    if start < sink.tokens.len() {
        raw_lines.push(&sink.tokens[start..]);
    }

    let mut out_lines: Vec<String> = Vec::new();
    let mut prev_blank = true;
    let mut delim_stack: Vec<Delim> = Vec::new();

    for tokens in raw_lines {
        if let Some((line_start, line_end)) = line_byte_bounds(tokens) {
            if is_in_opaque_range(line_start, line_end, tokens, opaque_ranges) {
                let raw_line = &src[line_start as usize..line_end as usize];
                let trimmed = raw_line.trim_end_matches([' ', '\t']);
                prev_blank = trimmed.is_empty();
                out_lines.push(trimmed.to_string());
                continue;
            }
        }

        // Check whether this line is blank (empty or only TriviaSpace).
        let first_non_ws = tokens
            .iter()
            .position(|(k, _, _)| *k != TokenKind::TriviaSpace);
        let Some(first_idx) = first_non_ws else {
            if !prev_blank {
                out_lines.push(String::new());
                prev_blank = true;
            }
            continue;
        };
        prev_blank = false;

        // Preserve validated leading indentation spaces.
        let indent: String = tokens[..first_idx]
            .iter()
            .map(|(_, t, _)| t.as_str())
            .collect();

        // Full-line `//` comment: preserve exact indent + comment body (trimmed of trailing spaces).
        if tokens[first_idx].0 == TokenKind::TriviaComment {
            let mut line = indent;
            line.push_str(tokens[first_idx].1.trim_end_matches([' ', '\t']));
            out_lines.push(line);
            continue;
        }

        // Separate optional trailing `//` comment on a code line.
        let mut end_idx = tokens.len();
        while end_idx > first_idx && tokens[end_idx - 1].0 == TokenKind::TriviaSpace {
            end_idx -= 1;
        }
        let trailing_comment =
            if end_idx > first_idx && tokens[end_idx - 1].0 == TokenKind::TriviaComment {
                end_idx -= 1;
                Some(tokens[end_idx].1.trim_end_matches([' ', '\t']))
            } else {
                None
            };
        while end_idx > first_idx && tokens[end_idx - 1].0 == TokenKind::TriviaSpace {
            end_idx -= 1;
        }

        let code_slice = &tokens[first_idx..end_idx];
        let formatted_code = format_code_tokens(code_slice, sink, &mut delim_stack);

        let mut line = indent;
        line.push_str(&formatted_code);
        if let Some(cmt) = trailing_comment {
            if !formatted_code.is_empty() {
                line.push(' ');
            }
            line.push_str(cmt);
        }
        out_lines.push(line);
    }

    while out_lines.last().is_some_and(|l| l.is_empty()) {
        out_lines.pop();
    }

    let mut result = out_lines.join("\n");
    if !result.is_empty() {
        result.push('\n');
    }
    result
}

fn line_byte_bounds(tokens: &[(TokenKind, String, Span)]) -> Option<(u32, u32)> {
    let first = tokens.first()?.2.start;
    let last = tokens.last()?.2.end;
    Some((first, last))
}

fn is_in_opaque_range(
    line_start: u32,
    line_end: u32,
    tokens: &[(TokenKind, String, Span)],
    opaque_ranges: &[(u32, u32)],
) -> bool {
    // Check if the line's first non-whitespace token lies inside an opaque block,
    // or if a blank line lies strictly inside an opaque block.
    let probe = tokens
        .iter()
        .find(|(k, _, _)| *k != TokenKind::TriviaSpace)
        .map(|(_, _, sp)| sp.start);
    for &(s, e) in opaque_ranges {
        if let Some(p) = probe {
            if p >= s && p < e {
                return true;
            }
        } else if line_start >= s && line_end <= e {
            return true;
        }
    }
    false
}

fn format_code_tokens(
    slice: &[(TokenKind, String, Span)],
    sink: &CstSink,
    delim_stack: &mut Vec<Delim>,
) -> String {
    let mut toks: Vec<LineTok<'_>> = Vec::with_capacity(slice.len());
    let mut saw_space = false;
    for (kind, text, span) in slice {
        if *kind == TokenKind::TriviaSpace {
            saw_space = true;
            continue;
        }
        toks.push(LineTok {
            kind: *kind,
            text: text.as_str(),
            had_space_before: saw_space,
            is_generic_angle: false,
            is_unary_minus: false,
            is_ternary_q: *kind == TokenKind::Question
                && sink.ternary_questions.contains(&span.start),
            is_ternary_colon: *kind == TokenKind::Colon
                && sink.ternary_colons.contains(&span.start),
            is_compact_eq: false,
        });
        saw_space = false;
    }

    if toks.is_empty() {
        return String::new();
    }

    // Pass 1: mark generic `<...>` angle brackets on this line.
    mark_generic_angles(&mut toks);

    // Pass 2: mark unary `-` and compact `=` while walking delimiter depth.
    let line_head_ident = (toks[0].kind == TokenKind::Ident).then_some(toks[0].text);
    let mut saw_str_before = false;
    let mut prev_kind: Option<TokenKind> = None;
    let mut prev_text: Option<&str> = None;
    let mut prev_is_generic_gt = false;

    for t in &mut toks {
        if t.kind == TokenKind::Minus {
            t.is_unary_minus = is_unary_minus_prev(prev_kind, prev_text, prev_is_generic_gt);
        }
        if t.kind == TokenKind::Eq {
            let in_paren = delim_stack.last() == Some(&Delim::Paren);
            let is_for_key = delim_stack.is_empty()
                && line_head_ident == Some("for")
                && prev_text == Some("key");
            let is_route_render =
                delim_stack.is_empty() && saw_str_before && prev_text == Some("render");
            t.is_compact_eq = in_paren || is_for_key || is_route_render;
        }

        match t.kind {
            TokenKind::LParen => delim_stack.push(Delim::Paren),
            TokenKind::RParen => {
                if delim_stack.last() == Some(&Delim::Paren) {
                    delim_stack.pop();
                }
            }
            TokenKind::LBracket => delim_stack.push(Delim::Bracket),
            TokenKind::RBracket => {
                if delim_stack.last() == Some(&Delim::Bracket) {
                    delim_stack.pop();
                }
            }
            TokenKind::LBrace => delim_stack.push(Delim::Brace),
            TokenKind::RBrace => {
                if delim_stack.last() == Some(&Delim::Brace) {
                    delim_stack.pop();
                }
            }
            TokenKind::Str => saw_str_before = true,
            _ => {}
        }
        prev_is_generic_gt = t.kind == TokenKind::Gt && t.is_generic_angle;
        prev_kind = Some(t.kind);
        prev_text = Some(t.text);
    }

    // Pass 3: emit tokens with canonical spacing.
    let mut out = String::new();
    for i in 0..toks.len() {
        if i > 0 && needs_space(&toks[i - 1], &toks[i]) {
            out.push(' ');
        }
        out.push_str(toks[i].text);
    }
    out
}

fn mark_generic_angles(toks: &mut [LineTok<'_>]) {
    let mut i = 0usize;
    while i < toks.len() {
        if toks[i].kind == TokenKind::Lt && i > 0 && is_generic_head(&toks[i - 1]) {
            if let Some(close) = find_matching_generic_gt(toks, i) {
                toks[i].is_generic_angle = true;
                toks[close].is_generic_angle = true;
                // Recursively mark nested generics inside `< ... >`.
                if close > i + 1 {
                    mark_generic_angles(&mut toks[i + 1..close]);
                }
                i = close + 1;
                continue;
            }
        }
        i += 1;
    }
}

fn is_generic_head(prev: &LineTok<'_>) -> bool {
    if prev.kind != TokenKind::Ident {
        return false;
    }
    if matches!(
        prev.text,
        "list" | "map" | "set" | "option" | "result" | "parseId"
    ) {
        return true;
    }
    prev.text
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_uppercase())
}

fn find_matching_generic_gt(toks: &[LineTok<'_>], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut j = open;
    while j < toks.len() {
        match toks[j].kind {
            TokenKind::Lt => depth += 1,
            TokenKind::Gt => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return (j > open + 1).then_some(j);
                }
            }
            TokenKind::Ident
            | TokenKind::Comma
            | TokenKind::Question
            | TokenKind::LBracket
            | TokenKind::RBracket
            | TokenKind::Int
            | TokenKind::DotDot
            | TokenKind::Dot => {}
            _ => return None,
        }
        j += 1;
    }
    None
}

fn is_unary_minus_prev(
    prev_kind: Option<TokenKind>,
    prev_text: Option<&str>,
    prev_is_generic_gt: bool,
) -> bool {
    let Some(k) = prev_kind else {
        return true;
    };
    if prev_is_generic_gt {
        return false;
    }
    match k {
        TokenKind::LParen
        | TokenKind::LBracket
        | TokenKind::LBrace
        | TokenKind::Comma
        | TokenKind::Colon
        | TokenKind::Question
        | TokenKind::Eq
        | TokenKind::EqEq
        | TokenKind::BangEq
        | TokenKind::Lt
        | TokenKind::Le
        | TokenKind::Gt
        | TokenKind::Ge
        | TokenKind::AmpAmp
        | TokenKind::PipePipe
        | TokenKind::QuestionQuestion
        | TokenKind::Plus
        | TokenKind::Minus
        | TokenKind::Star
        | TokenKind::Slash
        | TokenKind::Percent
        | TokenKind::FatArrow
        | TokenKind::Arrow
        | TokenKind::Pipe
        | TokenKind::Bang
        | TokenKind::DotDot => true,
        TokenKind::Ident => matches!(
            prev_text,
            Some(
                "return"
                    | "if"
                    | "when"
                    | "match"
                    | "else"
                    | "in"
                    | "div"
                    | "rem"
                    | "assert"
                    | "key"
            )
        ),
        _ => false,
    }
}

fn needs_space(prev: &LineTok<'_>, curr: &LineTok<'_>) -> bool {
    // 1. Tokens that never take a space after them.
    if matches!(
        prev.kind,
        TokenKind::LParen
            | TokenKind::LBracket
            | TokenKind::Dot
            | TokenKind::QuestionDot
            | TokenKind::DotDot
            | TokenKind::Bang
    ) {
        return false;
    }
    if prev.kind == TokenKind::Minus && prev.is_unary_minus {
        return false;
    }
    if prev.kind == TokenKind::Lt && prev.is_generic_angle {
        return false;
    }
    if prev.kind == TokenKind::Eq && prev.is_compact_eq {
        return false;
    }
    if prev.kind == TokenKind::LBrace {
        return curr.kind != TokenKind::RBrace;
    }

    // 2. Tokens that never take a space before them.
    if matches!(
        curr.kind,
        TokenKind::RParen
            | TokenKind::RBracket
            | TokenKind::Comma
            | TokenKind::Dot
            | TokenKind::QuestionDot
            | TokenKind::DotDot
    ) {
        return false;
    }
    if curr.kind == TokenKind::RBrace {
        return prev.kind != TokenKind::LBrace;
    }

    // 3. Context-sensitive colons, `=`, `?`, `<`, `>`, `(`, `[`, `#word`.
    if curr.kind == TokenKind::Colon {
        return curr.is_ternary_colon;
    }
    if curr.kind == TokenKind::Eq {
        return !curr.is_compact_eq;
    }
    if curr.kind == TokenKind::Question {
        if curr.is_ternary_q {
            return true;
        }
        if !curr.had_space_before
            && matches!(
                prev.kind,
                TokenKind::Ident | TokenKind::RBracket | TokenKind::Gt
            )
        {
            return false;
        }
        return true;
    }
    if curr.kind == TokenKind::Lt && curr.is_generic_angle {
        return false;
    }
    if curr.kind == TokenKind::Gt && curr.is_generic_angle {
        return false;
    }
    if prev.kind == TokenKind::Gt && prev.is_generic_angle {
        if !curr.had_space_before
            && matches!(
                curr.kind,
                TokenKind::LParen | TokenKind::LBracket | TokenKind::Question
            )
        {
            return false;
        }
        return true;
    }
    if curr.kind == TokenKind::LParen {
        if !curr.had_space_before
            && matches!(
                prev.kind,
                TokenKind::Ident
                    | TokenKind::Str
                    | TokenKind::RParen
                    | TokenKind::RBracket
                    | TokenKind::HashWord
            )
        {
            return false;
        }
        return true;
    }
    if curr.kind == TokenKind::LBracket {
        if !curr.had_space_before
            && matches!(
                prev.kind,
                TokenKind::Ident | TokenKind::RParen | TokenKind::RBracket
            )
        {
            return false;
        }
        return true;
    }
    if curr.kind == TokenKind::HashWord {
        if prev.kind == TokenKind::Ident && !curr.had_space_before {
            return false;
        }
        return true;
    }

    true
}
