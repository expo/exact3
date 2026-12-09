//! Full-stack Slate v1 validation, O(N) origin provenance table, and AST metadata attachment
//! (`LLP 1229.005` D1–D5).

use contract_slate::cst::*;
use contract_slate::hir_checks::{
    check_bounded_list_init, check_no_quoted_light_dark, check_on_signature,
    check_redundant_send_pending_guard, check_routes, check_sum_variants_homogeneous,
    check_with_style_props,
};
use contract_slate::props_table::is_pure_color_prop;
use contract_slate::SlateDiag;
use contract_syntax::{File, SlateLoadSettlement, SlateMutationPolicy, Span};
use std::collections::{BTreeMap, BTreeSet};

/// Precomputed `O(N)` line-start byte index for `O(log L)` authored span conversion.
pub(super) struct LineIndex {
    line_starts: Vec<usize>,
    len: usize,
}

impl LineIndex {
    pub(super) fn new(src: &str) -> Self {
        let mut line_starts = vec![0usize];
        for (i, b) in src.bytes().enumerate() {
            if b == b'\n' {
                line_starts.push(i + 1);
            }
        }
        Self {
            line_starts,
            len: src.len(),
        }
    }

    /// 1-based line number for `byte_off`.
    pub(super) fn line_of(&self, byte_off: u32) -> u32 {
        let off = (byte_off as usize).min(self.len);
        match self.line_starts.binary_search(&off) {
            Ok(idx) => idx as u32 + 1,
            Err(idx) => idx.max(1) as u32,
        }
    }

    /// 1-based end column (byte length + 1) of 1-based `line`.
    pub(super) fn line_end_col(&self, line: u32) -> u32 {
        let idx = line.saturating_sub(1) as usize;
        let Some(&start) = self.line_starts.get(idx) else {
            return 1;
        };
        let end = self
            .line_starts
            .get(idx + 1)
            .map(|&n| n.saturating_sub(1))
            .unwrap_or(self.len);
        (end.saturating_sub(start)) as u32 + 1
    }

    /// Convert a Slate byte span to 1-based `(line, col_start, col_end)` clamped to the start line.
    pub(super) fn span_to_line_cols(
        &self,
        span: contract_slate::hir_api::Span,
        src: &str,
    ) -> (u32, u32, u32) {
        let mut start = (span.start as usize).min(self.len);
        while start > 0 && !src.is_char_boundary(start) {
            start -= 1;
        }
        let mut end = (span.end as usize).min(self.len).max(start);
        while end > start && !src.is_char_boundary(end) {
            end -= 1;
        }
        let line_idx = match self.line_starts.binary_search(&start) {
            Ok(i) => i,
            Err(i) => i.saturating_sub(1),
        };
        let line_start = self.line_starts[line_idx];
        let line_end = self
            .line_starts
            .get(line_idx + 1)
            .map(|&next| next.saturating_sub(1))
            .unwrap_or(self.len);
        let clamped_end = end.min(line_end).max(start);
        let col = (start - line_start) as u32 + 1;
        let end_col = (clamped_end - line_start) as u32 + 1;
        (line_idx as u32 + 1, col, end_col)
    }
}

/// One authored origin recorded monotonically as an emitted line is built (`LLP 1229.005` D5.2).
#[derive(Clone, Copy, Debug)]
pub(super) struct ColOrigin {
    pub(super) emit_col: u32,
    pub(super) emit_end_col: u32,
    pub(super) orig_line: u32,
    pub(super) orig_col: u32,
    pub(super) orig_end_col: u32,
}

#[derive(Clone, Debug)]
pub(super) struct EmittedLineOrigins {
    pub(super) default_orig_line: u32,
    pub(super) entries: Vec<ColOrigin>,
}

/// True `O(N)` single-pass dev-only origin table (`0 B` retained in release plans).
pub(super) struct OriginTable {
    pub(super) lines: Vec<EmittedLineOrigins>,
    pub(super) orig_line_lens: Vec<u32>,
}

impl OriginTable {
    pub(super) fn new(orig_src: &str) -> Self {
        let orig_line_lens = orig_src.lines().map(|l| l.len() as u32).collect();
        Self {
            lines: Vec::new(),
            orig_line_lens,
        }
    }

    /// Remap a single `contract_syntax::Span` in `O(log K)` using recorded monotonic column origins.
    pub(super) fn remap_span(&self, sp: &mut Span) {
        let idx = sp.line.saturating_sub(1) as usize;
        let Some(line_entry) = self.lines.get(idx) else {
            return;
        };
        if !line_entry.entries.is_empty() {
            // Find the tightest recorded origin covering `[sp.col, sp.end_col]`, preferring an
            // exact match so duplicated identifiers on one line disambiguate cleanly.
            let mut best: Option<(u32, &ColOrigin)> = None;
            let pos = line_entry.entries.partition_point(|e| e.emit_col <= sp.col);
            // Inspect entries starting at or before `sp.col` (scanning backward a few entries
            // to handle enclosing expressions wrapping inner tokens).
            for cand in line_entry.entries[..pos].iter().rev() {
                if cand.emit_end_col >= sp.end_col.max(sp.col) {
                    let width = cand.emit_end_col.saturating_sub(cand.emit_col);
                    if best.is_none_or(|(bw, _)| width < bw) {
                        best = Some((width, cand));
                    }
                    if cand.emit_col == sp.col && cand.emit_end_col == sp.end_col {
                        break;
                    }
                }
            }
            if let Some((_, orig)) = best {
                sp.line = orig.orig_line;
                sp.col = orig.orig_col;
                sp.end_col = orig.orig_end_col.max(orig.orig_col);
                return;
            }
        }
        sp.line = line_entry.default_orig_line;
        let max_col = self
            .orig_line_lens
            .get(sp.line.saturating_sub(1) as usize)
            .copied()
            .unwrap_or(0)
            + 1;
        sp.col = sp.col.min(max_col).max(1);
        sp.end_col = sp.end_col.min(max_col).max(sp.col);
    }
}

