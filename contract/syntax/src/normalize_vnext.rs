//! Post-merge normalization for Contract vNext constructs (`LLP 1218.000`, `LLP 1223.001`).
//!
//! Runs once on the merged program (after multi-file `sources.rs` + `scope::rescope`,
//! or at the end of single-file `parse()`):
//! - Reorders explicit `app Root uses [...]` to `file.components[0]`.
//! - Resolves inferred `resource`/`mutation` shapes (`TypeExpr::Infer`) from `source_shapes`.
//! - Resolves shorthand string-vocabulary `enum Sort = *"a" | "b"` across all files.
//! - Resolves `style Child = Base with` inheritance (including `reduced_motion`) across `file.styles`.
//! - Synthesizes root `resource @exact_rm = exactViewport() as shape @ExactRM` if and only if
//!   at least one applied style carries `@media (prefers-reduced-motion: reduce)` (`0 B` when unused).
//! - Expands local `fragment`s, `style=[...]`, `list` `@section`s (`@grid`/`@empty`/`@sticky`/`@rows`),
//!   validates `with style(...)` inherited properties (leaving `Node::WithStyle` for post-inlining lowering),
//!   drops `Node::Empty`, and performs lexically hygienic `Outcome` rewriting + gated `when` hoisting.
//!
//! `chrome`, `a11y-merge=true`, `Node::Let`, `Node::WithStyle`, and `Node::MatchArms` stay
//! first-class through `inline::expand` and lower cleanly in `contract/lower`.

use crate::ast::vnext::{FragmentDecl, MatchPattern, VNextSyntax, STYLE_LIST_ATTR};
use crate::ast::{
    Attr, BinOp, Component, Expr, Field, File, Node, ResourceDecl, ShapeDecl, Stmt, StyleDecl,
    TypeExpr,
};
use crate::parser::SyntaxError;
use std::collections::{BTreeMap, BTreeSet};

mod outcome;
mod view;
use outcome::rewrite_component_outcomes;
use view::normalize_view_nodes;

/// Synthesized root resource name for `@media (prefers-reduced-motion: reduce)` (`LLP 1223.001` D2).
pub const EXACT_RM_RESOURCE: &str = "@exact_rm";
/// Synthesized 1-field shape for `@exact_rm` (`LLP 1223.001` D2).
pub const EXACT_RM_SHAPE: &str = "@ExactRM";

/// Normalize all Contract vNext constructs on the merged program in place (`LLP 1223.001` D1).
/// Returns immediately with zero allocations when no vNext constructs appear.
pub fn normalize_merged(file: &mut File) -> Result<(), SyntaxError> {
    let has_vnext = file.names.vnext.is_some()
        || file.styles.iter().any(style_needs_normalization)
        || file.components.iter().any(component_needs_normalization);
    if !has_vnext {
        crate::inline::routes::normalize_stack_splits(file);
        return Ok(());
    }

    // 1. Explicit `app RootComponent uses [...]` reorders the root to index 0.
    if let Some(app) = file.names.vnext().and_then(|v| v.app.clone()) {
        if let Some(idx) = file.components.iter().position(|c| c.name == app.root) {
            if idx != 0 {
                let root = file.components.remove(idx);
                file.components.insert(0, root);
            }
        } else {
            return Err(SyntaxError {
                id: "syntax-app-unknown-root",
                message: format!(
                    "`app {}` names no component declared in this file",
                    app.root
                ),
                span: app.span,
            });
        }
    }

    // 2. Record declared `source` shapes so `resource`/`mutation` can resolve `TypeExpr::Infer`.
    if !file.sources.is_empty() {
        let shapes: Vec<(String, TypeExpr)> = file
            .sources
            .iter()
            .map(|s| (s.name.clone(), s.shape.clone()))
            .collect();
        let vn = file.names.vnext_mut();
        for (name, ty) in shapes {
            vn.source_shapes.entry(name).or_insert(ty);
        }
    }

    // 3. Resolve shorthand `enum Sort = *"a" | "b"` aliases across all TypeExprs.
    let vocabs = file
        .names
        .vnext()
        .map(|v| v.enum_vocabs.clone())
        .unwrap_or_default();
    if !vocabs.is_empty() {
        resolve_enum_vocabs(file, &vocabs);
    }

    // 4. Resolve `style Child = Base with ...` inheritance across unified `file.styles`
    //    (including inherited `reduced_motion` rows and nested host-state refusal).
    resolve_style_inheritance(file)?;

    // 5. Synthesize root `@exact_rm = exactViewport()` if and only if an applied style
    //    declares `@media (prefers-reduced-motion: reduce)` (`0 B` when unused, `P9`).
    if let Some(rm_res) = ensure_reduced_motion_resource(file) {
        fold_reduced_motion_styles(file, &rm_res);
    }

    // Snapshot style & vNext metadata for component normalization.
    let vnext_snapshot = file.names.vnext().cloned().unwrap_or_default();
    let route_comps: BTreeSet<String> = file
        .routes
        .as_ref()
        .map(|r| {
            r.rows
                .iter()
                .filter_map(|row| row.component.clone())
                .collect()
        })
        .unwrap_or_default();
    let styles_map: BTreeMap<String, StyleDecl> = file
        .styles
        .iter()
        .map(|s| (s.name.clone(), s.clone()))
        .collect();

    // 6. Normalize each component: `TypeExpr::Infer`, local `fragment` expansion,
    //    view normalization (`style=[...]`, `list` `@section`s, `with style` validation, `Empty`),
    //    pre-inlining `chrome` title/bar binding on single-root route components,
    //    gated resource `when` hoisting, and lexically hygienic `Outcome` lowering.
    for comp in &mut file.components {
        normalize_component(
            comp,
            &vnext_snapshot,
            &styles_map,
            &file.shapes,
            route_comps.contains(&comp.name),
        )?;
    }

    crate::inline::routes::normalize_stack_splits(file);
    Ok(())
}

