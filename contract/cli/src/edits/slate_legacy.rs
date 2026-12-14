//! Machine-applicable edit harvesters for retired Contract Slate v1 and LLP 1249
//! spellings (`syntax-legacy-fn-return`, `syntax-legacy-boolean-op`, `syntax-legacy-else-if`,
//! and `type-legacy-record-copy`).

use super::{ident_at, single_edit_fix, DiagnosticFix, FixApplicability};
use crate::CompileError;

pub(super) fn slate_legacy_fix(
    error: &CompileError,
    file_display: &str,
    text: &str,
    range: Option<(usize, usize)>,
) -> Option<DiagnosticFix> {
    let (start, end) = range?;
    match error.id.as_str() {
        "syntax-legacy-fn-return" => {
            if text.get(start..end) == Some(":") {
                return Some(single_edit_fix(
                    "Replace `:` with ` ->`",
                    FixApplicability::MachineApplicable,
                    file_display,
                    text,
                    start,
                    end,
                    " ->",
                ));
            }
        }
        "syntax-legacy-boolean-op" => {
            let (ts, te, tok) = ident_at(text, start, end);
            let (rs, re, rep, title) = match tok {
                "and" => (ts, te, "&&", "Replace `and` with `&&`"),
                "or" => (ts, te, "||", "Replace `or` with `||`"),
                "not" => {
                    let ws_end = text[te..]
                        .bytes()
                        .take_while(|b| *b == b' ' || *b == b'\t')
                        .count();
                    (ts, te + ws_end, "!", "Replace `not` with `!`")
                }
                _ => return None,
            };
            return Some(single_edit_fix(
                title,
                FixApplicability::MachineApplicable,
                file_display,
                text,
                rs,
                re,
                rep,
            ));
        }
        "syntax-legacy-else-if" => {
            let after_else = text[start..].strip_prefix("else")?;
            let ws = after_else
                .bytes()
                .take_while(|b| *b == b' ' || *b == b'\t')
                .count();
            if after_else[ws..].starts_with("if")
                && !after_else[ws + 2..]
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
            {
                return Some(single_edit_fix(
                    "Replace `else if` with `elif`",
                    FixApplicability::MachineApplicable,
                    file_display,
                    text,
                    start,
                    start + 4 + ws + 2,
                    "elif",
                ));
            }
        }
        "type-legacy-record-copy" => {
            let edit = record_copy_replacement(text, error.span)?;
            return Some(single_edit_fix(
                format!("Rewrite record copy as `{}`", edit.text),
                FixApplicability::MachineApplicable,
                file_display,
                text,
                edit.start,
                edit.end,
                edit.text,
            ));
        }
        _ => {}
    }
    None
}

/// The type checker identifies the constructor. Keep its argument spelling, including
/// comments, and group a compound base before applying a postfix update or field read.
pub(crate) fn record_copy_replacement(
    text: &str,
    span: contract_syntax::Span,
) -> Option<super::TextReplacement> {
    let (start, name_end) = super::span_byte_range(text, span)?;
    use contract_syntax::lex_raw::{scan_raw, RawKind};

    let src = text.get(name_end..)?;
    let tokens = scan_raw(src);
    let open = tokens.iter().position(|t| !t.is_trivia())?;
    if tokens[open].text(src) != "(" {
        return None;
    }

    let mut args = Vec::new();
    let mut first = open + 1;
    let mut depth = 0usize;
    let mut stream = tokens.iter().enumerate().skip(first);
    let close = loop {
        let (i, token) = stream.next()?;
        match token.text(src) {
            "," | ")" if depth == 0 => {
                args.push(&tokens[first..i]);
                if token.text(src) == ")" {
                    break token;
                }
                first = i + 1;
            }
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => depth = depth.checked_sub(1)?,
            _ => {}
        }
    };

    let (base, fields) = args.split_first()?;
    let base_start = tokens[open].end as usize;
    let base_end = base.last()?.end as usize;
    let base_text = &src[base_start..base_end];
    let simple = base
        .iter()
        .any(|t| t.kind == RawKind::Ident && t.text(src) == base_text.trim());
    let mut result = src[..tokens[open].start as usize].to_owned();
    if simple {
        result.push_str(base_text.trim());
    } else {
        result.push_str(&format!("({base_text})"));
    }

    if !fields.is_empty() {
        let end = close.start as usize;
        let mut cursor = base_end + 1;
        let mut updated = String::new();
        for (index, field) in fields.iter().enumerate() {
            let mut significant = field.iter().filter(|t| !t.is_trivia());
            let Some(name) = significant.next() else {
                if index + 1 != fields.len() {
                    return None;
                }
                break;
            };
            let eq = significant.next()?;
            if name.kind != RawKind::Ident || eq.text(src) != "=" || significant.next().is_none() {
                return None;
            }
            updated.push_str(&src[cursor..eq.start as usize]);
            updated.push(':');
            cursor = eq.end as usize;
            if !src[cursor..].starts_with(char::is_whitespace) {
                updated.push(' ');
            }
        }
        if updated.is_empty() {
            result.push_str(&src[cursor..end]);
        } else {
            updated.push_str(&src[cursor..end]);
            result.push_str(" with {");
            if !updated.starts_with(char::is_whitespace) {
                result.push(' ');
            }
            result.push_str(&updated);
            if !updated.ends_with(char::is_whitespace) {
                result.push(' ');
            }
            result.push('}');
        }
    }
    // The call's parentheses also made newlines inside field expressions insignificant.
    if src[..close.start as usize].contains('\n') {
        result = format!("({result})");
    }
    Some(super::TextReplacement {
        start,
        end: name_end + close.end as usize,
        text: result,
    })
}
