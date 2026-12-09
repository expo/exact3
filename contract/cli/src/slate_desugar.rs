//! Full-stack Contract Slate v1 front-end bridge (`LLP 1229.001` D1–D5, `LLP 1229.004` Wave 4).
//!
//! Parses canonical Slate v1 with `contract_slate::parse_module`, enforces Slate v1 static checks
//! (`S001..S019`, `H010..H026`), lowers the validated `SlateModule` into `contract_syntax::File`,
//! and remaps every `Span` via `VisitSpans` back to exact authored Slate v1 lines and byte columns.

use crate::CompileError;
use contract_slate::cst::*;
use contract_slate::hir_api::ModuleId;
use contract_slate::hir_checks::{
    check_bounded_list_init, check_handler_optimistic_reads, check_on_signature,
    check_redundant_send_pending_guard, check_routes, check_with_style_props,
};
use contract_slate::SlateDiag;
use contract_syntax::{File, Span, VisitSpans};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Returns `true` when `m` is a pure Format-7 PIC app with no full-stack platform features
/// (routes, API/sources, collections, DI, tasks, theme, previews, tests, properties, asserts,
/// `app.forma`, `strings/`, or specialized platform tags), so it compiles directly via
/// `contract-slate`'s `CST -> HIR -> DefIr -> Format-7 Plan` pipeline (e.g., `apps/hello` -> `228 B`).
pub(crate) fn can_compile_direct_pic(path: Option<&Path>, m: &SlateModule) -> bool {
    if !m.routes.is_empty()
        || !m.apis.is_empty()
        || !m.sources.is_empty()
        || !m.collections.is_empty()
        || !m.theme.is_empty()
        || !m.asserts.is_empty()
        || !m.previews.is_empty()
        || !m.tests.is_empty()
        || !m.properties.is_empty()
        || !m.tokens.is_empty()
        || !m.enums.is_empty()
    {
        return false;
    }
    if let Some(p) = path {
        if let Some(dir) = p.parent() {
            if dir.join("app.forma").is_file() || dir.join("strings").is_dir() {
                return false;
            }
            if let Ok(text) = std::fs::read_to_string(dir.join("app.json")) {
                if text.contains("\"forma\"")
                    || text.contains("\"widgets\"")
                    || text.contains("\"activities\"")
                {
                    return false;
                }
            }
        }
    }
    for c in &m.components {
        if !c.loads.is_empty()
            || !c.sends.is_empty()
            || !c.provides.is_empty()
            || !c.injects.is_empty()
            || !c.slots.is_empty()
            || !c.chrome_entries.is_empty()
            || !c.tasks.is_empty()
            || !c.ons.is_empty()
            || !c.styles.is_empty()
        {
            return false;
        }
        if view_needs_full_stack(&c.view) {
            return false;
        }
    }
    true
}

fn view_needs_full_stack(nodes: &[ViewNode]) -> bool {
    for n in nodes {
        match n {
            ViewNode::Element {
                tag,
                attrs,
                children,
                ..
            } => {
                let needs_full_attr = attrs
                    .iter()
                    .any(|a| matches!(a.name.as_str(), "font" | "box-shadow" | "shadow"));
                if needs_full_attr
                    || matches!(
                        tag.as_str(),
                        "svg"
                            | "path"
                            | "circle"
                            | "rect"
                            | "line"
                            | "canvas"
                            | "video"
                            | "audio"
                            | "list"
                            | "scroll"
                            | "remote-surface"
                            | "widget-surface"
                            | "link"
                            | "time"
                            | "markdown"
                            | "outlet"
                            | "table"
                            | "iframe"
                            | "picture"
                            | "dialog"
                            | "select"
                            | "textarea"
                            | "progress"
                    )
                    || view_needs_full_stack(children)
                {
                    return true;
                }
            }
            ViewNode::ComponentUse { children, .. }
            | ViewNode::Chrome { body: children, .. }
            | ViewNode::WithStyle { body: children, .. } => {
                if view_needs_full_stack(children) {
                    return true;
                }
            }
            ViewNode::If {
                then_children,
                elif_branches,
                else_children,
                ..
            } => {
                if view_needs_full_stack(then_children)
                    || elif_branches.iter().any(|(_, b)| view_needs_full_stack(b))
                    || view_needs_full_stack(else_children)
                {
                    return true;
                }
            }
            ViewNode::IfLet {
                then_children,
                else_children,
                ..
            } => {
                if view_needs_full_stack(then_children) || view_needs_full_stack(else_children) {
                    return true;
                }
            }
            ViewNode::Match { arms, .. } => {
                if arms.iter().any(|(_, b)| view_needs_full_stack(b)) {
                    return true;
                }
            }
            ViewNode::For { body, empty, .. } => {
                if view_needs_full_stack(body) || view_needs_full_stack(empty) {
                    return true;
                }
            }
            ViewNode::SlotOutlet { fallback, .. } => {
                if view_needs_full_stack(fallback) {
                    return true;
                }
            }
            ViewNode::SlotFill { body, .. } => {
                if view_needs_full_stack(body) {
                    return true;
                }
            }
            ViewNode::Let { .. } | ViewNode::Hole(_) => {}
        }
    }
    false
}

