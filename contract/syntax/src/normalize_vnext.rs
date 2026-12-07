//! Post-parse normalization for Contract vNext constructs (LLP 1218.000).
//!
//! Runs at the end of parsing whenever a file uses any Contract vNext form
//! (`api`, `app`, `enum` shorthand vocabularies, `Outcome` `.ok`/`.err`/`is`,
//! `style ... with`, parameterized `style`, `style=[...]`, lexical
//! `with style(...)`, local `fragment`s, `@section`/`@grid`/`@sticky` on
//! `list`, upward `chrome`, `a11y-merge=true`, or `empty` nodes).
//!
//! All lowered forms target existing Contract AST constructs and existing Plan
//! opcodes, preserving 3-way Rust / Web / Lean parity (`P11`) and `0 B` cost
//! for apps that do not use them (`P9`).

use crate::ast::vnext::{
    FragmentDecl, ParamStyleDecl, VNextSyntax, EMPTY_NODE_TAG, SECTION_TAG_PREFIX, STYLE_LIST_ATTR,
    WITH_STYLE_TAG,
};
use crate::ast::{Attr, Component, Expr, File, Node, Stmt, StyleDecl, TemplatePart, TypeExpr};
use crate::parser::SyntaxError;
use crate::Span;
use std::collections::{BTreeMap, BTreeSet};

