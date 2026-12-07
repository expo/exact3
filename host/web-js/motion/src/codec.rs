//! Target-independent ABI codec and validation for `motion.wasm` Gesture Programs (`LLP 1215.001` D4).
//!
//! Kept outside `#[cfg(target_arch = "wasm32")]` so native `cargo test -p exact-web-js-motion`
//! exercises every wire tag, node-ID check, and status bitmask directly.

use exact_motion::gesture::{
    CommitDirection, GestureCommitKind, GestureEventKind, GestureProgramEvent, HapticKind,
    PointerPhase, TouchAction,
};
use exact_motion::Property;

/// Maximum `f64` elements accepted via `m_in_f64`.
pub const MAX_F64_IN: usize = 64;

/// Maximum exact integer representable in IEEE-754 `f64` (`2^53 - 1`).
pub const MAX_SAFE_JS_INT: f64 = 9_007_199_254_740_991.0;

/// Event stream tag for `GestureProgramEvent::Lifecycle` (10 floats).
pub const TAG_LIFECYCLE: f64 = 1.0;
/// Event stream tag for `GestureProgramEvent::Present` (6 floats).
pub const TAG_PRESENT: f64 = 2.0;
/// Event stream tag for `GestureProgramEvent::Haptic` (3 floats).
pub const TAG_HAPTIC: f64 = 3.0;
/// Event stream tag for `GestureProgramEvent::Commit` (9 floats: `[tag, node, wire_id, v0..v5]`).
pub const TAG_COMMIT: f64 = 4.0;

/// Status bitmask returned by `m_gp_pointer` / `m_gp_advance` / `m_gp_cancel_node`.
pub const STATUS_ACCEPTED: u32 = 1 << 0;
/// Status bit indicating `GP_EVENTS` is non-empty.
pub const STATUS_HAS_EVENTS: u32 = 1 << 1;
/// Status bit indicating at least one `Ended` or `Cancelled` lifecycle event occurred.
pub const STATUS_RELEASED: u32 = 1 << 2;

/// Validates and converts a JS `f64` node ID into `u64`, refusing `NaN`, infinities,
/// negative values, fractional numbers, and values beyond `Number.MAX_SAFE_INTEGER`.
pub fn node_from_f64(raw: f64) -> Option<u64> {
    if !raw.is_finite() || raw < 0.0 || raw > MAX_SAFE_JS_INT || raw.fract() != 0.0 {
        return None;
    }
    Some(raw as u64)
}

/// Decodes a hit-test chain from `F64_IN`, failing closed if any entry is invalid.
pub fn decode_hit_chain(buf: &[f64]) -> Option<Vec<u64>> {
    if buf.len() > MAX_F64_IN {
        return None;
    }
    let mut out = Vec::with_capacity(buf.len());
    for &raw in buf {
        out.push(node_from_f64(raw)?);
    }
    Some(out)
}

/// Maps wire property code `0..=4` to [`Property`].
pub fn property_from_u32(code: u32) -> Option<Property> {
    match code {
        0 => Some(Property::Translate),
        1 => Some(Property::Scale),
        2 => Some(Property::Rotate),
        3 => Some(Property::Opacity),
        4 => Some(Property::Height),
        _ => None,
    }
}

/// Maps [`Property`] to its wire code `0.0..=4.0`.
pub fn property_to_f64(property: Property) -> f64 {
    match property {
        Property::Translate => 0.0,
        Property::Scale => 1.0,
        Property::Rotate => 2.0,
        Property::Opacity => 3.0,
        Property::Height => 4.0,
        _ => -1.0,
    }
}

/// Maps wire commit direction code `0..=2` to [`CommitDirection`].
pub fn commit_direction_from_u32(code: u32) -> Option<CommitDirection> {
    match code {
        0 => Some(CommitDirection::Positive),
        1 => Some(CommitDirection::Negative),
        2 => Some(CommitDirection::Either),
        _ => None,
    }
}

/// Maps wire pointer phase code `0..=4` to [`PointerPhase`].
pub fn pointer_phase_from_u32(code: u32) -> Option<PointerPhase> {
    match code {
        0 => Some(PointerPhase::Down),
        1 => Some(PointerPhase::Move),
        2 => Some(PointerPhase::Up),
        3 => Some(PointerPhase::Cancel),
        4 => Some(PointerPhase::LostCapture),
        _ => None,
    }
}