/// Parse canonical Slate v1 source into a validated `contract_syntax::File` with spans remapped
/// back to exact authored Slate lines and byte columns.
pub(crate) fn parse_slate_to_syntax_file(
    src: &str,
    source_id: u32,
    file_path: Option<&Path>,
) -> Result<File, Vec<CompileError>> {
    let m = contract_slate::parse_module(ModuleId(source_id), src, None).map_err(|diags| {
        diags
            .iter()
            .map(|d| slate_diag_to_error(d, src, source_id, file_path))
            .collect::<Vec<_>>()
    })?;

    // Enforce Slate v1 strict static checks before lowering to `contract_syntax::File`.
    let mut diags = Vec::new();
    check_routes(&m.routes, &mut diags);
    for comp in &m.components {
        for s in &comp.states {
            check_bounded_list_init(s.ty.as_ref(), &s.init, s.span, &mut diags);
        }
        for o in &comp.ons {
            check_on_signature(o, &mut diags);
        }
        for d in &comp.defs {
            check_redundant_send_pending_guard(d, &mut diags);
        }
        let opt_slots: BTreeSet<String> = comp
            .sends
            .iter()
            .flat_map(|s| s.optimistic.iter().map(|(k, _, _)| k.clone()))
            .collect();
        check_handler_optimistic_reads(comp, &opt_slots, &mut diags);
        walk_with_style_checks(&comp.view, &mut diags);
    }
    if !diags.is_empty() {
        return Err(diags
            .iter()
            .map(|d| slate_diag_to_error(d, src, source_id, file_path))
            .collect());
    }

    let (emitted, line_map) = desugar_module(&m, src);
    let mut file = match contract_syntax::parse_source_partial_raw(&emitted, source_id) {
        Ok(f) => f,
        Err(partial) => {
            let errs: Vec<CompileError> = partial
                .errors
                .into_iter()
                .map(|mut e| {
                    remap_span(&mut e.span, src, &emitted, &line_map);
                    let mut ce = CompileError::from(e);
                    if let Some(p) = file_path {
                        ce.file = Some(p.into());
                    }
                    ce
                })
                .collect();
            return Err(errs);
        }
    };

    file.visit_spans(&mut |sp| {
        if sp.source_id == source_id && sp.line > 0 {
            remap_span(sp, src, &emitted, &line_map);
        }
    });
    Ok(file)
}

fn walk_with_style_checks(nodes: &[ViewNode], diags: &mut Vec<SlateDiag>) {
    for n in nodes {
        check_with_style_props(n, diags);
        match n {
            ViewNode::Element { children, .. }
            | ViewNode::ComponentUse { children, .. }
            | ViewNode::Chrome { body: children, .. }
            | ViewNode::WithStyle { body: children, .. } => walk_with_style_checks(children, diags),
            ViewNode::If {
                then_children,
                elif_branches,
                else_children,
                ..
            } => {
                walk_with_style_checks(then_children, diags);
                for (_, b) in elif_branches {
                    walk_with_style_checks(b, diags);
                }
                walk_with_style_checks(else_children, diags);
            }
            ViewNode::IfLet {
                then_children,
                else_children,
                ..
            } => {
                walk_with_style_checks(then_children, diags);
                walk_with_style_checks(else_children, diags);
            }
            ViewNode::Match { arms, .. } => {
                for (_, b) in arms {
                    walk_with_style_checks(b, diags);
                }
            }
            ViewNode::For { body, empty, .. } => {
                walk_with_style_checks(body, diags);
                walk_with_style_checks(empty, diags);
            }
            ViewNode::SlotOutlet { fallback, .. } => walk_with_style_checks(fallback, diags),
            ViewNode::SlotFill { body, .. } => walk_with_style_checks(body, diags),
            ViewNode::Let { .. } | ViewNode::Hole(_) => {}
        }
    }
}

fn slate_diag_to_error(
    d: &SlateDiag,
    src: &str,
    source_id: u32,
    file: Option<&Path>,
) -> CompileError {
    let start = (d.span.start as usize).min(src.len());
    let end = (d.span.end as usize).min(src.len()).max(start);
    let prefix = &src[..start];
    let line = prefix.bytes().filter(|&b| b == b'\n').count() as u32 + 1;
    let line_start = prefix.rfind('\n').map_or(0, |i| i + 1);
    let col = (start - line_start) as u32 + 1;
    let end_col = (end - line_start) as u32 + 1;
    CompileError {
        pass: "slate",
        id: d.code.to_string(),
        message: d.message.clone(),
        span: Span::at(line, col, end_col, source_id),
        file: file.map(|p| p.into()),
        related: Box::new([]),
    }
}

