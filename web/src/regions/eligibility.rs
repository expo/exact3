//! Which routed apps split, and which cold documents keep their whole activation.
use super::*;

pub(crate) fn can_defer(plan: &Plan) -> bool {
    // A local route move or stack expression can use earlier entries.
    crate::routes::input(plan)
        && !active::walk(plan, codes_for(plan, true, &stack_views(plan)))
            .iter()
            .any(|op| router_operation(plan, op))
}

/// The arms a later document of a shared publication is projected under: its own route's,
/// when the split is certain to replace its activation with a cold script. The split keeps
/// whole a document with a keyed stack view or one that needs the router, and every
/// document when a route-frame marker is guarded; those need every route's arms. Every
/// timer stands in for the cold ones, so no timer guard is evaluated twice.
pub(crate) fn own_selection(
    plan: &Plan,
    runner: &DevStyleSnapshot,
) -> Option<BTreeMap<u32, usize>> {
    #[cfg(test)]
    if plan.facts.publication_work.restrict_kept_documents {
        return Some(selection(plan, runner));
    }
    if guarded_frames(plan) {
        return None;
    }
    let arms = selection(plan, runner);
    let mut selected = plan.selection();
    selected.facts.route_arms = Some(arms.clone());
    let views = stack_views(&selected);
    let timers: Vec<_> = (0..plan.timers.iter().count()).collect();
    (views.is_empty() && !needs_router(&selected, &timers, &views)).then_some(arms)
}

/// Whether a route-frame marker sits under a route-name guard or an unbaked arm, so that
/// some route's template can lack it.
pub(super) fn guarded_frames(plan: &Plan) -> bool {
    let guards = name_guards(plan);
    plan.nodes.iter().any(|node| {
        if !crate::routes::entry_frame(plan, &node) {
            return false;
        }
        let (mut parent, mut arm) = (node.parent, node.arm);
        loop {
            if let Some(id) = arm {
                let region = plan.arm(id).region;
                if !plan.baked_arm(id)
                    || guards.indexed.contains(&region.0)
                    || guards.other.contains(&region.0)
                {
                    return true;
                }
                arm = plan.region(region).arm;
                continue;
            }
            let Some(id) = parent else {
                return false;
            };
            let node = plan.node(id);
            (parent, arm) = (node.parent, node.arm);
        }
    })
}

/// Repeated template manifest entries a publication may carry before it shares one.
pub(crate) const REPEATED_MANIFEST: usize = 8_192;

pub(crate) fn share_url(shells: usize, documents: usize, routes: usize) -> bool {
    // At eight parameter shells the shared request replaces at least seven
    // copies of the URL code. Without it, each scripted document repeats the
    // whole template manifest, an entry per route plus the continuation and
    // press loader, so the copies are capped at a fixed count (about 600 KB).
    shells >= 8 || documents * (routes + 2) > REPEATED_MANIFEST
}

// The continuation uses the existing route session unchanged. Owned visits,
// stored values and asynchronous sources retain their existing lowering.
pub(crate) fn eligible(plan: &Plan) -> bool {
    supports_deferred_regions(plan)
        && plan
            .routes
            .iter()
            .any(|r| r.render == exact_plan::RenderPolicy::Request)
}

