//! Extended Contract Slate v1 semantic checks (`LLP 1229.001` D3–D5, `LLP 1229.002` D1.4/D3):
//! - Cold-open ancestor-param route validation (`H024`);
//! - Redundant `!s.pending` / `!s.busy` guard refusal on handlers starting `s` (`H023`);
//! - Zero-param `on s.sent:` enforcement (`H022`);
//! - Transitive optimistic-cell read refusal in handlers via derives (`H010`);
//! - Exhaustive / typo-free `match` pattern validation (`H021`);
//! - Sound `clamp(x, lo, hi)` (`lo_max <= hi_min`) and bounded list `T[N]` checks (`H025`);
//! - Table-driven capability closure without substring heuristics (`LLP 1229.001` D4.3).

use crate::cst::{
    BinOp, ComponentDecl, DefDecl, Expr, MatchPattern, OnDecl, RouteItem, RoutesDecl, SlateDiag,
    SlateModule, Stmt, SumVariant, TypeExpr, UnOp, ViewNode,
};
use crate::props_table::is_inherited_style_prop;
use contract_hir_api::{LocalAnchor, Span, Ty};
use std::collections::{BTreeMap, BTreeSet};

/// Topological ordering of multi-module `use` DAG, refusing cycles (`contract-import-cycle`).
pub(crate) fn topo_modules(
    modules: &BTreeMap<String, SlateModule>,
    entry_path: &str,
    diags: &mut Vec<SlateDiag>,
) -> Vec<String> {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Mark {
        Visiting,
        Done,
    }
    let mut marks = BTreeMap::<String, Mark>::new();
    let mut order = Vec::new();

    fn dfs(
        path: &str,
        modules: &BTreeMap<String, SlateModule>,
        marks: &mut BTreeMap<String, Mark>,
        order: &mut Vec<String>,
        diags: &mut Vec<SlateDiag>,
    ) {
        match marks.get(path) {
            Some(Mark::Done) => return,
            Some(Mark::Visiting) => {
                let span = modules
                    .get(path)
                    .and_then(|m| m.uses.first().map(|u| u.span))
                    .unwrap_or_default();
                diags.push(SlateDiag::new(
                    "contract-import-cycle",
                    format!("cyclic module `use` import involving `{path}`"),
                    span,
                ));
                return;
            }
            None => {}
        }
        marks.insert(path.to_string(), Mark::Visiting);
        if let Some(m) = modules.get(path) {
            for u in &m.uses {
                let resolved = resolve_module_use_path(path, &u.path);
                let norm = u.path.trim_start_matches("./");
                let target = if modules.contains_key(&resolved) {
                    Some(resolved.as_str())
                } else if modules.contains_key(&u.path) {
                    Some(u.path.as_str())
                } else if modules.contains_key(norm) {
                    Some(norm)
                } else {
                    None
                };
                if let Some(t) = target {
                    dfs(t, modules, marks, order, diags);
                } else if !u.path.starts_with("@exact/") && !u.path.ends_with(".ts") {
                    diags.push(SlateDiag::new(
                        "H003",
                        format!("imported module `{}` not found", u.path),
                        u.span,
                    ));
                }
            }
        }
        marks.insert(path.to_string(), Mark::Done);
        order.push(path.to_string());
    }

    dfs(entry_path, modules, &mut marks, &mut order, diags);
    order
}

fn resolve_module_use_path(importer: &str, spec: &str) -> String {
    if !spec.starts_with("./") && !spec.starts_with("../") {
        return spec.to_string();
    }
    let mut parts: Vec<&str> = match importer.rsplit_once('/') {
        Some((dir, _)) if !dir.is_empty() => dir.split('/').filter(|s| !s.is_empty()).collect(),
        _ => Vec::new(),
    };
    let leading_slash = importer.starts_with('/');
    for seg in spec.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if !parts.is_empty() && *parts.last().unwrap() != ".." {
                    parts.pop();
                } else if !leading_slash {
                    parts.push("..");
                }
            }
            other => parts.push(other),
        }
    }
    if leading_slash {
        format!("/{}", parts.join("/"))
    } else {
        parts.join("/")
    }
}

