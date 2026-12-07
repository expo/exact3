//! Canonical Option B formatter (`contract fmt --canonical`, `LLP 1223.000` D5).
//!
//! Deterministically rewrites legacy surface spellings into canonical Option B
//! (`{ ... }` blocks, `tag(...)` calls, `T?` optional types, `:hover` state blocks,
//! `&&`/`||`/`!` boolean operators, `source ... -> T`, `view`/`image`/`link` tags)
//! while preserving comments and blank lines, gated fail-closed by [`crate::fmt::semantic_eq`].

use crate::fmt::{format, semantic_eq};
use crate::lex_raw::{scan_raw, RawKind, RawToken};
use crate::{parse, Span, SyntaxError};

/// Rewrite valid Contract source into canonical Option B syntax and verify semantic
/// AST equality before returning (`P13`, `P17`).
pub fn format_canonical(src: &str) -> Result<String, SyntaxError> {
    let before = parse(src)?;
    let step1 = rewrite_tokens_canonical(src);
    let step2 = rewrite_component_headers_canonical(&step1);
    let step3 = rewrite_indent_blocks_to_braces(&step2);
    let formatted = format(&step3)?;
    let after = parse(&formatted)?;
    if !semantic_eq(before, after) {
        return Err(SyntaxError {
            id: "fmt-canonical-tree-change",
            message: "canonical formatting would change the parsed program; source was not written"
                .into(),
            span: Span::point(1, 1),
        });
    }
    Ok(formatted)
}

/// Phase 1: token-level canonicalizations preserving comments, strings, and whitespace:
/// - non-nested `option<T>` -> `T?`
/// - `&:hover` -> `:hover`
/// - `as shape T` on `source` -> `-> T`
/// - `and` / `or` / `not` -> `&&` / `||` / `!` (outside string/template/comment)
/// - `div(` / `img(` / `a(` -> `view(` / `image(` / `link(`
fn rewrite_tokens_canonical(src: &str) -> String {
    let raw = scan_raw(src);
    let mut out = String::with_capacity(src.len() + 32);
    let mut i = 0usize;

    while i < raw.len() {
        let rt = raw[i];
        let text = rt.text(src);

        // 1. `&:state` -> `:state`
        if rt.kind == RawKind::Punct
            && text == "&"
            && raw
                .get(i + 1)
                .is_some_and(|n| n.kind == RawKind::Punct && n.text(src) == ":")
            && raw.get(i + 2).is_some_and(|n| {
                n.kind == RawKind::Ident
                    && crate::grammar_table::STATE_PSEUDOS.contains(&n.text(src))
            })
        {
            i += 1;
            continue;
        }

        // 2. Non-nested `option<T>` -> `T?` (leave `option<option<...>>` explicit!).
        if rt.kind == RawKind::Ident && text == "option" {
            if let Some((inner_start, inner_end, close_idx)) = match_simple_option(&raw, i, src) {
                let inner_text = &src[raw[inner_start].start as usize..raw[inner_end].end as usize];
                if !inner_text.trim_start().starts_with("option<") && !inner_text.contains('?') {
                    out.push_str(inner_text.trim());
                    out.push('?');
                    i = close_idx + 1;
                    continue;
                }
            }
        }

        // 3. `source ... as shape T` -> `source ... -> T` (when preceded by `)` on a `source` line).
        if rt.kind == RawKind::Ident && text == "as" && is_source_header_line(&raw, i, src) {
            if let Some(shape_idx) = next_non_ws(&raw, i + 1) {
                if raw[shape_idx].kind == RawKind::Ident && raw[shape_idx].text(src) == "shape" {
                    out.push_str("->");
                    i = shape_idx + 1;
                    continue;
                }
            }
        }

        // 4. HTML tag aliases `div(` / `img(` / `a(` -> `view(` / `image(` / `link(`.
        if rt.kind == RawKind::Ident && matches!(text, "div" | "img" | "a") {
            let at_line_head = is_line_head(&raw, i, src);
            let touching_paren = raw
                .get(i + 1)
                .is_some_and(|n| n.kind == RawKind::Punct && n.text(src) == "(");
            let space_brace = next_non_ws(&raw, i + 1)
                .is_some_and(|j| raw[j].kind == RawKind::Punct && raw[j].text(src) == "{");
            if at_line_head && (touching_paren || (text != "a" && space_brace)) {
                out.push_str(match text {
                    "div" => "view",
                    "img" => "image",
                    "a" => "link",
                    _ => unreachable!(),
                });
                i += 1;
                continue;
            }
        }

        // 5. Boolean word operators `and` / `or` / `not` -> `&&` / `||` / `!`
        // (skipping field access `.and`, attribute names `and=`, and `not` before non-expr).
        if rt.kind == RawKind::Ident && matches!(text, "and" | "or" | "not") {
            let prev_is_dot = prev_non_ws(&raw, i).is_some_and(|p| {
                raw[p].kind == RawKind::Punct && matches!(raw[p].text(src), "." | "?.")
            });
            let next_is_eq = next_non_ws(&raw, i + 1)
                .is_some_and(|n| raw[n].kind == RawKind::Punct && raw[n].text(src) == "=");
            let in_source_line = is_source_body_word(&raw, i, src);
            if !prev_is_dot && !next_is_eq && !in_source_line {
                match text {
                    "and" => {
                        out.push_str("&&");
                        i += 1;
                        continue;
                    }
                    "or" => {
                        out.push_str("||");
                        i += 1;
                        continue;
                    }
                    "not" => {
                        if let Some(nxt) = next_non_ws(&raw, i + 1) {
                            if raw[nxt].line == rt.line {
                                out.push('!');
                                // Skip whitespace between `not` and operand so `!x` is tight.
                                i = nxt;
                                continue;
                            }
                        }
                    }
                    _ => {}
                }
            }
        }

        out.push_str(text);
        i += 1;
    }
    out
}