/// Enforce all Slate v1 static semantic rules before full-stack desugaring (`LLP 1229.005` D1–D5).
pub(super) fn validate_full_stack_module(m: &SlateModule, diags: &mut Vec<SlateDiag>) {
    check_routes(&m.routes, diags);

    // 1. Top-level sum homogeneity & inline sum refusal (`D3.3`).
    for t in &m.types {
        if let TypeExpr::Sum(variants) = &t.body {
            check_sum_variants_homogeneous(&t.name, variants, t.span, diags);
        } else {
            check_inline_type_expr(&t.body, t.span, diags);
        }
    }
    for e in &m.enums {
        check_sum_variants_homogeneous(&e.name, &e.variants, e.span, diags);
    }

    // 2. Style & theme light-dark color checks (`D4.4`).
    for (k, v, _) in &m.theme {
        if is_pure_color_prop(k) {
            check_no_quoted_light_dark(v, k, diags);
        }
        check_expr_light_dark(v, diags);
    }
    for st in &m.styles {
        validate_style_decl(st, diags);
    }

    // 3. Pure `fn` checks: refuse `abort` (`D3.2`), check inline sums & light-dark.
    for f in &m.pure_fns {
        for (_, pty) in &f.params {
            check_inline_type_expr(pty, f.span, diags);
        }
        if let Some(rty) = &f.ret {
            check_inline_type_expr(rty, f.span, diags);
        }
        check_no_abort_in_pure(&f.body, &f.name, diags);
    }

    // Collect module-level sources (name -> param count) and collections.
    let mut source_arities = BTreeMap::<String, usize>::new();
    for s in &m.sources {
        source_arities.insert(s.name.clone(), s.params.len());
    }
    for api in &m.apis {
        for s in &api.sources {
            source_arities.insert(format!("{}.{}", api.name, s.name), s.params.len());
            source_arities
                .entry(s.name.clone())
                .or_insert(s.params.len());
        }
    }
    let collections: BTreeSet<String> = m.collections.iter().map(|c| c.name.clone()).collect();

    let mut persist_keys = BTreeSet::<String>::new();
    let mut total_mount_hooks = 0usize;

    for comp in &m.components {
        for p in &comp.props {
            check_inline_type_expr(&p.ty, p.span, diags);
        }
        for (_, ity, isp) in &comp.injects {
            check_inline_type_expr(ity, *isp, diags);
        }
        for st in &comp.states {
            if let Some(ty) = &st.ty {
                check_inline_type_expr(ty, st.span, diags);
            }
            check_bounded_list_init(st.ty.as_ref(), &st.init, st.span, diags);
            match st.home {
                StateHome::State => {}
                StateHome::Persist => {
                    let key = st.key.as_deref().unwrap_or("").trim();
                    if key.is_empty() {
                        diags.push(
                            SlateDiag::new(
                                "H026",
                                format!(
                                    "`persist {}` requires a non-empty `key=\"...\"` (`LLP 1229.001` D2.3)",
                                    st.name
                                ),
                                st.span,
                            )
                            .with_fix(format!("persist {} key=\"{}\"", st.name, st.name)),
                        );
                    } else if !persist_keys.insert(key.to_string()) {
                        diags.push(SlateDiag::new(
                            "H026",
                            format!("duplicate persistence key `\"{key}\"`"),
                            st.span,
                        ));
                    }
                }
                StateHome::Url | StateHome::Entry | StateHome::Session | StateHome::Secret => {
                    diags.push(SlateDiag::new(
                        "D003",
                        format!(
                            "state home `{:?}` on `{}` is not yet supported in Slate v1 full-stack lowering (fail-closed `P13`)",
                            st.home, st.name
                        ),
                        st.span,
                    ));
                }
            }
            if st.persist && st.home != StateHome::Persist {
                if let Some(k) = &st.key {
                    let key = k.trim();
                    if key.is_empty() || !persist_keys.insert(key.to_string()) {
                        diags.push(SlateDiag::new(
                            "H026",
                            format!("invalid or duplicate persistence key `\"{key}\"`"),
                            st.span,
                        ));
                    }
                }
            }
        }
        for st in &comp.styles {
            validate_style_decl(st, diags);
        }

        // Load & send inventories for status/start checking.
        let mut load_info = BTreeMap::<String, (bool, bool)>::new(); // name -> (gated, has_else)
        for ld in &comp.loads {
            load_info.insert(
                ld.name.clone(),
                (ld.when_gate.is_some(), ld.fallback.is_some()),
            );
        }
        let mut send_map = BTreeMap::<String, &SendDecl>::new();
        for sd in &comp.sends {
            if !sd.optimistic.is_empty() {
                diags.push(SlateDiag::new(
                    "D003",
                    format!(
                        "`optimistic:` on send `{}` is deferred to v1.x (fail-closed `P13`)",
                        sd.name
                    ),
                    sd.optimistic[0].2,
                ));
            }
            send_map.insert(sd.name.clone(), sd);
        }

        // Settlement & lifecycle `on` checks: duplicate refusal, `on s.sent` refusal, 64 mount cap.
        let mut seen_ons = BTreeSet::<(String, String)>::new();
        for o in &comp.ons {
            check_on_signature(o, diags);
            if o.kind == "sent" {
                diags.push(SlateDiag::new(
                    "D003",
                    format!(
                        "`on {}.sent:` is deferred to v1.x (fail-closed `P13`)",
                        o.target
                    ),
                    o.span,
                ));
                continue;
            }
            if o.kind == "mount" {
                total_mount_hooks += 1;
                if total_mount_hooks > 64 {
                    diags.push(SlateDiag::new(
                        "H026",
                        "`on mount:` exceeds the static maximum of 64 mount hooks per program",
                        o.span,
                    ));
                }
            } else if !o.target.is_empty() && !seen_ons.insert((o.target.clone(), o.kind.clone())) {
                diags.push(SlateDiag::new(
                    "H026",
                    format!("duplicate `on {}.{}` handler", o.target, o.kind),
                    o.span,
                ));
            }
            let mut bound = BTreeSet::new();
            for p in &o.params {
                bound.insert(p.clone());
            }
            check_stmts_full(
                &o.body,
                &load_info,
                &send_map,
                &source_arities,
                &mut bound,
                diags,
            );
        }

        // Component-level non-collection names (for shadowed-collection keyless-`for` check).
        let mut comp_locals = BTreeSet::<String>::new();
        for p in &comp.props {
            comp_locals.insert(p.name.clone());
        }
        for s in &comp.states {
            comp_locals.insert(s.name.clone());
        }
        for d in &comp.derives {
            comp_locals.insert(d.name.clone());
        }
        for l in &comp.loads {
            comp_locals.insert(l.name.clone());
        }
        for s in &comp.sends {
            comp_locals.insert(s.name.clone());
        }

        // Check derives, loads, sends, provides, defs, fragments, and view.
        let empty_bound = BTreeSet::new();
        for d in &comp.derives {
            check_expr_full(&d.expr, &load_info, &send_map, &empty_bound, false, diags);
        }
        for ld in &comp.loads {
            for a in &ld.args {
                check_expr_full(a, &load_info, &send_map, &empty_bound, false, diags);
            }
            if let Some(g) = &ld.when_gate {
                check_expr_full(g, &load_info, &send_map, &empty_bound, false, diags);
            }
            if let Some(fb) = &ld.fallback {
                check_expr_full(fb, &load_info, &send_map, &empty_bound, false, diags);
            }
        }
        for d in &comp.defs {
            check_redundant_send_pending_guard(d, diags);
            let mut bound = BTreeSet::new();
            for (pn, pty) in &d.params {
                check_inline_type_expr(pty, d.span, diags);
                bound.insert(pn.clone());
            }
            if let Some(g) = &d.when_guard {
                check_expr_full(g, &load_info, &send_map, &bound, false, diags);
            }
            check_stmts_full(
                &d.body,
                &load_info,
                &send_map,
                &source_arities,
                &mut bound,
                diags,
            );
        }
        for frag in &comp.fragments {
            let mut bound = BTreeSet::new();
            for (pn, _) in &frag.params {
                bound.insert(pn.clone());
            }
            check_view_full(
                &frag.view,
                &load_info,
                &send_map,
                &collections,
                &comp_locals,
                &bound,
                diags,
            );
        }
        check_view_full(
            &comp.view,
            &load_info,
            &send_map,
            &collections,
            &comp_locals,
            &empty_bound,
            diags,
        );
    }
}

