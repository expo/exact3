//! Core types, bounds, errors, and CSS `TouchAction` bitmask for the gesture
//! system (LLP 1215.000).

use crate::gesture::{SLOP, SWIPE_EDGE};
use crate::property::Property;
use std::f64::consts::FRAC_PI_4;
use std::fmt;

/// Maximum concurrent active pointer contacts tracked in one `GestureArena`.
pub const MAX_CONTACTS: usize = 16;
/// Maximum registered recognizers in one `GestureArena`.
pub const MAX_RECOGNIZERS: usize = 256;
/// Maximum directed combinator chain depth (`Sequence ∪ RequireFailure`).
pub const MAX_COMBINATOR_DEPTH: usize = 8;
/// Minimum span between two pointers (logical px) before locking pinch/rotate anchors.
pub const MIN_PINCH_SPAN: f64 = 1.0;
/// Minimum rubber-band resistance factor to prevent inverse overflow.
pub const MIN_RESISTANCE: f64 = 1e-3;
/// Maximum detents in a single `SnapDetents` rule.
pub const MAX_DETENTS: usize = 16;
/// Maximum haptic thresholds on a single `GestureProgram`.
pub const MAX_HAPTIC_THRESHOLDS: usize = 16;
/// Maximum secondary `RangeMap` companions on a single `GestureProgram`.
pub const MAX_COMPANIONS: usize = 4;
/// Upper bound on sanitized post-transfer release velocity magnitude (units/s).
pub const MAX_RELEASE_VELOCITY: f64 = 10_000.0;

/// Monotonic, session-scoped identifier for a registered gesture recognizer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GestureId(pub u32);

/// Monotonic, session-scoped identifier for a registered `GestureProgram`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ProgramId(pub u32);

/// Actionable refusal returned by gesture registration, arbitration, or stepping (`P13`).
#[derive(Debug, Clone, PartialEq)]
pub enum GestureError {
    /// Non-finite coordinate, negative/NaN timestamp, or backwards clock sample.
    InvalidSample(&'static str),
    /// Invalid recognizer or program specification parameter.
    InvalidSpec(&'static str),
    /// Active contact table exceeded `MAX_CONTACTS`.
    ContactLimitExceeded,
    /// Recognizer table exceeded `MAX_RECOGNIZERS`.
    RecognizerLimitExceeded,
    /// Referenced a removed or unknown `GestureId` or `ProgramId`.
    UnknownGesture,
    /// Contradictory or self-referential combinator relation.
    ConflictingRelation(&'static str),
    /// Directed dependency cycle across `Sequence ∪ RequireFailure`.
    CyclicRelation,
    /// Combinator dependency chain exceeded `MAX_COMBINATOR_DEPTH`.
    DepthExceeded,
    /// Target `(node, property)` is not observed in `Engine` and has no `initial_value`.
    UnobservedSlot {
        /// Target node ID.
        node: u64,
        /// Target property.
        property: Property,
    },
    /// Underlying `Engine` refused a value or clock operation.
    EngineRefused(crate::EngineError),
}

impl fmt::Display for GestureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSample(why) => {
                write!(
                    f,
                    "gesture.invalid-sample: {why}; supply finite viewport coordinates and monotonic non-negative timestamps"
                )
            }
            Self::InvalidSpec(why) => {
                write!(
                    f,
                    "gesture.invalid-spec: {why}; fix the recognizer or program bounds before registering"
                )
            }
            Self::ContactLimitExceeded => {
                write!(
                    f,
                    "gesture.contact-limit: exceeded {MAX_CONTACTS} active contacts; end or cancel stale pointers first"
                )
            }
            Self::RecognizerLimitExceeded => {
                write!(
                    f,
                    "gesture.recognizer-limit: exceeded {MAX_RECOGNIZERS} recognizers; detach unused nodes before registering more"
                )
            }
            Self::UnknownGesture => {
                write!(
                    f,
                    "gesture.unknown: gesture or program id is absent or detached; register it before referencing it"
                )
            }
            Self::ConflictingRelation(why) => {
                write!(
                    f,
                    "gesture.conflicting-relation: {why}; remove the contradictory combinator edge"
                )
            }
            Self::CyclicRelation => {
                write!(
                    f,
                    "gesture.cyclic-relation: Sequence/RequireFailure edges form a cycle; break the cycle before registering"
                )
            }
            Self::DepthExceeded => {
                write!(
                    f,
                    "gesture.depth-exceeded: combinator chain exceeds depth {MAX_COMBINATOR_DEPTH}; flatten the gesture graph"
                )
            }
            Self::UnobservedSlot { node, property } => {
                write!(
                    f,
                    "gesture.unobserved-slot: node #{node} property '{}' is not observed in Engine; call observe() first or supply initial_value",
                    property.name()
                )
            }
            Self::EngineRefused(err) => {
                write!(
                    f,
                    "gesture.engine-refused: {err:?}; ensure monotonic engine clock and valid property value shape"
                )
            }
        }
    }
}