/// Phase 2: fold legacy `props` / `in` / `event` member declarations on unparenthesized
/// `component Name` blocks into canonical inline `component Name(a: T, ...)` headers.
fn rewrite_component_headers_canonical(src: &str) -> String {
    let lines: Vec<&str> = src.lines().collect();
    if lines.is_empty() {
        return src.to_string();
    }
    let mut skip = vec![false; lines.len()];
    let mut header_params: Vec<Option<String>> = vec![None; lines.len()];

    let mut i = 0usize;
    while i < lines.len() {
        let (code, _) = split_line_comment(lines[i]);
        let trimmed = code.trim();
        let indent = lines[i].len() - lines[i].trim_start().len();
        if indent == 0 && trimmed.starts_with("component ") && !trimmed.contains('(') {
            // Find the end of this component block.
            let mut end = i + 1;
            let mut brace_depth = if trimmed.ends_with('{') { 1i32 } else { 0 };
            while end < lines.len() {
                let t = lines[end].trim();
                if t.is_empty() || t.starts_with("//") {
                    end += 1;
                    continue;
                }
                let ind = lines[end].len() - lines[end].trim_start().len();
                if brace_depth == 0 && ind == 0 {
                    break;
                }
                let (c, _) = split_line_comment(lines[end]);
                for ch in c.chars() {
                    match ch {
                        '{' => brace_depth += 1,
                        '}' => brace_depth -= 1,
                        _ => {}
                    }
                }
                end += 1;
                if brace_depth == 0 && trimmed.ends_with('{') {
                    break;
                }
            }
            // Scan direct member lines inside this component for `props`, `in`, and `event`.
            let mut member_indent: Option<usize> = None;
            let mut collected: Vec<String> = Vec::new();
            let mut folded_lines: Vec<usize> = Vec::new();
            let mut safe = true;
            let mut j = i + 1;
            while j < end {
                let t = lines[j].trim();
                if t.is_empty() || t.starts_with("//") || t == "}" {
                    j += 1;
                    continue;
                }
                let ind = lines[j].len() - lines[j].trim_start().len();
                let target_ind = *member_indent.get_or_insert(ind);
                if ind != target_ind {
                    j += 1;
                    continue;
                }
                let (c, cmt) = split_line_comment(lines[j]);
                let ct = c.trim();
                if ct == "props" || ct == "props {" {
                    if !cmt.is_empty() {
                        safe = false;
                        break;
                    }
                    let is_braced = ct == "props {";
                    folded_lines.push(j);
                    j += 1;
                    while j < end {
                        let lt = lines[j].trim();
                        if is_braced && lt == "}" {
                            folded_lines.push(j);
                            j += 1;
                            break;
                        }
                        if lt.is_empty() {
                            folded_lines.push(j);
                            j += 1;
                            continue;
                        }
                        if lt.starts_with("//") {
                            safe = false;
                            break;
                        }
                        let lind = lines[j].len() - lines[j].trim_start().len();
                        if !is_braced && lind <= target_ind {
                            break;
                        }
                        let (pc, pcmt) = split_line_comment(lines[j]);
                        let pct = pc.trim().trim_end_matches(';').trim();
                        if !pcmt.is_empty() || !pct.contains(':') {
                            safe = false;
                            break;
                        }
                        collected.push(pct.to_string());
                        folded_lines.push(j);
                        j += 1;
                    }
                    if !safe {
                        break;
                    }
                    continue;
                }
                if let Some(rest) = ct.strip_prefix("in ") {
                    if !cmt.is_empty() || !rest.contains(':') {
                        safe = false;
                        break;
                    }
                    collected.push(rest.trim().trim_end_matches(';').trim().to_string());
                    folded_lines.push(j);
                    j += 1;
                    continue;
                }
                if let Some(rest) = ct.strip_prefix("event ") {
                    if !cmt.is_empty() {
                        safe = false;
                        break;
                    }
                    if let Some(converted) = convert_event_decl(rest.trim()) {
                        collected.push(converted);
                        folded_lines.push(j);
                        j += 1;
                        continue;
                    } else {
                        safe = false;
                        break;
                    }
                }
                j += 1;
            }
            if safe && !collected.is_empty() {
                header_params[i] = Some(collected.join(", "));
                for idx in folded_lines {
                    skip[idx] = true;
                }
            }
            i = end;
            continue;
        }
        i += 1;
    }

    let mut out = String::with_capacity(src.len() + 32);
    for (idx, &raw_line) in lines.iter().enumerate() {
        if skip[idx] {
            continue;
        }
        if let Some(params) = &header_params[idx] {
            let (code, comment) = split_line_comment(raw_line);
            let trimmed = code.trim_end();
            if let Some(before_brace) = trimmed.strip_suffix('{') {
                out.push_str(before_brace.trim_end());
                out.push('(');
                out.push_str(params);
                out.push_str(") {");
            } else {
                out.push_str(trimmed);
                out.push('(');
                out.push_str(params);
                out.push(')');
            }
            if !comment.is_empty() {
                out.push(' ');
                out.push_str(comment);
            }
            out.push('\n');
        } else {
            out.push_str(raw_line);
            out.push('\n');
        }
    }
    out
}