fn validate_style_decl(st: &StyleDecl, diags: &mut Vec<SlateDiag>) {
    for (k, v, _) in &st.props {
        if is_pure_color_prop(k) {
            check_no_quoted_light_dark(v, k, diags);
        }
        check_expr_light_dark(v, diags);
    }
    for (_, props) in &st.states {
        for (k, v, _) in props {
            if is_pure_color_prop(k) {
                check_no_quoted_light_dark(v, k, diags);
            }
            check_expr_light_dark(v, diags);
        }
    }
    for (_, props) in &st.when_blocks {
        for (k, v, _) in props {
            if is_pure_color_prop(k) {
                check_no_quoted_light_dark(v, k, diags);
            }
            check_expr_light_dark(v, diags);
        }
    }
}

fn check_inline_type_expr(
    ty: &TypeExpr,
    span: contract_slate::hir_api::Span,
    diags: &mut Vec<SlateDiag>,
) {
    match ty {
        TypeExpr::Sum(variants) => {
            if !variants
                .iter()
                .all(|v| matches!(v, SumVariant::StringLit(_)))
            {
                diags.push(SlateDiag::new(
                    "H026",
                    "inline tagged sum types are not supported; declare a top-level `type Name = ...` or `enum Name:`",
                    span,
                ));
            }
        }
        TypeExpr::Option(i)
        | TypeExpr::List(i)
        | TypeExpr::BoundedList(i, _)
        | TypeExpr::Refined(i, _) => {
            check_inline_type_expr(i, span, diags);
        }
        TypeExpr::Event(ps) => {
            for p in ps {
                check_inline_type_expr(p, span, diags);
            }
        }
        TypeExpr::Record(fs) => {
            for (_, ft) in fs {
                check_inline_type_expr(ft, span, diags);
            }
        }
        _ => {}
    }
}

