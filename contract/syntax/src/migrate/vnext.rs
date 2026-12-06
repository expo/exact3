//! Mechanical Contract vNext source migration (`LLP 1216.000` §3, D1/D2/F3/F4).
//!
//! Rewrites legacy Contract spellings onto Contract vNext while preserving comments,
//! blank lines, and exact literal spellings:
//! - `and` / `or` / `not` -> `&&` / `||` / `!`
//! - `option<T>` -> `T?`
//! - `text ... role="heading" aria-level=N` -> `hN(...)`
//! - space-separated element calls (`button "Save" press=save`) -> `button("Save", press=save)`
//! - block `case some(x)` / `case none` -> `some(x) =>` / `none =>`

use crate::cst::{parse_cst, GreenElement, GreenNode, SyntaxKind};
use crate::SyntaxError;

/// Mechanically migrate Contract source to Contract vNext syntax (`LLP 1216.000`).
pub fn migrate_vnext(src: &str) -> Result<String, Vec<SyntaxError>> {
    // First apply any existing retired-spelling edits (`list<T>`, `when`/`each`, press paints).
    let base = match crate::migrate::migrate(src) {
        Ok(s) => s,
        Err(_) => src.to_string(),
    };
    let cst = parse_cst(&base);
    let mut out = String::with_capacity(base.len() + 64);
    rewrite_node(cst.root().green(), &mut out);
    // Validate that the migrated output parses cleanly.
    crate::parse(&out).map_err(|e| vec![e])?;
    Ok(out)
}

fn rewrite_node(node: &GreenNode, out: &mut String) {
    match node.kind() {
        SyntaxKind::ElementNode => rewrite_element_node(node, out),
        SyntaxKind::MatchArm => rewrite_match_arm(node, out),
        _ => {
            let children = node.children();
            let mut i = 0;
            while i < children.len() {
                if let Some((replacement, advance)) = try_rewrite_token_run(children, i) {
                    out.push_str(&replacement);
                    i += advance;
                    continue;
                }
                match &children[i] {
                    GreenElement::Token(t) => out.push_str(t.text()),
                    GreenElement::Node(n) => rewrite_node(n, out),
                }
                i += 1;
            }
        }
    }
}

/// Rewrite token-level retired forms (`and`/`or`/`not` -> `&&`/`||`/`!`, `option<T>` -> `T?`).
fn try_rewrite_token_run(children: &[GreenElement], start: usize) -> Option<(String, usize)> {
    let GreenElement::Token(tok) = &children[start] else {
        return None;
    };
    if tok.kind() != SyntaxKind::Ident {
        return None;
    }
    match tok.text() {
        "and" => return Some(("&&".into(), 1)),
        "or" => return Some(("||".into(), 1)),
        "not" => {
            // `not expr` -> `!expr` (consume one following single space if present).
            if let Some(GreenElement::Token(ws)) = children.get(start + 1) {
                if ws.kind() == SyntaxKind::Whitespace && ws.text() == " " {
                    return Some(("!".into(), 2));
                }
            }
            return Some(("!".into(), 1));
        }
        "option" => {
            if let Some(GreenElement::Token(open)) = children.get(start + 1) {
                if open.kind() == SyntaxKind::Punct && open.text() == "<" {
                    let mut depth = 1usize;
                    let mut j = start + 2;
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
                        } else if let Some((rep, adv)) = try_rewrite_token_run(children, j) {
                            inner.push_str(&rep);
                            j += adv;
                            continue;
                        } else {
                            inner.push_str(t.text());
                        }
                        j += 1;
                    }
                    if depth == 0 && !inner.is_empty() {
                        return Some((format!("{inner}?"), j - start));
                    }
                }
            }
        }
        _ => {}
    }
    None
}