/// Topological ordering of components within a module (callees before callers).
pub(crate) fn topo_components(comps: &[ComponentDecl], diags: &mut Vec<SlateDiag>) -> Vec<usize> {
    let by_name: BTreeMap<&str, usize> = comps
        .iter()
        .enumerate()
        .map(|(i, c)| (c.name.as_str(), i))
        .collect();
    let mut state = vec![0u8; comps.len()];
    let mut order = Vec::with_capacity(comps.len());

    fn collect_uses(nodes: &[ViewNode], out: &mut BTreeSet<String>) {
        for n in nodes {
            match n {
                ViewNode::ComponentUse { name, children, .. } => {
                    out.insert(name.clone());
                    collect_uses(children, out);
                }
                ViewNode::Element { children, .. }
                | ViewNode::SlotOutlet {
                    fallback: children, ..
                }
                | ViewNode::SlotFill { body: children, .. }
                | ViewNode::Chrome { body: children, .. }
                | ViewNode::WithStyle { body: children, .. } => collect_uses(children, out),
                ViewNode::If {
                    then_children,
                    elif_branches,
                    else_children,
                    ..
                } => {
                    collect_uses(then_children, out);
                    for (_, b) in elif_branches {
                        collect_uses(b, out);
                    }
                    collect_uses(else_children, out);
                }
                ViewNode::IfLet {
                    then_children,
                    else_children,
                    ..
                } => {
                    collect_uses(then_children, out);
                    collect_uses(else_children, out);
                }
                ViewNode::Match { arms, .. } => {
                    for (_, b) in arms {
                        collect_uses(b, out);
                    }
                }
                ViewNode::For { body, empty, .. } => {
                    collect_uses(body, out);
                    collect_uses(empty, out);
                }
                ViewNode::Let { .. } | ViewNode::Hole(_) => {}
            }
        }
    }

    fn dfs(
        i: usize,
        comps: &[ComponentDecl],
        by_name: &BTreeMap<&str, usize>,
        state: &mut [u8],
        order: &mut Vec<usize>,
        diags: &mut Vec<SlateDiag>,
    ) {
        if state[i] == 2 {
            return;
        }
        if state[i] == 1 {
            diags.push(SlateDiag::new(
                "H004",
                format!(
                    "cyclic component instantiation involving `{}`",
                    comps[i].name
                ),
                comps[i].span,
            ));
            return;
        }
        state[i] = 1;
        let mut uses = BTreeSet::new();
        collect_uses(&comps[i].view, &mut uses);
        for f in &comps[i].fragments {
            collect_uses(&f.view, &mut uses);
        }
        let frag_names: BTreeSet<&str> =
            comps[i].fragments.iter().map(|f| f.name.as_str()).collect();
        for name in uses {
            if frag_names.contains(name.as_str()) {
                continue;
            }
            if let Some(&child) = by_name.get(name.as_str()) {
                dfs(child, comps, by_name, state, order, diags);
            }
        }
        state[i] = 2;
        order.push(i);
    }

    for i in 0..comps.len() {
        dfs(i, comps, &by_name, &mut state, &mut order, diags);
    }
    order
}

