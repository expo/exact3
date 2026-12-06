//! Pure CST/token expression rewriters for `migrate_vnext` (`LLP 1217.005` C2).
//!
//! Zero dependency on legacy `crate::parse` or `crate::migrate::migrate`.

use crate::cst::{parse_cst, GreenElement, SyntaxKind};

/// Context controlling expression-level token rewrites.
#[derive(Debug, Clone, Copy)]
pub(super) struct ExprCtx {
    /// Rewrite `and`/`or`/`not` -> `&&`/`||`/`!` (false inside `operation` clauses).
    pub allow_word_bool_ops: bool,
    /// Rewrite `Shape(base, k=v)` -> `{ ...base, k: v }`.
    pub rewrite_shape_copy: bool,
    /// Rewrite `class=` -> `style=` inside bracketed element arguments.
    pub rewrite_class_attr: bool,
}

impl Default for ExprCtx {
    fn default() -> Self {
        Self {
            allow_word_bool_ops: true,
            rewrite_shape_copy: true,
            rewrite_class_attr: false,
        }
    }
}

/// Rewrite an expression source fragment by lexing it through the lossless CST.
pub(super) fn rewrite_expr_str(src: &str, ctx: ExprCtx) -> String {
    let cst = parse_cst(src);
    let mut flat = Vec::new();
    flatten_tokens(cst.root().green(), &mut flat);
    let mut out = String::with_capacity(src.len() + 16);
    rewrite_token_slice(&flat, ctx, &mut out);
    out
}

fn flatten_tokens(node: &crate::cst::GreenNode, out: &mut Vec<GreenElement>) {
    for child in node.children() {
        match child {
            GreenElement::Token(_) => out.push(child.clone()),
            GreenElement::Node(n) => flatten_tokens(n, out),
        }
    }
}

/// Rewrite a flat slice of [`GreenElement`] tokens into `out`.
pub(super) fn rewrite_token_slice(tokens: &[GreenElement], ctx: ExprCtx, out: &mut String) {
    let mut i = 0;
    while i < tokens.len() {
        if let Some((rep, adv)) = try_rewrite_token_run(tokens, i, ctx) {
            out.push_str(&rep);
            i += adv;
            continue;
        }
        match &tokens[i] {
            GreenElement::Token(t) if t.kind() == SyntaxKind::Template => {
                out.push_str(&rewrite_template_token(t.text(), ctx));
            }
            GreenElement::Token(t) => out.push_str(t.text()),
            GreenElement::Node(n) => n.write_text(out),
        }
        i += 1;
    }
}

/// Descend into backtick template `` `...${expr}...` `` interpolations and rewrite each expression.
pub(super) fn rewrite_template_token(raw: &str, ctx: ExprCtx) -> String {
    if !raw.starts_with('`') || !raw.ends_with('`') || raw.len() < 2 || !raw.contains("${") {
        return raw.to_string();
    }
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len() + 16);
    out.push('`');
    let mut i = 1usize;
    let end = bytes.len() - 1;
    while i < end {
        if bytes[i] == b'\\' && i + 1 < end {
            let ch_len = raw[i + 1..].chars().next().map_or(1, char::len_utf8);
            out.push_str(&raw[i..i + 1 + ch_len]);
            i += 1 + ch_len;
            continue;
        }
        if bytes[i] == b'$' && i + 1 < end && bytes[i + 1] == b'{' {
            let expr_start = i + 2;
            if let Some(close) = find_matching_brace(raw, expr_start, end) {
                let inner = &raw[expr_start..close];
                let mut inner_ctx = ctx;
                inner_ctx.rewrite_class_attr = false;
                let rewritten = rewrite_expr_str(inner, inner_ctx);
                out.push_str("${");
                out.push_str(&rewritten);
                out.push('}');
                i = close + 1;
                continue;
            }
        }
        let ch_len = raw[i..].chars().next().map_or(1, char::len_utf8);
        out.push_str(&raw[i..i + ch_len]);
        i += ch_len;
    }
    out.push('`');
    out
}

