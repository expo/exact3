//! Declarative `routes` outlet expansion and screen-owned resource lifting
//! (LLP 1209 D2, LLP 1210.002 D2).

use super::subst::{subst_expr, Subst};
use contract_syntax::ast::{
    Attr, BinOp, Component, Expr, File, Node, RouteDecl, RoutesDecl, TemplatePart,
};
use contract_syntax::Span;
use std::collections::{BTreeMap, BTreeSet};

/// Internal loop variable names synthesized by declarative `outlet` expansion.
pub const ROUTE_ENTRY_VAR: &str = "@e";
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

fn stack_key_expr(file: &File, routes: &RoutesDecl, span: Span) -> Expr {
    // @ref LLP 1210.002 D2 — include route params of stateful parameterized
    // screens in the stack row key so an entity-changing `replace` (e.g.
    // `/notes/1` -> `/notes/2`, which reuses the stack entry's `id`) drops
    // the old row and atomically resets screen-local state.
    let mut params = BTreeSet::new();
    for row in &routes.rows {
        let Some(comp_name) = &row.component else {
            continue;
        };
        let has_state = file
            .components
            .iter()
            .find(|c| c.name == *comp_name)
            .is_some_and(|c| !c.states.is_empty());
        if !has_state {
            continue;
        }
        for seg in row.pattern.split('/') {
            if let Some(p) = seg.strip_prefix(':') {
                params.insert(p.to_owned());
            }
        }
    }
    let id_expr = Expr::Member(
        Box::new(Expr::Ident(ROUTE_ENTRY_VAR.into(), span)),
        "id".into(),
        span,
    );
    if params.is_empty() {
        return id_expr;
    }
    let mut parts = Vec::with_capacity(1 + params.len() * 2);
    parts.push(TemplatePart::Expr(id_expr));
    for p in params {
        parts.push(TemplatePart::Text(":".into()));
        parts.push(TemplatePart::Expr(Expr::Member(
            Box::new(Expr::Member(
                Box::new(Expr::Ident(ROUTE_ENTRY_VAR.into(), span)),
                "params".into(),
                span,
            )),
            p,
            span,
        )));
    }
    Expr::Template(parts, span)
}