fn remap_span(sp: &mut Span, orig_src: &str, emitted_src: &str, line_map: &[u32]) {
    let idx = sp.line.saturating_sub(1) as usize;
    let Some(&orig_line_num) = line_map.get(idx) else {
        return;
    };
    let orig_lines: Vec<&str> = orig_src.lines().collect();
    let emit_lines: Vec<&str> = emitted_src.lines().collect();
    let orig_line = orig_lines
        .get(orig_line_num.saturating_sub(1) as usize)
        .copied()
        .unwrap_or("");
    let emit_line = emit_lines.get(idx).copied().unwrap_or("");

    let c1 = sp.col.saturating_sub(1) as usize;
    let c2 = sp.end_col.saturating_sub(1) as usize;
    sp.line = orig_line_num;
    let orig_trimmed = orig_line.trim_end();
    let emit_trimmed = emit_line.trim_end();
    if emit_line.trim() == "}" {
        let end = orig_trimmed.len() as u32 + 1;
        sp.col = end;
        sp.end_col = end;
        return;
    }
    if c1 < c2
        && c2 <= emit_line.len()
        && emit_line.is_char_boundary(c1)
        && emit_line.is_char_boundary(c2)
    {
        let token_text = &emit_line[c1..c2];
        if c2 == emit_trimmed.len() {
            if orig_trimmed.ends_with(token_text) {
                let pos = orig_trimmed.len() - token_text.len();
                sp.col = pos as u32 + 1;
                sp.end_col = orig_trimmed.len() as u32 + 1;
                return;
            }
            if token_text == "{" && orig_trimmed.ends_with(':') {
                let pos = orig_trimmed.len() - 1;
                sp.col = pos as u32 + 1;
                sp.end_col = orig_trimmed.len() as u32 + 1;
                return;
            }
        }
        let emit_indent = emit_line.len() - emit_line.trim_start().len();
        let orig_indent = orig_line.len() - orig_line.trim_start().len();
        let expected = orig_indent + c1.saturating_sub(emit_indent);
        if let Some((pos, _)) = orig_line
            .match_indices(token_text)
            .min_by_key(|(pos, _)| pos.abs_diff(expected))
        {
            sp.col = pos as u32 + 1;
            sp.end_col = (pos + token_text.len()) as u32 + 1;
            return;
        }
    }
    let max_col = orig_line.len() as u32 + 1;
    sp.col = sp.col.min(max_col).max(1);
    sp.end_col = sp.end_col.min(max_col).max(sp.col);
}

// --- AST-to-contract_syntax emitter with exact per-line origin map ---

struct Emitter<'a> {
    orig_src: &'a str,
    out: String,
    line_map: Vec<u32>,
    last_orig_line: u32,
    route_names: BTreeSet<String>,
    collection_names: BTreeSet<String>,
    source_ret_types: BTreeMap<String, TypeExpr>,
}

impl<'a> Emitter<'a> {
    fn new(orig_src: &'a str) -> Self {
        Self {
            orig_src,
            out: String::with_capacity(orig_src.len() + 256),
            line_map: Vec::new(),
            last_orig_line: 1,
            route_names: BTreeSet::new(),
            collection_names: BTreeSet::new(),
            source_ret_types: BTreeMap::new(),
        }
    }

    fn line_of(&self, byte_off: u32) -> u32 {
        let at = (byte_off as usize).min(self.orig_src.len());
        self.orig_src[..at].bytes().filter(|&b| b == b'\n').count() as u32 + 1
    }

    fn push_line(&mut self, orig_line: u32, indent: usize, text: &str) {
        let ln = orig_line.max(1);
        for _ in 0..indent {
            self.out.push_str("  ");
        }
        self.out.push_str(text);
        self.out.push('\n');
        self.line_map.push(ln);
        self.last_orig_line = ln;
    }

    fn push_close(&mut self, indent: usize) {
        let ln = self.last_orig_line;
        self.push_line(ln, indent, "}");
    }
}

struct CompCtx {
    loads: BTreeSet<String>,
    sends: BTreeMap<String, SendDecl>,
    nav_name: Option<String>,
    collections: BTreeSet<String>,
    writes: BTreeSet<String>,
}