mod view;
pub(crate) use view::wrap_let_in_nodes;
use view::{apply_chrome, normalize_view_nodes};
/// Normalize all Contract vNext constructs in `file` in place.
/// Returns immediately with zero allocations when no vNext syntax was parsed.
pub(crate) fn normalize_file(file: &mut File) -> Result<(), SyntaxError> {
    let has_vnext_nodes =
        file.names.vnext.is_some() || file.components.iter().any(component_needs_normalization);
    if !has_vnext_nodes {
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

    // 2. Record declared `source` shapes so `resource` can infer omitted `as shape T`.
    for s in &file.sources {
        file.names
            .vnext_mut()
            .source_shapes
            .entry(s.name.clone())
            .or_insert_with(|| s.shape.clone());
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

    // 4. Resolve `style Child = Base with ...` inheritance into `file.styles`
    //    (for unparameterized constant styles) and into `param_styles`.
    resolve_style_inheritance(file)?;

    // Snapshot style & api metadata for component normalization.
    let vnext_snapshot = file.names.vnext().cloned().unwrap_or_default();
    let static_styles: BTreeMap<String, Vec<Attr>> = file
        .styles
        .iter()
        .map(|s| (s.name.clone(), s.attrs.clone()))
        .collect();

    // 5. Normalize each component: `api` calls, `resource` shape inference,
    //    `Outcome` `.ok`/`.err`/`is` lowering, local `fragment` expansion,
    //    `with style(...)` lexical propagation, `style=[...]` expansion,
    //    `@section`/`@grid`/`@sticky` on `list`, `chrome`, `a11y-merge`, `@empty`.
    for comp in &mut file.components {
        normalize_component(comp, &vnext_snapshot, &static_styles)?;
    }

    // Also normalize expressions inside top-level `assert` and `preview` blocks.
    if let Some(vn) = file.names.vnext.as_deref_mut() {
        let no_res = BTreeMap::new();
        let no_mut = BTreeSet::new();
        for a in &mut vn.asserts {
            rewrite_outcome_expr(&mut a.lhs, &no_res, &no_mut);
            if let Some(rhs) = &mut a.rhs {
                rewrite_outcome_expr(rhs, &no_res, &no_mut);
            }
        }
    }

    Ok(())
}

fn component_needs_normalization(c: &Component) -> bool {
    let has_sentinel_node = Node::walk(&c.view).any(|n| match n {
        Node::Element { tag, attrs, .. } => {
            tag == EMPTY_NODE_TAG
                || tag == WITH_STYLE_TAG
                || tag.starts_with(SECTION_TAG_PREFIX)
                || attrs
                    .iter()
                    .any(|a| a.name == STYLE_LIST_ATTR || a.name == "a11y-merge")
        }
        _ => false,
    });
    has_sentinel_node || !c.resources.is_empty() || !c.mutations.is_empty()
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
    for f in &mut file.fns {
        for p in &mut f.params {
            if let Some(t) = &mut p.ty {
                rewrite(t);
            }
        }
        rewrite(&mut f.ret);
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
    for f in &mut file.fns {
        rewrite_expr_vocabs(&mut f.body, vocabs);
    }
}

fn rewrite_expr_vocabs(e: &mut Expr, vocabs: &BTreeMap<String, crate::ast::vnext::EnumVocab>) {
    match e {
        Expr::Typed(inner, ty, _) => {
            rewrite_type_vocabs(ty, vocabs);
            rewrite_expr_vocabs(inner, vocabs);
        }
        Expr::Template(parts, _) => {
            for p in parts {
                if let TemplatePart::Expr(x) = p {
                    rewrite_expr_vocabs(x, vocabs);
                }
            }
        }
        Expr::Some(inner, _)
        | Expr::Unary(_, inner, _)
        | Expr::Member(inner, _, _)
        | Expr::NamedArg(_, inner, _)
        | Expr::ParseId { expr: inner, .. } => rewrite_expr_vocabs(inner, vocabs),
        Expr::List(xs, _) | Expr::Call(_, xs, _) | Expr::EnumVariant { args: xs, .. } => {
            for x in xs {
                rewrite_expr_vocabs(x, vocabs);
            }
        }
        Expr::Binary(_, a, b, _) => {
            rewrite_expr_vocabs(a, vocabs);
            rewrite_expr_vocabs(b, vocabs);
        }
        Expr::Ternary(a, b, c, _) => {
            rewrite_expr_vocabs(a, vocabs);
            rewrite_expr_vocabs(b, vocabs);
            rewrite_expr_vocabs(c, vocabs);
        }
        Expr::Match {
            subject,
            some,
            none,
            ..
        } => {
            rewrite_expr_vocabs(subject, vocabs);
            rewrite_expr_vocabs(some, vocabs);
            rewrite_expr_vocabs(none, vocabs);
        }
        Expr::EnumMatch { subject, arms, .. } => {
            rewrite_expr_vocabs(subject, vocabs);
            for arm in arms {
                rewrite_expr_vocabs(&mut arm.body, vocabs);
            }
        }
        Expr::Arrow { body, .. } => rewrite_expr_vocabs(body, vocabs),
        Expr::Let { value, body, .. } => {
            rewrite_expr_vocabs(value, vocabs);
            rewrite_expr_vocabs(body, vocabs);
        }
        Expr::Number(..) | Expr::Str(..) | Expr::Bool(..) | Expr::None(_) | Expr::Ident(..) => {}
    }
}

fn rewrite_stmts_vocabs(
    stmts: &mut [Stmt],
    vocabs: &BTreeMap<String, crate::ast::vnext::EnumVocab>,
) {
    for st in stmts {
        match st {
            Stmt::Assign { expr, .. } | Stmt::Let { expr, .. } => rewrite_expr_vocabs(expr, vocabs),
            Stmt::Command { args, .. } | Stmt::Send { args, .. } | Stmt::Call { args, .. } => {
                for a in args {
                    rewrite_expr_vocabs(a, vocabs);
                }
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
            _ => {}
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
            Node::Children { .. } => {}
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
        TypeExpr::Action(ps, _) => {
            for p in ps {
                rewrite_type_vocabs(p, vocabs);
            }
        }
        TypeExpr::Enum(..) | TypeExpr::Id(..) => {}
    }
}

fn resolve_style_inheritance(file: &mut File) -> Result<(), SyntaxError> {
    let Some(vn) = file.names.vnext.as_deref_mut() else {
        return Ok(());
    };
    if vn.param_styles.is_empty() {
        return Ok(());
    }
    let existing_static: BTreeMap<String, Vec<Attr>> = file
        .styles
        .iter()
        .map(|s| (s.name.clone(), s.attrs.clone()))
        .collect();
    let names: Vec<String> = vn.param_styles.keys().cloned().collect();
    let mut resolved: BTreeMap<String, ParamStyleDecl> = BTreeMap::new();
    for name in names {
        let mut stack = Vec::new();
        let decl = resolve_one_style(&name, &vn.param_styles, &existing_static, &mut stack)?;
        resolved.insert(name, decl);
    }
    vn.param_styles = resolved;

    // Promote unparameterized constant inherited styles into `file.styles` so
    // `class=Name` works seamlessly too!
    for decl in vn.param_styles.values() {
        if decl.params.is_empty()
            && decl
                .attrs
                .iter()
                .all(|a| matches!(a.value, Expr::Number(..) | Expr::Str(..) | Expr::Bool(..)))
            && !file.styles.iter().any(|s| s.name == decl.name)
        {
            file.styles.push(StyleDecl {
                name: decl.name.clone(),
                attrs: decl.attrs.clone(),
                span: decl.span,
            });
        }
    }
    Ok(())
}

fn resolve_one_style(
    name: &str,
    map: &BTreeMap<String, ParamStyleDecl>,
    static_styles: &BTreeMap<String, Vec<Attr>>,
    stack: &mut Vec<String>,
) -> Result<ParamStyleDecl, SyntaxError> {
    let decl = map.get(name).expect("key exists").clone();
    let Some(base_name) = &decl.base else {
        return Ok(decl);
    };
    if stack.iter().any(|s| s == name) {
        return Err(SyntaxError {
            id: "syntax-style-cycle",
            message: format!("style `{name}` inherits from itself in a cycle"),
            span: decl.span,
        });
    }
    stack.push(name.to_string());
    let base_attrs = if let Some(attrs) = static_styles.get(base_name.as_str()) {
        attrs.clone()
    } else if map.contains_key(base_name.as_str()) {
        let base_decl = resolve_one_style(base_name, map, static_styles, stack)?;
        base_decl.attrs
    } else {
        return Err(SyntaxError {
            id: "syntax-unknown-style",
            message: format!("style `{name}` extends unknown style `{base_name}`"),
            span: decl.span,
        });
    };
    stack.pop();
    let merged = merge_attrs(&base_attrs, &decl.attrs);
    Ok(ParamStyleDecl {
        base: None,
        attrs: merged,
        ..decl
    })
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
    static_styles: &BTreeMap<String, Vec<Attr>>,
) -> Result<(), SyntaxError> {
    // 1. Infer omitted `resource` shapes (`TypeExpr::Named("__infer__", _)`) from `source_shapes`.
    for r in &mut c.resources {
        if matches!(&r.shape, TypeExpr::Named(n, _) if n == "__infer__") {
            if let Some(inferred) = vnext.source_shapes.get(&r.source) {
                r.shape = inferred.clone();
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

    // 2. Lower `Outcome` projections (`.ok`, `.err`, `is Ok|Failed|Pending|Idle`)
    //    across derives, resources, actions, tasks, and views.
    let res_gates: BTreeMap<String, Option<Expr>> = c
        .resources
        .iter()
        .map(|r| (r.name.clone(), r.gate.clone()))
        .collect();
    let mut_names: BTreeSet<String> = c.mutations.iter().map(|m| m.name.clone()).collect();
    if !res_gates.is_empty() || !mut_names.is_empty() {
        for s in &mut c.states {
            rewrite_outcome_expr(&mut s.expr, &res_gates, &mut_names);
        }
        for d in &mut c.derives {
            rewrite_outcome_expr(&mut d.expr, &res_gates, &mut_names);
        }
        for r in &mut c.resources {
            for a in &mut r.args {
                rewrite_outcome_expr(a, &res_gates, &mut_names);
            }
            if let Some(g) = &mut r.gate {
                rewrite_outcome_expr(g, &res_gates, &mut_names);
            }
        }
        for a in &mut c.actions {
            rewrite_outcome_stmts(&mut a.body, &res_gates, &mut_names);
        }
        for t in &mut c.tasks {
            if let Some(g) = &mut t.gate {
                rewrite_outcome_expr(g, &res_gates, &mut_names);
            }
            if let Some(k) = &mut t.key {
                rewrite_outcome_expr(k, &res_gates, &mut_names);
            }
        }
        rewrite_outcome_nodes(&mut c.view, &res_gates, &mut_names);
    }

    // 3. Expand local `fragment` calls inside `c.view`.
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

    // 4. Expand `with style(...)`, `style=[...]`, `@empty`, `a11y-merge=true`,
    //    and `@section`/`@grid`/`@sticky`/`@rows`/`@loading`/`@error`/`@empty` on `list`.
    c.view = normalize_view_nodes(&c.view, &[], vnext, static_styles)?;

    // 5. Apply pure upward `chrome` preferences onto the component's root element.
    if let Some(chrome) = vnext.chrome.get(&c.name) {
        apply_chrome(&mut c.view, chrome, &c.name);
    }

    // 6. Rewrite any `Outcome` expressions introduced by fragment expansion.
    if !local_frags.is_empty() && (!res_gates.is_empty() || !mut_names.is_empty()) {
        rewrite_outcome_nodes(&mut c.view, &res_gates, &mut_names);
    }

    Ok(())
}

/// Rewrite `r.ok`, `r.err`, and synthetic `__outcome_is(r, "Ok"|"Failed"|"Pending"|"Idle")`.
fn rewrite_outcome_expr(
    e: &mut Expr,
    res_gates: &BTreeMap<String, Option<Expr>>,
    muts: &BTreeSet<String>,
) {
    match e {
        Expr::Member(obj, field, span) => {
            let sp = *span;
            if let Expr::Ident(name, nspan) = obj.as_ref() {
                let nspan = *nspan;
                if let Some(gate) = res_gates.get(name.as_str()) {
                    if field == "ok" {
                        let ready = resource_ok_cond(name, gate.as_ref(), nspan);
                        *e = Expr::Ternary(
                            Box::new(ready),
                            Box::new(Expr::Some(Box::new(Expr::Ident(name.clone(), nspan)), sp)),
                            Box::new(Expr::None(sp)),
                            sp,
                        );
                        return;
                    }
                    if field == "err" {
                        *e = Expr::Call(
                            "failure".into(),
                            vec![Expr::Ident(name.clone(), nspan)],
                            sp,
                        );
                        return;
                    }
                } else if muts.contains(name.as_str()) {
                    if field == "ok" {
                        *e = Expr::Ident(name.clone(), nspan);
                        return;
                    }
                    if field == "err" {
                        *e = Expr::Call(
                            "failure".into(),
                            vec![Expr::Ident(name.clone(), nspan)],
                            sp,
                        );
                        return;
                    }
                }
            }
            rewrite_outcome_expr(obj, res_gates, muts);
        }
        Expr::Call(fname, args, span) if fname == "__outcome_is" && args.len() == 2 => {
            let sp = *span;
            if let (Expr::Ident(name, nspan), Expr::Str(variant, _)) = (&args[0], &args[1]) {
                let nspan = *nspan;
                if let Some(gate) = res_gates.get(name.as_str()) {
                    *e = match variant.as_str() {
                        "Pending" => {
                            Expr::Call("pending".into(), vec![Expr::Ident(name.clone(), nspan)], sp)
                        }
                        "Failed" => {
                            Expr::Call("failed".into(), vec![Expr::Ident(name.clone(), nspan)], sp)
                        }
                        "Ok" => resource_ok_cond(name, gate.as_ref(), sp),
                        "Idle" => match gate {
                            Some(g) => Expr::Unary(crate::UnOp::Not, Box::new(g.clone()), sp),
                            None => Expr::Bool(false, sp),
                        },
                        _ => Expr::Bool(false, sp),
                    };
                    return;
                }
                if muts.contains(name.as_str()) {
                    let is_some = Expr::Match {
                        subject: Box::new(Expr::Ident(name.clone(), nspan)),
                        var: "__v".into(),
                        some: Box::new(Expr::Bool(true, sp)),
                        none: Box::new(Expr::Bool(false, sp)),
                        span: sp,
                    };
                    let not_pend = Expr::Unary(
                        crate::UnOp::Not,
                        Box::new(Expr::Call(
                            "pending".into(),
                            vec![Expr::Ident(name.clone(), nspan)],
                            sp,
                        )),
                        sp,
                    );
                    let not_fail = Expr::Unary(
                        crate::UnOp::Not,
                        Box::new(Expr::Call(
                            "failed".into(),
                            vec![Expr::Ident(name.clone(), nspan)],
                            sp,
                        )),
                        sp,
                    );
                    let settled = Expr::Binary(
                        crate::BinOp::And,
                        Box::new(not_pend),
                        Box::new(not_fail),
                        sp,
                    );
                    *e = match variant.as_str() {
                        "Pending" => {
                            Expr::Call("pending".into(), vec![Expr::Ident(name.clone(), nspan)], sp)
                        }
                        "Failed" => {
                            Expr::Call("failed".into(), vec![Expr::Ident(name.clone(), nspan)], sp)
                        }
                        "Ok" => Expr::Binary(
                            crate::BinOp::And,
                            Box::new(settled),
                            Box::new(is_some),
                            sp,
                        ),
                        "Idle" => Expr::Binary(
                            crate::BinOp::And,
                            Box::new(settled),
                            Box::new(Expr::Unary(crate::UnOp::Not, Box::new(is_some), sp)),
                            sp,
                        ),
                        _ => Expr::Bool(false, sp),
                    };
                    return;
                }
            }
            for a in args {
                rewrite_outcome_expr(a, res_gates, muts);
            }
        }
        Expr::Call(_, args, _) | Expr::List(args, _) | Expr::EnumVariant { args, .. } => {
            for a in args {
                rewrite_outcome_expr(a, res_gates, muts);
            }
        }
        Expr::Template(parts, _) => {
            for p in parts {
                if let TemplatePart::Expr(inner) = p {
                    rewrite_outcome_expr(inner, res_gates, muts);
                }
            }
        }
        Expr::Some(inner, _)
        | Expr::Unary(_, inner, _)
        | Expr::NamedArg(_, inner, _)
        | Expr::ParseId { expr: inner, .. }
        | Expr::Typed(inner, _, _)
        | Expr::Arrow { body: inner, .. } => rewrite_outcome_expr(inner, res_gates, muts),
        Expr::Binary(_, a, b, _) => {
            rewrite_outcome_expr(a, res_gates, muts);
            rewrite_outcome_expr(b, res_gates, muts);
        }
        Expr::Ternary(c, a, b, _) => {
            rewrite_outcome_expr(c, res_gates, muts);
            rewrite_outcome_expr(a, res_gates, muts);
            rewrite_outcome_expr(b, res_gates, muts);
        }
        Expr::Match {
            subject,
            some,
            none,
            ..
        } => {
            rewrite_outcome_expr(subject, res_gates, muts);
            rewrite_outcome_expr(some, res_gates, muts);
            rewrite_outcome_expr(none, res_gates, muts);
        }
        Expr::EnumMatch { subject, arms, .. } => {
            rewrite_outcome_expr(subject, res_gates, muts);
            for arm in arms {
                rewrite_outcome_expr(&mut arm.body, res_gates, muts);
            }
        }
        Expr::Let { value, body, .. } => {
            rewrite_outcome_expr(value, res_gates, muts);
            rewrite_outcome_expr(body, res_gates, muts);
        }
        Expr::Number(..) | Expr::Str(..) | Expr::Bool(..) | Expr::None(_) | Expr::Ident(..) => {}
    }
}

fn resource_ok_cond(name: &str, gate: Option<&Expr>, sp: Span) -> Expr {
    let not_pend = Expr::Unary(
        crate::UnOp::Not,
        Box::new(Expr::Call(
            "pending".into(),
            vec![Expr::Ident(name.to_string(), sp)],
            sp,
        )),
        sp,
    );
    let not_fail = Expr::Unary(
        crate::UnOp::Not,
        Box::new(Expr::Call(
            "failed".into(),
            vec![Expr::Ident(name.to_string(), sp)],
            sp,
        )),
        sp,
    );
    let ready = Expr::Binary(
        crate::BinOp::And,
        Box::new(not_pend),
        Box::new(not_fail),
        sp,
    );
    match gate {
        Some(g) => Expr::Binary(crate::BinOp::And, Box::new(g.clone()), Box::new(ready), sp),
        None => ready,
    }
}

fn rewrite_outcome_stmts(
    stmts: &mut [Stmt],
    res_gates: &BTreeMap<String, Option<Expr>>,
    muts: &BTreeSet<String>,
) {
    for s in stmts {
        match s {
            Stmt::Let { expr, .. } | Stmt::Assign { expr, .. } => {
                rewrite_outcome_expr(expr, res_gates, muts);
            }
            Stmt::Command { args, .. } | Stmt::Send { args, .. } => {
                for a in args {
                    rewrite_outcome_expr(a, res_gates, muts);
                }
            }
            Stmt::If {
                cond,
                then,
                otherwise,
                ..
            } => {
                rewrite_outcome_expr(cond, res_gates, muts);
                rewrite_outcome_stmts(then, res_gates, muts);
                rewrite_outcome_stmts(otherwise, res_gates, muts);
            }
            Stmt::Match {
                subject,
                some,
                none,
                ..
            } => {
                rewrite_outcome_expr(subject, res_gates, muts);
                rewrite_outcome_stmts(&mut some.1, res_gates, muts);
                rewrite_outcome_stmts(none, res_gates, muts);
            }
            Stmt::Call { args, body, .. } => {
                for a in args {
                    rewrite_outcome_expr(a, res_gates, muts);
                }
                rewrite_outcome_stmts(body, res_gates, muts);
            }
            Stmt::Refresh { .. } => {}
        }
    }
}

fn rewrite_outcome_nodes(
    nodes: &mut [Node],
    res_gates: &BTreeMap<String, Option<Expr>>,
    muts: &BTreeSet<String>,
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
                    rewrite_outcome_expr(p, res_gates, muts);
                }
                for a in attrs {
                    rewrite_outcome_expr(&mut a.value, res_gates, muts);
                }
                rewrite_outcome_nodes(children, res_gates, muts);
            }
            Node::Use { args, children, .. } => {
                for a in args {
                    rewrite_outcome_expr(&mut a.value, res_gates, muts);
                }
                rewrite_outcome_nodes(children, res_gates, muts);
            }
            Node::When {
                cond,
                then,
                otherwise,
                ..
            } => {
                rewrite_outcome_expr(cond, res_gates, muts);
                rewrite_outcome_nodes(then, res_gates, muts);
                rewrite_outcome_nodes(otherwise, res_gates, muts);
            }
            Node::Each {
                list, key, body, ..
            } => {
                rewrite_outcome_expr(list, res_gates, muts);
                rewrite_outcome_expr(key, res_gates, muts);
                rewrite_outcome_nodes(body, res_gates, muts);
            }
            Node::Match {
                subject,
                some,
                none,
                ..
            } => {
                rewrite_outcome_expr(subject, res_gates, muts);
                rewrite_outcome_nodes(&mut some.1, res_gates, muts);
                rewrite_outcome_nodes(none, res_gates, muts);
            }
            Node::Children { .. } => {}
        }
    }
}

/// Expand component-local pure `fragment` calls with cycle rejection.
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
                ..
            } if frags.contains_key(tag.as_str()) => {
                let frag = &frags[tag.as_str()];
                if stack.iter().any(|s| s == tag) {
                    return Err(SyntaxError {
                        id: "syntax-fragment-cycle",
                        message: format!(
                            "fragment `{tag}` calls itself recursively: fragments are bounded and non-recursive"
                        ),
                        span: *span,
                    });
                }
                let bindings = bind_fragment_args(frag, positional, attrs, *span)?;
                let fill = expand_fragments(children, frags, stack)?;
                let mut body = splice_children(&frag.body, &fill);
                // Wrap bound fragment params as `Expr::Let` over the fragment's body.
                for (name, val, pspan) in bindings.into_iter().rev() {
                    wrap_let_in_nodes(&mut body, &name, &val, pspan);
                }
                stack.push(tag.clone());
                let expanded = expand_fragments(&body, frags, stack)?;
                stack.pop();
                out.extend(expanded);
            }
            Node::Use {
                name,
                args,
                children,
                span,
            } if frags.contains_key(name.as_str()) => {
                let frag = &frags[name.as_str()];
                if stack.iter().any(|s| s == name) {
                    return Err(SyntaxError {
                        id: "syntax-fragment-cycle",
                        message: format!(
                            "fragment `{name}` calls itself recursively: fragments are bounded and non-recursive"
                        ),
                        span: *span,
                    });
                }
                let bindings = bind_fragment_args(frag, &[], args, *span)?;
                let fill = expand_fragments(children, frags, stack)?;
                let mut body = splice_children(&frag.body, &fill);
                for (pname, val, pspan) in bindings.into_iter().rev() {
                    wrap_let_in_nodes(&mut body, &pname, &val, pspan);
                }
                stack.push(name.clone());
                let expanded = expand_fragments(&body, frags, stack)?;
                stack.pop();
                out.extend(expanded);
            }
            Node::Element {
                tag,
                positional,
                attrs,
                children,
                span,
                instance,
            } => {
                out.push(Node::Element {
                    tag: tag.clone(),
                    positional: positional.clone(),
                    attrs: attrs.clone(),
                    children: expand_fragments(children, frags, stack)?,
                    span: *span,
                    instance: *instance,
                });
            }
            Node::Use {
                name,
                args,
                children,
                span,
            } => {
                out.push(Node::Use {
                    name: name.clone(),
                    args: args.clone(),
                    children: expand_fragments(children, frags, stack)?,
                    span: *span,
                });
            }
            Node::When {
                tag,
                cond,
                then,
                otherwise,
                span,
            } => {
                out.push(Node::When {
                    tag: *tag,
                    cond: cond.clone(),
                    then: expand_fragments(then, frags, stack)?,
                    otherwise: expand_fragments(otherwise, frags, stack)?,
                    span: *span,
                });
            }
            Node::Each {
                tag,
                var,
                index,
                list,
                key,
                body,
                span,
            } => {
                out.push(Node::Each {
                    tag: *tag,
                    var: var.clone(),
                    index: index.clone(),
                    list: list.clone(),
                    key: key.clone(),
                    body: expand_fragments(body, frags, stack)?,
                    span: *span,
                });
            }
            Node::Match {
                tag,
                subject,
                some,
                none,
                span,
            } => {
                out.push(Node::Match {
                    tag: *tag,
                    subject: subject.clone(),
                    some: (some.0.clone(), expand_fragments(&some.1, frags, stack)?),
                    none: expand_fragments(none, frags, stack)?,
                    span: *span,
                });
            }
            Node::Children { span } => out.push(Node::Children { span: *span }),
        }
    }
    Ok(out)
}

