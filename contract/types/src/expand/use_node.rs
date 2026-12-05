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
fn refuse_recursion(ctx: &mut Ctx<'_>, name: &str, at: usize, span: Span) {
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
    let Node::Use { name, .. } = node else {
        unreachable!("inline_use only receives uses")
    };
    let Some(prepared) = prepare_use(node, subst, ctx) else {
        return Ok(Vec::new());
    };
    let outer_fill = std::mem::replace(&mut ctx.fill, prepared.fill);
    let outer_instance = std::mem::replace(&mut ctx.instance, prepared.instance);
    // The child's `provide` section covers its whole view, after
    // the fill took the use site's (LLP 1035.005.000 D9).
    let outer_provides = ctx.provides.len();
    ctx.provides.extend(prepared.provides);
    ctx.depth += 1;
    ctx.path.push(name.clone());
    let records = ctx.records;
    let mut child = Subst::new(&prepared.subst, records).with_value_only(&prepared.value_only);
    let body = inline_nodes(&prepared.view, &mut child, ctx);
    ctx.path.pop();
    ctx.depth -= 1;
    ctx.provides.truncate(outer_provides);
    ctx.fill = outer_fill;
    ctx.instance = outer_instance;
    body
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
        .any(|p| !args.iter().any(|a| a.name == p.name))
    {
        ctx.refuse("syntax-missing-prop", c.missing_props_message(args), *span);
    }
    for p in &c.props {
        let Some(a) = args.iter().find(|a| a.name == p.name) else {
            child_subst.insert(p.name.clone(), absent(*span));
            continue;
        };
        // The argument is an expression in the parent's scope: substitute the parent's own substitutions first.
        let value = subst_expr(&a.value, subst);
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
    let instance = if ctx.capture_sites {
        let instance = ctx.instances.len() as u32;
        ctx.instances.push(Instance {
            component: name.clone(),
            parent: Some(ctx.instance),
            span: *span,
        });
        instance
    } else {
        0
    };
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
    let mut names: BTreeMap<String, String> = BTreeMap::new();
    for st in &c.states {
        names.insert(st.name.clone(), lifted(&st.name, n));
    }
    for a in &c.actions {
        names.insert(a.name.clone(), lifted(&a.name, n));
    }
    for r in c.resources.iter().filter(|r| !super::reads_device(r)) {
        let res_name = if ctx.used_resource_names.insert(r.name.clone()) {
            r.name.clone()
        } else {
            let unique = lifted(&r.name, n);
            ctx.used_resource_names.insert(unique.clone());
            unique
        };
        names.insert(r.name.clone(), res_name);
    }
    for m in &c.mutations {
        names.insert(m.name.clone(), lifted(&m.name, n));
    }
    for st in &c.states {
        child_subst.insert(st.name.clone(), Expr::Ident(names[&st.name].clone(), *span));
    }
    // Its device facts read the root's one resource for them; route-screen
    // resources and mutations lift into the root with automatic route gating.
    for r in &c.resources {
        if super::reads_device(r) {
            child_subst.insert(
                r.name.clone(),
                Expr::Ident(super::hoisted(&c.name, &r.name), *span),
            );
        } else {
            child_subst.insert(r.name.clone(), Expr::Ident(names[&r.name].clone(), *span));
        }
    }
    for m in &c.mutations {
        child_subst.insert(m.name.clone(), Expr::Ident(names[&m.name].clone(), *span));
    }
    let value_names = value_names(c);
    // Closure-convert child props/injects into hidden action
    // parameters. A handler evaluates these curried arguments
    // at its exact node site, so intervening `if`/`match`
    // frames and arbitrarily nested rows cannot change what the
    // lifted action reads.
    let mut captures: Vec<(Param, Expr, String)> = if c.actions.is_empty() {
        Vec::new()
    } else {
        c.props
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
                        span: prop.span,
                    },
                    child_subst[&prop.name].clone(),
                    prop.name.clone(),
                )
            })
            .collect()
    };
    // An action prop or injected action an action calls (LLP
    // 1089 D7): the action it names and the arguments it was
    // curried with, captured as the props above are (they are
    // the parent's), and where it was bound.
    let mut called: BTreeMap<String, (String, Vec<Expr>, Span)> = BTreeMap::new();
    if !c.actions.is_empty() {
        for (pi, prop) in c.props.iter().chain(&c.injects).enumerate() {
            let is_action =
                matches!(prop.ty.as_ref(), Some(TypeExpr::Named(name, _)) if name == "action");
            let used = is_action
                && !contract_syntax::HOST_COMMANDS.contains(&prop.name.as_str())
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
                        span: prop.span,
                    },
                    arg,
                    String::new(),
                ));
            }
            called.insert(prop.name.clone(), (target, held, binding));
        }
    }
    // Actions invoked by `mutation ... then <act>` or `task ... -> after(..., <act>)`
    // are called by the runtime with 0 arguments, so they cannot take hidden `@capture`
    // parameters; any prop they read is substituted in root scope via `lift_root_expr`.
    let root_callback_actions: BTreeSet<String> = if c.mutations.is_empty() && c.tasks.is_empty() {
        BTreeSet::new()
    } else {
        c.mutations
            .iter()
            .filter_map(|m| m.then.as_ref().map(|(act, _)| act.clone()))
            .chain(c.tasks.iter().map(|t| t.timer.1.clone()))
            .collect()
    };
    // Pure leaf actions that neither read any captured prop/inject/derive nor
    // participate in intra-component action calls need no hidden `@capture` parameters
    // (keeps routed input handlers like `NoteDetail::edit` capture-free for static web).
    let no_capture_actions: BTreeSet<String> = if captures.is_empty() {
        BTreeSet::new()
    } else {
        let mut forbidden: BTreeSet<&str> = captures
            .iter()
            .filter(|(_, _, s)| !s.is_empty())
            .map(|(_, _, s)| s.as_str())
            .collect();
        for d in &c.derives {
            forbidden.insert(d.name.as_str());
        }
        for k in called.keys() {
            forbidden.insert(k.as_str());
        }
        for act in &c.actions {
            forbidden.insert(act.name.as_str());
        }
        c.actions
            .iter()
            .filter(|a| {
                !root_callback_actions.contains(&a.name)
                    && !c.actions.iter().any(|other| commands(&other.body, &a.name))
                    && !stmts_mention_any(&a.body, &forbidden)
            })
            .map(|a| a.name.clone())
            .collect()
    };
    for action in &c.actions {
        if (!root_callback_actions.is_empty() && root_callback_actions.contains(&action.name))
            || (!no_capture_actions.is_empty() && no_capture_actions.contains(&action.name))
        {
            child_subst.insert(
                action.name.clone(),
                Expr::Ident(names[&action.name].clone(), *span),
            );
        } else {
            child_subst.insert(
                action.name.clone(),
                Expr::Call(
                    names[&action.name].clone(),
                    captures.iter().map(|(_, value, _)| value.clone()).collect(),
                    *span,
                ),
            );
        }
    }
    // Resolve derives in the child's own scope before substituting
    // parent expressions for props. That distinction is what
    // keeps a parent `a` passed through a prop from being mistaken
    // for the child's derive `a`.
    // A resolved derive reads no other derive by name, so every
    // one is substituted against the same props, states and actions.
    let records = ctx.records;
    let derives = if c.derives.is_empty() {
        Vec::new()
    } else {
        resolved_derives(c).unwrap_or_else(|e| {
            ctx.errors.push(e);
            c.derives.iter().map(|d| (d, absent(d.span))).collect()
        })
    };
    if !derives.is_empty() {
        let resolved: Vec<Expr> = {
            let mut base = Subst::new(&child_subst, records).with_value_only(&value_names);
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
    }
    let mut child = Subst::new(&child_subst, records).with_value_only(&value_names);
    // Lift route-screen non-device resources, mutations, and tasks into the root,
    // rewriting the enclosing route entry variable to `top(<slot>)` and adding an
    // automatic route gate when the resource depends on route parameters.
    let mut root_read_states: BTreeSet<String> = BTreeSet::new();
    let route_slot = ctx.file.routes.as_ref().map(|r| r.slot.as_str());
    let routes_tabbed = ctx
        .file
        .routes
        .as_ref()
        .is_some_and(|r| r.rows.iter().any(|row| row.tab));
    let active_route = ctx.active_route.as_ref();
    let lift_root_expr = |e: &Expr, child: &mut Subst<'_, Expr>| -> (Expr, BTreeSet<String>) {
        let sub = subst_expr(e, child);
        let mut params = BTreeSet::new();
        let lifted = if let (Some(slot), Some((route_name, entry_var))) = (route_slot, active_route)
        {
            super::routes::referenced_entry_params(&sub, entry_var, &mut params);
            if super::routes::mentions_ident(&sub, entry_var) {
                super::routes::entry_to_route_root(
                    &sub,
                    entry_var,
                    slot,
                    route_name,
                    routes_tabbed,
                    records,
                )
            } else {
                sub
            }
        } else {
            sub
        };
        (lifted, params)
    };
    for r in c.resources.iter().filter(|r| !super::reads_device(r)) {
        let mut ref_params = BTreeSet::new();
        let mut args = Vec::with_capacity(r.args.len());
        for a in &r.args {
            let (e, ps) = lift_root_expr(a, &mut child);
            ref_params.extend(ps);
            args.push(e);
        }
        let author_gate = r.gate.as_ref().map(|g| {
            let (e, ps) = lift_root_expr(g, &mut child);
            ref_params.extend(ps);
            e
        });
        let each = r.each.as_ref().map(|ea| {
            let (list, ps) = lift_root_expr(&ea.list, &mut child);
            ref_params.extend(ps);
            let key = ea.key.as_ref().map(|k| {
                let (ke, kps) = lift_root_expr(k, &mut child);
                ref_params.extend(kps);
                ke
            });
            contract_syntax::ResourceEach {
                item: ea.item.clone(),
                list,
                key,
                span: ea.span,
            }
        });
        let placeholder = r.placeholder.as_ref().map(|p| {
            let mut pargs = Vec::with_capacity(p.args.len());
            for a in &p.args {
                let (e, _) = lift_root_expr(a, &mut child);
                pargs.push(e);
            }
            contract_syntax::Placeholder {
                source: p.source.clone(),
                args: pargs,
                span: p.span,
            }
        });
        let gate = if !ref_params.is_empty() && each.is_none() {
            if let (Some(slot), Some((route_name, _))) = (route_slot, active_route) {
                let rg =
                    super::routes::route_gate(slot, route_name, &ref_params, routes_tabbed, r.span);
                match author_gate {
                    Some(ag) => Some(Expr::Binary(
                        contract_syntax::BinOp::And,
                        Box::new(rg),
                        Box::new(ag),
                        r.span,
                    )),
                    None => Some(rg),
                }
            } else {
                author_gate
            }
        } else {
            author_gate
        };
        for st in &c.states {
            let lifted_name = &names[&st.name];
            let reads_it = args
                .iter()
                .any(|e| super::routes::mentions_ident(e, lifted_name))
                || gate
                    .as_ref()
                    .is_some_and(|e| super::routes::mentions_ident(e, lifted_name))
                || each
                    .as_ref()
                    .is_some_and(|ea| super::routes::mentions_ident(&ea.list, lifted_name));
            if reads_it {
                root_read_states.insert(st.name.clone());
            }
        }
        ctx.extra_resources.push(ResourceDecl {
            name: names[&r.name].clone(),
            source: r.source.clone(),
            args,
            identity: r.identity,
            each,
            gate,
            shape: r.shape.clone(),
            placeholder,
            keep: r.keep,
            transient: r.transient,
            span: r.span,
        });
    }
    for m in &c.mutations {
        let refreshes = m
            .refreshes
            .iter()
            .map(|(target, sp)| {
                (
                    names.get(target).cloned().unwrap_or_else(|| target.clone()),
                    *sp,
                )
            })
            .collect();
        let then = m
            .then
            .as_ref()
            .map(|(act, sp)| (names.get(act).cloned().unwrap_or_else(|| act.clone()), *sp));
        ctx.extra_mutations.push(contract_syntax::MutationDecl {
            name: names[&m.name].clone(),
            shape: m.shape.clone(),
            mode: m.mode,
            refreshes,
            then,
            span: m.span,
        });
    }
    for t in &c.tasks {
        let (timer_expr, _) = lift_root_expr(&t.timer.0, &mut child);
        let timer_action = names
            .get(&t.timer.1)
            .cloned()
            .unwrap_or_else(|| t.timer.1.clone());
        let gate = t.gate.as_ref().map(|g| lift_root_expr(g, &mut child).0);
        let key = t.key.as_ref().map(|k| lift_root_expr(k, &mut child).0);
        let options = t
            .options
            .iter()
            .map(|(k, v, sp)| (k.clone(), lift_root_expr(v, &mut child).0, *sp))
            .collect();
        for st in &c.states {
            let lifted_name = &names[&st.name];
            let reads_it = super::routes::mentions_ident(&timer_expr, lifted_name)
                || gate
                    .as_ref()
                    .is_some_and(|e| super::routes::mentions_ident(e, lifted_name))
                || key
                    .as_ref()
                    .is_some_and(|e| super::routes::mentions_ident(e, lifted_name));
            if reads_it {
                root_read_states.insert(st.name.clone());
            }
        }
        ctx.extra_tasks.push(contract_syntax::Task {
            name: lifted(&t.name, n),
            kind: t.kind,
            gate,
            key,
            timer: (timer_expr, timer_action, t.timer.2),
            options,
            span: t.span,
        });
    }
    for st in &c.states {
        let st_owner = if root_read_states.contains(&st.name) {
            Owner::Root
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
    for a in &c.actions {
        let is_root_callback =
            !root_callback_actions.is_empty() && root_callback_actions.contains(&a.name);
        let is_no_capture = is_root_callback
            || (!no_capture_actions.is_empty() && no_capture_actions.contains(&a.name));
        let mut action_subst = BTreeMap::new();
        if is_no_capture {
            for (_, value, source_name) in captures.iter().filter(|(_, _, n)| !n.is_empty()) {
                let lifted_val = if let (Some(slot), Some((route_name, entry_var))) =
                    (route_slot, active_route)
                {
                    if super::routes::mentions_ident(value, entry_var) {
                        super::routes::entry_to_route_root(
                            value,
                            entry_var,
                            slot,
                            route_name,
                            routes_tabbed,
                            records,
                        )
                    } else {
                        value.clone()
                    }
                } else {
                    value.clone()
                };
                action_subst.insert(source_name.clone(), lifted_val);
            }
        } else {
            for (param, _, source_name) in captures.iter().filter(|(_, _, n)| !n.is_empty()) {
                action_subst.insert(
                    source_name.clone(),
                    Expr::Ident(param.name.clone(), param.span),
                );
            }
        }
        for st in &c.states {
            action_subst.insert(
                st.name.clone(),
                Expr::Ident(names[&st.name].clone(), st.span),
            );
        }
        for r in &c.resources {
            if super::reads_device(r) {
                action_subst.insert(
                    r.name.clone(),
                    Expr::Ident(super::hoisted(&c.name, &r.name), r.span),
                );
            } else {
                action_subst.insert(r.name.clone(), Expr::Ident(names[&r.name].clone(), r.span));
            }
        }
        for m in &c.mutations {
            action_subst.insert(m.name.clone(), Expr::Ident(names[&m.name].clone(), m.span));
        }
        if !derives.is_empty() {
            let resolved: Vec<Expr> = {
                let mut base = Subst::new(&action_subst, records).with_value_only(&value_names);
                derives
                    .iter()
                    .map(|(_, expr)| subst_expr(expr, &mut base))
                    .collect()
            };
            for ((derive, _), expr) in derives.iter().zip(resolved) {
                action_subst.insert(derive.name.clone(), expr);
            }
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
                .into_calls(&component_names),
            &names,
        );
        if is_no_capture {
            ctx.extra_actions.push((
                Action {
                    name: names[&a.name].clone(),
                    params: a.params.clone(),
                    requires: Vec::new(),
                    body: call_marked(body, &called),
                    span: a.span,
                },
                instance,
            ));
        } else {
            let held: Vec<(String, Span)> = captures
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
        value_only: value_names,
        fill,
        instance,
        provides,
    })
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
pub(super) fn discarded_slots(file: &File) -> BTreeSet<String> {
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

/// Whether any statement in `stmts` references an identifier or command in `names`.
fn stmts_mention_any(stmts: &[Stmt], names: &BTreeSet<&str>) -> bool {
    stmts.iter().any(|s| match s {
        Stmt::Assign { target, expr, .. } => {
            names.contains(target.as_str()) || expr_mentions_any(expr, names)
        }
        Stmt::Let { expr, .. } => expr_mentions_any(expr, names),
        Stmt::Send { source, args, .. } => {
            names.contains(source.as_str()) || args.iter().any(|e| expr_mentions_any(e, names))
        }
        Stmt::Refresh { .. } => false,
        Stmt::Command { name, args, .. } => {
            names.contains(name.as_str()) || args.iter().any(|e| expr_mentions_any(e, names))
        }
        Stmt::Call {
            action, args, body, ..
        } => {
            names.contains(action.as_str())
                || args.iter().any(|e| expr_mentions_any(e, names))
                || stmts_mention_any(body, names)
        }
        Stmt::If {
            cond,
            then,
            otherwise,
            ..
        } => {
            expr_mentions_any(cond, names)
                || stmts_mention_any(then, names)
                || stmts_mention_any(otherwise, names)
        }
        Stmt::Match {
            subject,
            some,
            none,
            ..
        } => {
            expr_mentions_any(subject, names)
                || stmts_mention_any(&some.1, names)
                || stmts_mention_any(none, names)
        }
    })
}

fn expr_mentions_any(e: &Expr, names: &BTreeSet<&str>) -> bool {
    names
        .iter()
        .any(|name| super::routes::mentions_ident(e, name))
}

fn exceeds_site_budget(
    nodes: &[Node],
    file: &File,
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
