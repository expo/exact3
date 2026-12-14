//! Route guard type checking and declarative link / window-opening checks
//! (`LLP 1212.001` D1/D2, `LLP 1212.002` D3).

use super::super::*;
use std::collections::BTreeSet;

/// Type-check every route guard expression in the root-only environment and
/// enforce `route-guard-resource-shape` (`LLP 1212.001` D1/D2).
pub(crate) fn check_route_guards(file: &File, scope: &Scope, types: &Types, sink: &mut Sink) {
    check_link_attrs(file, scope, types, sink);
    let Some(routes) = &file.routes else {
        return;
    };
    let Some(root) = file.components.first() else {
        return;
    };
    let mut root_allowed: BTreeSet<&str> = BTreeSet::new();
    root_allowed.insert(routes.slot.as_str());
    for s in &root.states {
        root_allowed.insert(s.name.as_str());
    }
    for d in &root.derives {
        root_allowed.insert(d.name.as_str());
    }
    for r in &root.resources {
        root_allowed.insert(r.name.as_str());
    }
    for s in &file.shapes {
        root_allowed.insert(s.name.as_str());
    }
    for e in &file.enums {
        root_allowed.insert(e.name.as_str());
    }
    for row in &routes.rows {
        let Some(guard) = &row.guard else {
            continue;
        };
        let mut bound = BTreeSet::new();
        let mut idents = BTreeSet::new();
        contract_syntax::inline::routes::collect_expr_idents(
            &guard.condition,
            &mut bound,
            &mut idents,
        );
        let mut scope_err = false;
        for name in &idents {
            if !root_allowed.contains(name.as_str()) {
                sink.errors.push(TypeError {
                    id: "type-route-guard-scope",
                    message: format!(
                        "guard on route `{}` references `{name}`, which is not a root state, derive, or resource",
                        row.name
                    ),
                    span: guard.span,
                });
                scope_err = true;
            }
        }
        if !scope_err {
            match infer(&guard.condition, scope, &types.shapes) {
                Ok(Ty::Bool) => {}
                Ok(other) => {
                    sink.errors.push(TypeError {
                        id: "type-route-guard-bool",
                        message: format!(
                            "guard condition on route `{}` must have type `bool`, got `{other:?}`",
                            row.name
                        ),
                        span: guard.span,
                    });
                }
                Err(e) => sink.errors.push(e),
            }
        }
        let guard_res =
            contract_syntax::inline::routes::guard_root_resources(file, &guard.condition);
        for rname in guard_res {
            if let Some(res) = root.resources.iter().find(|r| r.name == rname) {
                if res.gate.is_some()
                    || res.each.is_some()
                    || res.pages.is_some()
                    || !res.args.is_empty()
                {
                    sink.errors.push(TypeError {
                        id: "route-guard-resource-shape",
                        message: format!(
                            "guard on route `{}` reads resource `{rname}`, which must be an ungated, zero-argument root resource without `for` or `pages`",
                            row.name
                        ),
                        span: guard.span,
                    });
                }
            }
        }
    }
}

/// Validate `link window=` and internal `link href=` expressions (`LLP 1212.002` D3).
fn check_link_attrs(file: &File, scope: &Scope, types: &Types, sink: &mut Sink) {
    use contract_syntax::Node;
    let redirects_table = file.routes.as_ref().map(|routes| exact_route::Table {
        routes: routes
            .redirects
            .iter()
            .enumerate()
            .map(|(i, r)| exact_route::Route {
                name: format!("_redirect_{i}"),
                pattern: r.from_pattern.clone(),
                parent: None,
                tab: false,
                notfound: false,
                allowed_values: None,
            })
            .collect(),
    });
    for comp in &file.components {
        for node in Node::walk(&comp.view) {
            let Node::Element { tag, attrs, .. } = node else {
                continue;
            };
            if tag != "link" {
                continue;
            }
            let has_target = attrs.iter().any(|a| a.name == "target");
            if let Some(win) = attrs.iter().find(|a| a.name == "window") {
                if file.routes.is_none() {
                    sink.errors.push(TypeError {
                        id: "type-link-window",
                        message: "declare `routes` to use `window=` on `link`".into(),
                        span: win.span,
                    });
                } else if has_target {
                    sink.errors.push(TypeError {
                        id: "type-link-window",
                        message: "`link` cannot combine `target=` and `window=`".into(),
                        span: win.span,
                    });
                } else if !matches!(&win.value, Expr::Str(s, _) if matches!(s.as_str(), "auto" | "reuse" | "new"))
                {
                    sink.errors.push(TypeError {
                        id: "type-link-window",
                        message: "`window=` on `link` must be \"auto\", \"reuse\", or \"new\""
                            .into(),
                        span: win.span,
                    });
                }
            }
            let Some(table) = &types.shapes.routes else {
                continue;
            };
            let Some(href) = attrs.iter().find(|a| a.name == "href") else {
                continue;
            };
            match &href.value {
                Expr::Str(url, span)
                    if url.starts_with('/')
                        && !url.starts_with("//")
                        && !url.starts_with("/\\") =>
                {
                    let matches_route = table.matches_pattern(url).is_some();
                    let matches_redirect = redirects_table
                        .as_ref()
                        .is_some_and(|rt| rt.matches_pattern(url).is_some());
                    if !matches_route && !matches_redirect {
                        sink.errors.push(TypeError {
                            id: "type-link-href",
                            message: format!("no route or redirect matches `{url}`"),
                            span: *span,
                        });
                    }
                }
                Expr::Template(parts, _) => {
                    if template_has_internal_path_interpolation(parts) {
                        if let Err(e) =
                            super::check_route_location(&href.value, scope, &types.shapes)
                        {
                            sink.errors.push(e);
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

/// True when a template starts with an internal path (`/`, excluding `//` and `/\`)
/// and interpolates at least one expression before any `?` or `#` (`LLP 1212.002` D3).
fn template_has_internal_path_interpolation(parts: &[TemplatePart]) -> bool {
    let Some(TemplatePart::Text(first)) = parts.first() else {
        return false;
    };
    if !first.starts_with('/') || first.starts_with("//") || first.starts_with("/\\") {
        return false;
    }
    for part in parts {
        match part {
            TemplatePart::Text(t) => {
                if t.contains('?') || t.contains('#') {
                    return false;
                }
            }
            TemplatePart::Expr(_) => return true,
        }
    }
    false
}
