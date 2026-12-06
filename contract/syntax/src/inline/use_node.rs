//! Component use expansion has its own frame, separate from each view site.

use super::*;

/// The component's names that a read takes as a value: its states, derives,
/// resources, mutations, and props and injects that are not actions.
fn value_names(c: &Component) -> BTreeSet<String> {
    c.states
        .iter()
        .chain(&c.derives)
        .map(|b| b.name.clone())
        .chain(c.resources.iter().map(|r| r.name.clone()))
        .chain(c.mutations.iter().map(|m| m.name.clone()))
        .chain(
            c.props
                .iter()
                .chain(&c.injects)
                .filter(|p| !p.ty.as_ref().is_some_and(is_action))
                .map(|p| p.name.clone()),
        )
        .collect()
}

/// Refuse a use of `name`, which `ctx.path` holds at `at`.
#[cold]
fn refuse_recursion(ctx: &mut Ctx<'_>, name: &str, at: usize, span: crate::Span) {
    let via = match &ctx.path[at + 1..] {
        [] => String::new(),
        names => format!(
            " (through {})",
            names
                .iter()
                .map(|n| format!("`{n}`"))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    };
    ctx.refuse(
        "syntax-inline-depth",
        format!("component `{name}` uses itself{via}: a component cannot recurse (LLP 1017.002); draw a tree's levels as rows of a `for` over its flattened list"),
        span,
    );
}

/// A component use, ready to inline: what [`prepare_use`] made of it.
struct Prepared {
    /// The callee's view, renamed apart for this use.
    view: Vec<Node>,
    /// What the callee's names read at this use.
    subst: BTreeMap<String, Expr>,
    /// Lifted route-component resource identifiers for `pending`/`failed`/`refresh`.
    resources: BTreeMap<String, String>,
    value_only: BTreeSet<String>,
    fill: Option<Rc<Fill>>,
    instance: u32,
    /// The callee's `provide` bindings, in this use's scope.
    provides: Vec<(String, Expr)>,
}

/// Inline a component use. The stack holds this frame once for each use
/// being expanded, under every view site below it, so all the work done
/// before the callee's view is inlined is in [`prepare_use`], whose frame
/// (13 KiB in a debug build) is gone by then.
#[inline(never)]
pub(super) fn inline_use(
    node: &Node,
    subst: &mut Subst<'_, Expr>,
    ctx: &mut Ctx<'_>,
) -> Result<Vec<Node>, SyntaxError> {
    let Node::Use {
        name, args, span, ..
    } = node
    else {
        unreachable!("inline_use only receives uses")
    };
    // Reserved `key=` resets a component's state when `key` is not a declared prop
    // (`LLP 1217.000` D3), lowered as a 1-element keyed `Node::Each` region.
    let reset_key = ctx
        .file
        .components
        .iter()
        .find(|c| &c.name == name)
        .filter(|c| !c.props.iter().any(|p| p.name == "key"))
        .and_then(|_| args.iter().find(|a| a.name == "key"));
    if let Some(key_attr) = reset_key {
        let key_val = subst_expr(&key_attr.value, subst);
        let tag = ctx.tag();
        let body = ctx.in_arm(tag, 0, |ctx| inline_use_inner(node, subst, ctx))?;
        let item_name = format!("__key#{tag}");
        return Ok(vec![Node::Each {
            tag,
            var: item_name.clone(),
            index: None,
            list: Expr::List(vec![key_val], key_attr.span),
            key: Expr::Ident(item_name, key_attr.span),
            body,
            pat: None,
            span: *span,
        }]);
    }
    inline_use_inner(node, subst, ctx)
}

#[inline(never)]
fn inline_use_inner(
    node: &Node,
    subst: &mut Subst<'_, Expr>,
    ctx: &mut Ctx<'_>,
) -> Result<Vec<Node>, SyntaxError> {
    let Node::Use { name, .. } = node else {
        unreachable!("inline_use only receives uses")
    };
    let Some(prepared) = prepare_use(node, subst, ctx) else {
        return Ok(Vec::new());
    };
    let outer_fill = std::mem::replace(&mut ctx.fill, prepared.fill);
    let outer_instance = std::mem::replace(&mut ctx.instance, prepared.instance);
    // Only the direct route component owns `ctx.route_entry`; nested child
    // components inside its view are ordinary uses and must not inherit it.
    let outer_route = ctx.route_entry.take();
    // The child's `provide` section covers its whole view, after
    // the fill took the use site's (LLP 1035.005.000 D9).
    let outer_provides = ctx.provides.len();
    ctx.provides.extend(prepared.provides);
    ctx.depth += 1;
    ctx.path.push(name.clone());
    let records = ctx.records;
    let mut child = Subst::new(&prepared.subst, records)
        .with_value_only(&prepared.value_only)
        .with_resources(&prepared.resources);
    let body = inline_nodes(&prepared.view, &mut child, ctx);
    ctx.path.pop();
    ctx.depth -= 1;
    ctx.provides.truncate(outer_provides);
    ctx.route_entry = outer_route;
    ctx.fill = outer_fill;
    ctx.instance = outer_instance;
    let mut body = body?;
    if let Some((_, entry_var)) = &ctx.route_entry {
        let root_has_nav_key = matches!(
            ctx.file.components.first().and_then(|c| c.view.first()),
            Some(Node::Element { attrs, .. }) if attrs.iter().any(|a| a.name == "navigationKey")
        );
        if root_has_nav_key {
            let mut cur = body.as_mut_slice();
            while cur.len() == 1 {
                match cur.first_mut() {
                    Some(Node::Match {
                        subject: Expr::Some(..),
                        some: (_, inner),
                        none,
                        ..
                    }) if none.is_empty() => {
                        cur = inner.as_mut_slice();
                    }
                    Some(Node::Element { attrs, span, .. }) => {
                        if !attrs.iter().any(|a| a.name == "navigationKey") {
                            let sp = *span;
                            attrs.insert(
                                0,
                                Attr {
                                    name: "navigationKey".into(),
                                    value: Expr::Template(
                                        vec![crate::ast::TemplatePart::Expr(Expr::Member(
                                            Box::new(Expr::Ident(entry_var.clone(), sp)),
                                            "id".into(),
                                            sp,
                                        ))],
                                        sp,
                                    ),
                                    span: sp,
                                    written: false,
                                },
                            );
                        }
                        break;
                    }
                    _ => break,
                }
            }
        }
    }
    Ok(body)
}

/// Check a use, lift the callee's declarations into the root, and rename
/// its view apart: `None` when the use is refused.
#[inline(never)]
fn prepare_use(node: &Node, subst: &mut Subst<'_, Expr>, ctx: &mut Ctx<'_>) -> Option<Prepared> {
    let Node::Use {
        name,
        args,
        children,
        span,
    } = node
    else {
        unreachable!("prepare_use only receives uses")
    };
    if ctx.depth > 32 {
        ctx.refuse(
            "syntax-inline-depth",
            format!("component `{name}` nests too deeply (a cycle?)"),
            *span,
        );
        return None;
    }
    let Some(c) = ctx.file.components.iter().find(|c| &c.name == name) else {
        let message = ctx.file.unknown_component_message(name);
        ctx.refuse("syntax-unknown-component", message, *span);
        return None;
    };
    // A use of a component already being inlined above it never ends; with
    // two such uses, expansion doubled for 32 levels before the depth bound.
    if let Some(at) = ctx.path.iter().position(|c| c == name) {
        refuse_recursion(ctx, name, at, *span);
        return None;
    }
    // Renaming walks the child's authored tree while the caller's inline
    // frames remain live. Refuse an over-deep expansion before that walk.
    if exceeds_site_budget(&c.view, ctx.file, ctx.discarded_slots, ctx.site_depth) {
        ctx.refuse(
            "syntax-inline-depth",
            "inlined views nest more than 256 sites deep",
            *span,
        );
        return None;
    }
    let mut child_subst: BTreeMap<String, Expr> = BTreeMap::new();
    if c.props
        .iter()
        .any(|p| p.default.is_none() && !args.iter().any(|a| a.name == p.name))
    {
        ctx.refuse("syntax-missing-prop", c.missing_props_message(args), *span);
    }
    for p in &c.props {
        let supplied = args.iter().find(|a| a.name == p.name);
        let value = if let Some(a) = supplied {
            // The argument is an expression in the parent's scope: substitute the parent's own substitutions first.
            subst_expr(&a.value, subst)
        } else if let Some(default_expr) = &p.default {
            default_expr.clone()
        } else {
            child_subst.insert(p.name.clone(), absent(*span));
            continue;
        };
        // A `none` or `[]` in it is typed by the prop's declaration,
        // not left `?` for the child's reads to trip on.
        let value = match &p.ty {
            Some(ty)
                if untyped_leaf(&value)
                    || ty.contains_enum()
                    || (ctx.typed_props && !is_action(ty)) =>
            {
                let span = value.span();
                Expr::Typed(Box::new(value), ty.clone(), span)
            }
            _ => value,
        };
        child_subst.insert(p.name.clone(), value);
    }
    for p in &c.injects {
        let Some((_, e)) = ctx.provides.iter().rev().find(|(n, _)| n == &p.name) else {
            let missing: Vec<_> = c
                .injects
                .iter()
                .filter(|inject| !ctx.provides.iter().any(|(n, _)| n == &inject.name))
                .collect();
            let names = missing
                .iter()
                .map(|p| format!("`{}`", p.name))
                .collect::<Vec<_>>()
                .join(", ");
            let bindings = missing
                .iter()
                .map(|p| format!("`{} = …`", p.name))
                .collect::<Vec<_>>()
                .join(", ");
            let them = if missing.len() == 1 { "it" } else { "them" };
            let message = format!(
                "`{name}` injects {names}, and no component above this use provides {them}: \
                             in this component or one that uses it, write a `provide` section with \
                             {bindings} indented under it"
            );
            ctx.refuse("syntax-missing-provide", message, *span);
            child_subst.insert(p.name.clone(), absent(*span));
            continue;
        };
        let e = match &p.ty {
            Some(ty) if ctx.typed_props && !is_action(ty) => {
                Expr::Typed(Box::new(e.clone()), ty.clone(), e.span())
            }
            _ => e.clone(),
        };
        child_subst.insert(p.name.clone(), e);
    }
    // The child's own `state`, `derive`, and `action` (LLP 1017 P4c):
    // renamed apart with this use's number and lifted into the
    // root — a derive as an expression substituted at each read.
    *ctx.counter += 1;
    let n = *ctx.counter;
    let owner = ctx.arms.last().copied().unwrap_or(Owner::Instance);
    let instance = ctx.instances.len() as u32;
    ctx.instances.push(Instance {
        component: name.clone(),
        parent: Some(ctx.instance),
        span: ctx.capture_callers.then_some(*span),
    });
    for prop in c
        .props
        .iter()
        .chain(&c.injects)
        .filter(|p| !p.ty.as_ref().is_some_and(is_action))
    {
        let expr = &child_subst[&prop.name];
        if !matches!(
            expr,
            Expr::Ident(..) | Expr::Number(..) | Expr::Str(..) | Expr::Bool(..) | Expr::None(..)
        ) {
            ctx.thunks.push(Thunk {
                name: format!("@argument:{}#{n}", prop.name),
                expr: expr.clone(),
                owner,
                instance,
                span: prop.span,
            });
        }
    }
    // Bounded component ownership (`LLP 1191` S4b, `LLP 1217.000` D3/D4):
    // non-device `resource`, `mutation`, `task`, and `persist` are admitted at
    // bounded sites (`each_depth == 0`) and refused inside `for` loops.
    let is_route_comp = ctx.file.routes.as_ref().is_some_and(|r| {
        r.rows
            .iter()
            .any(|row| row.component.as_deref() == Some(name))
    });
    let bound_route_match = ctx.route_entry.clone().and_then(|(route_name, entry_var)| {
        let routes_decl = ctx.file.routes.as_ref()?;
        let row = routes_decl.rows.iter().find(|r| r.name == route_name)?;
        Some((routes_decl, row, route_name, entry_var))
    });
    let is_bound_route = bound_route_match.is_some();
    let child_data_resources: Vec<&ResourceDecl> = c
        .resources
        .iter()
        .filter(|r| !super::reads_device(r))
        .collect();
    let has_effects =
        !child_data_resources.is_empty() || !c.mutations.is_empty() || !c.tasks.is_empty();
    let non_route_effects = (!is_bound_route && !child_data_resources.is_empty())
        || !c.mutations.is_empty()
        || !c.tasks.is_empty();
    if ctx.each_depth > 0 && non_route_effects {
        let root_name = &ctx.file.components[0].name;
        let err_span = if !is_bound_route {
            child_data_resources.first().map(|r| r.span)
        } else {
            None
        }
        .or(c.mutations.first().map(|m| m.span))
        .or(c.tasks.first().map(|t| t.span))
        .unwrap_or(*span);
        ctx.refuse(
            "type-child-resource",
            format!(
                "`{name}` declares a `resource`, `mutation`, or `task` and is used inside a `for` loop: a row must not open N unbounded requests or timers; move the effect to `{root_name}` or use `{name}` at a bounded site"
            ),
            err_span,
        );
    }
    if ctx.each_depth > 0 && !c.persist.is_empty() {
        let root_name = &ctx.file.components[0].name;
        for p in &c.persist {
            ctx.refuse(
                "type-persist-child",
                format!(
                    "`{name}` persists `{}` and is used inside a `for` loop: persisted settings must live at a bounded site or in `{root_name}`",
                    p.name
                ),
                p.span,
            );
        }
    }
    let mounted_guard: Option<Expr> = ctx.guards.iter().cloned().reduce(|acc, g| {
        let sp = g.span();
        Expr::Binary(BinOp::And, Box::new(acc), Box::new(g), sp)
    });
    let mut names: BTreeMap<String, String> = BTreeMap::new();
    for st in &c.states {
        names.insert(st.name.clone(), lifted(&st.name, n));
    }
    for a in &c.actions {
        names.insert(a.name.clone(), lifted(&a.name, n));
    }
    if ctx.each_depth == 0 {
        for r in &child_data_resources {
            names.insert(r.name.clone(), lifted(&r.name, n));
        }
        for m in &c.mutations {
            names.insert(m.name.clone(), lifted(&m.name, n));
        }
    }
    for st in &c.states {
        child_subst.insert(st.name.clone(), Expr::Ident(names[&st.name].clone(), *span));
    }
    // Its device facts read the root's one resource for them; bounded non-device
    // resources and mutations read their lifted root declarations.
    for r in c.resources.iter().filter(|r| super::reads_device(r)) {
        child_subst.insert(
            r.name.clone(),
            Expr::Ident(super::hoisted(&c.name, &r.name), *span),
        );
    }
    if ctx.each_depth == 0 {
        for r in &child_data_resources {
            child_subst.insert(r.name.clone(), Expr::Ident(names[&r.name].clone(), r.span));
        }
        for m in &c.mutations {
            child_subst.insert(m.name.clone(), Expr::Ident(names[&m.name].clone(), m.span));
        }
    }
    let value_names = value_names(c);
    // Closure-convert child props/injects into hidden action
    // parameters. A handler evaluates these curried arguments
    // at its exact node site, so intervening `if`/`match`
    // frames and arbitrarily nested rows cannot change what the
    // lifted action reads.
    let captures: Vec<(Param, Expr, String)> = c
        .props
        .iter()
        .chain(&c.injects)
        .filter(|prop| !prop.ty.as_ref().is_some_and(is_action))
        .enumerate()
        .map(|(i, prop)| {
            let hidden = format!("@capture:{n}:{i}");
            (
                Param {
                    name: hidden.clone(),
                    ty: prop.ty.clone(),
                    default: None,
                    span: prop.span,
                },
                child_subst[&prop.name].clone(),
                prop.name.clone(),
            )
        })
        .collect();
    // An action prop or injected action an action calls (LLP
    // 1089 D7): the action it names and the arguments it was
    // curried with, captured as the props above are (they are
    // the parent's), and where it was bound.
    let mut captures = captures;
    let mut called: BTreeMap<String, (String, Vec<Expr>, crate::Span)> = BTreeMap::new();
    for (pi, prop) in c.props.iter().chain(&c.injects).enumerate() {
        let is_action =
            matches!(prop.ty.as_ref(), Some(TypeExpr::Named(name, _)) if name == "action");
        let used = is_action
            && !crate::HOST_COMMANDS.contains(&prop.name.as_str())
            && c.actions.iter().any(|a| commands(&a.body, &prop.name));
        let Some(value) = child_subst.get(&prop.name).filter(|_| used) else {
            continue;
        };
        let (target, curried) = match value {
            Expr::Ident(target, _) => (target.clone(), Vec::new()),
            Expr::Call(target, curried, _) => (target.clone(), curried.clone()),
            other => {
                ctx.refuse(
                                "syntax-call-target",
                                format!("`{}` is called by an action, so it must name an action, as `{}=act` or `{}=act(args)` does", prop.name, prop.name, prop.name),
                                other.span(),
                            );
                // Keep the call marked; an unknown command here would only
                // repeat this binding's refusal in the child's body.
                ("?".into(), Vec::new())
            }
        };
        let binding = args
            .iter()
            .find(|a| a.name == prop.name)
            .map_or(value.span(), |a| a.span);
        let mut held = Vec::new();
        for (j, arg) in curried.into_iter().enumerate() {
            let hidden = format!("@capture:{n}:a{pi}:{j}");
            held.push(Expr::Ident(hidden.clone(), prop.span));
            captures.push((
                Param {
                    name: hidden,
                    ty: None,
                    default: None,
                    span: prop.span,
                },
                arg,
                String::new(),
            ));
        }
        called.insert(prop.name.clone(), (target, held, binding));
    }
    for action in &c.actions {
        child_subst.insert(
            action.name.clone(),
            Expr::Call(
                names[&action.name].clone(),
                captures.iter().map(|(_, value, _)| value.clone()).collect(),
                *span,
            ),
        );
    }
    // Resolve derives in the child's own scope before substituting
    // parent expressions for props. That distinction is what
    // keeps a parent `a` passed through a prop from being mistaken
    // for the child's derive `a`.
    // A resolved derive reads no other derive by name, so every
    // one is substituted against the same props, states and actions.
    let records = ctx.records;
    let derives = resolved_derives(c).unwrap_or_else(|e| {
        ctx.errors.push(e);
        c.derives.iter().map(|d| (d, absent(d.span))).collect()
    });
    // Visit-owned resources declared on a declarative route component: lift
    // each non-device resource into a root `each` resource keyed by `@rv.id`
    // over the route's active visits, so concurrent visits own independent
    // request lifecycles and cross-entity `replace`/Back retire them cleanly.
    let mut lifted_resources: BTreeMap<String, String> = BTreeMap::new();
    let mut action_resource_lookups: Vec<(String, Expr)> = Vec::new();
    let data_resources: Vec<&ResourceDecl> = c
        .resources
        .iter()
        .filter(|r| !super::reads_device(r))
        .collect();
    if !data_resources.is_empty() && (is_bound_route || is_route_comp) {
        if let Some((routes_decl, row, route_name, entry_var)) = bound_route_match {
            let visits_expr = super::routes::route_visits_expr(routes_decl, &route_name, *span);
            let mut visit_subst: BTreeMap<String, Expr> = BTreeMap::new();
            for attr in super::routes::route_component_args_for_var(ctx.file, row, &c.name, "@rv") {
                visit_subst.insert(attr.name, attr.value);
            }
            for p in &c.injects {
                if !p.ty.as_ref().is_some_and(is_action) {
                    if let Some(expr) = child_subst.get(&p.name) {
                        visit_subst.insert(p.name.clone(), expr.clone());
                    }
                }
            }
            for r in c.resources.iter().filter(|r| super::reads_device(r)) {
                visit_subst.insert(
                    r.name.clone(),
                    Expr::Ident(super::hoisted(&c.name, &r.name), *span),
                );
            }
            let own_blocked: BTreeSet<&str> = c
                .states
                .iter()
                .map(|s| s.name.as_str())
                .chain(data_resources.iter().map(|r| r.name.as_str()))
                .collect();
            for (d, dexpr) in &derives {
                if !expr_mentions_any(dexpr, &own_blocked) {
                    let mut vs = Subst::new(&visit_subst, records).with_value_only(&value_names);
                    let resolved_d = subst_expr(dexpr, &mut vs);
                    visit_subst.insert(d.name.clone(), resolved_d);
                }
            }
            let visit_capture = format!("@capture:{n}:visit");
            captures.push((
                Param {
                    name: visit_capture.clone(),
                    ty: Some(TypeExpr::Named("number".into(), *span)),
                    default: None,
                    span: *span,
                },
                Expr::Member(
                    Box::new(Expr::Ident(entry_var.clone(), *span)),
                    "id".into(),
                    *span,
                ),
                String::new(),
            ));
            for action in &c.actions {
                child_subst.insert(
                    action.name.clone(),
                    Expr::Call(
                        names[&action.name].clone(),
                        captures.iter().map(|(_, value, _)| value.clone()).collect(),
                        *span,
                    ),
                );
            }
            for r in &data_resources {
                let lifted_name = lifted(&r.name, n);
                let mut vs = Subst::new(&visit_subst, records).with_value_only(&value_names);
                let r_args = r.args.iter().map(|a| subst_expr(a, &mut vs)).collect();
                let r_gate = r.gate.as_ref().map(|g| subst_expr(g, &mut vs));
                ctx.extra_resources.push(ResourceDecl {
                    name: lifted_name.clone(),
                    source: r.source.clone(),
                    args: r_args,
                    identity: r.identity,
                    each: Some(crate::ast::ResourceEach {
                        item: "@rv".into(),
                        list: visits_expr.clone(),
                        key: Some(Expr::Member(
                            Box::new(Expr::Ident("@rv".into(), r.span)),
                            "id".into(),
                            r.span,
                        )),
                        span: r.span,
                    }),
                    gate: r_gate,
                    shape: r.shape.clone(),
                    placeholder: None,
                    transient: r.transient,
                    keep: false,
                    span: r.span,
                });
                let fallback = super::routes::zero_expr_for_type(
                    &r.shape,
                    r.placeholder.as_ref(),
                    ctx.file,
                    r.span,
                );
                let view_lookup = super::routes::route_resource_lookup_expr(
                    &visits_expr,
                    &lifted_name,
                    Expr::Member(
                        Box::new(Expr::Ident(entry_var.clone(), r.span)),
                        "id".into(),
                        r.span,
                    ),
                    fallback.clone(),
                    r.span,
                );
                let action_lookup = super::routes::route_resource_lookup_expr(
                    &visits_expr,
                    &lifted_name,
                    Expr::Ident(visit_capture.clone(), r.span),
                    fallback,
                    r.span,
                );
                ctx.thunks.push(Thunk {
                    name: format!("@route_res:{}#{n}", r.name),
                    expr: view_lookup.clone(),
                    owner,
                    instance,
                    span: r.span,
                });
                lifted_resources.insert(r.name.clone(), lifted_name);
                child_subst.insert(r.name.clone(), view_lookup);
                action_resource_lookups.push((r.name.clone(), action_lookup));
            }
        } else {
            ctx.refuse(
                "syntax-route-resource-place",
                format!(
                    "`{name}` declares a route resource, so it may only be rendered by `routes` `outlet`"
                ),
                *span,
            );
        }
    }
    let resolved: Vec<Expr> = {
        let mut base = Subst::new(&child_subst, records)
            .with_value_only(&value_names)
            .with_resources(&lifted_resources);
        derives
            .iter()
            .map(|(_, expr)| subst_expr(expr, &mut base))
            .collect()
    };
    for ((derive, _), expr) in derives.iter().zip(resolved) {
        ctx.thunks.push(Thunk {
            name: lifted(&derive.name, n),
            expr: expr.clone(),
            owner,
            instance,
            span: derive.span,
        });
        child_subst.insert(derive.name.clone(), expr);
    }
    let mut child = Subst::new(&child_subst, records)
        .with_value_only(&value_names)
        .with_resources(&lifted_resources);
    for st in &c.states {
        let is_persisted = ctx.each_depth == 0 && c.persists(&st.name);
        let st_owner = if is_persisted {
            Owner::Root
        } else if ctx.each_depth == 0 && has_effects {
            Owner::Instance
        } else {
            owner
        };
        ctx.extra_states.push((
            Binding {
                name: names[&st.name].clone(),
                expr: subst_expr(&st.expr, &mut child),
                span: st.span,
            },
            st_owner,
            instance,
        ));
    }
    if ctx.each_depth == 0 {
        for p in &c.persist {
            if let Some(lifted_name) = names.get(&p.name) {
                ctx.extra_persist.push(Persist {
                    name: lifted_name.clone(),
                    span: p.span,
                });
            }
        }
    }
    for a in &c.actions {
        let mut action_subst = BTreeMap::new();
        for (param, _, source_name) in captures.iter().filter(|(_, _, n)| !n.is_empty()) {
            action_subst.insert(
                source_name.clone(),
                Expr::Ident(param.name.clone(), param.span),
            );
        }
        for st in &c.states {
            action_subst.insert(
                st.name.clone(),
                Expr::Ident(names[&st.name].clone(), st.span),
            );
        }
        for r in c.resources.iter().filter(|r| super::reads_device(r)) {
            action_subst.insert(
                r.name.clone(),
                Expr::Ident(super::hoisted(&c.name, &r.name), r.span),
            );
        }
        if ctx.each_depth == 0 {
            if !is_bound_route {
                for r in &child_data_resources {
                    action_subst
                        .insert(r.name.clone(), Expr::Ident(names[&r.name].clone(), r.span));
                }
            }
            for m in &c.mutations {
                action_subst.insert(m.name.clone(), Expr::Ident(names[&m.name].clone(), m.span));
            }
        }
        for (rname, lookup) in &action_resource_lookups {
            action_subst.insert(rname.clone(), lookup.clone());
        }
        let resolved: Vec<Expr> = {
            let mut base = Subst::new(&action_subst, records)
                .with_value_only(&value_names)
                .with_resources(&lifted_resources);
            derives
                .iter()
                .map(|(_, expr)| subst_expr(expr, &mut base))
                .collect()
        };
        for ((derive, _), expr) in derives.iter().zip(resolved) {
            action_subst.insert(derive.name.clone(), expr);
        }
        // A callee of this component reads these names as its
        // caller does: its body is substituted with all of them.
        let component_names = action_subst.clone();
        // An action's declared parameters are still the
        // innermost binders and shadow same-named captures.
        for param in &a.params {
            action_subst.remove(&param.name);
        }
        let body = subst_stmts(
            &a.body,
            &mut Subst::new(&action_subst, records)
                .with_value_only(&value_names)
                .with_resources(&lifted_resources)
                .into_calls(&component_names),
            &names,
        );
        let held: Vec<(String, crate::Span)> = captures
            .iter()
            .map(|(param, _, _)| (param.name.clone(), param.span))
            .collect();
        ctx.extra_actions.push((
            Action {
                name: names[&a.name].clone(),
                params: captures
                    .iter()
                    .map(|(param, _, _)| param.clone())
                    .chain(a.params.iter().cloned())
                    .collect(),
                requires: Vec::new(),
                body: call_marked(with_captures(body, &held), &called),
                span: a.span,
            },
            instance,
        ));
    }
    if ctx.each_depth == 0 && non_route_effects {
        let bounded_resources: &[&ResourceDecl] = if is_bound_route {
            &[]
        } else {
            &child_data_resources
        };
        lift_bounded_effects(
            bounded_resources,
            c,
            n,
            instance,
            &names,
            &captures,
            mounted_guard.as_ref(),
            &mut child,
            ctx,
        );
    }
    if !children.is_empty() && !c.slot {
        ctx.refuse(
            "syntax-no-slot",
            format!("`{name}` declares no `slot`, so nothing can be indented under it"),
            children[0].span(),
        );
    }
    // The fill is the use site's: inlined in this scope, at each
    // `children` node of the child's view that renders it.
    let fill = (c.slot && !ctx.discarded_slots.contains(name)).then(|| {
        Rc::new(Fill {
            nodes: children.clone(),
            subst: subst.map().clone(),
            value_only: subst.value_only.clone(),
            provides: ctx.provides.clone(),
            outer: ctx.fill.clone(),
            instance: ctx.instance,
            path: ctx.path.clone(),
        })
    });
    // Rename only the view: declarations were lifted above.
    let mut renamed = rename_nodes(&c.view, &BTreeMap::new(), n, ctx.discarded_slots);
    share_instance_props(c, &mut renamed, &child_subst, &derives, &value_names, ctx);
    let provides = c
        .provides
        .iter()
        .map(|b| (b.name.clone(), subst_expr(&b.expr, &mut child)))
        .collect();
    Some(Prepared {
        view: renamed,
        subst: child_subst,
        resources: lifted_resources,
        value_only: value_names,
        fill,
        instance,
        provides,
    })
}

fn expr_mentions_any(expr: &Expr, names: &BTreeSet<&str>) -> bool {
    match expr {
        Expr::Ident(n, _) => names.contains(n.as_str()),
        _ => expr.scoped_operands().any(|(child, binds)| {
            !binds.iter().any(|b| names.contains(b)) && expr_mentions_any(child, names)
        }),
    }
}

/// Share the instance's repeated computed prop and inject reads in its
/// renamed view (`share_view_props`).
fn share_instance_props(
    c: &Component,
    renamed: &mut [Node],
    child_subst: &BTreeMap<String, Expr>,
    derives: &[(&Binding, Expr)],
    value_names: &BTreeSet<String>,
    ctx: &Ctx<'_>,
) {
    let shared: BTreeSet<_> = c
        .props
        .iter()
        .chain(&c.injects)
        .filter(|p| !p.ty.as_ref().is_some_and(is_action))
        .filter(|p| computed(&child_subst[&p.name]))
        .filter(|p| !reads_clock(&child_subst[&p.name], ctx.file, &mut BTreeSet::new()))
        .map(|p| p.name.clone())
        .collect();
    if shared.is_empty() {
        return;
    }
    let derive_map = derives
        .iter()
        .map(|(d, e)| (d.name.clone(), e.clone()))
        .collect();
    let mut derive_subst = Subst::new(&derive_map, ctx.records).with_value_only(value_names);
    let actions = c
        .actions
        .iter()
        .map(|a| a.name.clone())
        .chain(
            c.props
                .iter()
                .chain(&c.injects)
                .filter(|p| p.ty.as_ref().is_some_and(is_action))
                .map(|p| p.name.clone()),
        )
        .collect();
    share_view_props(renamed, &mut derive_subst, &shared, &actions, ctx.file);
}

fn computed(mut e: &Expr) -> bool {
    while let Expr::Typed(inner, _, _) = e {
        e = inner;
    }
    !matches!(
        e,
        Expr::Ident(..) | Expr::Number(..) | Expr::Str(..) | Expr::Bool(..) | Expr::None(_)
    )
}

fn reads_clock(e: &Expr, file: &File, seen: &mut BTreeSet<String>) -> bool {
    match e {
        Expr::Call(name, _, _) if name == "performanceNow" => return true,
        Expr::Call(name, _, _) => {
            if seen.insert(format!("fn:{name}")) {
                if let Some(f) = file.fns.iter().find(|f| &f.name == name) {
                    if reads_clock(&f.body, file, seen) {
                        return true;
                    }
                }
            }
        }
        Expr::Ident(name, _) if seen.insert(format!("derive:{name}")) => {
            if let Some(d) = file.components[0].derives.iter().find(|d| &d.name == name) {
                if reads_clock(&d.expr, file, seen) {
                    return true;
                }
            }
        }
        _ => {}
    }
    e.operands().any(|e| reads_clock(e, file, seen))
}

/// Sharing stays within one binding, and so within one evaluation: the plan
/// has no value two bindings read, and only a binding's own refusal unsets
/// it, where a region subject's fails the render. A forwarded argument is one
/// expression wherever the callee reads it, its handlers included, so its
/// `let` is evaluated with it. Handlers keep their event-time reads, and an
/// action reference keeps the shape its callee calls.
fn share_view_props(
    nodes: &mut [Node],
    derives: &mut Subst<'_, Expr>,
    shared: &BTreeSet<String>,
    actions: &BTreeSet<String>,
    file: &File,
) {
    let names_action =
        |e: &Expr| matches!(e, Expr::Ident(n, _) | Expr::Call(n, _, _) if actions.contains(n));
    for node in nodes {
        let mut share = |e: &Expr| derives::share_props(&subst_expr(e, derives), shared);
        match node {
            Node::Element {
                tag,
                positional,
                attrs,
                ..
            } => {
                for e in positional {
                    *e = map_positional(tag, e, &mut share);
                }
                for attr in attrs {
                    if names_action(&attr.value) {
                        continue;
                    }
                    attr.value = map_attr_value(attr, &mut share);
                }
            }
            Node::When { cond, .. } => *cond = share(cond),
            Node::Each { list, key, .. } => {
                *list = share(list);
                *key = share(key);
            }
            Node::Match { subject, .. } => *subject = share(subject),
            Node::Use { name, args, .. } => {
                let callee = file.components.iter().find(|c| &c.name == name);
                for arg in args {
                    let value = callee.is_some_and(|c| {
                        c.props
                            .iter()
                            .any(|p| p.name == arg.name && !p.ty.as_ref().is_some_and(is_action))
                    });
                    if value && !names_action(&arg.value) {
                        arg.value = share(&arg.value);
                    }
                }
            }
            Node::Children { .. } => {}
        }
        for children in node.child_lists_mut() {
            share_view_props(children, derives, shared, actions, file);
        }
    }
}

// The least fixed point matters for cycles: a slot reached again through a
// recursive component only renders a fill if another path reaches `children`.
// Each component is scanned once per newly proven renderer, so empty fills
// cannot cause an unbounded recursive search during the depth preflight.
pub(super) fn discarded_slots(file: &crate::File) -> BTreeSet<String> {
    let mut rendered = BTreeSet::new();
    loop {
        let mut changed = false;
        for component in &file.components {
            if component.slot
                && !rendered.contains(&component.name)
                && renders_fill(&component.view, &rendered)
            {
                rendered.insert(component.name.clone());
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    file.components
        .iter()
        // A slotless component renders no fill either: its children are an
        // error (`syntax-no-slot`), refused before they are copied.
        .filter(|component| !component.slot || !rendered.contains(&component.name))
        .map(|component| component.name.clone())
        .collect()
}

fn renders_fill(nodes: &[Node], rendered: &BTreeSet<String>) -> bool {
    let mut pending: Vec<_> = nodes.iter().collect();
    while let Some(node) = pending.pop() {
        match node {
            Node::Children { .. } => return true,
            Node::Element { children, .. } => pending.extend(children),
            Node::When {
                then, otherwise, ..
            } => pending.extend(then.iter().chain(otherwise)),
            Node::Each { body, .. } => pending.extend(body),
            Node::Match { some, none, .. } => pending.extend(some.1.iter().chain(none)),
            Node::Use { name, children, .. } => {
                if !children.is_empty() && rendered.contains(name) {
                    pending.extend(children);
                }
            }
        }
    }
    false
}

fn exceeds_site_budget(
    nodes: &[Node],
    file: &crate::File,
    discarded_slots: &BTreeSet<String>,
    parent_depth: usize,
) -> bool {
    let mut pending: Vec<_> = nodes.iter().map(|node| (node, parent_depth)).collect();
    while let Some((node, parent_depth)) = pending.pop() {
        let depth =
            parent_depth + usize::from(!matches!(node, Node::Use { .. } | Node::Children { .. }));
        if depth > 256 {
            return true;
        }
        match node {
            Node::Element { children, .. } => {
                pending.extend(children.iter().map(|child| (child, depth)));
            }
            Node::When {
                then, otherwise, ..
            } => {
                pending.extend(then.iter().chain(otherwise).map(|child| (child, depth)));
            }
            Node::Each { body, .. } => {
                pending.extend(body.iter().map(|child| (child, depth)));
            }
            Node::Match { some, none, .. } => {
                pending.extend(some.1.iter().chain(none).map(|child| (child, depth)));
            }
            // A discarded slot fill is neither renamed nor emitted. Count a
            // fill only when the callee renders it, including forwarded slots.
            Node::Use { name, children, .. } => {
                if let Some(component) = file.components.iter().find(|c| &c.name == name) {
                    if component.slot && !discarded_slots.contains(name) {
                        pending.extend(children.iter().map(|child| (child, depth)));
                    }
                }
            }
            Node::Children { .. } => {}
        }
    }
    false
}

/// Lift non-device `resource`, `mutation`, and `task` declarations of a bounded child use
/// (`each_depth == 0`) into the expanded root with mount-guard fencing (`LLP 1191` S4b,
/// `LLP 1217.000` D3/D4).
#[allow(clippy::too_many_arguments)]
fn lift_bounded_effects(
    child_data_resources: &[&ResourceDecl],
    c: &Component,
    n: u32,
    instance: u32,
    names: &BTreeMap<String, String>,
    captures: &[(Param, Expr, String)],
    mounted_guard: Option<&Expr>,
    child: &mut Subst<'_, Expr>,
    ctx: &mut Ctx<'_>,
) {
    let conjoin =
        |guard: Option<&Expr>, inner: Option<Expr>, span: crate::Span| match (guard, inner) {
            (Some(g), Some(e)) => Some(Expr::Binary(
                BinOp::And,
                Box::new(g.clone()),
                Box::new(e),
                span,
            )),
            (Some(g), None) => Some(g.clone()),
            (None, Some(e)) => Some(e),
            (None, None) => None,
        };
    let mut wrap_idx = 0u32;
    let mut bind_zero_arg = |target: &str,
                             label: &str,
                             guard: Option<&Expr>,
                             span: crate::Span,
                             ctx: &mut Ctx<'_>|
     -> String {
        let lifted_target = names
            .get(target)
            .cloned()
            .unwrap_or_else(|| target.to_string());
        if captures.is_empty() && guard.is_none() {
            return lifted_target;
        }
        wrap_idx += 1;
        let wrapper = format!("__bound_{label}_{wrap_idx}#{n}");
        let call_args: Vec<Expr> = captures.iter().map(|(_, expr, _)| expr.clone()).collect();
        let call_stmt = Stmt::Call {
            action: format!("{}{}", super::calls::MARK, lifted_target),
            authored: 0,
            curried: call_args.len(),
            args: call_args,
            body: Vec::new(),
            binding: Some(span),
            span,
        };
        let body = match guard {
            Some(g) => vec![Stmt::If {
                cond: g.clone(),
                then: vec![call_stmt],
                otherwise: Vec::new(),
                span,
            }],
            None => vec![call_stmt],
        };
        ctx.extra_actions.push((
            Action {
                name: wrapper.clone(),
                params: Vec::new(),
                requires: Vec::new(),
                body,
                span,
            },
            instance,
        ));
        wrapper
    };
    for r in child_data_resources {
        let args = r.args.iter().map(|a| subst_expr(a, child)).collect();
        let each = r.each.as_ref().map(|e| ResourceEach {
            item: e.item.clone(),
            list: subst_expr(&e.list, child),
            key: e.key.as_ref().map(|k| subst_expr(k, child)),
            span: e.span,
        });
        let gate = conjoin(
            mounted_guard,
            r.gate.as_ref().map(|g| subst_expr(g, child)),
            r.span,
        );
        ctx.extra_resources.push(ResourceDecl {
            name: names[&r.name].clone(),
            source: r.source.clone(),
            args,
            identity: r.identity,
            shape: r.shape.clone(),
            placeholder: r.placeholder.clone(),
            each,
            transient: r.transient,
            keep: r.keep,
            gate,
            span: r.span,
        });
    }
    for m in &c.mutations {
        let refreshes = m
            .refreshes
            .iter()
            .map(|(rname, rspan)| {
                (
                    names.get(rname).cloned().unwrap_or_else(|| rname.clone()),
                    *rspan,
                )
            })
            .collect();
        let then = m.then.as_ref().map(|(aname, aspan)| {
            (
                bind_zero_arg(aname, "then", mounted_guard, *aspan, ctx),
                *aspan,
            )
        });
        ctx.extra_mutations.push(MutationDecl {
            name: names[&m.name].clone(),
            shape: m.shape.clone(),
            mode: m.mode,
            refreshes,
            then,
            span: m.span,
        });
    }
    for t in &c.tasks {
        let gate = conjoin(
            mounted_guard,
            t.gate.as_ref().map(|g| subst_expr(g, child)),
            t.span,
        );
        let key = t.key.as_ref().map(|k| subst_expr(k, child));
        let timer_action = bind_zero_arg(&t.timer.1, "task", None, t.timer.2, ctx);
        let options = t
            .options
            .iter()
            .map(|(k, v, sp)| (k.clone(), subst_expr(v, child), *sp))
            .collect();
        ctx.extra_tasks.push(Task {
            name: lifted(&t.name, n),
            kind: t.kind,
            gate,
            key,
            timer: (subst_expr(&t.timer.0, child), timer_action, t.timer.2),
            options,
            span: t.span,
        });
    }
    if let Some(guard) = mounted_guard {
        if !c.mutations.is_empty() {
            let act_name = format!("__unmount_act#{n}");
            let body = c
                .mutations
                .iter()
                .map(|m| Stmt::Command {
                    name: crate::CANCEL_CMD.into(),
                    args: vec![Expr::Ident(names[&m.name].clone(), m.span)],
                    span: m.span,
                })
                .collect();
            ctx.extra_actions.push((
                Action {
                    name: act_name.clone(),
                    params: Vec::new(),
                    requires: Vec::new(),
                    body,
                    span: c.span,
                },
                instance,
            ));
            ctx.extra_tasks.push(Task {
                name: format!("__unmount#{n}"),
                kind: TaskKind::After,
                gate: Some(Expr::Unary(UnOp::Not, Box::new(guard.clone()), c.span)),
                key: None,
                timer: (Expr::Number(1.0, c.span), act_name, c.span),
                options: Vec::new(),
                span: c.span,
            });
        }
    }
}