fn rewrite_match_arm(node: &GreenNode, out: &mut String) {
    let children = node.children();
    // Rewrite `case some(x)\n` -> `some(x) =>\n` and `case none\n` -> `none =>\n`.
    let mut head_end = 0;
    while head_end < children.len() {
        if let GreenElement::Node(_) = children[head_end] {
            break;
        }
        head_end += 1;
    }
    let header_tokens = &children[..head_end];
    let first_ident = header_tokens
        .iter()
        .position(|e| matches!(e, GreenElement::Token(t) if t.kind() == SyntaxKind::Ident && t.text() == "case"));
    let already_arrow = header_tokens
        .iter()
        .any(|e| matches!(e, GreenElement::Token(t) if t.kind() == SyntaxKind::Punct && t.text() == "=>"));
    if let Some(case_idx) = first_ident {
        if !already_arrow {
            // Leading trivia before `case`.
            for el in &header_tokens[..case_idx] {
                el.write_text(out);
            }
            // Skip `case` and single space after it.
            let mut j = case_idx + 1;
            if matches!(
                header_tokens.get(j),
                Some(GreenElement::Token(t)) if t.kind() == SyntaxKind::Whitespace
            ) {
                j += 1;
            }
            // Emit pattern up to trailing comment/newline.
            let mut last_sig = j;
            for (k, el) in header_tokens.iter().enumerate().skip(j) {
                if let GreenElement::Token(t) = el {
                    if !t.kind().is_trivia() {
                        last_sig = k;
                    }
                }
            }
            for el in &header_tokens[j..=last_sig] {
                el.write_text(out);
            }
            out.push_str(" =>");
            for el in &header_tokens[last_sig + 1..] {
                el.write_text(out);
            }
            for child in &children[head_end..] {
                match child {
                    GreenElement::Token(t) => out.push_str(t.text()),
                    GreenElement::Node(n) => rewrite_node(n, out),
                }
            }
            return;
        }
    }
    for child in children {
        match child {
            GreenElement::Token(t) => out.push_str(t.text()),
            GreenElement::Node(n) => rewrite_node(n, out),
        }
    }
}

fn rewrite_element_node(node: &GreenNode, out: &mut String) {
    let children = node.children();
    // Split header tokens (before nested structural children).
    let mut head_end = 0;
    while head_end < children.len() {
        if let GreenElement::Node(_) = children[head_end] {
            break;
        }
        head_end += 1;
    }
    let header = &children[..head_end];
    let tag_idx = header
        .iter()
        .position(|e| matches!(e, GreenElement::Token(t) if t.kind() == SyntaxKind::Ident));
    let Some(tag_idx) = tag_idx else {
        for el in children {
            match el {
                GreenElement::Token(t) => out.push_str(t.text()),
                GreenElement::Node(n) => rewrite_node(n, out),
            }
        }
        return;
    };
    let GreenElement::Token(tag_tok) = &header[tag_idx] else {
        unreachable!()
    };
    let tag = tag_tok.text();
    // Already Option A′ (`tag(...)`) or bare container (`column\n`) or state/part (`:disabled`, `::placeholder`).
    let next_is_paren = matches!(
        header.get(tag_idx + 1),
        Some(GreenElement::Token(t)) if t.kind() == SyntaxKind::Punct && t.text() == "("
    );
    let has_args = header[tag_idx + 1..]
        .iter()
        .any(|e| matches!(e, GreenElement::Token(t) if !t.kind().is_trivia()));
    if next_is_paren || !has_args {
        // Still rewrite tokens (`and`/`or`/`not`/`option<T>`) inside header and children.
        let mut i = 0;
        while i < children.len() {
            if let Some((rep, adv)) = try_rewrite_token_run(children, i) {
                out.push_str(&rep);
                i += adv;
                continue;
            }
            match &children[i] {
                GreenElement::Token(t) => out.push_str(t.text()),
                GreenElement::Node(n) => rewrite_node(n, out),
            }
            i += 1;
        }
        return;
    }

    // Collect space-separated arguments on the element's head into comma-separated args.
    let mut last_sig = tag_idx;
    for (k, el) in header.iter().enumerate().skip(tag_idx + 1) {
        if let GreenElement::Token(t) = el {
            if !t.kind().is_trivia() {
                last_sig = k;
            }
        }
    }
    let arg_tokens = &header[tag_idx + 1..=last_sig];
    let args = split_space_separated_args(arg_tokens);

    // Upgrade `text ... role="heading" aria-level=N` -> `hN(...)` when literal level 1..=6.
    let mut final_tag = tag.to_string();
    let mut filtered_args = args;
    if tag == "list" {
        for arg in &mut filtered_args {
            if arg.trim() == "appearance=\"grouped\"" {
                *arg = "listStyle=\"inset-grouped\"".into();
            }
        }
    }
    if tag == "text" {
        let is_heading = filtered_args.iter().any(|a| a.trim() == "role=\"heading\"");
        let level = filtered_args.iter().find_map(|a| {
            let v = a.trim().strip_prefix("aria-level=")?;
            match v {
                "1" | "2" | "3" | "4" | "5" | "6" => Some(v.to_string()),
                _ => None,
            }
        });
        if is_heading {
            if let Some(lvl) = level {
                final_tag = format!("h{lvl}");
                filtered_args.retain(|a| {
                    let t = a.trim();
                    t != "role=\"heading\"" && !t.starts_with("aria-level=")
                });
            }
        }
    }

    // Emit leading whitespace before tag.
    for el in &header[..tag_idx] {
        el.write_text(out);
    }
    out.push_str(&final_tag);
    out.push('(');
    for (idx, arg) in filtered_args.iter().enumerate() {
        if idx > 0 {
            out.push_str(", ");
        }
        out.push_str(arg.trim());
    }
    out.push(')');
    // Emit trailing comment/newline on the header line.
    for el in &header[last_sig + 1..] {
        el.write_text(out);
    }
    // Emit children.
    for child in &children[head_end..] {
        match child {
            GreenElement::Token(t) => out.push_str(t.text()),
            GreenElement::Node(n) => rewrite_node(n, out),
        }
    }
}

