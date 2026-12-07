//! Bounded main-thread Gesture Programs, velocity-projected detents, Schmitt-trigger
//! haptics, and `Engine` spring handoff (`LLP 1215.001`).

use crate::gesture::commit::GestureCommit;
use crate::gesture::types::{
    GestureError, GestureEventKind, ProgramId, ScrollPolicy, MAX_COMPANIONS, MAX_DETENTS,
    MAX_HAPTIC_THRESHOLDS, MIN_RESISTANCE,
};
use crate::gesture::{SWIPE_KNEE, SWIPE_RESISTANCE};
use crate::property::{Property, Value};
use crate::spring::SpringConfig;

/// Pure asymmetric rubber-band forward transfer (`1:1` inside `[min, max]`, attenuated by `resistance` outside).
#[inline]
pub fn rubber_band(raw: f64, min: f64, max: f64, resistance: f64) -> f64 {
    if raw < min {
        min - (min - raw) * resistance
    } else if raw > max {
        max + (raw - max) * resistance
    } else {
        raw
    }
}

/// Exact analytical inverse of [`rubber_band`].
#[inline]
pub fn rubber_band_inv(presented: f64, min: f64, max: f64, resistance: f64) -> f64 {
    if presented < min {
        min - (min - presented) / resistance
    } else if presented > max {
        max + (presented - max) / resistance
    } else {
        presented
    }
}

/// Multiplicative log-space rubber-band forward transfer for positive scales (`> 0`).
#[inline]
pub fn scale_rubber_band(raw: f64, min: f64, max: f64, resistance: f64) -> f64 {
    let s = raw.max(1e-6);
    if s < min {
        min * libm::pow(s / min, resistance)
    } else if s > max {
        max * libm::pow(s / max, resistance)
    } else {
        s
    }
}

/// Exact analytical inverse of [`scale_rubber_band`].
#[inline]
pub fn scale_rubber_band_inv(presented: f64, min: f64, max: f64, resistance: f64) -> f64 {
    let p = presented.max(1e-6);
    if p < min {
        min * libm::pow(p / min, 1.0 / resistance)
    } else if p > max {
        max * libm::pow(p / max, 1.0 / resistance)
    } else {
        p
    }
}

/// Recognizer measurement channel feeding a [`SingleProgram`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputChannel {
    /// Horizontal pan translation (px).
    PanX,
    /// Vertical pan translation (px).
    PanY,
    /// 2D pan translation (`[dx, dy]`, valid only on `Property::Translate`).
    PanXY,
    /// Two-finger pinch scale delta.
    PinchScale,
    /// Two-finger rotation in radians (converted to degrees when bound to `Property::Rotate`).
    RotateRadians,
}

/// Canonical transfer bounds in property space (`LLP 1215.001` D1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TransferBounds {
    /// No clamping or resistance.
    Unbounded,
    /// Hard clamp with dynamic overshoot widening on mid-flight spring catch.
    Clamp {
        /// Minimum allowed value.
        min: f64,
        /// Maximum allowed value.
        max: f64,
    },
    /// Invertible rubber-band resistance outside `[min, max]` with optional hard domain floors.
    RubberBand {
        /// Lower 1:1 knee.
        min: f64,
        /// Upper 1:1 knee.
        max: f64,
        /// Attenuation factor in `[MIN_RESISTANCE, 1.0]`.
        resistance: f64,
        /// Optional hard output floor (e.g. `Some(0.0)` for `Height`).
        hard_min: Option<f64>,
        /// Optional hard output ceiling.
        hard_max: Option<f64>,
    },
}

/// Linear range mapping for secondary companion properties (`LLP 1215.001` D1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RangeMap {
    /// Input domain start (`!= in_max`).
    pub in_min: f64,
    /// Input domain end.
    pub in_max: f64,
    /// Output range start.
    pub out_min: f64,
    /// Output range end.
    pub out_max: f64,
    /// Whether to clamp `t` to `[0.0, 1.0]`.
    pub clamp: bool,
}