fn check_no_abort_in_pure(stmts: &[Stmt], fn_name: &str, diags: &mut Vec<SlateDiag>) {
    for s in stmts {
        match s {
            Stmt::Abort { span } => diags.push(SlateDiag::new(
                "H026",
                format!("`abort` is forbidden inside pure `fn {fn_name}` (`LLP 1229.005` D3.2)"),
                *span,
            )),
            Stmt::If {
                then_body,
                elif_branches,
                else_body,
                ..
            } => {
                check_no_abort_in_pure(then_body, fn_name, diags);
                for (_, b) in elif_branches {
                    check_no_abort_in_pure(b, fn_name, diags);
                }
                check_no_abort_in_pure(else_body, fn_name, diags);
            }
            Stmt::IfLet {
                then_body,
                else_body,
                ..
            } => {
                check_no_abort_in_pure(then_body, fn_name, diags);
                check_no_abort_in_pure(else_body, fn_name, diags);
            }
            Stmt::Match { arms, .. } => {
                for (_, b) in arms {
                    check_no_abort_in_pure(b, fn_name, diags);
                }
            }
            _ => {}
        }
    }
}

fn check_stmts_full(
    stmts: &[Stmt],
    loads: &BTreeMap<String, (bool, bool)>,
    sends: &BTreeMap<String, &SendDecl>,
    sources: &BTreeMap<String, usize>,
    bound: &mut BTreeSet<String>,
    diags: &mut Vec<SlateDiag>,
) {
    let saved_len_names: Vec<String> = bound.iter().cloned().collect();
    for s in stmts {
        match s {
            Stmt::Let { name, expr, .. } => {
                check_expr_full(expr, loads, sends, bound, false, diags);
                bound.insert(name.clone());
            }
            Stmt::Assign { expr, .. } | Stmt::Expr { expr, .. } => {
                check_expr_full(expr, loads, sends, bound, false, diags);
            }
            Stmt::Return { expr: Some(e), .. } => {
                check_expr_full(e, loads, sends, bound, false, diags);
            }
            Stmt::If {
                cond,
                then_body,
                elif_branches,
                else_body,
                ..
            } => {
                check_expr_full(cond, loads, sends, bound, false, diags);
                check_stmts_full(then_body, loads, sends, sources, &mut bound.clone(), diags);
                for (ec, eb) in elif_branches {
                    check_expr_full(ec, loads, sends, bound, false, diags);
                    check_stmts_full(eb, loads, sends, sources, &mut bound.clone(), diags);
                }
                check_stmts_full(else_body, loads, sends, sources, &mut bound.clone(), diags);
            }
            Stmt::IfLet {
                name,
                expr,
                then_body,
                else_body,
                ..
            } => {
                check_expr_full(expr, loads, sends, bound, false, diags);
                let mut inner = bound.clone();
                inner.insert(name.clone());
                check_stmts_full(then_body, loads, sends, sources, &mut inner, diags);
                check_stmts_full(else_body, loads, sends, sources, &mut bound.clone(), diags);
            }
            Stmt::Match { subject, arms, .. } => {
                let is_handle = matches!(subject, Expr::Ident(n, _) if !bound.contains(n) && (loads.contains_key(n) || sends.contains_key(n)));
                check_expr_full(subject, loads, sends, bound, is_handle, diags);
                for (pat, body) in arms {
                    let mut inner = bound.clone();
                    collect_pattern_binders(pat, &mut inner);
                    check_stmts_full(body, loads, sends, sources, &mut inner, diags);
                }
            }
            Stmt::Send {
                slot,
                source,
                args,
                span,
            } => {
                for a in args {
                    check_expr_full(a, loads, sends, bound, false, diags);
                }
                let Some(sd) = sends.get(slot) else {
                    diags.push(SlateDiag::new(
                        "H003",
                        format!("`start {slot}` names no declared `send` in this component"),
                        *span,
                    ));
                    continue;
                };
                let is_bound_send = !sd.source.is_empty();
                match (is_bound_send, source) {
                    (true, Some(src)) => {
                        diags.push(
                            SlateDiag::new(
                                "H026",
                                format!(
                                    "`send {slot}` is already bound to `{}`; invoke it with `start {slot}(...)`, not `start {slot} = {src}(...)`",
                                    sd.source
                                ),
                                *span,
                            )
                            .with_fix(format!("start {slot}(...)")),
                        );
                    }
                    (false, None) => {
                        diags.push(
                            SlateDiag::new(
                                "H026",
                                format!(
                                    "`send {slot}` is an unbound polymorphic send; invoke it with `start {slot} = <source>(...)`"
                                ),
                                *span,
                            )
                            .with_fix(format!("start {slot} = <source>(...)")),
                        );
                    }
                    (true, None) => {
                        if args.len() != sd.params.len() {
                            diags.push(SlateDiag::new(
                                "H026",
                                format!(
                                    "`start {slot}(...)` expects {} argument(s), given {}",
                                    sd.params.len(),
                                    args.len()
                                ),
                                *span,
                            ));
                        }
                    }
                    (false, Some(src)) => {
                        if let Some(&want_arity) = sources.get(src) {
                            if args.len() != want_arity {
                                diags.push(SlateDiag::new(
                                    "H026",
                                    format!(
                                        "`start {slot} = {src}(...)` expects {want_arity} argument(s), given {}",
                                        args.len()
                                    ),
                                    *span,
                                ));
                            }
                        }
                    }
                }
            }
            Stmt::Emit { args, .. } | Stmt::Go { args, .. } => {
                for a in args {
                    check_expr_full(a, loads, sends, bound, false, diags);
                }
            }
            _ => {}
        }
    }
    bound.clear();
    bound.extend(saved_len_names);
}

