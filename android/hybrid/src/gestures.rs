//! Session-scoped gesture runtime + motion engine for the Android hybrid host (`LLP 1215.002`).
//!
//! All mutable state hangs off [`HybridGestureSession`] (zero process-wide globals, `P12`).

use exact_motion::gesture::{
    parse_gesture_dsl, EdgeDistances, GestureClause, GestureEventKind, GestureId,
    GestureProgramEvent, GestureRuntime, GestureSpec, HapticCue, HapticKind, PlatformFeel,
    PointerPhase, PointerSample, ScrollAxes,
};
use exact_motion::{
    Change, Engine, Property, TimingFunction, Transition, TransitionProperty, Transitions, Value,
};

/// Scroll arbitration bitmask constants shared with `GestureController.kt`.
pub const SCROLL_ALLOW_SIMULTANEOUS: u32 = 1 << 0;
pub const SCROLL_REQUIRE_FAILURE: u32 = 1 << 1;
pub const SCROLL_BLOCK_INTERCEPT: u32 = 1 << 2;

/// Recognizer lifecycle state codes returned to `GestureController.kt`.
pub const STATE_POSSIBLE: u32 = 0;
pub const STATE_BEGAN: u32 = 1;
pub const STATE_CHANGED: u32 = 2;
pub const STATE_ENDED: u32 = 3;
pub const STATE_CANCELLED: u32 = 4;

/// Session-scoped Android gesture runtime + motion spring engine (`P12`).
pub struct HybridGestureSession {
    engine: Engine,
    runtime: GestureRuntime,
    pending_haptics: Vec<HapticCue>,
}

impl HybridGestureSession {
    /// Creates a new gesture session calibrated to Android's `scaledTouchSlop` in dp.
    pub fn new(scaled_touch_slop_dp: f64) -> Self {
        let mut feel = PlatformFeel::android();
        if scaled_touch_slop_dp.is_finite() && scaled_touch_slop_dp > 0.0 {
            feel.slop = scaled_touch_slop_dp;
        }
        let mut runtime = GestureRuntime::new();
        runtime.set_platform_feel(feel);
        Self {
            engine: Engine::new(),
            runtime,
            pending_haptics: Vec::new(),
        }
    }

    fn slop(&self) -> f64 {
        self.runtime.platform_feel().map_or(8.0, |f| f.slop)
    }

    fn seed_node(&mut self, node: u64) {
        let now = self.engine.now();
        for (prop, val) in [
            (Property::Translate, Value::new(0.0, 0.0)),
            (Property::Scale, Value::new(1.0, 0.0)),
            (Property::Rotate, Value::new(0.0, 0.0)),
            (Property::Opacity, Value::new(1.0, 0.0)),
        ] {
            if self.engine.value(node, prop).is_none() {
                let _ = self.engine.advance(now);
                let _ = self.engine.observe(Change {
                    node,
                    property: prop,
                    value: val,
                    velocity: None,
                });
                let _ = self.engine.frame();
            }
        }
        let spring = Transition::new(
            TransitionProperty::All,
            0.0,
            TimingFunction::Spring(PlatformFeel::android().spring),
        );
        let _ = self.engine.set_transitions(node, Transitions(vec![spring]));
    }

    /// Registers a Contract `gesture="..."` DSL on `node` and returns the primary `GestureId` (`0` on error).
    pub fn register_dsl(&mut self, node: u64, dsl: &str) -> u32 {
        self.seed_node(node);
        let Ok(parsed) = parse_gesture_dsl(dsl) else {
            return 0;
        };
        let only_recognizers = parsed
            .clauses
            .iter()
            .all(|c| matches!(c, GestureClause::Recognizer { .. }));
        if only_recognizers {
            let mut first = 0u32;
            let slop = self.slop();
            for clause in parsed.clauses {
                if let GestureClause::Recognizer { mut spec, scroll } = clause {
                    match &mut spec {
                        GestureSpec::Pan { min_distance, .. } => {
                            *min_distance = min_distance.max(slop);
                        }
                        GestureSpec::Tap { max_slop, .. } => {
                            *max_slop = max_slop.max(slop);
                        }
                        _ => {}
                    }
                    if let Ok(gid) = self.runtime.arena_mut().register(node, spec, scroll) {
                        if first == 0 {
                            first = gid.0;
                        }
                    }
                }
            }
            return first;
        }
        self.runtime
            .register_dsl(node, dsl)
            .ok()
            .and_then(|pids| {
                pids.first()
                    .and_then(|p| self.runtime.primary_gesture_id(*p).map(|g| g.0))
            })
            .unwrap_or(0)
    }