fn style_needs_normalization(s: &StyleDecl) -> bool {
    s.base.is_some() || !s.params.is_empty() || !s.reduced_motion.is_empty()
}

fn component_needs_normalization(c: &Component) -> bool {
    let has_vnext_node = Node::walk(&c.view).any(|n| match n {
        Node::Empty(_) | Node::WithStyle { .. } | Node::Section { .. } | Node::MatchArms { .. } => {
            true
        }
        Node::Element { attrs, .. } => attrs
            .iter()
            .any(|a| a.name == STYLE_LIST_ATTR || a.name == "bind"),
        _ => false,
    });
    let has_vnext_stmt = c.actions.iter().any(|a| stmts_have_match_arms(&a.body));
    let has_infer = c
        .resources
        .iter()
        .any(|r| matches!(r.shape, TypeExpr::Infer(_)))
        || c.mutations
            .iter()
            .any(|m| matches!(m.shape, TypeExpr::Infer(_)));
    has_vnext_node
        || has_vnext_stmt
        || has_infer
        || !c.resources.is_empty()
        || !c.mutations.is_empty()
}

fn stmts_have_match_arms(stmts: &[Stmt]) -> bool {
    stmts.iter().any(|s| match s {
        Stmt::MatchArms { .. } => true,
        Stmt::If {
            then, otherwise, ..
        } => stmts_have_match_arms(then) || stmts_have_match_arms(otherwise),
        Stmt::Match { some, none, .. } => {
            stmts_have_match_arms(&some.1) || stmts_have_match_arms(none)
        }
        Stmt::Call { body, .. } => stmts_have_match_arms(body),
        _ => false,
    })
}

fn resolve_enum_vocabs(file: &mut File, vocabs: &BTreeMap<String, crate::ast::vnext::EnumVocab>) {
    let rewrite = |ty: &mut TypeExpr| rewrite_type_vocabs(ty, vocabs);
    for s in &mut file.shapes {
        for f in &mut s.fields {
            rewrite(&mut f.ty);
        }
    }
    for e in &mut file.enums {
        for v in &mut e.variants {
            for f in &mut v.fields {
                rewrite(&mut f.ty);
            }
        }
    }
    for st in &mut file.styles {
        for p in &mut st.params {
            if let Some(t) = &mut p.ty {
                rewrite(t);
            }
        }
    }
    for f in &mut file.fns {
        for p in &mut f.params {
            if let Some(t) = &mut p.ty {
                rewrite(t);
            }
        }
        rewrite(&mut f.ret);
        rewrite_expr_vocabs(&mut f.body, vocabs);
    }
    for s in &mut file.sources {
        for p in &mut s.params {
            if let Some(t) = &mut p.ty {
                rewrite(t);
            }
        }
        rewrite(&mut s.shape);
    }
    for c in &mut file.components {
        for p in c.props.iter_mut().chain(&mut c.injects) {
            if let Some(t) = &mut p.ty {
                rewrite(t);
            }
        }
        for r in &mut c.resources {
            rewrite(&mut r.shape);
            if let Some(pages) = &mut r.pages {
                rewrite(&mut pages.cursor_ty);
                rewrite_expr_vocabs(&mut pages.next, vocabs);
            }
        }
        for m in &mut c.mutations {
            rewrite(&mut m.shape);
        }
        for a in &mut c.actions {
            for p in &mut a.params {
                if let Some(t) = &mut p.ty {
                    rewrite(t);
                }
            }
            rewrite_stmts_vocabs(&mut a.body, vocabs);
        }
        for st in &mut c.states {
            rewrite_expr_vocabs(&mut st.expr, vocabs);
        }
        for d in &mut c.derives {
            rewrite_expr_vocabs(&mut d.expr, vocabs);
        }
        rewrite_nodes_vocabs(&mut c.view, vocabs);
    }
    if let Some(vn) = file.names.vnext.as_deref_mut() {
        for ty in vn.source_shapes.values_mut() {
            rewrite(ty);
        }
        for d in &mut vn.data_decls {
            rewrite(&mut d.ty);
            if let Some(expr) = &mut d.inline_expr {
                rewrite_expr_vocabs(expr, vocabs);
            }
        }
        for f in vn.fragments.values_mut() {
            for p in &mut f.params {
                if let Some(t) = &mut p.ty {
                    rewrite(t);
                }
            }
            rewrite_nodes_vocabs(&mut f.body, vocabs);
        }
        for a in &mut vn.asserts {
            rewrite_expr_vocabs(&mut a.lhs, vocabs);
            if let Some(rhs) = &mut a.rhs {
                rewrite_expr_vocabs(rhs, vocabs);
            }
        }
        for p in &mut vn.previews {
            for b in &mut p.provides {
                rewrite_expr_vocabs(&mut b.expr, vocabs);
            }
            rewrite_nodes_vocabs(&mut p.body, vocabs);
        }
    }
}

fn rewrite_expr_vocabs(e: &mut Expr, vocabs: &BTreeMap<String, crate::ast::vnext::EnumVocab>) {
    if let Expr::Typed(_, ty, _) = e {
        rewrite_type_vocabs(ty, vocabs);
    }
    for child in e.operands_mut() {
        rewrite_expr_vocabs(child, vocabs);
    }
}