/// Collect every free identifier referenced by `expr`.
pub fn collect_expr_idents(expr: &Expr, out: &mut BTreeSet<String>) {
    match expr {
        Expr::Ident(n, _) => {
            out.insert(n.clone());
        }
        Expr::Interpolated(parts, _) => {
            for p in parts {
                collect_expr_idents(p, out);
            }
        }
        Expr::Unary { expr, .. } | Expr::NamedArg { value: expr, .. } => {
            collect_expr_idents(expr, out);
        }
        Expr::Binary { left, right, .. } | Expr::Coalesce { left, right, .. } => {
            collect_expr_idents(left, out);
            collect_expr_idents(right, out);
        }
        Expr::Ternary { cond, yes, no, .. } => {
            collect_expr_idents(cond, out);
            collect_expr_idents(yes, out);
            collect_expr_idents(no, out);
        }
        Expr::Field { base, .. } => collect_expr_idents(base, out),
        Expr::Index { base, index, .. } => {
            collect_expr_idents(base, out);
            collect_expr_idents(index, out);
        }
        Expr::Call { callee, args, .. } => {
            collect_expr_idents(callee, out);
            for a in args {
                collect_expr_idents(a, out);
            }
        }
        Expr::With { base, fields, .. } => {
            collect_expr_idents(base, out);
            for (_, v) in fields {
                collect_expr_idents(v, out);
            }
        }
        Expr::Match { subject, arms, .. } => {
            collect_expr_idents(subject, out);
            for (_, e) in arms {
                collect_expr_idents(e, out);
            }
        }
        Expr::Lambda { body, .. } => collect_expr_idents(body, out),
        Expr::Record { fields, .. } => {
            for (_, v) in fields {
                collect_expr_idents(v, out);
            }
        }
        Expr::List { items, .. } => {
            for it in items {
                collect_expr_idents(it, out);
            }
        }
        Expr::Int(..)
        | Expr::Float(..)
        | Expr::UnitLit(..)
        | Expr::Bool(..)
        | Expr::Str(..)
        | Expr::HexColor(..)
        | Expr::Anchor(..)
        | Expr::Null(..)
        | Expr::Hole(..) => {}
    }
}

/// Build a stable `LocalAnchor` for an unnamed or `#id`-anchored component use.
pub fn compute_use_anchor(
    parent_anchor: &str,
    target_def_id: u32,
    explicit_id: Option<&str>,
) -> LocalAnchor {
    match explicit_id {
        Some(id) => LocalAnchor::ExplicitId(id.to_string()),
        None => LocalAnchor::CallSite {
            parent_anchor: parent_anchor.to_string(),
            target_def: target_def_id,
        },
    }
}

/// Extract all `:param` segments from a route path pattern (`"/org/:orgId/item/:id"` -> `{"orgId", "id"}`).
pub fn extract_route_params(pattern: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for seg in pattern.split('/') {
        if let Some(param) = seg.strip_prefix(':') {
            if !param.is_empty() {
                out.insert(param.to_string());
            }
        }
    }
    out
}

/// Validate cold-open ancestor-param composition across all `routes` blocks (`LLP 1229.001` D5.2):
/// - Root routes carry zero `:params`.
/// - Every nested child route MUST contain all ancestor `:params` in its pattern.
pub fn check_routes(routes: &[RoutesDecl], diags: &mut Vec<SlateDiag>) {
    fn walk(
        items: &[RouteItem],
        ancestor_params: &BTreeSet<String>,
        is_root_level: bool,
        diags: &mut Vec<SlateDiag>,
    ) {
        for item in items {
            if let RouteItem::Route {
                name,
                pattern,
                children,
                span,
                ..
            } = item
            {
                let own = extract_route_params(pattern);
                if is_root_level && pattern == "/" && !own.is_empty() {
                    diags.push(SlateDiag::new(
                        "H024",
                        format!("root route `{name}` must carry zero `:params`"),
                        *span,
                    ));
                }
                for req in ancestor_params {
                    if !own.contains(req) {
                        diags.push(
                            SlateDiag::new(
                                "H024",
                                format!(
                                    "nested route `{name}` (`\"{pattern}\"`) omits ancestor route parameter `:{req}`; cold-opening this URL would drop parent shell parameters"
                                ),
                                *span,
                            )
                            .with_fix(format!(
                                "include `:{req}` in `{name}`'s absolute path pattern"
                            )),
                        );
                    }
                }
                let mut next_ancestors = ancestor_params.clone();
                next_ancestors.extend(own);
                walk(children, &next_ancestors, false, diags);
            }
        }
    }
    let empty = BTreeSet::new();
    for r in routes {
        walk(&r.items, &empty, true, diags);
    }
}

