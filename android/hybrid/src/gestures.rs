//! Session-scoped gesture runtime + motion engine for the Android hybrid host (`LLP 1215.002`).
//!
//! All mutable state hangs off [`HybridGestureSession`] (zero process-wide globals, `P12`).

use exact_motion::gesture::{
    EdgeDistances, GestureCommit, GestureEventKind, GestureId, GestureProgramEvent, GestureRuntime,
    HapticCue, HapticKind, PlatformFeel, PointerPhase, PointerSample, ScrollAxes,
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
    pending_commits: Vec<GestureCommit>,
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
            pending_commits: Vec::new(),
        }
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

    /// Returns the earliest active recognizer deadline in seconds, or `-1.0` when idle.
    pub fn next_deadline(&self) -> f64 {
        self.runtime.next_deadline().unwrap_or(-1.0)
    }

    /// Detaches all gesture programs on `node`.
    pub fn detach_node(&mut self, node: u64) {
        let evs = self.runtime.detach_node(node, &mut self.engine);
        let _ = self.record_events(evs);
    }

    /// Samples `[tx, ty, scale, rotate_deg, opacity, height]` at `now_s`; returns `true` while active.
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

    /// Feeds an authored style update into `Engine` when `prop_code` (`0=Translate,1=Scale,2=Rotate,3=Opacity,4=Height`)
    /// is not currently held by a gesture; returns `true` when the target changed and spring animation should wake.
    pub fn observe_style(&mut self, node: u64, prop_code: u32, x: f64, y: f64, now_s: f64) -> bool {
        if !x.is_finite() || !y.is_finite() {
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
        if prop == Property::Height && !self.runtime.height_program_nodes().contains(&node) {
            return false;
        }
        if self.engine.is_held(node, prop) {
            return false;
        }
        let value = Value::new(x, y);
        if self.engine.target(node, prop) == Some(value) {
            return false;
        }
        let t = now_s.max(self.engine.now());
        if self.engine.advance(t).is_err() {
            return false;
        }
        let ok = self
            .engine
            .observe(Change {
                node,
                property: prop,
                value,
                velocity: None,
            })
            .is_ok();
        if ok {
            let _ = self.engine.frame();
        }
        ok
    }

    /// Drains queued committed gesture actions once (`LLP 1215.003` D3).
    pub fn take_commits(&mut self) -> Vec<GestureCommit> {
        core::mem::take(&mut self.pending_commits)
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
                GestureProgramEvent::Commit(commit) => self.pending_commits.push(commit),
                GestureProgramEvent::Present { .. } => {}
            }
        }
        state
    }
}