fn desugar_module(m: &SlateModule, orig_src: &str) -> (String, Vec<u32>) {
    let mut em = Emitter::new(orig_src);
    for r in &m.routes {
        em.route_names.insert(r.name.clone());
    }
    for c in &m.collections {
        em.collection_names.insert(c.name.clone());
    }
    for s in &m.sources {
        if s.remote_profile.is_none() {
            em.source_ret_types.insert(s.name.clone(), s.ret.clone());
        }
    }
    for api in &m.apis {
        for s in &api.sources {
            if s.remote_profile.is_none() {
                em.source_ret_types
                    .insert(format!("{}.{}", api.name, s.name), s.ret.clone());
            }
        }
    }

    // 1. `use` declarations
    for u in &m.uses {
        let ln = em.line_of(u.span.start);
        let items: Vec<String> = u
            .names
            .iter()
            .enumerate()
            .map(|(i, n)| match u.aliases.get(i).and_then(|a| a.as_ref()) {
                Some(alias) => format!("{n} as {alias}"),
                None => n.clone(),
            })
            .collect();
        if items.len() == 1 {
            em.push_line(
                ln,
                0,
                &format!("use {} from \"{}\"", items[0], escape_str(&u.path)),
            );
        } else {
            em.push_line(
                ln,
                0,
                &format!(
                    "use {{ {} }} from \"{}\"",
                    items.join(", "),
                    escape_str(&u.path)
                ),
            );
        }
    }

    // 2. `theme:`
    if !m.theme.is_empty() {
        let ln = em.line_of(m.theme[0].2.start);
        em.push_line(ln, 0, "theme");
        for (k, v, sp) in &m.theme {
            let vln = em.line_of(sp.start);
            em.push_line(vln, 1, &format!("{k} = {}", emit_expr_plain(v, true)));
        }
    }

    // 3. `routes`
    for r in &m.routes {
        let ln = em.line_of(r.span.start);
        em.push_line(ln, 0, &format!("routes {} {{", r.name));
        for item in &r.items {
            emit_route_item(&mut em, item, 1);
        }
        em.push_line(ln, 0, "}");
    }

    // 4. `types` and `enums`
    for t in &m.types {
        emit_type_decl(&mut em, t);
    }
    for e in &m.enums {
        let ln = em.line_of(e.span.start);
        emit_enum_variants(&mut em, &e.name, &e.variants, ln);
    }

    // 5. `api` and `source`
    for api in &m.apis {
        let ln = em.line_of(api.span.start);
        em.push_line(ln, 0, &format!("api {} {{", api.name));
        if !api.url.is_empty() {
            em.push_line(ln, 1, &format!("url \"{}\"", escape_str(&api.url)));
        }
        if !api.method.is_empty() {
            em.push_line(ln, 1, &format!("method \"{}\"", escape_str(&api.method)));
        }
        for (hk, hv) in &api.headers {
            em.push_line(
                ln,
                1,
                &format!("header \"{}\" \"{}\"", escape_str(hk), escape_str(hv)),
            );
        }
        if api.body_json {
            em.push_line(ln, 1, "body json");
        }
        for s in &api.sources {
            emit_source_decl(&mut em, s, 1);
        }
        em.push_line(ln, 0, "}");
    }
    for s in &m.sources {
        emit_source_decl(&mut em, s, 0);
    }

    // 6. `collection`
    for c in &m.collections {
        let ln = em.line_of(c.span.start);
        let orig_kw = if c.origin { " origin" } else { "" };
        em.push_line(
            ln,
            0,
            &format!(
                "collection {}: {} key {}{}",
                c.name, c.row_type, c.key_field, orig_kw
            ),
        );
        if !c.order.is_empty() {
            let parts: Vec<String> = c
                .order
                .iter()
                .map(|(f, desc)| {
                    if *desc {
                        format!("{f} desc")
                    } else {
                        format!("{f} asc")
                    }
                })
                .collect();
            em.push_line(ln, 1, &format!("order ({})", parts.join(", ")));
        }
        if c.partition_account {
            let seal = if c.keep_sealed { " keep-sealed" } else { "" };
            em.push_line(ln, 1, &format!("partition account{seal}"));
        }
    }

    // 7. `style`
    for st in &m.styles {
        emit_style_decl(&mut em, st, 0);
    }

    // 8. Pure `fn`
    for f in &m.pure_fns {
        emit_pure_fn(&mut em, f);
    }

    // 9. `assert`
    for a in &m.asserts {
        let ln = em.line_of(a.span.start);
        let txt = match &a.expr {
            Expr::Binary {
                op: BinOp::Eq,
                left,
                right,
                ..
            } => format!(
                "assert {} === {}",
                emit_expr_plain(left, false),
                emit_expr_plain(right, false)
            ),
            other => format!("assert {}", emit_expr_plain(other, false)),
        };
        em.push_line(ln, 0, &txt);
    }

    // 10. `component`
    let nav_name = m.routes.first().map(|r| r.name.clone());
    for comp in &m.components {
        emit_component(&mut em, comp, nav_name.as_deref());
    }

    // 11. `preview`, `test`, `properties` (preserving exact blocks cleanly)
    for p in &m.previews {
        emit_raw_block_preview(&mut em, orig_src, p.raw_span);
    }
    for t in &m.tests {
        emit_raw_test_or_prop(&mut em, orig_src, t.raw_span);
    }
    for pr in &m.properties {
        emit_raw_test_or_prop(&mut em, orig_src, pr.raw_span);
    }

    (em.out, em.line_map)
}

fn emit_route_item(em: &mut Emitter<'_>, item: &RouteItem, indent: usize) {
    match item {
        RouteItem::Redirect { from, to, span } => {
            em.push_line(
                em.line_of(span.start),
                indent,
                &format!("redirect \"{}\" -> {to}", escape_str(from)),
            );
        }
        RouteItem::NotFound {
            target,
            render,
            presentation,
            span,
        } => {
            let mut line = String::from("notfound");
            if let Some(t) = target {
                line.push(' ');
                line.push_str(&t.component);
            }
            if let Some(r) = render {
                line.push_str(&format!(" render={r}"));
            }
            if let Some(p) = presentation {
                line.push_str(&format!(" presentation={p}"));
            }
            em.push_line(em.line_of(span.start), indent, &line);
        }
        RouteItem::Route {
            is_tab,
            name,
            pattern,
            target,
            render,
            presentation,
            children,
            span,
        } => {
            let ln = em.line_of(span.start);
            let mut line = String::new();
            if *is_tab {
                line.push_str("tab ");
            }
            line.push_str(&format!("{name} \"{}\"", escape_str(pattern)));
            if let Some(t) = target {
                line.push(' ');
                line.push_str(&t.component);
            }
            if let Some(r) = render {
                line.push_str(&format!(" render={r}"));
            }
            if let Some(p) = presentation {
                line.push_str(&format!(" presentation={p}"));
            }
            if children.is_empty() {
                em.push_line(ln, indent, &line);
            } else {
                line.push_str(" {");
                em.push_line(ln, indent, &line);
                for ch in children {
                    emit_route_item(em, ch, indent + 1);
                }
                em.push_line(ln, indent, "}");
            }
        }
    }
}

