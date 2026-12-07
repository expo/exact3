//! Opt-in session-scoped Apple gesture bridge (`LLP 1215.002` D2, P9, P12).
//!
//! Compiled only when `exact-apple-session` enables feature `gestures`; default
//! builds (including `Hello`) never link `exact-motion` and add 0 bytes.

use core::ffi::c_void;
use exact_motion::gesture::{
    EdgeDistances, GestureCommit, GestureCommitKind, GestureEventKind, GestureId,
    GestureProgramEvent, GestureRuntime, HapticCue, HapticKind, PlatformFeel, PointerPhase,
    PointerSample, ProgramId, ScrollAxes,
};
use exact_motion::{
    Change, Engine, Property, TimingFunction, Transition, TransitionProperty, Transitions, Value,
};

/// Scroll arbitration bitmask returned to UIKit's `UIGestureRecognizerDelegate`.
pub const SCROLL_ALLOW_SIMULTANEOUS: u32 = 1 << 0;
/// Bit indicating the recognizer should require the ancestor `UIScrollView`'s pan to fail.
pub const SCROLL_REQUIRE_FAILURE: u32 = 1 << 1;
/// Bit indicating the recognizer should block ancestor scroll interception.
pub const SCROLL_BLOCK_INTERCEPT: u32 = 1 << 2;

/// State code returned to `ExactGestureBridge` (`UIGestureRecognizer.state`).
pub const BRIDGE_STATE_POSSIBLE: u32 = 0;
/// Recognizer entered `Began`.
pub const BRIDGE_STATE_BEGAN: u32 = 1;
/// Recognizer emitted `Changed`.
pub const BRIDGE_STATE_CHANGED: u32 = 2;
/// Recognizer terminated cleanly (`Ended`).
pub const BRIDGE_STATE_ENDED: u32 = 3;
/// Recognizer terminated via `Cancelled`.
pub const BRIDGE_STATE_CANCELLED: u32 = 4;

/// Session-owned Apple gesture runtime and motion engine (zero global mutable state, `P12`).
pub struct AppleGestureSession {
    engine: Engine,
    runtime: GestureRuntime,
    last_events: Vec<GestureProgramEvent>,
    pending_haptics: Vec<HapticCue>,
    pending_commits: Vec<GestureCommit>,
}

impl Default for AppleGestureSession {
    fn default() -> Self {
        Self::new()
    }
}

impl AppleGestureSession {
    /// Creates an empty session-scoped gesture bridge configured with iOS feel defaults.
    pub fn new() -> Self {
        let mut runtime = GestureRuntime::new();
        runtime.set_platform_feel(PlatformFeel::ios());
        Self {
            engine: Engine::new(),
            runtime,
            last_events: Vec::new(),
            pending_haptics: Vec::new(),
            pending_commits: Vec::new(),
        }
    }

    /// Seeds or updates a node's observed property value in this session's `Engine`.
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

    /// Registers a validated Contract `gesture="..."` DSL declaration on `node`,
    /// seeding unobserved transform/opacity slots and a default critically-damped
    /// iOS spring so UIKit views animate immediately out of the box.
    pub fn register_dsl(&mut self, node: u64, dsl: &str) -> Result<Vec<ProgramId>, String> {
        let now = self.engine.now();
        for (prop, val) in [
            (Property::Translate, Value::new(0.0, 0.0)),
            (Property::Scale, Value::new(1.0, 0.0)),
            (Property::Rotate, Value::new(0.0, 0.0)),
            (Property::Opacity, Value::new(1.0, 0.0)),
        ] {
            if self.engine.value(node, prop).is_none() {
                let _ = self.observe(node, prop, val, now);
            }
        }
        let spring = Transition::new(
            TransitionProperty::All,
            0.0,
            TimingFunction::Spring(PlatformFeel::ios().spring),
        );
        let _ = self.engine.set_transitions(node, Transitions(vec![spring]));
        self.runtime
            .register_dsl(node, dsl)
            .map_err(|e| e.to_string())
    }