/// Convert `open(id: string, count: number)` or `retry()` into `open: action(string, number)` / `retry: action()`.
fn convert_event_decl(rest: &str) -> Option<String> {
    let rest = rest.trim_end_matches(';').trim();
    let open = rest.find('(')?;
    let close = rest.rfind(')')?;
    if close <= open || close + 1 != rest.len() {
        return None;
    }
    let name = rest[..open].trim();
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return None;
    }
    let inner = rest[open + 1..close].trim();
    if inner.is_empty() {
        return Some(format!("{name}: action()"));
    }
    let mut tys = Vec::new();
    for part in split_top_level_commas(inner) {
        let p = part.trim();
        let ty = if let Some((_, after)) = p.split_once(':') {
            after.trim()
        } else {
            p
        };
        if ty.is_empty() {
            return None;
        }
        tys.push(ty);
    }
    Some(format!("{name}: action({})", tys.join(", ")))
}

fn split_top_level_commas(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (i, ch) in s.char_indices() {
        match ch {
            '<' | '(' | '[' | '{' => depth += 1,
            '>' | ')' | ']' | '}' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                out.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&s[start..]);
    out
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BlockCtx {
    Code,
    View,
}

/// Phase 3: convert indentation-delimited Option A′ blocks (`component`, `view`, `style`,
/// `shape`, `enum`, `api`, `source`, `chrome`, `action`, `if`/`else`, `for`/`empty`,
/// `match`/`case`, `with style`, `:state`, `::part`, and nested view elements) into
/// Option B `{ ... }` blocks and wrap bare view element arguments into `tag(...)`.
fn rewrite_indent_blocks_to_braces(src: &str) -> String {
    let lines: Vec<&str> = src.lines().collect();
    if lines.is_empty() {
        return src.to_string();
    }
    let mut out = String::with_capacity(src.len() + 64);
    let mut open_braces: Vec<(usize, BlockCtx)> = Vec::new();
    // Also track already-braced `{ ... }` view contexts so bare elements inside them are known.
    let mut existing_brace_ctx: Vec<BlockCtx> = Vec::new();
    let mut skip_indent_below: Option<usize> = None;
    let mut paren_depth: i32 = 0;
    let mut bracket_depth: i32 = 0;

    for (idx, &raw_line) in lines.iter().enumerate() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with("//") {
            out.push_str(raw_line);
            out.push('\n');
            continue;
        }
        let (code_part, comment_part) = split_line_comment(raw_line);
        let code_trimmed = code_part.trim();

        // Continuation line inside an open `(...)` or `[...]` (e.g., multi-line `svg(...) {`):
        // never misinterpret it as a new statement or bare element!
        if paren_depth > 0 || bracket_depth > 0 {
            let (dp, db) = line_paren_bracket_delta(code_part);
            paren_depth = (paren_depth + dp).max(0);
            bracket_depth = (bracket_depth + db).max(0);
            if paren_depth == 0 && bracket_depth == 0 && code_trimmed.ends_with('{') {
                let in_view = open_braces
                    .last()
                    .map(|&(_, c)| c)
                    .or_else(|| existing_brace_ctx.last().copied())
                    == Some(BlockCtx::View);
                existing_brace_ctx.push(if in_view {
                    BlockCtx::View
                } else {
                    BlockCtx::Code
                });
            }
            out.push_str(raw_line);
            out.push('\n');
            continue;
        }

        let (dp, db) = line_paren_bracket_delta(code_part);
        let indent = raw_line.len() - raw_line.trim_start().len();

        // Exit skipped opaque block (e.g., `test`, `routes`, `keyframes`, `theme`, `font`).
        if let Some(skip_level) = skip_indent_below {
            if indent <= skip_level {
                skip_indent_below = None;
            } else {
                paren_depth = (paren_depth + dp).max(0);
                bracket_depth = (bracket_depth + db).max(0);
                out.push_str(raw_line);
                out.push('\n');
                continue;
            }
        }

        // Close any synthetic brace blocks whose indent >= current line's indent.
        while let Some(&(lvl, _)) = open_braces.last() {
            if indent <= lvl {
                open_braces.pop();
                out.push_str(&" ".repeat(lvl));
                out.push_str("}\n");
            } else {
                break;
            }
        }

        // Peek next non-blank/non-comment line.
        let next_line = lines[idx + 1..].iter().find_map(|l| {
            let t = l.trim();
            if t.is_empty() || t.starts_with("//") {
                None
            } else {
                Some((l.len() - l.trim_start().len(), t))
            }
        });
        let next_indent = next_line.map_or(0, |(ind, _)| ind);
        let next_text = next_line.map_or("", |(_, t)| t);

        let first_word = code_trimmed
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
            .next()
            .unwrap_or("");

        // Pop existing brace contexts for leading `}`.
        if code_trimmed.starts_with('}') {
            existing_brace_ctx.pop();
        }

        let in_view = open_braces
            .last()
            .map(|&(_, c)| c)
            .or_else(|| existing_brace_ctx.last().copied())
            == Some(BlockCtx::View);

        // Keep non-braceable indented declarations verbatim.
        if next_indent > indent
            && !code_trimmed.ends_with('{')
            && matches!(
                first_word,
                "test"
                    | "keyframes"
                    | "theme"
                    | "font"
                    | "sound"
                    | "collection"
                    | "decoration"
                    | "atom"
                    | "routes"
                    | "params"
                    | "parts"
                    | "task"
                    | "sequence"
                    | "tool"
                    | "fn"
                    | "props"
                    | "inject"
                    | "provide"
            )
        {
            skip_indent_below = Some(indent);
            paren_depth = (paren_depth + dp).max(0);
            bracket_depth = (bracket_depth + db).max(0);
            out.push_str(raw_line);
            out.push('\n');
            continue;
        }

        // Update paren/bracket depth for subsequent lines (rewritten bare elements are balanced).
        paren_depth = (paren_depth + dp).max(0);
        bracket_depth = (bracket_depth + db).max(0);

        // Inside a view block, rewrite bare legacy elements (`text "hi"`, `column gap=8`)
        // into Option B `tag(...)` calls (and open `{` when they have indented children).
        if in_view
            && !code_trimmed.starts_with("}")
            && !code_trimmed.starts_with("/-")
            && !code_trimmed.starts_with('@')
            && !code_trimmed.starts_with(':')
            && !code_trimmed.starts_with('?')
            && !first_word.is_empty()
            && first_word
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_lowercase())
            && !matches!(
                first_word,
                "if" | "else"
                    | "for"
                    | "empty"
                    | "match"
                    | "case"
                    | "let"
                    | "with"
                    | "children"
                    | "slot"
            )
        {
            // Check whether the next indented line is an attribute continuation (`name=...`)
            // rather than a child view node.
            let next_is_attr_cont = next_indent > indent && starts_with_attr_assign(next_text);
            if !next_is_attr_cont && !code_trimmed.ends_with('(') && !code_trimmed.ends_with(',') {
                let already_braced = code_trimmed.ends_with('{');
                let has_children = next_indent > indent && !already_braced;
                if let Some(rewritten) = rewrite_bare_element_head(code_trimmed) {
                    out.push_str(&" ".repeat(indent));
                    out.push_str(&rewritten);
                    if has_children {
                        out.push_str(" {");
                        open_braces.push((indent, BlockCtx::View));
                    } else if already_braced && !code_trimmed.ends_with('}') {
                        existing_brace_ctx.push(BlockCtx::View);
                    }
                    if !comment_part.is_empty() {
                        out.push(' ');
                        out.push_str(comment_part);
                    }
                    out.push('\n');
                    continue;
                } else if has_children {
                    out.push_str(code_part.trim_end());
                    out.push_str(" {");
                    if !comment_part.is_empty() {
                        out.push(' ');
                        out.push_str(comment_part);
                    }
                    out.push('\n');
                    open_braces.push((indent, BlockCtx::View));
                    continue;
                }
            }
        }

        // Also handle indented Component(...) uses that have indented children inside view.
        if in_view
            && next_indent > indent
            && !code_trimmed.ends_with('{')
            && !code_trimmed.ends_with('(')
            && !code_trimmed.ends_with(',')
            && first_word
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_uppercase())
            && code_trimmed.ends_with(')')
        {
            out.push_str(code_part.trim_end());
            out.push_str(" {");
            if !comment_part.is_empty() {
                out.push(' ');
                out.push_str(comment_part);
            }
            out.push('\n');
            open_braces.push((indent, BlockCtx::View));
            continue;
        }

        let is_state_or_part =
            code_trimmed.starts_with(':') && !code_trimmed.ends_with('{') && next_indent > indent;
        let is_with_style = code_trimmed.starts_with("with style(")
            && !code_trimmed.ends_with('{')
            && next_indent > indent;
        let is_case_block = first_word == "case"
            && !code_trimmed.contains("=>")
            && !code_trimmed.ends_with('{')
            && next_indent > indent;

        let opens_brace_block = next_indent > indent
            && !code_trimmed.ends_with('{')
            && !code_trimmed.ends_with('(')
            && !code_trimmed.ends_with('[')
            && !code_trimmed.ends_with(',')
            && !code_trimmed.ends_with('=')
            && (is_state_or_part
                || is_with_style
                || is_case_block
                || matches!(
                    first_word,
                    "component"
                        | "shape"
                        | "enum"
                        | "style"
                        | "api"
                        | "source"
                        | "chrome"
                        | "action"
                        | "view"
                        | "fragment"
                        | "preview"
                        | "if"
                        | "else"
                        | "for"
                        | "empty"
                        | "match"
                ));

        let opens_view_ctx = matches!(first_word, "view" | "fragment" | "preview")
            || (in_view
                && (is_with_style
                    || is_case_block
                    || matches!(first_word, "if" | "else" | "for" | "empty" | "match")));

        if opens_brace_block {
            out.push_str(code_part.trim_end());
            out.push_str(" {");
            if !comment_part.is_empty() {
                out.push(' ');
                out.push_str(comment_part);
            }
            out.push('\n');
            open_braces.push((
                indent,
                if opens_view_ctx {
                    BlockCtx::View
                } else {
                    BlockCtx::Code
                },
            ));
        } else {
            // Track already-braced blocks on this line so nested lines know if they're in view.
            if code_trimmed.ends_with('{') && !code_trimmed.contains('}') {
                existing_brace_ctx.push(if opens_view_ctx {
                    BlockCtx::View
                } else {
                    BlockCtx::Code
                });
            }
            out.push_str(raw_line);
            out.push('\n');
        }
    }

    while let Some((lvl, _)) = open_braces.pop() {
        out.push_str(&" ".repeat(lvl));
        out.push_str("}\n");
    }

    out
}

