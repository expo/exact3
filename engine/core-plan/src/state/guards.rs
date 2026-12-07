//! Compiled route guard admission, settled-resource latching, and whole-tab validation
//! (`LLP 1212` D1/D2, `LLP 1212.001` D1/D2).
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::vocab::no_std_prelude::*;
use alloc::collections::{BTreeMap, BTreeSet};
use exact_core_eval::Step;
use exact_plan::{Plan, SlotsId, Value};

use super::{Image, State};

/// Compiled route guard rule lowered into a session (`LLP 1212.001` D1/D2).
pub(super) struct RouteGuardSpec {
    pub(super) route: usize,
    pub(super) steps: Vec<Step>,
    pub(super) redirect_to: usize,
    pub(super) resources: Vec<usize>,
    pub(super) hold_slot: Option<SlotsId>,
}

/// 3-valued result of validating all retained tabs on a restored [`exact_route::Router`]
/// (`LLP 1212.001` D2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabGuardVerdict {
    Allow,
    Hold,
    Redirect,
}

/// Outcome of evaluating route guards during boot or turn settlement.
pub(super) enum GuardEval {
    Allow {
        hold_slot: Option<SlotsId>,
    },
    Hold {
        hold_slot: Option<SlotsId>,
    },
    Redirect {
        router: Value,
        hold_slot: Option<SlotsId>,
        is_reset: bool,
    },
    Refused,
}

/// Union of all root resource indices referenced by any guard in `guards`.
pub(super) fn guard_resources_set(guards: &[RouteGuardSpec]) -> BTreeSet<usize> {
    let mut out = BTreeSet::new();
    for g in guards {
        out.extend(g.resources.iter().copied());
    }
    out
}

/// First synthesized `@route_hold` slot among `guards`, if any guard is resource-backed.
pub(super) fn hold_slot(guards: &[RouteGuardSpec]) -> Option<SlotsId> {
    guards.iter().find_map(|g| g.hold_slot)
}

/// Format a guard redirect URL, preserving `orig_url` + `orig_fragment` across multi-hop
/// chains, encoding `#fragment` inside `?next=`, and defensively suppressing `?next=`
/// when `cur_route == target.name` (`LLP 1212.001` D1).
fn guard_redirect_url(
    plan: &Plan,
    cur_route: &str,
    orig_url: &str,
    orig_fragment: &str,
    target_idx: usize,
) -> String {
    let target = &plan.routes[target_idx];
    let target_name = plan.str(target.name);
    let mut url = plan.str(target.pattern).to_owned();
    if cur_route == target_name {
        return url;
    }
    let accepts_next =
        plan.route_params.iter().any(|rp| {
            rp.route.0 as usize == target_idx && rp.is_query && plan.str(rp.name) == "next"
        }) || plan.query_params.iter().any(|q| plan.str(q.name) == "next");
    if accepts_next && !url.contains("next=") {
        let mut full_orig = orig_url.to_owned();
        if !orig_fragment.is_empty() && !full_orig.contains('#') {
            full_orig.push('#');
            full_orig.push_str(orig_fragment);
        }
        let sep = if url.contains('?') { '&' } else { '?' };
        url.push(sep);
        url.push_str("next=");
        url.push_str(&exact_core_eval::routes::encode_uri_component(&full_orig));
    }
    url
}

enum SingleVerdict {
    Allow,
    Hold,
    Redirect(usize),
}

/// Evaluate all guards on `route_idx` outermost-to-innermost, short-circuiting on first
/// `Hold` or `Redirect`. Fails closed on any non-`Bool(true)` or trap (`LLP 1212.001` D1/D2).
fn eval_route_rules<const DATA: bool>(
    plan: &Plan,
    state: &State,
    changes: &BTreeMap<usize, Value>,
    settled: &BTreeSet<usize>,
    route_idx: usize,
) -> SingleVerdict {
    let Some(run) = state.run else {
        return SingleVerdict::Allow;
    };
    let mut scope = Image::<DATA>::new(state, changes);
    for g in state.route_guards.iter().filter(|g| g.route == route_idx) {
        if !g.resources.iter().all(|r| settled.contains(r)) {
            return SingleVerdict::Hold;
        }
        let allowed = matches!(run(&g.steps, plan, &mut scope), Ok(Value::Bool(true)));
        if !allowed {
            return SingleVerdict::Redirect(g.redirect_to);
        }
    }
    SingleVerdict::Allow
}

fn route_index(routes: &exact_core_eval::routes::Routes, name: &str) -> Option<usize> {
    routes.table.routes.iter().position(|r| r.name == name)
}