impl std::error::Error for GestureError {}

impl From<crate::EngineError> for GestureError {
    fn from(value: crate::EngineError) -> Self {
        Self::EngineRefused(value)
    }
}

/// Phase of a pointer contact sample.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointerPhase {
    /// Contact touched down.
    Down,
    /// Active contact moved.
    Move,
    /// Contact lifted cleanly.
    Up,
    /// Contact cancelled by OS, browser, or interruption.
    Cancel,
    /// Browser lost pointer capture on the owning element.
    LostCapture,
}

/// Logical distances from the system's leading and trailing screen edges.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EdgeDistances {
    /// Distance from the leading screen edge (left in LTR, right in RTL), in logical px.
    pub leading: f64,
    /// Distance from the trailing screen edge (right in LTR, left in RTL), in logical px.
    pub trailing: f64,
}

impl Default for EdgeDistances {
    fn default() -> Self {
        Self {
            leading: f64::INFINITY,
            trailing: f64::INFINITY,
        }
    }
}

/// One typed pointer contact sample in viewport logical coordinates (`LLP 1215.000` D1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PointerSample {
    /// Host pointer identifier.
    pub pointer_id: u32,
    /// Contact phase.
    pub phase: PointerPhase,
    /// Viewport X coordinate in logical px / points.
    pub x: f64,
    /// Viewport Y coordinate in logical px / points.
    pub y: f64,
    /// Monotonic timestamp in seconds (`>= 0.0`).
    pub time_s: f64,
    /// Host-resolved distances from leading/trailing system gesture edges.
    pub edge: EdgeDistances,
}

impl PointerSample {
    /// Convenience constructor for a non-edge pointer sample.
    pub fn new(pointer_id: u32, phase: PointerPhase, x: f64, y: f64, time_s: f64) -> Self {
        Self {
            pointer_id,
            phase,
            x,
            y,
            time_s,
            edge: EdgeDistances::default(),
        }
    }
}

/// Axis restriction for a `Pan` recognizer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanAxes {
    /// Horizontal drag only.
    Horizontal,
    /// Vertical drag only.
    Vertical,
    /// Free 2D drag.
    Any,
}

/// System back-navigation edge-yield rule for horizontal pans (`LLP 1215.000` D3).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EdgeYield {
    /// Never yield to screen edges.
    None,
    /// Yield when `Down` lands within `inset` of the leading screen edge (LTR left, RTL right).
    Leading {
        /// Edge inset in logical px (default `SWIPE_EDGE = 20.0`).
        inset: f64,
    },
    /// Android predictive back: yield on both leading and trailing edges.
    BothEdges {
        /// Leading edge inset in logical px.
        leading_inset: f64,
        /// Trailing edge inset in logical px.
        trailing_inset: f64,
    },
}

impl Default for EdgeYield {
    fn default() -> Self {
        Self::Leading { inset: SWIPE_EDGE }
    }
}

/// Scroll-view arbitration policy declared on a recognizer (`LLP 1215.000` D3, E14).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScrollPolicy {
    /// Ancestor scroller wins along its scroll axes.
    YieldToScroll,
    /// Recognizer claims priority over ancestor scrollers (e.g. canvas drag).
    BlockScroll,
    /// Native recognizer and ancestor scroller may track the same contact simultaneously.
    SimultaneousWithScroll,
    /// Axis-locked separation: orthogonal scrollers yield cleanly; inner claims same-axis motion.
    #[default]
    DirectionalLock,
    /// Continuous scroll-boundary handoff (e.g. detent sheet expands to Full before scrolling,
    /// and pulling down at `contentOffset == top` hands off smoothly back to the sheet).
    HandoffScroll,
}

