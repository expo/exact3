//! Self-contained CST-only Contract vNext source migration (`LLP 1217.000`, `LLP 1217.005` C2).
//!
//! Operates strictly on the lossless green/red CST and token stream with zero dependency
//! on legacy `crate::parse` or `crate::migrate::migrate`, validating output through
//! `crate::parse_strict`.

use std::collections::{BTreeSet, HashMap};

use crate::cst::{parse_cst, GreenElement, GreenNode, SyntaxKind};
use crate::grammar::{section_package, tag_package, top_level_package, VocabPackage};
use crate::{Span, SyntaxError};

use super::vnext_expr::{
    rewrite_expr_str, rewrite_template_token, rewrite_token_slice, try_rewrite_token_run, ExprCtx,
};

/// Options controlling [`migrate_vnext_with_options`].
#[derive(Debug, Clone, Copy, Default)]
pub struct MigrateOptions {
    /// Rewrite the primary root `component Name` declaration to `app Name`.
    pub root: bool,
}

/// Mechanically migrate Contract source to strict Exact 3 vNext syntax (`LLP 1217.005` C2).
pub fn migrate_vnext(src: &str) -> Result<String, Vec<SyntaxError>> {
    migrate_vnext_with_options(src, MigrateOptions::default())
}

/// Mechanically migrate Contract source with explicit [`MigrateOptions`].
pub fn migrate_vnext_with_options(
    src: &str,
    opts: MigrateOptions,
) -> Result<String, Vec<SyntaxError>> {
    let cst = parse_cst(src);
    let root_red = cst.root();
    let root = root_red.green();

    // 1. Collect required non-core vocabulary packages via the shared P15 `grammar` table.
    let mut needed_pkgs = BTreeSet::new();
    let mut imported_pkgs = BTreeSet::new();
    let mut has_explicit_app = false;
    scan_file_metadata(
        root,
        &mut needed_pkgs,
        &mut imported_pkgs,
        &mut has_explicit_app,
    );
    let missing_pkgs: Vec<&'static str> = needed_pkgs
        .into_iter()
        .map(VocabPackage::name)
        .filter(|name| !imported_pkgs.contains(*name))
        .collect();

    // 2. Walk and rewrite the CST strictly from tokens/nodes.
    let mut state = RewriteState {
        opts,
        promoted_root: has_explicit_app,
        errors: Vec::new(),
    };
    let mut body = String::with_capacity(src.len() + 128);
    rewrite_file_root(root, &missing_pkgs, &mut state, &mut body);
    if !state.errors.is_empty() {
        return Err(state.errors);
    }

    // 3. Hard post-migration validation through strict Exact 3 parser.
    crate::parse_strict(&body).map_err(|e| vec![e])?;
    Ok(body)
}

struct RewriteState {
    opts: MigrateOptions,
    promoted_root: bool,
    errors: Vec<SyntaxError>,
}

fn scan_file_metadata(
    node: &GreenNode,
    needed: &mut BTreeSet<VocabPackage>,
    imported: &mut BTreeSet<String>,
    has_app: &mut bool,
) {
    match node.kind() {
        SyntaxKind::UseDecl => {
            let sig = sig_tokens(node.children());
            if sig.len() == 2 && sig[0].text() == "use" && sig[1].kind() == SyntaxKind::Str {
                let path = sig[1].text().trim_matches('"');
                if crate::grammar::is_vocab_package(path) {
                    imported.insert(path.to_string());
                }
            }
        }
        SyntaxKind::ComponentDecl => {
            if let Some(first) = first_sig_token(node.children()) {
                if first.text() == "app" {
                    *has_app = true;
                }
                let pkg = top_level_package(first.text());
                if pkg != VocabPackage::Core {
                    needed.insert(pkg);
                }
            }
        }
        SyntaxKind::OtherDecl => {
            if let Some(first) = first_sig_token(node.children()) {
                let pkg = top_level_package(first.text());
                if pkg != VocabPackage::Core {
                    needed.insert(pkg);
                }
            }
        }
        SyntaxKind::Section => {
            if let Some(first) = first_sig_token(node.children()) {
                let pkg = section_package(first.text());
                if pkg != VocabPackage::Core {
                    needed.insert(pkg);
                }
            }
        }
        SyntaxKind::ElementNode => {
            if let Some(tag) = first_sig_token(node.children()) {
                if tag.kind() == SyntaxKind::Ident {
                    if let Some(pkg) = tag_package(tag.text()) {
                        if pkg != VocabPackage::Core {
                            needed.insert(pkg);
                        }
                    }
                }
            }
        }
        _ => {}
    }
    for child in node.children() {
        if let GreenElement::Node(n) = child {
            scan_file_metadata(n, needed, imported, has_app);
        }
    }
}

