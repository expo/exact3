//! Declarative `routes` outlet expansion and visit-owned route resource helpers
//! (LLP 1209 D2, LLP 1212 D2).

use crate::ast::{
    Attr, BinOp, Expr, File, IdCarrier, Node, Placeholder, RouteDecl, RoutesDecl, TemplatePart,
    TypeExpr,
};
use crate::Span;
use std::collections::BTreeSet;

/// Internal route entry loop variable synthesized by declarative `outlet` expansion.
pub const ROUTE_ENTRY_VAR: &str = "@e";
/// Internal tab loop variable synthesized by declarative `outlet` expansion.
pub const ROUTE_TAB_VAR: &str = "@t";

/// Expand every `outlet` node in `view` using `file.routes`, returning `Some(view)`
/// when at least one `outlet` was expanded.
pub fn expand_outlets(file: &File, view: &[Node]) -> Option<Vec<Node>> {
    let routes = file.routes.as_ref()?;
    if !has_outlet(view) {
        return None;
    }
    let mut out = view.to_vec();
    rewrite_nodes(&mut out, file, routes).then_some(out)
}

fn has_outlet(nodes: &[Node]) -> bool {
    nodes.iter().any(|n| match n {
        Node::Element { tag, children, .. } => tag == "outlet" || has_outlet(children),
        node => node.child_lists().into_iter().any(has_outlet),
    })
}

fn rewrite_nodes(nodes: &mut [Node], file: &File, routes: &RoutesDecl) -> bool {
    let mut changed = false;
    for node in nodes.iter_mut() {
        if let Node::Element { tag, span, .. } = node {
            if tag == "outlet" {
                *node = build_outlet(file, routes, *span);
                changed = true;
                continue;
            }
        }
        for list in node.child_lists_mut() {
            changed |= rewrite_nodes(list, file, routes);
        }
    }
    changed
}

fn stack_key_expr(_file: &File, _routes: &RoutesDecl, span: Span) -> Expr {
    // @ref LLP 1209 D1/D2 — `replace` natively mints a fresh `VisitId` (`@e.id`)
    // when route, path parameter, or identity query changes, so `@e.id` alone is
    // the single screen-owner key with zero param-concatenation workaround.
    Expr::Member(
        Box::new(Expr::Ident(ROUTE_ENTRY_VAR.into(), span)),
        "id".into(),
        span,
    )
}

fn build_outlet(file: &File, routes: &RoutesDecl, span: Span) -> Node {
    let inner = build_outlet_inner(file, routes, span);
    if let Some(shell) = routes.fields.iter().find(|f| f.name == "shell") {
        if let Expr::Ident(shell_name, _) = &shell.value {
            return Node::Use {
                name: shell_name.clone(),
                args: Vec::new(),
                children: vec![inner],
                span,
            };
        }
    }
    inner
}

fn build_outlet_inner(file: &File, routes: &RoutesDecl, span: Span) -> Node {
    let tabbed = routes.rows.iter().any(|r| r.tab);
    let arms = build_route_arms(file, routes);
    let key = stack_key_expr(file, routes, span);
    if tabbed {
        let panel_id = Expr::Template(
            vec![
                TemplatePart::Text("panel-".into()),
                TemplatePart::Expr(Expr::Member(
                    Box::new(Expr::Ident(ROUTE_TAB_VAR.into(), span)),
                    "name".into(),
                    span,
                )),
            ],
            span,
        );
        let stack_each = Node::Each {
            tag: 0,
            var: ROUTE_ENTRY_VAR.into(),
            index: None,
            list: Expr::Member(
                Box::new(Expr::Ident(ROUTE_TAB_VAR.into(), span)),
                "stack".into(),
                span,
            ),
            key,
            body: arms,
            pat: None,
            span,
        };
        let panel = Node::Element {
            tag: "column".into(),
            positional: Vec::new(),
            attrs: vec![
                Attr {
                    name: "role".into(),
                    value: Expr::Str("tabpanel".into(), span),
                    span,
                    written: false,
                },
                Attr {
                    name: "id".into(),
                    value: panel_id,
                    span,
                    written: false,
                },
                Attr {
                    name: "position".into(),
                    value: Expr::Str("absolute".into(), span),
                    span,
                    written: false,
                },
                Attr {
                    name: "inset".into(),
                    value: Expr::Number(0.0, span),
                    span,
                    written: false,
                },
            ],
            children: vec![stack_each],
            span,
            instance: 0,
        };
        Node::Each {
            tag: 0,
            var: ROUTE_TAB_VAR.into(),
            index: None,
            list: Expr::Member(
                Box::new(Expr::Ident(routes.slot.clone(), span)),
                "tabs".into(),
                span,
            ),
            key: Expr::Member(
                Box::new(Expr::Ident(ROUTE_TAB_VAR.into(), span)),
                "name".into(),
                span,
            ),
            body: vec![panel],
            pat: None,
            span,
        }
    } else {
        Node::Each {
            tag: 0,
            var: ROUTE_ENTRY_VAR.into(),
            index: None,
            list: Expr::Call(
                "stack".into(),
                vec![Expr::Ident(routes.slot.clone(), span)],
                span,
            ),
            key,
            body: arms,
            pat: None,
            span,
        }
    }
}

