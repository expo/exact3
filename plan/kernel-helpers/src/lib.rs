//! Static plan helpers over `exact-kernel-style` isolated from
//! `exact-plan-analysis` during `exact-runner` retirement (LLP 1230 D2).

#![forbid(unsafe_code)]

pub mod activation;
pub mod bridge;
pub mod decorations;
pub mod design;
pub mod head;
pub mod uses;

/// Whether any node of `plan` binds `prop`.
pub fn bound_prop(plan: &exact_plan::Plan, prop: exact_kernel_style::PropId) -> bool {
    plan.nodes.iter().any(|node| {
        node.bindings
            .iter()
            .map(|b| plan.binding(b))
            .any(|b| b.kind == exact_plan::BindingKind::Prop && b.id == prop as u16)
    })
}

/// Whether any node of `plan` binds `wakelock`.
pub fn wakelock_bound(plan: &exact_plan::Plan) -> bool {
    bound_prop(plan, exact_kernel_style::PropId::Wakelock)
}

/// The plan's tab panels, sorted: each node whose `role` is the literal
/// `"tabpanel"` and whose nearest ancestor with a `navigationKey` binding is
/// a navigation root (binds `navigationBack` too).
pub fn panel_sites(plan: &exact_plan::Plan) -> Vec<exact_plan::NodesId> {
    use exact_kernel_style::PropId;
    use exact_plan::{BindingKind, NodesId, Opcode, StrId};
    let literal_str = |node: NodesId, prop: PropId| -> Option<&str> {
        let binding = plan
            .node(node)
            .bindings
            .iter()
            .map(|b| plan.binding(b))
            .find(|b| b.kind == BindingKind::Prop && b.id == prop as u16)?;
        let code = plan.read_code(plan.code(binding.expr)).0;
        if code.len() == 6 && code[0] == Opcode::Str as u8 && code[5] == Opcode::Return as u8 {
            Some(plan.str(StrId(u32::from_le_bytes(code[1..5].try_into().ok()?))))
        } else {
            None
        }
    };
    let binds = |node: NodesId, prop: PropId| -> bool {
        plan.node(node)
            .bindings
            .iter()
            .map(|b| plan.binding(b))
            .any(|b| b.kind == BindingKind::Prop && b.id == prop as u16)
    };
    let enclosing = |node: NodesId| -> Option<NodesId> {
        let row = plan.node(node);
        if let Some(parent) = row.parent {
            return Some(parent);
        }
        let mut arm = row.arm;
        while let Some(a) = arm {
            let region = plan.region(plan.arm(a).region);
            if let Some(parent) = region.parent {
                return Some(parent);
            }
            arm = region.arm;
        }
        None
    };
    (0..plan.nodes.len() as u32)
        .map(NodesId)
        .filter(|&n| literal_str(n, PropId::AccessibilityRole) == Some("tabpanel"))
        .filter(|&n| {
            let mut at = enclosing(n);
            while let Some(a) = at {
                if binds(a, PropId::NavigationKey) {
                    return binds(a, PropId::NavigationBack);
                }
                at = enclosing(a);
            }
            false
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_plan_uses_none_and_has_zero_tokens() {
        let plan = exact_plan::Plan::default();
        assert_eq!(uses::uses(&plan), uses::Uses::NONE);
        assert!(design::tokens(&plan).is_empty());
    }

    #[test]
    fn seeded_invalid_decoration_table_is_refused() {
        assert!(decorations::StyleTable::decode("not json").is_err());
        assert!(decorations::StyleTable::decode(r#"{"bad":[1]}"#).is_err());
    }
}
