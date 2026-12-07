//! Contract vNext type-checking rules (LLP 1218.000):
//! - Typed `action(T...)` & explicit `action()` prop/event verification
//! - Bounded scalar refinements (`where lo..hi`, `where !isEmpty`)
//! - Dev-only typed holes (`?`) reporting expected type and in-scope bindings
//! - Compile-time `assert` typechecking
//! - Source-resident `preview` typechecking

use crate::{
    check_injects, component, infer, routes, uses, ComponentTypes, Ref, Scope, Shapes, Sink, Ty,
    TypeError, Types,
};
use contract_syntax::ast::vnext::{RefinementKind, ScalarRefinement, TYPED_HOLE_IDENT};
use contract_syntax::{Attr, Component, Expr, File, Node, Span, Stmt, TemplatePart, TypeExpr};
use std::collections::{BTreeMap, BTreeSet};

impl Shapes {
    /// Resolve `action(T1, T2, ...)` or `action()` into `Ty::Action(Vec<Ty>)`.
    pub(crate) fn resolve_action_ty(&self, params: &[TypeExpr]) -> Result<Ty, TypeError> {
        let mut resolved = Vec::with_capacity(params.len());
        for p in params {
            resolved.push(self.resolve(p)?);
        }
        Ok(Ty::Action(resolved))
    }
}

/// Check child uses before the expanded root; return the boundary between
/// independent errors and errors substitution may have caused.
pub(crate) fn check_root(
    file: &File,
    types: &mut Types,
    expanded: &contract_syntax::Expanded,
    sink: &mut Sink,
) -> usize {
    for (c, ct) in file.components.iter().zip(&types.components).skip(1) {
        uses::check_uses(&c.view, &types.component_scope(c, ct), types, file, sink);
    }
    let independent = sink.errors.len();
    types.components[0] =
        component::check_component(&expanded.root, types, Some(&expanded.owners), sink);
    // @ref LLP 1048.000 D2 — each route's `pages=` source, in the root's seam.
    for row in file.routes.iter().flat_map(|r| &r.rows) {
        for field in row.fields.iter().filter(|f| f.name == "pages") {
            sink.keep_unit(routes::pages_source(row, field, &mut types.components[0]));
        }
    }
    let scope = types.component_scope(&expanded.root, &types.components[0]);
    routes::check_route_guards(file, &scope, types, sink);
    let root = &file.components[0];
    uses::check_uses(&root.view, &scope, types, file, sink);
    for b in &root.provides {
        sink.keep(infer(&b.expr, &scope, &types.shapes));
    }
    sink.keep_unit(check_injects(
        &root.view,
        &root.provides,
        &scope,
        types,
        file,
    ));
    independent
}

/// Run all Contract vNext type checks on `file`.
/// Returns immediately with zero allocations when no vNext constructs are present.
pub(crate) fn check_file(
    file: &File,
    types: &Types,
    expanded: &contract_syntax::Expanded,
    sink: &mut Sink,
) {
    let has_typed_action_prop = file.components.iter().any(|c| {
        c.props
            .iter()
            .any(|p| matches!(p.ty, Some(TypeExpr::Action(..))))
    });
    if file.names.vnext().is_none() && !has_typed_action_prop {
        return;
    }

    // 1. Typed `action(T...)` and explicit `action()` verification.
    if has_typed_action_prop {
        check_typed_action_props(file, types, expanded, sink);
    }

    // 2. Bounded scalar refinements (`where lo..hi`, `where !isEmpty`).
    if let Some(vn) = file.names.vnext() {
        if !vn.refinements.is_empty() {
            check_refinements(file, &vn.refinements, sink);
        }

        // 3. Compile-time `assert` typechecking.
        if !vn.asserts.is_empty() {
            check_asserts(file, types, sink);
        }

        // 4. Source-resident `preview` typechecking.
        if !vn.previews.is_empty() {
            check_previews(file, types, sink);
        }

        // 5. Dev-only typed holes `?` diagnostics without cascade.
        if !vn.holes.is_empty() {
            report_typed_holes(file, types, expanded, &vn.holes, sink);
        }
    }
}

