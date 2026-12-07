//! Post-inlining `chrome` lowering (`LLP 1223.001` D4).
//!
//! Runs on the expanded root view BEFORE `components::prepare` and `lower_with_sites`:
//! - `scroll-edge = primary`: walks expanded route bodies piercing `Node::Use`/`When`/`Match`/
//!   `MatchArms`/`Let`/`WithStyle`, detects vertical scrollers via the single canonical
//!   `crate::overflow::Overflow::of(attrs, "scroll").scrolls_y() != Some(false)` rule (or `list`),
//!   reuses existing `id` or synthesizes visit-unique `` `primary-scroll-${entry_var}.id` ``,
//!   and attaches `navigationScroll` to the route root (`lower-chrome-no-scroll`, `lower-chrome-root`).
//! - `tab-bar = true | false`: requires a bool literal (`lower-chrome-tab-bar-literal`), NEVER
//!   emits `data-chrome-tab-bar`, and wires `tab-bar = false` strictly onto every `role="tablist"`
//!   authored in the root component's own view (outside `outlet`/route subtrees), preserving static
//!   literal `display` (`lower-chrome-tab-bar-conflict`, `lower-chrome-tab-bar-unwired`).
//! - Refuses `chrome` on non-route components (`lower-chrome-non-route`).

use crate::{overflow::Overflow, routes, LowerError};
use contract_syntax::{Attr, BinOp, Expr, File, Node, Span, TemplatePart};
use std::collections::BTreeMap;

/// Fast check: does `file` declare any component `chrome` blocks?
pub(crate) fn needs_pass(file: &File) -> bool {
    file.names.vnext().is_some_and(|vn| !vn.chrome.is_empty())
}