fn emit_type_decl(em: &mut Emitter<'_>, t: &TypeDecl) {
    let ln = em.line_of(t.span.start);
    match &t.body {
        TypeExpr::Record(fields) => {
            if fields.is_empty() {
                em.push_line(ln, 0, &format!("shape {}", t.name));
            } else {
                em.push_line(ln, 0, &format!("shape {} {{", t.name));
                for (fname, fty) in fields {
                    em.push_line(ln, 1, &format!("{fname}: {}", emit_type(fty)));
                }
                em.push_line(ln, 0, "}");
            }
        }
        TypeExpr::Sum(variants) => emit_enum_variants(em, &t.name, variants, ln),
        _ => {
            em.push_line(ln, 0, &format!("shape {}", t.name));
        }
    }
}

fn emit_enum_variants(em: &mut Emitter<'_>, name: &str, variants: &[SumVariant], ln: u32) {
    if !variants.is_empty()
        && variants
            .iter()
            .all(|v| matches!(v, SumVariant::StringLit(_)))
    {
        let parts: Vec<String> = variants
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let SumVariant::StringLit(s) = v else {
                    unreachable!()
                };
                if i == 0 {
                    format!("*\"{}\"", escape_str(s))
                } else {
                    format!("\"{}\"", escape_str(s))
                }
            })
            .collect();
        em.push_line(ln, 0, &format!("enum {name} = {}", parts.join(" | ")));
        return;
    }
    em.push_line(ln, 0, &format!("enum {name}"));
    for v in variants {
        if let SumVariant::Tag {
            name: vname,
            params,
        } = v
        {
            if params.is_empty() {
                em.push_line(ln, 1, vname);
            } else {
                let ps: Vec<String> = params
                    .iter()
                    .map(|(pn, pt)| format!("{pn}: {}", emit_type(pt)))
                    .collect();
                em.push_line(ln, 1, &format!("{vname}({})", ps.join(", ")));
            }
        }
    }
}

fn emit_source_decl(em: &mut Emitter<'_>, s: &SourceDecl, indent: usize) {
    let ln = em.line_of(s.span.start);
    let ps: Vec<String> = s
        .params
        .iter()
        .map(|(pn, pt)| format!("{pn}: {}", emit_type(pt)))
        .collect();
    let header = if let Some(prof) = &s.remote_profile {
        format!("source {}({}) as remote {prof} {{", s.name, ps.join(", "))
    } else {
        format!(
            "source {}({}) -> {} {{",
            s.name,
            ps.join(", "),
            emit_type(&s.ret)
        )
    };
    em.push_line(ln, indent, &header);
    if !s.url.is_empty() {
        em.push_line(ln, indent + 1, &format!("url \"{}\"", escape_str(&s.url)));
    }
    if !s.method.is_empty() && s.method != "GET" {
        em.push_line(
            ln,
            indent + 1,
            &format!("method \"{}\"", escape_str(&s.method)),
        );
    }
    for (hk, hv) in &s.headers {
        em.push_line(
            ln,
            indent + 1,
            &format!("header \"{}\" \"{}\"", escape_str(hk), escape_str(hv)),
        );
    }
    if s.body_json {
        em.push_line(ln, indent + 1, "body json");
    }
    if let Some(gql) = &s.graphql {
        em.push_line(ln, indent + 1, &format!("graphql \"{}\"", escape_str(gql)));
    }
    if let Some(ptr) = &s.pointer {
        em.push_line(ln, indent + 1, &format!("pointer \"{}\"", escape_str(ptr)));
    }
    em.push_line(ln, indent, "}");
}

fn emit_style_decl(em: &mut Emitter<'_>, st: &StyleDecl, indent: usize) {
    let ln = em.line_of(st.span.start);
    let mut header = format!("style {}", st.name);
    if !st.params.is_empty() {
        let ps: Vec<String> = st
            .params
            .iter()
            .map(|(pn, pt)| format!("{pn}: {}", emit_type(pt)))
            .collect();
        header.push_str(&format!("({})", ps.join(", ")));
    }
    if let Some(base) = &st.extends {
        header.push_str(&format!(" = {base} with"));
    }
    header.push_str(" {");
    em.push_line(ln, indent, &header);
    for (pk, pv, psp) in &st.props {
        em.push_line(
            em.line_of(psp.start),
            indent + 1,
            &format!("{pk}={}", emit_expr_plain(pv, true)),
        );
    }
    for (state_name, props) in &st.states {
        let prefix = if state_name == "placeholder" {
            "::"
        } else {
            ":"
        };
        em.push_line(ln, indent + 1, &format!("{prefix}{state_name} {{"));
        for (pk, pv, psp) in props {
            em.push_line(
                em.line_of(psp.start),
                indent + 2,
                &format!("{pk}={}", emit_expr_plain(pv, true)),
            );
        }
        em.push_line(ln, indent + 1, "}");
    }
    for (_, props) in &st.when_blocks {
        em.push_line(ln, indent + 1, "@media (prefers-reduced-motion: reduce) {");
        for (pk, pv, psp) in props {
            em.push_line(
                em.line_of(psp.start),
                indent + 2,
                &format!("{pk}={}", emit_expr_plain(pv, true)),
            );
        }
        em.push_line(ln, indent + 1, "}");
    }
    em.push_line(ln, indent, "}");
}