fn rewrite_stmts_vocabs(
    stmts: &mut [Stmt],
    vocabs: &BTreeMap<String, crate::ast::vnext::EnumVocab>,
) {
    for st in stmts {
        match st {
            Stmt::Assign { expr, .. } | Stmt::Let { expr, .. } => rewrite_expr_vocabs(expr, vocabs),
            Stmt::Command { args, .. } | Stmt::Send { args, .. } => {
                for a in args {
                    rewrite_expr_vocabs(a, vocabs);
                }
            }
            Stmt::Call { args, body, .. } => {
                for a in args {
                    rewrite_expr_vocabs(a, vocabs);
                }
                rewrite_stmts_vocabs(body, vocabs);
            }
            Stmt::If {
                cond,
                then,
                otherwise,
                ..
            } => {
                rewrite_expr_vocabs(cond, vocabs);
                rewrite_stmts_vocabs(then, vocabs);
                rewrite_stmts_vocabs(otherwise, vocabs);
            }
            Stmt::Match {
                subject,
                some,
                none,
                ..
            } => {
                rewrite_expr_vocabs(subject, vocabs);
                rewrite_stmts_vocabs(&mut some.1, vocabs);
                rewrite_stmts_vocabs(none, vocabs);
            }
            Stmt::MatchArms { subject, arms, .. } => {
                rewrite_expr_vocabs(subject, vocabs);
                for arm in arms {
                    rewrite_stmts_vocabs(&mut arm.body, vocabs);
                }
            }
            Stmt::Refresh { .. } | Stmt::More { .. } | Stmt::Retry { .. } => {}
        }
    }
}

fn rewrite_nodes_vocabs(
    nodes: &mut [Node],
    vocabs: &BTreeMap<String, crate::ast::vnext::EnumVocab>,
) {
    for n in nodes {
        match n {
            Node::Element {
                positional,
                attrs,
                children,
                ..
            } => {
                for p in positional {
                    rewrite_expr_vocabs(p, vocabs);
                }
                for a in attrs {
                    rewrite_expr_vocabs(&mut a.value, vocabs);
                }
                rewrite_nodes_vocabs(children, vocabs);
            }
            Node::Use { args, children, .. } => {
                for a in args {
                    rewrite_expr_vocabs(&mut a.value, vocabs);
                }
                rewrite_nodes_vocabs(children, vocabs);
            }
            Node::When {
                cond,
                then,
                otherwise,
                ..
            } => {
                rewrite_expr_vocabs(cond, vocabs);
                rewrite_nodes_vocabs(then, vocabs);
                rewrite_nodes_vocabs(otherwise, vocabs);
            }
            Node::Each {
                list, key, body, ..
            } => {
                rewrite_expr_vocabs(list, vocabs);
                rewrite_expr_vocabs(key, vocabs);
                rewrite_nodes_vocabs(body, vocabs);
            }
            Node::Match {
                subject,
                some,
                none,
                ..
            } => {
                rewrite_expr_vocabs(subject, vocabs);
                rewrite_nodes_vocabs(&mut some.1, vocabs);
                rewrite_nodes_vocabs(none, vocabs);
            }
            Node::MatchArms { subject, arms, .. } => {
                rewrite_expr_vocabs(subject, vocabs);
                for arm in arms {
                    rewrite_nodes_vocabs(&mut arm.body, vocabs);
                }
            }
            Node::Let { value, body, .. } => {
                rewrite_expr_vocabs(value, vocabs);
                rewrite_nodes_vocabs(body, vocabs);
            }
            Node::WithStyle { attrs, body, .. } => {
                for a in attrs {
                    rewrite_expr_vocabs(&mut a.value, vocabs);
                }
                rewrite_nodes_vocabs(body, vocabs);
            }
            Node::Section {
                attrs, when, body, ..
            } => {
                for a in attrs {
                    rewrite_expr_vocabs(&mut a.value, vocabs);
                }
                if let Some(w) = when {
                    rewrite_expr_vocabs(w, vocabs);
                }
                rewrite_nodes_vocabs(body, vocabs);
            }
            Node::Children { .. } | Node::Empty(_) | Node::Hole(_) | Node::Slot { .. } => {}
        }
    }
}

fn rewrite_type_vocabs(ty: &mut TypeExpr, vocabs: &BTreeMap<String, crate::ast::vnext::EnumVocab>) {
    match ty {
        TypeExpr::Named(name, span) => {
            if let Some(v) = vocabs.get(name.as_str()) {
                *ty = TypeExpr::Enum(v.values.clone(), *span);
            }
        }
        TypeExpr::Option(inner, _)
        | TypeExpr::List(inner, _)
        | TypeExpr::BoundedList(inner, _, _) => rewrite_type_vocabs(inner, vocabs),
        TypeExpr::Action(Some(ps), _) => {
            for p in ps {
                rewrite_type_vocabs(p, vocabs);
            }
        }
        TypeExpr::Action(None, _) | TypeExpr::Enum(..) | TypeExpr::Id(..) | TypeExpr::Infer(_) => {}
    }
}

/// Resolve `style Child = Base with ...` across unified `file.styles`, merging both
/// `attrs` and `reduced_motion`, and refuse host-literal states nested inside `@media`.
fn resolve_style_inheritance(file: &mut File) -> Result<(), SyntaxError> {
    for s in &file.styles {
        for rm in &s.reduced_motion {
            if let Some((state, _)) = crate::state::state_of(&rm.name) {
                if matches!(state, "hover" | "focus-visible") {
                    return Err(SyntaxError {
                        id: "lower-media-state-literal",
                        message: format!(
                            "`:{state}` cannot be nested inside `@media (prefers-reduced-motion: reduce)` in `style {}`: host-literal look rows are static",
                            s.name
                        ),
                        span: rm.span,
                    });
                }
            }
        }
    }
    if !file.styles.iter().any(|s| s.base.is_some()) {
        return Ok(());
    }
    let map: BTreeMap<String, StyleDecl> = file
        .styles
        .iter()
        .map(|s| (s.name.clone(), s.clone()))
        .collect();
    let mut resolved: BTreeMap<String, StyleDecl> = BTreeMap::new();
    let mut depths: BTreeMap<String, usize> = BTreeMap::new();
    for s in &file.styles {
        if !resolved.contains_key(&s.name) {
            let mut stack = Vec::new();
            resolve_one_style(&s.name, &map, &mut resolved, &mut depths, &mut stack)?;
        }
    }
    for s in &mut file.styles {
        if let Some(r) = resolved.get(&s.name) {
            s.base = None;
            s.attrs = r.attrs.clone();
            s.reduced_motion = r.reduced_motion.clone();
        }
    }
    Ok(())
}