fn starts_with_attr_assign(trimmed: &str) -> bool {
    let raw = scan_raw(trimmed);
    let mut i = 0;
    while i < raw.len() && matches!(raw[i].kind, RawKind::Whitespace | RawKind::Bom) {
        i += 1;
    }
    if raw.get(i).map(|t| t.kind) != Some(RawKind::Ident) {
        return false;
    }
    let mut j = i + 1;
    while raw
        .get(j)
        .is_some_and(|t| t.kind == RawKind::Punct && t.text(trimmed) == ".")
        && raw.get(j + 1).is_some_and(|t| t.kind == RawKind::Ident)
    {
        j += 2;
    }
    raw.get(j)
        .is_some_and(|t| t.kind == RawKind::Punct && t.text(trimmed) == "=")
}

/// Rewrite a bare legacy view element line such as `text "Hello world"` or
/// `button "Save" press=save disabled` into `text("Hello world")` /
/// `button("Save", press=save, disabled)`. Returns `None` if already parenthesized or bare.
fn rewrite_bare_element_head(code_trimmed: &str) -> Option<String> {
    let raw = scan_raw(code_trimmed);
    let first = raw.first()?;
    if first.kind != RawKind::Ident {
        return None;
    }
    let tag_raw = first.text(code_trimmed);
    let canon_tag = match tag_raw {
        "div" => "view",
        "img" => "image",
        "a" => "link",
        other => other,
    };
    // Already `tag(...)` or bare `tag` / `tag {`?
    let after_tag_idx = next_non_ws(&raw, 1);
    let Some(arg_start) = after_tag_idx else {
        return (canon_tag != tag_raw).then(|| canon_tag.to_string());
    };
    // Touching `(` means already Option B `tag(...)`.
    if arg_start == 1 && raw[1].kind == RawKind::Punct && raw[1].text(code_trimmed) == "(" {
        return None;
    }
    // `tag { ... }` with no args.
    if raw[arg_start].kind == RawKind::Punct && raw[arg_start].text(code_trimmed) == "{" {
        return None;
    }
    // Check if there is a trailing `{` at depth 0 (single-line braced element).
    let mut end_idx = raw.len();
    let mut trailing_brace = "";
    if let Some(last_non_ws) = prev_non_ws(&raw, raw.len()) {
        if raw[last_non_ws].kind == RawKind::Punct && raw[last_non_ws].text(code_trimmed) == "{" {
            end_idx = last_non_ws;
            trailing_brace = " {";
        }
    }
    // Collect top-level space-separated arguments in `raw[arg_start..end_idx]`.
    let mut args: Vec<String> = Vec::new();
    let mut depth = 0usize;
    let mut seg_start: Option<usize> = None;
    let mut seg_end: usize = arg_start;
    let mut i = arg_start;
    while i < end_idx {
        let rt = raw[i];
        if matches!(rt.kind, RawKind::Whitespace | RawKind::Bom) {
            i += 1;
            continue;
        }
        let txt = rt.text(code_trimmed);
        // Decide whether `rt` starts a new argument at depth 0.
        if depth == 0 && seg_start.is_some() {
            let starts_named_attr =
                rt.kind == RawKind::Ident && is_attr_head(&raw, i, code_trimmed);
            let prev_idx = seg_end;
            let prev_txt = raw[prev_idx].text(code_trimmed);
            let prev_continues = matches!(
                prev_txt,
                "=" | "+"
                    | "-"
                    | "*"
                    | "/"
                    | "%"
                    | "=="
                    | "!="
                    | "<"
                    | "<="
                    | ">"
                    | ">="
                    | "&&"
                    | "||"
                    | "??"
                    | "?"
                    | ":"
                    | "."
                    | "?."
                    | "!"
                    | ","
            );
            let curr_continues = matches!(
                txt,
                "=" | "+"
                    | "-"
                    | "*"
                    | "/"
                    | "%"
                    | "=="
                    | "!="
                    | "<"
                    | "<="
                    | ">"
                    | ">="
                    | "&&"
                    | "||"
                    | "??"
                    | "?"
                    | ":"
                    | "."
                    | "?."
                    | "["
                    | "("
            );
            if starts_named_attr || (!prev_continues && !curr_continues) {
                let s = seg_start.unwrap();
                let piece = code_trimmed[raw[s].start as usize..raw[seg_end].end as usize].trim();
                if !piece.is_empty() {
                    args.push(piece.to_string());
                }
                seg_start = Some(i);
            }
        }
        if seg_start.is_none() {
            seg_start = Some(i);
        }
        if rt.kind == RawKind::Punct {
            match txt {
                "(" | "[" | "{" => depth += 1,
                ")" | "]" | "}" => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
        seg_end = i;
        i += 1;
    }
    if let Some(s) = seg_start {
        let piece = code_trimmed[raw[s].start as usize..raw[seg_end].end as usize].trim();
        if !piece.is_empty() {
            args.push(piece.to_string());
        }
    }
    if depth != 0 || args.is_empty() {
        return None;
    }
    Some(format!("{canon_tag}({}){trailing_brace}", args.join(", ")))
}

fn is_attr_head(raw: &[RawToken], i: usize, src: &str) -> bool {
    let mut j = i + 1;
    while raw
        .get(j)
        .is_some_and(|t| t.kind == RawKind::Punct && t.text(src) == ".")
        && raw.get(j + 1).is_some_and(|t| t.kind == RawKind::Ident)
    {
        j += 2;
    }
    raw.get(j)
        .is_some_and(|t| t.kind == RawKind::Punct && t.text(src) == "=")
}

fn split_line_comment(line: &str) -> (&str, &str) {
    let bytes = line.as_bytes();
    let mut in_str = false;
    let mut in_tpl = false;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if in_str || in_tpl => i += 2,
            b'"' if !in_tpl => {
                in_str = !in_str;
                i += 1;
            }
            b'`' if !in_str => {
                in_tpl = !in_tpl;
                i += 1;
            }
            b'/' if !in_str && !in_tpl && bytes.get(i + 1) == Some(&b'/') => {
                return (&line[..i], &line[i..]);
            }
            _ => i += 1,
        }
    }
    (line, "")
}