/// Collect all send slot names launched via `start s(...)` inside `stmts`.
pub fn collect_started_sends(stmts: &[Stmt], out: &mut BTreeSet<String>) {
    for s in stmts {
        match s {
            Stmt::Send { slot, .. } => {
                out.insert(slot.clone());
            }
            Stmt::If {
                then_body,
                elif_branches,
                else_body,
                ..
            } => {
                collect_started_sends(then_body, out);
                for (_, b) in elif_branches {
                    collect_started_sends(b, out);
                }
                collect_started_sends(else_body, out);
            }
            Stmt::IfLet {
                then_body,
                else_body,
                ..
            } => {
                collect_started_sends(then_body, out);
                collect_started_sends(else_body, out);
            }
            Stmt::Match { arms, .. } => {
                for (_, b) in arms {
                    collect_started_sends(b, out);
                }
            }
            _ => {}
        }
    }
}

/// Refuse hand-written `!s.pending` or `!s.busy` inside `when` guard of a handler that starts `s`
/// (`LLP 1229.002` D1.4, `A8`).
pub fn check_redundant_send_pending_guard(def: &DefDecl, diags: &mut Vec<SlateDiag>) {
    let Some(guard) = &def.when_guard else {
        return;
    };
    let mut started = BTreeSet::new();
    collect_started_sends(&def.body, &mut started);
    if started.is_empty() {
        return;
    }
    fn is_redundant_pending(
        expr: &Expr,
        started: &BTreeSet<String>,
    ) -> Option<(String, String, Span)> {
        if let Expr::Unary {
            op: UnOp::Not,
            expr: inner,
            span,
        } = expr
        {
            if let Expr::Field { base, field, .. } = inner.as_ref() {
                if matches!(field.as_str(), "pending" | "busy") {
                    if let Expr::Ident(sname, _) = base.as_ref() {
                        if started.contains(sname) {
                            return Some((sname.clone(), field.clone(), *span));
                        }
                    }
                }
            }
        }
        None
    }
    fn emit_h023(
        diags: &mut Vec<SlateDiag>,
        sname: &str,
        field: &str,
        def_name: &str,
        span: Span,
        edit: Option<(u32, u32, &str)>,
    ) {
        let mut diag = SlateDiag::new(
            "H023",
            format!(
                "redundant `!{sname}.{field}` in `when` guard of `def {def_name}` which starts `{sname}`; Slate automatically withdraws controls at send capacity (`!{sname}.at_capacity`)"
            ),
            span,
        )
        .with_fix(format!("remove `!{sname}.{field}` from the `when` guard"));
        if let Some((start, end, rep)) = edit {
            diag = diag.with_possible_fix(
                format!("Remove redundant `!{sname}.{field}` from `when` guard"),
                start,
                end,
                rep,
            );
        }
        diags.push(diag);
    }
    fn scan(expr: &Expr, started: &BTreeSet<String>, def_name: &str, diags: &mut Vec<SlateDiag>) {
        match expr {
            Expr::Binary {
                op: BinOp::And,
                left,
                right,
                ..
            } => {
                if let Some((s, f, sp)) = is_redundant_pending(left, started) {
                    emit_h023(
                        diags,
                        &s,
                        &f,
                        def_name,
                        sp,
                        Some((sp.start, right.span().start, "")),
                    );
                } else {
                    scan(left, started, def_name, diags);
                }
                if let Some((s, f, sp)) = is_redundant_pending(right, started) {
                    emit_h023(
                        diags,
                        &s,
                        &f,
                        def_name,
                        sp,
                        Some((left.span().end, sp.end, "")),
                    );
                } else {
                    scan(right, started, def_name, diags);
                }
            }
            Expr::Unary {
                op: UnOp::Not,
                expr: inner,
                span,
            } => {
                if let Some((s, f, sp)) = is_redundant_pending(expr, started) {
                    emit_h023(
                        diags,
                        &s,
                        &f,
                        def_name,
                        sp,
                        Some((sp.start, sp.end, "true")),
                    );
                } else {
                    let _ = span;
                    scan(inner, started, def_name, diags);
                }
            }
            Expr::Binary { left, right, .. } | Expr::Coalesce { left, right, .. } => {
                scan(left, started, def_name, diags);
                scan(right, started, def_name, diags);
            }
            Expr::Ternary { cond, yes, no, .. } => {
                scan(cond, started, def_name, diags);
                scan(yes, started, def_name, diags);
                scan(no, started, def_name, diags);
            }
            _ => {}
        }
    }
    scan(guard, &started, &def.name, diags);
}

