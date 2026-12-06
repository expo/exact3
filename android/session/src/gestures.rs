//! Opt-in session-scoped Android hybrid gesture bridge (`LLP 1215.002` D2, P9, P12).
//!
//! Compiled only when `exact-android-session` enables feature `gestures`; default
//! `Hello` APKs never link `exact-motion` and add 0 bytes.

use exact_motion::gesture::{
    parse_gesture_dsl, GestureClause, GestureEventKind, GestureId, GestureProgramEvent,
    GestureRuntime, GestureSpec, HapticCue, HapticKind, PointerPhase, PointerSample, ProgramId,
    ScrollAxes,
};
use exact_motion::{Change, Engine, Property, Value};

/// Scroll arbitration bitmask returned to Java `ExactGestureBridge`.
pub const SCROLL_ALLOW_SIMULTANEOUS: u32 = 1 << 0;
/// Bit indicating the gesture should yield / require ancestor scroll failure.
pub const SCROLL_REQUIRE_FAILURE: u32 = 1 << 1;
/// Bit indicating `ViewParent.requestDisallowInterceptTouchEvent(true)` should be called.
pub const SCROLL_BLOCK_INTERCEPT: u32 = 1 << 2;

/// Session-scoped Android gesture runtime + motion engine (zero global mutable state, `P12`).
pub struct AndroidGestureSession {
    engine: Engine,
    runtime: GestureRuntime,
    last_events: Vec<GestureProgramEvent>,
    pending_haptics: Vec<HapticCue>,
}

impl AndroidGestureSession {
    /// Creates a new Android gesture session calibrated to `ViewConfiguration.getScaledTouchSlop()`.
    pub fn new(scaled_touch_slop: f64) -> Self {
        let mut feel = exact_motion::gesture::PlatformFeel::android();
        if scaled_touch_slop.is_finite() && scaled_touch_slop > 0.0 {
            feel.slop = scaled_touch_slop;
        }
        let mut runtime = GestureRuntime::new();
        runtime.set_platform_feel(feel);
        Self {
            engine: Engine::new(),
            runtime,
            last_events: Vec::new(),
            pending_haptics: Vec::new(),
        }
    }

    /// Configured density-scaled touch slop (logical px).
    pub fn scaled_touch_slop(&self) -> f64 {
        self.runtime.platform_feel().map_or(8.0, |f| f.slop)
    }

    /// Seeds or updates a node's observed value in this session's `Engine`.
    pub fn observe(&mut self, node: u64, property: Property, value: Value, time_s: f64) -> bool {
        let t = time_s.max(self.engine.now());
        if self.engine.advance(t).is_err() {
            return false;
        }
        let ok = self
            .engine
            .observe(Change {
                node,
                property,
                value,
                velocity: None,
            })
            .is_ok();
        if ok {
            let _ = self.engine.frame();
        }
        ok
    }

    /// Parses and registers a Contract `gesture="..."` DSL string on `node`, applying
    /// Android's `scaled_touch_slop` floor to pan/tap recognizers so density-scaled
    /// touch tolerances match the platform (`LLP 1215.002` D2).
    pub fn register_dsl(&mut self, node: u64, dsl: &str) -> Result<Vec<ProgramId>, String> {
        let parsed = parse_gesture_dsl(dsl).map_err(|e| e.to_string())?;
        // For standalone recognizers, enforce platform scaled_touch_slop as a minimum slop floor.
        let has_only_recognizers = parsed
            .clauses
            .iter()
            .all(|c| matches!(c, GestureClause::Recognizer { .. }));
        if has_only_recognizers {
            for clause in parsed.clauses {
                if let GestureClause::Recognizer { mut spec, scroll } = clause {
                    match &mut spec {
                        GestureSpec::Pan { min_distance, .. } => {
                            *min_distance = min_distance.max(self.scaled_touch_slop());
                        }
                        GestureSpec::Tap { max_slop, .. } => {
                            *max_slop = max_slop.max(self.scaled_touch_slop());
                        }
                        _ => {}
                    }
                    self.runtime
                        .arena_mut()
                        .register(node, spec, scroll)
                        .map_err(|e| e.to_string())?;
                }
            }
            return Ok(Vec::new());
        }
        self.runtime
            .register_dsl(node, dsl)
            .map_err(|e| e.to_string())
    }