impl RangeMap {
    /// Evaluates the linear mapping at `x`.
    pub fn eval(self, x: f64) -> f64 {
        let mut t = (x - self.in_min) / (self.in_max - self.in_min);
        if self.clamp {
            t = t.clamp(0.0, 1.0);
        }
        self.out_min + t * (self.out_max - self.out_min)
    }

    fn validate(&self) -> Result<(), GestureError> {
        if !self.in_min.is_finite()
            || !self.in_max.is_finite()
            || !self.out_min.is_finite()
            || !self.out_max.is_finite()
        {
            return Err(GestureError::InvalidSpec(
                "RangeMap bounds must all be finite",
            ));
        }
        if self.in_min == self.in_max {
            return Err(GestureError::InvalidSpec(
                "RangeMap requires in_min != in_max",
            ));
        }
        Ok(())
    }
}

/// Secondary scalar property driven alongside a primary `SingleProgram`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CompanionBinding {
    /// Target node ID.
    pub node: u64,
    /// Scalar compositor property (`Scale`, `Rotate`, `Opacity`, `Height`).
    pub property: Property,
    /// Mapping from primary presented value to companion property value.
    pub map: RangeMap,
}

/// Signed direction for [`ReleaseRule::CommitThreshold`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommitDirection {
    /// Commit when projected value `>= threshold`.
    Positive,
    /// Commit when projected value `<= -threshold`.
    Negative,
    /// Commit on either side when `|projected| >= threshold`.
    Either,
}

/// Release settling rule executed on main at finger lift (`LLP 1215.001` D2).
#[derive(Debug, Clone, PartialEq)]
pub enum ReleaseRule {
    /// Spring back to the node's existing authored target in `Engine`.
    ReturnToRest,
    /// Project `current + velocity * projection_tau_s` onto strictly sorted detents.
    SnapDetents {
        /// Strictly increasing detent anchors (`1..=MAX_DETENTS`).
        detents: Vec<f64>,
        /// Velocity projection horizon in seconds (default `0.15`).
        projection_tau_s: f64,
    },
    /// Commit when projected value crosses `threshold` in `direction`.
    CommitThreshold {
        /// Positive commit distance threshold.
        threshold: f64,
        /// Allowed commit side(s).
        direction: CommitDirection,
        /// Velocity projection horizon in seconds (`0.0` for pure position knee).
        projection_tau_s: f64,
        /// Optional target written to `Engine` when committed (if `None`, authored target stays).
        committed_target: Option<f64>,
        /// Optional rest target written to `Engine` when not committed.
        rest_target: Option<f64>,
    },
}

/// Crossing direction filter for a [`HapticThreshold`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CrossingDirection {
    /// Fire only when crossing upward (`Below -> >= value`).
    Rising,
    /// Fire only when crossing downward (`Above -> <= value`).
    Falling,
    /// Fire on crossings in either direction.
    Both,
}

/// Platform haptic semantic cue (`LLP 1172.012 E16`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HapticKind {
    /// Light detent/selection tick.
    Selection,
    /// Light impact.
    ImpactLight,
    /// Medium impact.
    ImpactMedium,
    /// Commit/confirm threshold pulse.
    Commit,
}

/// One hysteresis-guarded haptic threshold (`LLP 1215.001` D2).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HapticThreshold {
    /// Threshold position in property space.
    pub value: f64,
    /// Haptic kind emitted on crossing.
    pub kind: HapticKind,
    /// Hysteresis band half-width (`>= 0.0`, default `4.0`).
    pub hysteresis: f64,
    /// Allowed crossing direction(s).
    pub direction: CrossingDirection,
}

/// Emitted platform haptic cue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HapticCue {
    /// Node that triggered the haptic.
    pub node: u64,
    /// Semantic haptic kind.
    pub kind: HapticKind,
}