/// Refuse `on s.sent(param):` taking parameters (`LLP 1229.002` D2.2, `LLP 1229.001` S2).
pub fn check_on_signature(on: &OnDecl, diags: &mut Vec<SlateDiag>) {
    if on.kind == "sent" && !on.params.is_empty() {
        diags.push(
            SlateDiag::new(
                "H022",
                format!(
                    "`on {}.sent:` takes zero parameters (found {})",
                    on.target,
                    on.params.len()
                ),
                on.span,
            )
            .with_fix(format!("write `on {}.sent:` without parameters", on.target)),
        );
    }
    if on.kind == "mount" && !on.params.is_empty() {
        diags.push(
            SlateDiag::new("H022", "`on mount:` takes zero parameters", on.span)
                .with_fix("write `on mount:` without parameters"),
        );
    }
}

/// Compute the transitive closure of component derives that read any optimistic slot,
/// and refuse any `def` / `on` handler body reading an optimistic slot directly OR
/// transitively through a derive (`LLP 1229.002` D3.2, `LLP 1229.001` S2).
pub fn check_handler_optimistic_reads(
    comp: &ComponentDecl,
    optimistic_slots: &BTreeSet<String>,
    diags: &mut Vec<SlateDiag>,
) {
    if optimistic_slots.is_empty() {
        return;
    }
    // Fixed-point propagation of derives that transitively read any optimistic slot.
    let mut optimistic_derives = BTreeSet::<String>::new();
    let mut changed = true;
    while changed {
        changed = false;
        for drv in &comp.derives {
            if optimistic_derives.contains(&drv.name) {
                continue;
            }
            let mut refs = BTreeSet::new();
            collect_expr_idents(&drv.expr, &mut refs);
            if refs
                .iter()
                .any(|r| optimistic_slots.contains(r) || optimistic_derives.contains(r))
            {
                optimistic_derives.insert(drv.name.clone());
                changed = true;
            }
        }
    }

    fn scan_stmts(
        stmts: &[Stmt],
        owner: &str,
        opt_slots: &BTreeSet<String>,
        opt_derives: &BTreeSet<String>,
        diags: &mut Vec<SlateDiag>,
    ) {
        for s in stmts {
            let mut exprs: Vec<(&Expr, Span)> = Vec::new();
            match s {
                Stmt::Let { expr, span, .. }
                | Stmt::Assign { expr, span, .. }
                | Stmt::Expr { expr, span } => exprs.push((expr, *span)),
                Stmt::Return {
                    expr: Some(e),
                    span,
                } => exprs.push((e, *span)),
                Stmt::Send { args, span, .. }
                | Stmt::Emit { args, span, .. }
                | Stmt::Go { args, span, .. } => {
                    for a in args {
                        exprs.push((a, *span));
                    }
                }
                Stmt::If {
                    cond,
                    then_body,
                    elif_branches,
                    else_body,
                    span,
                } => {
                    exprs.push((cond, *span));
                    scan_stmts(then_body, owner, opt_slots, opt_derives, diags);
                    for (c, b) in elif_branches {
                        let mut refs = BTreeSet::new();
                        collect_expr_idents(c, &mut refs);
                        report_opt_refs(&refs, owner, c.span(), opt_slots, opt_derives, diags);
                        scan_stmts(b, owner, opt_slots, opt_derives, diags);
                    }
                    scan_stmts(else_body, owner, opt_slots, opt_derives, diags);
                }
                Stmt::IfLet {
                    expr,
                    then_body,
                    else_body,
                    span,
                    ..
                } => {
                    exprs.push((expr, *span));
                    scan_stmts(then_body, owner, opt_slots, opt_derives, diags);
                    scan_stmts(else_body, owner, opt_slots, opt_derives, diags);
                }
                Stmt::Match {
                    subject,
                    arms,
                    span,
                } => {
                    exprs.push((subject, *span));
                    for (_, b) in arms {
                        scan_stmts(b, owner, opt_slots, opt_derives, diags);
                    }
                }
                _ => {}
            }
            for (e, span) in exprs {
                let mut refs = BTreeSet::new();
                collect_expr_idents(e, &mut refs);
                report_opt_refs(&refs, owner, span, opt_slots, opt_derives, diags);
            }
        }
    }

    fn report_opt_refs(
        refs: &BTreeSet<String>,
        owner: &str,
        span: Span,
        opt_slots: &BTreeSet<String>,
        opt_derives: &BTreeSet<String>,
        diags: &mut Vec<SlateDiag>,
    ) {
        for r in refs {
            if opt_slots.contains(r) {
                diags.push(SlateDiag::new(
                    "H010",
                    format!(
                        "handler `{owner}` cannot read optimistically written state `{r}` directly (`LLP 1229.002` D3.2)"
                    ),
                    span,
                ));
            } else if opt_derives.contains(r) {
                diags.push(SlateDiag::new(
                    "H010",
                    format!(
                        "handler `{owner}` cannot read derive `{r}` which transitively reads an optimistically written cell (`LLP 1229.002` D3.2)"
                    ),
                    span,
                ));
            }
        }
    }

    for d in &comp.defs {
        scan_stmts(
            &d.body,
            &d.name,
            optimistic_slots,
            &optimistic_derives,
            diags,
        );
    }
    for o in &comp.ons {
        let on_name = if o.target.is_empty() {
            o.kind.clone()
        } else {
            format!("{}.{}", o.target, o.kind)
        };
        scan_stmts(
            &o.body,
            &on_name,
            optimistic_slots,
            &optimistic_derives,
            diags,
        );
    }
}