fn bind_fragment_args(
    frag: &FragmentDecl,
    positional: &[Expr],
    attrs: &[Attr],
    span: Span,
) -> Result<Vec<(String, Expr, Span)>, SyntaxError> {
    let mut out = Vec::with_capacity(frag.params.len());
    for (idx, p) in frag.params.iter().enumerate() {
        let val = if let Some(a) = attrs.iter().find(|a| a.name == p.name) {
            a.value.clone()
        } else if let Some(pos) = positional.get(idx) {
            pos.clone()
        } else {
            return Err(SyntaxError {
                id: "syntax-missing-prop",
                message: format!("fragment `{}` needs `{}`", frag.name, p.name),
                span,
            });
        };
        let typed = match &p.ty {
            Some(ty) => Expr::Typed(Box::new(val), ty.clone(), span),
            None => val,
        };
        out.push((p.name.clone(), typed, p.span));
    }
    Ok(out)
}

fn splice_children(body: &[Node], fill: &[Node]) -> Vec<Node> {
    let mut out = Vec::new();
    for n in body {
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
                children: splice_children(children, fill),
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
                children: splice_children(children, fill),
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
                then: splice_children(then, fill),
                otherwise: splice_children(otherwise, fill),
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
                body: splice_children(body, fill),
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
                some: (some.0.clone(), splice_children(&some.1, fill)),
                none: splice_children(none, fill),
                span: *span,
            }),
        }
    }
    out
}