fn line_paren_bracket_delta(code: &str) -> (i32, i32) {
    let bytes = code.as_bytes();
    let mut in_str = false;
    let mut in_tpl = false;
    let mut dp = 0i32;
    let mut db = 0i32;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if in_str || in_tpl => i += 2,
            b'"' if !in_tpl => {
                in_str = !in_str;
                i += 1;
            }
            b'`' if !in_str => {
                in_tpl = !in_tpl;
                i += 1;
            }
            b'(' if !in_str && !in_tpl => {
                dp += 1;
                i += 1;
            }
            b')' if !in_str && !in_tpl => {
                dp -= 1;
                i += 1;
            }
            b'[' if !in_str && !in_tpl => {
                db += 1;
                i += 1;
            }
            b']' if !in_str && !in_tpl => {
                db -= 1;
                i += 1;
            }
            _ => i += 1,
        }
    }
    (dp, db)
}

fn match_simple_option(
    raw: &[RawToken],
    opt_idx: usize,
    src: &str,
) -> Option<(usize, usize, usize)> {
    let open = opt_idx + 1;
    if raw.get(open)?.kind != RawKind::Punct || raw[open].text(src) != "<" {
        return None;
    }
    let mut depth = 1usize;
    let mut j = open + 1;
    while j < raw.len() {
        if raw[j].kind == RawKind::Punct {
            match raw[j].text(src) {
                "<" => depth += 1,
                ">" => {
                    depth -= 1;
                    if depth == 0 {
                        if j > open + 1 {
                            return Some((open + 1, j - 1, j));
                        }
                        return None;
                    }
                }
                _ => {}
            }
        }
        j += 1;
    }
    None
}

