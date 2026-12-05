//! Pure `wakelock` / `orientationlock` plan-binding probes (LLP 1125 D11, LLP 1133.029 D7).
use exact_plan::{BindingKind, Plan};
use exact_scene_schema::PropId;

/// Whether any node of `plan` says `wakelock`.
pub fn bound(plan: &Plan) -> bool {
    bound_prop(plan, PropId::Wakelock)
}

/// Whether any node of `plan` binds `prop`.
pub fn bound_prop(plan: &Plan, prop: PropId) -> bool {
    plan.nodes.iter().any(|node| {
        node.bindings
            .iter()
            .map(|b| plan.binding(b))
            .any(|b| b.kind == BindingKind::Prop && b.id == prop as u16)
    })
}