/// Validate `match` pattern arms strictly against declared enum/sum/load variants
/// so misspelled identifiers like `pendng:` fail loudly instead of acting as wildcards
/// (`LLP 1229.001` D4.1, S2).
pub fn check_match_patterns(
    scrutinee_ty: &Ty,
    patterns: &[&MatchPattern],
    declared_sums: &BTreeMap<String, Vec<SumVariant>>,
    diags: &mut Vec<SlateDiag>,
) {
    let valid_load_tags = ["ok", "err", "pending", "refreshing", "stale", "idle"];
    let valid_send_tags = ["ok", "err", "pending", "idle"];
    let allowed_outcome_tags: &[&str] = match scrutinee_ty {
        Ty::Send(_, _) => &valid_send_tags,
        _ => &valid_load_tags,
    };
    let valid_variants: Option<BTreeSet<String>> = match scrutinee_ty {
        Ty::Load(_) => Some(valid_load_tags.iter().map(|s| (*s).to_string()).collect()),
        Ty::Send(_, _) => Some(valid_send_tags.iter().map(|s| (*s).to_string()).collect()),
        Ty::Named(n) if n == "Load" => {
            Some(valid_load_tags.iter().map(|s| (*s).to_string()).collect())
        }
        Ty::Named(n) if n == "Send" => {
            Some(valid_send_tags.iter().map(|s| (*s).to_string()).collect())
        }
        Ty::Named(n) => declared_sums.get(n).map(|vs| {
            vs.iter()
                .map(|v| match v {
                    SumVariant::StringLit(s) => s.clone(),
                    SumVariant::Tag { name, .. } => name.clone(),
                })
                .collect()
        }),
        _ => None,
    };

    for pat in patterns {
        match pat {
            MatchPattern::Ident(name, span) => {
                // Lowercase bare identifier in a `match` arm is a typo for an outcome/variant
                // (wildcards MUST use `_`!).
                diags.push(
                    SlateDiag::new(
                        "H021",
                        format!(
                            "unknown match arm pattern `{name}` (wildcards must use `_`, and load/enum arms must match a declared variant)"
                        ),
                        *span,
                    )
                    .with_fix("fix the variant/outcome spelling or use `_:` for a wildcard arm"),
                );
            }
            MatchPattern::Variant { name, span, .. } => {
                if let Some(valid) = &valid_variants {
                    if !valid.contains(name) {
                        diags.push(SlateDiag::new(
                            "H021",
                            format!(
                                "unknown variant `{name}` for scrutinee type `{scrutinee_ty:?}`"
                            ),
                            *span,
                        ));
                    }
                }
            }
            MatchPattern::Outcome { tag, span, .. } => {
                if !allowed_outcome_tags.contains(&tag.as_str()) {
                    diags.push(SlateDiag::new(
                        "H021",
                        format!(
                            "outcome arm `{tag}` is not valid for `{scrutinee_ty:?}` (`LLP 1229.005` D1.2)"
                        ),
                        *span,
                    ));
                }
            }
            _ => {}
        }
    }
}