/// Single-property bounded Gesture Program (`LLP 1215.001` D1).
#[derive(Debug, Clone, PartialEq)]
pub struct SingleProgram {
    /// Bound node ID.
    pub node: u64,
    /// Bound compositor or height property.
    pub property: Property,
    /// Input channel from the driving recognizer.
    pub channel: InputChannel,
    /// Multiplier mapping input delta into property space (e.g. `-1.0` for upward-grows-height).
    pub input_scale: f64,
    /// Bounds / rubber-band transfer in property space.
    pub bounds: TransferBounds,
    /// Release projection and target settle rule.
    pub release: ReleaseRule,
    /// Optional fallback spring when the node has no matching transition in `Engine`.
    pub spring: Option<SpringConfig>,
    /// Threshold haptic cues.
    pub haptics: Vec<HapticThreshold>,
    /// Secondary `RangeMap` companions (`<= MAX_COMPANIONS`).
    pub companions: Vec<CompanionBinding>,
    /// Optional seed value if `(node, property)` is not yet observed in `Engine`.
    pub initial_value: Option<Value>,
    /// Scroll arbitration policy for the underlying recognizer.
    pub scroll: ScrollPolicy,
}

/// Paired `(Translate, Scale)` Gesture Program for photo pan+pinch (`LLP 1215.001` D1, D3).
#[derive(Debug, Clone, PartialEq)]
pub struct TransformProgram {
    /// Bound node ID.
    pub node: u64,
    /// Node transform-origin center `[cx, cy]` in viewport logical px.
    pub center: [f64; 2],
    /// Minimum scale (`> 0.0`).
    pub min_scale: f64,
    /// Maximum scale (`>= min_scale`).
    pub max_scale: f64,
    /// Log-space rubber-band resistance outside `[min_scale, max_scale]`.
    pub scale_resistance: f64,
    /// Optional pan X/Y clamp `[min_x, max_x, min_y, max_y]` on release.
    pub pan_bounds: Option<[f64; 4]>,
    /// Optional fallback spring on release.
    pub spring: Option<SpringConfig>,
    /// Scroll arbitration policy.
    pub scroll: ScrollPolicy,
}

/// Validated main-thread Gesture Program (`LLP 1215.001`).
#[derive(Debug, Clone, PartialEq)]
pub enum GestureProgram {
    /// Single-property program (plus optional `RangeMap` companions).
    Single(SingleProgram),
    /// Paired `(Translate, Scale)` pan+pinch program with focal-point coupling.
    TransformPair(TransformProgram),
}

impl GestureProgram {
    /// Returns the primary bound node ID.
    pub fn node(&self) -> u64 {
        match self {
            Self::Single(p) => p.node,
            Self::TransformPair(p) => p.node,
        }
    }

    /// Returns a clone bound to a different `node` ID (used by `host/web` to map `ViewId` -> `motion_node`).
    pub fn with_node(&self, node: u64) -> Self {
        let mut out = self.clone();
        match &mut out {
            Self::Single(p) => p.node = node,
            Self::TransformPair(p) => p.node = node,
        }
        out
    }

    /// Recipe: horizontal swipe with knee resistance and commit haptic (`LLP 1215.001` D3).
    pub fn swipe(
        node: u64,
        direction: CommitDirection,
        knee: f64,
        resistance: f64,
        committed_target: Option<f64>,
    ) -> Self {
        let (min, max, haptics) = match direction {
            CommitDirection::Positive => (
                0.0,
                knee,
                vec![HapticThreshold {
                    value: knee,
                    kind: HapticKind::Commit,
                    hysteresis: 4.0,
                    direction: CrossingDirection::Rising,
                }],
            ),
            CommitDirection::Negative => (
                -knee,
                0.0,
                vec![HapticThreshold {
                    value: -knee,
                    kind: HapticKind::Commit,
                    hysteresis: 4.0,
                    direction: CrossingDirection::Falling,
                }],
            ),
            CommitDirection::Either => (
                -knee,
                knee,
                vec![
                    HapticThreshold {
                        value: knee,
                        kind: HapticKind::Commit,
                        hysteresis: 4.0,
                        direction: CrossingDirection::Rising,
                    },
                    HapticThreshold {
                        value: -knee,
                        kind: HapticKind::Commit,
                        hysteresis: 4.0,
                        direction: CrossingDirection::Falling,
                    },
                ],
            ),
        };
        Self::Single(SingleProgram {
            node,
            property: Property::Translate,
            channel: InputChannel::PanX,
            input_scale: 1.0,
            bounds: TransferBounds::RubberBand {
                min,
                max,
                resistance,
                hard_min: None,
                hard_max: None,
            },
            release: ReleaseRule::CommitThreshold {
                threshold: knee,
                direction,
                projection_tau_s: 0.0,
                committed_target,
                rest_target: Some(0.0),
            },
            spring: Some(SpringConfig::default()),
            haptics,
            companions: Vec::new(),
            initial_value: None,
            scroll: ScrollPolicy::DirectionalLock,
        })
    }