const MAX_STYLE_INHERITANCE_DEPTH: usize = 64;

fn resolve_one_style(
    name: &str,
    map: &BTreeMap<String, StyleDecl>,
    resolved: &mut BTreeMap<String, StyleDecl>,
    depths: &mut BTreeMap<String, usize>,
    stack: &mut Vec<String>,
) -> Result<usize, SyntaxError> {
    if let Some(&depth) = depths.get(name) {
        return Ok(depth);
    }
    let decl = map.get(name).expect("style exists").clone();
    let Some(base_name) = &decl.base else {
        resolved.insert(name.to_string(), decl);
        depths.insert(name.to_string(), 0);
        return Ok(0);
    };
    if stack.iter().any(|s| s == name) {
        return Err(SyntaxError {
            id: "syntax-style-cycle",
            message: format!("style `{name}` inherits from itself in a cycle"),
            span: decl.span,
        });
    }
    if stack.len() >= MAX_STYLE_INHERITANCE_DEPTH {
        return Err(SyntaxError {
            id: "syntax-style-depth",
            message: format!(
                "style `{name}` exceeds maximum inheritance depth ({MAX_STYLE_INHERITANCE_DEPTH})"
            ),
            span: decl.span,
        });
    }
    if !map.contains_key(base_name.as_str()) {
        return Err(SyntaxError {
            id: "syntax-unknown-style",
            message: format!("style `{name}` extends unknown style `{base_name}`"),
            span: decl.span,
        });
    }
    stack.push(name.to_string());
    let base_depth = resolve_one_style(base_name, map, resolved, depths, stack)?;
    stack.pop();
    let depth = base_depth + 1;
    if depth > MAX_STYLE_INHERITANCE_DEPTH {
        return Err(SyntaxError {
            id: "syntax-style-depth",
            message: format!(
                "style `{name}` exceeds maximum inheritance depth ({MAX_STYLE_INHERITANCE_DEPTH})"
            ),
            span: decl.span,
        });
    }
    let base_decl = resolved
        .get(base_name.as_str())
        .expect("base style resolved");
    if !base_decl.params.is_empty() {
        return Err(SyntaxError {
            id: "syntax-style-args",
            message: format!(
                "style `{name}` cannot extend parameterized style `{base_name}` with `with`"
            ),
            span: decl.span,
        });
    }
    let merged_attrs = merge_attrs(&base_decl.attrs, &decl.attrs);
    let merged_rm = merge_attrs(&base_decl.reduced_motion, &decl.reduced_motion);
    resolved.insert(
        name.to_string(),
        StyleDecl {
            base: None,
            attrs: merged_attrs,
            reduced_motion: merged_rm,
            ..decl
        },
    );
    depths.insert(name.to_string(), depth);
    Ok(depth)
}

/// Collect style names applied anywhere via `class=` or `style=[...]` across views & fragments.
fn collect_applied_styles(file: &File) -> BTreeSet<String> {
    fn from_expr(e: &Expr, out: &mut BTreeSet<String>) {
        match e {
            Expr::Ident(n, _) => {
                out.insert(n.clone());
            }
            Expr::Call(n, _, _) => {
                out.insert(n.clone());
            }
            Expr::List(xs, _) => {
                for x in xs {
                    from_expr(x, out);
                }
            }
            Expr::Ternary(_, yes, no, _) => {
                from_expr(yes, out);
                from_expr(no, out);
            }
            _ => {}
        }
    }
    fn from_nodes(nodes: &[Node], out: &mut BTreeSet<String>) {
        for n in Node::walk(nodes) {
            if let Node::Element { attrs, .. } = n {
                for a in attrs {
                    if a.name == "class" || a.name == STYLE_LIST_ATTR {
                        from_expr(&a.value, out);
                    }
                }
            }
        }
    }
    // Walk only components reachable from the root (and route screen components) so
    // preview-only helper components do not inject `@exact_rm` into shipped Plans (`P9`).
    let mut reachable: BTreeSet<String> = BTreeSet::new();
    let mut worklist: Vec<String> = Vec::new();
    if let Some(root) = file.components.first() {
        worklist.push(root.name.clone());
    }
    if let Some(routes) = &file.routes {
        for row in &routes.rows {
            if let Some(comp) = &row.component {
                worklist.push(comp.clone());
            }
        }
    }
    while let Some(cname) = worklist.pop() {
        if !reachable.insert(cname.clone()) {
            continue;
        }
        if let Some(c) = file.components.iter().find(|c| c.name == cname) {
            for n in Node::walk(&c.view) {
                if let Node::Use { name, .. } = n {
                    if !reachable.contains(name) {
                        worklist.push(name.clone());
                    }
                }
            }
        }
        if let Some(vn) = file.names.vnext() {
            for ((owner, _), frag) in &vn.fragments {
                if owner == &cname {
                    for n in Node::walk(&frag.body) {
                        if let Node::Use { name, .. } = n {
                            if !reachable.contains(name) {
                                worklist.push(name.clone());
                            }
                        }
                    }
                }
            }
        }
    }
    let mut out = BTreeSet::new();
    for c in &file.components {
        if reachable.contains(&c.name) {
            from_nodes(&c.view, &mut out);
        }
    }
    if let Some(vn) = file.names.vnext() {
        for ((owner, _), f) in &vn.fragments {
            if reachable.contains(owner) {
                from_nodes(&f.body, &mut out);
            }
        }
    }
    out
}