fn next_non_ws(raw: &[RawToken], mut i: usize) -> Option<usize> {
    while i < raw.len() {
        if !matches!(raw[i].kind, RawKind::Whitespace | RawKind::Bom) {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn prev_non_ws(raw: &[RawToken], i: usize) -> Option<usize> {
    let mut j = i;
    while j > 0 {
        j -= 1;
        if !matches!(raw[j].kind, RawKind::Whitespace | RawKind::Bom) {
            return Some(j);
        }
    }
    None
}

fn is_line_head(raw: &[RawToken], i: usize, src: &str) -> bool {
    let mut j = i;
    while j > 0 {
        j -= 1;
        match raw[j].kind {
            RawKind::Whitespace | RawKind::Bom => continue,
            RawKind::Newline => return true,
            RawKind::Punct if matches!(raw[j].text(src), ";" | "{") => return true,
            _ => return false,
        }
    }
    true
}

fn is_source_header_line(raw: &[RawToken], i: usize, src: &str) -> bool {
    let line = raw[i].line;
    let mut j = i;
    while j > 0 && raw[j - 1].line == line {
        j -= 1;
    }
    while j < i && matches!(raw[j].kind, RawKind::Whitespace | RawKind::Bom) {
        j += 1;
    }
    raw.get(j)
        .is_some_and(|t| t.kind == RawKind::Ident && t.text(src) == "source")
}

fn is_source_body_word(raw: &[RawToken], i: usize, src: &str) -> bool {
    let line = raw[i].line;
    let mut j = i;
    while j > 0 && raw[j - 1].line == line {
        j -= 1;
    }
    while j < i && matches!(raw[j].kind, RawKind::Whitespace | RawKind::Bom) {
        j += 1;
    }
    raw.get(j).is_some_and(|t| {
        t.kind == RawKind::Ident
            && matches!(
                t.text(src),
                "url" | "method" | "header" | "body" | "pointer" | "keep" | "expect"
            )
    })
}
