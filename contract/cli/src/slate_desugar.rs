//! Full-stack Contract Slate v1 front-end bridge (`LLP 1229.001` D1–D5, `LLP 1229.005` D1–D5).
//!
//! Parses canonical Slate v1 with `contract_slate::parse_module`, enforces all Slate v1 static
//! checks via `slate_desugar_meta`, lowers the validated `SlateModule` into `contract_syntax::File`
//! with true `O(N)` single-pass monotonic span provenance (`0 B` in release), and attaches
//! Format-7 Slate side-table metadata (`persist_keys`, `load_settlements`, `mutation_policies`,
//! `mount_hooks`).

use crate::CompileError;
use contract_slate::cst::*;
use contract_slate::hir_api::ModuleId;
use contract_slate::SlateDiag;
use contract_syntax::{File, Span, VisitSpans};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

#[path = "slate_desugar_body.rs"]
mod body;
#[path = "slate_desugar_checks.rs"]
mod checks;
#[path = "slate_desugar_expr.rs"]
mod expr_emit;
#[path = "slate_desugar_meta.rs"]
mod meta;

use body::*;
use expr_emit::*;
use meta::{
    attach_slate_metadata, collect_pattern_binders, validate_full_stack_module, ColOrigin,
    EmittedLineOrigins, LineIndex, OriginTable,
};

