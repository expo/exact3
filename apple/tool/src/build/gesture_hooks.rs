//! Gesture bridge C header and plan detection helpers for Apple Swift hooks.

/// C header declarations for the opt-in hybrid gesture bridge (`exact-apple-session --features gestures`).
pub const GESTURE_BRIDGE_C_HEADER: &str = "\
typedef void (*ExactGestureCommitEmit)(void *, uint64_t, uint32_t, const uint8_t *, size_t);\n\
typedef void (*ExactReorderOffsetEmit)(void *, uint64_t, double);\n\
typedef void (*ExactReorderTargetEmit)(void *, uint64_t, const uint8_t *, size_t);\n\
typedef bool (*ExactReorderListQuery)(void *, uint32_t, double *);\n\
typedef void (*ExactReorderHandleEmit)(void *, uint32_t, bool);\n\
void *exact_gesture_session_create(void);\n\
void exact_gesture_session_free(void *);\n\
uint32_t exact_gesture_register_dsl(void *, uint64_t, const uint8_t *, size_t);\n\
uint32_t exact_gesture_scroll_arbitration(void *, uint32_t, uint32_t);\n\
uint32_t exact_gesture_step_pointer(void *, uint32_t, uint32_t, double, double, double, double, double, const uint64_t *, size_t);\n\
uint32_t exact_gesture_advance(void *, double);\n\
double exact_gesture_next_deadline(void *);\n\
void exact_gesture_detach_node(void *, uint64_t);\n\
size_t exact_gesture_take_haptics(void *, uint32_t *, size_t);\n\
size_t exact_gesture_take_commits(void *, void *, ExactGestureCommitEmit);\n\
bool exact_gesture_observe_style(void *, uint64_t, uint32_t, double, double, double);\n\
bool exact_gesture_sample_transform(void *, uint64_t, double, double *);\n\
bool exact_gesture_handoff_bounds(void *, uint64_t, double *, double *);\n\
bool exact_gesture_reorder_sync_snapshot(void *, void *, double, void *, ExactReorderListQuery, ExactReorderHandleEmit);\n\
uint32_t exact_gesture_reorder_step_pointer(void *, uint32_t, uint32_t, double, double, double, const uint64_t *, size_t);\n\
bool exact_gesture_reorder_step_scroll(void *, uint64_t, double, double, double);\n\
void exact_gesture_reorder_reject_hold(void *, double);\n\
void exact_gesture_reorder_cancel(void *, double);\n\
bool exact_gesture_reorder_autoscroll(void *, uint64_t *, uint32_t *, double *);\n\
bool exact_gesture_reorder_lifted(void *, double, uint64_t *, double *);\n\
bool exact_gesture_reorder_sibling_offsets(void *, double, void *, ExactReorderOffsetEmit);\n\
uint32_t exact_gesture_reorder_available_actions(void *, uint64_t, void *, ExactReorderTargetEmit);\n\
bool exact_gesture_reorder_step_action(void *, uint64_t, uint32_t, uint64_t, double);\n";

/// C declaration routing reorder snapshot sync to `exact-apple-images`'s `snapshot::Held`
/// whenever `exact_snapshot_create` aliases `exact_images_snapshot_create`.
pub(in crate::build) const GESTURE_REORDER_IMAGES_C_HEADER: &str = "\
bool exact_images_gesture_reorder_sync_snapshot(void *, void *, double, void *, ExactReorderListQuery, ExactReorderHandleEmit);\n";

/// Swift module-scope alias shadowing `exact_gesture_reorder_sync_snapshot` for image-companion builds.
pub(in crate::build) const GESTURE_REORDER_IMAGES_SWIFT: &str =
    "let exact_gesture_reorder_sync_snapshot = exact_images_gesture_reorder_sync_snapshot\n";

/// Returns `true` when `plan` declares a `gesture="..."` DSL (`exact-gesture` dataset key).
pub(in crate::build) fn plan_uses_gestures(plan: &exact_plan::Plan) -> bool {
    (0..plan.strings.len()).any(|i| plan.str(exact_plan::StrId(i as u32)) == "exact-gesture")
}

/// Returns `true` when `plan` declares drag-to-reorder (`reorderdrop`, `reorderFor`, or `reorderGroup`).
pub(in crate::build) fn plan_uses_reorder(plan: &exact_plan::Plan) -> bool {
    use exact_plan::{BindingKind, EventKind};
    use exact_schema::PropId;
    plan.handlers
        .iter()
        .any(|h| h.event == EventKind::Reorderdrop)
        || plan.bindings.iter().any(|b| {
            b.kind == BindingKind::Prop
                && matches!(
                    PropId::from_wire(b.id),
                    Some(PropId::ReorderFor | PropId::ReorderGroup)
                )
        })
}