    /// Computes `ScrollDecision` bitmask for `(gesture_id, scroller_axes)` to drive
    /// `ViewParent.requestDisallowInterceptTouchEvent`.
    pub fn scroll_arbitration(&self, gesture_id: GestureId, scroller_axes: ScrollAxes) -> u32 {
        let Some(d) = self
            .runtime
            .arena()
            .scroll_arbitration(gesture_id, scroller_axes)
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

    /// Steps one `MotionEvent` sample through `GestureRuntime`.
    pub fn step_pointer(
        &mut self,
        sample: PointerSample,
        hit_chain: &[u64],
    ) -> Result<&[GestureProgramEvent], String> {
        let evs = if sample.phase == PointerPhase::Down {
            self.runtime
                .step_down(sample, hit_chain, &mut self.engine)
                .map_err(|e| e.to_string())?
        } else {
            self.runtime
                .step(sample, &mut self.engine)
                .map_err(|e| e.to_string())?
        };
        self.record_events(evs);
        Ok(&self.last_events)
    }

    /// Advances active recognizer deadlines to `now_s`.
    pub fn advance(&mut self, now_s: f64) -> Result<&[GestureProgramEvent], String> {
        let evs = self
            .runtime
            .advance(now_s, &mut self.engine)
            .map_err(|e| e.to_string())?;
        self.record_events(evs);
        Ok(&self.last_events)
    }

    /// Earliest active deadline in seconds (`None` when idle).
    pub fn next_deadline(&self) -> Option<f64> {
        self.runtime.next_deadline()
    }

    /// Detaches all gesture programs on `node`.
    pub fn detach_node(&mut self, node: u64) {
        let evs = self.runtime.detach_node(node, &mut self.engine);
        self.record_events(evs);
    }

    /// Drains queued haptic cues once.
    pub fn take_haptics(&mut self) -> Vec<HapticCue> {
        core::mem::take(&mut self.pending_haptics)
    }

    fn record_events(&mut self, evs: Vec<GestureProgramEvent>) {
        for ev in &evs {
            if let GestureProgramEvent::Haptic(cue) = ev {
                self.pending_haptics.push(*cue);
            }
        }
        self.last_events = evs;
    }
}

/// Maps [`HapticKind`] to the integer wire code consumed by `ExactGestureBridge.java`.
pub fn haptic_wire_code(kind: HapticKind) -> i32 {
    match kind {
        HapticKind::Selection => 0,
        HapticKind::ImpactLight => 1,
        HapticKind::ImpactMedium => 2,
        HapticKind::Commit => 3,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use exact_motion::gesture::{EdgeDistances, EdgeYield, PanAxes, ScrollPolicy};

    #[test]
    fn seeded_android_hybrid_slop_scroll_and_haptics() {
        // 1. Density-scaled touch slop (e.g. 12px on high-density Android device) prevents early pan.
        let mut s = AndroidGestureSession::new(12.0);
        assert_eq!(s.scaled_touch_slop(), 12.0);
        s.register_dsl(5, "pan(x, slop=4, scroll=block)").unwrap();
        // Move only 8px (< 12px scaled slop): must NOT begin yet!
        s.runtime
            .arena_mut()
            .step_down(
                PointerSample::new(1, PointerPhase::Down, 100.0, 50.0, 0.0),
                &[5],
            )
            .unwrap();
        let early = s
            .runtime
            .arena_mut()
            .step(PointerSample::new(
                1,
                PointerPhase::Move,
                108.0,
                50.0,
                0.016,
            ))
            .unwrap();
        assert!(
            early.is_empty(),
            "scaledTouchSlop=12 must suppress 8px movement"
        );
        // Move to 114px (>= 12px): begins cleanly!
        let began = s
            .runtime
            .arena_mut()
            .step(PointerSample::new(
                1,
                PointerPhase::Move,
                114.0,
                50.0,
                0.032,
            ))
            .unwrap();
        assert_eq!(began.len(), 1);
        assert_eq!(began[0].kind, GestureEventKind::Began);
        // BlockScroll sets SCROLL_BLOCK_INTERCEPT -> Java calls requestDisallowInterceptTouchEvent(true).
        assert_eq!(
            s.scroll_arbitration(GestureId(1), ScrollAxes::Vertical),
            SCROLL_BLOCK_INTERCEPT
        );

        // 2. Android predictive back (BothEdges) yields on trailing system gesture inset.
        let mut edge_s = AndroidGestureSession::new(8.0);
        edge_s
            .runtime
            .arena_mut()
            .register(
                9,
                GestureSpec::Pan {
                    axes: PanAxes::Horizontal,
                    min_distance: 8.0,
                    min_pointers: 1,
                    max_pointers: 1,
                    lock_angle_rad: std::f64::consts::FRAC_PI_4,
                    edge_yield: EdgeYield::BothEdges {
                        leading_inset: 24.0,
                        trailing_inset: 24.0,
                    },
                },
                ScrollPolicy::DirectionalLock,
            )
            .unwrap();
        edge_s
            .runtime
            .arena_mut()
            .step_down(
                PointerSample {
                    edge: EdgeDistances {
                        leading: 380.0,
                        trailing: 10.0,
                    },
                    ..PointerSample::new(1, PointerPhase::Down, 380.0, 100.0, 0.0)
                },
                &[9],
            )
            .unwrap();
        assert!(edge_s
            .runtime
            .arena_mut()
            .step(PointerSample::new(
                1,
                PointerPhase::Move,
                300.0,
                100.0,
                0.02
            ))
            .unwrap()
            .is_empty());

        // 3. Detent sheet + haptic cue wire code mapping.
        let mut sheet = AndroidGestureSession::new(8.0);
        assert!(sheet.observe(10, Property::Translate, Value::new(0.0, 0.0), 0.0));
        sheet
            .register_dsl(10, "detents(translate, 0, 300, 600, resistance=0.2)")
            .unwrap();
        sheet
            .step_pointer(
                PointerSample::new(1, PointerPhase::Down, 50.0, 0.0, 0.0),
                &[10],
            )
            .unwrap();
        sheet
            .step_pointer(
                PointerSample::new(1, PointerPhase::Move, 50.0, 12.0, 0.01),
                &[],
            )
            .unwrap();
        sheet
            .step_pointer(
                PointerSample::new(1, PointerPhase::Move, 50.0, 320.0, 0.04),
                &[],
            )
            .unwrap();
        let haptics = sheet.take_haptics();
        assert_eq!(haptics.len(), 1);
        assert_eq!(haptic_wire_code(haptics[0].kind), 0);
        let ended = sheet
            .step_pointer(
                PointerSample::new(1, PointerPhase::Up, 50.0, 320.0, 0.06),
                &[],
            )
            .unwrap();
        // High velocity (+308px in 30ms) projects cleanly onto the upper detent 600.0!
        assert!(ended.iter().any(|e| matches!(
            e,
            GestureProgramEvent::Lifecycle {
                kind: GestureEventKind::Ended,
                committed_target: Some(v),
                ..
            } if (v.y - 600.0).abs() < 1e-6
        )));
    }
}