/// Returns `true` when `m` is a pure Format-7 PIC module requiring no full-stack platform features
/// (routes, API/sources, collections, DI, tasks, theme, previews, tests, properties, asserts,
/// `persist`, `on`, `styles`, or specialized platform tags).
pub(crate) fn can_compile_direct_pic_module(m: &SlateModule) -> bool {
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
        || !m.styles.is_empty()
        || !m.enums.is_empty()
        || !m.pure_fns.is_empty()
        || !m.types.is_empty()
    {
        return false;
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
            || c.states
                .iter()
                .any(|s| s.persist || s.home != StateHome::State)
        {
            return false;
        }
        if view_needs_full_stack(&c.view) || !checks::component_is_direct_pic_supported(c) {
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
                    .any(|a| matches!(a.name.as_str(), "class" | "font" | "box-shadow" | "shadow"));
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
                            | "image"
                            | "img"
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

/// Enforce Slate v1 strict per-module static checks (`H010..H026`, `H031`).
pub(crate) fn run_slate_static_checks(m: &SlateModule) -> Vec<SlateDiag> {
    let mut diags = Vec::new();
    validate_full_stack_module(m, &mut diags);
    for st in &m.styles {
        checks::check_style_when_blocks(st, &mut diags);
    }
    for comp in &m.components {
        for st in &comp.styles {
            checks::check_style_when_blocks(st, &mut diags);
        }
    }
    diags
}

/// Parse canonical Slate v1 source into a validated `contract_syntax::File` with spans remapped
/// in a single `O(N)` pass back to exact authored Slate lines and byte columns.
pub(crate) fn parse_slate_to_syntax_file(
    src: &str,
    source_id: u32,
    file_path: Option<&Path>,
) -> Result<File, Vec<CompileError>> {
    let index = LineIndex::new(src);
    let (m, parse_diags) = contract_slate::parse_module_recovering(ModuleId(source_id), src, None);
    if !parse_diags.is_empty() {
        return Err(parse_diags
            .iter()
            .map(|d| slate_diag_to_error(d, src, &index, source_id, file_path))
            .collect());
    }

    // Enforce Slate v1 strict static checks before lowering to `contract_syntax::File`.
    let diags = run_slate_static_checks(&m);
    if !diags.is_empty() {
        return Err(diags
            .iter()
            .map(|d| slate_diag_to_error(d, src, &index, source_id, file_path))
            .collect());
    }

    let (emitted, origins, emitted_key_exprs) = desugar_module(&m, src, &index);
    let mut file = match contract_syntax::parse_source_partial_raw(&emitted, source_id) {
        Ok(f) => f,
        Err(partial) => {
            let errs: Vec<CompileError> = partial
                .errors
                .into_iter()
                .map(|mut e| {
                    origins.remap_span(&mut e.span);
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

    attach_slate_metadata(&m, &mut file, source_id, &emitted_key_exprs);

    file.visit_spans(&mut |sp| {
        if sp.source_id == source_id && sp.line > 0 {
            origins.remap_span(sp);
        }
    });
    Ok(file)
}

fn slate_diag_to_error(
    d: &SlateDiag,
    src: &str,
    index: &LineIndex,
    source_id: u32,
    file: Option<&Path>,
) -> CompileError {
    let (line, col, end_col) = index.span_to_line_cols(d.span, src);
    CompileError {
        pass: "slate",
        id: d.code.to_string(),
        message: d.message.clone(),
        span: Span::at(line, col, end_col, source_id),
        file: file.map(|p| p.into()),
        related: Box::new([]),
    }
}

// --- AST-to-contract_syntax emitter with true O(N) monotonic origin recording ---

pub(super) struct LineBuf<'a> {
    pub(super) text: String,
    origins: Vec<ColOrigin>,
    base_col: u32,
    index: &'a LineIndex,
    orig_src: &'a str,
}

impl<'a> LineBuf<'a> {
    fn new(indent: usize, index: &'a LineIndex, orig_src: &'a str) -> Self {
        Self {
            text: String::new(),
            origins: Vec::new(),
            base_col: 1 + (indent as u32) * 2,
            index,
            orig_src,
        }
    }

    fn push_str(&mut self, s: &str) {
        self.text.push_str(s);
    }

    fn push_char(&mut self, c: char) {
        self.text.push(c);
    }

    fn push_origin(&mut self, s: &str, sp: contract_slate::hir_api::Span) {
        let start = self.base_col + self.text.len() as u32;
        self.text.push_str(s);
        let end = self.base_col + self.text.len() as u32;
        let (orig_line, orig_col, orig_end_col) = self.index.span_to_line_cols(sp, self.orig_src);
        self.origins.push(ColOrigin {
            emit_col: start,
            emit_end_col: end,
            orig_line,
            orig_col,
            orig_end_col,
        });
    }

    fn push_end_paren(&mut self, default_ln: u32) {
        let start = self.base_col + self.text.len() as u32;
        self.text.push(')');
        let end = self.base_col + self.text.len() as u32;
        let max_ln = self
            .origins
            .iter()
            .map(|o| o.orig_line)
            .fold(default_ln.max(1), u32::max);
        let max_col = self.index.line_end_col(max_ln);
        self.origins.push(ColOrigin {
            emit_col: start,
            emit_end_col: end,
            orig_line: max_ln,
            orig_col: max_col,
            orig_end_col: max_col,
        });
    }

    fn wrap_origin(&mut self, sp: contract_slate::hir_api::Span, f: impl FnOnce(&mut Self)) {
        let start = self.base_col + self.text.len() as u32;
        let insert_at = self.origins.len();
        f(self);
        let end = self.base_col + self.text.len() as u32;
        let (orig_line, orig_col, orig_end_col) = self.index.span_to_line_cols(sp, self.orig_src);
        self.origins.insert(
            insert_at,
            ColOrigin {
                emit_col: start,
                emit_end_col: end,
                orig_line,
                orig_col,
                orig_end_col,
            },
        );
    }
}

struct Emitter<'a> {
    orig_src: &'a str,
    index: &'a LineIndex,
    out: String,
    origins: OriginTable,
    last_orig_line: u32,
    route_names: BTreeSet<String>,
    collection_names: BTreeSet<String>,
    source_ret_types: BTreeMap<String, TypeExpr>,
    emitted_key_exprs: BTreeMap<(String, String), String>,
}

impl<'a> Emitter<'a> {
    fn new(orig_src: &'a str, index: &'a LineIndex) -> Self {
        Self {
            orig_src,
            index,
            out: String::with_capacity(orig_src.len() + 256),
            origins: OriginTable::new(orig_src),
            last_orig_line: 1,
            route_names: BTreeSet::new(),
            collection_names: BTreeSet::new(),
            source_ret_types: BTreeMap::new(),
            emitted_key_exprs: BTreeMap::new(),
        }
    }

    pub(super) fn line_of(&self, byte_off: u32) -> u32 {
        self.index.line_of(byte_off)
    }

    pub(super) fn new_buf(&self, indent: usize) -> LineBuf<'a> {
        LineBuf::new(indent, self.index, self.orig_src)
    }

    pub(super) fn push_buf(&mut self, orig_line: u32, indent: usize, buf: LineBuf<'_>) {
        let ln = orig_line.max(1);
        let max_ln = buf.origins.iter().map(|o| o.orig_line).fold(ln, u32::max);
        for _ in 0..indent {
            self.out.push_str("  ");
        }
        self.out.push_str(&buf.text);
        self.out.push('\n');
        self.origins.lines.push(EmittedLineOrigins {
            default_orig_line: ln,
            entries: buf.origins,
        });
        self.last_orig_line = max_ln;
    }

    pub(super) fn push_line(&mut self, orig_line: u32, indent: usize, text: &str) {
        let ln = orig_line.max(1);
        for _ in 0..indent {
            self.out.push_str("  ");
        }
        self.out.push_str(text);
        self.out.push('\n');
        self.origins.lines.push(EmittedLineOrigins {
            default_orig_line: ln,
            entries: Vec::new(),
        });
        self.last_orig_line = ln;
    }

    pub(super) fn push_cont(&mut self, indent: usize, text: &str) {
        let ln = self.last_orig_line.max(1);
        self.push_line(ln, indent, text);
    }

    pub(super) fn push_close(&mut self, indent: usize) {
        let ln = self.last_orig_line.max(1);
        let max_col = self.index.line_end_col(ln);
        let col = 1 + (indent as u32) * 2;
        for _ in 0..indent {
            self.out.push_str("  ");
        }
        self.out.push_str("}\n");
        self.origins.lines.push(EmittedLineOrigins {
            default_orig_line: ln,
            entries: vec![ColOrigin {
                emit_col: col,
                emit_end_col: col + 1,
                orig_line: ln,
                orig_col: max_col,
                orig_end_col: max_col,
            }],
        });
    }
}

pub(super) struct LoadMeta {
    pub(super) fallback: Option<Expr>,
    pub(super) fallback_is_empty: bool,
}

#[derive(Default)]
pub(super) struct CompCtx {
    pub(super) loads: BTreeMap<String, LoadMeta>,
    pub(super) sends: BTreeMap<String, SendDecl>,
    pub(super) nav_name: Option<String>,
    pub(super) collections: BTreeSet<String>,
    pub(super) writes: BTreeSet<String>,
}

fn desugar_module(
    m: &SlateModule,
    orig_src: &str,
    index: &LineIndex,
) -> (String, OriginTable, BTreeMap<(String, String), String>) {
    let mut em = Emitter::new(orig_src, index);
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
                em.source_ret_types
                    .entry(s.name.clone())
                    .or_insert_with(|| s.ret.clone());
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
            let mut buf = em.new_buf(1);
            buf.push_str(&format!("{k} = "));
            emit_expr_plain_into(&mut buf, v, true);
            em.push_buf(vln, 1, buf);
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

    // 4. `types` and `enums` (+ synthetic `__Sent_<comp>_<send>` shapes when `captures_sent`)
    for t in &m.types {
        emit_type_decl(&mut em, t);
    }
    for e in &m.enums {
        let ln = em.line_of(e.span.start);
        emit_enum_variants(&mut em, &e.name, &e.variants, ln);
    }
    emit_sent_capture_shapes(&mut em, &m.components);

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
        let mut buf = em.new_buf(0);
        buf.push_str("assert ");
        match &a.expr {
            Expr::Binary {
                op: BinOp::Eq,
                left,
                right,
                ..
            } => {
                emit_expr_plain_into(&mut buf, left, false);
                buf.push_str(" === ");
                emit_expr_plain_into(&mut buf, right, false);
            }
            other => emit_expr_plain_into(&mut buf, other, false),
        }
        em.push_buf(ln, 0, buf);
    }

    // 10. `component`
    let nav_name = m.routes.first().map(|r| r.name.clone());
    for comp in &m.components {
        emit_component(&mut em, comp, nav_name.as_deref());
    }

    // 11. `preview` (typed AST), `test`, `properties`
    for p in &m.previews {
        checks::emit_preview_decl(&mut em, p);
    }
    for t in &m.tests {
        emit_raw_test_or_prop(&mut em, orig_src, t.raw_span);
    }
    for pr in &m.properties {
        emit_raw_test_or_prop(&mut em, orig_src, pr.raw_span);
    }

    (em.out, em.origins, em.emitted_key_exprs)
}

fn sent_shape_name(comp_name: &str, send_name: &str) -> String {
    format!("__Sent_{comp_name}_{send_name}")
}

fn emit_sent_capture_shapes(em: &mut Emitter<'_>, components: &[ComponentDecl]) {
    for comp in components {
        for sd in &comp.sends {
            let captures_sent = comp.ons.iter().any(|o| {
                o.target == sd.name
                    && ((matches!(o.kind.as_str(), "ok" | "err") && o.params.len() >= 2)
                        || (o.kind == "settled" && !o.params.is_empty()))
            });
            if !captures_sent {
                continue;
            }
            let ln = em.line_of(sd.span.start);
            let sname = sent_shape_name(&comp.name, &sd.name);
            if sd.params.is_empty() {
                em.push_line(ln, 0, &format!("shape {sname} {{"));
                em.push_line(ln, 1, "_unit: bool");
                em.push_line(ln, 0, "}");
            } else {
                em.push_line(ln, 0, &format!("shape {sname} {{"));
                for (pn, pt) in &sd.params {
                    em.push_line(ln, 1, &format!("{pn}: {}", emit_type(pt)));
                }
                em.push_line(ln, 0, "}");
            }
        }
    }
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
    // Collect `when env.scheme == "dark"|"light"` literal color folds onto base props (`LLP 1231.001` D2).
    let scheme_folds = checks::collect_scheme_folds(st);
    for (pk, pv, psp) in &st.props {
        if let Some(folded) = scheme_folds.get(pk) {
            em.push_line(
                em.line_of(psp.start),
                indent + 1,
                &format!("{pk}=\"{}\"", escape_str(folded)),
            );
        } else {
            let mut buf = em.new_buf(indent + 1);
            buf.push_str(&format!("{pk}="));
            emit_expr_plain_into(&mut buf, pv, true);
            em.push_buf(em.line_of(psp.start), indent + 1, buf);
        }
    }
    for (state_name, props) in &st.states {
        let prefix = if state_name == "placeholder" {
            "::"
        } else {
            ":"
        };
        em.push_line(ln, indent + 1, &format!("{prefix}{state_name} {{"));
        for (pk, pv, psp) in props {
            let mut buf = em.new_buf(indent + 2);
            buf.push_str(&format!("{pk}="));
            emit_expr_plain_into(&mut buf, pv, true);
            em.push_buf(em.line_of(psp.start), indent + 2, buf);
        }
        em.push_line(ln, indent + 1, "}");
    }
    for (cond, props) in &st.when_blocks {
        if checks::classify_style_when(cond) == checks::StyleWhenKind::ReducedMotion {
            em.push_line(ln, indent + 1, "@media (prefers-reduced-motion: reduce) {");
            for (pk, pv, psp) in props {
                let mut buf = em.new_buf(indent + 2);
                buf.push_str(&format!("{pk}="));
                emit_expr_plain_into(&mut buf, pv, true);
                em.push_buf(em.line_of(psp.start), indent + 2, buf);
            }
            em.push_line(ln, indent + 1, "}");
        }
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
            let mut buf = em.new_buf(1);
            buf.push_str(&format!("let {name} = "));
            emit_expr_plain_into(&mut buf, expr, false);
            em.push_buf(em.line_of(span.start), 1, buf);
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
                    let mut binders = BTreeSet::new();
                    collect_pattern_binders(p, &mut binders);
                    for bn in binders {
                        arm_subst.remove(&bn);
                    }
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

fn is_empty_call(expr: &Expr) -> bool {
    matches!(
        expr,
        Expr::Call { callee, .. } if matches!(callee.as_ref(), Expr::Ident(n, _) if n == "empty")
    )
}

fn emit_component(em: &mut Emitter<'_>, comp: &ComponentDecl, nav_name: Option<&str>) {
    let ln = em.line_of(comp.span.start);
    let mut writes = BTreeSet::new();
    for def in &comp.defs {
        collect_write_names(&def.body, &em.collection_names, &mut writes);
    }
    let ctx = CompCtx {
        loads: comp
            .loads
            .iter()
            .map(|l| {
                let fb_empty = l.fallback.as_ref().is_some_and(is_empty_call);
                (
                    l.name.clone(),
                    LoadMeta {
                        fallback: l.fallback.clone(),
                        fallback_is_empty: fb_empty,
                    },
                )
            })
            .collect(),
        sends: comp
            .sends
            .iter()
            .map(|s| (s.name.clone(), s.clone()))
            .collect(),
        nav_name: nav_name.map(str::to_string),
        collections: em.collection_names.clone(),
        writes,
    };
    let empty_bound = BTreeSet::new();

    let header = if comp.props.is_empty() {
        format!("component {} {{", comp.name)
    } else {
        let ps: Vec<String> = comp
            .props
            .iter()
            .map(|p| {
                let mut s = format!("{}: {}", p.name, emit_type(&p.ty));
                if let Some(def) = &p.default {
                    s.push_str(&format!(" = {}", emit_expr(def, &ctx, &empty_bound, false)));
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
        let persist_s = if st.persist || st.home == StateHome::Persist {
            " persist"
        } else {
            ""
        };
        let mut buf = em.new_buf(1);
        if let Some(ty) = &st.ty {
            buf.push_str(&format!("state {}: {} = ", st.name, emit_type(ty)));
        } else {
            buf.push_str(&format!("state {} = ", st.name));
        }
        emit_expr_into(&mut buf, &st.init, &ctx, &empty_bound, false);
        buf.push_str(persist_s);
        em.push_buf(sln, 1, buf);
    }

    for drv in &comp.derives {
        let dln = em.line_of(drv.span.start);
        let mut buf = em.new_buf(1);
        buf.push_str(&format!("derive {} = ", drv.name));
        emit_expr_into(&mut buf, &drv.expr, &ctx, &empty_bound, false);
        em.push_buf(dln, 1, buf);
    }

    for ld in &comp.loads {
        let lln = em.line_of(ld.span.start);
        let mut buf = em.new_buf(1);
        buf.push_str(&format!("resource {} = {}(", ld.name, ld.source));
        for (i, a) in ld.args.iter().enumerate() {
            if i > 0 {
                buf.push_str(", ");
            }
            emit_expr_into(&mut buf, a, &ctx, &empty_bound, false);
        }
        buf.push_char(')');
        if let Some((item, list)) = &ld.for_each {
            buf.push_str(&format!(" for {item} in "));
            emit_expr_into(&mut buf, list, &ctx, &empty_bound, false);
        }
        if let Some(g) = &ld.when_gate {
            buf.push_str(" when ");
            emit_expr_into(&mut buf, g, &ctx, &empty_bound, false);
        }
        if let Some(prof) = &ld.remote_profile {
            buf.push_str(&format!(" as remote {prof}"));
        } else if let Some(ty) = &ld.ty {
            buf.push_str(&format!(" as shape {}", emit_type(ty)));
        }
        // Only emit legacy `else empty(...)` on `resource` when `fallback` is `empty(...)`
        // (arbitrary `else F` expressions evaluate via `(__res_current(x) ?? F)` on bare reads).
        if let Some(fb) = &ld.fallback {
            if is_empty_call(fb) {
                buf.push_str(" else ");
                emit_expr_into(&mut buf, fb, &ctx, &empty_bound, false);
            }
        }
        em.push_buf(lln, 1, buf);
    }

    // Emit mutations WITHOUT `then` (Slate settlement runs via `mutation_policies` side table).
    for sd in &comp.sends {
        let sln = em.line_of(sd.span.start);
        if let Some(ke) = &sd.queue_key {
            let mut kbound = BTreeSet::new();
            for (pn, _) in &sd.params {
                kbound.insert(pn.clone());
            }
            let ke_str = emit_expr(ke, &ctx, &kbound, false);
            em.emitted_key_exprs
                .insert((comp.name.clone(), sd.name.clone()), ke_str);
        }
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
        }
        em.push_line(sln, 1, &line);
    }

    if !comp.provides.is_empty() {
        let pln = em.line_of(comp.provides[0].2.start);
        em.push_line(pln, 1, "provide {");
        for (pk, pv, psp) in &comp.provides {
            let mut buf = em.new_buf(2);
            buf.push_str(&format!("{pk} = "));
            emit_expr_into(&mut buf, pv, &ctx, &empty_bound, false);
            em.push_buf(em.line_of(psp.start), 2, buf);
        }
        em.push_line(pln, 1, "}");
    }

    if !comp.chrome_entries.is_empty() {
        let cln = em.line_of(comp.chrome_entries[0].2.start);
        em.push_line(cln, 1, "chrome {");
        for (ck, cv, csp) in &comp.chrome_entries {
            let mut buf = em.new_buf(2);
            buf.push_str(&format!("{ck} = "));
            emit_expr_into(&mut buf, cv, &ctx, &empty_bound, false);
            em.push_buf(em.line_of(csp.start), 2, buf);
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
            line.push_str(&format!(
                " when {}",
                emit_expr(g, &ctx, &empty_bound, false)
            ));
        }
        if let Some(k) = &t.key {
            line.push_str(&format!(" key={}", emit_expr(k, &ctx, &empty_bound, false)));
        }
        line.push_str(" {");
        em.push_line(tln, 1, &line);
        for (verb, args, sp) in &t.stmts {
            let as_: Vec<String> = args
                .iter()
                .map(|a| emit_expr(a, &ctx, &empty_bound, false))
                .collect();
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
        let mut bound = BTreeSet::new();
        let ps: Vec<String> = def
            .params
            .iter()
            .map(|(pn, pt)| {
                bound.insert(pn.clone());
                format!("{pn}: {}", emit_type(pt))
            })
            .collect();
        let hdr = if ps.is_empty() {
            format!("action {} {{", def.name)
        } else {
            format!("action {}({}) {{", def.name, ps.join(", "))
        };
        em.push_line(dln, 1, &hdr);
        if let Some(g) = &def.when_guard {
            let mut buf = em.new_buf(2);
            buf.push_str("if ");
            emit_expr_into(&mut buf, g, &ctx, &bound, false);
            buf.push_str(" {");
            em.push_buf(dln, 2, buf);
            emit_stmt_list(em, &def.body, &ctx, &bound, 3);
            em.push_close(2);
        } else {
            emit_stmt_list(em, &def.body, &ctx, &bound, 2);
        }
        em.push_close(1);
    }

    // Synthesize separate settlement actions for `on <send|load>.{ok,err,settled}` and `on mount:`.
    emit_settlement_and_mount_actions(em, comp, &ctx);

    for frag in &comp.fragments {
        let fln = em.line_of(frag.span.start);
        let mut bound = BTreeSet::new();
        let ps: Vec<String> = frag
            .params
            .iter()
            .map(|(pn, pt)| {
                bound.insert(pn.clone());
                format!("{pn}: {}", emit_type(pt))
            })
            .collect();
        let hdr = if ps.is_empty() {
            format!("fragment {} {{", frag.name)
        } else {
            format!("fragment {}({}) {{", frag.name, ps.join(", "))
        };
        em.push_line(fln, 1, &hdr);
        emit_view_list(em, &frag.view, &ctx, &bound, 2);
        em.push_close(1);
    }

    em.push_line(ln, 1, "view {");
    emit_view_list(em, &comp.view, &ctx, &empty_bound, 2);
    em.push_close(1);
    em.push_close(0);
}

fn emit_settlement_and_mount_actions(em: &mut Emitter<'_>, comp: &ComponentDecl, ctx: &CompCtx) {
    let mut mount_idx = 0usize;
    for o in &comp.ons {
        let oln = em.line_of(o.span.start);
        if o.kind == "mount" {
            em.push_line(oln, 1, &format!("action __on_mount_{mount_idx} {{"));
            mount_idx += 1;
            emit_stmt_list(em, &o.body, ctx, &BTreeSet::new(), 2);
            em.push_close(1);
            continue;
        }
        if o.target.is_empty() || !matches!(o.kind.as_str(), "ok" | "err" | "settled") {
            continue;
        }
        let is_send = ctx.sends.contains_key(&o.target);
        let prefix = if is_send { "send" } else { "load" };
        let act_name = format!("__on_{prefix}_{}_{}", o.target, o.kind);
        let mut bound = BTreeSet::new();
        let mut params = Vec::new();
        let norm_param = |p: &str, idx: usize| -> String {
            if p == "_" {
                format!("__unused_{idx}")
            } else {
                p.to_string()
            }
        };
        match o.kind.as_str() {
            "ok" => {
                if let Some(p0) = o.params.first() {
                    let pname = norm_param(p0, 0);
                    let pty = if let Some(sd) = ctx.sends.get(&o.target) {
                        sd.ty
                            .as_ref()
                            .or_else(|| em.source_ret_types.get(&sd.source))
                            .map(emit_type)
                            .unwrap_or_else(|| "string".into())
                    } else if let Some(ld) = comp.loads.iter().find(|l| l.name == o.target) {
                        ld.ty
                            .as_ref()
                            .or_else(|| em.source_ret_types.get(&ld.source))
                            .map(emit_type)
                            .unwrap_or_else(|| "string".into())
                    } else {
                        "string".into()
                    };
                    bound.insert(pname.clone());
                    params.push(format!("{pname}: {pty}"));
                }
                if is_send {
                    if let Some(p1) = o.params.get(1) {
                        let pname = norm_param(p1, 1);
                        bound.insert(pname.clone());
                        params.push(format!(
                            "{pname}: {}",
                            sent_shape_name(&comp.name, &o.target)
                        ));
                    }
                }
            }
            "err" => {
                if let Some(p0) = o.params.first() {
                    let pname = norm_param(p0, 0);
                    bound.insert(pname.clone());
                    params.push(format!("{pname}: Failure"));
                }
                if is_send {
                    if let Some(p1) = o.params.get(1) {
                        let pname = norm_param(p1, 1);
                        bound.insert(pname.clone());
                        params.push(format!(
                            "{pname}: {}",
                            sent_shape_name(&comp.name, &o.target)
                        ));
                    }
                }
            }
            "settled" => {
                if is_send {
                    if let Some(p0) = o.params.first() {
                        let pname = norm_param(p0, 0);
                        bound.insert(pname.clone());
                        params.push(format!(
                            "{pname}: {}",
                            sent_shape_name(&comp.name, &o.target)
                        ));
                    }
                }
            }
            _ => {}
        }
        let hdr = if params.is_empty() {
            format!("action {act_name} {{")
        } else {
            format!("action {act_name}({}) {{", params.join(", "))
        };
        em.push_line(oln, 1, &hdr);
        emit_stmt_list(em, &o.body, ctx, &bound, 2);
        em.push_close(1);
    }
}