/// Check every visit on every retained tab of `router` (bottom to top, outermost to
/// innermost guards; `LLP 1212.001` D1/D2).
pub(super) fn check_all_tabs<const DATA: bool>(
    plan: &Plan,
    state: &State,
    changes: &BTreeMap<usize, Value>,
    settled: &BTreeSet<usize>,
    router: &exact_core_eval::routes::Router,
) -> TabGuardVerdict {
    if state.route_guards.is_empty() {
        return TabGuardVerdict::Allow;
    }
    let Some(routes) = state.routes.as_ref() else {
        return TabGuardVerdict::Allow;
    };
    let mut saw_hold = false;
    for tab in &router.tabs {
        for entry in &tab.stack {
            let Some(ridx) = route_index(routes, &entry.name) else {
                continue;
            };
            match eval_route_rules::<DATA>(plan, state, changes, settled, ridx) {
                SingleVerdict::Allow => {}
                SingleVerdict::Hold => saw_hold = true,
                SingleVerdict::Redirect(_) => return TabGuardVerdict::Redirect,
            }
        }
    }
    if saw_hold {
        TabGuardVerdict::Hold
    } else {
        TabGuardVerdict::Allow
    }
}

fn tab_root_name(table: &exact_core_eval::routes::Table, mut idx: usize) -> Option<&str> {
    loop {
        let r = table.routes.get(idx)?;
        if r.tab {
            return Some(r.name.as_str());
        }
        idx = r.parent?;
    }
}

/// Evaluate route guards for active and background tabs in a bounded DAG fixpoint
/// (`<= routes.len()` hops), preserving original `?next=` across hops, handling depth-1
/// `Hold -> Redirect` safely, and failing closed on any redirect refusal (`LLP 1212.001` D1/D2).
pub(super) fn evaluate_active_and_tabs<const DATA: bool>(
    plan: &Plan,
    state: &State,
    changes: &BTreeMap<usize, Value>,
    settled: &BTreeSet<usize>,
    candidate: &Value,
    was_holding: bool,
) -> GuardEval {
    let hold = hold_slot(&state.route_guards);
    if state.route_guards.is_empty() {
        return GuardEval::Allow { hold_slot: hold };
    }
    let Some(routes) = state.routes.as_ref() else {
        return GuardEval::Allow { hold_slot: hold };
    };
    let Some(mut router) = routes.router(candidate) else {
        return GuardEval::Allow { hold_slot: hold };
    };
    let Some(initial_top) = exact_core_eval::routes::top(&router).cloned() else {
        return GuardEval::Allow { hold_slot: hold };
    };
    let orig_url = initial_top.url.clone();
    let orig_fragment = initial_top.fragment.clone();
    let max_hops = plan.routes.len().max(1);
    let mut redirected_any = false;
    let mut is_reset = false;
    let mut holding = false;

    for _ in 0..max_hops {
        let Some(top) = exact_core_eval::routes::top(&router).cloned() else {
            break;
        };
        let active_tab_entries: Vec<String> = router
            .tabs
            .iter()
            .find(|t| t.name == router.tab)
            .map(|t| t.stack.iter().map(|e| e.name.clone()).collect())
            .unwrap_or_default();
        let mut active_verdict = SingleVerdict::Allow;
        for entry_name in &active_tab_entries {
            let Some(ridx) = route_index(routes, entry_name) else {
                continue;
            };
            match eval_route_rules::<DATA>(plan, state, changes, settled, ridx) {
                SingleVerdict::Allow => {}
                SingleVerdict::Hold => {
                    active_verdict = SingleVerdict::Hold;
                    break;
                }
                SingleVerdict::Redirect(target) => {
                    active_verdict = SingleVerdict::Redirect(target);
                    break;
                }
            }
        }
        match active_verdict {
            SingleVerdict::Allow => break,
            SingleVerdict::Hold => {
                holding = true;
                break;
            }
            SingleVerdict::Redirect(target_idx) => {
                let target_url =
                    guard_redirect_url(plan, &top.name, &orig_url, &orig_fragment, target_idx);
                let stack_len = active_tab_entries.len();
                let target_tab = tab_root_name(&routes.table, target_idx);
                let same_tab = target_tab.is_none_or(|t| t == router.tab);
                let (next_router, refusal) =
                    if was_holding && !redirected_any && stack_len > 1 && same_tab {
                        let id_refs: Vec<&str> = routes
                            .identity_queries()
                            .iter()
                            .map(String::as_str)
                            .collect();
                        let (r, err) = exact_core_eval::routes::replace_entity(
                            &routes.table,
                            router.clone(),
                            &target_url,
                            &id_refs,
                        );
                        if err.is_none() {
                            (r, None)
                        } else {
                            exact_core_eval::routes::open(&routes.table, router, &target_url)
                        }
                    } else {
                        exact_core_eval::routes::open(&routes.table, router, &target_url)
                    };
                if refusal.is_some() {
                    return GuardEval::Refused;
                }
                router = next_router;
                redirected_any = true;
            }
        }
    }

    if holding {
        return GuardEval::Hold { hold_slot: hold };
    }

    // Check background tabs (`LLP 1212.001` D1/D2):
    // - If any background tab has an unsettled guard, hold the whole restore/turn
    //   so lifted `resources.each` never fires for background tabs during `Hold`.
    // - If a background tab has a settled forbidden visit, evict it back to its
    //   unguarded tab root; if the tab root itself is forbidden, reset to redirect target.
    let mut bg_reset_target: Option<usize> = None;
    let mut bg_hold = false;
    for tab in &mut router.tabs {
        if tab.name == router.tab {
            continue;
        }
        let mut forbidden_at: Option<(usize, usize)> = None;
        for (pos, entry) in tab.stack.iter().enumerate() {
            let Some(ridx) = route_index(routes, &entry.name) else {
                continue;
            };
            match eval_route_rules::<DATA>(plan, state, changes, settled, ridx) {
                SingleVerdict::Allow => {}
                SingleVerdict::Hold => {
                    bg_hold = true;
                    break;
                }
                SingleVerdict::Redirect(target) => {
                    forbidden_at = Some((pos, target));
                    break;
                }
            }
        }
        if let Some((pos, target)) = forbidden_at {
            if pos == 0 {
                bg_reset_target = Some(target);
                break;
            } else {
                tab.stack.truncate(pos);
                redirected_any = true;
            }
        }
    }
    if let Some(target_idx) = bg_reset_target {
        let top_name = exact_core_eval::routes::top(&router)
            .map(|e| e.name.as_str())
            .unwrap_or("");
        let target_url = guard_redirect_url(plan, top_name, &orig_url, &orig_fragment, target_idx);
        let (next_router, refusal) =
            exact_core_eval::routes::reset(&routes.table, router, &target_url);
        if refusal.is_some() {
            return GuardEval::Refused;
        }
        router = next_router;
        redirected_any = true;
        is_reset = true;
    } else if bg_hold && !redirected_any {
        return GuardEval::Hold { hold_slot: hold };
    }

    if redirected_any {
        GuardEval::Redirect {
            router: routes.value(&router),
            hold_slot: hold,
            is_reset,
        }
    } else {
        GuardEval::Allow { hold_slot: hold }
    }
}