fn build_outlet(file: &File, routes: &RoutesDecl, span: Span) -> Node {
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

fn route_component_args(file: &File, row: &RouteDecl, comp_name: &str) -> Vec<Attr> {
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
            let val = Expr::Member(
                Box::new(Expr::Member(
                    Box::new(Expr::Ident(ROUTE_ENTRY_VAR.into(), span)),
                    "params".into(),
                    span,
                )),
                prop.name.clone(),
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
                    Box::new(Expr::Ident(ROUTE_ENTRY_VAR.into(), span)),
                    "url".into(),
                    span,
                ),
                span,
                written: false,
            });
        } else if prop.name == "entry" {
            args.push(Attr {
                name: "entry".into(),
                value: Expr::Ident(ROUTE_ENTRY_VAR.into(), span),
                span,
                written: false,
            });
        } else if prop.name == "visitId" {
            args.push(Attr {
                name: "visitId".into(),
                value: Expr::Template(
                    vec![TemplatePart::Expr(Expr::Member(
                        Box::new(Expr::Ident(ROUTE_ENTRY_VAR.into(), span)),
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

/// If `cond` is `<var>.name == "<route>"`, return `Some((route, var))`.
pub fn route_arm_match(cond: &Expr) -> Option<(String, String)> {
    match cond {
        Expr::Binary(BinOp::Eq, l, r, _) => {
            if let (Expr::Member(base, field, _), Expr::Str(name, _)) = (&**l, &**r) {
                if field == "name" {
                    if let Expr::Ident(var, _) = &**base {
                        return Some((name.clone(), var.clone()));
                    }
                }
            }
            if let (Expr::Str(name, _), Expr::Member(base, field, _)) = (&**l, &**r) {
                if field == "name" {
                    if let Expr::Ident(var, _) = &**base {
                        return Some((name.clone(), var.clone()));
                    }
                }
            }
            None
        }
        _ => None,
    }
}

/// Whether `expr` reads `<entry_var>` anywhere.
pub fn mentions_ident(expr: &Expr, name: &str) -> bool {
    match expr {
        Expr::Ident(n, _) => n == name,
        _ => expr
            .scoped_operands()
            .any(|(child, binds)| !binds.contains(name) && mentions_ident(child, name)),
    }
}

/// Replace free occurrences of `<entry_var>.params.<p>` or `<entry_var>` for a
/// lifted route-screen resource. In a non-tabbed app, `<entry_var>` becomes
/// `top(<slot>)`; in a tabbed app, `<entry_var>.params.<p>` reads the active
/// entry for `<route_name>` across `<slot>.tabs` so covered screens stay cached
/// across push and tab switches.
pub fn entry_to_route_root(
    expr: &Expr,
    entry_var: &str,
    slot: &str,
    route_name: &str,
    tabbed: bool,
    records: &BTreeSet<String>,
) -> Expr {
    if !tabbed {
        return entry_to_top(expr, entry_var, slot, records);
    }
    rewrite_tabbed_params(expr, entry_var, slot, route_name, records)
}

fn tabbed_param_expr(slot: &str, route_name: &str, param: &str, span: Span) -> Expr {
    // match first(slot.tabs.map(t => t.stack.filter(e => e.name == route_name)).flat()) {
    //   case some(e) => e.params.<param>,
    //   case none => ""
    // }
    let tabs = Expr::Member(
        Box::new(Expr::Ident(slot.into(), span)),
        "tabs".into(),
        span,
    );
    let inner_pred = Expr::Arrow {
        params: vec!["@re".into()],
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
    };
    let map_fn = Expr::Arrow {
        params: vec!["@rt".into()],
        body: Box::new(Expr::Call(
            "filter".into(),
            vec![
                Expr::Member(
                    Box::new(Expr::Ident("@rt".into(), span)),
                    "stack".into(),
                    span,
                ),
                inner_pred,
            ],
            span,
        )),
        span,
    };
    let mapped = Expr::Call("map".into(), vec![tabs, map_fn], span);
    let flat = Expr::Call("flat".into(), vec![mapped], span);
    let first = Expr::Call("first".into(), vec![flat], span);
    Expr::Match {
        subject: Box::new(first),
        var: "@me".into(),
        some: Box::new(Expr::Member(
            Box::new(Expr::Member(
                Box::new(Expr::Ident("@me".into(), span)),
                "params".into(),
                span,
            )),
            param.into(),
            span,
        )),
        none: Box::new(Expr::Str(String::new(), span)),
        span,
    }
}

fn rewrite_tabbed_params(
    expr: &Expr,
    entry_var: &str,
    slot: &str,
    route_name: &str,
    records: &BTreeSet<String>,
) -> Expr {
    if let Expr::Member(base, param, span) = expr {
        if let Expr::Member(inner, field, _) = &**base {
            if field == "params" {
                if let Expr::Ident(v, _) = &**inner {
                    if v == entry_var {
                        return tabbed_param_expr(slot, route_name, param, *span);
                    }
                }
            }
        }
    }
    let rec = |e: &Expr| rewrite_tabbed_params(e, entry_var, slot, route_name, records);
    match expr {
        Expr::Ident(v, _) if v == entry_var => entry_to_top(expr, entry_var, slot, records),
        Expr::Call(f, args, sp) => Expr::Call(f.clone(), args.iter().map(rec).collect(), *sp),
        Expr::NamedArg(n, v, sp) => Expr::NamedArg(n.clone(), Box::new(rec(v)), *sp),
        Expr::Member(b, f, sp) => Expr::Member(Box::new(rec(b)), f.clone(), *sp),
        Expr::Unary(op, x, sp) => Expr::Unary(*op, Box::new(rec(x)), *sp),
        Expr::Binary(op, a, b, sp) => Expr::Binary(*op, Box::new(rec(a)), Box::new(rec(b)), *sp),
        Expr::Ternary(c, a, b, sp) => {
            Expr::Ternary(Box::new(rec(c)), Box::new(rec(a)), Box::new(rec(b)), *sp)
        }
        Expr::List(xs, sp) => Expr::List(xs.iter().map(rec).collect(), *sp),
        Expr::Some(x, sp) => Expr::Some(Box::new(rec(x)), *sp),
        Expr::Typed(x, ty, sp) => Expr::Typed(Box::new(rec(x)), ty.clone(), *sp),
        Expr::Template(parts, sp) => Expr::Template(
            parts
                .iter()
                .map(|p| match p {
                    TemplatePart::Text(t) => TemplatePart::Text(t.clone()),
                    TemplatePart::Expr(e) => TemplatePart::Expr(rec(e)),
                })
                .collect(),
            *sp,
        ),
        Expr::Match {
            subject,
            var,
            some,
            none,
            span,
        } => Expr::Match {
            subject: Box::new(rec(subject)),
            var: var.clone(),
            some: Box::new(if var == entry_var {
                (**some).clone()
            } else {
                rec(some)
            }),
            none: Box::new(rec(none)),
            span: *span,
        },
        Expr::Arrow { params, body, span } => Expr::Arrow {
            params: params.clone(),
            body: Box::new(if params.iter().any(|p| p == entry_var) {
                (**body).clone()
            } else {
                rec(body)
            }),
            span: *span,
        },
        Expr::Let {
            name,
            value,
            body,
            span,
        } => Expr::Let {
            name: name.clone(),
            value: Box::new(rec(value)),
            body: Box::new(if name == entry_var {
                (**body).clone()
            } else {
                rec(body)
            }),
            span: *span,
        },
        other => other.clone(),
    }
}

/// Replace free occurrences of `<entry_var>` with `top(<slot>)`.
pub fn entry_to_top(expr: &Expr, entry_var: &str, slot: &str, records: &BTreeSet<String>) -> Expr {
    let span = expr.span();
    let mut map = BTreeMap::new();
    map.insert(
        entry_var.to_string(),
        Expr::Call("top".into(), vec![Expr::Ident(slot.into(), span)], span),
    );
    let mut subst = Subst::new(&map, records);
    subst_expr(expr, &mut subst)
}

/// Collect parameter names referenced via `<entry_var>.params.<param>` in `expr`.
pub fn referenced_entry_params(expr: &Expr, entry_var: &str, out: &mut BTreeSet<String>) {
    if let Expr::Member(base, param, _) = expr {
        if let Expr::Member(inner, field, _) = &**base {
            if field == "params" {
                if let Expr::Ident(v, _) = &**inner {
                    if v == entry_var {
                        out.insert(param.clone());
                        return;
                    }
                }
            }
        }
    }
    for (child, binds) in expr.scoped_operands() {
        if !binds.contains(entry_var) {
            referenced_entry_params(child, entry_var, out);
        }
    }
}

/// Build the automatic route gate for a lifted route-screen resource:
/// - In a non-tabbed app: `top(<slot>).name == "<route>"` conjoined with
///   `top(<slot>).params.<p> != ""` for each referenced parameter `<p>`.
/// - In a tabbed app: `<tabbed_param> != ""` for each referenced parameter `<p>`,
///   so covered tab stacks keep their cached screen resources across pushes and
///   tab switches.
pub fn route_gate(
    slot: &str,
    route_name: &str,
    params: &BTreeSet<String>,
    tabbed: bool,
    span: Span,
) -> Expr {
    if tabbed {
        let mut cond: Option<Expr> = None;
        for param in params {
            let nonempty = Expr::Binary(
                BinOp::Ne,
                Box::new(tabbed_param_expr(slot, route_name, param, span)),
                Box::new(Expr::Str(String::new(), span)),
                span,
            );
            cond = Some(match cond {
                Some(prev) => Expr::Binary(BinOp::And, Box::new(prev), Box::new(nonempty), span),
                None => nonempty,
            });
        }
        if let Some(c) = cond {
            return c;
        }
    }
    let top = || Expr::Call("top".into(), vec![Expr::Ident(slot.into(), span)], span);
    let mut cond = Expr::Binary(
        BinOp::Eq,
        Box::new(Expr::Member(Box::new(top()), "name".into(), span)),
        Box::new(Expr::Str(route_name.into(), span)),
        span,
    );
    for param in params {
        let nonempty = Expr::Binary(
            BinOp::Ne,
            Box::new(Expr::Member(
                Box::new(Expr::Member(Box::new(top()), "params".into(), span)),
                param.clone(),
                span,
            )),
            Box::new(Expr::Str(String::new(), span)),
            span,
        );
        cond = Expr::Binary(BinOp::And, Box::new(cond), Box::new(nonempty), span);
    }
    cond
}

/// Whether `c` is eligible for standalone `component_defs` compilation (matching
/// `contract_lower::components::prepare`) rather than arm-expanded lowering.
pub fn is_standalone_route_component(c: &Component) -> bool {
    const BODY_TAGS: &[&str] = &[
        "view", "column", "row", "text", "image", "hr", "button", "input", "header", "main",
        "section", "footer", "nav", "span",
    ];
    const ROOTS: &[&str] = &[
        "view", "column", "row", "text", "button", "header", "main", "section",
    ];
    if !c.mutations.is_empty()
        || !c.tasks.is_empty()
        || !c.sequences.is_empty()
        || !c.tools.is_empty()
        || !c.provides.is_empty()
        || !c.injects.is_empty()
        || !c.params.list.is_empty()
        || !c.anatomy.is_empty()
    {
        return false;
    }
    if c.props
        .iter()
        .any(|p| p.ty.as_ref().is_some_and(super::is_action))
    {
        return false;
    }
    let state_names: BTreeSet<&str> = c.states.iter().map(|s| s.name.as_str()).collect();
    let own_actions = c.actions.iter().all(|a| {
        a.effects()
            .iter()
            .all(|e| !e.send && state_names.contains(e.target))
            && !action_calls_external(&a.body, c)
    });
    if !own_actions {
        return false;
    }
    if c.view.len() != 1
        || !matches!(c.view.first(), Some(Node::Element { tag, .. }) if ROOTS.contains(&tag.as_str()))
    {
        return false;
    }
    Node::walk(&c.view).all(|n| match n {
        Node::Element { tag, attrs, .. } => {
            BODY_TAGS.contains(&tag.as_str())
                && attrs.iter().all(|a| !a.name.starts_with("navigation"))
        }
        Node::Children { .. } => c.slot,
        Node::Use { .. } => false,
        _ => true,
    })
}

fn action_calls_external(stmts: &[contract_syntax::Stmt], c: &Component) -> bool {
    use contract_syntax::Stmt;
    stmts.iter().any(|st| match st {
        Stmt::Command { name, .. } => {
            c.props.iter().any(|p| p.name == *name) || c.injects.iter().any(|p| p.name == *name)
        }
        Stmt::Send { .. } | Stmt::Refresh { .. } => true,
        Stmt::If {
            then, otherwise, ..
        } => action_calls_external(then, c) || action_calls_external(otherwise, c),
        Stmt::Match { some, none, .. } => {
            action_calls_external(&some.1, c) || action_calls_external(none, c)
        }
        _ => false,
    })
}

/// Whether `nodes` contains a `role="tablist"` element (without descending into uses).
pub fn has_tablist(nodes: &[Node]) -> bool {
    nodes.iter().any(|n| match n {
        Node::Element {
            attrs, children, ..
        } => {
            attrs
                .iter()
                .any(|a| a.name == "role" && matches!(&a.value, Expr::Str(r, _) if r == "tablist"))
                || has_tablist(children)
        }
        Node::Use { .. } | Node::Children { .. } => false,
        node => node.child_lists().into_iter().any(has_tablist),
    })
}

/// Whether `list` is `stack(<slot>)` or `<tab>.stack`.
pub fn is_stack_list(list: &Expr, slot: &str) -> bool {
    match list {
        Expr::Call(f, args, _) => {
            f == "stack" && matches!(args.as_slice(), [Expr::Ident(name, _)] if name == slot)
        }
        Expr::Member(_, field, _) => field == "stack",
        _ => false,
    }
}
