//! Build-time selection of the optional browser tab focus helper (LLP 1172.011 E6).
use crate::{expr, plan::Plan, projection::props};
use exact_kernel::PropId;
use exact_plan::{NodesId, RegionKind, RegionsId, Value};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(crate) struct Selection {
    pub(crate) enabled: bool,
    pub(crate) authored: BTreeSet<u32>,
}

pub(crate) fn select(plan: &Plan) -> Selection {
    if !plan.bindings.iter().any(|b| {
        b.kind == exact_plan::BindingKind::Prop && b.id == PropId::AccessibilityRole as u16
    }) {
        return Selection::default();
    }
    let mut lists = BTreeMap::new();
    let mut keys = Vec::new();
    let mut authored = BTreeSet::new();
    let mut guarded = Plan::new(plan);
    let mut arms = plan.facts.route_arms.clone().unwrap_or_default();
    for (id, region) in plan.regions.iter().enumerate() {
        if region.kind != RegionKind::When || arms.contains_key(&(id as u32)) {
            continue;
        }
        let rid = RegionsId(id as u32);
        let scope = props::site_scope(&guarded, plan.region_parent(rid), plan.region_arm(rid));
        if let Some(Value::Bool(yes)) = expr::constant(&guarded, region.subject, &scope) {
            arms.insert(id as u32, usize::from(!yes));
        }
    }
    guarded.facts.route_arms = (!arms.is_empty()).then_some(arms);
    for (id, node) in plan.nodes.iter().enumerate() {
        let Some(binding) = props::binding(plan, id, PropId::AccessibilityRole) else {
            continue;
        };
        let nid = NodesId(id as u32);
        let (parent, arm) = (plan.node_parent(nid), plan.node_arm(nid));
        if !crate::regions::included(&guarded, parent, arm) {
            continue;
        }
        let mut scope = props::site_scope(&guarded, parent, arm);
        scope.finite_items = true;
        let mut roles = BTreeSet::new();
        let _ = expr::finite(&guarded, binding.expr, &scope, &mut |value| {
            if let Some(role) = value.as_str() {
                roles.insert(role.to_owned());
            }
            Ok(String::new())
        });
        let handles_keys = node.handlers.iter().any(|h| {
            crate::active::events::admit(plan.handler(h).event)
                .is_ok_and(|row| matches!(row.dom, "keydown" | "keyup" | "keypress"))
        });
        if roles.contains("tablist") {
            lists.insert(id as u32, roles.len() == 1);
            if handles_keys {
                authored.insert(id as u32);
            }
        }
        if handles_keys && roles.contains("tab") {
            keys.push((parent, arm));
        }
    }
    for (mut parent, mut arm) in keys {
        loop {
            if let Some(id) = parent {
                if let Some(always_list) = lists.get(&id.0) {
                    authored.insert(id.0);
                    if *always_list {
                        break;
                    }
                }
                (parent, arm) = (plan.node_parent(id), plan.node_arm(id));
            } else if let Some(id) = arm {
                let region = plan.arm(id).region;
                (parent, arm) = (plan.region_parent(region), plan.region_arm(region));
            } else {
                break;
            }
        }
    }
    let enabled = lists.keys().any(|site| !authored.contains(site));
    if !enabled {
        authored.clear();
    }
    Selection { enabled, authored }
}

pub(crate) fn applies(plan: &Plan, runner: &exact_runner::Runner<()>) -> Result<Selection, String> {
    let mut selected = Plan::new(plan);
    selected.facts.route_arms = Some(crate::regions::selection(plan, runner));
    Ok(select(&selected))
}

pub(crate) fn emit(html: &mut Vec<u8>, root: Option<&str>, authored: bool) {
    html.extend_from_slice(b"<script>");
    if let Some(root) = root {
        html.extend_from_slice(b"(()=>{const r=document.getElementById(");
        html.extend_from_slice(crate::resource::quote(root).as_bytes());
        html.extend_from_slice(b");if(!r||r.hasAttribute('data-exact-tabs'))return;r.setAttribute('data-exact-tabs','');r.");
    } else {
        html.extend_from_slice(b"document.");
    }
    html.extend_from_slice(b"addEventListener(\"keydown\",e=>{");
    for line in include_str!("tab-key-input.js").lines() {
        html.extend_from_slice(line.trim().as_bytes());
    }
    if root.is_some() {
        html.extend_from_slice(
            b"if(!r.isConnected||!r.contains(p)||n.closest('[data-exact-tabs]')!==r)return;",
        );
    }
    if authored {
        html.extend_from_slice(b"if(p.hasAttribute('data-exact-key'))return;");
    }
    for line in include_str!("tab-keys.js").lines() {
        html.extend_from_slice(line.trim().as_bytes());
    }
    html.extend_from_slice(b"});");
    if root.is_some() {
        html.extend_from_slice(b"})();");
    }
    html.extend_from_slice(b"</script>");
}