    /// Advances the session's `Engine` to `now_s` and samples `[tx, ty, scale, rotate_deg, opacity, height]`
    /// (`height` is `NaN` unless `node` runs a `Property::Height` program), returning `true` while active.
    pub fn sample_transform(&mut self, node: u64, now_s: f64) -> ([f64; 6], bool) {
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
        let h = if self.runtime.height_program_nodes().contains(&node) {
            self.engine
                .value(node, Property::Height)
                .map_or(f64::NAN, |v| v.x)
        } else {
            f64::NAN
        };
        let active = self.engine.settle_time().is_some()
            || Property::ALL.iter().any(|p| self.engine.is_held(node, *p));
        ([tr.x, tr.y, sc.x, rot.x, op.x, h], active)
    }

    /// Returns `(min_detent, max_detent)` when `node` declares a vertical `scroll=handoff` detent sheet.
    pub fn handoff_bounds(&self, node: u64) -> Option<(f64, f64)> {
        self.runtime.handoff_detent_bounds(node)
    }

    /// Returns the primary [`GestureId`] backing `pid`, if registered.
    pub fn primary_gesture_id(&self, pid: ProgramId) -> Option<GestureId> {
        self.runtime.primary_gesture_id(pid)
    }

    /// Unregisters a gesture program, cancelling any active hold cleanly.
    pub fn remove(&mut self, id: ProgramId) {
        let evs = self.runtime.unregister(id, &mut self.engine);
        self.record_events(evs);
    }

    /// Queries native `UIGestureRecognizerDelegate` scroll arbitration bitmask for `(gesture_id, scroller_axes)`.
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

    /// Steps one UIKit touch sample through `GestureRuntime` and returns the highest lifecycle state code.
    pub fn step_pointer(
        &mut self,
        sample: PointerSample,
        hit_chain: &[u64],
    ) -> Result<u32, String> {
        let evs = if sample.phase == PointerPhase::Down {
            self.runtime
                .step_down(sample, hit_chain, &mut self.engine)
                .map_err(|e| e.to_string())?
        } else {
            self.runtime
                .step(sample, &mut self.engine)
                .map_err(|e| e.to_string())?
        };
        Ok(self.record_events(evs))
    }