#[allow(clippy::too_many_arguments)]
fn check_view_full(
    nodes: &[ViewNode],
    loads: &BTreeMap<String, (bool, bool)>,
    sends: &BTreeMap<String, &SendDecl>,
    collections: &BTreeSet<String>,
    comp_locals: &BTreeSet<String>,
    bound: &BTreeSet<String>,
    diags: &mut Vec<SlateDiag>,
) {
    let mut local_bound = bound.clone();
    for n in nodes {
        check_with_style_props(n, diags);
        match n {
            ViewNode::Let { name, expr, .. } => {
                check_expr_full(expr, loads, sends, &local_bound, false, diags);
                local_bound.insert(name.clone());
            }
            ViewNode::Element {
                attrs,
                inline_content,
                children,
                ..
            } => {
                if let Some(ic) = inline_content {
                    check_expr_full(ic, loads, sends, &local_bound, false, diags);
                }
                for a in attrs {
                    if is_pure_color_prop(&a.name) {
                        check_no_quoted_light_dark(&a.value, &a.name, diags);
                    }
                    check_expr_full(&a.value, loads, sends, &local_bound, false, diags);
                }
                check_view_full(
                    children,
                    loads,
                    sends,
                    collections,
                    comp_locals,
                    &local_bound,
                    diags,
                );
            }
            ViewNode::ComponentUse {
                attrs, children, ..
            } => {
                for a in attrs {
                    check_expr_full(&a.value, loads, sends, &local_bound, false, diags);
                }
                check_view_full(
                    children,
                    loads,
                    sends,
                    collections,
                    comp_locals,
                    &local_bound,
                    diags,
                );
            }
            ViewNode::WithStyle { attrs, body, .. } => {
                for a in attrs {
                    if is_pure_color_prop(&a.name) {
                        check_no_quoted_light_dark(&a.value, &a.name, diags);
                    }
                    check_expr_full(&a.value, loads, sends, &local_bound, false, diags);
                }
                check_view_full(
                    body,
                    loads,
                    sends,
                    collections,
                    comp_locals,
                    &local_bound,
                    diags,
                );
            }
            ViewNode::Chrome { body, .. } => {
                check_view_full(
                    body,
                    loads,
                    sends,
                    collections,
                    comp_locals,
                    &local_bound,
                    diags,
                );
            }
            ViewNode::If {
                cond,
                then_children,
                elif_branches,
                else_children,
                ..
            } => {
                check_expr_full(cond, loads, sends, &local_bound, false, diags);
                check_view_full(
                    then_children,
                    loads,
                    sends,
                    collections,
                    comp_locals,
                    &local_bound,
                    diags,
                );
                for (ec, eb) in elif_branches {
                    check_expr_full(ec, loads, sends, &local_bound, false, diags);
                    check_view_full(
                        eb,
                        loads,
                        sends,
                        collections,
                        comp_locals,
                        &local_bound,
                        diags,
                    );
                }
                check_view_full(
                    else_children,
                    loads,
                    sends,
                    collections,
                    comp_locals,
                    &local_bound,
                    diags,
                );
            }
            ViewNode::IfLet {
                name,
                expr,
                then_children,
                else_children,
                ..
            } => {
                check_expr_full(expr, loads, sends, &local_bound, false, diags);
                let mut inner = local_bound.clone();
                inner.insert(name.clone());
                check_view_full(
                    then_children,
                    loads,
                    sends,
                    collections,
                    comp_locals,
                    &inner,
                    diags,
                );
                check_view_full(
                    else_children,
                    loads,
                    sends,
                    collections,
                    comp_locals,
                    &local_bound,
                    diags,
                );
            }
            ViewNode::Match { subject, arms, .. } => {
                let is_handle = matches!(subject, Expr::Ident(n, _) if !local_bound.contains(n) && (loads.contains_key(n) || sends.contains_key(n)));
                check_expr_full(subject, loads, sends, &local_bound, is_handle, diags);
                for (pat, body) in arms {
                    let mut inner = local_bound.clone();
                    collect_pattern_binders(pat, &mut inner);
                    check_view_full(body, loads, sends, collections, comp_locals, &inner, diags);
                }
            }
            ViewNode::For {
                item,
                index,
                list,
                key,
                body,
                empty,
                span,
            } => {
                check_expr_full(list, loads, sends, &local_bound, false, diags);
                if key.is_none() {
                    let is_unshadowed_collection = matches!(
                        list,
                        Expr::Ident(n, _)
                            if collections.contains(n)
                                && !local_bound.contains(n)
                                && !comp_locals.contains(n)
                    );
                    if !is_unshadowed_collection {
                        diags.push(
                            SlateDiag::new(
                                "S014",
                                "`for` requires an explicit `key=<expr>` unless iterating an unshadowed `collection` declaration",
                                *span,
                            )
                            .with_fix(format!("add `key={item}.id`")),
                        );
                    }
                }
                let mut inner = local_bound.clone();
                inner.insert(item.clone());
                if let Some(idx) = index {
                    inner.insert(idx.clone());
                }
                if let Some(k) = key {
                    check_expr_full(k, loads, sends, &inner, false, diags);
                }
                check_view_full(body, loads, sends, collections, comp_locals, &inner, diags);
                check_view_full(
                    empty,
                    loads,
                    sends,
                    collections,
                    comp_locals,
                    &local_bound,
                    diags,
                );
            }
            ViewNode::SlotOutlet {
                params,
                fallback,
                span,
                ..
            } => {
                if !params.is_empty() {
                    diags.push(SlateDiag::new(
                        "D003",
                        "parameterized `slot(...)` outlets are not yet supported in full-stack lowering (fail-closed `P13`)",
                        *span,
                    ));
                }
                check_view_full(
                    fallback,
                    loads,
                    sends,
                    collections,
                    comp_locals,
                    &local_bound,
                    diags,
                );
            }
            ViewNode::SlotFill {
                binders,
                inline_expr,
                body,
                span,
                ..
            } => {
                if !binders.is_empty() {
                    diags.push(SlateDiag::new(
                        "D003",
                        "parameterized slot fill binders are not yet supported in full-stack lowering (fail-closed `P13`)",
                        *span,
                    ));
                }
                let mut inner = local_bound.clone();
                for b in binders {
                    inner.insert(b.clone());
                }
                if let Some(ie) = inline_expr {
                    check_expr_full(ie, loads, sends, &inner, false, diags);
                }
                check_view_full(body, loads, sends, collections, comp_locals, &inner, diags);
            }
            ViewNode::Hole(_) => {}
        }
    }
}