/// Verify typed `action(T...)` and explicit zero-arity `action()` props both
/// at every `Node::Use` call site and at call sites inside the declaring component.
fn check_typed_action_props(
    file: &File,
    types: &Types,
    expanded: &contract_syntax::Expanded,
    sink: &mut Sink,
) {
    // 1a. Check every `Node::Use` argument passed to a `TypeExpr::Action` prop.
    for (ci, c) in file.components.iter().enumerate() {
        let scope = if ci == 0 {
            types.component_scope(&expanded.root, &types.components[0])
        } else {
            types.component_scope(c, &types.components[ci])
        };
        walk_uses_for_typed_actions(&c.view, &scope, types, file, sink);
    }

    // 1b. Check internal calls inside each child component declaring a `TypeExpr::Action` prop.
    for (ci, c) in file.components.iter().enumerate() {
        let typed_props: BTreeMap<&str, Vec<Ty>> = c
            .props
            .iter()
            .filter_map(|p| {
                let TypeExpr::Action(ps, _) = p.ty.as_ref()? else {
                    return None;
                };
                let resolved: Vec<Ty> = ps
                    .iter()
                    .map(|t| types.shapes.resolve(t).unwrap_or(Ty::Unknown))
                    .collect();
                Some((p.name.as_str(), resolved))
            })
            .collect();
        if typed_props.is_empty() {
            continue;
        }
        let scope = types.component_scope(c, &types.components[ci]);
        check_child_action_calls_in_view(&c.view, &typed_props, &scope, &types.shapes, sink);
        for action in &c.actions {
            let mut ascope = scope.clone();
            let locals: Vec<_> = action
                .params
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    let ty =
                        p.ty.as_ref()
                            .and_then(|t| types.shapes.resolve(t).ok())
                            .unwrap_or(Ty::Unknown);
                    (p.name.clone(), Ref::Local(i as u32), ty)
                })
                .collect();
            ascope.push(locals);
            check_child_action_calls_in_stmts(
                &action.body,
                &typed_props,
                &ascope,
                &types.shapes,
                sink,
            );
        }
    }
}

fn walk_uses_for_typed_actions(
    nodes: &[Node],
    scope: &Scope,
    types: &Types,
    file: &File,
    sink: &mut Sink,
) {
    for n in nodes {
        match n {
            Node::Use {
                name,
                args,
                children,
                ..
            } => {
                walk_uses_for_typed_actions(children, scope, types, file, sink);
                let Some(target_c) = file.components.iter().find(|c| &c.name == name) else {
                    continue;
                };
                for p in &target_c.props {
                    let Some(TypeExpr::Action(expected_exprs, _)) = &p.ty else {
                        continue;
                    };
                    let Some(arg) = args.iter().find(|a| a.name == p.name) else {
                        continue;
                    };
                    let Ok(Ty::Action(expected)) = types.shapes.resolve_action_ty(expected_exprs)
                    else {
                        continue;
                    };
                    let Ok(actual_ty) = infer(&arg.value, scope, &types.shapes) else {
                        continue;
                    };
                    let Ty::Action(actual) = actual_ty else {
                        sink.push(TypeError {
                            id: "type-action-signature",
                            message: format!(
                                "prop `{}` expects `{}`, given `{actual_ty}`",
                                p.name,
                                Ty::Action(expected)
                            ),
                            span: arg.span,
                        });
                        continue;
                    };
                    // Legacy bare `action` prop passed through an outer component has empty params
                    // and is not marked zero-arity; allow it unless the outer prop was explicit `action()`.
                    let is_untyped_outer_prop = match &arg.value {
                        Expr::Ident(id, _) => {
                            actual.is_empty()
                                && matches!(scope.lookup(id), Some((Ref::Prop(_), _)))
                                && !file.names.vnext().is_some_and(|v| {
                                    v.action_zero_arity.iter().any(|(_, pn)| pn == id)
                                })
                        }
                        _ => false,
                    };
                    if is_untyped_outer_prop {
                        continue;
                    }
                    if actual.len() != expected.len()
                        || !expected
                            .iter()
                            .zip(&actual)
                            .all(|(e, a)| e.unify(a).is_some())
                    {
                        sink.push(TypeError {
                            id: "type-action-signature",
                            message: format!(
                                "prop `{}` expects `{}`, given `{}`",
                                p.name,
                                Ty::Action(expected),
                                Ty::Action(actual)
                            ),
                            span: arg.span,
                        });
                    }
                }
            }
            Node::Element { children, .. } => {
                walk_uses_for_typed_actions(children, scope, types, file, sink);
            }
            Node::When {
                then, otherwise, ..
            } => {
                walk_uses_for_typed_actions(then, scope, types, file, sink);
                walk_uses_for_typed_actions(otherwise, scope, types, file, sink);
            }
            Node::Each {
                var,
                index,
                list,
                body,
                ..
            } => {
                let mut inner = scope.clone();
                let item_ty = infer(list, scope, &types.shapes)
                    .ok()
                    .and_then(|t| match t {
                        Ty::List(inner) | Ty::BoundedList(inner, _) => Some(*inner),
                        _ => None,
                    })
                    .unwrap_or(Ty::Unknown);
                let mut bindings = vec![(var.clone(), Ref::Local(0), item_ty)];
                if let Some(idx) = index {
                    bindings.push((idx.clone(), Ref::Local(1), Ty::Number));
                }
                inner.push(bindings);
                walk_uses_for_typed_actions(body, &inner, types, file, sink);
            }
            Node::Match {
                subject,
                some,
                none,
                ..
            } => {
                let mut inner = scope.clone();
                let val_ty = infer(subject, scope, &types.shapes)
                    .ok()
                    .and_then(|t| match t {
                        Ty::Option(inner) => Some(*inner),
                        _ => None,
                    })
                    .unwrap_or(Ty::Unknown);
                inner.push(vec![(some.0.clone(), Ref::Local(0), val_ty)]);
                walk_uses_for_typed_actions(&some.1, &inner, types, file, sink);
                walk_uses_for_typed_actions(none, scope, types, file, sink);
            }
            Node::Children { .. } => {}
        }
    }
}