    /// Recipe: standard swipe with Exact defaults (`SWIPE_KNEE`, `SWIPE_RESISTANCE`).
    pub fn default_swipe(node: u64, direction: CommitDirection) -> Self {
        Self::swipe(node, direction, SWIPE_KNEE, SWIPE_RESISTANCE, None)
    }

    /// Recipe: multi-detent sheet / drawer with rubber-band overscroll and detent selection haptics.
    pub fn sheet_detents(
        node: u64,
        property: Property,
        detents: Vec<f64>,
        resistance: f64,
    ) -> Self {
        let min = detents.first().copied().unwrap_or(0.0);
        let max = detents.last().copied().unwrap_or(0.0);
        let haptics = detents
            .iter()
            .map(|&value| HapticThreshold {
                value,
                kind: HapticKind::Selection,
                hysteresis: 4.0,
                direction: CrossingDirection::Both,
            })
            .collect();
        let (hard_min, hard_max) = domain_floors(property);
        Self::Single(SingleProgram {
            node,
            property,
            channel: InputChannel::PanY,
            input_scale: 1.0,
            bounds: TransferBounds::RubberBand {
                min,
                max,
                resistance,
                hard_min,
                hard_max,
            },
            release: ReleaseRule::SnapDetents {
                detents,
                projection_tau_s: 0.15,
            },
            spring: Some(SpringConfig::default()),
            haptics,
            companions: Vec::new(),
            initial_value: None,
            scroll: ScrollPolicy::DirectionalLock,
        })
    }

    /// Recipe: multi-owner height drag (upward drag grows height; no single-owner cap).
    pub fn height_drag(node: u64, min_height: f64, max_height: f64, detents: Vec<f64>) -> Self {
        let haptics = detents
            .iter()
            .map(|&value| HapticThreshold {
                value,
                kind: HapticKind::Selection,
                hysteresis: 4.0,
                direction: CrossingDirection::Both,
            })
            .collect();
        Self::Single(SingleProgram {
            node,
            property: Property::Height,
            channel: InputChannel::PanY,
            input_scale: -1.0,
            bounds: TransferBounds::RubberBand {
                min: min_height,
                max: max_height,
                resistance: SWIPE_RESISTANCE,
                hard_min: Some(0.0),
                hard_max: Some(f32::MAX as f64),
            },
            release: ReleaseRule::SnapDetents {
                detents,
                projection_tau_s: 0.15,
            },
            spring: Some(SpringConfig::default()),
            haptics,
            companions: Vec::new(),
            initial_value: None,
            scroll: ScrollPolicy::DirectionalLock,
        })
    }

    /// Recipe: paired `(Translate, Scale)` photo pan+pinch program with focal-point coupling.
    pub fn photo_transform(node: u64, center: [f64; 2], min_scale: f64, max_scale: f64) -> Self {
        Self::TransformPair(TransformProgram {
            node,
            center,
            min_scale,
            max_scale,
            scale_resistance: SWIPE_RESISTANCE,
            pan_bounds: None,
            spring: Some(SpringConfig::default()),
            scroll: ScrollPolicy::BlockScroll,
        })
    }

    /// Validates all bounds, channels, properties, springs, detents, and companions fail-closed (`P13`).
    pub fn validate(&self) -> Result<(), GestureError> {
        match self {
            Self::Single(p) => p.validate(),
            Self::TransformPair(p) => p.validate(),
        }
    }
}