/// If any applied style carries non-empty `reduced_motion`, reuse or synthesize
/// `resource @exact_rm = exactViewport() as shape @ExactRM` on `file.components[0]`.
fn ensure_reduced_motion_resource(file: &mut File) -> Option<String> {
    if !file.styles.iter().any(|s| !s.reduced_motion.is_empty()) {
        return None;
    }
    let applied = collect_applied_styles(file);
    let needed = file
        .styles
        .iter()
        .any(|s| !s.reduced_motion.is_empty() && applied.contains(&s.name));
    if !needed {
        return None;
    }
    let root = file.components.first()?;
    // Reuse an existing root `exactViewport` resource if its shape already declares `prefersReducedMotion: bool`.
    for r in &root.resources {
        if r.source == "exactViewport" {
            if let TypeExpr::Named(sname, _) = &r.shape {
                let has_field = file.shapes.iter().any(|sh| {
                    sh.name == *sname && sh.fields.iter().any(|f| f.name == "prefersReducedMotion")
                });
                if has_field {
                    return Some(r.name.clone());
                }
            }
        }
    }
    let span = root.span;
    if !file.shapes.iter().any(|sh| sh.name == EXACT_RM_SHAPE) {
        file.shapes.push(ShapeDecl {
            name: EXACT_RM_SHAPE.into(),
            fields: vec![Field {
                name: "prefersReducedMotion".into(),
                ty: TypeExpr::Named("bool".into(), span),
                span,
            }],
            span,
        });
    }
    let root = &mut file.components[0];
    if !root.resources.iter().any(|r| r.name == EXACT_RM_RESOURCE) {
        root.resources.push(ResourceDecl {
            name: EXACT_RM_RESOURCE.into(),
            source: "exactViewport".into(),
            args: Vec::new(),
            identity: None,
            shape: TypeExpr::Named(EXACT_RM_SHAPE.into(), span),
            placeholder: None,
            each: None,
            pages: None,
            transient: true,
            keep: false,
            gate: None,
            span,
        });
    }
    Some(EXACT_RM_RESOURCE.into())
}

/// Fold each style's `reduced_motion` rows into `(@exact_rm.prefersReducedMotion == true) ? v_red : v_base`.
fn fold_reduced_motion_styles(file: &mut File, rm_res: &str) {
    for style in &mut file.styles {
        if style.reduced_motion.is_empty() {
            continue;
        }
        let rms = std::mem::take(&mut style.reduced_motion);
        for rm in rms {
            let cond = Expr::Binary(
                BinOp::Eq,
                Box::new(Expr::Member(
                    Box::new(Expr::Ident(rm_res.to_string(), rm.span)),
                    "prefersReducedMotion".into(),
                    rm.span,
                )),
                Box::new(Expr::Bool(true, rm.span)),
                rm.span,
            );
            if let Some(existing) = style.attrs.iter_mut().find(|a| a.name == rm.name) {
                let v_base = existing.value.clone();
                existing.value = Expr::Ternary(
                    Box::new(cond),
                    Box::new(rm.value),
                    Box::new(v_base),
                    rm.span,
                );
            } else {
                style.attrs.push(Attr {
                    name: rm.name,
                    value: Expr::Ternary(
                        Box::new(cond),
                        Box::new(rm.value),
                        Box::new(Expr::None(rm.span)),
                        rm.span,
                    ),
                    span: rm.span,
                    written: rm.written,
                });
            }
        }
    }
}

/// Merge two attribute lists left-to-right (later overrides earlier by name).
pub(super) fn merge_attrs(base: &[Attr], overrides: &[Attr]) -> Vec<Attr> {
    let mut out = Vec::with_capacity(base.len() + overrides.len());
    for a in base {
        if !overrides.iter().any(|o| o.name == a.name) {
            out.push(a.clone());
        }
    }
    out.extend(overrides.iter().cloned());
    out
}