fn find_matching_brace(raw: &str, start: usize, limit: usize) -> Option<usize> {
    let bytes = raw.as_bytes();
    let mut depth = 1usize;
    let mut i = start;
    while i < limit {
        match bytes[i] {
            b'"' => {
                i += 1;
                while i < limit {
                    if bytes[i] == b'\\' && i + 1 < limit {
                        i += 2;
                    } else if bytes[i] == b'"' {
                        i += 1;
                        break;
                    } else {
                        i += 1;
                    }
                }
            }
            b'`' => {
                if let Some(e) = crate::lexer::template_literal_end(raw, i) {
                    i = (e + 1).min(limit);
                } else {
                    return None;
                }
            }
            b'{' => {
                depth += 1;
                i += 1;
            }
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    None
}

fn prev_sig_token(tokens: &[GreenElement], before: usize) -> Option<&crate::cst::GreenToken> {
    tokens[..before].iter().rev().find_map(|e| match e {
        GreenElement::Token(t) if !t.kind().is_trivia() => Some(t),
        _ => None,
    })
}

fn next_sig_index(tokens: &[GreenElement], after: usize) -> Option<usize> {
    tokens[after..]
        .iter()
        .position(|e| matches!(e, GreenElement::Token(t) if !t.kind().is_trivia()))
        .map(|off| after + off)
}

fn find_matching_delim(
    tokens: &[GreenElement],
    open_idx: usize,
    open: &str,
    close: &str,
) -> Option<usize> {
    let mut depth = 0usize;
    for (j, el) in tokens.iter().enumerate().skip(open_idx) {
        if let GreenElement::Token(t) = el {
            if t.kind() == SyntaxKind::Punct {
                if t.text() == open {
                    depth += 1;
                } else if t.text() == close {
                    depth -= 1;
                    if depth == 0 {
                        return Some(j);
                    }
                }
            }
        }
    }
    None
}

/// Split a token slice at top-level `,` separators.
fn split_top_level_commas(tokens: &[GreenElement]) -> Vec<&[GreenElement]> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (i, el) in tokens.iter().enumerate() {
        if let GreenElement::Token(t) = el {
            if t.kind() == SyntaxKind::Punct {
                match t.text() {
                    "(" | "[" | "{" | "<" => depth += 1,
                    ")" | "]" | "}" | ">" => depth = depth.saturating_sub(1),
                    "," if depth == 0 => {
                        parts.push(&tokens[start..i]);
                        start = i + 1;
                    }
                    _ => {}
                }
            }
        }
    }
    if start < tokens.len() {
        parts.push(&tokens[start..]);
    }
    parts
}

/// Rewrite token-level retired forms in one pass over `children[start..]`.
pub(super) fn try_rewrite_token_run(
    children: &[GreenElement],
    start: usize,
    ctx: ExprCtx,
) -> Option<(String, usize)> {
    let GreenElement::Token(tok) = &children[start] else {
        return None;
    };

    // `!pending(x)` / `!failed(x)` / `!ok(x)` -> `!(x is Pending)`
    if tok.kind() == SyntaxKind::Punct && tok.text() == "!" {
        if let Some(ni) = next_sig_index(children, start + 1) {
            if let Some((pred, adv)) = try_rewrite_status_predicate(children, ni, ctx) {
                return Some((format!("!({pred})"), (ni + adv) - start));
            }
        }
        return None;
    }

    if tok.kind() != SyntaxKind::Ident {
        return None;
    }

    // `class=` -> `style=` inside bracketed element args.
    if ctx.rewrite_class_attr && tok.text() == "class" {
        if let Some(GreenElement::Token(eq)) = children.get(start + 1) {
            if eq.kind() == SyntaxKind::Punct && eq.text() == "=" {
                return Some(("style=".into(), 2));
            }
        }
    }

    // `not pending(x)` -> `!(x is Pending)`
    if ctx.allow_word_bool_ops && tok.text() == "not" {
        // Preserve `not old` in `expect state x == not old` properties.
        if let Some(ni) = next_sig_index(children, start + 1) {
            if matches!(&children[ni], GreenElement::Token(t) if t.kind() == SyntaxKind::Ident && t.text() == "old")
            {
                return None;
            }
            if let Some((pred, adv)) = try_rewrite_status_predicate(children, ni, ctx) {
                return Some((format!("!({pred})"), (ni + adv) - start));
            }
        }
        if let Some(GreenElement::Token(ws)) = children.get(start + 1) {
            if ws.kind() == SyntaxKind::Whitespace && ws.text() == " " {
                return Some(("!".into(), 2));
            }
        }
        return Some(("!".into(), 1));
    }

    if ctx.allow_word_bool_ops {
        match tok.text() {
            "and" => return Some(("&&".into(), 1)),
            "or" => return Some(("||".into(), 1)),
            _ => {}
        }
    }

    // `option<T>` -> `T?` and `list<T>` -> `T[]`
    if matches!(tok.text(), "option" | "list") {
        let suffix = if tok.text() == "option" { "?" } else { "[]" };
        if let Some(GreenElement::Token(open)) = children.get(start + 1) {
            if open.kind() == SyntaxKind::Punct && open.text() == "<" {
                if let Some((inner, end_idx)) = collect_angle_inner(children, start + 2, ctx) {
                    if !inner.is_empty() {
                        return Some((format!("{inner}{suffix}"), end_idx - start));
                    }
                }
            }
        }
    }

    // `pending(x)` / `failed(x)` / `ok(x)` -> `x is Pending` / `Failed` / `Ok`
    if let Some(res) = try_rewrite_status_predicate(children, start, ctx) {
        return Some(res);
    }

    // `trim(x)` free call -> `x.trim()`
    if tok.text() == "trim"
        && !prev_sig_token(children, start)
            .is_some_and(|p| p.kind() == SyntaxKind::Punct && p.text() == ".")
    {
        if matches!(
            children.get(start + 1),
            Some(GreenElement::Token(p)) if p.kind() == SyntaxKind::Punct && p.text() == "("
        ) {
            if let Some(close) = find_matching_delim(children, start + 1, "(", ")") {
                let inner_slice = &children[start + 2..close];
                let args = split_top_level_commas(inner_slice);
                if args.len() == 1 {
                    let mut arg_s = String::new();
                    rewrite_token_slice(args[0], ctx, &mut arg_s);
                    let arg_t = arg_s.trim();
                    let recv = if needs_receiver_parens(arg_t) {
                        format!("({arg_t})")
                    } else {
                        arg_t.to_string()
                    };
                    return Some((format!("{recv}.trim()"), close + 1 - start));
                }
            }
        }
    }

    // Braced inline `match subj { case some(v) => v, case none => fb }` -> `subj ?? fb`
    if tok.text() == "match" {
        if let Some(res) = try_rewrite_braced_match_coalesce(children, start, ctx) {
            return Some(res);
        }
    }

    // `Shape(base, k=v)` or `Ns.Shape(base, k=v)` -> `{ ...base, k: v }`
    if ctx.rewrite_shape_copy && tok.text().starts_with(|c: char| c.is_ascii_uppercase()) {
        if let Some(res) = try_rewrite_shape_copy(children, start, ctx) {
            return Some(res);
        }
    }

    None
}

fn collect_angle_inner(
    children: &[GreenElement],
    mut j: usize,
    ctx: ExprCtx,
) -> Option<(String, usize)> {
    let mut depth = 1usize;
    let mut inner = String::new();
    while j < children.len() && depth > 0 {
        let GreenElement::Token(t) = &children[j] else {
            return None;
        };
        if t.kind() == SyntaxKind::Punct && t.text() == "<" {
            depth += 1;
            inner.push_str(t.text());
        } else if t.kind() == SyntaxKind::Punct && t.text() == ">" {
            depth -= 1;
            if depth > 0 {
                inner.push_str(t.text());
            }
        } else if let Some((rep, adv)) = try_rewrite_token_run(children, j, ctx) {
            inner.push_str(&rep);
            j += adv;
            continue;
        } else {
            inner.push_str(t.text());
        }
        j += 1;
    }
    (depth == 0).then_some((inner, j))
}

fn try_rewrite_status_predicate(
    children: &[GreenElement],
    start: usize,
    ctx: ExprCtx,
) -> Option<(String, usize)> {
    let GreenElement::Token(tok) = &children[start] else {
        return None;
    };
    if tok.kind() != SyntaxKind::Ident {
        return None;
    }
    let state = match tok.text() {
        "pending" => "Pending",
        "failed" => "Failed",
        "ok" => "Ok",
        _ => return None,
    };
    if prev_sig_token(children, start)
        .is_some_and(|p| p.kind() == SyntaxKind::Punct && p.text() == ".")
    {
        return None;
    }
    if !matches!(
        children.get(start + 1),
        Some(GreenElement::Token(p)) if p.kind() == SyntaxKind::Punct && p.text() == "("
    ) {
        return None;
    }
    let close = find_matching_delim(children, start + 1, "(", ")")?;
    let inner_slice = &children[start + 2..close];
    let args = split_top_level_commas(inner_slice);
    if args.len() != 1 {
        return None;
    }
    let mut arg_s = String::new();
    rewrite_token_slice(args[0], ctx, &mut arg_s);
    let arg_t = arg_s.trim();
    if arg_t.is_empty() {
        return None;
    }
    let subj = if needs_receiver_parens(arg_t) {
        format!("({arg_t})")
    } else {
        arg_t.to_string()
    };
    Some((format!("{subj} is {state}"), close + 1 - start))
}

fn try_rewrite_shape_copy(
    children: &[GreenElement],
    start: usize,
    ctx: ExprCtx,
) -> Option<(String, usize)> {
    // Support either `Shape(base, k=v)` or `Ns.Shape(base, k=v)`.
    let open_idx = if matches!(
        children.get(start + 1),
        Some(GreenElement::Token(p)) if p.kind() == SyntaxKind::Punct && p.text() == "("
    ) {
        // Avoid double-matching the `Shape` part of `Ns.Shape(...)` if `Ns` is preceded by `.`.
        if prev_sig_token(children, start)
            .is_some_and(|p| p.kind() == SyntaxKind::Punct && p.text() == ".")
        {
            return None;
        }
        start + 1
    } else if matches!(
        children.get(start + 1),
        Some(GreenElement::Token(p)) if p.kind() == SyntaxKind::Punct && p.text() == "."
    ) && matches!(
        children.get(start + 2),
        Some(GreenElement::Token(id)) if id.kind() == SyntaxKind::Ident && id.text().starts_with(|c: char| c.is_ascii_uppercase())
    ) && matches!(
        children.get(start + 3),
        Some(GreenElement::Token(p)) if p.kind() == SyntaxKind::Punct && p.text() == "("
    ) {
        start + 3
    } else {
        return None;
    };

    let close = find_matching_delim(children, open_idx, "(", ")")?;
    let inner = &children[open_idx + 1..close];
    let parts = split_top_level_commas(inner);
    if parts.len() < 2 {
        return None;
    }
    // First arg must be positional (no top-level `=`), and every remaining arg must be `ident = expr`.
    if find_top_level_assign(parts[0]).is_some() {
        return None;
    }
    let mut base = String::new();
    let mut sub_ctx = ctx;
    sub_ctx.rewrite_class_attr = false;
    rewrite_token_slice(parts[0], sub_ctx, &mut base);
    let base = base.trim();
    if base.is_empty() {
        return None;
    }
    let mut fields = Vec::with_capacity(parts.len() - 1);
    for part in &parts[1..] {
        let eq = find_top_level_assign(part)?;
        let lhs = part[..eq]
            .iter()
            .filter_map(|e| match e {
                GreenElement::Token(t) if !t.kind().is_trivia() => Some(t.text()),
                _ => None,
            })
            .collect::<Vec<_>>();
        if lhs.len() != 1 {
            return None;
        }
        let field_name = lhs[0];
        let mut val = String::new();
        rewrite_token_slice(&part[eq + 1..], sub_ctx, &mut val);
        let val = val.trim();
        if val.is_empty() {
            return None;
        }
        fields.push(format!("{field_name}: {val}"));
    }
    Some((
        format!("{{ ...{base}, {} }}", fields.join(", ")),
        close + 1 - start,
    ))
}

fn find_top_level_assign(tokens: &[GreenElement]) -> Option<usize> {
    let mut depth = 0usize;
    for (i, el) in tokens.iter().enumerate() {
        if let GreenElement::Token(t) = el {
            if t.kind() == SyntaxKind::Punct {
                match t.text() {
                    "(" | "[" | "{" => depth += 1,
                    ")" | "]" | "}" => depth = depth.saturating_sub(1),
                    "=" if depth == 0 => return Some(i),
                    _ => {}
                }
            }
        }
    }
    None
}

/// Rewrite braced `match subj { case some(v) => v, case none => fallback }` -> `subj ?? fallback`.
fn try_rewrite_braced_match_coalesce(
    children: &[GreenElement],
    start: usize,
    ctx: ExprCtx,
) -> Option<(String, usize)> {
    // Scan forward to `{` at depth 0 (stop on newline).
    let mut depth = 0usize;
    let mut brace_idx = None;
    for (j, el) in children.iter().enumerate().skip(start + 1) {
        if let GreenElement::Token(t) = el {
            if t.kind() == SyntaxKind::Newline && depth == 0 {
                break;
            }
            if t.kind() == SyntaxKind::Punct {
                match t.text() {
                    "(" | "[" => depth += 1,
                    ")" | "]" => {
                        if depth == 0 {
                            break;
                        }
                        depth -= 1;
                    }
                    "{" if depth == 0 => {
                        brace_idx = Some(j);
                        break;
                    }
                    _ => {}
                }
            }
        }
    }
    let brace_idx = brace_idx?;
    let close = find_matching_delim(children, brace_idx, "{", "}")?;
    let mut sub_ctx = ctx;
    sub_ctx.rewrite_class_attr = false;
    let mut subj = String::new();
    rewrite_token_slice(&children[start + 1..brace_idx], sub_ctx, &mut subj);
    let subj = subj.trim();
    if subj.is_empty() {
        return None;
    }

    let arms = split_top_level_commas(&children[brace_idx + 1..close]);
    let arms: Vec<&[GreenElement]> = arms
        .into_iter()
        .filter(|a| {
            a.iter()
                .any(|e| matches!(e, GreenElement::Token(t) if !t.kind().is_trivia()))
        })
        .collect();
    if arms.len() != 2 {
        return None;
    }
    let mut some_identity = false;
    let mut none_body: Option<String> = None;
    for arm in arms {
        let arrow = arm.iter().position(
            |e| matches!(e, GreenElement::Token(t) if t.kind() == SyntaxKind::Punct && t.text() == "=>"),
        )?;
        let pat_tokens: Vec<&str> = arm[..arrow]
            .iter()
            .filter_map(|e| match e {
                GreenElement::Token(t) if !t.kind().is_trivia() => Some(t.text()),
                _ => None,
            })
            .collect();
        let pat = match pat_tokens.first().copied() {
            Some("case") => &pat_tokens[1..],
            _ => &pat_tokens[..],
        };
        let mut body = String::new();
        rewrite_token_slice(&arm[arrow + 1..], sub_ctx, &mut body);
        let body = body.trim().to_string();
        match pat {
            ["some", "(", var, ")"] if body == *var => some_identity = true,
            ["none"] => none_body = Some(body),
            _ => return None,
        }
    }
    if some_identity {
        if let Some(fb) = none_body {
            let lhs = if needs_receiver_parens(subj) {
                format!("({subj})")
            } else {
                subj.to_string()
            };
            return Some((format!("{lhs} ?? {fb}"), close + 1 - start));
        }
    }
    None
}

fn needs_receiver_parens(expr: &str) -> bool {
    let mut depth = 0usize;
    let mut in_str = false;
    for ch in expr.chars() {
        match ch {
            '"' => in_str = !in_str,
            '(' | '[' | '{' if !in_str => depth += 1,
            ')' | ']' | '}' if !in_str => depth = depth.saturating_sub(1),
            ' ' | '\t' | '+' | '-' | '*' | '/' | '?' | ':' | '&' | '|' if !in_str && depth == 0 => {
                return true;
            }
            _ => {}
        }
    }
    false
}