fn emit_pure_fn(em: &mut Emitter<'_>, f: &DefDecl) {
    let ln = em.line_of(f.span.start);
    let ps: Vec<String> = f
        .params
        .iter()
        .map(|(pn, pt)| format!("{pn}: {}", emit_type(pt)))
        .collect();
    let ret = f
        .ret
        .as_ref()
        .map(emit_type)
        .unwrap_or_else(|| "string".into());
    em.push_line(
        ln,
        0,
        &format!("fn {}({}): {ret} {{", f.name, ps.join(", ")),
    );
    let mut i = 0;
    while i < f.body.len() {
        if let Stmt::Let {
            name, expr, span, ..
        } = &f.body[i]
        {
            em.push_line(
                em.line_of(span.start),
                1,
                &format!("let {name} = {}", emit_expr_plain(expr, false)),
            );
            i += 1;
        } else {
            break;
        }
    }
    if i < f.body.len() {
        let body_ln = em.line_of(stmt_span(&f.body[i]).start);
        let expr_s = lower_pure_stmts_to_expr(&f.body[i..]);
        em.push_line(body_ln, 1, &expr_s);
    }
    em.push_line(ln, 0, "}");
}

fn stmt_span(s: &Stmt) -> contract_slate::hir_api::Span {
    match s {
        Stmt::Let { span, .. }
        | Stmt::Assign { span, .. }
        | Stmt::If { span, .. }
        | Stmt::IfLet { span, .. }
        | Stmt::Match { span, .. }
        | Stmt::Send { span, .. }
        | Stmt::Emit { span, .. }
        | Stmt::Go { span, .. }
        | Stmt::Back { span }
        | Stmt::Reload { span, .. }
        | Stmt::Reset { span, .. }
        | Stmt::Focus { span, .. }
        | Stmt::Return { span, .. }
        | Stmt::Abort { span }
        | Stmt::Expr { span, .. } => *span,
    }
}

fn shadow_pattern(p: &MatchPattern, subst: &mut BTreeMap<String, String>) {
    match p {
        MatchPattern::Outcome { binders, .. } => {
            for b in binders {
                subst.remove(b);
            }
        }
        MatchPattern::Variant { args, .. } => {
            for a in args {
                shadow_pattern(a, subst);
            }
        }
        MatchPattern::Ident(n, _) => {
            subst.remove(n);
        }
        _ => {}
    }
}

fn lower_pure_stmts_to_expr(stmts: &[Stmt]) -> String {
    lower_pure_stmts_with_subst(stmts, &BTreeMap::new())
}

fn lower_pure_stmts_with_subst(stmts: &[Stmt], subst: &BTreeMap<String, String>) -> String {
    let Some((first, rest)) = stmts.split_first() else {
        return "none".into();
    };
    match first {
        Stmt::Return { expr: Some(e), .. } | Stmt::Expr { expr: e, .. } => {
            emit_expr_plain_subst(e, false, subst)
        }
        Stmt::Return { expr: None, .. } => "none".into(),
        Stmt::Let { name, expr, .. } => {
            let mut next = subst.clone();
            next.insert(
                name.clone(),
                format!("({})", emit_expr_plain_subst(expr, false, subst)),
            );
            lower_pure_stmts_with_subst(rest, &next)
        }
        Stmt::IfLet {
            name,
            expr,
            then_body,
            else_body,
            ..
        } => {
            let subj = emit_expr_plain_subst(expr, false, subst);
            let mut then_subst = subst.clone();
            then_subst.remove(name);
            let then_e = lower_pure_stmts_with_subst(then_body, &then_subst);
            let else_e = if !else_body.is_empty() {
                lower_pure_stmts_with_subst(else_body, subst)
            } else {
                lower_pure_stmts_with_subst(rest, subst)
            };
            format!("match {subj} {{ case some({name}) => {then_e}, case none => {else_e} }}")
        }
        Stmt::If {
            cond,
            then_body,
            elif_branches,
            else_body,
            ..
        } => {
            let mut out = if !else_body.is_empty() {
                lower_pure_stmts_with_subst(else_body, subst)
            } else {
                lower_pure_stmts_with_subst(rest, subst)
            };
            for (ec, eb) in elif_branches.iter().rev() {
                let c = emit_expr_plain_subst(ec, false, subst);
                let b = lower_pure_stmts_with_subst(eb, subst);
                out = format!("({c} ? {b} : {out})");
            }
            let c = emit_expr_plain_subst(cond, false, subst);
            let b = lower_pure_stmts_with_subst(then_body, subst);
            format!("({c} ? {b} : {out})")
        }
        Stmt::Match { subject, arms, .. } => {
            let subj = emit_expr_plain_subst(subject, false, subst);
            let ps: Vec<String> = arms
                .iter()
                .map(|(p, b)| {
                    let mut arm_subst = subst.clone();
                    shadow_pattern(p, &mut arm_subst);
                    format!(
                        "case {} => {}",
                        emit_pattern(p),
                        lower_pure_stmts_with_subst(b, &arm_subst)
                    )
                })
                .collect();
            format!("match {subj} {{ {} }}", ps.join(", "))
        }
        _ => lower_pure_stmts_with_subst(rest, subst),
    }
}