fn normalize_component(
    c: &mut Component,
    vnext: &VNextSyntax,
    styles: &BTreeMap<String, StyleDecl>,
    shapes: &[crate::ast::ShapeDecl],
    is_route: bool,
) -> Result<(), SyntaxError> {
    // 1. Resolve `TypeExpr::Infer` on resources from `source_shapes` or built-in host shapes (`LLP 1259.004`).
    for r in &mut c.resources {
        if let TypeExpr::Infer(span) = r.shape {
            if let Some(inferred) = vnext.source_shapes.get(&r.source) {
                r.shape = inferred.clone();
            } else if r.source == "exactTime" {
                r.shape = TypeExpr::Named("ExactTime".into(), span);
            } else if r.source == "exactAccount" {
                r.shape = TypeExpr::Named("ExactAccount".into(), span);
            } else {
                return Err(SyntaxError {
                    id: "syntax-expected",
                    message: format!(
                        "resource `{}` calls external source `{}` without `as shape T`: add `as shape <Type>` or declare `source {}` in this file",
                        r.name, r.source, r.source
                    ),
                    span: r.span,
                });
            }
        }
    }

    // 2. Expand local `fragment` calls inside `c.view` first so Outcome & view normalization
    //    see expanded fragment bodies.
    let local_frags: BTreeMap<String, FragmentDecl> = vnext
        .fragments
        .iter()
        .filter(|((comp, _), _)| comp == &c.name)
        .map(|((_, fname), decl)| (fname.clone(), decl.clone()))
        .collect();
    if !local_frags.is_empty() {
        let mut stack = Vec::new();
        c.view = expand_fragments(&c.view, &local_frags, &mut stack)?;
    }

    // 3. Normalize view nodes (`style=[...]`, `list` `@section`s, `with style` validation, `Empty`).
    c.view = normalize_view_nodes(&c.view, styles)?;

    // 3a. Desugar `bind=<state_slot>` on `input`, `textarea`, and `select` (`LLP 1259.003`).
    desugar_control_binds(c)?;

    // 3b. Attach `chrome` `title`/`bar` on single-element route roots pre-inlining so dynamic
    //     references to props/state/resources get rewritten by `rewrite_component_outcomes` and
    //     `inline::expand`. `scroll-edge = primary`, `tab-bar`, and `lower-chrome-*` checks stay
    //     post-inlining in `contract/lower/src/chrome.rs`.
    if is_route {
        if let Some(chrome) = vnext.chrome.get(&c.name) {
            if c.view.len() == 1 {
                if let Node::Element {
                    attrs, children, ..
                } = &mut c.view[0]
                {
                    if let Some(title) = &chrome.title {
                        let has_head = children
                            .iter()
                            .any(|n| matches!(n, Node::Element { tag, .. } if tag == "head"));
                        if !has_head {
                            children.insert(
                                0,
                                Node::Element {
                                    tag: "head".into(),
                                    positional: Vec::new(),
                                    attrs: vec![Attr {
                                        name: "title".into(),
                                        value: title.clone(),
                                        span: title.span(),
                                        written: true,
                                    }],
                                    children: Vec::new(),
                                    span: chrome.span,
                                    instance: 0,
                                },
                            );
                        }
                    }
                    if let Some(bar) = &chrome.bar {
                        if !attrs.iter().any(|a| a.name == "navigationBar") {
                            attrs.push(Attr {
                                name: "navigationBar".into(),
                                value: bar.clone(),
                                span: bar.span(),
                                written: true,
                            });
                        }
                    }
                }
            }
        }
    }

    // 4. Hoist gated resource `when cond` into declaring component's `derives` (`__gate_<r>`),
    //    then run lexically hygienic `Outcome` rewriting (`.ok`/`.err`/`is`/match subjects).
    rewrite_component_outcomes(c, shapes);

    Ok(())
}

/// Expand component-local pure `fragment` invocations with cycle detection (`syntax-fragment-cycle`).
fn expand_fragments(
    nodes: &[Node],
    frags: &BTreeMap<String, FragmentDecl>,
    stack: &mut Vec<String>,
) -> Result<Vec<Node>, SyntaxError> {
    let mut out = Vec::new();
    for node in nodes {
        match node {
            Node::Element {
                tag,
                positional,
                attrs,
                children,
                span,
                instance,
            } => {
                if let Some(frag) = frags.get(tag.as_str()) {
                    if stack.iter().any(|s| s == tag) {
                        return Err(SyntaxError {
                            id: "syntax-fragment-cycle",
                            message: format!(
                                "local fragment `{tag}` calls itself recursively; fragments must be acyclic"
                            ),
                            span: *span,
                        });
                    }
                    let mut expanded_body = frag.body.clone();
                    if !children.is_empty() {
                        let fill = expand_fragments(children, frags, stack)?;
                        expanded_body = substitute_fragment_children(&expanded_body, &fill);
                    }
                    // Wrap fragment parameters as `Node::Let` so bindings stay shared and handler-safe!
                    let mut bound_body = expanded_body;
                    for (idx, param) in frag.params.iter().enumerate().rev() {
                        let arg_expr = attrs
                            .iter()
                            .find(|a| a.name == param.name)
                            .map(|a| a.value.clone())
                            .or_else(|| positional.get(idx).cloned())
                            .ok_or_else(|| SyntaxError {
                                id: "syntax-missing-prop",
                                message: format!(
                                    "fragment `{}` requires argument `{}`",
                                    frag.name, param.name
                                ),
                                span: *span,
                            })?;
                        let typed = match &param.ty {
                            Some(ty) => Expr::Typed(Box::new(arg_expr), ty.clone(), *span),
                            None => arg_expr,
                        };
                        bound_body = vec![Node::Let {
                            name: param.name.clone(),
                            value: typed,
                            body: bound_body,
                            span: param.span,
                        }];
                    }
                    stack.push(tag.clone());
                    let final_nodes = expand_fragments(&bound_body, frags, stack)?;
                    stack.pop();
                    out.extend(final_nodes);
                } else {
                    out.push(Node::Element {
                        tag: tag.clone(),
                        positional: positional.clone(),
                        attrs: attrs.clone(),
                        children: expand_fragments(children, frags, stack)?,
                        span: *span,
                        instance: *instance,
                    });
                }
            }
            Node::Use {
                name,
                args,
                children,
                span,
            } => out.push(Node::Use {
                name: name.clone(),
                args: args.clone(),
                children: expand_fragments(children, frags, stack)?,
                span: *span,
            }),
            Node::When {
                tag,
                cond,
                then,
                otherwise,
                span,
            } => out.push(Node::When {
                tag: *tag,
                cond: cond.clone(),
                then: expand_fragments(then, frags, stack)?,
                otherwise: expand_fragments(otherwise, frags, stack)?,
                span: *span,
            }),
            Node::Each {
                tag,
                var,
                index,
                list,
                key,
                body,
                span,
            } => out.push(Node::Each {
                tag: *tag,
                var: var.clone(),
                index: index.clone(),
                list: list.clone(),
                key: key.clone(),
                body: expand_fragments(body, frags, stack)?,
                span: *span,
            }),
            Node::Match {
                tag,
                subject,
                some,
                none,
                span,
            } => out.push(Node::Match {
                tag: *tag,
                subject: subject.clone(),
                some: (some.0.clone(), expand_fragments(&some.1, frags, stack)?),
                none: expand_fragments(none, frags, stack)?,
                span: *span,
            }),
            Node::MatchArms {
                tag,
                subject,
                outcome,
                arms,
                span,
            } => {
                let mut new_arms = Vec::with_capacity(arms.len());
                for arm in arms {
                    new_arms.push(crate::ast::ViewMatchArm {
                        pattern: arm.pattern.clone(),
                        body: expand_fragments(&arm.body, frags, stack)?,
                        span: arm.span,
                    });
                }
                out.push(Node::MatchArms {
                    tag: *tag,
                    subject: subject.clone(),
                    outcome: outcome.clone(),
                    arms: new_arms,
                    span: *span,
                });
            }
            Node::Let {
                name,
                value,
                body,
                span,
            } => out.push(Node::Let {
                name: name.clone(),
                value: value.clone(),
                body: expand_fragments(body, frags, stack)?,
                span: *span,
            }),
            Node::WithStyle { attrs, body, span } => out.push(Node::WithStyle {
                attrs: attrs.clone(),
                body: expand_fragments(body, frags, stack)?,
                span: *span,
            }),
            Node::Section {
                name,
                attrs,
                when,
                body,
                span,
            } => out.push(Node::Section {
                name: name.clone(),
                attrs: attrs.clone(),
                when: when.clone(),
                body: expand_fragments(body, frags, stack)?,
                span: *span,
            }),
            Node::Children { .. } | Node::Empty(_) | Node::Hole(_) | Node::Slot { .. } => {
                out.push(node.clone());
            }
        }
    }
    Ok(out)
}

