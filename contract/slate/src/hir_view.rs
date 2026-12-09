//! View-tree & fragment semantic checking submodule for Contract Slate HIR.
use super::*;

pub(super) fn check_fragment_in_def_scope(frag: &FragmentDecl, ctx: &mut CheckCtx<'_>) {
    let mut scope = BTreeMap::new();
    for (i, (pn, pt)) in frag.params.iter().enumerate() {
        scope.insert(pn.clone(), (i as u32, resolve_type_expr(pt, ctx.types)));
    }
    ctx.locals.push(scope);
    let empty_ifaces = BTreeMap::new();
    let empty_opt = BTreeSet::new();
    let mut dummy_flow = 0u64;
    let mut dummy_anchors = BTreeSet::new();
    check_view_nodes(
        &frag.view,
        ctx,
        &empty_ifaces,
        &empty_opt,
        &mut dummy_flow,
        &mut dummy_anchors,
    );
    ctx.locals.pop();
}

pub(super) fn check_view_nodes(
    nodes: &[ViewNode],
    ctx: &mut CheckCtx<'_>,
    callee_ifaces: &BTreeMap<String, ComponentInterface>,
    optimistic_slots: &BTreeSet<String>,
    prop_flows_to_load: &mut u64,
    seen_anchors: &mut BTreeSet<String>,
) {
    for node in nodes {
        match node {
            ViewNode::Hole(span) => {
                ctx.holes.push(HirHole {
                    span: *span,
                    expected: Ty::Named("ViewNode".into()),
                });
            }
            ViewNode::Let { name, expr, .. } => {
                let ty = ctx.infer_expr(expr, None);
                if ctx.locals.is_empty() {
                    ctx.locals.push(BTreeMap::new());
                }
                let scope = ctx.locals.last_mut().unwrap();
                let idx = scope.len() as u32;
                scope.insert(name.clone(), (idx, ty));
            }
            ViewNode::Element {
                tag,
                anchor,
                attrs,
                inline_content,
                children,
                span,
            } => {
                if let Some(id) = anchor {
                    if !seen_anchors.insert(id.clone()) {
                        ctx.diags.push(SlateDiag::new(
                            "H013",
                            format!("duplicate `#id` anchor `#{id}` in component scope"),
                            *span,
                        ));
                    }
                }
                // Check guard-derived control conflicts (`LLP 1225.000` D3).
                let mut bound_guarded = false;
                let mut has_manual_disabled = false;
                let mut has_manual_readonly = false;
                for a in attrs {
                    if is_pure_color_prop(&a.name) {
                        check_no_quoted_light_dark(&a.value, &a.name, ctx.diags);
                    }
                    ctx.infer_expr(&a.value, None);
                    if matches!(a.name.as_str(), "press" | "submit" | "input" | "change") {
                        let target_name = match &a.value {
                            Expr::Ident(hname, _) => Some(hname.as_str()),
                            Expr::Call { callee, .. } => match callee.as_ref() {
                                Expr::Ident(hname, _) => Some(hname.as_str()),
                                _ => None,
                            },
                            _ => None,
                        };
                        if let Some(hname) = target_name {
                            if ctx.defs.get(hname).is_some_and(|&(_, g)| g)
                                || ctx.events.contains_key(hname)
                            {
                                bound_guarded = true;
                            }
                        }
                    }
                    if a.name == "disabled" {
                        has_manual_disabled = true;
                    }
                    if a.name == "readOnly" || a.name == "readonly" {
                        has_manual_readonly = true;
                    }
                }
                if bound_guarded && (has_manual_disabled || has_manual_readonly) {
                    ctx.diags.push(SlateDiag::new(
                        "H014",
                        format!(
                            "manual `disabled`/`readOnly` attribute is refused on `{tag}` bound to a `when`-guarded `def` (`LLP 1225.000` D3)"
                        ),
                        *span,
                    ));
                }
                if let Some(ic) = inline_content {
                    ctx.infer_expr(ic, Some(&Ty::Str));
                }
                check_view_nodes(
                    children,
                    ctx,
                    callee_ifaces,
                    optimistic_slots,
                    prop_flows_to_load,
                    seen_anchors,
                );
            }
            ViewNode::ComponentUse {
                name,
                anchor,
                attrs,
                children,
                span,
            } => {
                if let Some(id) = anchor {
                    if !seen_anchors.insert(id.clone()) {
                        ctx.diags.push(SlateDiag::new(
                            "H013",
                            format!("duplicate `#id` anchor `#{id}` in component scope"),
                            *span,
                        ));
                    }
                }
                let callee = callee_ifaces.get(name);
                for (ai, a) in attrs.iter().enumerate() {
                    let expected_prop_ty = callee
                        .and_then(|ci| ci.props.iter().find(|(pn, _)| pn == &a.name))
                        .map(|(_, t)| t.clone());
                    let actual_ty = ctx.infer_expr(&a.value, expected_prop_ty.as_ref());
                    if let Some(exp) = &expected_prop_ty {
                        ctx.check_type_compat(
                            exp,
                            &actual_ty,
                            a.span,
                            &format!("prop `{name}.{}`", a.name),
                        );
                    }
                    if let Some(ci) = callee {
                        let prop_ord = ci
                            .props
                            .iter()
                            .position(|(pn, _)| pn == &a.name)
                            .unwrap_or(ai);
                        if prop_ord < 64 && (ci.prop_flows_to_load & (1u64 << prop_ord)) != 0 {
                            let mut refs = BTreeSet::new();
                            collect_expr_idents(&a.value, &mut refs);
                            for r in refs {
                                if optimistic_slots.contains(&r) {
                                    ctx.diags.push(SlateDiag::new(
                                        "H010",
                                        format!(
                                            "optimistic state `{r}` flows into `{name}.{}` which feeds a `load` gate/arg (`LLP 1227.003` D2.3)",
                                            a.name
                                        ),
                                        a.span,
                                    ));
                                }
                                if let Some((pidx, _)) = ctx.props.get(&r) {
                                    if *pidx < 64 {
                                        *prop_flows_to_load |= 1u64 << *pidx;
                                    }
                                }
                            }
                        }
                    }
                }
                check_view_nodes(
                    children,
                    ctx,
                    callee_ifaces,
                    optimistic_slots,
                    prop_flows_to_load,
                    seen_anchors,
                );
            }
            ViewNode::If {
                cond,
                then_children,
                elif_branches,
                else_children,
                ..
            } => {
                ctx.infer_expr(cond, Some(&Ty::Bool));
                check_view_nodes(
                    then_children,
                    ctx,
                    callee_ifaces,
                    optimistic_slots,
                    prop_flows_to_load,
                    seen_anchors,
                );
                for (c, b) in elif_branches {
                    ctx.infer_expr(c, Some(&Ty::Bool));
                    check_view_nodes(
                        b,
                        ctx,
                        callee_ifaces,
                        optimistic_slots,
                        prop_flows_to_load,
                        seen_anchors,
                    );
                }
                check_view_nodes(
                    else_children,
                    ctx,
                    callee_ifaces,
                    optimistic_slots,
                    prop_flows_to_load,
                    seen_anchors,
                );
            }
            ViewNode::For {
                item,
                index,
                list,
                key,
                body,
                empty,
                span,
            } => {
                if key.is_none() {
                    let is_collection = match list {
                        Expr::Ident(name, _) => ctx.is_resolved_collection(name),
                        _ => false,
                    };
                    if !is_collection {
                        ctx.diags.push(
                            SlateDiag::new(
                                "H029",
                                "`for` loop requires `key=...` unless iterating a declared store `collection` (`LLP 1229.005` D5.3)",
                                *span,
                            )
                            .with_fix("add `key=...` to the `for` header"),
                        );
                    }
                }
                let list_ty = ctx.infer_expr(list, None);
                let elem_ty = match ctx.resolve_alias(&list_ty) {
                    Ty::List(inner) => *inner,
                    _ => Ty::Unit,
                };
                let mut scope = BTreeMap::new();
                scope.insert(item.clone(), (0, elem_ty));
                if let Some(idx) = index {
                    scope.insert(idx.clone(), (1, Ty::Int));
                }
                ctx.locals.push(scope);
                if let Some(k) = key {
                    let key_ty = ctx.infer_expr(k, None);
                    if key_ty == Ty::Float {
                        ctx.diags.push(SlateDiag::new(
                            "H015",
                            "`float` is forbidden as a `for ... key=...` key (`LLP 1225.000` D7)",
                            *span,
                        ));
                    }
                }
                check_view_nodes(
                    body,
                    ctx,
                    callee_ifaces,
                    optimistic_slots,
                    prop_flows_to_load,
                    seen_anchors,
                );
                ctx.locals.pop();
                check_view_nodes(
                    empty,
                    ctx,
                    callee_ifaces,
                    optimistic_slots,
                    prop_flows_to_load,
                    seen_anchors,
                );
            }
            ViewNode::IfLet {
                name,
                expr,
                then_children,
                else_children,
                ..
            } => {
                let scrut = ctx.infer_expr(expr, None);
                let inner_ty = match scrut {
                    Ty::Option(inner) => *inner,
                    other => other,
                };
                let mut scope = BTreeMap::new();
                scope.insert(name.clone(), (0, inner_ty));
                ctx.locals.push(scope);
                check_view_nodes(
                    then_children,
                    ctx,
                    callee_ifaces,
                    optimistic_slots,
                    prop_flows_to_load,
                    seen_anchors,
                );
                ctx.locals.pop();
                check_view_nodes(
                    else_children,
                    ctx,
                    callee_ifaces,
                    optimistic_slots,
                    prop_flows_to_load,
                    seen_anchors,
                );
            }
            ViewNode::Match { subject, arms, .. } => {
                let st = ctx.infer_expr_mode(subject, None, true);
                let pats: Vec<&MatchPattern> = arms.iter().map(|(p, _)| p).collect();
                check_match_patterns(&st, &pats, ctx.sums, ctx.diags);
                for (pat, body) in arms {
                    let mut scope = BTreeMap::new();
                    bind_pattern_vars(pat, &st, ctx.sums, ctx.types, &mut scope);
                    ctx.locals.push(scope);
                    check_view_nodes(
                        body,
                        ctx,
                        callee_ifaces,
                        optimistic_slots,
                        prop_flows_to_load,
                        seen_anchors,
                    );
                    ctx.locals.pop();
                }
            }
            ViewNode::Chrome { body, .. } => {
                check_view_nodes(
                    body,
                    ctx,
                    callee_ifaces,
                    optimistic_slots,
                    prop_flows_to_load,
                    seen_anchors,
                );
            }
            ViewNode::WithStyle { attrs, body, .. } => {
                check_with_style_props(node, ctx.diags);
                for a in attrs {
                    if is_pure_color_prop(&a.name) {
                        check_no_quoted_light_dark(&a.value, &a.name, ctx.diags);
                    }
                    ctx.infer_expr(&a.value, None);
                }
                check_view_nodes(
                    body,
                    ctx,
                    callee_ifaces,
                    optimistic_slots,
                    prop_flows_to_load,
                    seen_anchors,
                );
            }
            ViewNode::SlotOutlet {
                params, fallback, ..
            } => {
                for (_, e) in params {
                    ctx.infer_expr(e, None);
                }
                check_view_nodes(
                    fallback,
                    ctx,
                    callee_ifaces,
                    optimistic_slots,
                    prop_flows_to_load,
                    seen_anchors,
                );
            }
            ViewNode::SlotFill {
                binders,
                inline_expr,
                body,
                ..
            } => {
                let mut scope = BTreeMap::new();
                for (i, b) in binders.iter().enumerate() {
                    scope.insert(b.clone(), (i as u32, Ty::Unit));
                }
                ctx.locals.push(scope);
                if let Some(e) = inline_expr {
                    ctx.infer_expr(e, None);
                }
                check_view_nodes(
                    body,
                    ctx,
                    callee_ifaces,
                    optimistic_slots,
                    prop_flows_to_load,
                    seen_anchors,
                );
                ctx.locals.pop();
            }
        }
    }
}