    /// Advances active recognizer deadlines to `now_s`.
    pub fn advance(&mut self, now_s: f64) -> Result<u32, String> {
        let evs = self
            .runtime
            .advance(now_s, &mut self.engine)
            .map_err(|e| e.to_string())?;
        Ok(self.record_events(evs))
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

    /// Observes an authored style update when `property` is not currently held by a gesture,
    /// returning `true` when the target changed and a display-link animation should wake (`LLP 1215.003` D4).
    pub fn observe_when_idle(
        &mut self,
        node: u64,
        property: Property,
        value: Value,
        now_s: f64,
    ) -> bool {
        if property == Property::Height && !self.runtime.height_program_nodes().contains(&node) {
            return false;
        }
        if self.engine.is_held(node, property) {
            return false;
        }
        if self.engine.target(node, property) == Some(value) {
            return false;
        }
        self.observe(node, property, value, now_s)
    }

    /// Drains queued haptic cues into `out` and clears the internal haptic queue.
    pub fn take_haptics(&mut self) -> Vec<HapticCue> {
        core::mem::take(&mut self.pending_haptics)
    }

    /// Drains queued committed gesture actions once (`LLP 1215.003` D3).
    pub fn take_commits(&mut self) -> Vec<GestureCommit> {
        core::mem::take(&mut self.pending_commits)
    }

    /// Borrows the last stepped [`GestureProgramEvent`] batch.
    pub fn last_events(&self) -> &[GestureProgramEvent] {
        &self.last_events
    }

    fn record_events(&mut self, evs: Vec<GestureProgramEvent>) -> u32 {
        let mut state = BRIDGE_STATE_POSSIBLE;
        for ev in &evs {
            match ev {
                GestureProgramEvent::Lifecycle { kind, .. } => {
                    state = match kind {
                        GestureEventKind::Began => BRIDGE_STATE_BEGAN,
                        GestureEventKind::Changed => BRIDGE_STATE_CHANGED,
                        GestureEventKind::Ended => BRIDGE_STATE_ENDED,
                        GestureEventKind::Cancelled => BRIDGE_STATE_CANCELLED,
                    };
                }
                GestureProgramEvent::Haptic(cue) => {
                    self.pending_haptics.push(*cue);
                }
                GestureProgramEvent::Commit(commit) => {
                    self.pending_commits.push(*commit);
                }
                GestureProgramEvent::Present { .. } => {}
            }
        }
        self.last_events = evs;
        state
    }
}

/// Allocates a new session-owned [`AppleGestureSession`].
#[no_mangle]
pub extern "C" fn exact_gesture_session_create() -> *mut c_void {
    Box::into_raw(Box::new(AppleGestureSession::new())).cast()
}

/// Frees a handle returned by [`exact_gesture_session_create`].
///
/// # Safety
/// `raw` must be null or an unfreed handle returned by [`exact_gesture_session_create`].
#[no_mangle]
pub unsafe extern "C" fn exact_gesture_session_free(raw: *mut c_void) {
    if !raw.is_null() {
        drop(Box::from_raw(raw.cast::<AppleGestureSession>()));
    }
}

/// Registers a UTF-8 `gesture="..."` DSL string on `node`; returns the first `ProgramId` (`0` on error).
///
/// # Safety
/// `raw` must be a live handle and `dsl_ptr` valid for `dsl_len` bytes.
#[no_mangle]
pub unsafe extern "C" fn exact_gesture_register_dsl(
    raw: *mut c_void,
    node: u64,
    dsl_ptr: *const u8,
    dsl_len: usize,
) -> u32 {
    if raw.is_null() || (dsl_len > 0 && dsl_ptr.is_null()) {
        return 0;
    }
    let session = &mut *raw.cast::<AppleGestureSession>();
    let bytes = if dsl_len == 0 {
        &[][..]
    } else {
        core::slice::from_raw_parts(dsl_ptr, dsl_len)
    };
    let Ok(dsl) = core::str::from_utf8(bytes) else {
        return 0;
    };
    session
        .register_dsl(node, dsl)
        .ok()
        .and_then(|ids| {
            ids.first()
                .and_then(|p| session.primary_gesture_id(*p).map(|g| g.0))
        })
        .unwrap_or(0)
}

/// Queries the `ScrollDecision` bitmask for `(gesture_id, scroller_axes)` (`0=None,1=H,2=V,3=Both`).
///
/// # Safety
/// `raw` must be a live handle.
#[no_mangle]
pub unsafe extern "C" fn exact_gesture_scroll_arbitration(
    raw: *mut c_void,
    gesture_id: u32,
    scroller_axes: u32,
) -> u32 {
    if raw.is_null() {
        return 0;
    }
    let session = &*raw.cast::<AppleGestureSession>();
    let axes = match scroller_axes {
        1 => ScrollAxes::Horizontal,
        2 => ScrollAxes::Vertical,
        3 => ScrollAxes::Both,
        _ => ScrollAxes::None,
    };
    session.scroll_arbitration(GestureId(gesture_id), axes)
}

/// Steps one pointer sample; returns `BRIDGE_STATE_*` (`0..=4`).
///
/// # Safety
/// `raw` must be a live handle; if `hit_len > 0`, `hit_ptr` must be valid for `hit_len` `u64`s.
#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn exact_gesture_step_pointer(
    raw: *mut c_void,
    pointer_id: u32,
    phase: u32,
    x: f64,
    y: f64,
    time_s: f64,
    edge_leading: f64,
    edge_trailing: f64,
    hit_ptr: *const u64,
    hit_len: usize,
) -> u32 {
    if raw.is_null() || (hit_len > 0 && hit_ptr.is_null()) {
        return BRIDGE_STATE_POSSIBLE;
    }
    let Some(phase) = (match phase {
        0 => Some(PointerPhase::Down),
        1 => Some(PointerPhase::Move),
        2 => Some(PointerPhase::Up),
        3 => Some(PointerPhase::Cancel),
        4 => Some(PointerPhase::LostCapture),
        _ => None,
    }) else {
        return BRIDGE_STATE_POSSIBLE;
    };
    let session = &mut *raw.cast::<AppleGestureSession>();
    let hit = if hit_len == 0 {
        &[][..]
    } else {
        core::slice::from_raw_parts(hit_ptr, hit_len)
    };
    let sample = PointerSample {
        pointer_id,
        phase,
        x,
        y,
        time_s,
        edge: EdgeDistances {
            leading: edge_leading,
            trailing: edge_trailing,
        },
    };
    session
        .step_pointer(sample, hit)
        .unwrap_or(BRIDGE_STATE_POSSIBLE)
}