fn rewrite_file_root(
    root: &GreenNode,
    missing_pkgs: &[&'static str],
    state: &mut RewriteState,
    out: &mut String,
) {
    let mut inserted_pkgs = missing_pkgs.is_empty();
    let ctx = ExprCtx::default();
    for child in root.children() {
        if !inserted_pkgs && matches!(child, GreenElement::Node(_)) {
            for pkg in missing_pkgs {
                out.push_str(&format!("use \"{pkg}\"\n"));
            }
            inserted_pkgs = true;
        }
        match child {
            GreenElement::Token(t) => out.push_str(t.text()),
            GreenElement::Node(n) => rewrite_node(n, ctx, state, out),
        }
    }
    if !inserted_pkgs {
        for pkg in missing_pkgs {
            out.push_str(&format!("use \"{pkg}\"\n"));
        }
    }
}

fn rewrite_node(node: &GreenNode, ctx: ExprCtx, state: &mut RewriteState, out: &mut String) {
    match node.kind() {
        SyntaxKind::UseDecl => rewrite_use_decl(node, out),
        SyntaxKind::ComponentDecl => rewrite_component_decl(node, ctx, state, out),
        SyntaxKind::OperationDecl => {
            let mut op_ctx = ctx;
            op_ctx.allow_word_bool_ops = false;
            rewrite_generic(node, op_ctx, state, out);
        }
        SyntaxKind::PropertyDecl => rewrite_property_decl(node, ctx, state, out),
        SyntaxKind::TestDecl => rewrite_test_decl(node, ctx, state, out),
        SyntaxKind::ElementNode => rewrite_element_node(node, ctx, state, out),
        SyntaxKind::ComponentUseNode => rewrite_component_use_node(node, ctx, state, out),
        SyntaxKind::MatchArm => rewrite_match_arm(node, ctx, state, out),
        SyntaxKind::IfNode => rewrite_if_node(node, ctx, state, out),
        SyntaxKind::ForNode => rewrite_for_node(node, ctx, state, out),
        SyntaxKind::DeclItem => rewrite_decl_item(node, ctx, state, out),
        _ => rewrite_generic(node, ctx, state, out),
    }
}

fn rewrite_generic(node: &GreenNode, ctx: ExprCtx, state: &mut RewriteState, out: &mut String) {
    let children = node.children();
    // Rewrite non-coalesceable braced `match` on single-line RHS (`derive x = match ... { ... }`).
    if let Some(rewritten) = try_rewrite_line_braced_match(children, ctx) {
        out.push_str(&rewritten);
        return;
    }
    let mut i = 0;
    while i < children.len() {
        if let Some((rep, adv)) = try_rewrite_token_run(children, i, ctx) {
            out.push_str(&rep);
            i += adv;
            continue;
        }
        match &children[i] {
            GreenElement::Token(t) if t.kind() == SyntaxKind::Template => {
                out.push_str(&rewrite_template_token(t.text(), ctx));
            }
            GreenElement::Token(t) => out.push_str(t.text()),
            GreenElement::Node(n) => rewrite_node(n, ctx, state, out),
        }
        i += 1;
    }
}

/// Rewrite unbraced `use A, B from "./path"` -> `use { A, B } from "./path"`.
fn rewrite_use_decl(node: &GreenNode, out: &mut String) {
    let children = node.children();
    let use_idx = children
        .iter()
        .position(|e| matches!(e, GreenElement::Token(t) if t.kind() == SyntaxKind::Ident && t.text() == "use"));
    let from_idx = children
        .iter()
        .position(|e| matches!(e, GreenElement::Token(t) if t.kind() == SyntaxKind::Ident && t.text() == "from"));
    if let (Some(ui), Some(fi)) = (use_idx, from_idx) {
        let between = &children[ui + 1..fi];
        let already_braced = between
            .iter()
            .any(|e| matches!(e, GreenElement::Token(t) if t.kind() == SyntaxKind::Punct && t.text() == "{"));
        if !already_braced {
            let names: String = between
                .iter()
                .map(|e| match e {
                    GreenElement::Token(t) => t.text(),
                    GreenElement::Node(_) => "",
                })
                .collect();
            let trimmed = names.trim();
            if !trimmed.is_empty() {
                for el in &children[..=ui] {
                    el.write_text(out);
                }
                out.push_str(" { ");
                out.push_str(trimmed);
                out.push_str(" } ");
                for el in &children[fi..] {
                    el.write_text(out);
                }
                return;
            }
        }
    }
    node.write_text(out);
}

#[derive(Debug)]
struct ToolSpec {
    tool_name: String,
    consequence: String,
    modifiers: Vec<String>,
    description: String,
    target_action: String,
    returns: Option<String>,
    fails: Option<String>,
    available: Option<String>,
}

impl ToolSpec {
    fn format_expose(&self) -> String {
        let mut parts = Vec::new();
        parts.push(self.consequence.clone());
        for m in &self.modifiers {
            parts.push(m.clone());
        }
        parts.push(self.description.clone());
        if self.tool_name != self.target_action {
            parts.push(format!("name=\"{}\"", self.tool_name));
        }
        if let Some(r) = &self.returns {
            parts.push(format!("returns={r}"));
        }
        if let Some(f) = &self.fails {
            parts.push(format!("fails={f}"));
        }
        if let Some(a) = &self.available {
            parts.push(format!("available={a}"));
        }
        format!("expose({})", parts.join(", "))
    }
}

fn rewrite_component_decl(
    node: &GreenNode,
    ctx: ExprCtx,
    state: &mut RewriteState,
    out: &mut String,
) {
    let children = node.children();
    let head_end = children
        .iter()
        .position(|e| matches!(e, GreenElement::Node(_)))
        .unwrap_or(children.len());
    let header = &children[..head_end];
    let body = &children[head_end..];

    // 1. Collect standalone `props` section items.
    let mut folded_props: Vec<String> = Vec::new();
    // 2. Collect standalone `tool` declarations keyed by target action.
    let mut tools_by_action: HashMap<String, Vec<ToolSpec>> = HashMap::new();
    let mut action_names: BTreeSet<String> = BTreeSet::new();

    for el in body {
        let GreenElement::Node(sec) = el else {
            continue;
        };
        if sec.kind() != SyntaxKind::Section {
            continue;
        }
        let Some(head) = first_sig_token(sec.children()) else {
            continue;
        };
        match head.text() {
            "props" => {
                for child in sec.children() {
                    if let GreenElement::Node(item) = child {
                        let mut item_text = String::new();
                        rewrite_generic(item, ctx, state, &mut item_text);
                        let trimmed = item_text.trim();
                        if !trimmed.is_empty() {
                            folded_props.push(trimmed.to_string());
                        }
                    }
                }
            }
            "action" => {
                let sig = sig_tokens(sec.children());
                if let Some(name_tok) = sig.get(1) {
                    if name_tok.kind() == SyntaxKind::Ident {
                        action_names.insert(name_tok.text().to_string());
                    }
                }
            }
            "tool" => match parse_tool_section(sec, ctx) {
                Ok(spec) => {
                    tools_by_action
                        .entry(spec.target_action.clone())
                        .or_default()
                        .push(spec);
                }
                Err(err) => state.errors.push(err),
            },
            _ => {}
        }
    }

    // Refuse >1 standalone `tool` targeting the same action (`LLP 1217.005` C2.3).
    let mut single_tools: HashMap<String, ToolSpec> = HashMap::new();
    for (target, mut list) in tools_by_action {
        if list.len() > 1 {
            state.errors.push(SyntaxError {
                id: "migrate-duplicate-tool",
                message: format!(
                    "multiple standalone `tool` declarations target action `{target}`: split into distinct actions before migrating to `expose(...)`"
                ),
                span: Span::default(),
            });
            continue;
        }
        if !action_names.contains(&target) {
            state.errors.push(SyntaxError {
                id: "migrate-missing-tool-action",
                message: format!(
                    "standalone `tool` targets missing action `{target}` in this component"
                ),
                span: Span::default(),
            });
            continue;
        }
        single_tools.insert(target, list.remove(0));
    }

    // 3. Emit rewritten component header (handling `--root` and folded `props`).
    emit_component_header(header, &folded_props, ctx, state, out);

    // 4. Emit component body sections (dropping folded `props`/`tool`, attaching `expose(...)`).
    for el in body {
        match el {
            GreenElement::Token(t) => out.push_str(t.text()),
            GreenElement::Node(sec) => {
                if sec.kind() == SyntaxKind::Section {
                    if let Some(head) = first_sig_token(sec.children()) {
                        match head.text() {
                            "props" | "tool" => continue,
                            "action" => {
                                let sig = sig_tokens(sec.children());
                                let act_name = sig
                                    .get(1)
                                    .filter(|t| t.kind() == SyntaxKind::Ident)
                                    .map(|t| t.text());
                                if let Some(spec) = act_name.and_then(|n| single_tools.get(n)) {
                                    rewrite_action_with_expose(sec, spec, ctx, state, out);
                                    continue;
                                }
                            }
                            "always" | "after" | "never" => {
                                rewrite_property_decl(sec, ctx, state, out);
                                continue;
                            }
                            _ => {}
                        }
                    }
                }
                rewrite_node(sec, ctx, state, out);
            }
        }
    }
}

fn emit_component_header(
    header: &[GreenElement],
    folded_props: &[String],
    ctx: ExprCtx,
    state: &mut RewriteState,
    out: &mut String,
) {
    let mut header_str = String::new();
    let mut promoted_here = false;
    let mut i = 0;
    while i < header.len() {
        if !state.promoted_root
            && state.opts.root
            && !promoted_here
            && matches!(&header[i], GreenElement::Token(t) if t.kind() == SyntaxKind::Ident && t.text() == "component")
        {
            header_str.push_str("app");
            state.promoted_root = true;
            promoted_here = true;
            i += 1;
            continue;
        }
        if let Some((rep, adv)) = try_rewrite_token_run(header, i, ctx) {
            header_str.push_str(&rep);
            i += adv;
            continue;
        }
        header[i].write_text(&mut header_str);
        i += 1;
    }

    if folded_props.is_empty() {
        out.push_str(&header_str);
        return;
    }

    // Splice folded props before any trailing comment/newline (or inside existing `(...)`).
    let line_end = header_str.find(['\r', '\n']).unwrap_or(header_str.len());
    let head_line = &header_str[..line_end];
    let rest = &header_str[line_end..];
    let code_end = head_line.find("//").unwrap_or(head_line.len());
    let code = head_line[..code_end].trim_end();
    let trailing = &head_line[code.len()..];

    if let Some(close_paren) = code.rfind(')') {
        let before_close = code[..close_paren].trim_end();
        let sep = if before_close.ends_with('(') {
            ""
        } else {
            ", "
        };
        out.push_str(before_close);
        out.push_str(sep);
        out.push_str(&folded_props.join(", "));
        out.push(')');
        out.push_str(&code[close_paren + 1..]);
    } else {
        out.push_str(code);
        out.push('(');
        out.push_str(&folded_props.join(", "));
        out.push(')');
    }
    out.push_str(trailing);
    out.push_str(rest);
}

fn parse_tool_section(sec: &GreenNode, ctx: ExprCtx) -> Result<ToolSpec, SyntaxError> {
    let mut text = String::new();
    sec.write_text(&mut text);
    let cst = parse_cst(&text);
    let mut flat = Vec::new();
    flatten_all(cst.root().green(), &mut flat);
    let sig: Vec<&crate::cst::GreenToken> = flat
        .iter()
        .filter_map(|e| match e {
            GreenElement::Token(t) if !t.kind().is_trivia() => Some(t),
            _ => None,
        })
        .collect();
    // Expect: tool <name> <consequence> [modifiers...] "<desc>" = <action> [clauses...]
    if sig.len() < 6 || sig[0].text() != "tool" {
        return Err(SyntaxError {
            id: "migrate-tool-syntax",
            message: format!(
                "cannot migrate malformed `tool` declaration: `{}`",
                text.trim()
            ),
            span: Span::default(),
        });
    }
    let tool_name = sig[1].text().to_string();
    let consequence = sig[2].text().to_string();
    if !matches!(consequence.as_str(), "reads" | "writes" | "destroys") {
        return Err(SyntaxError {
            id: "migrate-tool-syntax",
            message: format!("unexpected tool consequence `{consequence}`"),
            span: Span::default(),
        });
    }
    let mut idx = 3usize;
    let mut modifiers = Vec::new();
    while idx < sig.len() && matches!(sig[idx].text(), "additive" | "idempotent" | "closed") {
        modifiers.push(sig[idx].text().to_string());
        idx += 1;
    }
    let Some(desc_tok) = sig.get(idx).filter(|t| t.kind() == SyntaxKind::Str) else {
        return Err(SyntaxError {
            id: "migrate-tool-syntax",
            message: format!("expected description string in `tool {tool_name}`"),
            span: Span::default(),
        });
    };
    let description = desc_tok.text().to_string();
    idx += 1;
    if !sig.get(idx).is_some_and(|t| t.text() == "=") {
        return Err(SyntaxError {
            id: "migrate-tool-syntax",
            message: format!("expected `=` in `tool {tool_name}`"),
            span: Span::default(),
        });
    }
    idx += 1;
    let Some(action_tok) = sig.get(idx).filter(|t| t.kind() == SyntaxKind::Ident) else {
        return Err(SyntaxError {
            id: "migrate-tool-syntax",
            message: format!("expected target action name in `tool {tool_name}`"),
            span: Span::default(),
        });
    };
    let target_action = action_tok.text().to_string();

    // Parse optional clauses (`returns <expr>`, `fails when <expr>`, `available when <expr>`)
    // from the remaining source text after `= <target_action>`.
    let mut returns = None;
    let mut fails = None;
    let mut available = None;
    let eq_pos = text.find('=').unwrap_or(text.len());
    let after_eq = &text[eq_pos + 1..];
    if let Some(act_pos) = after_eq.find(&target_action) {
        let tail = &after_eq[act_pos + target_action.len()..];
        extract_tool_clauses(tail, ctx, &mut returns, &mut fails, &mut available);
    }

    Ok(ToolSpec {
        tool_name,
        consequence,
        modifiers,
        description,
        target_action,
        returns,
        fails,
        available,
    })
}

fn extract_tool_clauses(
    tail: &str,
    ctx: ExprCtx,
    returns: &mut Option<String>,
    fails: &mut Option<String>,
    available: &mut Option<String>,
) {
    // Support both single-line and multi-line clauses in canonical order:
    // `returns ...`, `fails when ...`, `available when ...`.
    let joined = tail
        .lines()
        .map(|l| l.split("//").next().unwrap_or(l).trim())
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if joined.is_empty() {
        return;
    }
    let find_kw = |hay: &str, needle: &str| -> Option<usize> {
        let mut off = 0;
        while let Some(pos) = hay[off..].find(needle) {
            let abs = off + pos;
            let before_ok = abs == 0
                || !hay[..abs]
                    .chars()
                    .next_back()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
            let after = abs + needle.len();
            let after_ok = after == hay.len()
                || !hay[after..]
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
            if before_ok && after_ok {
                return Some(abs);
            }
            off = abs + 1;
        }
        None
    };
    let r_pos = find_kw(&joined, "returns");
    let f_pos = find_kw(&joined, "fails when");
    let a_pos = find_kw(&joined, "available when");
    let mut bounds: Vec<(usize, usize, &str)> = Vec::new();
    if let Some(p) = r_pos {
        bounds.push((p, p + "returns".len(), "returns"));
    }
    if let Some(p) = f_pos {
        bounds.push((p, p + "fails when".len(), "fails"));
    }
    if let Some(p) = a_pos {
        bounds.push((p, p + "available when".len(), "available"));
    }
    bounds.sort_by_key(|b| b.0);
    for (idx, &(_, val_start, kind)) in bounds.iter().enumerate() {
        let val_end = bounds.get(idx + 1).map_or(joined.len(), |b| b.0);
        let raw = joined[val_start..val_end].trim();
        if raw.is_empty() {
            continue;
        }
        let rewritten = rewrite_expr_str(raw, ctx).trim().to_string();
        match kind {
            "returns" => *returns = Some(rewritten),
            "fails" => *fails = Some(rewritten),
            "available" => *available = Some(rewritten),
            _ => {}
        }
    }
}

fn rewrite_action_with_expose(
    sec: &GreenNode,
    spec: &ToolSpec,
    ctx: ExprCtx,
    state: &mut RewriteState,
    out: &mut String,
) {
    let children = sec.children();
    let head_end = children
        .iter()
        .position(|e| matches!(e, GreenElement::Node(_)))
        .unwrap_or(children.len());
    let mut head_str = String::new();
    rewrite_token_slice(&children[..head_end], ctx, &mut head_str);
    let line_end = head_str.find(['\r', '\n']).unwrap_or(head_str.len());
    let head_line = &head_str[..line_end];
    let rest = &head_str[line_end..];
    let code_end = head_line.find("//").unwrap_or(head_line.len());
    let code = head_line[..code_end].trim_end();
    let trailing = &head_line[code.len()..];

    out.push_str(code);
    out.push(' ');
    out.push_str(&spec.format_expose());
    out.push_str(trailing);
    out.push_str(rest);

    for child in &children[head_end..] {
        match child {
            GreenElement::Token(t) => out.push_str(t.text()),
            GreenElement::Node(n) => rewrite_node(n, ctx, state, out),
        }
    }
}

/// Rewrite legacy `always`/`after`/`never` -> `check` / `check after` / `check never`.
fn rewrite_property_decl(
    node: &GreenNode,
    ctx: ExprCtx,
    state: &mut RewriteState,
    out: &mut String,
) {
    let children = node.children();
    let first_idx = children
        .iter()
        .position(|e| matches!(e, GreenElement::Token(t) if t.kind() == SyntaxKind::Ident));
    if let Some(fi) = first_idx {
        if let GreenElement::Token(t) = &children[fi] {
            let replacement = match t.text() {
                "always" => Some("check"),
                "after" => Some("check after"),
                "never" => Some("check never"),
                _ => None,
            };
            if let Some(rep) = replacement {
                for el in &children[..fi] {
                    el.write_text(out);
                }
                out.push_str(rep);
                let mut i = fi + 1;
                while i < children.len() {
                    if let Some((r, adv)) = try_rewrite_token_run(children, i, ctx) {
                        out.push_str(&r);
                        i += adv;
                        continue;
                    }
                    match &children[i] {
                        GreenElement::Token(tok) if tok.kind() == SyntaxKind::Template => {
                            out.push_str(&rewrite_template_token(tok.text(), ctx));
                        }
                        GreenElement::Token(tok) => out.push_str(tok.text()),
                        GreenElement::Node(n) => rewrite_node(n, ctx, state, out),
                    }
                    i += 1;
                }
                return;
            }
        }
    }
    rewrite_generic(node, ctx, state, out);
}

/// Rewrite legacy test steps inside `test "..."` blocks (`size`/`locale`/`time-zone`/`seed`/`clock`).
fn rewrite_test_decl(node: &GreenNode, ctx: ExprCtx, state: &mut RewriteState, out: &mut String) {
    for child in node.children() {
        match child {
            GreenElement::Token(t) => out.push_str(t.text()),
            GreenElement::Node(n) if n.kind() == SyntaxKind::Line => {
                rewrite_test_step_line(n, ctx, out);
            }
            GreenElement::Node(n) => rewrite_node(n, ctx, state, out),
        }
    }
}

fn rewrite_test_step_line(line: &GreenNode, ctx: ExprCtx, out: &mut String) {
    let children = line.children();
    let Some(first_idx) = children
        .iter()
        .position(|e| matches!(e, GreenElement::Token(t) if !t.kind().is_trivia()))
    else {
        line.write_text(out);
        return;
    };
    let GreenElement::Token(kw) = &children[first_idx] else {
        line.write_text(out);
        return;
    };
    let sig = sig_tokens(&children[first_idx..]);
    let emit_prefix = |out: &mut String| {
        for el in &children[..first_idx] {
            el.write_text(out);
        }
    };
    let last_sig = children
        .iter()
        .rposition(|e| matches!(e, GreenElement::Token(t) if !t.kind().is_trivia()))
        .unwrap_or(first_idx);
    let emit_suffix = |out: &mut String| {
        for el in &children[last_sig + 1..] {
            el.write_text(out);
        }
    };
    match kw.text() {
        "size" if sig.len() == 3 => {
            // `size 1200x800` -> `world viewport=1200x800` (lexed as `size`, `1200`, `x800`)
            if sig[1].kind() == SyntaxKind::Number && sig[2].text().starts_with('x') {
                emit_prefix(out);
                out.push_str(&format!(
                    "world viewport={}{}",
                    sig[1].text(),
                    sig[2].text()
                ));
                emit_suffix(out);
                return;
            }
        }
        "locale" if sig.len() == 2 && sig[1].kind() == SyntaxKind::Str => {
            emit_prefix(out);
            out.push_str(&format!("world locale={}", sig[1].text()));
            emit_suffix(out);
            return;
        }
        "time-zone" if sig.len() == 2 && sig[1].kind() == SyntaxKind::Str => {
            emit_prefix(out);
            out.push_str(&format!("world time-zone={}", sig[1].text()));
            emit_suffix(out);
            return;
        }
        "seed" if sig.len() == 2 && sig[1].kind() == SyntaxKind::Number => {
            emit_prefix(out);
            out.push_str(&format!("world seed={}", sig[1].text()));
            emit_suffix(out);
            return;
        }
        "clock"
            if sig.len() == 3 && sig[1].text() == "+" && sig[2].kind() == SyntaxKind::Number =>
        {
            emit_prefix(out);
            out.push_str(&format!("advance {}", sig[2].text()));
            emit_suffix(out);
            return;
        }
        "clock" if sig.len() == 2 && matches!(sig[1].text(), "settle" | "data") => {
            emit_prefix(out);
            out.push_str(&format!("advance {}", sig[1].text()));
            emit_suffix(out);
            return;
        }
        _ => {}
    }
    rewrite_token_slice(children, ctx, out);
}

fn rewrite_if_node(node: &GreenNode, ctx: ExprCtx, state: &mut RewriteState, out: &mut String) {
    let children = node.children();
    // Port Exact 1->2 `when` -> `if` / `else when` -> `else if` directly in CST.
    let mut i = 0;
    while i < children.len() {
        if let GreenElement::Token(t) = &children[i] {
            if t.kind() == SyntaxKind::Ident && t.text() == "when" {
                let is_head = children[..i]
                    .iter()
                    .all(|e| matches!(e, GreenElement::Token(p) if p.kind().is_trivia() || p.text() == "else"));
                if is_head {
                    out.push_str("if");
                    i += 1;
                    continue;
                }
            }
        }
        if let Some((rep, adv)) = try_rewrite_token_run(children, i, ctx) {
            out.push_str(&rep);
            i += adv;
            continue;
        }
        match &children[i] {
            GreenElement::Token(t) if t.kind() == SyntaxKind::Template => {
                out.push_str(&rewrite_template_token(t.text(), ctx));
            }
            GreenElement::Token(t) => out.push_str(t.text()),
            GreenElement::Node(n) => rewrite_node(n, ctx, state, out),
        }
        i += 1;
    }
}

fn rewrite_for_node(node: &GreenNode, ctx: ExprCtx, state: &mut RewriteState, out: &mut String) {
    let children = node.children();
    let mut i = 0;
    while i < children.len() {
        if let GreenElement::Token(t) = &children[i] {
            if t.kind() == SyntaxKind::Ident
                && t.text() == "each"
                && children[..i]
                    .iter()
                    .all(|e| matches!(e, GreenElement::Token(p) if p.kind().is_trivia()))
            {
                out.push_str("for");
                i += 1;
                continue;
            }
        }
        if let Some((rep, adv)) = try_rewrite_token_run(children, i, ctx) {
            out.push_str(&rep);
            i += adv;
            continue;
        }
        match &children[i] {
            GreenElement::Token(t) if t.kind() == SyntaxKind::Template => {
                out.push_str(&rewrite_template_token(t.text(), ctx));
            }
            GreenElement::Token(t) => out.push_str(t.text()),
            GreenElement::Node(n) => rewrite_node(n, ctx, state, out),
        }
        i += 1;
    }
}

fn rewrite_decl_item(node: &GreenNode, ctx: ExprCtx, state: &mut RewriteState, out: &mut String) {
    // Inside `style` blocks, `class=` -> `style=` (e.g. `style` composition).
    let mut item_ctx = ctx;
    item_ctx.rewrite_class_attr = true;
    rewrite_generic(node, item_ctx, state, out);
}

fn rewrite_match_arm(node: &GreenNode, ctx: ExprCtx, state: &mut RewriteState, out: &mut String) {
    let children = node.children();
    let head_end = children
        .iter()
        .position(|e| matches!(e, GreenElement::Node(_)))
        .unwrap_or(children.len());
    let header_tokens = &children[..head_end];
    let first_ident = header_tokens
        .iter()
        .position(|e| matches!(e, GreenElement::Token(t) if t.kind() == SyntaxKind::Ident && t.text() == "case"));
    let already_arrow = header_tokens
        .iter()
        .any(|e| matches!(e, GreenElement::Token(t) if t.kind() == SyntaxKind::Punct && t.text() == "=>"));
    if let Some(case_idx) = first_ident {
        if !already_arrow {
            for el in &header_tokens[..case_idx] {
                el.write_text(out);
            }
            let mut j = case_idx + 1;
            if matches!(
                header_tokens.get(j),
                Some(GreenElement::Token(t)) if t.kind() == SyntaxKind::Whitespace
            ) {
                j += 1;
            }
            let mut last_sig = j;
            for (k, el) in header_tokens.iter().enumerate().skip(j) {
                if let GreenElement::Token(t) = el {
                    if !t.kind().is_trivia() {
                        last_sig = k;
                    }
                }
            }
            rewrite_token_slice(&header_tokens[j..=last_sig], ctx, out);
            out.push_str(" =>");
            for el in &header_tokens[last_sig + 1..] {
                el.write_text(out);
            }
            for child in &children[head_end..] {
                match child {
                    GreenElement::Token(t) => out.push_str(t.text()),
                    GreenElement::Node(n) => rewrite_node(n, ctx, state, out),
                }
            }
            return;
        }
    }
    rewrite_generic(node, ctx, state, out);
}

fn rewrite_component_use_node(
    node: &GreenNode,
    ctx: ExprCtx,
    state: &mut RewriteState,
    out: &mut String,
) {
    let children = node.children();
    let head_end = children
        .iter()
        .position(|e| matches!(e, GreenElement::Node(_)))
        .unwrap_or(children.len());
    let header = &children[..head_end];
    let tag_idx = header
        .iter()
        .position(|e| matches!(e, GreenElement::Token(t) if t.kind() == SyntaxKind::Ident));
    let Some(tag_idx) = tag_idx else {
        rewrite_generic(node, ctx, state, out);
        return;
    };
    // Skip `Ns.Comp` to the end of the component name.
    let mut name_end = tag_idx;
    if matches!(
        header.get(tag_idx + 1),
        Some(GreenElement::Token(t)) if t.kind() == SyntaxKind::Punct && t.text() == "."
    ) && matches!(
        header.get(tag_idx + 2),
        Some(GreenElement::Token(t)) if t.kind() == SyntaxKind::Ident
    ) {
        name_end = tag_idx + 2;
    }

    let next_is_paren = matches!(
        header.get(name_end + 1),
        Some(GreenElement::Token(t)) if t.kind() == SyntaxKind::Punct && t.text() == "("
    );
    let has_args = header[name_end + 1..]
        .iter()
        .any(|e| matches!(e, GreenElement::Token(t) if !t.kind().is_trivia()));
    let (cont_args, rest_start) = collect_continuation_attrs(&children[head_end..], ctx);

    if (next_is_paren || !has_args) && cont_args.is_empty() {
        // Rewrite args inside `Comp(...)`, protecting the component callee itself from shape-copy.
        for el in &header[..=name_end] {
            el.write_text(out);
        }
        let mut arg_ctx = ctx;
        arg_ctx.rewrite_class_attr = true;
        rewrite_token_slice(&header[name_end + 1..], arg_ctx, out);
        for child in &children[head_end..] {
            match child {
                GreenElement::Token(t) => out.push_str(t.text()),
                GreenElement::Node(n) => rewrite_node(n, ctx, state, out),
            }
        }
        return;
    }

    // Space-separated component call `Card item=x` -> `Card(item=x)`.
    let mut last_sig = name_end;
    for (k, el) in header.iter().enumerate().skip(name_end + 1) {
        if let GreenElement::Token(t) = el {
            if !t.kind().is_trivia() {
                last_sig = k;
            }
        }
    }
    let mut args = if has_args && !next_is_paren {
        split_space_separated_args(&header[name_end + 1..=last_sig], ctx)
    } else {
        Vec::new()
    };
    args.extend(cont_args);

    for el in &header[..=name_end] {
        el.write_text(out);
    }
    out.push('(');
    for (idx, arg) in args.iter().enumerate() {
        if idx > 0 {
            out.push_str(", ");
        }
        out.push_str(arg.trim());
    }
    out.push(')');
    for el in &header[last_sig + 1..] {
        el.write_text(out);
    }
    for child in &children[head_end + rest_start..] {
        match child {
            GreenElement::Token(t) => out.push_str(t.text()),
            GreenElement::Node(n) => rewrite_node(n, ctx, state, out),
        }
    }
}

fn rewrite_element_node(
    node: &GreenNode,
    ctx: ExprCtx,
    state: &mut RewriteState,
    out: &mut String,
) {
    let children = node.children();
    let head_end = children
        .iter()
        .position(|e| matches!(e, GreenElement::Node(_)))
        .unwrap_or(children.len());
    let header = &children[..head_end];
    let tag_idx = header
        .iter()
        .position(|e| matches!(e, GreenElement::Token(t) if t.kind() == SyntaxKind::Ident));
    let Some(tag_idx) = tag_idx else {
        rewrite_generic(node, ctx, state, out);
        return;
    };
    let GreenElement::Token(tag_tok) = &header[tag_idx] else {
        unreachable!()
    };
    let tag = tag_tok.text();

    let next_is_paren = matches!(
        header.get(tag_idx + 1),
        Some(GreenElement::Token(t)) if t.kind() == SyntaxKind::Punct && t.text() == "("
    );
    let has_args = header[tag_idx + 1..]
        .iter()
        .any(|e| matches!(e, GreenElement::Token(t) if !t.kind().is_trivia()));
    let (cont_args, rest_start) = collect_continuation_attrs(&children[head_end..], ctx);

    if (next_is_paren || !has_args) && cont_args.is_empty() {
        let mut elem_ctx = ctx;
        elem_ctx.rewrite_class_attr = next_is_paren;
        rewrite_token_slice(header, elem_ctx, out);
        for child in &children[head_end..] {
            match child {
                GreenElement::Token(t) => out.push_str(t.text()),
                GreenElement::Node(n) => rewrite_node(n, ctx, state, out),
            }
        }
        return;
    }

    // Collect space-separated arguments + any indented attribute continuation lines.
    let mut last_sig = tag_idx;
    for (k, el) in header.iter().enumerate().skip(tag_idx + 1) {
        if let GreenElement::Token(t) = el {
            if !t.kind().is_trivia() {
                last_sig = k;
            }
        }
    }
    let mut filtered_args = if has_args && !next_is_paren {
        split_space_separated_args(&header[tag_idx + 1..=last_sig], ctx)
    } else {
        Vec::new()
    };
    filtered_args.extend(cont_args);

    // Normalize `class=` -> `style=` and `list appearance="grouped"`.
    let mut final_tag = tag.to_string();
    for arg in &mut filtered_args {
        let trimmed = arg.trim();
        if let Some(rest) = trimmed.strip_prefix("class=") {
            *arg = format!("style={rest}");
        } else if tag == "list" && trimmed == "appearance=\"grouped\"" {
            *arg = "listStyle=\"inset-grouped\"".into();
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

    // Hoist any remaining non-coalesceable braced `match` out of element args into a view `let`.
    let indent: String = header[..tag_idx]
        .iter()
        .filter_map(|e| match e {
            GreenElement::Token(t) if t.kind() == SyntaxKind::Whitespace => Some(t.text()),
            _ => None,
        })
        .collect();
    let mut hoisted = Vec::new();
    for arg in &mut filtered_args {
        if let Some((var_name, let_block, replaced_arg)) =
            try_hoist_braced_match_arg(arg, &indent, hoisted.len(), ctx)
        {
            let _ = var_name;
            hoisted.push(let_block);
            *arg = replaced_arg;
        }
    }
    for h in hoisted {
        out.push_str(&h);
    }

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
    for el in &header[last_sig + 1..] {
        el.write_text(out);
    }
    for child in &children[head_end + rest_start..] {
        match child {
            GreenElement::Token(t) => out.push_str(t.text()),
            GreenElement::Node(n) => rewrite_node(n, ctx, state, out),
        }
    }
}

/// Collect leading indented attribute continuation `DeclItem` children (`k=v` or `autofocus`),
/// stopping before pseudo-blocks (`:active`, `::placeholder`) or child view nodes.
fn collect_continuation_attrs(rest: &[GreenElement], ctx: ExprCtx) -> (Vec<String>, usize) {
    let mut out = Vec::new();
    let mut idx = 0usize;
    while idx < rest.len() {
        match &rest[idx] {
            GreenElement::Node(n) if n.kind() == SyntaxKind::DeclItem => {
                let first = first_sig_token(n.children());
                if first.is_some_and(|t| t.text().starts_with(':')) {
                    break;
                }
                let mut line_tokens = Vec::new();
                flatten_all(n, &mut line_tokens);
                let mut rewritten = split_space_separated_args(&line_tokens, ctx);
                out.append(&mut rewritten);
                idx += 1;
            }
            _ => break,
        }
    }
    (out, idx)
}

/// Split space-separated element header tokens into discrete argument strings,
/// keeping infix expressions (`is`, `&&`, `||`, `?`, `:`, ...) and inline `match ... { ... }` intact.
fn split_space_separated_args(tokens: &[GreenElement], ctx: ExprCtx) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut depth = 0usize;
    let mut in_match_subject = false;
    let mut i = 0;
    while i < tokens.len() {
        if let Some((rep, adv)) = try_rewrite_token_run(tokens, i, ctx) {
            current.push_str(&rep);
            i += adv;
            continue;
        }
        let GreenElement::Token(t) = &tokens[i] else {
            i += 1;
            continue;
        };
        if t.kind() == SyntaxKind::Template {
            current.push_str(&rewrite_template_token(t.text(), ctx));
            i += 1;
            continue;
        }
        if depth == 0 && t.kind() == SyntaxKind::Ident && t.text() == "match" {
            // Keep `match <subject> { ... }` together as one argument.
            if tokens[i + 1..]
                .iter()
                .any(|e| matches!(e, GreenElement::Token(p) if p.kind() == SyntaxKind::Punct && p.text() == "{"))
            {
                in_match_subject = true;
            }
        }
        if depth == 0 && t.kind() == SyntaxKind::Whitespace {
            if in_match_subject {
                if !current.is_empty() {
                    current.push_str(t.text());
                }
                i += 1;
                continue;
            }
            let next_sig = tokens[i + 1..]
                .iter()
                .position(|e| matches!(e, GreenElement::Token(tok) if !tok.kind().is_trivia()));
            let next_idx = next_sig.map(|off| i + 1 + off);
            let prev_trimmed = current.trim_end();
            let prev_is_infix = prev_trimmed.ends_with(|c: char| {
                matches!(
                    c,
                    '+' | '-' | '*' | '/' | '%' | '=' | '?' | ':' | '&' | '|' | '<' | '>' | '!'
                )
            }) || prev_trimmed
                .split_whitespace()
                .last()
                .is_some_and(|w| matches!(w, "is" | "and" | "or" | "not"));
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
                    matches!(nt.text(), "and" | "or" | "is")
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
                "(" | "[" | "{" => {
                    if t.text() == "{" && depth == 0 {
                        in_match_subject = false;
                    }
                    depth += 1;
                }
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

/// Rewrite a non-coalesceable braced `match subj { case P => E, ... }` at the RHS of a
/// single line (e.g. `derive x = match ... { ... }` or `fn f(): T = match ... { ... }`).
fn try_rewrite_line_braced_match(children: &[GreenElement], ctx: ExprCtx) -> Option<String> {
    if children.iter().any(|e| matches!(e, GreenElement::Node(_))) {
        return None;
    }
    let match_idx = children
        .iter()
        .position(|e| matches!(e, GreenElement::Token(t) if t.kind() == SyntaxKind::Ident && t.text() == "match"))?;
    // First check whether `try_rewrite_token_run` already coalesces it to `??`.
    if try_rewrite_token_run(children, match_idx, ctx).is_some() {
        return None;
    }
    let mut raw = String::new();
    for el in children {
        el.write_text(&mut raw);
    }
    let indent: String = raw
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .collect();
    let (prefix, formatted) = format_braced_match_block(&raw, &indent, ctx)?;
    Some(format!("{prefix}{formatted}\n"))
}

fn try_hoist_braced_match_arg(
    arg: &str,
    indent: &str,
    index: usize,
    ctx: ExprCtx,
) -> Option<(String, String, String)> {
    let trimmed = arg.trim();
    let (attr_prefix, expr) = match trimmed.find('=') {
        Some(eq)
            if trimmed[..eq]
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-')) =>
        {
            (Some(&trimmed[..=eq]), trimmed[eq + 1..].trim())
        }
        _ => (None, trimmed),
    };
    if !expr.starts_with("match ") || !expr.contains('{') {
        return None;
    }
    let (_, block) = format_braced_match_block(expr, indent, ctx)?;
    let var = if index == 0 {
        "__match".to_string()
    } else {
        format!("__match_{index}")
    };
    let let_block = format!("{indent}let {var} = {block}\n");
    let replaced = match attr_prefix {
        Some(p) => format!("{p}{var}"),
        None => var.clone(),
    };
    Some((var, let_block, replaced))
}

fn format_braced_match_block(raw: &str, indent: &str, ctx: ExprCtx) -> Option<(String, String)> {
    let mpos = raw.find("match ")?;
    let brace_rel = raw[mpos..].find('{')?;
    let brace_abs = mpos + brace_rel;
    let close_abs = raw.rfind('}')?;
    if close_abs <= brace_abs {
        return None;
    }
    let prefix = rewrite_expr_str(&raw[..mpos], ctx);
    let subj = rewrite_expr_str(raw[mpos + 6..brace_abs].trim(), ctx);
    let inner = &raw[brace_abs + 1..close_abs];
    let arms = split_braced_arms(inner);
    if arms.is_empty() {
        return None;
    }
    let mut block = format!("match {}", subj.trim());
    for arm in arms {
        let a = arm.trim();
        if a.is_empty() {
            continue;
        }
        let a = a.strip_prefix("case ").unwrap_or(a).trim();
        let (pat, body) = a.split_once("=>")?;
        let pat_rw = rewrite_expr_str(pat.trim(), ctx);
        let body_rw = rewrite_expr_str(body.trim(), ctx);
        block.push_str(&format!(
            "\n{indent}  {} => {}",
            pat_rw.trim(),
            body_rw.trim()
        ));
    }
    Some((prefix, block))
}

fn split_braced_arms(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut in_str = false;
    let mut start = 0usize;
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if in_str => i += 1,
            b'"' => in_str = !in_str,
            b'(' | b'[' | b'{' if !in_str => depth += 1,
            b')' | b']' | b'}' if !in_str => depth = depth.saturating_sub(1),
            b',' if !in_str && depth == 0 => {
                out.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    if start < s.len() {
        out.push(&s[start..]);
    }
    out
}

fn flatten_all(node: &GreenNode, out: &mut Vec<GreenElement>) {
    for child in node.children() {
        match child {
            GreenElement::Token(_) => out.push(child.clone()),
            GreenElement::Node(n) => flatten_all(n, out),
        }
    }
}

fn first_sig_token(elements: &[GreenElement]) -> Option<&crate::cst::GreenToken> {
    elements.iter().find_map(|e| match e {
        GreenElement::Token(t) if !t.kind().is_trivia() => Some(t),
        _ => None,
    })
}

fn sig_tokens(elements: &[GreenElement]) -> Vec<&crate::cst::GreenToken> {
    elements
        .iter()
        .filter_map(|e| match e {
            GreenElement::Token(t) if !t.kind().is_trivia() => Some(t),
            _ => None,
        })
        .collect()
}