fn check_child_action_calls_in_view(
    nodes: &[Node],
    typed_props: &BTreeMap<&str, Vec<Ty>>,
    scope: &Scope,
    shapes: &Shapes,
    sink: &mut Sink,
) {
    for n in nodes {
        match n {
            Node::Element {
                attrs, children, ..
            } => {
                for a in attrs {
                    check_handler_expr(&a.name, &a.value, typed_props, scope, shapes, sink);
                }
                check_child_action_calls_in_view(children, typed_props, scope, shapes, sink);
            }
            Node::Use { children, .. } => {
                check_child_action_calls_in_view(children, typed_props, scope, shapes, sink);
            }
            Node::When {
                then, otherwise, ..
            } => {
                check_child_action_calls_in_view(then, typed_props, scope, shapes, sink);
                check_child_action_calls_in_view(otherwise, typed_props, scope, shapes, sink);
            }
            Node::Each {
                var,
                index,
                list,
                body,
                ..
            } => {
                let mut inner = scope.clone();
                let item_ty = infer(list, scope, shapes)
                    .ok()
                    .and_then(|t| match t {
                        Ty::List(i) | Ty::BoundedList(i, _) => Some(*i),
                        _ => None,
                    })
                    .unwrap_or(Ty::Unknown);
                let mut binds = vec![(var.clone(), Ref::Local(0), item_ty)];
                if let Some(idx) = index {
                    binds.push((idx.clone(), Ref::Local(1), Ty::Number));
                }
                inner.push(binds);
                check_child_action_calls_in_view(body, typed_props, &inner, shapes, sink);
            }
            Node::Match {
                subject,
                some,
                none,
                ..
            } => {
                let mut inner = scope.clone();
                let val_ty = infer(subject, scope, shapes)
                    .ok()
                    .and_then(|t| match t {
                        Ty::Option(i) => Some(*i),
                        _ => None,
                    })
                    .unwrap_or(Ty::Unknown);
                inner.push(vec![(some.0.clone(), Ref::Local(0), val_ty)]);
                check_child_action_calls_in_view(&some.1, typed_props, &inner, shapes, sink);
                check_child_action_calls_in_view(none, typed_props, scope, shapes, sink);
            }
            Node::Children { .. } => {}
        }
    }
}

fn check_handler_expr(
    attr: &str,
    expr: &Expr,
    typed_props: &BTreeMap<&str, Vec<Ty>>,
    scope: &Scope,
    shapes: &Shapes,
    sink: &mut Sink,
) {
    let Expr::Call(name, args, span) = expr else {
        return;
    };
    let Some(expected) = typed_props.get(name.as_str()) else {
        return;
    };
    let payload_arity: usize = match attr {
        "input" | "change" | "submit" | "keydown" | "keyup" | "select" => 1,
        _ => 0,
    };
    let total = args.len() + payload_arity;
    if total != expected.len() && args.len() != expected.len() {
        sink.push(TypeError {
            id: "type-action-signature",
            message: format!(
                "`{name}` is declared `{}`, but called with {} argument(s)",
                Ty::Action(expected.clone()),
                args.len()
            ),
            span: *span,
        });
        return;
    }
    for (i, (arg, want)) in args.iter().zip(expected).enumerate() {
        if let Ok(got) = infer(arg, scope, shapes) {
            if want.unify(&got).is_none() {
                sink.push(TypeError {
                    id: "type-action-signature",
                    message: format!(
                        "argument {} of `{name}` expects `{want}`, given `{got}`",
                        i + 1
                    ),
                    span: arg.span(),
                });
            }
        }
    }
}

fn check_child_action_calls_in_stmts(
    stmts: &[Stmt],
    typed_props: &BTreeMap<&str, Vec<Ty>>,
    scope: &Scope,
    shapes: &Shapes,
    sink: &mut Sink,
) {
    for stmt in stmts {
        match stmt {
            Stmt::Command { name, args, span } => {
                if let Some(expected) = typed_props.get(name.as_str()) {
                    if args.len() != expected.len() {
                        sink.push(TypeError {
                            id: "type-action-signature",
                            message: format!(
                                "`{name}` is declared `{}`, but called with {} argument(s)",
                                Ty::Action(expected.clone()),
                                args.len()
                            ),
                            span: *span,
                        });
                    } else {
                        for (i, (arg, want)) in args.iter().zip(expected).enumerate() {
                            if let Ok(got) = infer(arg, scope, shapes) {
                                if want.unify(&got).is_none() {
                                    sink.push(TypeError {
                                        id: "type-action-signature",
                                        message: format!(
                                            "argument {} of `{name}` expects `{want}`, given `{got}`",
                                            i + 1
                                        ),
                                        span: arg.span(),
                                    });
                                }
                            }
                        }
                    }
                }
            }
            Stmt::If {
                then, otherwise, ..
            } => {
                check_child_action_calls_in_stmts(then, typed_props, scope, shapes, sink);
                check_child_action_calls_in_stmts(otherwise, typed_props, scope, shapes, sink);
            }
            Stmt::Match { some, none, .. } => {
                check_child_action_calls_in_stmts(&some.1, typed_props, scope, shapes, sink);
                check_child_action_calls_in_stmts(none, typed_props, scope, shapes, sink);
            }
            _ => {}
        }
    }
}

