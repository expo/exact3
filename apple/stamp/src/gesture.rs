use exact_core_plan::presentation;
pub use exact_core_plan::presentation::has_gesture;
use exact_plan::{BindingKind, BindingsRow, EventKind, Plan};
use exact_schema::StyleId;

/// A named drag handle needs the bridge even when it has no gesture program of its own.
pub fn needs_gesture_bridge(plan: &Plan) -> bool {
    use exact_schema::PropId::{self, HeightDragFor, ReorderFor, ReorderGroup, TransformDragFor};
    plan.nodes.iter().any(|node| has_gesture(plan, &node))
        || plan
            .handlers
            .iter()
            .any(|h| h.event == EventKind::Reorderdrop)
        || plan.bindings.iter().any(|b| {
            b.kind == BindingKind::Prop
                && matches!(
                    PropId::from_wire(b.id),
                    Some(ReorderFor | ReorderGroup | TransformDragFor | HeightDragFor)
                )
        })
}

/// Gesture nodes apply rotation through an affine matrix and own their geometry.
pub fn presentation_style(plan: &Plan, b: &BindingsRow, gesture: bool) -> bool {
    match StyleId::from_bit(b.id.into()) {
        Some(StyleId::Rotate | StyleId::RotateAxis) if gesture => {
            presentation::planar_rotation(plan, b).is_some()
        }
        Some(StyleId::LayoutTransition) if gesture => false,
        _ => presentation::carries(plan, b),
    }
}