fn emit_component(em: &mut Emitter<'_>, comp: &ComponentDecl, nav_name: Option<&str>) {
    let ln = em.line_of(comp.span.start);
    let mut writes = BTreeSet::new();
    for def in &comp.defs {
        collect_write_names(&def.body, &em.collection_names, &mut writes);
    }
    let ctx = CompCtx {
        loads: comp.loads.iter().map(|l| l.name.clone()).collect(),
        sends: comp
            .sends
            .iter()
            .map(|s| (s.name.clone(), s.clone()))
            .collect(),
        nav_name: nav_name.map(str::to_string),
        collections: em.collection_names.clone(),
        writes,
    };

    let header = if comp.props.is_empty() {
        format!("component {} {{", comp.name)
    } else {
        let ps: Vec<String> = comp
            .props
            .iter()
            .map(|p| {
                let mut s = format!("{}: {}", p.name, emit_type(&p.ty));
                if let Some(def) = &p.default {
                    s.push_str(&format!(" = {}", emit_expr(def, &ctx, false)));
                }
                s
            })
            .collect();
        format!("component {}({}) {{", comp.name, ps.join(", "))
    };
    em.push_line(ln, 0, &header);

    for (sname, sp) in &comp.slots {
        let sln = em.line_of(sp.start);
        match sname {
            Some(n) => em.push_line(sln, 1, &format!("slot {n}")),
            None => em.push_line(sln, 1, "slot"),
        }
    }

    if !comp.injects.is_empty() {
        let iln = em.line_of(comp.injects[0].2.start);
        em.push_line(iln, 1, "inject {");
        for (iname, ity, isp) in &comp.injects {
            em.push_line(
                em.line_of(isp.start),
                2,
                &format!("{iname}: {}", emit_type(ity)),
            );
        }
        em.push_line(iln, 1, "}");
    }

    for st in &comp.states {
        let sln = em.line_of(st.span.start);
        let init_s = emit_expr(&st.init, &ctx, false);
        let persist_s = if st.persist { " persist" } else { "" };
        if let Some(ty) = &st.ty {
            em.push_line(
                sln,
                1,
                &format!("state {}: {} = {init_s}{persist_s}", st.name, emit_type(ty)),
            );
        } else {
            em.push_line(sln, 1, &format!("state {} = {init_s}{persist_s}", st.name));
        }
    }

    for drv in &comp.derives {
        let dln = em.line_of(drv.span.start);
        em.push_line(
            dln,
            1,
            &format!(
                "derive {} = {}",
                drv.name,
                emit_expr(&drv.expr, &ctx, false)
            ),
        );
    }

    for ld in &comp.loads {
        let lln = em.line_of(ld.span.start);
        let args: Vec<String> = ld.args.iter().map(|a| emit_expr(a, &ctx, false)).collect();
        let mut line = format!("resource {} = {}({})", ld.name, ld.source, args.join(", "));
        if let Some((item, list)) = &ld.for_each {
            line.push_str(&format!(" for {item} in {}", emit_expr(list, &ctx, false)));
        }
        if let Some(g) = &ld.when_gate {
            line.push_str(&format!(" when {}", emit_expr(g, &ctx, false)));
        }
        if let Some(prof) = &ld.remote_profile {
            line.push_str(&format!(" as remote {prof}"));
        } else if let Some(ty) = &ld.ty {
            line.push_str(&format!(" as shape {}", emit_type(ty)));
        }
        if let Some(fb) = &ld.fallback {
            line.push_str(&format!(" else {}", emit_expr(fb, &ctx, false)));
        }
        if ld.keep {
            line.push_str(" keep");
        }
        em.push_line(lln, 1, &line);
    }

    // Collect `on s.ok(reply):`, `on s.err(e):`, and `on s.settled:` blocks to wire into `then`.
    let mut on_ok_handlers: BTreeMap<String, &OnDecl> = BTreeMap::new();
    let mut on_err_handlers: BTreeMap<String, &OnDecl> = BTreeMap::new();
    let mut on_settled_handlers: BTreeMap<String, &OnDecl> = BTreeMap::new();
    for o in &comp.ons {
        if o.target.is_empty() {
            continue;
        }
        match o.kind.as_str() {
            "ok" => {
                on_ok_handlers.insert(o.target.clone(), o);
            }
            "err" => {
                on_err_handlers.insert(o.target.clone(), o);
            }
            "settled" => {
                on_settled_handlers.insert(o.target.clone(), o);
            }
            _ => {}
        }
    }

    for sd in &comp.sends {
        let sln = em.line_of(sd.span.start);
        let mut line = format!("mutation {}", sd.name);
        let resolved_ty = sd
            .ty
            .as_ref()
            .or_else(|| em.source_ret_types.get(&sd.source));
        if let Some(ty) = resolved_ty {
            line.push_str(&format!(" as shape {}", emit_type(ty)));
        }
        if matches!(sd.policy, SendPolicyKind::Queue(_)) {
            line.push_str(" queue");
        } else if matches!(sd.policy, SendPolicyKind::Parallel(_)) {
            line.push_str(" parallel");
        }
        if !sd.refreshes.is_empty() {
            line.push_str(&format!(" refreshes {}", sd.refreshes.join(", ")));
        }
        if let Some(th) = &sd.then_action {
            line.push_str(&format!(" then {th}"));
        } else if on_ok_handlers.contains_key(&sd.name)
            || on_err_handlers.contains_key(&sd.name)
            || on_settled_handlers.contains_key(&sd.name)
        {
            line.push_str(&format!(" then __on_{}_settled", sd.name));
        }
        em.push_line(sln, 1, &line);
    }

    if !comp.provides.is_empty() {
        let pln = em.line_of(comp.provides[0].2.start);
        em.push_line(pln, 1, "provide {");
        for (pk, pv, psp) in &comp.provides {
            em.push_line(
                em.line_of(psp.start),
                2,
                &format!("{pk} = {}", emit_expr(pv, &ctx, false)),
            );
        }
        em.push_line(pln, 1, "}");
    }

    if !comp.chrome_entries.is_empty() {
        let cln = em.line_of(comp.chrome_entries[0].2.start);
        em.push_line(cln, 1, "chrome {");
        for (ck, cv, csp) in &comp.chrome_entries {
            em.push_line(
                em.line_of(csp.start),
                2,
                &format!("{ck} = {}", emit_expr(cv, &ctx, false)),
            );
        }
        em.push_line(cln, 1, "}");
    }

    for t in &comp.tasks {
        let tln = em.line_of(t.span.start);
        let mut line = format!("task {}", t.name);
        if t.mount {
            line.push_str(" mount");
        }
        if let Some(g) = &t.when_gate {
            line.push_str(&format!(" when {}", emit_expr(g, &ctx, false)));
        }
        if let Some(k) = &t.key {
            line.push_str(&format!(" key={}", emit_expr(k, &ctx, false)));
        }
        line.push_str(" {");
        em.push_line(tln, 1, &line);
        for (verb, args, sp) in &t.stmts {
            let as_: Vec<String> = args.iter().map(|a| emit_expr(a, &ctx, false)).collect();
            em.push_line(
                em.line_of(sp.start),
                2,
                &format!("{verb}({})", as_.join(", ")),
            );
        }
        em.push_line(tln, 1, "}");
    }

    for st in &comp.styles {
        emit_style_decl(em, st, 1);
    }

    for def in &comp.defs {
        let dln = em.line_of(def.span.start);
        let ps: Vec<String> = def
            .params
            .iter()
            .map(|(pn, pt)| format!("{pn}: {}", emit_type(pt)))
            .collect();
        let hdr = if ps.is_empty() {
            format!("action {} {{", def.name)
        } else {
            format!("action {}({}) {{", def.name, ps.join(", "))
        };
        em.push_line(dln, 1, &hdr);
        if let Some(g) = &def.when_guard {
            em.push_line(dln, 2, &format!("if {} {{", emit_expr(g, &ctx, false)));
            for stmt in &def.body {
                emit_stmt(em, stmt, &ctx, 3);
            }
            em.push_line(dln, 2, "}");
        } else {
            for stmt in &def.body {
                emit_stmt(em, stmt, &ctx, 2);
            }
        }
        em.push_line(dln, 1, "}");
    }

    // Synthesize `then` actions for `on s.ok(reply):` / `on s.err(_):` / `on s.settled:` blocks.
    let mut send_targets: BTreeSet<String> = BTreeSet::new();
    send_targets.extend(on_ok_handlers.keys().cloned());
    send_targets.extend(on_err_handlers.keys().cloned());
    send_targets.extend(on_settled_handlers.keys().cloned());
    for target in send_targets {
        let ok_decl = on_ok_handlers.get(&target).copied();
        let err_decl = on_err_handlers.get(&target).copied();
        let settled_decl = on_settled_handlers.get(&target).copied();
        let oln = em.line_of(ok_decl.or(err_decl).or(settled_decl).unwrap().span.start);
        em.push_line(oln, 1, &format!("action __on_{target}_settled {{"));
        if ok_decl.is_some() || err_decl.is_some() {
            let ok_param = ok_decl
                .and_then(|d| d.params.first().cloned())
                .unwrap_or_else(|| "_".into());
            em.push_line(oln, 2, &format!("match {target} {{"));
            em.push_line(oln, 3, &format!("case some({ok_param}) {{"));
            if let Some(ok_d) = ok_decl {
                for stmt in &ok_d.body {
                    emit_stmt(em, stmt, &ctx, 4);
                }
            }
            em.push_line(oln, 3, "}");
            em.push_line(oln, 3, "case none {");
            if let Some(err_d) = err_decl {
                if let Some(err_p) = err_d.params.first() {
                    if err_p != "_" {
                        em.push_line(oln, 4, &format!("let {err_p} = failure({target})"));
                    }
                }
                for stmt in &err_d.body {
                    emit_stmt(em, stmt, &ctx, 4);
                }
            }
            em.push_line(oln, 3, "}");
            em.push_line(oln, 2, "}");
        }
        if let Some(set_d) = settled_decl {
            for stmt in &set_d.body {
                emit_stmt(em, stmt, &ctx, 2);
            }
        }
        em.push_line(oln, 1, "}");
    }

    for frag in &comp.fragments {
        let fln = em.line_of(frag.span.start);
        let ps: Vec<String> = frag
            .params
            .iter()
            .map(|(pn, pt)| format!("{pn}: {}", emit_type(pt)))
            .collect();
        let hdr = if ps.is_empty() {
            format!("fragment {} {{", frag.name)
        } else {
            format!("fragment {}({}) {{", frag.name, ps.join(", "))
        };
        em.push_line(fln, 1, &hdr);
        for vn in &frag.view {
            emit_view_node(em, vn, &ctx, 2);
        }
        em.push_line(fln, 1, "}");
    }

    em.push_line(ln, 1, "view {");
    for vn in &comp.view {
        emit_view_node(em, vn, &ctx, 2);
    }
    em.push_line(ln, 1, "}");
    em.push_line(ln, 0, "}");
}

#[path = "slate_desugar_body.rs"]
mod body;
use body::*;