impl SingleProgram {
    fn validate(&self) -> Result<(), GestureError> {
        if !matches!(
            self.property,
            Property::Translate
                | Property::Scale
                | Property::Rotate
                | Property::Opacity
                | Property::Height
        ) {
            return Err(GestureError::InvalidSpec(
                "GestureProgram property must be Translate, Scale, Rotate, Opacity, or Height",
            ));
        }
        if self.channel == InputChannel::PanXY && self.property != Property::Translate {
            return Err(GestureError::InvalidSpec(
                "InputChannel::PanXY may only bind to Property::Translate",
            ));
        }
        if !self.input_scale.is_finite() || self.input_scale == 0.0 {
            return Err(GestureError::InvalidSpec(
                "input_scale must be finite and non-zero",
            ));
        }
        match self.bounds {
            TransferBounds::Unbounded => {}
            TransferBounds::Clamp { min, max } => {
                if !min.is_finite() || !max.is_finite() || min > max {
                    return Err(GestureError::InvalidSpec(
                        "Clamp requires finite min <= max",
                    ));
                }
                check_domain_bounds(self.property, min, max)?;
            }
            TransferBounds::RubberBand {
                min,
                max,
                resistance,
                hard_min,
                hard_max,
            } => {
                if !min.is_finite() || !max.is_finite() || min > max {
                    return Err(GestureError::InvalidSpec(
                        "RubberBand requires finite min <= max",
                    ));
                }
                if !resistance.is_finite() || resistance < MIN_RESISTANCE || resistance > 1.0 {
                    return Err(GestureError::InvalidSpec(
                        "RubberBand resistance must be finite in [1e-3, 1.0]",
                    ));
                }
                if let Some(hm) = hard_min {
                    if !hm.is_finite() {
                        return Err(GestureError::InvalidSpec("hard_min must be finite"));
                    }
                }
                if let Some(hx) = hard_max {
                    if !hx.is_finite() {
                        return Err(GestureError::InvalidSpec("hard_max must be finite"));
                    }
                }
                if let (Some(hm), Some(hx)) = (hard_min, hard_max) {
                    if hm > hx {
                        return Err(GestureError::InvalidSpec("hard_min must be <= hard_max"));
                    }
                }
                check_domain_bounds(self.property, min, max)?;
            }
        }
        match &self.release {
            ReleaseRule::ReturnToRest => {}
            ReleaseRule::SnapDetents {
                detents,
                projection_tau_s,
            } => {
                if detents.is_empty() || detents.len() > MAX_DETENTS {
                    return Err(GestureError::InvalidSpec(
                        "SnapDetents requires 1..=MAX_DETENTS anchors",
                    ));
                }
                if !projection_tau_s.is_finite() || *projection_tau_s < 0.0 {
                    return Err(GestureError::InvalidSpec(
                        "projection_tau_s must be finite >= 0",
                    ));
                }
                for w in detents.windows(2) {
                    if !w[0].is_finite() || !w[1].is_finite() || w[0] >= w[1] {
                        return Err(GestureError::InvalidSpec(
                            "SnapDetents must be finite and strictly increasing",
                        ));
                    }
                }
                if !detents[0].is_finite() {
                    return Err(GestureError::InvalidSpec("SnapDetents must be finite"));
                }
                check_domain_bounds(self.property, detents[0], *detents.last().unwrap())?;
            }
            ReleaseRule::CommitThreshold {
                threshold,
                projection_tau_s,
                committed_target,
                rest_target,
                ..
            } => {
                if !threshold.is_finite() || *threshold < 0.0 {
                    return Err(GestureError::InvalidSpec(
                        "CommitThreshold threshold must be finite >= 0",
                    ));
                }
                if !projection_tau_s.is_finite() || *projection_tau_s < 0.0 {
                    return Err(GestureError::InvalidSpec(
                        "CommitThreshold projection_tau_s must be finite >= 0",
                    ));
                }
                if let Some(t) = committed_target {
                    if !t.is_finite() {
                        return Err(GestureError::InvalidSpec("committed_target must be finite"));
                    }
                }
                if let Some(t) = rest_target {
                    if !t.is_finite() {
                        return Err(GestureError::InvalidSpec("rest_target must be finite"));
                    }
                }
            }
        }
        if let Some(sp) = self.spring {
            sp.validate()
                .map_err(|_| GestureError::InvalidSpec("invalid fallback SpringConfig"))?;
        }
        if self.haptics.len() > MAX_HAPTIC_THRESHOLDS {
            return Err(GestureError::InvalidSpec(
                "haptics count exceeds MAX_HAPTIC_THRESHOLDS",
            ));
        }
        for h in &self.haptics {
            if !h.value.is_finite() || !h.hysteresis.is_finite() || h.hysteresis < 0.0 {
                return Err(GestureError::InvalidSpec(
                    "HapticThreshold value and hysteresis must be finite with hysteresis >= 0",
                ));
            }
        }
        if self.companions.len() > MAX_COMPANIONS {
            return Err(GestureError::InvalidSpec(
                "companions count exceeds MAX_COMPANIONS",
            ));
        }
        for c in &self.companions {
            if !matches!(
                c.property,
                Property::Scale | Property::Rotate | Property::Opacity | Property::Height
            ) {
                return Err(GestureError::InvalidSpec(
                    "companion property must be scalar (Scale, Rotate, Opacity, Height)",
                ));
            }
            c.map.validate()?;
        }
        if let Some(v) = self.initial_value {
            if !v.is_finite() || !v.fits(self.property) {
                return Err(GestureError::InvalidSpec(
                    "initial_value is non-finite or incompatible with property shape",
                ));
            }
        }
        Ok(())
    }
}