/// Per-platform default touch feel constants (`LLP 1215.002` D2).
///
/// Hosts opt into their native platform feel via `GestureRuntime::set_platform_feel`;
/// leaving it unset preserves deterministic cross-platform reference defaults.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlatformFeel {
    /// Pan activation slop in logical points / dp.
    pub slop: f64,
    /// Velocity projection horizon (seconds) for detent snapping.
    pub deceleration_tau_s: f64,
    /// Default settle spring config.
    pub spring: crate::SpringConfig,
}

impl PlatformFeel {
    /// iOS / UIKit tactile defaults (4pt slop, snappy critically-damped spring, 0.25s projection).
    pub const fn ios() -> Self {
        Self {
            slop: 4.0,
            deceleration_tau_s: 0.25,
            spring: crate::SpringConfig {
                stiffness: 300.0,
                damping: 32.0,
                mass: 1.0,
            },
        }
    }

    /// Android / Material defaults (8dp `ViewConfiguration` touch slop, 0.20s projection).
    pub const fn android() -> Self {
        Self {
            slop: 8.0,
            deceleration_tau_s: 0.20,
            spring: crate::SpringConfig {
                stiffness: 320.0,
                damping: 34.0,
                mass: 1.0,
            },
        }
    }

    /// Web pointer defaults (4px slop, 0.20s projection).
    pub const fn web() -> Self {
        Self {
            slop: 4.0,
            deceleration_tau_s: 0.20,
            spring: crate::SpringConfig {
                stiffness: 280.0,
                damping: 30.0,
                mass: 1.0,
            },
        }
    }
}

/// Scroll axes of an ancestor native scroller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollAxes {
    /// Not scrollable.
    None,
    /// Horizontally scrollable.
    Horizontal,
    /// Vertically scrollable.
    Vertical,
    /// Scrollable on both axes.
    Both,
}

/// Native delegate arbitration answer for one `(gesture, ancestor_scroller)` pair (`P11`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScrollDecision {
    /// Maps to UIKit `shouldRecognizeSimultaneouslyWith`.
    pub allow_simultaneous: bool,
    /// Maps to UIKit `shouldRequireFailureOf` (gesture waits for scroller to fail).
    pub require_scroll_failure: bool,
    /// Maps to Android `requestDisallowInterceptTouchEvent(true)` / UIKit inner claim.
    pub block_scroll_intercept: bool,
}

/// 6-bit CSS `touch-action` permission bitmask (`LLP 1215.000` D3).
///
/// Intersection is bitwise AND (`none = 0` strictly absorbs), making invalid
/// CSS keyword combinations mathematically unrepresentable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TouchAction(u8);

impl TouchAction {
    /// Browser may pan left.
    pub const PAN_LEFT: u8 = 1 << 0;
    /// Browser may pan right.
    pub const PAN_RIGHT: u8 = 1 << 1;
    /// Browser may pan up.
    pub const PAN_UP: u8 = 1 << 2;
    /// Browser may pan down.
    pub const PAN_DOWN: u8 = 1 << 3;
    /// Browser may pinch-zoom.
    pub const PINCH_ZOOM: u8 = 1 << 4;
    /// Browser may double-tap-zoom.
    pub const DOUBLE_TAP_ZOOM: u8 = 1 << 5;
    /// Horizontal panning (`PAN_LEFT | PAN_RIGHT`).
    pub const PAN_X: u8 = Self::PAN_LEFT | Self::PAN_RIGHT;
    /// Vertical panning (`PAN_UP | PAN_DOWN`).
    pub const PAN_Y: u8 = Self::PAN_UP | Self::PAN_DOWN;
    /// Unconstrained browser behavior (`touch-action: auto`).
    pub const AUTO: Self = Self(0b0011_1111);
    /// No browser touch defaults (`touch-action: none`).
    pub const NONE: Self = Self(0);
    /// Pan and pinch-zoom allowed, double-tap zoom suppressed (`touch-action: manipulation`).
    pub const MANIPULATION: Self = Self(0b0001_1111);

    /// Constructs a bitmask from raw 6-bit permission flags.
    pub const fn from_bits(bits: u8) -> Self {
        Self(bits & 0b0011_1111)
    }

    /// Returns the raw 6-bit permission mask.
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// Bitwise-AND intersection of two `TouchAction` masks.
    pub const fn intersect(self, other: Self) -> Self {
        let m = self.0 & other.0;
        // CSS cannot preserve double-tap-zoom when any pan or pinch bit is restricted.
        if m == Self::AUTO.0 {
            Self::AUTO
        } else {
            Self(m & !Self::DOUBLE_TAP_ZOOM)
        }
    }