/// Check bounded scalar refinements (`where lo..hi` and `where !isEmpty`) against
/// shape constructors, state initializers, prop defaults, and component call sites.
fn check_refinements(file: &File, refinements: &[ScalarRefinement], sink: &mut Sink) {
    let by_key: BTreeMap<(&str, &str), &ScalarRefinement> = refinements
        .iter()
        .map(|r| ((r.owner.as_str(), r.field.as_str()), r))
        .collect();

    // Check prop defaults against component refinements.
    if let Some(vn) = file.names.vnext() {
        for ((comp, prop), def_expr) in &vn.prop_defaults {
            if let Some(r) = by_key.get(&(comp.as_str(), prop.as_str())) {
                check_expr_against_refinement(def_expr, r, sink);
            }
        }
    }

    // Check every `fn`, `assert`, and `component`.
    for f in &file.fns {
        walk_expr_refinements(&f.body, &by_key, sink);
    }
    if let Some(vn) = file.names.vnext() {
        for a in &vn.asserts {
            walk_expr_refinements(&a.lhs, &by_key, sink);
            if let Some(r) = &a.rhs {
                walk_expr_refinements(r, &by_key, sink);
            }
        }
    }
    for c in &file.components {
        for st in &c.states {
            if let Some(r) = by_key.get(&(c.name.as_str(), st.name.as_str())) {
                check_expr_against_refinement(&st.expr, r, sink);
            }
            walk_expr_refinements(&st.expr, &by_key, sink);
        }
        for d in &c.derives {
            walk_expr_refinements(&d.expr, &by_key, sink);
        }
        for a in &c.actions {
            walk_stmts_refinements(&a.body, &c.name, &by_key, sink);
        }
        walk_nodes_refinements(&c.view, &by_key, sink);
    }
}

fn check_expr_against_refinement(expr: &Expr, r: &ScalarRefinement, sink: &mut Sink) {
    let inner = match expr {
        Expr::Typed(e, _, _) => e.as_ref(),
        other => other,
    };
    match (&r.kind, inner) {
        (RefinementKind::Range { min, max }, Expr::Number(n, span)) => {
            if *n < *min || *n > *max {
                sink.push(TypeError {
                    id: "type-refinement-violated",
                    message: format!(
                        "`{}.{}` requires `{min}..{max}`, given `{n}`",
                        r.owner, r.field
                    ),
                    span: *span,
                });
            }
        }
        (
            RefinementKind::Range { min, max },
            Expr::Unary(contract_syntax::UnOp::Neg, boxed, span),
        ) => {
            if let Expr::Number(n, _) = boxed.as_ref() {
                let val = -*n;
                if val < *min || val > *max {
                    sink.push(TypeError {
                        id: "type-refinement-violated",
                        message: format!(
                            "`{}.{}` requires `{min}..{max}`, given `{val}`",
                            r.owner, r.field
                        ),
                        span: *span,
                    });
                }
            }
        }
        (RefinementKind::NonEmpty, Expr::Str(s, span)) => {
            if s.is_empty() {
                sink.push(TypeError {
                    id: "type-refinement-violated",
                    message: format!(
                        "`{}.{}` requires `!isEmpty`, given empty string `\"\"`",
                        r.owner, r.field
                    ),
                    span: *span,
                });
            }
        }
        _ => {}
    }
}

fn walk_expr_refinements(
    expr: &Expr,
    by_key: &BTreeMap<(&str, &str), &ScalarRefinement>,
    sink: &mut Sink,
) {
    for sub in expr.walk() {
        if let Expr::Call(name, args, _) = sub {
            for arg in args {
                if let Expr::NamedArg(fname, val, _) = arg {
                    if let Some(r) = by_key.get(&(name.as_str(), fname.as_str())) {
                        check_expr_against_refinement(val, r, sink);
                    }
                }
            }
        }
    }
}