impl TransformProgram {
    fn validate(&self) -> Result<(), GestureError> {
        if !self.center[0].is_finite() || !self.center[1].is_finite() {
            return Err(GestureError::InvalidSpec(
                "TransformPair center must be finite",
            ));
        }
        if !self.min_scale.is_finite()
            || !self.max_scale.is_finite()
            || self.min_scale <= 0.0
            || self.min_scale > self.max_scale
        {
            return Err(GestureError::InvalidSpec(
                "TransformPair requires finite 0 < min_scale <= max_scale",
            ));
        }
        if !self.scale_resistance.is_finite()
            || self.scale_resistance < MIN_RESISTANCE
            || self.scale_resistance > 1.0
        {
            return Err(GestureError::InvalidSpec(
                "TransformPair scale_resistance must lie in [1e-3, 1.0]",
            ));
        }
        if let Some(b) = self.pan_bounds {
            if !b.iter().all(|v| v.is_finite()) || b[0] > b[1] || b[2] > b[3] {
                return Err(GestureError::InvalidSpec(
                    "TransformPair pan_bounds require finite min <= max",
                ));
            }
        }
        if let Some(sp) = self.spring {
            sp.validate()
                .map_err(|_| GestureError::InvalidSpec("invalid fallback SpringConfig"))?;
        }
        Ok(())
    }
}

pub(crate) fn domain_floors(property: Property) -> (Option<f64>, Option<f64>) {
    match property {
        Property::Height => (Some(0.0), Some(f32::MAX as f64)),
        Property::Opacity => (Some(0.0), Some(1.0)),
        Property::Scale => (Some(1e-4), None),
        _ => (None, None),
    }
}

fn check_domain_bounds(property: Property, min: f64, max: f64) -> Result<(), GestureError> {
    match property {
        Property::Height if min < 0.0 || max > f32::MAX as f64 => Err(GestureError::InvalidSpec(
            "Height bounds must lie within [0.0, f32::MAX]",
        )),
        Property::Scale if min <= 0.0 => Err(GestureError::InvalidSpec(
            "Scale bounds must be strictly positive",
        )),
        Property::Opacity if min < 0.0 || max > 1.0 => Err(GestureError::InvalidSpec(
            "Opacity bounds must lie within [0.0, 1.0]",
        )),
        _ => Ok(()),
    }
}