pub(super) fn collect_pattern_binders(p: &MatchPattern, out: &mut BTreeSet<String>) {
    match p {
        MatchPattern::Ident(n, _) => {
            if n != "_" {
                out.insert(n.clone());
            }
        }
        MatchPattern::Outcome { binders, .. } => {
            for b in binders {
                if b != "_" {
                    out.insert(b.clone());
                }
            }
        }
        MatchPattern::Variant { args, .. } => {
            for a in args {
                collect_pattern_binders(a, out);
            }
        }
        _ => {}
    }
}

fn check_expr_full(
    expr: &Expr,
    loads: &BTreeMap<String, (bool, bool)>,
    sends: &BTreeMap<String, &SendDecl>,
    bound: &BTreeSet<String>,
    allow_handle: bool,
    diags: &mut Vec<SlateDiag>,
) {
    check_expr_light_dark(expr, diags);
    match expr {
        Expr::Ident(name, span) => {
            if !allow_handle && !bound.contains(name) {
                if let Some(&(_, has_else)) = loads.get(name) {
                    if !has_else {
                        diags.push(
                            SlateDiag::new(
                                "H028",
                                format!(
                                    "`{name}` is a `load` without an `else` fallback; read `{name}.current` (option) or declare `else <fallback>`"
                                ),
                                *span,
                            )
                            .with_fix(format!("{name}.current ?? <fallback>")),
                        );
                    }
                }
            }
        }
        Expr::Field {
            base,
            field,
            optional,
            span,
        } => {
            if !optional {
                if let Expr::Ident(bname, _) = base.as_ref() {
                    if !bound.contains(bname) {
                        if let Some(&(gated, has_else)) = loads.get(bname) {
                            match field.as_str() {
                                "ok" => diags.push(
                                    SlateDiag::new(
                                        "H028",
                                        format!("`{bname}.ok` is retired on `load`; use `{bname}.fresh`"),
                                        *span,
                                    )
                                    .with_fix(format!("{bname}.fresh")),
                                ),
                                "busy" => diags.push(
                                    SlateDiag::new(
                                        "H028",
                                        format!("`{bname}.busy` is retired on `load`; use `{bname}.loading`"),
                                        *span,
                                    )
                                    .with_fix(format!("{bname}.loading")),
                                ),
                                "value" => {
                                    let fix = if has_else {
                                        bname.clone()
                                    } else {
                                        format!("{bname}.current")
                                    };
                                    diags.push(
                                        SlateDiag::new(
                                            "H028",
                                            format!("`{bname}.value` is retired on `load`; use `{fix}`"),
                                            *span,
                                        )
                                        .with_fix(fix),
                                    );
                                }
                                "idle" if !gated => diags.push(SlateDiag::new(
                                    "H028",
                                    format!(
                                        "`{bname}.idle` is only valid on a gated `load ... when <cond>`"
                                    ),
                                    *span,
                                )),
                                "idle" | "pending" | "refreshing" | "fresh" | "failed"
                                | "stale" | "loading" | "faulted" | "current" | "err" => {
                                    return;
                                }
                                _ => {
                                    // Accessing a record field directly on a load (e.g. `feed.rows`)
                                    // is valid ONLY when the load declares `else F`.
                                    if !has_else {
                                        diags.push(
                                            SlateDiag::new(
                                                "H028",
                                                format!(
                                                    "`{bname}` has no `else` fallback; unwrap `{bname}.current` before reading `.{field}`"
                                                ),
                                                *span,
                                            )
                                            .with_fix(format!("{bname}.current?.{field}")),
                                        );
                                    }
                                    return;
                                }
                            }
                            return;
                        }
                        if sends.contains_key(bname) {
                            match field.as_str() {
                                "atCapacity" => diags.push(
                                    SlateDiag::new(
                                        "H028",
                                        format!(
                                            "`{bname}.atCapacity` is retired; use snake_case `{bname}.at_capacity`"
                                        ),
                                        *span,
                                    )
                                    .with_fix(format!("{bname}.at_capacity")),
                                ),
                                "busy" => diags.push(
                                    SlateDiag::new(
                                        "H028",
                                        format!("`{bname}.busy` is retired on `send`; use `{bname}.pending`"),
                                        *span,
                                    )
                                    .with_fix(format!("{bname}.pending")),
                                ),
                                "value" => diags.push(
                                    SlateDiag::new(
                                        "H028",
                                        format!("`{bname}.value` is retired on `send`; use `{bname}.current`"),
                                        *span,
                                    )
                                    .with_fix(format!("{bname}.current")),
                                ),
                                _ => {}
                            }
                            return;
                        }
                    }
                }
            }
            check_expr_full(base, loads, sends, bound, false, diags);
        }
        Expr::Call { callee, args, .. } => {
            // Allow keyed send predicates `s.pending(k)`, `s.ok(k)`, `s.at_capacity(k)`.
            let is_keyed_send = if let Expr::Field {
                base,
                field,
                optional: false,
                ..
            } = callee.as_ref()
            {
                matches!(base.as_ref(), Expr::Ident(bname, _) if !bound.contains(bname) && sends.contains_key(bname))
                    && matches!(field.as_str(), "pending" | "ok" | "at_capacity")
            } else {
                false
            };
            if !is_keyed_send {
                check_expr_full(callee, loads, sends, bound, false, diags);
            }
            for a in args {
                check_expr_full(a, loads, sends, bound, false, diags);
            }
        }
        Expr::Unary { expr, .. } => check_expr_full(expr, loads, sends, bound, false, diags),
        Expr::Binary { left, right, .. } | Expr::Coalesce { left, right, .. } => {
            check_expr_full(left, loads, sends, bound, false, diags);
            check_expr_full(right, loads, sends, bound, false, diags);
        }
        Expr::Ternary { cond, yes, no, .. } => {
            check_expr_full(cond, loads, sends, bound, false, diags);
            check_expr_full(yes, loads, sends, bound, false, diags);
            check_expr_full(no, loads, sends, bound, false, diags);
        }
        Expr::Index { base, index, .. } => {
            check_expr_full(base, loads, sends, bound, false, diags);
            check_expr_full(index, loads, sends, bound, false, diags);
        }
        Expr::NamedArg { value, .. } => check_expr_full(value, loads, sends, bound, false, diags),
        Expr::With { base, fields, .. } => {
            check_expr_full(base, loads, sends, bound, false, diags);
            for (_, v) in fields {
                check_expr_full(v, loads, sends, bound, false, diags);
            }
        }
        Expr::Match { subject, arms, .. } => {
            let is_handle = matches!(subject.as_ref(), Expr::Ident(n, _) if !bound.contains(n) && (loads.contains_key(n) || sends.contains_key(n)));
            check_expr_full(subject, loads, sends, bound, is_handle, diags);
            for (pat, e) in arms {
                let mut inner = bound.clone();
                collect_pattern_binders(pat, &mut inner);
                check_expr_full(e, loads, sends, &inner, false, diags);
            }
        }
        Expr::Lambda { params, body, .. } => {
            let mut inner = bound.clone();
            for p in params {
                inner.insert(p.clone());
            }
            check_expr_full(body, loads, sends, &inner, false, diags);
        }
        Expr::Record { fields, .. } => {
            for (_, v) in fields {
                check_expr_full(v, loads, sends, bound, false, diags);
            }
        }
        Expr::List { items, .. } | Expr::Interpolated(items, _) => {
            for x in items {
                check_expr_full(x, loads, sends, bound, false, diags);
            }
        }
        _ => {}
    }
}