fn walk_stmts_refinements(
    stmts: &[Stmt],
    comp_name: &str,
    by_key: &BTreeMap<(&str, &str), &ScalarRefinement>,
    sink: &mut Sink,
) {
    for st in stmts {
        match st {
            Stmt::Assign { target, expr, .. } => {
                if let Some(r) = by_key.get(&(comp_name, target.as_str())) {
                    check_expr_against_refinement(expr, r, sink);
                }
                walk_expr_refinements(expr, by_key, sink);
            }
            Stmt::Let { expr, .. } => walk_expr_refinements(expr, by_key, sink),
            Stmt::Command { args, .. } | Stmt::Send { args, .. } => {
                for a in args {
                    walk_expr_refinements(a, by_key, sink);
                }
            }
            Stmt::If {
                cond,
                then,
                otherwise,
                ..
            } => {
                walk_expr_refinements(cond, by_key, sink);
                walk_stmts_refinements(then, comp_name, by_key, sink);
                walk_stmts_refinements(otherwise, comp_name, by_key, sink);
            }
            Stmt::Match {
                subject,
                some,
                none,
                ..
            } => {
                walk_expr_refinements(subject, by_key, sink);
                walk_stmts_refinements(&some.1, comp_name, by_key, sink);
                walk_stmts_refinements(none, comp_name, by_key, sink);
            }
            _ => {}
        }
    }
}

fn walk_nodes_refinements(
    nodes: &[Node],
    by_key: &BTreeMap<(&str, &str), &ScalarRefinement>,
    sink: &mut Sink,
) {
    for node in Node::walk(nodes) {
        match node {
            Node::Use { name, args, .. } => {
                for a in args {
                    if let Some(r) = by_key.get(&(name.as_str(), a.name.as_str())) {
                        check_expr_against_refinement(&a.value, r, sink);
                    }
                    walk_expr_refinements(&a.value, by_key, sink);
                }
            }
            Node::Element {
                positional, attrs, ..
            } => {
                for p in positional {
                    walk_expr_refinements(p, by_key, sink);
                }
                for a in attrs {
                    walk_expr_refinements(&a.value, by_key, sink);
                }
            }
            Node::When { cond, .. } => walk_expr_refinements(cond, by_key, sink),
            Node::Each { list, key, .. } => {
                walk_expr_refinements(list, by_key, sink);
                walk_expr_refinements(key, by_key, sink);
            }
            Node::Match { subject, .. } => walk_expr_refinements(subject, by_key, sink),
            Node::Children { .. } => {}
        }
    }
}

/// Typecheck top-level pure `assert` declarations.
fn check_asserts(file: &File, types: &Types, sink: &mut Sink) {
    let scope = Scope::default();
    for a in file.asserts() {
        let tl = match infer(&a.lhs, &scope, &types.shapes) {
            Ok(t) => t,
            Err(e) => {
                sink.push(e);
                continue;
            }
        };
        if let Some(rhs) = &a.rhs {
            let tr = match infer(rhs, &scope, &types.shapes) {
                Ok(t) => t,
                Err(e) => {
                    sink.push(e);
                    continue;
                }
            };
            if tl.unify(&tr).is_none() {
                sink.push(TypeError {
                    id: "type-assert-mismatch",
                    message: format!("cannot assert `{tl}` === `{tr}`: sides have different types"),
                    span: a.span,
                });
            }
        } else if tl != Ty::Bool && tl != Ty::Unknown {
            sink.push(TypeError {
                id: "type-assert-mismatch",
                message: format!("`assert` expects a `bool`, given `{tl}`"),
                span: a.span,
            });
        }
    }
}

/// Typecheck top-level `preview "..." (...)` blocks against declared components and props.
fn check_previews(file: &File, types: &Types, sink: &mut Sink) {
    let scope = Scope::default();
    for p in file.previews() {
        for opt in &p.options {
            sink.keep(infer(&opt.value, &scope, &types.shapes));
        }
        check_preview_nodes(&p.body, &scope, types, file, sink);
    }
}