/// Advances deadlines to `now_s`; returns `BRIDGE_STATE_*`.
///
/// # Safety
/// `raw` must be a live handle.
#[no_mangle]
pub unsafe extern "C" fn exact_gesture_advance(raw: *mut c_void, now_s: f64) -> u32 {
    if raw.is_null() {
        return BRIDGE_STATE_POSSIBLE;
    }
    let session = &mut *raw.cast::<AppleGestureSession>();
    session.advance(now_s).unwrap_or(BRIDGE_STATE_POSSIBLE)
}

/// Returns the next deadline in seconds, or `-1.0` when idle.
///
/// # Safety
/// `raw` must be a live handle.
#[no_mangle]
pub unsafe extern "C" fn exact_gesture_next_deadline(raw: *mut c_void) -> f64 {
    if raw.is_null() {
        return -1.0;
    }
    let session = &*raw.cast::<AppleGestureSession>();
    session.next_deadline().unwrap_or(-1.0)
}

/// Detaches all gestures on `node`.
///
/// # Safety
/// `raw` must be a live handle.
#[no_mangle]
pub unsafe extern "C" fn exact_gesture_detach_node(raw: *mut c_void, node: u64) {
    if !raw.is_null() {
        let session = &mut *raw.cast::<AppleGestureSession>();
        session.detach_node(node);
    }
}

/// Advances the session's motion engine to `now_s` and writes `[tx, ty, scale, rotate_deg, opacity, height]`
/// into `out6`; returns `true` while a hold or spring is still active (`CADisplayLink` needed).
///
/// # Safety
/// `raw` must be a live handle and `out6` valid for 6 `f64`s.
#[no_mangle]
pub unsafe extern "C" fn exact_gesture_sample_transform(
    raw: *mut c_void,
    node: u64,
    now_s: f64,
    out6: *mut f64,
) -> bool {
    if raw.is_null() || out6.is_null() {
        return false;
    }
    let session = &mut *raw.cast::<AppleGestureSession>();
    let (vals, active) = session.sample_transform(node, now_s);
    core::slice::from_raw_parts_mut(out6, 6).copy_from_slice(&vals);
    active
}

/// Writes `(min_detent, max_detent)` for a vertical `scroll=handoff` detent sheet on `node`.
/// Returns `false` when `node` does not declare a `scroll=handoff` detent sheet.
///
/// # Safety
/// `raw` must be a live handle and `out_min`/`out_max` valid pointers when non-null.
#[no_mangle]
pub unsafe extern "C" fn exact_gesture_handoff_bounds(
    raw: *mut c_void,
    node: u64,
    out_min: *mut f64,
    out_max: *mut f64,
) -> bool {
    if raw.is_null() || out_min.is_null() || out_max.is_null() {
        return false;
    }
    let session = &*raw.cast::<AppleGestureSession>();
    let Some((lo, hi)) = session.handoff_bounds(node) else {
        return false;
    };
    *out_min = lo;
    *out_max = hi;
    true
}