/// Validate `with style(...)` restricts properties to the closed CSS-inherited set
/// (`LLP 1229.001` D2.3).
pub fn check_with_style_props(node: &ViewNode, diags: &mut Vec<SlateDiag>) {
    if let ViewNode::WithStyle { attrs, .. } = node {
        for a in attrs {
            if !is_inherited_style_prop(&a.name) {
                diags.push(
                    SlateDiag::new(
                        "H026",
                        format!(
                            "`with style(...)` only admits CSS-inherited properties (`color`, `font-family`, `font-size`, `font-weight`, `line-height`, `text-align`), not `{}`",
                            a.name
                        ),
                        a.span,
                    )
                    .with_fix("move non-inherited layout styles onto the element itself"),
                );
            }
        }
    }
}

/// Sound `clamp(x, lo, hi)` interval transfer rule (`LLP 1229.001` D4.2):
/// certifies `[lo_min, hi_max]` IF AND ONLY IF `lo_max <= hi_min`; otherwise returns `None` (`Unproved`).
pub fn sound_clamp_interval(lo: Option<(i64, i64)>, hi: Option<(i64, i64)>) -> Option<(i64, i64)> {
    let ((lo_min, lo_max), (hi_min, hi_max)) = (lo?, hi?);
    if lo_max <= hi_min {
        Some((lo_min, hi_max))
    } else {
        None
    }
}

/// Check bounded list literal length against `TypeExpr::BoundedList(_, max)` (`H025`).
pub fn check_bounded_list_init(
    declared: Option<&TypeExpr>,
    expr: &Expr,
    span: Span,
    diags: &mut Vec<SlateDiag>,
) {
    if let Some(TypeExpr::BoundedList(_, max)) = declared {
        if let Expr::List { items, .. } = expr {
            if items.len() > *max as usize {
                diags.push(SlateDiag::new(
                    "H025",
                    format!(
                        "list literal has {} elements, exceeding declared bound `[{max}]`",
                        items.len()
                    ),
                    span,
                ));
            }
        }
    }
}

/// Refuse quoted `"light-dark(...)"` string literals on pure color properties (`LLP 1229.005` D4.4).
pub fn check_no_quoted_light_dark(expr: &Expr, prop_name: &str, diags: &mut Vec<SlateDiag>) {
    match expr {
        Expr::Str(s, span) => {
            let trimmed = s.trim();
            if trimmed.starts_with("light-dark(") && trimmed.ends_with(')') {
                diags.push(
                    SlateDiag::new(
                        "H027",
                        format!(
                            "quoted `\"{trimmed}\"` on pure color property `{prop_name}` is refused; use typed `{trimmed}` without quotes (`LLP 1229.005` D4.4)"
                        ),
                        *span,
                    )
                    .with_fix(format!("replace `\"{trimmed}\"` with `{trimmed}`")),
                );
            }
        }
        Expr::Ternary { yes, no, .. } => {
            check_no_quoted_light_dark(yes, prop_name, diags);
            check_no_quoted_light_dark(no, prop_name, diags);
        }
        Expr::Coalesce { left, right, .. } => {
            check_no_quoted_light_dark(left, prop_name, diags);
            check_no_quoted_light_dark(right, prop_name, diags);
        }
        Expr::Match { arms, .. } => {
            for (_, body) in arms {
                check_no_quoted_light_dark(body, prop_name, diags);
            }
        }
        _ => {}
    }
}