    /// Queries the scroll arbitration bitmask for `(gesture_id, scroller_axes)`.
    pub fn scroll_arbitration(&self, gesture_id: u32, scroller_axes: u32) -> u32 {
        let axes = match scroller_axes {
            1 => ScrollAxes::Horizontal,
            2 => ScrollAxes::Vertical,
            3 => ScrollAxes::Both,
            _ => ScrollAxes::None,
        };
        let Some(d) = self
            .runtime
            .arena()
            .scroll_arbitration(GestureId(gesture_id), axes)
        else {
            return 0;
        };
        let mut bits = 0u32;
        if d.allow_simultaneous {
            bits |= SCROLL_ALLOW_SIMULTANEOUS;
        }
        if d.require_scroll_failure {
            bits |= SCROLL_REQUIRE_FAILURE;
        }
        if d.block_scroll_intercept {
            bits |= SCROLL_BLOCK_INTERCEPT;
        }
        bits
    }

    /// Steps one pointer sample through `GestureRuntime` and returns `STATE_*`.
    #[allow(clippy::too_many_arguments)]
    pub fn step_pointer(
        &mut self,
        pointer_id: u32,
        phase: u32,
        x: f64,
        y: f64,
        time_s: f64,
        leading_edge: f64,
        trailing_edge: f64,
        hit_chain: &[u64],
    ) -> u32 {
        let phase = match phase {
            0 => PointerPhase::Down,
            1 => PointerPhase::Move,
            2 => PointerPhase::Up,
            4 => PointerPhase::LostCapture,
            _ => PointerPhase::Cancel,
        };
        let sample = PointerSample {
            pointer_id,
            phase,
            x,
            y,
            time_s,
            edge: EdgeDistances {
                leading: leading_edge,
                trailing: trailing_edge,
            },
        };
        let res = if phase == PointerPhase::Down {
            self.runtime.step_down(sample, hit_chain, &mut self.engine)
        } else {
            self.runtime.step(sample, &mut self.engine)
        };
        match res {
            Ok(evs) => self.record_events(evs),
            Err(_) => STATE_POSSIBLE,
        }
    }

    /// Advances active recognizer deadlines to `now_s`.
    pub fn advance(&mut self, now_s: f64) -> u32 {
        match self.runtime.advance(now_s, &mut self.engine) {
            Ok(evs) => self.record_events(evs),
            Err(_) => STATE_POSSIBLE,
        }
    }

    /// Detaches all gesture programs on `node`.
    pub fn detach_node(&mut self, node: u64) {
        let evs = self.runtime.detach_node(node, &mut self.engine);
        let _ = self.record_events(evs);
    }

    /// Samples `[tx, ty, scale, rotate_deg, opacity]` at `now_s`; returns `true` while active.
    pub fn sample_transform(&mut self, node: u64, now_s: f64) -> ([f64; 5], bool) {
        let t = now_s.max(self.engine.now());
        let _ = self.engine.advance(t);
        let _ = self.engine.frame();
        let tr = self
            .engine
            .value(node, Property::Translate)
            .unwrap_or(Value::new(0.0, 0.0));
        let sc = self
            .engine
            .value(node, Property::Scale)
            .unwrap_or(Value::new(1.0, 0.0));
        let rot = self
            .engine
            .value(node, Property::Rotate)
            .unwrap_or(Value::new(0.0, 0.0));
        let op = self
            .engine
            .value(node, Property::Opacity)
            .unwrap_or(Value::new(1.0, 0.0));
        let active = self.engine.settle_time().is_some()
            || Property::ALL.iter().any(|p| self.engine.is_held(node, *p));
        ([tr.x, tr.y, sc.x, rot.x, op.x], active)
    }