/// Drains up to `cap` queued haptic kinds (`0=Selection,1=Light,2=Medium,3=Commit`) into `out_kinds`.
///
/// # Safety
/// `raw` must be a live handle and `out_kinds` valid for `cap` `u32`s when `cap > 0`.
#[no_mangle]
pub unsafe extern "C" fn exact_gesture_take_haptics(
    raw: *mut c_void,
    out_kinds: *mut u32,
    cap: usize,
) -> usize {
    if raw.is_null() {
        return 0;
    }
    let session = &mut *raw.cast::<AppleGestureSession>();
    let haptics = session.take_haptics();
    if cap == 0 || out_kinds.is_null() {
        return 0;
    }
    let slice = core::slice::from_raw_parts_mut(out_kinds, cap);
    let n = haptics.len().min(cap);
    for (i, cue) in haptics.into_iter().take(n).enumerate() {
        slice[i] = match cue.kind {
            HapticKind::Selection => 0,
            HapticKind::ImpactLight => 1,
            HapticKind::ImpactMedium => 2,
            HapticKind::Commit => 3,
        };
    }
    n
}

/// Drains up to `cap` queued gesture commits (`LLP 1215.003` D3).
/// Writes `node` into `out_nodes[i]`, wire `NativeEvent` ID (`9..=13`) into `out_kinds[i]`,
/// and up to 6 numeric payload values into `out_vals[i * 6 .. i * 6 + 6]`.
///
/// # Safety
/// `raw` must be a live handle; output buffers must be valid for `cap` (`cap * 6` for `out_vals`).
#[no_mangle]
pub unsafe extern "C" fn exact_gesture_take_commits(
    raw: *mut c_void,
    out_nodes: *mut u64,
    out_kinds: *mut u32,
    out_vals: *mut f64,
    cap: usize,
) -> usize {
    if raw.is_null() {
        return 0;
    }
    let session = &mut *raw.cast::<AppleGestureSession>();
    let commits = session.take_commits();
    if cap == 0 || out_nodes.is_null() || out_kinds.is_null() || out_vals.is_null() {
        return 0;
    }
    let nodes = core::slice::from_raw_parts_mut(out_nodes, cap);
    let kinds = core::slice::from_raw_parts_mut(out_kinds, cap);
    let vals = core::slice::from_raw_parts_mut(out_vals, cap * 6);
    let n = commits.len().min(cap);
    for (i, c) in commits.into_iter().take(n).enumerate() {
        nodes[i] = c.node;
        kinds[i] = c.wire_id();
        let slot = &mut vals[i * 6..i * 6 + 6];
        let packed = match c.kind {
            GestureCommitKind::SwipeRight
            | GestureCommitKind::SwipeLeft
            | GestureCommitKind::DoubleTap
            | GestureCommitKind::LongPress => [0.0; 6],
            GestureCommitKind::DetentRelease { target, velocity } => {
                [target, velocity, 0.0, 0.0, 0.0, 0.0]
            }
            GestureCommitKind::HeightRelease { height, velocity } => {
                [height, velocity, 0.0, 0.0, 0.0, 0.0]
            }
            GestureCommitKind::PanRelease { vx, vy } => [vx, vy, 0.0, 0.0, 0.0, 0.0],
            GestureCommitKind::TransformRelease {
                x,
                y,
                scale,
                vx,
                vy,
                vscale,
            } => [x, y, scale, vx, vy, vscale],
        };
        slot.copy_from_slice(&packed);
    }
    n
}