fn check_preview_nodes(nodes: &[Node], scope: &Scope, types: &Types, file: &File, sink: &mut Sink) {
    for n in nodes {
        match n {
            Node::Use {
                name,
                args,
                children,
                span,
            } => {
                check_preview_nodes(children, scope, types, file, sink);
                let Some(ci) = file.components.iter().position(|c| &c.name == name) else {
                    sink.push(TypeError {
                        id: "type-preview-unknown-component",
                        message: file.unknown_component_message(name),
                        span: *span,
                    });
                    continue;
                };
                let target_c = &file.components[ci];
                let target_t = &types.components[ci];
                for (i, prop) in target_c.props.iter().enumerate() {
                    let Some(arg) = args.iter().find(|a| a.name == prop.name) else {
                        if file.prop_default(&target_c.name, &prop.name).is_some()
                            || matches!(target_t.props[i], Ty::Action(_))
                        {
                            continue;
                        }
                        sink.push(TypeError {
                            id: "type-preview-prop",
                            message: format!(
                                "preview of `{name}` is missing required prop `{}`",
                                prop.name
                            ),
                            span: *span,
                        });
                        continue;
                    };
                    if matches!(target_t.props[i], Ty::Action(_)) {
                        continue;
                    }
                    match infer(&arg.value, scope, &types.shapes) {
                        Ok(got) => {
                            if !crate::checks::accepts_expr(
                                &target_t.props[i],
                                &arg.value,
                                &got,
                                scope,
                                &types.shapes,
                            ) {
                                sink.push(TypeError {
                                    id: "type-preview-prop",
                                    message: format!(
                                        "preview prop `{}` expects `{}`, given `{got}`",
                                        prop.name, target_t.props[i]
                                    ),
                                    span: arg.span,
                                });
                            }
                        }
                        Err(e) => sink.push(e),
                    }
                }
            }
            Node::Element {
                positional,
                attrs,
                children,
                ..
            } => {
                for e in positional {
                    sink.keep(infer(e, scope, &types.shapes));
                }
                for a in attrs {
                    sink.keep(infer(&a.value, scope, &types.shapes));
                }
                check_preview_nodes(children, scope, types, file, sink);
            }
            Node::When {
                cond,
                then,
                otherwise,
                ..
            } => {
                sink.keep(infer(cond, scope, &types.shapes));
                check_preview_nodes(then, scope, types, file, sink);
                check_preview_nodes(otherwise, scope, types, file, sink);
            }
            Node::Each { list, body, .. } => {
                sink.keep(infer(list, scope, &types.shapes));
                check_preview_nodes(body, scope, types, file, sink);
            }
            Node::Match {
                subject,
                some,
                none,
                ..
            } => {
                sink.keep(infer(subject, scope, &types.shapes));
                check_preview_nodes(&some.1, scope, types, file, sink);
                check_preview_nodes(none, scope, types, file, sink);
            }
            Node::Children { .. } => {}
        }
    }
}