fn substitute_fragment_children(nodes: &[Node], fill: &[Node]) -> Vec<Node> {
    let mut out = Vec::new();
    for n in nodes {
        match n {
            Node::Children { .. } => out.extend(fill.iter().cloned()),
            Node::Element {
                tag,
                positional,
                attrs,
                children,
                span,
                instance,
            } => out.push(Node::Element {
                tag: tag.clone(),
                positional: positional.clone(),
                attrs: attrs.clone(),
                children: substitute_fragment_children(children, fill),
                span: *span,
                instance: *instance,
            }),
            Node::Use {
                name,
                args,
                children,
                span,
            } => out.push(Node::Use {
                name: name.clone(),
                args: args.clone(),
                children: substitute_fragment_children(children, fill),
                span: *span,
            }),
            Node::When {
                tag,
                cond,
                then,
                otherwise,
                span,
            } => out.push(Node::When {
                tag: *tag,
                cond: cond.clone(),
                then: substitute_fragment_children(then, fill),
                otherwise: substitute_fragment_children(otherwise, fill),
                span: *span,
            }),
            Node::Each {
                tag,
                var,
                index,
                list,
                key,
                body,
                span,
            } => out.push(Node::Each {
                tag: *tag,
                var: var.clone(),
                index: index.clone(),
                list: list.clone(),
                key: key.clone(),
                body: substitute_fragment_children(body, fill),
                span: *span,
            }),
            Node::Match {
                tag,
                subject,
                some,
                none,
                span,
            } => out.push(Node::Match {
                tag: *tag,
                subject: subject.clone(),
                some: (some.0.clone(), substitute_fragment_children(&some.1, fill)),
                none: substitute_fragment_children(none, fill),
                span: *span,
            }),
            Node::MatchArms {
                tag,
                subject,
                outcome,
                arms,
                span,
            } => out.push(Node::MatchArms {
                tag: *tag,
                subject: subject.clone(),
                outcome: outcome.clone(),
                arms: arms
                    .iter()
                    .map(|arm| crate::ast::ViewMatchArm {
                        pattern: arm.pattern.clone(),
                        body: substitute_fragment_children(&arm.body, fill),
                        span: arm.span,
                    })
                    .collect(),
                span: *span,
            }),
            Node::Let {
                name,
                value,
                body,
                span,
            } => out.push(Node::Let {
                name: name.clone(),
                value: value.clone(),
                body: substitute_fragment_children(body, fill),
                span: *span,
            }),
            Node::WithStyle { attrs, body, span } => out.push(Node::WithStyle {
                attrs: attrs.clone(),
                body: substitute_fragment_children(body, fill),
                span: *span,
            }),
            Node::Section {
                name,
                attrs,
                when,
                body,
                span,
            } => out.push(Node::Section {
                name: name.clone(),
                attrs: attrs.clone(),
                when: when.clone(),
                body: substitute_fragment_children(body, fill),
                span: *span,
            }),
            Node::Empty(_) | Node::Hole(_) | Node::Slot { .. } => out.push(n.clone()),
        }
    }
    out
}