/// Encodes the trailing gesture spec + authored transform style sections of a hybrid delta
/// (`LLP 1215.002`, `LLP 1215.003` D4).
#[allow(clippy::too_many_arguments)]
pub(crate) fn encode_gesture_tail(
    buf: &mut Vec<u8>,
    whole: bool,
    removed: &[u32],
    gesture_updates: &[(u32, String)],
    removed_gestures: &[u32],
    gesture_nodes: &mut std::collections::BTreeSet<u32>,
    prev_gesture_styles: &mut std::collections::HashMap<u32, (u8, [u32; 6])>,
    snapshot: &crate::Snapshot,
) {
    let push_u32 = |b: &mut Vec<u8>, v: u32| b.extend_from_slice(&v.to_le_bytes());
    let push_f32 = |b: &mut Vec<u8>, v: f32| b.extend_from_slice(&v.to_le_bytes());
    push_u32(buf, gesture_updates.len() as u32);
    for (id, spec) in gesture_updates {
        push_u32(buf, *id);
        let bytes = spec.as_bytes();
        push_u32(buf, bytes.len() as u32);
        buf.extend_from_slice(bytes);
        if spec.is_empty() {
            gesture_nodes.remove(id);
            prev_gesture_styles.remove(id);
        } else {
            gesture_nodes.insert(*id);
        }
    }
    push_u32(buf, removed_gestures.len() as u32);
    for &id in removed_gestures {
        push_u32(buf, id);
        gesture_nodes.remove(&id);
        prev_gesture_styles.remove(&id);
    }
    if whole {
        gesture_nodes.clear();
        prev_gesture_styles.clear();
        for (id, spec) in gesture_updates {
            if !spec.is_empty() {
                gesture_nodes.insert(*id);
            }
        }
    } else {
        for &id in removed {
            gesture_nodes.remove(&id);
            prev_gesture_styles.remove(&id);
        }
    }
    #[allow(unused_mut)]
    let mut style_updates: Vec<(u32, u8, [f32; 6])> = Vec::new();
    #[cfg(exact_native)]
    for &gid in gesture_nodes.iter() {
        let Some((g, _)) = snapshot.row::<crate::Gesture>(gid) else {
            continue;
        };
        let smask = (g.style_mask & 0x1F) as u8;
        if smask == 0 {
            continue;
        }
        let vals = [g.tx, g.ty, g.scale, g.rotate, g.opacity, g.height];
        let key = (smask, vals.map(f32::to_bits));
        if whole || prev_gesture_styles.get(&gid) != Some(&key) {
            prev_gesture_styles.insert(gid, key);
            style_updates.push((gid, smask, vals));
        }
    }
    #[cfg(not(exact_native))]
    let _ = snapshot;
    push_u32(buf, style_updates.len() as u32);
    for (gid, smask, vals) in style_updates {
        push_u32(buf, gid);
        buf.push(smask);
        for v in vals {
            push_f32(buf, v);
        }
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
        let commits = s.take_commits();
        assert_eq!(commits.len(), 1);
        assert_eq!(commits[0].node, 1);
        assert_eq!(
            commits[0].wire_id(),
            exact_motion::gesture::COMMIT_WIRE_SWIPE_LEFT
        );
        assert!(s.take_commits().is_empty());
        // Programmatic two-way state reset springs card cleanly back to 0.
        assert!(!s.observe_style(1, 0, -110.0, 0.0, 2.0));
        assert!(s.observe_style(1, 0, 0.0, 0.0, 2.0));
        let (reset, still) = s.sample_transform(1, 4.0);
        assert!(!still && reset[0].abs() < 1e-2, "reset tx={}", reset[0]);

        // Standalone recognizer sequence: long-press(0.35) -> pan -> LongPress + PanRelease commits.
        let mut seq = HybridGestureSession::new(8.0);
        let lp_gid = seq.register_dsl(4, "long-press(duration=0.35); pan; sequence(0, 1)");
        assert!(lp_gid > 0);
        assert_eq!(
            seq.step_pointer(1, 0, 0.0, 0.0, 0.0, 200.0, 200.0, &[4]),
            STATE_POSSIBLE
        );
        assert!((seq.next_deadline() - 0.35).abs() < 1e-6);
        assert_eq!(seq.advance(0.36), STATE_BEGAN);
        assert!(!seq.take_haptics().is_empty());
        let hold_commits = seq.take_commits();
        assert_eq!(hold_commits.len(), 1);
        assert_eq!(
            hold_commits[0].wire_id(),
            exact_motion::gesture::COMMIT_WIRE_LONG_PRESS
        );
        assert_eq!(
            seq.step_pointer(1, 1, 90.0, 0.0, 0.42, 200.0, 200.0, &[]),
            STATE_BEGAN
        );
        assert_eq!(
            seq.step_pointer(1, 2, 120.0, 0.0, 0.50, 200.0, 200.0, &[]),
            STATE_ENDED
        );
        let drop_commits = seq.take_commits();
        assert_eq!(drop_commits.len(), 1);
        assert_eq!(
            drop_commits[0].wire_id(),
            exact_motion::gesture::COMMIT_WIRE_PAN_RELEASE
        );
    }

    #[cfg(exact_native)]
    #[test]
    fn session_native_event_delivers_gesture_commits_and_projects_authored_translate() {
        use crate::{AndroidMeasure, Session};
        use exact_engine_api::{Metrics, SafeAreaInsets, Viewport};
        use exact_motion::gesture::{COMMIT_WIRE_DETENT_RELEASE, COMMIT_WIRE_SWIPE_RIGHT};

        struct StubMeasure;
        impl AndroidMeasure for StubMeasure {
            fn measure(&self, text: &str, fs: f32, _: u16, lh: f32, _: bool, _: f32) -> Metrics {
                Metrics {
                    width: text.len() as f32 * fs * 0.5,
                    height: if lh > 0.0 { lh } else { fs * 1.25 },
                    baseline: fs,
                }
            }
        }

        let src = r##"
component App
  state swipes = 0
  state detent = 0
  action onRight
    swipes = swipes + 1
  action onSnap(target, velocity)
    detent = target
  action resetSheet
    detent = 0
  view
    column width="100%" height="100%"
      column width=200 height=80 gesture="swipe(both, knee=64, commit=110)" swiperight=onRight
        text `Swipes: ${swipes}`
      column width=200 height=80 gesture="detents(translate, -220, -110, 0)" detentrelease=onSnap translate=`0px ${detent}px`
        text `Detent: ${detent}`
      button press=resetSheet
        text "Close"
"##;
        let plan = contract::compile(src).unwrap().encode();
        let vp = Viewport {
            width: 390.0,
            height: 844.0,
            font: 16.0,
        };
        let mut session =
            Session::boot(&plan, 1, vp, SafeAreaInsets::default(), StubMeasure).unwrap();
        let _ = session.take_delta().expect("initial delta");

        let rev = session.snapshot().header.revision;
        let mut swipe_node = None;
        let mut sheet_node = None;
        let mut btn_node = None;
        let mut stack: Vec<u32> = session.roots().to_vec();
        while let Some(id) = stack.pop() {
            let Some(item) = session.snapshot().item(id) else {
                continue;
            };
            let g = item.node.generation;
            for &cid in &item.children {
                stack.push(cid);
                if let Some((_, txt)) = session.snapshot().row::<crate::Text>(cid) {
                    if txt.starts_with("Swipes:") {
                        swipe_node = Some((id, g));
                    } else if txt.starts_with("Detent:") {
                        sheet_node = Some((id, g));
                    } else if txt == "Close" {
                        btn_node = Some((id, g));
                    }
                }
            }
        }
        let (sid, sgen) = swipe_node.expect("swipe card");
        let (did, dgen) = sheet_node.expect("detent sheet");
        let (bid, bgen) = btn_node.expect("reset button");

        // 1. Swipe-right commit increments state.
        assert!(session.native_event(rev, sid, sgen, COMMIT_WIRE_SWIPE_RIGHT, String::new(), 10));
        let d1 = session.take_delta().expect("swipe delta").to_vec();
        assert!(
            d1.windows(b"Swipes: 1".len()).any(|w| w == b"Swipes: 1"),
            "expected swipe commit to increment counter"
        );

        // 2. Detent-release commit updates detent state and projects authored translate.
        let rev2 = session.snapshot().header.revision;
        assert!(session.native_event(
            rev2,
            did,
            dgen,
            COMMIT_WIRE_DETENT_RELEASE,
            "-220,0".into(),
            20
        ));
        let d2 = session.take_delta().expect("detent delta").to_vec();
        assert!(
            d2.windows(b"Detent: -220".len())
                .any(|w| w == b"Detent: -220"),
            "expected detent commit to update state"
        );
        // Trailing gesture_styles section should encode (-220f32).to_le_bytes().
        let y_bytes = (-220.0f32).to_le_bytes();
        assert!(
            d2.windows(4).any(|w| w == y_bytes),
            "expected authored translate -220px in trailing gesture_styles delta"
        );

        // 3. Button press resets detent back to 0 and emits updated authored translate 0px!
        let rev3 = session.snapshot().header.revision;
        assert!(session.press(rev3, bid, bgen, 30));
        let d3 = session.take_delta().expect("reset delta").to_vec();
        assert!(
            d3.windows(b"Detent: 0".len()).any(|w| w == b"Detent: 0"),
            "expected button press to reset detent to 0"
        );
    }
}