fn check_expr_light_dark(expr: &Expr, diags: &mut Vec<SlateDiag>) {
    if let Expr::Call { callee, args, span } = expr {
        if matches!(callee.as_ref(), Expr::Ident(n, _) if n == "light-dark") {
            if args.len() != 2 {
                diags.push(SlateDiag::new(
                    "H027",
                    format!(
                        "`light-dark(...)` expects 2 color operands, given {}",
                        args.len()
                    ),
                    *span,
                ));
            } else {
                for arg in args {
                    validate_light_dark_operand(arg, diags);
                }
            }
        }
    }
}

pub(super) fn is_valid_hex_color(s: &str) -> bool {
    let Some(hex) = s.strip_prefix('#') else {
        return false;
    };
    matches!(hex.len(), 3 | 4 | 6 | 8) && hex.bytes().all(|b| b.is_ascii_hexdigit())
}

fn validate_light_dark_operand(arg: &Expr, diags: &mut Vec<SlateDiag>) {
    match arg {
        Expr::HexColor(h, span) => {
            if !is_valid_hex_color(h) {
                diags.push(SlateDiag::new(
                    "H027",
                    format!(
                        "`{h}` is not a valid hex color in `light-dark(...)`: expected #rgb, #rgba, #rrggbb, or #rrggbbaa"
                    ),
                    *span,
                ));
            }
        }
        Expr::Int(_, span) | Expr::Float(_, span) | Expr::Bool(_, span) | Expr::Null(span) => {
            diags.push(SlateDiag::new(
                "H027",
                "`light-dark(...)` expects two `Color` operands (hex literal like `#111` or color expression)",
                *span,
            ));
        }
        Expr::Str(s, span) => {
            if s.starts_with('#') && !is_valid_hex_color(s) {
                diags.push(SlateDiag::new(
                    "H027",
                    format!("`{s}` is not a valid hex color in `light-dark(...)`"),
                    *span,
                ));
            }
        }
        _ => {}
    }
}