fn build_route_arms(file: &File, routes: &RoutesDecl) -> Vec<Node> {
    let mut arms = Vec::new();
    for row in &routes.rows {
        let Some(comp_name) = &row.component else {
            continue;
        };
        let span = row.span;
        let args = route_component_args(file, row, comp_name);
        let cond = Expr::Binary(
            BinOp::Eq,
            Box::new(Expr::Member(
                Box::new(Expr::Ident(ROUTE_ENTRY_VAR.into(), span)),
                "name".into(),
                span,
            )),
            Box::new(Expr::Str(row.name.clone(), span)),
            span,
        );
        arms.push(Node::When {
            tag: 0,
            cond,
            then: vec![Node::Use {
                name: comp_name.clone(),
                args,
                children: Vec::new(),
                span,
            }],
            otherwise: Vec::new(),
            span,
        });
    }
    arms
}

fn decode_typed_route_value(
    raw: Expr,
    kind: &crate::RouteParamKindAst,
    default_value: Option<&str>,
    prop_ty: Option<&crate::TypeExpr>,
    span: Span,
) -> Expr {
    use crate::{RouteParamKindAst, TypeExpr};
    let Some(prop_ty) = prop_ty else {
        return raw;
    };
    match (kind, prop_ty) {
        (RouteParamKindAst::SafeUint | RouteParamKindAst::SafeInt, TypeExpr::Named(t, _))
            if t == "number" =>
        {
            let fallback: f64 = default_value
                .and_then(|d| d.parse::<f64>().ok())
                .unwrap_or(0.0);
            let parsed = Expr::Call("parseNumber".into(), vec![raw], span);
            Expr::Match {
                subject: Box::new(parsed),
                var: "@n".into(),
                some: Box::new(Expr::Ident("@n".into(), span)),
                none: Box::new(Expr::Number(fallback, span)),
                span,
            }
        }
        (RouteParamKindAst::Bool, TypeExpr::Named(t, _)) if t == "bool" => {
            if default_value == Some("true") {
                Expr::Binary(
                    BinOp::Ne,
                    Box::new(raw),
                    Box::new(Expr::Str("false".into(), span)),
                    span,
                )
            } else {
                Expr::Binary(
                    BinOp::Eq,
                    Box::new(raw),
                    Box::new(Expr::Str("true".into(), span)),
                    span,
                )
            }
        }
        (_, TypeExpr::Named(t, _)) if t == "string" => {
            if let Some(def) = default_value {
                if !def.is_empty() {
                    let is_empty = Expr::Call("isEmpty".into(), vec![raw.clone()], span);
                    return Expr::Ternary(
                        Box::new(is_empty),
                        Box::new(Expr::Str(def.to_owned(), span)),
                        Box::new(raw),
                        span,
                    );
                }
            }
            raw
        }
        _ => raw,
    }
}

fn route_component_args(file: &File, row: &RouteDecl, comp_name: &str) -> Vec<Attr> {
    route_component_args_for_var(file, row, comp_name, ROUTE_ENTRY_VAR)
}