/// Encodes [`GestureEventKind`] to its wire float code `0.0..=3.0`.
pub fn event_kind_to_f64(kind: GestureEventKind) -> f64 {
    match kind {
        GestureEventKind::Began => 0.0,
        GestureEventKind::Changed => 1.0,
        GestureEventKind::Ended => 2.0,
        GestureEventKind::Cancelled => 3.0,
    }
}

/// Encodes [`HapticKind`] to its wire float code `0.0..=3.0`.
pub fn haptic_kind_to_f64(kind: HapticKind) -> f64 {
    match kind {
        HapticKind::Selection => 0.0,
        HapticKind::ImpactLight => 1.0,
        HapticKind::ImpactMedium => 2.0,
        HapticKind::Commit => 3.0,
    }
}

/// Encodes a 6-bit [`TouchAction`] mask into `u32`.
pub fn touch_action_to_u32(ta: TouchAction) -> u32 {
    u32::from(ta.bits())
}

/// Encodes [`GestureProgramEvent`] items into the self-framing `GP_EVENTS` `f64` stream (`LLP 1215.001` D4).
pub fn encode_program_events(events: &[GestureProgramEvent], out: &mut Vec<f64>) {
    out.clear();
    for ev in events {
        match ev {
            GestureProgramEvent::Lifecycle {
                program_id,
                node,
                property,
                kind,
                committed_target,
                velocity,
                ..
            } => {
                let (has_target, tx, ty) = match committed_target {
                    Some(v) => (1.0, v.x, v.y),
                    None => (0.0, 0.0, 0.0),
                };
                out.extend_from_slice(&[
                    TAG_LIFECYCLE,
                    f64::from(program_id.0),
                    *node as f64,
                    property_to_f64(*property),
                    event_kind_to_f64(*kind),
                    has_target,
                    tx,
                    ty,
                    velocity[0],
                    velocity[1],
                ]);
            }
            GestureProgramEvent::Present {
                program_id,
                node,
                property,
                value,
            } => {
                out.extend_from_slice(&[
                    TAG_PRESENT,
                    f64::from(program_id.0),
                    *node as f64,
                    property_to_f64(*property),
                    value.x,
                    value.y,
                ]);
            }
            GestureProgramEvent::Haptic(cue) => {
                out.extend_from_slice(&[TAG_HAPTIC, cue.node as f64, haptic_kind_to_f64(cue.kind)]);
            }
            GestureProgramEvent::Commit(commit) => {
                let (v0, v1, v2, v3, v4, v5) = match &commit.kind {
                    GestureCommitKind::SwipeRight
                    | GestureCommitKind::SwipeLeft
                    | GestureCommitKind::DoubleTap
                    | GestureCommitKind::LongPress
                    | GestureCommitKind::ReorderDrop(_) => (0.0, 0.0, 0.0, 0.0, 0.0, 0.0),
                    GestureCommitKind::DetentRelease { target, velocity } => {
                        (*target, *velocity, 0.0, 0.0, 0.0, 0.0)
                    }
                    GestureCommitKind::HeightRelease { height, velocity } => {
                        (*height, *velocity, 0.0, 0.0, 0.0, 0.0)
                    }
                    GestureCommitKind::PanRelease { vx, vy } => (*vx, *vy, 0.0, 0.0, 0.0, 0.0),
                    GestureCommitKind::TransformRelease {
                        x,
                        y,
                        scale,
                        vx,
                        vy,
                        vscale,
                    } => (*x, *y, *scale, *vx, *vy, *vscale),
                };
                out.extend_from_slice(&[
                    TAG_COMMIT,
                    commit.node as f64,
                    f64::from(commit.wire_id()),
                    v0,
                    v1,
                    v2,
                    v3,
                    v4,
                    v5,
                ]);
            }
        }
    }
}

/// Computes the status bitmask for an accepted gesture-program call.
pub fn status_bitmask(events: &[GestureProgramEvent]) -> u32 {
    let mut bits = STATUS_ACCEPTED;
    if !events.is_empty() {
        bits |= STATUS_HAS_EVENTS;
    }
    if events.iter().any(|e| {
        matches!(
            e,
            GestureProgramEvent::Lifecycle {
                kind: GestureEventKind::Ended | GestureEventKind::Cancelled,
                ..
            }
        )
    }) {
        bits |= STATUS_RELEASED;
    }
    bits
}