    /// Serializes to canonical CSS `touch-action` text.
    pub fn as_css(self) -> String {
        let m = self.0 & 0b0011_1111;
        if m == Self::AUTO.0 {
            return "auto".into();
        }
        if m == 0 {
            return "none".into();
        }
        let m = m & !Self::DOUBLE_TAP_ZOOM;
        if m == Self::MANIPULATION.0 {
            return "manipulation".into();
        }
        let mut parts: Vec<&'static str> = Vec::with_capacity(3);
        let x = m & Self::PAN_X;
        if x == Self::PAN_X {
            parts.push("pan-x");
        } else if x == Self::PAN_LEFT {
            parts.push("pan-left");
        } else if x == Self::PAN_RIGHT {
            parts.push("pan-right");
        }
        let y = m & Self::PAN_Y;
        if y == Self::PAN_Y {
            parts.push("pan-y");
        } else if y == Self::PAN_UP {
            parts.push("pan-up");
        } else if y == Self::PAN_DOWN {
            parts.push("pan-down");
        }
        if m & Self::PINCH_ZOOM != 0 {
            parts.push("pinch-zoom");
        }
        if parts.is_empty() {
            "none".into()
        } else {
            parts.join(" ")
        }
    }
}

/// Parameterized gesture recognizer specification (`LLP 1215.000` D2).
#[derive(Debug, Clone, PartialEq)]
pub enum GestureSpec {
    /// Single- or multi-tap recognizer.
    Tap {
        /// Maximum finger drift within one tap (logical px).
        max_slop: f64,
        /// Maximum press duration for one tap (seconds).
        max_duration_s: f64,
        /// Number of taps required (`>= 1`).
        required_taps: u8,
        /// Maximum gap between consecutive taps (seconds).
        max_tap_gap_s: f64,
        /// Maximum distance between consecutive tap centers (logical px).
        max_tap_distance: f64,
    },
    /// Press-and-hold recognizer (stays active through subsequent drags).
    LongPress {
        /// Minimum dwell duration before entering `Began` (seconds).
        min_duration_s: f64,
        /// Maximum finger drift while waiting to activate (logical px).
        max_slop: f64,
    },
    /// Continuous single- or multi-pointer drag recognizer.
    Pan {
        /// Allowed drag axes.
        axes: PanAxes,
        /// Minimum travel before entering `Began` (logical px).
        min_distance: f64,
        /// Minimum concurrent pointers required (`>= 1`).
        min_pointers: u8,
        /// Maximum concurrent pointers tracked (`>= min_pointers`).
        max_pointers: u8,
        /// Cone half-angle (radians) for axis-locked directional recognition (default `PI/4`).
        lock_angle_rad: f64,
        /// System back-navigation edge-yield policy.
        edge_yield: EdgeYield,
    },
    /// Two-pointer pinch scale recognizer.
    Pinch {
        /// Minimum relative scale delta from `1.0` before entering `Began`.
        min_scale_delta: f64,
    },
    /// Two-pointer rotation recognizer with `±π` unwrapping.
    Rotate {
        /// Minimum unwrapped rotation angle (radians) before entering `Began`.
        min_angle_rad: f64,
    },
}

impl GestureSpec {
    /// Standard single-tap recognizer with Exact defaults.
    pub fn tap() -> Self {
        Self::Tap {
            max_slop: SLOP,
            max_duration_s: 0.35,
            required_taps: 1,
            max_tap_gap_s: 0.30,
            max_tap_distance: 40.0,
        }
    }

    /// Standard multi-tap recognizer (e.g. `required_taps = 2`).
    pub fn multi_tap(required_taps: u8) -> Self {
        Self::Tap {
            max_slop: SLOP,
            max_duration_s: 0.35,
            required_taps,
            max_tap_gap_s: 0.30,
            max_tap_distance: 40.0,
        }
    }

    /// Standard long-press recognizer (`0.4s`, `10px` slop).
    pub fn long_press(min_duration_s: f64) -> Self {
        Self::LongPress {
            min_duration_s,
            max_slop: 10.0,
        }
    }