/// Build the route prop argument bindings for `comp_name` on `row`, reading
/// from the entry variable `entry_var` (either `@e` at the outlet or `@rv`
/// inside a visit-keyed route resource).
pub(super) fn route_component_args_for_var(
    file: &File,
    row: &RouteDecl,
    comp_name: &str,
    entry_var: &str,
) -> Vec<Attr> {
    let span = row.span;
    let Some(comp) = file.components.iter().find(|c| c.name == comp_name) else {
        return Vec::new();
    };
    let params: Vec<&str> = row
        .pattern
        .split('/')
        .filter_map(|s| s.strip_prefix(':'))
        .collect();
    let mut args = Vec::new();
    for prop in &comp.props {
        if params.contains(&prop.name.as_str()) {
            let raw = Expr::Member(
                Box::new(Expr::Member(
                    Box::new(Expr::Ident(entry_var.into(), span)),
                    "params".into(),
                    span,
                )),
                prop.name.clone(),
                span,
            );
            let val = if let Some(pp) = row.path_params.iter().find(|p| p.name == prop.name) {
                decode_typed_route_value(raw, &pp.kind, None, prop.ty.as_ref(), span)
            } else {
                raw
            };
            args.push(Attr {
                name: prop.name.clone(),
                value: val,
                span,
                written: false,
            });
        } else if let Some(qp) = row.query_params.iter().find(|q| q.name == prop.name) {
            let raw = Expr::Call(
                "searchParam".into(),
                vec![
                    Expr::Ident(entry_var.into(), span),
                    Expr::Str(qp.name.clone(), span),
                ],
                span,
            );
            let val = decode_typed_route_value(
                raw,
                &qp.kind,
                qp.default_value.as_deref(),
                prop.ty.as_ref(),
                span,
            );
            args.push(Attr {
                name: prop.name.clone(),
                value: val,
                span,
                written: false,
            });
        } else if prop.name == "url" {
            args.push(Attr {
                name: "url".into(),
                value: Expr::Member(
                    Box::new(Expr::Ident(entry_var.into(), span)),
                    "url".into(),
                    span,
                ),
                span,
                written: false,
            });
        } else if prop.name == "entry" {
            args.push(Attr {
                name: "entry".into(),
                value: Expr::Ident(entry_var.into(), span),
                span,
                written: false,
            });
        } else if prop.name == "visitId" {
            args.push(Attr {
                name: "visitId".into(),
                value: Expr::Template(
                    vec![TemplatePart::Expr(Expr::Member(
                        Box::new(Expr::Ident(entry_var.into(), span)),
                        "id".into(),
                        span,
                    ))],
                    span,
                ),
                span,
                written: false,
            });
        }
    }
    args
}

/// If `cond` is `<var>.name == "<route>"` for a synthesized outlet entry
/// variable (`@e` or `@e#N`), return `Some((route, var))`.
pub(super) fn route_arm_match(cond: &Expr) -> Option<(String, String)> {
    let check = |base: &Expr, field: &str, name: &str| {
        if field == "name" {
            if let Expr::Ident(var, _) = base {
                if var == ROUTE_ENTRY_VAR || var.starts_with(&format!("{ROUTE_ENTRY_VAR}#")) {
                    return Some((name.to_owned(), var.clone()));
                }
            }
        }
        None
    };
    match cond {
        Expr::Binary(BinOp::Eq, l, r, _) => {
            if let (Expr::Member(base, field, _), Expr::Str(name, _)) = (&**l, &**r) {
                return check(base, field, name);
            }
            if let (Expr::Str(name, _), Expr::Member(base, field, _)) = (&**l, &**r) {
                return check(base, field, name);
            }
            None
        }
        _ => None,
    }
}

/// List of all active `Entry` visits currently on route `route_name`.
pub(super) fn route_visits_expr(routes: &RoutesDecl, route_name: &str, span: Span) -> Expr {
    let tabbed = routes.rows.iter().any(|r| r.tab);
    let all_entries = if tabbed {
        let tabs = Expr::Member(
            Box::new(Expr::Ident(routes.slot.clone(), span)),
            "tabs".into(),
            span,
        );
        let map_stacks = Expr::Call(
            "map".into(),
            vec![
                tabs,
                Expr::Arrow {
                    params: vec!["@rt".into()],
                    param_pats: vec![None],
                    body: Box::new(Expr::Member(
                        Box::new(Expr::Ident("@rt".into(), span)),
                        "stack".into(),
                        span,
                    )),
                    span,
                },
            ],
            span,
        );
        Expr::Call("flat".into(), vec![map_stacks], span)
    } else {
        Expr::Call(
            "stack".into(),
            vec![Expr::Ident(routes.slot.clone(), span)],
            span,
        )
    };
    Expr::Call(
        "filter".into(),
        vec![
            all_entries,
            Expr::Arrow {
                params: vec!["@re".into()],
                param_pats: vec![None],
                body: Box::new(Expr::Binary(
                    BinOp::Eq,
                    Box::new(Expr::Member(
                        Box::new(Expr::Ident("@re".into(), span)),
                        "name".into(),
                        span,
                    )),
                    Box::new(Expr::Str(route_name.into(), span)),
                    span,
                )),
                span,
            },
        ],
        span,
    )
}

