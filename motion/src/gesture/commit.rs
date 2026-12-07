//! Canonical pure-Rust gesture commit projection (`LLP 1215.003` D2, P11).
//!
//! Every host (Web, Apple, Android) consumes [`GestureCommit`] emitted by
//! [`super::GestureRuntime`] on committed `Up` release, eliminating per-host
//! direction heuristics, velocity fallbacks, and multi-event coalescing drift.

/// Native scene wire ID for `NativeEvent::SwipeRight`.
pub const COMMIT_WIRE_SWIPE_RIGHT: u32 = 9;
/// Native scene wire ID for `NativeEvent::SwipeLeft`.
pub const COMMIT_WIRE_SWIPE_LEFT: u32 = 10;
/// Native scene wire ID for `NativeEvent::DetentRelease`.
pub const COMMIT_WIRE_DETENT_RELEASE: u32 = 11;
/// Native scene wire ID for `NativeEvent::HeightRelease`.
pub const COMMIT_WIRE_HEIGHT_RELEASE: u32 = 12;
/// Native scene wire ID for `NativeEvent::TransformRelease`.
pub const COMMIT_WIRE_TRANSFORM_RELEASE: u32 = 13;
/// Native scene wire ID for `NativeEvent::DoubleTap`.
pub const COMMIT_WIRE_DOUBLE_TAP: u32 = 14;
/// Native scene wire ID for `NativeEvent::LongPress`.
pub const COMMIT_WIRE_LONG_PRESS: u32 = 15;
/// Native scene wire ID for `NativeEvent::PanRelease`.
pub const COMMIT_WIRE_PAN_RELEASE: u32 = 16;
/// Native scene wire ID for `NativeEvent::ReorderDrop`.
pub const COMMIT_WIRE_REORDER_DROP: u32 = 17;
/// Maximum UTF-8 byte length of a serialized `ReorderDrop` payload (`LLP 1215.004` D2).
pub const REORDER_DROP_MAX_PAYLOAD_BYTES: usize = 1024;

/// Boxed payload for [`GestureCommitKind::ReorderDrop`] (`8 B` inline, `LLP 1215.004`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReorderDropCommit {
    /// Raw string key of the moved row (decoded, without `"s:"` prefix).
    pub item_key: String,
    /// Insertion-before raw string key (`None` denotes logical end of target list).
    pub before_key: Option<String>,
    /// Authored `id` of the source list.
    pub from_list_id: String,
    /// Authored `id` of the destination list.
    pub to_list_id: String,
}

/// Committed gesture action kind emitted on pointer release (`LLP 1215.003` D2).
#[derive(Debug, Clone, PartialEq)]
pub enum GestureCommitKind {
    /// Positive-direction committed swipe (`swiperight`).
    SwipeRight,
    /// Negative-direction committed swipe (`swipeleft`).
    SwipeLeft,
    /// Committed translate detent release (`detentrelease(target, velocity)`).
    DetentRelease {
        /// Settled detent anchor in logical px.
        target: f64,
        /// Signed release velocity in logical px/s.
        velocity: f64,
    },
    /// Committed height drag or height detent release (`heightrelease(height, velocity)`).
    HeightRelease {
        /// Settled non-negative height in logical px.
        height: f64,
        /// Signed release velocity in logical px/s.
        velocity: f64,
    },
    /// Coalesced `photo-transform` release (`transformrelease(x, y, scale, vx, vy, vscale)`).
    TransformRelease {
        /// Target X translation in logical px.
        x: f64,
        /// Target Y translation in logical px.
        y: f64,
        /// Positive clamped target scale (`> 0.0`).
        scale: f64,
        /// Release X velocity in logical px/s.
        vx: f64,
        /// Release Y velocity in logical px/s.
        vy: f64,
        /// Release scale velocity in scale units/s.
        vscale: f64,
    },
    /// Multi-tap recognizer commit (`dblclick` from `tap(taps=2)`).
    DoubleTap,
    /// Long-press recognizer commit (`longpress` from `long-press(...)`).
    LongPress,
    /// Standalone or sequenced pan recognizer release (`panrelease(vx, vy)`).
    PanRelease {
        /// Release X velocity in logical px/s.
        vx: f64,
        /// Release Y velocity in logical px/s.
        vy: f64,
    },
    /// Drag-to-reorder drop commit (`reorderdrop(item, before, ReorderEvent)`, `LLP 1215.004`).
    ReorderDrop(Box<ReorderDropCommit>),
}

/// One committed gesture outcome bound to `node` (`LLP 1215.003` D2).
#[derive(Debug, Clone, PartialEq)]
pub struct GestureCommit {
    /// Node that owns the gesture program.
    pub node: u64,
    /// Typed commit kind and validated finite payload.
    pub kind: GestureCommitKind,
}

impl GestureCommit {
    /// Returns the `NativeEvent` wire ID (`9..=13`) matching `scene/tables/scene.json`.
    pub fn wire_id(&self) -> u32 {
        self.kind.wire_id()
    }