/// Lower all `chrome` declarations on the post-inlining expanded root view.
pub(crate) fn lower_chrome(view: &mut [Node], file: &File) -> Result<(), Vec<LowerError>> {
    let Some(vnext) = file.names.vnext() else {
        return Ok(());
    };
    if vnext.chrome.is_empty() {
        return Ok(());
    }

    let mut errors = Vec::new();
    let Some(routes_decl) = file.routes.as_ref() else {
        for (comp_name, decl) in &vnext.chrome {
            errors.push(LowerError {
                id: "lower-chrome-non-route",
                message: format!(
                    "`chrome` on `{comp_name}` requires a `routes` declaration binding `{comp_name}` to a route"
                ),
                span: decl.span,
            });
        }
        return Err(errors);
    };

    // Map component name -> route names bound to that component in `routes`.
    let mut routes_for_comp: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for row in &routes_decl.rows {
        if let Some(comp) = &row.component {
            routes_for_comp
                .entry(comp.as_str())
                .or_default()
                .push(row.name.as_str());
        }
    }

    let mut route_chrome: BTreeMap<String, &contract_syntax::ast::vnext::ChromeDecl> =
        BTreeMap::new();
    let mut hide_tab_bar_routes: Vec<(String, Span)> = Vec::new();

    for (comp_name, decl) in &vnext.chrome {
        let Some(bound_routes) = routes_for_comp.get(comp_name.as_str()) else {
            errors.push(LowerError {
                id: "lower-chrome-non-route",
                message: format!(
                    "`chrome` is only valid on a route component; `{comp_name}` is not bound to any route in `routes`"
                ),
                span: decl.span,
            });
            continue;
        };
        if decl.scroll_edge_primary || decl.title.is_some() || decl.bar.is_some() {
            for &rname in bound_routes {
                route_chrome.insert(rname.to_owned(), decl);
            }
        }
        if let Some(tb) = &decl.tab_bar {
            match tb {
                Expr::Bool(false, sp) => {
                    for &rname in bound_routes {
                        hide_tab_bar_routes.push((rname.to_owned(), *sp));
                    }
                }
                Expr::Bool(true, _) => {}
                other => {
                    errors.push(LowerError {
                        id: "lower-chrome-tab-bar-literal",
                        message: "`chrome` `tab-bar` requires a compile-time boolean literal (`true` or `false`)".into(),
                        span: other.span(),
                    });
                }
            }
        }
    }

    if !errors.is_empty() {
        return Err(errors);
    }

    // 1. Wire `title`, `bar`, and `scroll-edge = primary` on expanded route arms inside route stack loops.
    if !route_chrome.is_empty() {
        wire_route_chrome(view, &routes_decl.slot, None, &route_chrome, &mut errors);
    }

    // 2. Wire `tab-bar = false` strictly onto root-authored `role="tablist"` elements
    //    outside route stack loops / `tabpanel`s.
    if !hide_tab_bar_routes.is_empty() {
        let first_span = hide_tab_bar_routes[0].1;
        let route_names: Vec<String> = hide_tab_bar_routes.into_iter().map(|(r, _)| r).collect();
        let wired = wire_root_tablists(
            view,
            &routes_decl.slot,
            &route_names,
            first_span,
            &mut errors,
        );
        if wired == 0 && errors.is_empty() {
            errors.push(LowerError {
                id: "lower-chrome-tab-bar-unwired",
                message: "`chrome` sets `tab-bar = false`, but the root component's view contains no `role=\"tablist\"` element to hide".into(),
                span: first_span,
            });
        }
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

fn wire_route_chrome(
    nodes: &mut [Node],
    route_slot: &str,
    entry_var: Option<&str>,
    route_chrome: &BTreeMap<String, &contract_syntax::ast::vnext::ChromeDecl>,
    errors: &mut Vec<LowerError>,
) {
    for node in nodes {
        match node {
            Node::Each {
                var, list, body, ..
            } => {
                let next_entry = if routes::is_stack_list(list, route_slot) {
                    Some(var.as_str())
                } else {
                    entry_var
                };
                wire_route_chrome(body, route_slot, next_entry, route_chrome, errors);
            }
            Node::When {
                cond,
                then,
                otherwise,
                ..
            } => {
                if let Some(ev) = entry_var {
                    if let Some(route_name) = match_route_arm(cond) {
                        if let Some(&decl) = route_chrome.get(&route_name) {
                            attach_route_chrome(then, ev, decl, errors);
                        }
                    }
                }
                wire_route_chrome(then, route_slot, entry_var, route_chrome, errors);
                wire_route_chrome(otherwise, route_slot, entry_var, route_chrome, errors);
            }
            other => {
                for (list, _) in other.scoped_child_lists_mut() {
                    wire_route_chrome(list, route_slot, entry_var, route_chrome, errors);
                }
            }
        }
    }
}

/// Match `@e.name == "<route>"` even when conjoined with a guard (e.g. `&& !@route_hold`).
fn match_route_arm(cond: &Expr) -> Option<String> {
    if let Some(r) = routes::route_arm_match(cond) {
        return Some(r);
    }
    if let Expr::Binary(BinOp::And, l, r, _) = cond {
        return match_route_arm(l).or_else(|| match_route_arm(r));
    }
    None
}

fn attach_route_chrome(
    arm_body: &mut [Node],
    entry_var: &str,
    decl: &contract_syntax::ast::vnext::ChromeDecl,
    errors: &mut Vec<LowerError>,
) {
    // Route arms may start with `Node::Let` or `Node::WithStyle` wrapping the route root element.
    let Some(root_el) = find_route_root_element_mut(arm_body) else {
        errors.push(LowerError {
            id: "lower-chrome-root",
            message: "`chrome` requires the route component's expanded root to be an element"
                .into(),
            span: decl.span,
        });
        return;
    };
    if decl.scroll_edge_primary {
        let scroll_id = find_or_synth_vertical_scroller_id(root_el, entry_var, decl.span);
        match scroll_id {
            Some(id_expr) => {
                if let Node::Element { attrs, .. } = root_el {
                    if !attrs.iter().any(|a| a.name == "navigationScroll") {
                        attrs.push(Attr {
                            name: "navigationScroll".into(),
                            value: id_expr,
                            span: decl.span,
                            written: false,
                        });
                    }
                }
            }
            None => {
                errors.push(LowerError {
                    id: "lower-chrome-no-scroll",
                    message: "`chrome` sets `scroll-edge = primary`, but this route contains no vertical `scroll` or `list` element".into(),
                    span: decl.span,
                });
            }
        }
    }
    if let Node::Element {
        attrs,
        children,
        instance,
        ..
    } = root_el
    {
        if let Some(title) = &decl.title {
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
                        span: decl.span,
                        instance: *instance,
                    },
                );
            }
        }
        if let Some(bar) = &decl.bar {
            if !attrs.iter().any(|a| a.name == "navigationBar") {
                attrs.push(Attr {
                    name: "navigationBar".into(),
                    value: bar.clone(),
                    span: decl.span,
                    written: false,
                });
            }
        }
    }
}

fn find_route_root_element_mut(nodes: &mut [Node]) -> Option<&mut Node> {
    let first = nodes.first_mut()?;
    match first {
        Node::Element { .. } => Some(first),
        Node::Let { body, .. } | Node::WithStyle { body, .. } => find_route_root_element_mut(body),
        _ => None,
    }
}