/// Boot-time guard enforcement (`LLP 1212.001` D1/D2).
pub(super) fn enforce_boot<const DATA: bool>(plan: &Plan, state: &mut State) -> Result<(), String> {
    if state.route_guards.is_empty() {
        return Ok(());
    }
    let Some(router_slot) = plan.router else {
        return Ok(());
    };
    let current = match state.graph.slots.get(router_slot.0 as usize) {
        Some(slot) => slot.value.clone(),
        None => return Ok(()),
    };
    let empty = BTreeMap::new();
    match evaluate_active_and_tabs::<DATA>(
        plan,
        state,
        &empty,
        &state.settled_guard_resources,
        &current,
        false,
    ) {
        GuardEval::Allow { hold_slot } => {
            if let Some(slot) = hold_slot {
                if let Some(s) = state.graph.slots.get_mut(slot.0 as usize) {
                    s.value = Value::Bool(false);
                }
            }
            Ok(())
        }
        GuardEval::Hold { hold_slot } => {
            if let Some(slot) = hold_slot {
                if let Some(s) = state.graph.slots.get_mut(slot.0 as usize) {
                    s.value = Value::Bool(true);
                }
            }
            Ok(())
        }
        GuardEval::Redirect {
            router, hold_slot, ..
        } => {
            if let Some(slot) = state.graph.slots.get_mut(router_slot.0 as usize) {
                slot.value = router;
            }
            if let Some(slot) = hold_slot {
                if let Some(s) = state.graph.slots.get_mut(slot.0 as usize) {
                    s.value = Value::Bool(false);
                }
            }
            Ok(())
        }
        GuardEval::Refused => Err("route guard redirect refused at boot".into()),
    }
}
