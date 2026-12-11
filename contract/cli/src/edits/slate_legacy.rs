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
            let (cs, ce, rep) = rewrite_legacy_record_copy(text, start)?;
            return Some(single_edit_fix(
                format!("Rewrite record copy as `{rep}`"),
                FixApplicability::MachineApplicable,
                file_display,
                text,
                cs,
                ce,
                rep,
            ));
        }
        _ => {}
    }
    None
}

/// Rewrite `Shape(base, field=val, ...)` (where `base_start` is the start of `base`)
/// into `base with { field: val, ... }` (or `base` if no field updates follow).
fn rewrite_legacy_record_copy(text: &str, base_start: usize) -> Option<(usize, usize, String)> {
    let bytes = text.as_bytes();
    let mut i = base_start;
    while i > 0 && bytes[i - 1].is_ascii_whitespace() {
        i -= 1;
    }
    if i == 0 || bytes[i - 1] != b'(' {
        return None;
    }
    let open_paren = i - 1;
    let mut name_end = open_paren;
    while name_end > 0 && bytes[name_end - 1].is_ascii_whitespace() {
        name_end -= 1;
    }
    let mut name_start = name_end;
    while name_start > 0
        && (bytes[name_start - 1].is_ascii_alphanumeric() || bytes[name_start - 1] == b'_')
    {
        name_start -= 1;
    }
    if name_start == name_end || !bytes[name_start].is_ascii_uppercase() {
        return None;
    }
    let mut depth_paren = 0usize;
    let mut depth_brace = 0usize;
    let mut depth_bracket = 0usize;
    let mut arg_ranges: Vec<(usize, usize)> = Vec::new();
    let mut arg_start = open_paren + 1;
    let mut j = open_paren + 1;
    let mut close_paren = None;
    while j < bytes.len() {
        match bytes[j] {
            b'"' => {
                j += 1;
                while j < bytes.len() && bytes[j] != b'"' {
                    j += if bytes[j] == b'\\' && j + 1 < bytes.len() {
                        2
                    } else {
                        1
                    };
                }
                if j < bytes.len() {
                    j += 1;
                }
                continue;
            }
            b'`' => {
                j += 1;
                while j < bytes.len() && bytes[j] != b'`' {
                    j += if bytes[j] == b'\\' && j + 1 < bytes.len() {
                        2
                    } else {
                        1
                    };
                }
                if j < bytes.len() {
                    j += 1;
                }
                continue;
            }
            b'(' => depth_paren += 1,
            b')' => {
                if depth_paren == 0 && depth_brace == 0 && depth_bracket == 0 {
                    arg_ranges.push((arg_start, j));
                    close_paren = Some(j);
                    break;
                }
                depth_paren = depth_paren.saturating_sub(1);
            }
            b'{' => depth_brace += 1,
            b'}' => depth_brace = depth_brace.saturating_sub(1),
            b'[' => depth_bracket += 1,
            b']' => depth_bracket = depth_bracket.saturating_sub(1),
            b',' if depth_paren == 0 && depth_brace == 0 && depth_bracket == 0 => {
                arg_ranges.push((arg_start, j));
                arg_start = j + 1;
            }
            _ => {}
        }
        j += 1;
    }
    let close_paren = close_paren?;
    let args: Vec<&str> = arg_ranges
        .into_iter()
        .map(|(s, e)| text[s..e].trim())
        .filter(|s| !s.is_empty())
        .collect();
    let (base, rest) = args.split_first()?;
    if rest.is_empty() {
        return Some((name_start, close_paren + 1, (*base).to_string()));
    }
    let mut fields = Vec::with_capacity(rest.len());
    for item in rest {
        let eq = item.find('=')?;
        let fname = item[..eq].trim();
        let val = item[eq + 1..].trim();
        if fname.is_empty() || val.is_empty() || item[eq..].starts_with("==") {
            return None;
        }
        fields.push(format!("{fname}: {val}"));
    }
    Some((
        name_start,
        close_paren + 1,
        format!("{base} with {{ {} }}", fields.join(", ")),
    ))
}
