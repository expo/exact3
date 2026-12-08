//! The neutral destructive ink for buttons with no authored or grouped ink.
use super::{binding, literal};
use crate::plan::Plan;
use exact_kernel::{style::roles, PropId, StyleId};
use exact_plan::{BindingKind, NodesId};
use std::collections::BTreeSet;

pub(crate) fn uses_ink(plan: &Plan, site: usize) -> bool {
    let id = NodesId(site as u32);
    let node = plan.node(id);
    if node.bindings.iter().map(|id| plan.binding(id)).any(|row| {
        row.kind == BindingKind::Style && row.id == StyleId::TextColor as u16
            || row.kind == BindingKind::Prop && row.id == PropId::GroupedAction as u16
    }) {
        return false;
    }
    let (mut parent, mut arm) = (plan.node_parent(id), plan.node_arm(id));
    loop {
        if let Some(id) = parent {
            if literal(plan, id.0 as usize, PropId::ListStyle)
                .is_some_and(|style| matches!(style.as_str(), "grouped" | "inset-grouped"))
            {
                return false;
            }
            (parent, arm) = (plan.node_parent(id), plan.node_arm(id));
        } else if let Some(id) = arm {
            let region = plan.arm(id).region;
            (parent, arm) = (plan.region_parent(region), plan.region_arm(region));
        } else {
            return true;
        }
    }
}

pub(crate) fn live(plan: &Plan, runner: &exact_runner::Runner<()>) -> (bool, BTreeSet<NodesId>) {
    if !plan.bindings.iter().any(|binding| {
        binding.kind == BindingKind::Prop && binding.id == PropId::Destructive as u16
    }) {
        return (false, BTreeSet::new());
    }
    let fixed_route = !plan.facts.development
        && plan.router.is_some_and(|router| {
            !crate::routes::input(plan)
                && !crate::routes::joined(plan)
                && !crate::active::writable(plan).contains(&router.0)
                && !crate::active::walk(
                    plan,
                    plan.timers
                        .iter()
                        .map(|timer| plan.action(timer.action).body)
                        .chain(plan.mutations.iter().filter_map(|mutation| {
                            mutation.then.map(|action| plan.action(action).body)
                        }))
                        .collect(),
                )
                .iter()
                .any(|op| {
                    op.op == exact_plan::Opcode::StoreSlot && op.args[0] == u64::from(router.0)
                })
        });
    let mut selected = Plan::new(plan);
    let mut arms = if fixed_route {
        crate::regions::selection(plan, runner)
    } else {
        Default::default()
    };
    for (id, region) in plan.regions.iter().enumerate() {
        if region.kind == exact_plan::RegionKind::When {
            let rid = exact_plan::RegionsId(id as u32);
            let scope = super::site_scope(&selected, plan.region_parent(rid), plan.region_arm(rid));
            if let Some(exact_plan::Value::Bool(value)) =
                crate::expr::constant(&selected, region.subject, &scope)
            {
                arms.insert(id as u32, usize::from(!value));
            }
        }
    }
    selected.facts.route_arms = Some(arms);
    let plan = &selected;
    let mut ink = false;
    let mut unreachable = BTreeSet::new();
    for (site, _) in plan.nodes.iter().enumerate() {
        let Some(binding) = binding(plan, site, PropId::Destructive) else {
            continue;
        };
        let nid = NodesId(site as u32);
        if !crate::regions::included(plan, plan.node_parent(nid), plan.node_arm(nid)) {
            unreachable.insert(nid);
            continue;
        }
        if !ink && uses_ink(plan, site) {
            ink = !matches!(
                crate::expr::constant(
                    plan,
                    binding.expr,
                    &super::site_scope(plan, plan.node_parent(nid), plan.node_arm(nid))
                ),
                Some(exact_plan::Value::Bool(false))
            );
        }
    }
    (ink, unreachable)
}

pub(crate) fn stylesheet(scheme: Option<&str>) -> String {
    let id = roles::role("-exact-system-red").expect("the kernel declares the system red role");
    let mut css = String::from("button[data-destructive=true]:enabled{");
    if let Some(scheme) = scheme {
        css.push_str("color-scheme:");
        css.push_str(scheme);
        css.push(';');
    }
    css.push_str("color:var(--exact-system-red,");
    exact_kernel::gradient::color_css(&mut css, roles::role_pair(id, roles::Column::Neutral));
    // The button's inline reset supplies inherited color. Only nodes with no
    // authored color receive the marker, so this rule only overrides the reset.
    css.push_str(")!important}");
    css
}