/// Output events produced by [`GestureRuntime`] for hosts and WASM bridges (`LLP 1215.001` D4).
#[derive(Debug, Clone, PartialEq)]
pub enum GestureProgramEvent {
    /// Recognizer/program lifecycle transition.
    Lifecycle {
        /// Program ID.
        program_id: ProgramId,
        /// Target node ID.
        node: u64,
        /// Primary property.
        property: Property,
        /// Transition kind (`Began`, `Changed`, `Ended`, `Cancelled`).
        kind: GestureEventKind,
        /// Committed target on `Ended` when a detent or commit threshold updated the target.
        committed_target: Option<Value>,
        /// Whether a `CommitThreshold` triggered on `Ended`.
        committed: bool,
        /// Post-transfer release velocity `[vx, vy]`.
        velocity: [f64; 2],
    },
    /// Live presentation value to apply immediately to DOM/native layer while held (`Began`/`Changed`).
    Present {
        /// Program ID.
        program_id: ProgramId,
        /// Target node ID (primary or companion).
        node: u64,
        /// Target property.
        property: Property,
        /// Presented value (4-component for `Translate`, scalar in `x` otherwise).
        value: Value,
    },
    /// Threshold haptic cue (`E16`).
    Haptic(HapticCue),
    /// Committed gesture action emitted on clean `Up` release (`LLP 1215.003` D2).
    Commit(GestureCommit),
}

pub(crate) fn eval_scalar_bounds(
    caught: f64,
    origin: f64,
    delta: f64,
    bounds: TransferBounds,
    property: Property,
    dyn_clamp_min: &mut f64,
    dyn_clamp_max: &mut f64,
) -> f64 {
    if delta == 0.0 {
        return caught;
    }
    let mut out = match bounds {
        TransferBounds::Unbounded => caught + delta,
        TransferBounds::Clamp { min, max } => {
            let raw = caught + delta;
            let clamped = raw.clamp(*dyn_clamp_min, *dyn_clamp_max);
            if *dyn_clamp_min < min && clamped > *dyn_clamp_min {
                *dyn_clamp_min = clamped.min(min);
            }
            if *dyn_clamp_max > max && clamped < *dyn_clamp_max {
                *dyn_clamp_max = clamped.max(max);
            }
            clamped
        }
        TransferBounds::RubberBand {
            resistance,
            hard_min,
            hard_max,
            ..
        } => {
            let mut v = rubber_band(origin + delta, *dyn_clamp_min, *dyn_clamp_max, resistance);
            if let Some(lo) = hard_min {
                v = v.max(lo);
            }
            if let Some(hi) = hard_max {
                v = v.min(hi);
            }
            v
        }
    };
    let (dmin, dmax) = domain_floors(property);
    if let Some(lo) = dmin {
        out = out.max(lo);
    }
    if let Some(hi) = dmax {
        out = out.min(hi);
    }
    out
}

pub(crate) fn clamp_velocity(v: Value) -> Value {
    let f = |c: f64| {
        if c.is_finite() {
            c.clamp(
                -crate::gesture::types::MAX_RELEASE_VELOCITY,
                crate::gesture::types::MAX_RELEASE_VELOCITY,
            )
        } else {
            0.0
        }
    };
    Value::four(f(v.x), f(v.y), 0.0, 0.0)
}

pub(crate) fn mask_and_clamp_velocity(
    property: Property,
    channel: InputChannel,
    v: Value,
) -> Value {
    let v = clamp_velocity(v);
    match (property, channel) {
        (Property::Translate, InputChannel::PanX) => Value::four(v.x, 0.0, 0.0, 0.0),
        (Property::Translate, InputChannel::PanY) => Value::four(0.0, v.y, 0.0, 0.0),
        (Property::Translate, InputChannel::PanXY) => Value::four(v.x, v.y, 0.0, 0.0),
        _ => Value::scalar(v.x),
    }
}

pub(crate) fn select_detent(current: f64, velocity: f64, tau_s: f64, detents: &[f64]) -> f64 {
    let projected = current + velocity * tau_s;
    if !projected.is_finite() {
        return if projected.is_sign_negative() {
            detents[0]
        } else {
            *detents.last().unwrap()
        };
    }
    let mut best = detents[0];
    let mut best_dist = (projected - best).abs();
    for &d in &detents[1..] {
        let dist = (projected - d).abs();
        let tie_prefer_higher = (dist - best_dist).abs() <= 1e-9 && velocity > 0.0;
        if dist < best_dist - 1e-9 || tie_prefer_higher {
            best = d;
            best_dist = dist;
        }
    }
    best
}