/// Feeds an authored style change into the gesture engine when not held (`0=Translate,1=Scale,2=Rotate,3=Opacity,4=Height`).
///
/// # Safety
/// `raw` must be a live handle.
#[no_mangle]
pub unsafe extern "C" fn exact_gesture_observe_style(
    raw: *mut c_void,
    node: u64,
    prop_code: u32,
    x: f64,
    y: f64,
    now_s: f64,
) -> bool {
    if raw.is_null() || !x.is_finite() || !y.is_finite() {
        return false;
    }
    let Some(prop) = (match prop_code {
        0 => Some(Property::Translate),
        1 => Some(Property::Scale),
        2 => Some(Property::Rotate),
        3 => Some(Property::Opacity),
        4 => Some(Property::Height),
        _ => None,
    }) else {
        return false;
    };
    let session = &mut *raw.cast::<AppleGestureSession>();
    session.observe_when_idle(node, prop, Value::new(x, y), now_s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeded_apple_hybrid_scroll_arbitration_and_haptics() {
        // 1. Session-scoped isolation + DSL registration + UIKit scroll delegate bitmask.
        let mut s = AppleGestureSession::new();
        assert!(s.observe(10, Property::Translate, Value::new(0.0, 0.0), 0.0));
        let pids = s
            .register_dsl(
                10,
                "detents(translate, 0, 300, 600, resistance=0.2, scroll=yield)",
            )
            .expect("register detent DSL");
        assert_eq!(pids.len(), 1);
        // GestureId(1) is a vertical pan with ScrollPolicy::YieldToScroll:
        // overlapping vertical UIScrollView -> require_scroll_failure; orthogonal horizontal -> 0.
        assert_eq!(
            s.scroll_arbitration(GestureId(1), ScrollAxes::Vertical),
            SCROLL_REQUIRE_FAILURE
        );
        assert_eq!(
            s.scroll_arbitration(GestureId(1), ScrollAxes::Horizontal),
            0
        );

        // 2. Drive through Began -> Changed crossing detent 300 -> Ended with detent commit + haptic!
        let st_down = s
            .step_pointer(
                PointerSample::new(1, PointerPhase::Down, 50.0, 0.0, 0.0),
                &[10],
            )
            .unwrap();
        assert_eq!(st_down, BRIDGE_STATE_POSSIBLE);
        let st_began = s
            .step_pointer(
                PointerSample::new(1, PointerPhase::Move, 50.0, 10.0, 0.01),
                &[],
            )
            .unwrap();
        assert_eq!(st_began, BRIDGE_STATE_BEGAN);
        let st_ch = s
            .step_pointer(
                PointerSample::new(1, PointerPhase::Move, 50.0, 320.0, 0.05),
                &[],
            )
            .unwrap();
        assert_eq!(st_ch, BRIDGE_STATE_CHANGED);
        let haptics = s.take_haptics();
        assert_eq!(haptics.len(), 1);
        assert_eq!(haptics[0].kind, HapticKind::Selection);
        assert!(s.take_haptics().is_empty(), "take_haptics drains once");
        let st_end = s
            .step_pointer(
                PointerSample::new(1, PointerPhase::Up, 50.0, 320.0, 0.08),
                &[],
            )
            .unwrap();
        assert_eq!(st_end, BRIDGE_STATE_ENDED);
        // Spring animates after release (active == true) and settles cleanly at detent 600.0!
        let (mid, mid_active) = s.sample_transform(10, 0.12);
        assert!(
            mid_active,
            "spring should still be active right after release"
        );
        assert!(mid[1] > 300.0 && mid[1] <= 650.0, "mid ty = {}", mid[1]);
        let (settled, still_active) = s.sample_transform(10, 2.0);
        assert!(!still_active, "spring should settle cleanly by 2.0s");
        assert!(
            (settled[1] - 600.0).abs() < 1e-3,
            "settled ty = {}",
            settled[1]
        );
        // Commit action queued once on release (DetentRelease -> 600.0) and drained once.
        let commits = s.take_commits();
        assert_eq!(commits.len(), 1);
        assert_eq!(commits[0].node, 10);
        assert!(matches!(
            commits[0].kind,
            GestureCommitKind::DetentRelease { target, .. } if (target - 600.0).abs() < 1e-6
        ));
        assert!(s.take_commits().is_empty());
        // Two-way sync: writing back the same detent (600) is an idempotent no-op;
        // resetting via "Close" (0.0) wakes the spring smoothly back to 0!
        assert!(!s.observe_when_idle(10, Property::Translate, Value::new(0.0, 600.0), 2.0));
        assert!(s.observe_when_idle(10, Property::Translate, Value::new(0.0, 0.0), 2.0));
        let (closing, active) = s.sample_transform(10, 2.05);
        assert!(active && closing[1] < 590.0 && closing[1] > 10.0);
        let (closed, still) = s.sample_transform(10, 4.0);
        assert!(!still && closed[1].abs() < 1e-2);

        // 3. C-ABI round-trip smoke test (create -> register_dsl -> sample_transform -> free).
        unsafe {
            let raw = exact_gesture_session_create();
            assert!(!raw.is_null());
            let dsl = b"swipe(right, knee=64, scroll=block)";
            let pid = exact_gesture_register_dsl(raw, 20, dsl.as_ptr(), dsl.len());
            assert!(pid > 0);
            let mut out = [0.0f64; 6];
            assert!(!exact_gesture_sample_transform(
                raw,
                20,
                0.0,
                out.as_mut_ptr()
            ));
            assert_eq!(&out[..5], &[0.0, 0.0, 1.0, 0.0, 1.0]);
            assert!(
                out[5].is_nan(),
                "non-height gesture must leave height slot NaN"
            );
            // Height-drag program observes Property::Height and springs out[5].
            let drawer = b"height-drag(min=64, max=160, detents=64 160)";
            let drawer_gid = exact_gesture_register_dsl(raw, 23, drawer.as_ptr(), drawer.len());
            assert!(drawer_gid > 0);
            assert!(exact_gesture_observe_style(raw, 23, 4, 64.0, 0.0, 0.0));
            assert!(exact_gesture_observe_style(raw, 23, 4, 160.0, 0.0, 0.0));
            assert!(exact_gesture_sample_transform(
                raw,
                23,
                0.06,
                out.as_mut_ptr()
            ));
            assert!(
                out[5] > 64.0 && out[5] < 160.0,
                "expected mid-spring height, got {}",
                out[5]
            );
            assert!(!exact_gesture_sample_transform(
                raw,
                23,
                2.0,
                out.as_mut_ptr()
            ));
            assert!(
                (out[5] - 160.0).abs() < 0.5,
                "expected settled height 160, got {}",
                out[5]
            );
            exact_gesture_detach_node(raw, 23);
            assert_eq!(
                exact_gesture_scroll_arbitration(raw, pid, 2),
                SCROLL_BLOCK_INTERCEPT
            );
            // Multi-node shared session: photo-transform (3 GestureIds) + scroll=handoff detent sheet.
            let photo = b"photo-transform(min-scale=0.6, max-scale=3.0)";
            let photo_gid = exact_gesture_register_dsl(raw, 21, photo.as_ptr(), photo.len());
            assert!(photo_gid > pid);
            let sheet = b"detents(translate, -240, -120, 0, resistance=0.2, scroll=handoff)";
            let sheet_gid = exact_gesture_register_dsl(raw, 22, sheet.as_ptr(), sheet.len());
            assert!(
                sheet_gid >= photo_gid + 3,
                "shared session returns real primary GestureId, not ProgramId"
            );
            assert_eq!(
                exact_gesture_scroll_arbitration(raw, sheet_gid, 2),
                SCROLL_ALLOW_SIMULTANEOUS
            );
            let (mut lo, mut hi) = (0.0, 0.0);
            assert!(exact_gesture_handoff_bounds(raw, 22, &mut lo, &mut hi));
            assert_eq!((lo, hi), (-240.0, 0.0));
            assert!(!exact_gesture_handoff_bounds(raw, 20, &mut lo, &mut hi));
            assert_eq!(exact_gesture_next_deadline(raw), -1.0);
            exact_gesture_detach_node(raw, 20);
            exact_gesture_detach_node(raw, 21);
            exact_gesture_detach_node(raw, 22);
            exact_gesture_session_free(raw);
        }
    }
}