    /// Standard single-finger pan recognizer for `axes`.
    pub fn pan(axes: PanAxes) -> Self {
        Self::Pan {
            axes,
            min_distance: SLOP,
            min_pointers: 1,
            max_pointers: 1,
            lock_angle_rad: FRAC_PI_4,
            edge_yield: if axes == PanAxes::Horizontal {
                EdgeYield::default()
            } else {
                EdgeYield::None
            },
        }
    }

    /// Standard two-finger pinch recognizer.
    pub fn pinch() -> Self {
        Self::Pinch {
            min_scale_delta: 0.02,
        }
    }

    /// Standard two-finger rotate recognizer.
    pub fn rotate() -> Self {
        Self::Rotate {
            min_angle_rad: 0.05,
        }
    }

    /// Validates all numeric parameters fail-closed (`P13`).
    pub fn validate(&self) -> Result<(), GestureError> {
        match *self {
            Self::Tap {
                max_slop,
                max_duration_s,
                required_taps,
                max_tap_gap_s,
                max_tap_distance,
            } => {
                if !max_slop.is_finite() || max_slop < 0.0 {
                    return Err(GestureError::InvalidSpec(
                        "tap max_slop must be finite >= 0",
                    ));
                }
                if !max_duration_s.is_finite() || max_duration_s <= 0.0 {
                    return Err(GestureError::InvalidSpec(
                        "tap max_duration_s must be finite > 0",
                    ));
                }
                if required_taps == 0 {
                    return Err(GestureError::InvalidSpec("tap required_taps must be >= 1"));
                }
                if !max_tap_gap_s.is_finite() || max_tap_gap_s < 0.0 {
                    return Err(GestureError::InvalidSpec(
                        "tap max_tap_gap_s must be finite >= 0",
                    ));
                }
                if !max_tap_distance.is_finite() || max_tap_distance <= 0.0 {
                    return Err(GestureError::InvalidSpec(
                        "tap max_tap_distance must be finite > 0",
                    ));
                }
            }
            Self::LongPress {
                min_duration_s,
                max_slop,
            } => {
                if !min_duration_s.is_finite() || min_duration_s < 0.0 {
                    return Err(GestureError::InvalidSpec(
                        "long_press min_duration_s must be finite >= 0",
                    ));
                }
                if !max_slop.is_finite() || max_slop < 0.0 {
                    return Err(GestureError::InvalidSpec(
                        "long_press max_slop must be finite >= 0",
                    ));
                }
            }
            Self::Pan {
                min_distance,
                min_pointers,
                max_pointers,
                lock_angle_rad,
                edge_yield,
                ..
            } => {
                if !min_distance.is_finite() || min_distance < 0.0 {
                    return Err(GestureError::InvalidSpec(
                        "pan min_distance must be finite >= 0",
                    ));
                }
                if min_pointers == 0
                    || max_pointers < min_pointers
                    || usize::from(max_pointers) > MAX_CONTACTS
                {
                    return Err(GestureError::InvalidSpec(
                        "pan pointer counts must satisfy 1 <= min_pointers <= max_pointers <= MAX_CONTACTS",
                    ));
                }
                if !lock_angle_rad.is_finite()
                    || lock_angle_rad <= 0.0
                    || lock_angle_rad >= std::f64::consts::FRAC_PI_2
                {
                    return Err(GestureError::InvalidSpec(
                        "pan lock_angle_rad must lie strictly in (0, pi/2)",
                    ));
                }
                match edge_yield {
                    EdgeYield::None => {}
                    EdgeYield::Leading { inset } if !inset.is_finite() || inset < 0.0 => {
                        return Err(GestureError::InvalidSpec(
                            "edge_yield inset must be finite >= 0",
                        ));
                    }
                    EdgeYield::BothEdges {
                        leading_inset,
                        trailing_inset,
                    } if !leading_inset.is_finite()
                        || leading_inset < 0.0
                        || !trailing_inset.is_finite()
                        || trailing_inset < 0.0 =>
                    {
                        return Err(GestureError::InvalidSpec(
                            "edge_yield insets must be finite >= 0",
                        ));
                    }
                    _ => {}
                }
            }
            Self::Pinch { min_scale_delta } => {
                if !min_scale_delta.is_finite() || min_scale_delta < 0.0 {
                    return Err(GestureError::InvalidSpec(
                        "pinch min_scale_delta must be finite >= 0",
                    ));
                }
            }
            Self::Rotate { min_angle_rad } => {
                if !min_angle_rad.is_finite() || min_angle_rad < 0.0 {
                    return Err(GestureError::InvalidSpec(
                        "rotate min_angle_rad must be finite >= 0",
                    ));
                }
            }
        }
        Ok(())
    }
}