/// Refuse mixed string-literal + tagged-variant sum declarations (`LLP 1229.005` D3.3).
pub fn check_sum_variants_homogeneous(
    name: &str,
    variants: &[SumVariant],
    span: Span,
    diags: &mut Vec<SlateDiag>,
) {
    let has_str = variants
        .iter()
        .any(|v| matches!(v, SumVariant::StringLit(_)));
    let has_tag = variants.iter().any(|v| matches!(v, SumVariant::Tag { .. }));
    if has_str && has_tag {
        diags.push(SlateDiag::new(
            "H029",
            format!(
                "sum type `{name}` cannot mix string-literal and tagged-variant cases (`LLP 1229.005` D3.3)"
            ),
            span,
        ));
    }
}

/// Table-driven capability closure over resolved `SlateModule` declarations (`LLP 1229.001` D4.3):
/// derives required capabilities strictly from declared HTTP origins, secret headers, collections,
/// `persist`, component `task` timers, and resolved `P15` package imports — never substring
/// matching on paths or component names.
pub fn derive_module_capabilities(m: &SlateModule) -> BTreeSet<String> {
    let mut caps = BTreeSet::new();
    for s in &m.sources {
        if let Some(origin) = extract_http_origin(&s.url) {
            caps.insert(format!("http(\"{origin}\")"));
        }
        collect_header_secrets(&s.headers, &mut caps);
    }
    for api in &m.apis {
        if let Some(origin) = extract_http_origin(&api.url) {
            caps.insert(format!("http(\"{origin}\")"));
        }
        collect_header_secrets(&api.headers, &mut caps);
        for s in &api.sources {
            if let Some(origin) = extract_http_origin(&s.url) {
                caps.insert(format!("http(\"{origin}\")"));
            }
            collect_header_secrets(&s.headers, &mut caps);
        }
    }
    for c in &m.collections {
        if c.origin {
            caps.insert("storage.collection".into());
        }
        if c.partition_account {
            caps.insert("account".into());
        }
    }
    for comp in &m.components {
        if comp.states.iter().any(|s| s.persist) {
            caps.insert("storage.persist".into());
        }
        if comp.tasks.iter().any(|t| {
            t.stmts
                .iter()
                .any(|(kind, _, _)| matches!(kind.as_str(), "after" | "every"))
        }) {
            caps.insert("timer".into());
        }
    }
    for u in &m.uses {
        // Only `@exact/<pkg>` package imports from the locked `LLP 1209.003` D1 roster grant
        // package capabilities — local `./shared.ts` or `./parts.contract` never trigger false grants!
        if let Some(pkg) = u.path.strip_prefix("@exact/") {
            caps.insert(format!("package:{pkg}"));
        }
    }
    caps
}

fn collect_header_secrets(headers: &[(String, String)], caps: &mut BTreeSet<String>) {
    for (_, val) in headers {
        let mut rest = val.as_str();
        while let Some(idx) = rest.find("{secret:") {
            let after = &rest[idx + "{secret:".len()..];
            if let Some(end) = after.find('}') {
                let name = after[..end].trim();
                if !name.is_empty() {
                    caps.insert(format!("secret:{name}"));
                }
                rest = &after[end + 1..];
            } else {
                break;
            }
        }
    }
}

fn extract_http_origin(url: &str) -> Option<String> {
    let (scheme, rest) = if let Some(r) = url.strip_prefix("https://") {
        ("https://", r)
    } else if let Some(r) = url.strip_prefix("http://") {
        ("http://", r)
    } else {
        return None;
    };
    let host_port = rest.split('/').next()?;
    if host_port.is_empty() {
        return None;
    }
    let lowered = host_port.to_ascii_lowercase();
    let normalized = match (
        scheme,
        lowered.strip_suffix(":443"),
        lowered.strip_suffix(":80"),
    ) {
        ("https://", Some(host), _) => host,
        ("http://", _, Some(host)) => host,
        _ => lowered.as_str(),
    };
    Some(format!("{scheme}{normalized}"))
}
