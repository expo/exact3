//! Composable gesture recognition, scroll arbitration, and bounded main-thread
//! Gesture Programs (LLP 1215, LLP 1215.000, LLP 1215.001).
//!
//! Preserves exact2's public recognition thresholds (`SWIPE_KNEE`, `SWIPE_RESISTANCE`,
//! `SWIPE_EDGE`, `SLOP`, `CONSTANTS`, `swipe_displacement`) while keeping all new
//! recognizer and program machinery completely unreferenced by `Engine` and
//! `EngineLinks` so apps that do not link gestures pay zero bytes (`P9`).

pub mod arena;
pub mod commit;
pub mod dsl;
pub mod program;
pub mod reorder;
pub mod runtime;
pub mod script;
pub mod types;

pub use arena::GestureArena;
pub use commit::{
    format_reorder_drop_payload, GestureCommit, GestureCommitKind, ReorderDropCommit,
    COMMIT_WIRE_DETENT_RELEASE, COMMIT_WIRE_DOUBLE_TAP, COMMIT_WIRE_HEIGHT_RELEASE,
    COMMIT_WIRE_LONG_PRESS, COMMIT_WIRE_PAN_RELEASE, COMMIT_WIRE_REORDER_DROP,
    COMMIT_WIRE_SWIPE_LEFT, COMMIT_WIRE_SWIPE_RIGHT, COMMIT_WIRE_TRANSFORM_RELEASE,
    REORDER_DROP_MAX_PAYLOAD_BYTES,
};
pub use dsl::{parse_gesture_dsl, DslRelation, GestureClause, GestureDsl};
pub use program::{
    rubber_band, rubber_band_inv, scale_rubber_band, scale_rubber_band_inv, CommitDirection,
    CompanionBinding, CrossingDirection, GestureProgram, GestureProgramEvent, HapticCue,
    HapticKind, HapticThreshold, InputChannel, RangeMap, ReleaseRule, SingleProgram,
    TransferBounds, TransformProgram,
};
pub use reorder::{
    AutoScrollHint, LiftedVisual, ReorderAvailableActions, ReorderHandleDesc, ReorderKeyDir,
    ReorderListDesc, ReorderPhase, ReorderSession, ReorderSlot, ReorderStepAction,
    REORDER_AUTOSCROLL_BAND, REORDER_AUTOSCROLL_MAX_DT, REORDER_AUTOSCROLL_SPEED,
    REORDER_HEIGHT_NOISE, REORDER_HOLD_TIMEOUT_S, REORDER_LIFT_SCALE, REORDER_OFFSET_NODE_BIT,
    REORDER_OVERLAY_NODE, REORDER_SLOP_MIN,
};
pub use runtime::GestureRuntime;
pub use script::{GestureScript, ScriptAction};
pub use types::{
    EdgeDistances, EdgeYield, GestureError, GestureEvent, GestureEventKind, GestureId,
    GesturePayload, GestureSpec, PanAxes, PlatformFeel, PointerPhase, PointerSample, ProgramId,
    Relation, ScrollAxes, ScrollDecision, ScrollPolicy, SequenceMode, TouchAction,
    MAX_COMBINATOR_DEPTH, MAX_COMPANIONS, MAX_CONTACTS, MAX_DETENTS, MAX_HAPTIC_THRESHOLDS,
    MAX_RECOGNIZERS, MAX_RELEASE_VELOCITY, MIN_PINCH_SPAN, MIN_RESISTANCE,
};

/// A swipe's knee: displacement follows the finger up to here, and commits
/// `swiperight` at release when presented at or past it.
pub const SWIPE_KNEE: f64 = 64.0;
/// Past the knee, presentation moves this fraction of the finger.
pub const SWIPE_RESISTANCE: f64 = 0.2;
/// An authored swipe yields this much of the leading edge to the system's
/// back gesture. Android supplies its own edge insets and overrides this.
pub const SWIPE_EDGE: f64 = 20.0;

/// A contact moves more than this, in points or CSS px on either axis,
/// before a drag it could start is recognized (UIKit's pans keep their own).
pub const SLOP: f64 = 4.0;

/// In the order the hosts' `gesture` lookups index them.
pub const CONSTANTS: [f64; 4] = [SWIPE_KNEE, SWIPE_RESISTANCE, SWIPE_EDGE, SLOP];

/// Presentation after `delta` of finger travel from a hold caught at `base`:
/// the caught value is inverted through the resistance first, so zero travel
/// is exactly `base` even beyond the knee.
pub fn swipe_displacement(base: f64, delta: f64) -> f64 {
    if delta == 0.0 {
        return base;
    }
    let origin = rubber_band_inv(base, -SWIPE_KNEE, SWIPE_KNEE, SWIPE_RESISTANCE);
    rubber_band(origin + delta, -SWIPE_KNEE, SWIPE_KNEE, SWIPE_RESISTANCE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_knee_resists_and_a_catch_beyond_it_is_exact() {
        assert_eq!(swipe_displacement(0., 40.), 40.);
        assert_eq!(swipe_displacement(0., 164.), 64. + 100. * 0.2);
        assert_eq!(swipe_displacement(84., 0.), 84.);
        assert!((swipe_displacement(84., 10.) - 86.).abs() < 1e-12);
        assert_eq!(swipe_displacement(0., -30.), -30.);
    }
}