/// How `Sequence(first, second)` transitions from `first` to `second` (`LLP 1215.000` D2).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SequenceMode {
    /// `second` unlocks when `first` enters `Began` on the same live contact(s) (e.g. `LongPress -> Pan`).
    OnFirstBegan,
    /// `second` unlocks after `first` reaches `Ended` until `max_gap_s` elapses (e.g. `Tap -> Pan`).
    OnFirstEnded {
        /// Maximum idle gap between `first::Ended` and `second::Began` (seconds, `> 0.0`).
        max_gap_s: f64,
    },
}

/// Bounded cross-recognizer combinator edge (`LLP 1215.000` D2).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Relation {
    /// Both recognizers may be active simultaneously on overlapping contacts.
    Simultaneous(GestureId, GestureId),
    /// When `winner` enters `Began`, `loser` fails or cancels (`Cancelled` emitted before `Began`).
    Exclusive {
        /// Higher-priority recognizer.
        winner: GestureId,
        /// Lower-priority recognizer.
        loser: GestureId,
    },
    /// `second` cannot recognize until `first` satisfies `mode`.
    Sequence {
        /// Leading recognizer.
        first: GestureId,
        /// Following recognizer.
        second: GestureId,
        /// Continuous handoff vs discrete gap window.
        mode: SequenceMode,
    },
    /// `waiter` buffers recognition until `dependency` reaches `Failed`.
    RequireFailure {
        /// Deferred recognizer.
        waiter: GestureId,
        /// Recognizer that must fail first.
        dependency: GestureId,
    },
}

/// Lifecycle phase of a `GestureEvent`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GestureEventKind {
    /// Recognizer activated and claimed its contact(s).
    Began,
    /// Continuous recognizer updated its state.
    Changed,
    /// Recognizer completed cleanly (always preceded by strictly one `Began`).
    Ended,
    /// Recognizer was interrupted or preempted (always preceded by strictly one `Began`).
    Cancelled,
}

/// Typed measurement payload carried by a `GestureEvent` (`LLP 1215.000` D1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GesturePayload {
    /// Discrete tap location and count.
    Tap {
        /// Viewport X coordinate (px).
        x: f64,
        /// Viewport Y coordinate (px).
        y: f64,
        /// Recognized tap count.
        taps: u8,
    },
    /// Long-press location and elapsed dwell duration.
    LongPress {
        /// Viewport X coordinate (px).
        x: f64,
        /// Viewport Y coordinate (px).
        y: f64,
        /// Elapsed hold duration (seconds).
        duration_s: f64,
    },
    /// Continuous pan position, re-anchored translation, velocity, and pointer count.
    Pan {
        /// Current centroid X (px).
        x: f64,
        /// Current centroid Y (px).
        y: f64,
        /// Re-anchored translation `[dx, dy]` (px; `[0, 0]` at `Began`).
        translation: [f64; 2],
        /// Estimated pointer velocity `[vx, vy]` (px/s).
        velocity: [f64; 2],
        /// Number of pointers currently bound to this pan.
        pointers: u8,
    },
    /// Two-finger pinch focal point, cumulative scale factor, and scale velocity.
    Pinch {
        /// Midpoint `[fx, fy]` of the two pinned pointers (px).
        focal: [f64; 2],
        /// Cumulative scale factor (`1.0` at anchor).
        scale: f64,
        /// Instantaneous `d(scale)/dt` (`scale_factor/s`).
        scale_velocity: f64,
    },
    /// Two-finger rotation focal point, unwrapped radians, and angular velocity.
    Rotate {
        /// Midpoint `[fx, fy]` of the two pinned pointers (px).
        focal: [f64; 2],
        /// Continuous unwrapped rotation angle (radians).
        rotation_rad: f64,
        /// Instantaneous angular velocity (`rad/s`).
        angular_velocity_rad_s: f64,
    },
}

/// One deterministic event emitted by `GestureArena`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GestureEvent {
    /// Recognizer that emitted the event.
    pub gesture_id: GestureId,
    /// Node owning the recognizer.
    pub node: u64,
    /// Lifecycle transition kind.
    pub kind: GestureEventKind,
    /// Event timestamp in seconds.
    pub time_s: f64,
    /// Typed gesture measurement payload.
    pub payload: GesturePayload,
}