/// A routed app that sends data, or reads data its route addresses, splits into shared modules
/// (LLP 1191 D2.3); see `data_split`. Sharing is what justifies the split: a mutating app's
/// documents share their commit machinery whatever their state or render policies, and an app
/// whose requests read the route shows each route its own data through code every route
/// repeats. A read whose request reads only local state draws nothing route-shaped, and a read
/// with a route rendered per request belongs to the deferred regions, whose cold documents keep
/// inline activation where LLP 1177.022 §4.4 measured it; both keep their activation inline.
/// Tabbed apps keep theirs too, and so do apps whose presses a held, replayed click cannot
/// stand in for: browser commands that need the press's own user activation, window modes and
/// height drags, none of which a browser check yet drives through the split.
pub(crate) fn data_eligible(plan: &Plan) -> bool {
    #[cfg(test)]
    if plan.facts.publication_work.exclude_data_regions {
        return supports_deferred_regions(plan) && plan.router.is_some();
    }
    let has_request_render = plan
        .routes
        .iter()
        .any(|route| route.render == exact_plan::RenderPolicy::Request);
    let has_static_pages = plan
        .routes
        .iter()
        .any(|route| crate::static_pages::is_static_pages_route(plan, route));
    // Admit zero-resource local-state apps only when they either have statically enumerated
    // `pages="@static"` routes (Curve E2) or scale past 8 routes (Curve B1/C), so small
    // 2-3 route local-state apps keep their existing inline HTML/JS layout (`route_tests`,
    // `sensitive_fields`).
    let authored_routes = plan.routes.iter().filter(|r| !r.notfound).count();
    let local_state_share = plan.resources.is_empty()
        && !has_request_render
        && (has_static_pages || authored_routes >= 8);
    plan.router.is_some()
        && (!plan.mutations.is_empty() || route_addressed(plan) || local_state_share)
        && !crate::commands::requires_sync_activation(plan)
        && !crate::window_mode::enabled(plan)
        && !crate::height_drag::releases(plan)
}

/// Whether a resource's request or gate reads the router, through any derive, and every route
/// renders as its documents do.
fn route_addressed(plan: &Plan) -> bool {
    #[cfg(test)]
    if plan.facts.publication_work.admit_local_reads {
        return !plan.resources.is_empty();
    }
    let Some(router) = plan.router else {
        return false;
    };
    if (plan.routes.iter()).any(|route| route.render == exact_plan::RenderPolicy::Request) {
        return false;
    }
    let inputs = plan
        .resources
        .iter()
        .flat_map(|r| active::resource_inputs(plan, r))
        .collect();
    active::walk(plan, inputs)
        .iter()
        .any(|op| op.op == Opcode::LoadSlot && op.args[0] == u64::from(router.0))
}

pub(super) fn supports_deferred_regions(plan: &Plan) -> bool {
    plan.router.is_some()
        && plan.resources.is_empty()
        && plan.mutations.is_empty()
        && !crate::commands::browser(plan)
        && !crate::window_mode::enabled(plan)
        && plan.slots.iter().all(|s| s.owner.is_none() && !s.persist)
        && plan.slots.iter().enumerate().all(|(i, s)| {
            plan.router == Some(exact_plan::SlotsId(i as u32))
                || matches!(
                    plan.type_(s.ty).kind,
                    exact_plan::TypeKind::Number
                        | exact_plan::TypeKind::String
                        | exact_plan::TypeKind::Bool
                ) && exact_plan::bytecode::is_literal(plan, plan.code(s.init))
        })
}

// The cold scalar view uses the baked markup for keyed stack views.
pub(crate) fn stack_views(plan: &Plan) -> BTreeSet<usize> {
    (0..plan.regions.len())
        .filter_map(|id| {
            let id = exact_plan::RegionsId(id as u32);
            let subject = crate::route_scroll::entry_tabs(plan, id)?.unwrap_or(id);
            let region = plan.region(subject);
            included(plan, region.parent, region.arm).then_some(subject.0 as usize)
        })
        .collect()
}

pub(crate) fn admit_stack_entry(plan: &Plan) -> Result<(), Box<exact_diag::Diagnostic>> {
    let views = stack_views(plan);
    if views.is_empty() {
        return Ok(());
    }
    let codes = node_codes(plan, true, &views);
    let (why, fix) = if reads_entry_fragment(plan, codes.clone()) {
        (
            "A keyed stack view needs fragment-aware route sessions",
            "Remove the fragment read or use a literal fragment link",
        )
    } else if !crate::routes::stateful(plan)
        && codes
            .iter()
            .any(|&code| crate::url_inputs::reads(plan, code, false).is_some())
    {
        (
            "A keyed stack view that reads the opening URL needs a route session",
            "Add a navigate handler that forwards the URL to the router",
        )
    } else {
        return Ok(());
    };
    Err(crate::diagnostic::refusal(crate::diagnostic::STATIC, why, fix).into())
}