/// Desugar `bind=<state_slot>` on `input`, `textarea`, and `select` into `value`/`checked` +
/// `input`/`change` + a synthetic 1-line setter action (`LLP 1259.003`).
fn desugar_control_binds(c: &mut Component) -> Result<(), SyntaxError> {
    let state_names: BTreeSet<String> = c.states.iter().map(|s| s.name.clone()).collect();
    let mut synthesized: BTreeMap<(String, &'static str), (String, crate::Span)> = BTreeMap::new();
    desugar_binds_in_nodes(&mut c.view, &state_names, &mut synthesized)?;
    for ((slot, param_ty), (action_name, span)) in synthesized {
        if c.actions.iter().any(|a| a.name == action_name) {
            continue;
        }
        c.actions.push(crate::Action {
            name: action_name,
            params: vec![crate::Param {
                name: "v".into(),
                ty: Some(TypeExpr::Named(param_ty.into(), span)),
                span,
            }],
            requires: Vec::new(),
            body: vec![Stmt::Assign {
                target: slot,
                expr: Expr::Ident("v".into(), span),
                span,
            }],
            span,
        });
    }
    Ok(())
}

fn desugar_binds_in_nodes(
    nodes: &mut [Node],
    state_names: &BTreeSet<String>,
    synthesized: &mut BTreeMap<(String, &'static str), (String, crate::Span)>,
) -> Result<(), SyntaxError> {
    for node in nodes.iter_mut() {
        match node {
            Node::Element {
                tag,
                attrs,
                children,
                ..
            } => {
                if let Some(pos) = attrs.iter().position(|a| a.name == "bind") {
                    let bind_attr = attrs.remove(pos);
                    if !matches!(tag.as_str(), "input" | "textarea" | "select") {
                        return Err(SyntaxError {
                            id: "syntax-expected",
                            message: format!(
                                "`bind=` is only supported on `input`, `textarea`, and `select`, not `{tag}`"
                            ),
                            span: bind_attr.span,
                        });
                    }
                    let slot = match &bind_attr.value {
                        Expr::Ident(name, _) if state_names.contains(name) => name.clone(),
                        Expr::Ident(name, _) => {
                            return Err(SyntaxError {
                                id: "syntax-expected",
                                message: format!(
                                    "`bind={name}` must target a `state` declaration on this component"
                                ),
                                span: bind_attr.span,
                            });
                        }
                        _ => {
                            return Err(SyntaxError {
                                id: "syntax-expected",
                                message: "`bind=` requires a component `state` identifier".into(),
                                span: bind_attr.span,
                            });
                        }
                    };
                    if let Some(conflict) = attrs.iter().find(|a| {
                        matches!(a.name.as_str(), "value" | "checked" | "input" | "change")
                    }) {
                        return Err(SyntaxError {
                            id: "syntax-expected",
                            message: format!(
                                "`bind={slot}` cannot be combined with explicit `{}` on `{tag}`",
                                conflict.name
                            ),
                            span: bind_attr.span,
                        });
                    }
                    let (prop_name, event_name, param_ty) = match tag.as_str() {
                        "textarea" => ("value", "input", "string"),
                        "select" => ("value", "change", "string"),
                        "input" => {
                            match attrs.iter().find(|a| a.name == "type") {
                                None => ("value", "input", "string"),
                                Some(t) => match &t.value {
                                    Expr::Str(s, _) => match s.to_ascii_lowercase().as_str() {
                                        "checkbox" => ("checked", "change", "bool"),
                                        "range" => ("value", "input", "number"),
                                        "date" | "time" | "datetime-local" => {
                                            ("value", "change", "string")
                                        }
                                        "text" | "search" | "email" | "url" | "tel"
                                        | "password" => ("value", "input", "string"),
                                        _ => {
                                            return Err(SyntaxError {
                                            id: "syntax-expected",
                                            message: format!(
                                                "`bind=` does not support `input type=\"{s}\"`; bind `value`/`checked` and an explicit action instead"
                                            ),
                                            span: bind_attr.span,
                                        });
                                        }
                                    },
                                    _ => {
                                        return Err(SyntaxError {
                                        id: "syntax-expected",
                                        message: "`bind=` on `input` requires a literal `type` attribute"
                                            .into(),
                                        span: bind_attr.span,
                                    });
                                    }
                                },
                            }
                        }
                        _ => unreachable!(),
                    };
                    let action_name = format!("@__bind_{slot}_{param_ty}");
                    synthesized
                        .entry((slot.clone(), param_ty))
                        .or_insert_with(|| (action_name.clone(), bind_attr.span));
                    attrs.insert(
                        pos,
                        Attr {
                            name: prop_name.into(),
                            value: Expr::Ident(slot, bind_attr.span),
                            span: bind_attr.span,
                            written: true,
                        },
                    );
                    attrs.insert(
                        pos + 1,
                        Attr {
                            name: event_name.into(),
                            value: Expr::Ident(action_name, bind_attr.span),
                            span: bind_attr.span,
                            written: true,
                        },
                    );
                }
                desugar_binds_in_nodes(children, state_names, synthesized)?;
            }
            Node::When {
                then, otherwise, ..
            } => {
                desugar_binds_in_nodes(then, state_names, synthesized)?;
                desugar_binds_in_nodes(otherwise, state_names, synthesized)?;
            }
            Node::Use { children, .. } => {
                desugar_binds_in_nodes(children, state_names, synthesized)?;
            }
            Node::Each { body, .. }
            | Node::Let { body, .. }
            | Node::WithStyle { body, .. }
            | Node::Section { body, .. } => {
                desugar_binds_in_nodes(body, state_names, synthesized)?;
            }
            Node::Match { some, none, .. } => {
                desugar_binds_in_nodes(&mut some.1, state_names, synthesized)?;
                desugar_binds_in_nodes(none, state_names, synthesized)?;
            }
            Node::MatchArms { arms, .. } => {
                for arm in arms {
                    desugar_binds_in_nodes(&mut arm.body, state_names, synthesized)?;
                }
            }
            Node::Children { .. } | Node::Empty(_) | Node::Hole(_) | Node::Slot { .. } => {}
        }
    }
    Ok(())
}

/// Ensure `MatchPattern` is imported cleanly even if only referenced via methods.
#[allow(dead_code)]
fn _pattern_check(p: &MatchPattern) -> usize {
    p.bindings().len()
}