/// Attach Slate v1 AST metadata (`is_slate`, `Persist.key`, `ResourceDecl.slate_settlement`,
/// `MutationDecl.slate_policy`, `Component.mount_hooks`) directly onto the parsed `File`.
pub(super) fn attach_slate_metadata(
    m: &SlateModule,
    file: &mut File,
    source_id: u32,
    emitted_key_exprs: &BTreeMap<(String, String), String>,
) {
    file.is_slate = true;
    for comp in &m.components {
        let Some(ast_comp) = file.components.iter_mut().find(|c| c.name == comp.name) else {
            continue;
        };
        // 1. `Persist.key`
        for st in &comp.states {
            if let Some(key) = &st.key {
                if let Some(p) = ast_comp.persist.iter_mut().find(|p| p.name == st.name) {
                    p.key = Some(key.clone());
                }
            }
        }
        // Index `on` handlers by `(target, kind)`
        let mut on_set = BTreeMap::<(String, String), &OnDecl>::new();
        let mut mount_idx = 0usize;
        for o in &comp.ons {
            if o.kind == "mount" {
                ast_comp.mount_hooks.push((
                    format!("__on_mount_{mount_idx}"),
                    Span::at(1, 1, 1, source_id),
                ));
                mount_idx += 1;
            } else if !o.target.is_empty() {
                on_set.insert((o.target.clone(), o.kind.clone()), o);
            }
        }
        // 2. `ResourceDecl.slate_settlement`
        for ld in &comp.loads {
            if let Some(ast_res) = ast_comp.resources.iter_mut().find(|r| r.name == ld.name) {
                // Keep Slate `load_settlements.keep` separate from legacy `resources.keep`.
                ast_res.keep = false;
                ast_res.slate_settlement = Some(SlateLoadSettlement {
                    keep: ld.keep,
                    on_ok: on_set
                        .contains_key(&(ld.name.clone(), "ok".into()))
                        .then(|| format!("__on_load_{}_ok", ld.name)),
                    on_err: on_set
                        .contains_key(&(ld.name.clone(), "err".into()))
                        .then(|| format!("__on_load_{}_err", ld.name)),
                    on_settled: on_set
                        .contains_key(&(ld.name.clone(), "settled".into()))
                        .then(|| format!("__on_load_{}_settled", ld.name)),
                });
            }
        }
        // 3. `MutationDecl.slate_policy` (always keeping `mutations.then == None`)
        for sd in &comp.sends {
            if let Some(ast_mut) = ast_comp.mutations.iter_mut().find(|x| x.name == sd.name) {
                ast_mut.then = None;
                let (policy, cap) = match sd.policy {
                    SendPolicyKind::Exclusive => (0u8, 0u8),
                    SendPolicyKind::Queue(n) => (1u8, n),
                    SendPolicyKind::Latest => (2u8, 0u8),
                    SendPolicyKind::Parallel(n) => (3u8, n),
                };
                let ok_decl = on_set.get(&(sd.name.clone(), "ok".into())).copied();
                let err_decl = on_set.get(&(sd.name.clone(), "err".into())).copied();
                let settled_decl = on_set.get(&(sd.name.clone(), "settled".into())).copied();
                let captures_sent = ok_decl.is_some_and(|d| d.params.len() >= 2)
                    || err_decl.is_some_and(|d| d.params.len() >= 2)
                    || settled_decl.is_some_and(|d| !d.params.is_empty());
                let key_expr = emitted_key_exprs
                    .get(&(comp.name.clone(), sd.name.clone()))
                    .and_then(|expr_src| parse_single_expr(expr_src, source_id));
                let key_params = sd
                    .params
                    .iter()
                    .map(|(pn, pt)| (pn.clone(), slate_type_to_syntax_type(pt, source_id)))
                    .collect();
                ast_mut.slate_policy = Some(SlateMutationPolicy {
                    policy,
                    cap,
                    key_expr,
                    key_params,
                    on_ok: ok_decl.map(|_| format!("__on_send_{}_ok", sd.name)),
                    on_err: err_decl.map(|_| format!("__on_send_{}_err", sd.name)),
                    on_settled: settled_decl.map(|_| format!("__on_send_{}_settled", sd.name)),
                    captures_sent,
                });
            }
        }
    }
}

fn parse_single_expr(expr_src: &str, source_id: u32) -> Option<contract_syntax::Expr> {
    let wrapped =
        format!("component K {{\n  derive k = {expr_src}\n  view {{\n    text(\"\")\n  }}\n}}\n");
    let f = contract_syntax::parse_source_partial_raw(&wrapped, source_id).ok()?;
    f.components
        .into_iter()
        .next()?
        .derives
        .into_iter()
        .next()
        .map(|b| b.expr)
}

fn slate_type_to_syntax_type(ty: &TypeExpr, source_id: u32) -> contract_syntax::TypeExpr {
    let sp = Span::at(1, 1, 1, source_id);
    match ty {
        TypeExpr::Name(n) => contract_syntax::TypeExpr::Named(
            if n == "Color" {
                "string".into()
            } else {
                n.clone()
            },
            sp,
        ),
        TypeExpr::Option(i) => {
            contract_syntax::TypeExpr::Option(Box::new(slate_type_to_syntax_type(i, source_id)), sp)
        }
        TypeExpr::List(i) => {
            contract_syntax::TypeExpr::List(Box::new(slate_type_to_syntax_type(i, source_id)), sp)
        }
        TypeExpr::BoundedList(i, n) => contract_syntax::TypeExpr::BoundedList(
            Box::new(slate_type_to_syntax_type(i, source_id)),
            std::num::NonZeroU32::new(*n).unwrap_or(std::num::NonZeroU32::MIN),
            sp,
        ),
        TypeExpr::Id(brand) => {
            contract_syntax::TypeExpr::Id(brand.clone(), contract_syntax::IdCarrier::String, sp)
        }
        TypeExpr::IdCarrier(brand, c) => contract_syntax::TypeExpr::Id(
            brand.clone(),
            match c.as_str() {
                "int" => contract_syntax::IdCarrier::Int,
                "number" => contract_syntax::IdCarrier::Number,
                _ => contract_syntax::IdCarrier::String,
            },
            sp,
        ),
        _ => contract_syntax::TypeExpr::Named("string".into(), sp),
    }
}