    /// Returns `(min_detent, max_detent)` when `node` declares a vertical `scroll=handoff` detent sheet.
    pub fn handoff_bounds(&self, node: u64) -> Option<(f64, f64)> {
        self.runtime.handoff_detent_bounds(node)
    }

    /// Drains queued haptic wire codes (`0=Selection, 1=Light, 2=Medium, 3=Commit`).
    pub fn take_haptics(&mut self) -> Vec<i32> {
        self.pending_haptics
            .drain(..)
            .map(|c| match c.kind {
                HapticKind::Selection => 0,
                HapticKind::ImpactLight => 1,
                HapticKind::ImpactMedium => 2,
                HapticKind::Commit => 3,
            })
            .collect()
    }

    fn record_events(&mut self, evs: Vec<GestureProgramEvent>) -> u32 {
        let mut state = STATE_POSSIBLE;
        for ev in evs {
            match ev {
                GestureProgramEvent::Lifecycle { kind, .. } => {
                    state = match kind {
                        GestureEventKind::Began => STATE_BEGAN,
                        GestureEventKind::Changed => STATE_CHANGED,
                        GestureEventKind::Ended => STATE_ENDED,
                        GestureEventKind::Cancelled => STATE_CANCELLED,
                    };
                }
                GestureProgramEvent::Haptic(cue) => self.pending_haptics.push(cue),
                GestureProgramEvent::Present { .. } => {}
            }
        }
        state
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hybrid_gesture_session_drives_swipe_transform_and_handoff_sheet() {
        let mut s = HybridGestureSession::new(8.0);
        let swipe_gid = s.register_dsl(1, "swipe(both, knee=64, commit=110, resistance=0.2)");
        let photo_gid = s.register_dsl(2, "photo-transform(min-scale=0.6, max-scale=3.0)");
        let sheet_gid = s.register_dsl(
            3,
            "detents(translate, -240, -120, 0, resistance=0.2, scroll=handoff)",
        );
        assert!(swipe_gid > 0 && photo_gid > swipe_gid && sheet_gid >= photo_gid + 3);
        assert_eq!(s.handoff_bounds(3), Some((-240.0, 0.0)));
        assert_eq!(
            s.scroll_arbitration(sheet_gid, 2),
            SCROLL_ALLOW_SIMULTANEOUS
        );

        // Drag swipe card left past knee and release -> commits to -110 with haptic + spring!
        assert_eq!(
            s.step_pointer(1, 0, 0.0, 0.0, 0.0, 200.0, 200.0, &[1]),
            STATE_POSSIBLE
        );
        assert_eq!(
            s.step_pointer(1, 1, -12.0, 0.0, 0.01, 188.0, 212.0, &[]),
            STATE_BEGAN
        );
        assert_eq!(
            s.step_pointer(1, 1, -90.0, 0.0, 0.04, 110.0, 290.0, &[]),
            STATE_CHANGED
        );
        assert!(!s.take_haptics().is_empty());
        assert_eq!(
            s.step_pointer(1, 2, -90.0, 0.0, 0.05, 110.0, 290.0, &[]),
            STATE_ENDED
        );
        let (mid, active) = s.sample_transform(1, 0.10);
        assert!(active && mid[0] < -60.0, "mid tx={}", mid[0]);
        let (done, still_active) = s.sample_transform(1, 2.0);
        assert!(
            !still_active && (done[0] + 110.0).abs() < 1e-2,
            "settled tx={}",
            done[0]
        );
    }
}
