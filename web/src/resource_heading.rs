//! Heading tag validation for resource-backed static-web projection.

use exact_kernel_style::PropId;
use exact_plan::{ArmsId, BindingKind, Code, NodesId};

use crate::active;
use crate::expr::Scope;
use crate::plan::Plan;

type Checked<T> = Result<T, String>;

pub(crate) fn heading_tag(
    plan: &Plan,
    node: &exact_plan::NodesRow,
    scope: &Scope,
) -> Checked<Option<String>> {
    let mut props = exact_kernel_style::PropList::default();
    for id in node.bindings.iter() {
        let b = plan.binding(id);
        if b.kind != BindingKind::Prop
            || ![
                PropId::AccessibilityRole as u16,
                PropId::AccessibilityHeadingLevel as u16,
            ]
            .contains(&b.id)
        {
            continue;
        }
        let value = match crate::lowering::lower(plan, b.expr).map(|body| body.value) {
            Ok(crate::lowering::Expr::Number(n)) => exact_plan::Value::Number(n),
            Ok(crate::lowering::Expr::Text(s)) => exact_plan::Value::str(&s),
            _ if b.id == PropId::AccessibilityRole as u16 => {
                let mut scope = scope.clone();
                scope.finite_items = true;
                crate::expr::finite(plan, b.expr, &scope, &mut |role| match role.as_str() {
                    Some(role) if role != "heading" => Ok(String::new()),
                    _ => Err("A heading role needs constant heading metadata".into()),
                })?;
                continue;
            }
            _ => return Err("Heading levels need constant numbers".into()),
        };
        let (id, value) = exact_plan_kernel_helpers::bridge::prop_value(b.id, &value)
            .map_err(|e| format!("{e:?}"))?;
        props.set(id, value);
    }
    crate::projection::heading_tag(&props)
}

// A container made solely of visit rows shares their collective inertness.
pub(crate) fn navigation_shell(plan: &Plan, id: NodesId) -> bool {
    fn visits(plan: &Plan, parent: Option<NodesId>, arm: Option<ArmsId>) -> Option<bool> {
        let mut found = false;
        let (child_nodes, child_regions) = plan.children(parent, arm);
        for &ni in child_nodes {
            let node = plan.node(NodesId(ni as u32));
            if !node.bindings.iter().any(|b| {
                plan.binding(b).kind == BindingKind::Prop
                    && plan.binding(b).id == PropId::NavigationKey as u16
            }) {
                return None;
            }
            found = true;
        }
        for &ri in child_regions {
            let region = &plan.regions[ri];
            let selected = plan.route_arm(ri as u32);
            for (n, arm) in region.arms.iter().enumerate() {
                if plan.baked_arm(arm) && selected.is_none_or(|selected| selected == n) {
                    found |= visits(plan, None, Some(arm))?;
                }
            }
        }
        Some(found)
    }
    plan.node(id).handlers.len == 0
        && !plan.node(id).bindings.iter().any(|b| {
            plan.binding(b).kind == BindingKind::Prop
                && plan.binding(b).id == PropId::NavigationKey as u16
        })
        && visits(plan, Some(id), plan.node(id).arm) == Some(true)
}

pub(crate) fn outlet_key(plan: &Plan) -> Option<Code> {
    // A covered entry is inert, as the scene reads it: its navigation key is not its outlet's.
    let key = |n: &exact_plan::NodesRow, id: PropId| {
        n.bindings
            .iter()
            .map(|b| plan.binding(b))
            .find(|b| b.kind == BindingKind::Prop && b.id == id as u16)
    };
    *plan.facts.outlet_key.get_or_init(|| {
        plan.nodes
            .iter()
            .find(|n| key(n, PropId::NavigationBack).is_some())
            .and_then(|n| key(&n, PropId::NavigationKey))
            .map(|binding| binding.expr)
    })
}

// Pane properties can read expressions declared outside the pane. Their
// resource inputs belong to the pane even when none of its arms read them.
pub(crate) fn pane_inputs(plan: &Plan, site: usize) -> Option<Code> {
    if plan.resources.is_empty() || !crate::routes::split::pane(plan, site) {
        return None;
    }
    outlet_key(plan).filter(|&code| {
        active::walk(plan, vec![code]).iter().any(|i| {
            i.op.operands()
                .contains(&exact_plan::Operand::Idx("resources"))
        })
    })
}