/// Lookup expression selecting the single visit-owned member from lifted
/// `each` resource `lifted_name` whose visit id matches `visit_id_expr`.
pub(super) fn route_resource_lookup_expr(
    visits: &Expr,
    lifted_name: &str,
    visit_id_expr: Expr,
    fallback: Expr,
    span: Span,
) -> Expr {
    let at_item = Expr::Call(
        "at".into(),
        vec![
            Expr::Ident(lifted_name.into(), span),
            Expr::Ident("@ri".into(), span),
        ],
        span,
    );
    let some_list = Expr::Match {
        subject: Box::new(at_item),
        var: "@val".into(),
        some: Box::new(Expr::List(vec![Expr::Ident("@val".into(), span)], span)),
        none: Box::new(Expr::List(Vec::new(), span)),
        span,
    };
    let eq_id = Expr::Binary(
        BinOp::Eq,
        Box::new(Expr::Member(
            Box::new(Expr::Ident("@rv".into(), span)),
            "id".into(),
            span,
        )),
        Box::new(visit_id_expr),
        span,
    );
    let mapped = Expr::Call(
        "map".into(),
        vec![
            visits.clone(),
            Expr::Arrow {
                params: vec!["@rv".into(), "@ri".into()],
                param_pats: vec![None, None],
                body: Box::new(Expr::Ternary(
                    Box::new(eq_id),
                    Box::new(some_list),
                    Box::new(Expr::List(Vec::new(), span)),
                    span,
                )),
                span,
            },
        ],
        span,
    );
    let flat = Expr::Call("flat".into(), vec![mapped], span);
    let first = Expr::Call("first".into(), vec![flat], span);
    Expr::Match {
        subject: Box::new(first),
        var: "@hit".into(),
        some: Box::new(Expr::Ident("@hit".into(), span)),
        none: Box::new(fallback),
        span,
    }
}

/// Construct the zero (or `else empty(...)` overridden) value expression for a
/// route-component resource shape.
pub(super) fn zero_expr_for_type(
    ty: &TypeExpr,
    placeholder: Option<&Placeholder>,
    file: &File,
    span: Span,
) -> Expr {
    let mut visiting = BTreeSet::new();
    let overrides: Vec<&Expr> = placeholder
        .filter(|p| p.source == "empty")
        .map(|p| p.args.iter().collect())
        .unwrap_or_default();
    build_zero_expr(ty, &overrides, file, span, &mut visiting)
}

fn build_zero_expr(
    ty: &TypeExpr,
    overrides: &[&Expr],
    file: &File,
    span: Span,
    visiting: &mut BTreeSet<String>,
) -> Expr {
    match ty {
        TypeExpr::Named(name, _) => match name.as_str() {
            "number" => Expr::Number(0.0, span),
            "string" => Expr::Str(String::new(), span),
            "bool" => Expr::Bool(false, span),
            other => {
                if let Some(shape) = file.shapes.iter().find(|s| s.name == other) {
                    if !visiting.insert(other.to_owned()) {
                        return Expr::Ident("?".into(), span);
                    }
                    let mut args = Vec::with_capacity(shape.fields.len());
                    for field in &shape.fields {
                        let override_val = overrides.iter().find_map(|a| match a {
                            Expr::NamedArg(n, v, _) if n == &field.name => Some((**v).clone()),
                            _ => None,
                        });
                        let val = override_val.unwrap_or_else(|| {
                            build_zero_expr(&field.ty, &[], file, span, visiting)
                        });
                        args.push(Expr::NamedArg(field.name.clone(), Box::new(val), span));
                    }
                    visiting.remove(other);
                    Expr::Call(shape.name.clone(), args, span)
                } else if let Some(en) = file.enums.iter().find(|e| e.name == other) {
                    if let Some(first) = en.variants.first() {
                        let vargs = first
                            .fields
                            .iter()
                            .map(|f| build_zero_expr(&f.ty, &[], file, span, visiting))
                            .collect();
                        Expr::EnumVariant {
                            enum_name: en.name.clone(),
                            variant: first.name.clone(),
                            args: vargs,
                            span,
                        }
                    } else {
                        Expr::Str(String::new(), span)
                    }
                } else {
                    Expr::Str(String::new(), span)
                }
            }
        },
        TypeExpr::Enum(values, _) => Expr::Str(values.first().cloned().unwrap_or_default(), span),
        TypeExpr::Id(entity, carrier, _) => Expr::ParseId {
            entity: entity.clone(),
            carrier: *carrier,
            expr: Box::new(match carrier {
                IdCarrier::Number => Expr::Number(0.0, span),
                IdCarrier::String => Expr::Str(String::new(), span),
            }),
            span,
        },
        TypeExpr::Option(_, _) => Expr::Typed(Box::new(Expr::None(span)), ty.clone(), span),
        TypeExpr::List(_, _) | TypeExpr::BoundedList(_, _, _) => {
            Expr::Typed(Box::new(Expr::List(Vec::new(), span)), ty.clone(), span)
        }
        TypeExpr::Map(_, _, _) => Expr::Typed(
            Box::new(Expr::Call(crate::MAP_EMPTY_CALL.into(), Vec::new(), span)),
            ty.clone(),
            span,
        ),
        TypeExpr::Set(_, _) => Expr::Typed(
            Box::new(Expr::Call(crate::SET_EMPTY_CALL.into(), Vec::new(), span)),
            ty.clone(),
            span,
        ),
    }
}