pub(super) fn reads_entry_fragment(plan: &Plan, codes: Vec<Code>) -> bool {
    let Some((entry, ty)) = plan
        .types
        .iter()
        .enumerate()
        .find(|(_, ty)| plan.str(ty.name) == "Entry")
    else {
        return false;
    };
    let Some(fragment) = ty
        .fields
        .iter()
        .position(|id| plan.str(plan.fields[id.0 as usize].name) == "fragment")
    else {
        return false;
    };
    // An unrelated record can use the same field position.
    let unique = plan
        .types
        .iter()
        .enumerate()
        .all(|(id, ty)| id == entry || ty.fields.len as usize <= fragment);
    let ops = active::walk(plan, codes);
    std::iter::once(None)
        .chain(ops.iter().map(Some))
        .zip(&ops)
        .any(|(from, op)| {
            op.op == Opcode::Call && op.args[0] == Stdlib::Fragment as u64
                || op.op == Opcode::Field
                    && op.args[0] as usize == fragment
                    && (unique
                        || from.is_some_and(|from| {
                            from.pc < op.pc
                                && (from.op == Opcode::Call && from.args[0] == Stdlib::Top as u64
                                    || from.op == Opcode::LoadDerive
                                        && plan.derives[from.args[0] as usize].ty.0 as usize
                                            == entry)
                        }))
        })
}

// A cold entry has the current route projection only.
pub(super) fn needs_router(plan: &Plan, timers: &[usize], stack_views: &BTreeSet<usize>) -> bool {
    let mut codes = node_codes(plan, true, stack_views);
    codes.extend(
        timers
            .iter()
            .flat_map(|&i| timer_codes(plan, &plan.timers[i])),
    );
    if !stack_views.is_empty()
        && codes
            .iter()
            .any(|&code| crate::url_inputs::reads(plan, code, false).is_some())
    {
        return true;
    }
    let ops = active::walk(plan, codes);
    if uses_router_value(plan, &ops) {
        return true;
    }
    let writes = written_slots(&ops);
    plan.derives
        .iter()
        .filter(|d| d.owner.is_none() && !d.unsettled)
        .any(|d| {
            crate::derive::validation_candidate(plan, d.body)
                && !active::access(plan, d.body, Opcode::LoadSlot).is_disjoint(&writes)
                && uses_router_value(plan, &active::walk(plan, vec![d.body]))
        })
}

pub(super) fn uses_router_value(plan: &Plan, ops: &[exact_plan::bytecode::Instruction]) -> bool {
    ops.iter().enumerate().any(|(index, op)| {
        router_operation(plan, op)
            || op.op == Opcode::LoadSlot
                && plan.router.is_some_and(|id| u64::from(id.0) == op.args[0])
                // The emitter lowers a direct top(nav) to the cold projection.
                // The walk starts each new body at offset zero.
                && !ops.get(index + 1).is_some_and(|next| {
                    next.pc > op.pc
                        && next.op == Opcode::Call
                        && next.args[0] == Stdlib::Top as u64
                })
    })
}

pub(super) fn router_operation(plan: &Plan, op: &exact_plan::bytecode::Instruction) -> bool {
    writes_router(plan, op)
        || op.op == Opcode::Call
            && matches!(
                Stdlib::from_wire(op.args[0] as u8),
                Some(
                    Stdlib::Stack
                        | Stdlib::Push
                        | Stdlib::Replace
                        | Stdlib::Go
                        | Stdlib::Open
                        | Stdlib::Select
                        | Stdlib::Back
                        | Stdlib::Reset
                )
            )
}

pub(super) fn writes_router(plan: &Plan, op: &exact_plan::bytecode::Instruction) -> bool {
    op.op == Opcode::StoreSlot && plan.router.is_some_and(|id| u64::from(id.0) == op.args[0])
}