    /// Formats the canonical comma-separated UTF-8 payload for native event intake (`""` for swipe).
    pub fn format_payload(&self) -> String {
        self.kind.format_payload()
    }

    /// Returns `true` when every numeric payload component is finite and in domain.
    pub fn is_valid(&self) -> bool {
        self.kind.is_valid()
    }
}

impl GestureCommitKind {
    /// Returns the `NativeEvent` wire ID (`9..=13`) matching `scene/tables/scene.json`.
    pub fn wire_id(&self) -> u32 {
        match self {
            Self::SwipeRight => COMMIT_WIRE_SWIPE_RIGHT,
            Self::SwipeLeft => COMMIT_WIRE_SWIPE_LEFT,
            Self::DetentRelease { .. } => COMMIT_WIRE_DETENT_RELEASE,
            Self::HeightRelease { .. } => COMMIT_WIRE_HEIGHT_RELEASE,
            Self::TransformRelease { .. } => COMMIT_WIRE_TRANSFORM_RELEASE,
            Self::DoubleTap => COMMIT_WIRE_DOUBLE_TAP,
            Self::LongPress => COMMIT_WIRE_LONG_PRESS,
            Self::PanRelease { .. } => COMMIT_WIRE_PAN_RELEASE,
            Self::ReorderDrop(_) => COMMIT_WIRE_REORDER_DROP,
        }
    }

    /// Formats the canonical UTF-8 payload consumed by `runner::Event` / `exact_scene` parsers.
    pub fn format_payload(&self) -> String {
        match self {
            Self::SwipeRight | Self::SwipeLeft | Self::DoubleTap | Self::LongPress => String::new(),
            Self::DetentRelease { target, velocity } => format!("{target},{velocity}"),
            Self::HeightRelease { height, velocity } => format!("{height},{velocity}"),
            Self::PanRelease { vx, vy } => format!("{vx},{vy}"),
            Self::TransformRelease {
                x,
                y,
                scale,
                vx,
                vy,
                vscale,
            } => format!("{x},{y},{scale},{vx},{vy},{vscale}"),
            Self::ReorderDrop(drop) => format_reorder_drop_payload(
                &drop.item_key,
                drop.before_key.as_deref(),
                &drop.from_list_id,
                &drop.to_list_id,
            ),
        }
    }

    /// Returns `true` when all numeric values are finite and within domain (`height >= 0`, `scale > 0`).
    pub fn is_valid(&self) -> bool {
        match self {
            Self::SwipeRight | Self::SwipeLeft | Self::DoubleTap | Self::LongPress => true,
            Self::DetentRelease { target, velocity } => target.is_finite() && velocity.is_finite(),
            Self::PanRelease { vx, vy } => vx.is_finite() && vy.is_finite(),
            Self::HeightRelease { height, velocity } => {
                height.is_finite()
                    && *height >= 0.0
                    && *height <= f32::MAX as f64
                    && velocity.is_finite()
            }
            Self::TransformRelease {
                x,
                y,
                scale,
                vx,
                vy,
                vscale,
            } => {
                x.is_finite()
                    && y.is_finite()
                    && scale.is_finite()
                    && *scale > 0.0
                    && (*scale as f32).is_finite()
                    && (*scale as f32) > 0.0
                    && vx.is_finite()
                    && vy.is_finite()
                    && vscale.is_finite()
            }
            Self::ReorderDrop(drop) => {
                !drop.from_list_id.is_empty()
                    && !drop.to_list_id.is_empty()
                    && drop.before_key.as_deref() != Some(drop.item_key.as_str())
                    && self.format_payload().len() <= REORDER_DROP_MAX_PAYLOAD_BYTES
            }
        }
    }
}

/// Formats a `ReorderDrop` wire payload as a strict RFC 8259 JSON 4-tuple
/// `[item_key, before_key_or_null, from_list_id, to_list_id]` without extra crates (`P9`).
pub fn format_reorder_drop_payload(
    item_key: &str,
    before_key: Option<&str>,
    from_list_id: &str,
    to_list_id: &str,
) -> String {
    let mut out = String::with_capacity(
        item_key.len()
            + before_key.map_or(4, str::len)
            + from_list_id.len()
            + to_list_id.len()
            + 16,
    );
    out.push('[');
    push_json_string(&mut out, item_key);
    out.push(',');
    match before_key {
        Some(before) => push_json_string(&mut out, before),
        None => out.push_str("null"),
    }
    out.push(',');
    push_json_string(&mut out, from_list_id);
    out.push(',');
    push_json_string(&mut out, to_list_id);
    out.push(']');
    out
}

