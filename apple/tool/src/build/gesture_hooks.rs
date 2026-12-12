//! Gesture commit selection and C declarations for the Apple bridge.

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

/// Commit handlers need native input even when no other control uses it (LLP 1215.003 D1, LLP 1215.004).
pub fn plan_uses_gesture_commits(plan: &exact_plan::Plan) -> bool {
    use exact_plan::EventKind;
    plan.handlers.iter().any(|h| {
        matches!(
            h.event,
            EventKind::Swiperight
                | EventKind::Swipeleft
                | EventKind::Detentrelease
                | EventKind::Heightrelease
                | EventKind::Transformrelease
                | EventKind::Longpress
                | EventKind::Dblclick
                | EventKind::Panrelease
                | EventKind::Reorderdrop
        )
    })
}