/// Walk `node` piercing `Element`, `Use`, `When`, `Match`, `MatchArms`, `Let`, `WithStyle`
/// looking for the first vertical `scroll` or `list` element; return its `id` expression
/// (synthesizing `` `primary-scroll-${entry_var}.id` `` if absent).
fn find_or_synth_vertical_scroller_id(
    node: &mut Node,
    entry_var: &str,
    chrome_span: Span,
) -> Option<Expr> {
    match node {
        Node::Element {
            tag,
            attrs,
            children,
            span,
            ..
        } => {
            let is_vertical_scroller = tag == "list"
                || (tag == "scroll"
                    && Overflow::of(attrs.as_slice(), "scroll").scrolls_y() != Some(false));
            if is_vertical_scroller {
                if let Some(existing) = attrs.iter().find(|a| a.name == "id") {
                    return Some(existing.value.clone());
                }
                let id_expr = Expr::Template(
                    vec![
                        TemplatePart::Text("primary-scroll-".into()),
                        TemplatePart::Expr(Expr::Member(
                            Box::new(Expr::Ident(entry_var.to_owned(), *span)),
                            "id".into(),
                            *span,
                        )),
                    ],
                    *span,
                );
                attrs.push(Attr {
                    name: "id".into(),
                    value: id_expr.clone(),
                    span: *span,
                    written: false,
                });
                return Some(id_expr);
            }
            for child in children {
                if let Some(found) =
                    find_or_synth_vertical_scroller_id(child, entry_var, chrome_span)
                {
                    return Some(found);
                }
            }
            None
        }
        other => {
            for (list, _) in other.scoped_child_lists_mut() {
                for child in list {
                    if let Some(found) =
                        find_or_synth_vertical_scroller_id(child, entry_var, chrome_span)
                    {
                        return Some(found);
                    }
                }
            }
            None
        }
    }
}

/// Wire `tab-bar = false` strictly onto `role="tablist"` elements authored in the root component
/// (`instance == 0`) outside `outlet`/route subtrees.
fn wire_root_tablists(
    nodes: &mut [Node],
    route_slot: &str,
    hide_routes: &[String],
    span: Span,
    errors: &mut Vec<LowerError>,
) -> usize {
    let mut wired = 0usize;
    for node in nodes {
        match node {
            // Never enter route stack loops or tabpanels — in-route segmented tablists belong to routes.
            Node::Each { list, body, .. } => {
                let is_route_loop = routes::is_stack_list(list, route_slot)
                    || matches!(list, Expr::Member(obj, field, _) if field == "tabs" && matches!(obj.as_ref(), Expr::Ident(s, _) if s == route_slot));
                if !is_route_loop {
                    wired += wire_root_tablists(body, route_slot, hide_routes, span, errors);
                }
            }
            Node::Element {
                tag,
                attrs,
                children,
                span: el_span,
                instance,
                ..
            } => {
                let is_tabpanel = attrs.iter().any(|a| {
                    a.name == "role" && matches!(&a.value, Expr::Str(s, _) if s == "tabpanel")
                });
                if is_tabpanel {
                    continue;
                }
                let is_root_tablist = *instance == 0
                    && attrs.iter().any(|a| {
                        a.name == "role" && matches!(&a.value, Expr::Str(s, _) if s == "tablist")
                    });
                if is_root_tablist {
                    let base_display = match attrs.iter().position(|a| a.name == "display") {
                        None => {
                            let default =
                                if matches!(tag.as_str(), "row" | "column" | "nav" | "view") {
                                    "flex"
                                } else {
                                    "block"
                                };
                            Expr::Str(default.into(), *el_span)
                        }
                        Some(idx) => match &attrs[idx].value {
                            Expr::Str(s, sp) => {
                                let base = Expr::Str(s.clone(), *sp);
                                attrs.remove(idx);
                                base
                            }
                            other => {
                                errors.push(LowerError {
                                    id: "lower-chrome-tab-bar-conflict",
                                    message: "`chrome` sets `tab-bar = false`, which conflicts with a dynamic `display=` expression on the root `role=\"tablist\"`".into(),
                                    span: other.span(),
                                });
                                continue;
                            }
                        },
                    };
                    let hide_cond = hide_routes_cond(route_slot, hide_routes, span);
                    attrs.push(Attr {
                        name: "display".into(),
                        value: Expr::Ternary(
                            Box::new(hide_cond),
                            Box::new(Expr::Str("none".into(), *el_span)),
                            Box::new(base_display),
                            *el_span,
                        ),
                        span: *el_span,
                        written: false,
                    });
                    wired += 1;
                } else {
                    wired += wire_root_tablists(children, route_slot, hide_routes, span, errors);
                }
            }
            other => {
                for (list, _) in other.scoped_child_lists_mut() {
                    wired += wire_root_tablists(list, route_slot, hide_routes, span, errors);
                }
            }
        }
    }
    wired
}

fn hide_routes_cond(route_slot: &str, hide_routes: &[String], span: Span) -> Expr {
    let top_name = || {
        Expr::Member(
            Box::new(Expr::Call(
                "top".into(),
                vec![Expr::Ident(route_slot.to_owned(), span)],
                span,
            )),
            "name".into(),
            span,
        )
    };
    let mut iter = hide_routes.iter();
    let first = iter.next().expect("non-empty hide_routes");
    let mut acc = Expr::Binary(
        BinOp::Eq,
        Box::new(top_name()),
        Box::new(Expr::Str(first.clone(), span)),
        span,
    );
    for r in iter {
        let eq = Expr::Binary(
            BinOp::Eq,
            Box::new(top_name()),
            Box::new(Expr::Str(r.clone(), span)),
            span,
        );
        acc = Expr::Binary(BinOp::Or, Box::new(acc), Box::new(eq), span);
    }
    acc
}