fn push_json_string(out: &mut String, s: &str) {
    use core::fmt::Write;
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0C}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Drives a standalone or compound recognizer clause (`tap(taps=2)`, `long-press`, `pan`,
/// `sequence(long-press, pan)`) against `engine` and emits typed [`GestureCommit`] events.
pub(crate) fn apply_recognizer_event(
    pid: super::ProgramId,
    node: u64,
    active: &mut Option<crate::HoldToken>,
    ev: super::GestureEvent,
    now_s: f64,
    engine: &mut crate::Engine,
    out: &mut Vec<super::GestureProgramEvent>,
) -> Result<(), super::GestureError> {
    use super::{GestureEventKind, GesturePayload, GestureProgramEvent, HapticCue, HapticKind};
    use crate::{Change, HoldEnd, Property, Value};

    match ev.payload {
        GesturePayload::Tap { taps, .. } => {
            if ev.kind == GestureEventKind::Ended && taps >= 2 {
                out.push(GestureProgramEvent::Commit(GestureCommit {
                    node,
                    kind: GestureCommitKind::DoubleTap,
                }));
            }
        }
        GesturePayload::LongPress { .. } => {
            if ev.kind == GestureEventKind::Began {
                out.push(GestureProgramEvent::Lifecycle {
                    program_id: pid,
                    node,
                    property: Property::Translate,
                    kind: GestureEventKind::Began,
                    committed_target: None,
                    committed: false,
                    velocity: [0.0, 0.0],
                });
                out.push(GestureProgramEvent::Haptic(HapticCue {
                    node,
                    kind: HapticKind::ImpactMedium,
                }));
                out.push(GestureProgramEvent::Commit(GestureCommit {
                    node,
                    kind: GestureCommitKind::LongPress,
                }));
            }
        }
        GesturePayload::Pan {
            translation,
            velocity,
            ..
        } => match ev.kind {
            GestureEventKind::Began => {
                if engine.value(node, Property::Translate).is_none() {
                    let _ = engine.advance(now_s);
                    let _ = engine.observe(Change {
                        node,
                        property: Property::Translate,
                        value: Value::new(0.0, 0.0),
                        velocity: None,
                    });
                }
                if let Ok(Some(start)) = engine.begin_hold(node, Property::Translate, now_s, None) {
                    *active = Some(start.token);
                    let val = Value::new(translation[0], translation[1]);
                    let _ = engine.update_hold(start.token, now_s, val);
                    out.push(GestureProgramEvent::Lifecycle {
                        program_id: pid,
                        node,
                        property: Property::Translate,
                        kind: GestureEventKind::Began,
                        committed_target: None,
                        committed: false,
                        velocity,
                    });
                    out.push(GestureProgramEvent::Present {
                        program_id: pid,
                        node,
                        property: Property::Translate,
                        value: val,
                    });
                }
            }
            GestureEventKind::Changed => {
                if let Some(tok) = *active {
                    let val = Value::new(translation[0], translation[1]);
                    let _ = engine.update_hold(tok, now_s, val);
                    out.push(GestureProgramEvent::Lifecycle {
                        program_id: pid,
                        node,
                        property: Property::Translate,
                        kind: GestureEventKind::Changed,
                        committed_target: None,
                        committed: false,
                        velocity,
                    });
                    out.push(GestureProgramEvent::Present {
                        program_id: pid,
                        node,
                        property: Property::Translate,
                        value: val,
                    });
                }
            }
            GestureEventKind::Ended => {
                let vx = if velocity[0].is_finite() {
                    velocity[0].clamp(-12_000.0, 12_000.0)
                } else {
                    0.0
                };
                let vy = if velocity[1].is_finite() {
                    velocity[1].clamp(-12_000.0, 12_000.0)
                } else {
                    0.0
                };
                if let Some(tok) = active.take() {
                    let _ = engine.advance(now_s);
                    let _ = engine.observe(Change {
                        node,
                        property: Property::Translate,
                        value: Value::new(0.0, 0.0),
                        velocity: None,
                    });
                    let _ = engine.end_hold_with_fallback(
                        tok,
                        now_s,
                        HoldEnd::Release {
                            velocity: Value::new(vx, vy),
                        },
                        Some(crate::SpringConfig::default()),
                    );
                }
                out.push(GestureProgramEvent::Lifecycle {
                    program_id: pid,
                    node,
                    property: Property::Translate,
                    kind: GestureEventKind::Ended,
                    committed_target: Some(Value::new(0.0, 0.0)),
                    committed: true,
                    velocity: [vx, vy],
                });
                out.push(GestureProgramEvent::Commit(GestureCommit {
                    node,
                    kind: GestureCommitKind::PanRelease { vx, vy },
                }));
            }
            GestureEventKind::Cancelled => {
                if let Some(tok) = active.take() {
                    let _ = engine.end_hold(tok, now_s, HoldEnd::Cancel);
                }
                out.push(GestureProgramEvent::Lifecycle {
                    program_id: pid,
                    node,
                    property: Property::Translate,
                    kind: GestureEventKind::Cancelled,
                    committed_target: None,
                    committed: false,
                    velocity: [0.0, 0.0],
                });
            }
        },
        _ => {}
    }
    Ok(())
}
