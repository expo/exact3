//! Canonical, idempotent, comment-preserving Contract Slate v1 formatter
//! (`LLP 1229.001` D2.1, `exact fmt --check`).

use crate::cst::{parse_module, SlateDiag, TokenKind};
use crate::lexer::lex;
use contract_hir_api::ModuleId;

/// Format valid Contract Slate v1 source canonically and verify the formatted
/// output still parses cleanly and preserves exact token/literal equivalence (`P13`).
///
/// Guarantees strict idempotence: `format_slate(&format_slate(s)?)? == format_slate(s)?`.
pub fn format_slate(src: &str) -> Result<String, Vec<SlateDiag>> {
    // 1. Fail closed if input is not valid Slate v1.
    let _ = parse_module(ModuleId(0), src, None)?;

    let normalized = src.replace("\r\n", "\n").replace('\r', "\n");
    let mut out_lines: Vec<String> = Vec::new();
    let mut prev_blank = true;

    for raw_line in normalized.split('\n') {
        let trimmed_end = raw_line.trim_end_matches([' ', '\t']);
        if trimmed_end.is_empty() {
            if !prev_blank {
                out_lines.push(String::new());
                prev_blank = true;
            }
            continue;
        }
        prev_blank = false;
        let indent_len = trimmed_end.bytes().take_while(|&b| b == b' ').count();
        let body = &trimmed_end[indent_len..];
        let mut line = String::with_capacity(trimmed_end.len());
        for _ in 0..indent_len {
            line.push(' ');
        }
        if body.starts_with("//") {
            line.push_str(body);
        } else {
            line.push_str(&canonicalize_code_segment(body));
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

    // 2. Verify formatted output still parses cleanly AND preserves exact token/literal equivalence.
    let _ = parse_module(ModuleId(0), &result, None)?;
    if let Err(msg) = verify_token_equivalence(&normalized, &result) {
        return Err(vec![SlateDiag::new(
            "F001",
            format!("formatter token equivalence check failed: {msg}"),
            contract_hir_api::Span::default(),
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
    let t1: Vec<(TokenKind, String)> = lex(ModuleId(0), before, &mut s1, &mut d1)
        .into_iter()
        .filter(|t| t.kind != TokenKind::Newline)
        .map(|t| (t.kind, t.text))
        .collect();
    let t2: Vec<(TokenKind, String)> = lex(ModuleId(0), after, &mut s2, &mut d2)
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

/// Normalize intra-line spacing outside string/backtick literals and trailing `//` comments:
/// - Collapse runs of `>= 2` internal ASCII spaces to 1 space.
/// - Ensure zero space immediately after `(`, `[` and before `)`, `]`, `,`, `:` (non-ternary).
/// - Ensure single space after `,` when followed by another token on the same line.
fn canonicalize_code_segment(line: &str) -> String {
    let (code, comment) = split_trailing_comment(line);
    let bytes = code.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut i = 0usize;
    let mut in_quote: Option<u8> = None;
    let mut ternary_depth = 0usize;

    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = in_quote {
            if b == b'\\' && i + 1 < bytes.len() {
                out.push(b as char);
                out.push(bytes[i + 1] as char);
                i += 2;
                continue;
            }
            if b == q {
                in_quote = None;
            }
            let ch = code[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        if b == b'"' || b == b'`' {
            in_quote = Some(b);
            out.push(b as char);
            i += 1;
            continue;
        }
        if b == b'?' {
            let next = bytes.get(i + 1).copied();
            if next == Some(b'?') || next == Some(b'.') {
                out.push('?');
                out.push(next.unwrap() as char);
                i += 2;
                continue;
            }
            // Distinguish ternary `?` (spaced or unspaced `a?b:c`, nested ternaries) from
            // optional type suffixes (`T?`, `T? =`, `T?,`, `T?)`) and bare `?` holes.
            let mut look = i + 1;
            while look < bytes.len() && bytes[look] == b' ' {
                look += 1;
            }
            let next_ns = bytes.get(look).copied();
            let is_ternary = next_ns
                .is_some_and(|c| !matches!(c, b',' | b')' | b']' | b'}' | b'=' | b':' | b'?'));
            if is_ternary {
                ternary_depth += 1;
            }
            out.push('?');
            i += 1;
            continue;
        }
        if b == b':' && ternary_depth > 0 {
            ternary_depth -= 1;
            out.push(':');
            i += 1;
            continue;
        }
        if b == b' ' {
            while i < bytes.len() && bytes[i] == b' ' {
                i += 1;
            }
            let prev = out.as_bytes().last().copied();
            let next = bytes.get(i).copied();
            let drop_space = matches!(prev, Some(b'(' | b'['))
                || matches!(next, Some(b')' | b']' | b',') | None)
                || (next == Some(b':') && ternary_depth == 0);
            if !drop_space {
                out.push(' ');
            }
            continue;
        }
        if b == b',' {
            out.push(',');
            i += 1;
            while i < bytes.len() && bytes[i] == b' ' {
                i += 1;
            }
            if let Some(&next) = bytes.get(i) {
                if !matches!(next, b')' | b']' | b'}') {
                    out.push(' ');
                }
            }
            continue;
        }
        let ch = code[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    let trimmed = out.trim_end();
    if let Some(cmt) = comment {
        if trimmed.is_empty() {
            cmt.to_string()
        } else {
            format!("{trimmed} {cmt}")
        }
    } else {
        trimmed.to_string()
    }
}

fn split_trailing_comment(line: &str) -> (&str, Option<&str>) {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    let mut in_quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = in_quote {
            if b == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if b == q {
                in_quote = None;
            }
            i += 1;
            continue;
        }
        if b == b'"' || b == b'`' {
            in_quote = Some(b);
            i += 1;
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            return (&line[..i], Some(&line[i..]));
        }
        i += 1;
    }
    (line, None)
}