/// Report dev-only typed holes (`?`) with expected type and in-scope bindings,
/// suppressing secondary cascade diagnostics on hole spans.
fn report_typed_holes(
    file: &File,
    types: &Types,
    expanded: &contract_syntax::Expanded,
    holes: &[Span],
    sink: &mut Sink,
) {
    let hole_set: BTreeSet<Span> = holes.iter().copied().collect();
    sink.errors.retain(|e| {
        !(hole_set.contains(&e.span)
            && matches!(
                e.id,
                "type-cannot-infer"
                    | "type-condition"
                    | "type-template-part"
                    | "type-operand"
                    | "type-prop"
            ))
    });

    for &hole_span in holes {
        let (expected, in_scope) = describe_hole(file, types, expanded, hole_span);
        let scope_str = if in_scope.is_empty() {
            "(none)".to_string()
        } else {
            in_scope
                .into_iter()
                .map(|(n, t)| format!("{n}: {t}"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        sink.push(TypeError {
            id: "type-hole",
            message: format!("typed hole `?`: expected `{expected}`; in scope: {scope_str}"),
            span: hole_span,
        });
    }
}

fn describe_hole(
    file: &File,
    types: &Types,
    expanded: &contract_syntax::Expanded,
    hole_span: Span,
) -> (String, Vec<(String, Ty)>) {
    // Check top-level `fn`s.
    for f in &file.fns {
        if expr_contains_hole(&f.body, hole_span) {
            let ret = types
                .shapes
                .resolve(&f.ret)
                .map(|t| t.to_string())
                .unwrap_or_else(|_| "?".into());
            let expected = infer_expected_in_expr(&f.body, hole_span, Some(&ret), &types.shapes)
                .unwrap_or(ret);
            let binds = f
                .params
                .iter()
                .filter_map(|p| {
                    let ty = types.shapes.resolve(p.ty.as_ref()?).ok()?;
                    Some((p.name.clone(), ty))
                })
                .collect();
            return (expected, binds);
        }
    }

    // Check components.
    for (ci, c) in file.components.iter().enumerate() {
        let ct = if ci == 0 {
            &types.components[0]
        } else {
            &types.components[ci]
        };
        let comp_for_scope = if ci == 0 { &expanded.root } else { c };
        let base_binds = collect_component_bindings(comp_for_scope, ct);

        for (si, st) in c.states.iter().enumerate() {
            if expr_contains_hole(&st.expr, hole_span) {
                let hint = ct.slots.get(si).map(|t| t.to_string());
                let expected =
                    infer_expected_in_expr(&st.expr, hole_span, hint.as_deref(), &types.shapes)
                        .or(hint)
                        .unwrap_or_else(|| "?".into());
                return (expected, base_binds);
            }
        }
        for (di, d) in c.derives.iter().enumerate() {
            if expr_contains_hole(&d.expr, hole_span) {
                let hint = ct.derives.get(di).map(|t| t.to_string());
                let expected =
                    infer_expected_in_expr(&d.expr, hole_span, hint.as_deref(), &types.shapes)
                        .or(hint)
                        .unwrap_or_else(|| "?".into());
                return (expected, base_binds);
            }
        }
        if let Some((expected, extra)) =
            find_hole_in_nodes(&c.view, hole_span, file, types, &types.shapes)
        {
            let mut binds = base_binds;
            binds.extend(extra);
            return (expected, binds);
        }
        for a in &c.actions {
            if let Some(expected) = find_hole_in_stmts(&a.body, hole_span, c, ct, &types.shapes) {
                let mut binds = base_binds;
                for p in &a.params {
                    if let Some(ty) = p.ty.as_ref().and_then(|t| types.shapes.resolve(t).ok()) {
                        binds.push((p.name.clone(), ty));
                    }
                }
                return (expected, binds);
            }
        }
    }

    ("?".into(), Vec::new())
}

fn collect_component_bindings(c: &Component, ct: &ComponentTypes) -> Vec<(String, Ty)> {
    let mut out = Vec::new();
    for (i, p) in c.props.iter().enumerate() {
        if let Some(ty) = ct.props.get(i) {
            out.push((p.name.clone(), ty.clone()));
        }
    }
    for (i, s) in c.states.iter().enumerate() {
        if !s.name.contains('#') {
            if let Some(ty) = ct.slots.get(i) {
                out.push((s.name.clone(), ty.clone()));
            }
        }
    }
    for (i, d) in c.derives.iter().enumerate() {
        if !d.name.contains('#') {
            if let Some(ty) = ct.derives.get(i) {
                out.push((d.name.clone(), ty.clone()));
            }
        }
    }
    for (i, r) in c.resources.iter().enumerate() {
        if !r.name.contains(['#', '@']) {
            if let Some(ty) = ct.resources.get(i) {
                out.push((r.name.clone(), ty.clone()));
            }
        }
    }
    out
}

fn expr_contains_hole(expr: &Expr, hole_span: Span) -> bool {
    expr.walk()
        .any(|e| matches!(e, Expr::Ident(name, sp) if name == TYPED_HOLE_IDENT && *sp == hole_span))
}

fn infer_expected_in_expr(
    expr: &Expr,
    hole_span: Span,
    fallback: Option<&str>,
    shapes: &Shapes,
) -> Option<String> {
    match expr {
        Expr::Ident(name, sp) if name == TYPED_HOLE_IDENT && *sp == hole_span => {
            fallback.map(String::from)
        }
        Expr::Typed(inner, ty, _) if expr_contains_hole(inner, hole_span) => {
            let resolved = shapes.resolve(ty).ok().map(|t| t.to_string());
            infer_expected_in_expr(inner, hole_span, resolved.as_deref().or(fallback), shapes)
        }
        Expr::Template(parts, _) => {
            for p in parts {
                if let TemplatePart::Expr(e) = p {
                    if expr_contains_hole(e, hole_span) {
                        return infer_expected_in_expr(e, hole_span, Some("string"), shapes);
                    }
                }
            }
            None
        }
        Expr::Ternary(c, t, f, _) => {
            if expr_contains_hole(c, hole_span) {
                return infer_expected_in_expr(c, hole_span, Some("bool"), shapes);
            }
            if expr_contains_hole(t, hole_span) {
                return infer_expected_in_expr(t, hole_span, fallback, shapes);
            }
            if expr_contains_hole(f, hole_span) {
                return infer_expected_in_expr(f, hole_span, fallback, shapes);
            }
            None
        }
        Expr::Binary(op, a, b, _) => {
            let op_hint = match op {
                contract_syntax::BinOp::Sub
                | contract_syntax::BinOp::Mul
                | contract_syntax::BinOp::Div
                | contract_syntax::BinOp::Rem => Some("number"),
                contract_syntax::BinOp::And | contract_syntax::BinOp::Or => Some("bool"),
                _ => fallback,
            };
            if expr_contains_hole(a, hole_span) {
                return infer_expected_in_expr(a, hole_span, op_hint, shapes);
            }
            if expr_contains_hole(b, hole_span) {
                return infer_expected_in_expr(b, hole_span, op_hint, shapes);
            }
            None
        }
        Expr::Unary(op, inner, _) if expr_contains_hole(inner, hole_span) => {
            let hint = match op {
                contract_syntax::UnOp::Neg => "number",
                contract_syntax::UnOp::Not => "bool",
            };
            infer_expected_in_expr(inner, hole_span, Some(hint), shapes)
        }
        _ => fallback.map(String::from),
    }
}

fn find_hole_in_nodes(
    nodes: &[Node],
    hole_span: Span,
    file: &File,
    types: &Types,
    shapes: &Shapes,
) -> Option<(String, Vec<(String, Ty)>)> {
    for n in nodes {
        match n {
            Node::Element {
                tag,
                positional,
                attrs,
                children,
                ..
            } => {
                for p in positional {
                    if expr_contains_hole(p, hole_span) {
                        let hint = if tag == "text" { "string" } else { "value" };
                        let exp = infer_expected_in_expr(p, hole_span, Some(hint), shapes)
                            .unwrap_or_else(|| hint.into());
                        return Some((exp, Vec::new()));
                    }
                }
                for a in attrs {
                    if expr_contains_hole(&a.value, hole_span) {
                        let hint = attr_hint(&a.name);
                        let exp = infer_expected_in_expr(&a.value, hole_span, Some(hint), shapes)
                            .unwrap_or_else(|| hint.into());
                        return Some((exp, Vec::new()));
                    }
                }
                if let Some(found) = find_hole_in_nodes(children, hole_span, file, types, shapes) {
                    return Some(found);
                }
            }
            Node::Use {
                name,
                args,
                children,
                ..
            } => {
                let target_idx = file.components.iter().position(|c| &c.name == name);
                for a in args {
                    if expr_contains_hole(&a.value, hole_span) {
                        let prop_ty = target_idx.and_then(|ci| {
                            let pi = file.components[ci]
                                .props
                                .iter()
                                .position(|p| p.name == a.name)?;
                            types
                                .components
                                .get(ci)?
                                .props
                                .get(pi)
                                .map(|t| t.to_string())
                        });
                        let exp =
                            infer_expected_in_expr(&a.value, hole_span, prop_ty.as_deref(), shapes)
                                .or(prop_ty)
                                .unwrap_or_else(|| "?".into());
                        return Some((exp, Vec::new()));
                    }
                }
                if let Some(found) = find_hole_in_nodes(children, hole_span, file, types, shapes) {
                    return Some(found);
                }
            }
            Node::When {
                cond,
                then,
                otherwise,
                ..
            } => {
                if expr_contains_hole(cond, hole_span) {
                    return Some(("bool".into(), Vec::new()));
                }
                if let Some(found) = find_hole_in_nodes(then, hole_span, file, types, shapes) {
                    return Some(found);
                }
                if let Some(found) = find_hole_in_nodes(otherwise, hole_span, file, types, shapes) {
                    return Some(found);
                }
            }
            Node::Each {
                var,
                list,
                key,
                body,
                ..
            } => {
                if expr_contains_hole(list, hole_span) {
                    return Some(("list<?>".into(), Vec::new()));
                }
                if expr_contains_hole(key, hole_span) {
                    return Some(("string | number".into(), vec![(var.clone(), Ty::Unknown)]));
                }
                if let Some((exp, mut extra)) =
                    find_hole_in_nodes(body, hole_span, file, types, shapes)
                {
                    extra.push((var.clone(), Ty::Unknown));
                    return Some((exp, extra));
                }
            }
            Node::Match {
                subject,
                some,
                none,
                ..
            } => {
                if expr_contains_hole(subject, hole_span) {
                    return Some(("option<?>".into(), Vec::new()));
                }
                if let Some((exp, mut extra)) =
                    find_hole_in_nodes(&some.1, hole_span, file, types, shapes)
                {
                    extra.push((some.0.clone(), Ty::Unknown));
                    return Some((exp, extra));
                }
                if let Some(found) = find_hole_in_nodes(none, hole_span, file, types, shapes) {
                    return Some(found);
                }
            }
            Node::Children { .. } => {}
        }
    }
    None
}

fn find_hole_in_stmts(
    stmts: &[Stmt],
    hole_span: Span,
    c: &Component,
    ct: &ComponentTypes,
    shapes: &Shapes,
) -> Option<String> {
    for st in stmts {
        match st {
            Stmt::Assign { target, expr, .. } if expr_contains_hole(expr, hole_span) => {
                let slot_ty = c
                    .states
                    .iter()
                    .position(|s| s.name == *target)
                    .and_then(|i| ct.slots.get(i))
                    .map(|t| t.to_string());
                return Some(
                    infer_expected_in_expr(expr, hole_span, slot_ty.as_deref(), shapes)
                        .or(slot_ty)
                        .unwrap_or_else(|| "?".into()),
                );
            }
            Stmt::If {
                cond,
                then,
                otherwise,
                ..
            } => {
                if expr_contains_hole(cond, hole_span) {
                    return Some("bool".into());
                }
                if let Some(e) = find_hole_in_stmts(then, hole_span, c, ct, shapes) {
                    return Some(e);
                }
                if let Some(e) = find_hole_in_stmts(otherwise, hole_span, c, ct, shapes) {
                    return Some(e);
                }
            }
            Stmt::Match { some, none, .. } => {
                if let Some(e) = find_hole_in_stmts(&some.1, hole_span, c, ct, shapes) {
                    return Some(e);
                }
                if let Some(e) = find_hole_in_stmts(none, hole_span, c, ct, shapes) {
                    return Some(e);
                }
            }
            _ => {}
        }
    }
    None
}

fn attr_hint(name: &str) -> &'static str {
    match name {
        "disabled" | "checked" | "hidden" | "autofocus" | "open" => "bool",
        "gap" | "padding" | "width" | "height" | "font-size" | "opacity" | "flex" => {
            "number | string"
        }
        "press" | "input" | "change" | "submit" => "action",
        _ => "string",
    }
}

#[allow(dead_code)]
fn _unused_attr_marker(_: &Attr) {}