/// Split space-separated element header tokens (`"Hi" color="red" gap=8`) into
/// discrete argument strings, keeping operators and bracketed expressions intact.
fn split_space_separated_args(tokens: &[GreenElement]) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut depth = 0usize;
    let mut i = 0;
    while i < tokens.len() {
        // Rewrite `and`/`or`/`not`/`option<T>` inside arguments as we go.
        if let Some((rep, adv)) = try_rewrite_token_run(tokens, i) {
            current.push_str(&rep);
            i += adv;
            continue;
        }
        let GreenElement::Token(t) = &tokens[i] else {
            i += 1;
            continue;
        };
        if depth == 0 && t.kind() == SyntaxKind::Whitespace {
            // Check whether the next non-trivia token starts a new argument (`name=` or a standalone flag/expr)
            // versus continuing an infix expression (`+`, `==`, `?`, `:`, `&&`, `||`, `and`, `or`).
            let next_sig = tokens[i + 1..]
                .iter()
                .position(|e| matches!(e, GreenElement::Token(tok) if !tok.kind().is_trivia()));
            let next_idx = next_sig.map(|off| i + 1 + off);
            let prev_is_infix = current.trim_end().ends_with(|c: char| {
                matches!(
                    c,
                    '+' | '-' | '*' | '/' | '%' | '=' | '?' | ':' | '&' | '|' | '<' | '>' | '!'
                )
            });
            let next_is_infix = next_idx.is_some_and(|ni| match &tokens[ni] {
                GreenElement::Token(nt) if nt.kind() == SyntaxKind::Punct => matches!(
                    nt.text(),
                    "+" | "-"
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
                        | "?"
                        | ":"
                        | "??"
                        | "?."
                        | "."
                ),
                GreenElement::Token(nt) if nt.kind() == SyntaxKind::Ident => {
                    matches!(nt.text(), "and" | "or")
                }
                _ => false,
            });
            if !current.trim().is_empty() && !prev_is_infix && !next_is_infix {
                args.push(std::mem::take(&mut current));
                i += 1;
                continue;
            }
            if !current.is_empty() {
                current.push_str(t.text());
            }
            i += 1;
            continue;
        }
        if t.kind() == SyntaxKind::Punct {
            match t.text() {
                "(" | "[" | "{" => depth += 1,
                ")" | "]" | "}" => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
        if t.kind() == SyntaxKind::Ident
            && t.text() == "autofocus"
            && depth == 0
            && current.trim().is_empty()
        {
            let next_eq = matches!(
                tokens.get(i + 1),
                Some(GreenElement::Token(nt)) if nt.kind() == SyntaxKind::Punct && nt.text() == "="
            );
            if !next_eq {
                current.push_str("autofocus=true");
                i += 1;
                continue;
            }
        }
        current.push_str(t.text());
        i += 1;
    }
    if !current.trim().is_empty() {
        args.push(current);
    }
    args
}
