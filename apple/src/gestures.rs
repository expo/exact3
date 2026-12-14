//! Opt-in session-scoped Apple gesture bridge (`LLP 1215.002` D2, P9, P12).
//!
//! Compiled only when `exact-apple-session` enables feature `gestures`; default
//! builds (including `Hello`) never link `exact-motion` and add 0 bytes.

use core::ffi::c_void;
use exact_motion::gesture::reorder::ReorderViewport;
use exact_motion::gesture::{
    format_reorder_drop_payload, EdgeDistances, GestureCommit, GestureCommitKind, GestureEventKind,
    GestureId, GestureProgramEvent, GestureRuntime, HapticCue, HapticKind, PlatformFeel,
    PointerPhase, PointerSample, ProgramId, ReorderHandleDesc, ReorderListDesc, ReorderPhase,
    ReorderSlot, ReorderStepAction, ScrollAxes,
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
        self.engine.remove(node);
        self.pending_commits.retain(|commit| commit.node != node);
        self.pending_haptics.retain(|cue| cue.node != node);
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

    /// Takes all queued haptic cues in order.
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
                    self.pending_commits.push(commit.clone());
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

fn pointer_phase(phase: u32) -> Option<PointerPhase> {
    match phase {
        0 => Some(PointerPhase::Down),
        1 => Some(PointerPhase::Move),
        2 => Some(PointerPhase::Up),
        3 => Some(PointerPhase::Cancel),
        4 => Some(PointerPhase::LostCapture),
        _ => None,
    }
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
    let Some(phase) = pointer_phase(phase) else {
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

/// Writes up to `cap` kinds (`0=Selection,1=Light,2=Medium,3=Commit`) and leaves the rest queued.
///
/// # Safety
/// `raw` must be a live handle and `out_kinds` valid for `cap` `u32`s when `cap > 0`.
#[no_mangle]
pub unsafe extern "C" fn exact_gesture_take_haptics(
    raw: *mut c_void,
    out_kinds: *mut u32,
    cap: usize,
) -> usize {
    if raw.is_null() || cap == 0 || out_kinds.is_null() {
        return 0;
    }
    let haptics = &mut (*raw.cast::<AppleGestureSession>()).pending_haptics;
    let n = haptics.len().min(cap);
    for (i, cue) in haptics.drain(..n).enumerate() {
        out_kinds.add(i).write(match cue.kind {
            HapticKind::Selection => 0,
            HapticKind::ImpactLight => 1,
            HapticKind::ImpactMedium => 2,
            HapticKind::Commit => 3,
        });
    }
    n
}

/// Callback signature invoked once per drained gesture commit with its UTF-8 wire payload (`LLP 1215.004` D6).
pub type ExactGestureCommitEmit = extern "C" fn(
    ctx: *mut c_void,
    node: u64,
    wire_kind: u32,
    payload_ptr: *const u8,
    payload_len: usize,
);

/// Callback signature for sibling reorder offset sampling (`row_node`, `dy`).
pub type ExactReorderOffsetEmit = extern "C" fn(ctx: *mut c_void, row_node: u64, dy: f64);

/// Callback signature for VoiceOver cross-list move targets (`list_node`, `list_id_utf8`).
pub type ExactReorderTargetEmit =
    extern "C" fn(ctx: *mut c_void, list_node: u64, id_ptr: *const u8, id_len: usize);

fn format_commit_payload(kind: &GestureCommitKind) -> Option<String> {
    match kind {
        GestureCommitKind::SwipeRight
        | GestureCommitKind::SwipeLeft
        | GestureCommitKind::DoubleTap
        | GestureCommitKind::LongPress => Some(String::new()),
        GestureCommitKind::DetentRelease { target, velocity } => {
            Some(format!("{target},{velocity}"))
        }
        GestureCommitKind::HeightRelease { height, velocity } => {
            Some(format!("{height},{velocity}"))
        }
        GestureCommitKind::PanRelease { vx, vy } => Some(format!("{vx},{vy}")),
        GestureCommitKind::TransformRelease {
            x,
            y,
            scale,
            vx,
            vy,
            vscale,
        } => Some(format!("{x},{y},{scale},{vx},{vy},{vscale}")),
        GestureCommitKind::ReorderDrop(drop) => {
            let s = format_reorder_drop_payload(
                &drop.item_key,
                drop.before_key.as_deref(),
                &drop.from_list_id,
                &drop.to_list_id,
            );
            (s.len() <= exact_motion::gesture::REORDER_DROP_MAX_PAYLOAD_BYTES).then_some(s)
        }
    }
}

/// Drains all queued gesture commits via UTF-8 callback (`LLP 1215.003` D3, `LLP 1215.004` D6).
///
/// # Safety
/// `raw` must be a live handle; `ctx` is passed through untouched to `emit`.
#[no_mangle]
pub unsafe extern "C" fn exact_gesture_take_commits(
    raw: *mut c_void,
    ctx: *mut c_void,
    emit: Option<ExactGestureCommitEmit>,
) -> usize {
    if raw.is_null() {
        return 0;
    }
    let session = &mut *raw.cast::<AppleGestureSession>();
    let commits = session.take_commits();
    let Some(emit) = emit else {
        return commits.len();
    };
    let mut emitted = 0usize;
    for c in commits {
        let Some(payload) = format_commit_payload(&c.kind) else {
            continue;
        };
        let bytes = payload.as_bytes();
        emit(ctx, c.node, c.wire_id(), bytes.as_ptr(), bytes.len());
        emitted += 1;
    }
    emitted
}

/// Callback queried once per reorderable list to fill `[vp_x, vp_y, vp_w, vp_h, scroll_y, max_scroll_y, content_extent, document_x, top_clip]`.
pub type ExactReorderListQuery =
    extern "C" fn(ctx: *mut c_void, list_node: u32, out9: *mut f64) -> bool;

fn reorder_viewport(
    query: ExactReorderListQuery,
    ctx: *mut c_void,
    node: u32,
) -> Option<ReorderViewport> {
    let mut g = [0.; 9];
    if !query(ctx, node, g.as_mut_ptr())
        || !g.iter().all(|v| v.is_finite())
        || g[2] <= 0.
        || g[3] <= 0.
        || g[5] < 0.
        || g[6] < 0.
        || g[8] < 0.
    {
        return None;
    }
    Some(ReorderViewport {
        document_x: g[7],
        top_clip: g[8],
        origin: [g[0], g[1]],
        size: [g[2], g[3]],
        offset: g[4],
        maximum: g[5],
        extent: g[6],
    })
}

/// Callback invoked once per mounted reorder handle `(handle_node, disabled)`.
pub type ExactReorderHandleEmit = extern "C" fn(ctx: *mut c_void, handle_node: u32, disabled: bool);

/// Read rows through the snapshot's visitor and query UIKit once per list for live
/// geometry. Returns whether the session still owns a touch.
///
/// # Safety
/// `raw` must be a live `AppleGestureSession` handle, `snapshot_raw` must match the snapshot
/// implementation behind `visit`, and callbacks must remain valid for the duration of this call.
#[no_mangle]
pub unsafe extern "C" fn exact_gesture_reorder_sync_snapshot(
    raw: *mut c_void,
    snapshot_raw: *const c_void,
    visit: Option<crate::ExactReorderVisit>,
    now_s: f64,
    ctx: *mut c_void,
    query_list: Option<ExactReorderListQuery>,
    emit_handle: Option<ExactReorderHandleEmit>,
) -> bool {
    if raw.is_null() || snapshot_raw.is_null() {
        return false;
    }
    let (Some(visit), Some(query_list)) = (visit, query_list) else {
        return false;
    };
    let session = &mut *raw.cast::<AppleGestureSession>();
    let mut rows: Vec<(crate::ExactReorderRow, String)> = Vec::new();
    unsafe extern "C" fn collect(
        ctx: *mut c_void,
        row: *const crate::ExactReorderRow,
        text: *const u8,
        text_len: usize,
    ) {
        if ctx.is_null() || row.is_null() {
            return;
        }
        let out = &mut *ctx.cast::<Vec<(crate::ExactReorderRow, String)>>();
        let s = if text_len == 0 || text.is_null() {
            String::new()
        } else {
            let Ok(valid) = core::str::from_utf8(core::slice::from_raw_parts(text, text_len))
            else {
                return;
            };
            valid.to_owned()
        };
        out.push((*row, s));
    }
    visit(snapshot_raw, (&raw mut rows).cast(), Some(collect));
    if rows.is_empty() && !session.runtime.reorder().has_lists() {
        return false;
    }
    let mut lists: Vec<ReorderListDesc> = Vec::new();
    for (row, text) in &rows {
        if row.role != 0 || !row.row_y.is_finite() {
            continue;
        }
        // Keep covered lists mounted so a later input can measure them again.
        let port = reorder_viewport(query_list, ctx, row.node).unwrap_or_default();
        let split = (row.id_len as usize).min(text.len());
        let list_id = text.get(..split).unwrap_or(text.as_str()).to_owned();
        let group = text
            .get(split..)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        lists.push(ReorderListDesc {
            list_node: u64::from(row.node),
            list_id,
            group,
            document_x: port.document_x,
            top_clip: port.top_clip,
            first_y: f64::from(row.row_y),
            viewport_origin: port.origin,
            viewport_size: port.size,
            scroll_y: port.offset,
            max_scroll_y: port.maximum,
            content_extent: port.extent,
            total_count: row.index as usize,
            slots: Vec::new(),
        });
    }
    for (row, text) in &rows {
        if row.role != 1
            || !row.row_y.is_finite()
            || !row.row_height.is_finite()
            || row.row_height <= 0.0
        {
            continue;
        }
        if let Some(list) = lists
            .iter_mut()
            .find(|l| l.list_node == u64::from(row.parent_list))
        {
            list.slots.push(ReorderSlot {
                row_node: u64::from(row.row_node),
                logical_index: row.index as usize,
                key: text.clone(),
                y: f64::from(row.row_y),
                height: f64::from(row.row_height),
            });
        }
    }
    for list in &mut lists {
        list.slots.sort_by_key(|s| s.logical_index);
    }
    let mut handles: Vec<ReorderHandleDesc> = Vec::new();
    for (row, _) in &rows {
        if row.role != 2 {
            continue;
        }
        let disabled = row.flags != 0;
        handles.push(ReorderHandleDesc {
            handle_node: u64::from(row.node),
            row_node: u64::from(row.row_node),
            list_node: u64::from(row.parent_list),
            disabled,
        });
        if let Some(emit) = emit_handle {
            emit(ctx, row.node, disabled);
        }
    }
    let evs = session
        .runtime
        .reorder_mut()
        .sync_lists(lists, handles, &mut session.engine, now_s);
    session.record_events(evs);
    reorder_owns_touch(session.runtime.reorder().phase())
}

fn reorder_owns_touch(phase: ReorderPhase) -> bool {
    matches!(phase, ReorderPhase::Armed | ReorderPhase::Dragging)
}

/// Steps one root/window-space pointer sample through `ReorderSession`.
/// Returns zero on a rejected down. Otherwise bit 0 = `claimed`, bit 1 = `is_active`, bit 2 = `is_dragging`.
///
/// # Safety
/// The handle and hit slice must be valid. The synchronous row query must not reenter.
#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn exact_gesture_reorder_step_pointer(
    raw: *mut c_void,
    pointer_id: u32,
    phase: u32,
    root_x: f64,
    root_y: f64,
    time_s: f64,
    hit_ptr: *const u64,
    hit_len: usize,
    ctx: *mut c_void,
    row: Option<ExactReorderListQuery>,
) -> u32 {
    if raw.is_null() || (hit_len > 0 && hit_ptr.is_null()) {
        return 0;
    }
    let Some(phase) = pointer_phase(phase) else {
        return 0;
    };
    let hit = if hit_len == 0 {
        &[][..]
    } else {
        core::slice::from_raw_parts(hit_ptr, hit_len)
    };
    let session = &mut *raw.cast::<AppleGestureSession>();
    let slop = PlatformFeel::ios().slop;
    let (claimed, evs) = session.runtime.reorder_mut().step_pointer_root(
        pointer_id,
        phase,
        root_x,
        root_y,
        time_s,
        hit,
        slop,
        &mut session.engine,
    );
    session.record_events(evs);
    if let (PointerPhase::Down, Some(read)) = (phase, row) {
        session
            .runtime
            .reorder_mut()
            .measure_armed_row(|id| reorder_viewport(read, ctx, id as u32));
    }
    let rphase = session.runtime.reorder().phase();
    if phase == PointerPhase::Down && rphase != ReorderPhase::Armed {
        return 0;
    }
    let mut bits = u32::from(claimed);
    if session.runtime.reorder().is_active() {
        bits |= 1 << 1;
    }
    if rphase == ReorderPhase::Dragging {
        bits |= 1 << 2;
    }
    bits
}

/// Refresh geometry without revisiting the snapshot or installing handles.
/// Input carries the grip node. A display tick uses u64::MAX outside the u32 node space.
///
/// # Safety
/// The session must be live. The synchronous query must not reenter it.
#[no_mangle]
pub unsafe extern "C" fn exact_gesture_reorder_refresh(
    raw: *mut c_void,
    now_s: f64,
    input_handle: u64,
    ctx: *mut c_void,
    query: Option<ExactReorderListQuery>,
) -> bool {
    let (Some(session), Some(query)) = (raw.cast::<AppleGestureSession>().as_mut(), query) else {
        return false;
    };
    let reorder = session.runtime.reorder_mut();
    let Some(events) = reorder.refresh_viewports(
        |id| reorder_viewport(query, ctx, id as u32),
        (input_handle != u64::MAX).then_some(input_handle),
        now_s,
        &mut session.engine,
    ) else {
        if reorder_owns_touch(reorder.phase()) {
            let events = reorder.cancel(now_s, &mut session.engine);
            session.record_events(events);
        }
        return false;
    };
    session.record_events(events);
    true
}

/// Rejects an active post-drop hold immediately (e.g., when native drop input was refused).
///
/// # Safety
/// `raw` must be a live handle.
#[no_mangle]
pub unsafe extern "C" fn exact_gesture_reorder_reject_hold(raw: *mut c_void, now_s: f64) {
    if let Some(session) = raw.cast::<AppleGestureSession>().as_mut() {
        let reorder = session.runtime.reorder_mut();
        let events = reorder.reject_hold(now_s, &mut session.engine);
        session.record_events(events);
    }
}

/// Cancels any active reorder interaction cleanly.
///
/// # Safety
/// `raw` must be a live handle.
#[no_mangle]
pub unsafe extern "C" fn exact_gesture_reorder_cancel(raw: *mut c_void, now_s: f64) {
    if let Some(session) = raw.cast::<AppleGestureSession>().as_mut() {
        let reorder = session.runtime.reorder_mut();
        let events = reorder.cancel(now_s, &mut session.engine);
        session.record_events(events);
    }
}

/// Queries the active edge auto-scroll velocity hint (`false` when no edge scroll is needed).
///
/// # Safety
/// `raw` must be a live handle; output pointers valid when non-null.
#[no_mangle]
pub unsafe extern "C" fn exact_gesture_reorder_autoscroll(
    raw: *mut c_void,
    out_list_node: *mut u64,
    out_axis: *mut u32,
    out_vel: *mut f64,
) -> bool {
    if raw.is_null() || out_list_node.is_null() || out_axis.is_null() || out_vel.is_null() {
        return false;
    }
    let session = &*raw.cast::<AppleGestureSession>();
    let Some(hint) = session.runtime.reorder().autoscroll_hint() else {
        return false;
    };
    *out_list_node = hint.list_node;
    *out_axis = u32::from(hint.axis);
    *out_vel = hint.velocity_dp_s;
    true
}

/// Samples the elevated lifted overlay visual state (`out_nodes[4] = [origin_row, origin_list, hidden_row_or_0, target_list]`,
/// `out_vals[9] = [ox, oy, ow, oh, dx, dy, scale, elevation, opacity]`).
///
/// # Safety
/// `raw` must be a live handle; `out_nodes` valid for 4 `u64`s and `out_vals` valid for 9 `f64`s.
#[no_mangle]
pub unsafe extern "C" fn exact_gesture_reorder_lifted(
    raw: *mut c_void,
    now_s: f64,
    out_nodes: *mut u64,
    out_vals: *mut f64,
) -> bool {
    if raw.is_null() || out_nodes.is_null() || out_vals.is_null() {
        return false;
    }
    let session = &mut *raw.cast::<AppleGestureSession>();
    let t = now_s.max(session.engine.now());
    let reorder = session.runtime.reorder_mut();
    let evs = reorder.advance(t, &mut session.engine);
    session.record_events(evs);
    let Some(vis) = session.runtime.reorder().lifted_visual(&session.engine) else {
        return false;
    };
    let nodes = core::slice::from_raw_parts_mut(out_nodes, 4);
    nodes[0] = vis.origin_row_node;
    nodes[1] = vis.origin_list_node;
    nodes[2] = vis.hidden_row_node.unwrap_or(0);
    nodes[3] = vis.target_list_node;
    let vals = core::slice::from_raw_parts_mut(out_vals, 9);
    vals[..4].copy_from_slice(&vis.origin_rect);
    vals[4] = vis.dx;
    vals[5] = vis.dy;
    vals[6] = vis.scale;
    vals[7] = vis.elevation;
    vals[8] = vis.opacity;
    true
}

/// Emits additive vertical displacement `dy` for every active reorder sibling row via `emit`;
/// returns `true` while any reorder animation or drag remains active.
///
/// # Safety
/// `raw` must be a live handle; `ctx` is passed through untouched to `emit`.
#[no_mangle]
pub unsafe extern "C" fn exact_gesture_reorder_sibling_offsets(
    raw: *mut c_void,
    now_s: f64,
    ctx: *mut c_void,
    emit: Option<ExactReorderOffsetEmit>,
) -> bool {
    if raw.is_null() {
        return false;
    }
    let session = &mut *raw.cast::<AppleGestureSession>();
    let t = now_s.max(session.engine.now());
    let _ = session.engine.advance(t);
    let _ = session.engine.frame();
    let rows = session.runtime.reorder().active_sibling_nodes();
    if let Some(emit) = emit {
        for row in &rows {
            let dy = session
                .runtime
                .reorder()
                .sibling_offset(*row, &session.engine);
            emit(ctx, *row, dy);
        }
    }
    session.runtime.reorder().is_active() || session.engine.settle_time().is_some()
}

/// Queries available atomic screen-reader actions for `handle_node`.
/// Returns bitmask (`bit 0 = can_move_up`, `bit 1 = can_move_down`) and invokes `emit_target`
/// for each eligible cross-list destination.
///
/// # Safety
/// `raw` must be a live handle; `ctx` is passed through untouched to `emit_target`.
#[no_mangle]
pub unsafe extern "C" fn exact_gesture_reorder_available_actions(
    raw: *mut c_void,
    handle_node: u64,
    ctx: *mut c_void,
    emit_target: Option<ExactReorderTargetEmit>,
) -> u32 {
    if raw.is_null() {
        return 0;
    }
    let session = &*raw.cast::<AppleGestureSession>();
    let avail = session.runtime.reorder().available_actions(handle_node);
    if let Some(emit_target) = emit_target {
        for (list_node, list_id) in avail.target_lists {
            let bytes = list_id.as_bytes();
            emit_target(ctx, list_node, bytes.as_ptr(), bytes.len());
        }
    }
    u32::from(avail.can_move_up) | (u32::from(avail.can_move_down) << 1)
}

/// Executes an atomic screen-reader reorder action (`0=MoveUp, 1=MoveDown, 2=MoveToList`).
///
/// # Safety
/// `raw` must be a live handle.
#[no_mangle]
pub unsafe extern "C" fn exact_gesture_reorder_step_action(
    raw: *mut c_void,
    handle_node: u64,
    kind: u32,
    target_list_node: u64,
    now_s: f64,
) -> bool {
    if raw.is_null() {
        return false;
    }
    let action = match kind {
        0 => ReorderStepAction::MoveUp,
        1 => ReorderStepAction::MoveDown,
        2 => ReorderStepAction::MoveToList(target_list_node),
        _ => return false,
    };
    let session = &mut *raw.cast::<AppleGestureSession>();
    let Some(ev) =
        session
            .runtime
            .reorder_mut()
            .step_action(handle_node, action, now_s, &mut session.engine)
    else {
        return false;
    };
    session.record_events(vec![ev]);
    true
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
    fn recycled_photo_starts_at_identity_and_only_live_releases_are_delivered() {
        let mut session = AppleGestureSession::new();
        let dsl = "photo-transform(min-scale=0.6, max-scale=3.0)";
        for (node, start) in [(41, 0.0), (42, 1.0)] {
            session.register_dsl(node, dsl).unwrap();
            for (id, phase, x, time) in [
                (1, PointerPhase::Down, -40., 0.),
                (2, PointerPhase::Down, 40., 0.005),
                (1, PointerPhase::Move, -70., 0.03),
                (2, PointerPhase::Move, 90., 0.035),
                (1, PointerPhase::Up, -70., 0.05),
                (2, PointerPhase::Up, 90., 0.055),
            ] {
                session
                    .step_pointer(PointerSample::new(id, phase, x, 0., start + time), &[node])
                    .unwrap();
            }
        }
        assert_eq!(
            session
                .pending_commits
                .iter()
                .map(|event| event.node)
                .collect::<Vec<_>>(),
            [41, 42]
        );
        session.detach_node(41);
        session.register_dsl(41, dsl).unwrap();
        let (replacement, _) = session.sample_transform(41, 2.);
        assert_eq!(&replacement[..3], &[0., 0., 1.]);
        let commits = session.take_commits();
        assert_eq!(commits.len(), 1);
        assert_eq!(commits[0].node, 42);
        assert!(
            matches!(commits[0].kind, GestureCommitKind::TransformRelease { scale, .. } if scale > 1.)
        );
    }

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
            let drawer = b"height-drag(min=0, max=160, detents=0 64 160)";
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
            assert!(exact_gesture_observe_style(raw, 23, 4, 0.0, 0.0, 2.0));
            assert!(!exact_gesture_sample_transform(
                raw,
                23,
                4.0,
                out.as_mut_ptr()
            ));
            assert_eq!(out[5], 0.0);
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

    #[test]
    fn seeded_apple_reorder_c_abi_drag_commit_and_a11y() {
        extern "C" fn collect_commit(
            ctx: *mut c_void,
            node: u64,
            wire_kind: u32,
            ptr: *const u8,
            len: usize,
        ) {
            let out = unsafe { &mut *ctx.cast::<Vec<(u64, u32, String)>>() };
            let s = if len == 0 {
                String::new()
            } else {
                String::from_utf8_lossy(unsafe { core::slice::from_raw_parts(ptr, len) })
                    .into_owned()
            };
            out.push((node, wire_kind, s));
        }
        extern "C" fn collect_offset(ctx: *mut c_void, row: u64, dy: f64) {
            let out = unsafe { &mut *ctx.cast::<Vec<(u64, f64)>>() };
            out.push((row, dy));
        }
        unsafe {
            let raw = exact_gesture_session_create();
            {
                let s = &mut *raw.cast::<AppleGestureSession>();
                let lists = vec![ReorderListDesc {
                    list_node: 100,
                    list_id: "tasks".into(),
                    group: None,
                    document_x: 0.,
                    top_clip: 0.,
                    first_y: 0.,
                    viewport_origin: [0.0, 100.0],
                    viewport_size: [320.0, 200.0],
                    scroll_y: 0.0,
                    max_scroll_y: 600.0,
                    content_extent: 800.0,
                    total_count: 16,
                    slots: ('a'..='p')
                        .enumerate()
                        .map(|(i, key)| ReorderSlot {
                            row_node: 101 + i as u64,
                            logical_index: i,
                            key: key.to_string(),
                            y: i as f64 * 50.0,
                            height: 50.0,
                        })
                        .collect(),
                }];
                let handles = (101..=116)
                    .map(|row_node| ReorderHandleDesc {
                        handle_node: row_node + 100,
                        row_node,
                        list_node: 100,
                        disabled: false,
                    })
                    .collect();
                let evs = s
                    .runtime
                    .reorder_mut()
                    .sync_lists(lists, handles, &mut s.engine, 0.0);
                s.record_events(evs);
                assert!(!s.runtime.reorder().is_active());
            }

            // Drag row 101 ("a", y=0..50 in list at y=100 -> root y=125) past row 102 ("b").
            let hit = [201u64];
            let down = exact_gesture_reorder_step_pointer(
                raw,
                1,
                0,
                20.0,
                125.0,
                0.0,
                hit.as_ptr(),
                hit.len(),
                core::ptr::null_mut(),
                None,
            );
            assert_eq!(
                down, 0b010,
                "handle down arms (active) without claiming until slop passes"
            );
            let drag = exact_gesture_reorder_step_pointer(
                raw,
                1,
                1,
                20.0,
                190.0,
                0.05,
                core::ptr::null(),
                0,
                core::ptr::null_mut(),
                None,
            );
            assert_eq!(drag & 0b111, 0b111, "vertical drag should enter Dragging");

            let mut nodes = [0u64; 4];
            let mut vals = [0.0f64; 9];
            assert!(exact_gesture_reorder_lifted(
                raw,
                0.05,
                nodes.as_mut_ptr(),
                vals.as_mut_ptr()
            ));
            assert_eq!(nodes[0], 101);
            assert_eq!(nodes[2], 101);
            assert!((vals[5] - 65.0).abs() < 1e-3);

            let refresh = |height: f64, offset: f64, maximum: f64, now: f64| {
                extern "C" fn query(ctx: *mut c_void, id: u32, out: *mut f64) -> bool {
                    unsafe { core::ptr::copy_nonoverlapping(ctx.cast::<f64>(), out, 9) };
                    id == 100
                }
                let mut geometry = [0., 100., 320., height, offset, maximum, 800., 0., 0.];
                exact_gesture_reorder_refresh(
                    raw,
                    now,
                    u64::MAX,
                    geometry.as_mut_ptr().cast(),
                    Some(query),
                )
            };
            let hint = || {
                (*raw.cast::<AppleGestureSession>())
                    .runtime
                    .reorder()
                    .autoscroll_hint()
            };
            assert!(hint().is_none());
            assert!(refresh(105., 0., 600., 0.06));
            assert!(
                hint().is_some(),
                "the adjusted lower edge reached the finger"
            );
            assert!(refresh(105., 12., 12., 0.07));
            assert!(hint().is_none(), "the new maximum stops autoscroll");

            assert!(refresh(200., 12., 500., 0.08));
            assert!((*raw.cast::<AppleGestureSession>()).engine.now() < 1.0);

            let mut offsets: Vec<(u64, f64)> = Vec::new();
            assert!(exact_gesture_reorder_sibling_offsets(
                raw,
                0.15,
                (&raw mut offsets).cast(),
                Some(collect_offset),
            ));
            assert!(offsets.iter().any(|&(r, dy)| r == 102 && dy < -1.0));

            let mut cues = [0; 8];
            let take =
                |buf: &mut [u32]| exact_gesture_take_haptics(raw, buf.as_mut_ptr(), buf.len());
            assert_eq!(take(&mut cues), 2);
            assert_eq!(&cues[..2], &[2, 0]);
            // Cross ten gaps without another pointer event, then release the row.
            for step in 1..=10 {
                let n = f64::from(step);
                assert!(refresh(200., n * 50., 600., 0.15 + n * 0.01));
            }
            let _ = exact_gesture_reorder_step_pointer(
                raw,
                1,
                2,
                20.0,
                190.0,
                0.26,
                core::ptr::null(),
                0,
                core::ptr::null_mut(),
                None,
            );
            assert_eq!(take(&mut []), 0);
            assert_eq!(take(&mut cues), 8);
            assert_eq!(cues, [0; 8]);
            assert_eq!(take(&mut cues), 3);
            assert_eq!(&cues[..3], &[0, 0, 3]);
            assert_eq!(take(&mut cues), 0);
            let mut commits: Vec<(u64, u32, String)> = Vec::new();
            let count =
                exact_gesture_take_commits(raw, (&raw mut commits).cast(), Some(collect_commit));
            assert_eq!(count, 1);
            assert_eq!(commits[0].0, 100);
            assert_eq!(commits[0].1, 17);
            assert_eq!(commits[0].2, r#"["a","m","tasks","tasks"]"#);

            // Reject hold settles cleanly to idle when lifted() advances past spring duration.
            exact_gesture_reorder_reject_hold(raw, 0.30);
            assert!(
                !exact_gesture_reorder_lifted(raw, 2.0, nodes.as_mut_ptr(), vals.as_mut_ptr()),
                "settling overlay must retire to idle once spring settles"
            );
            let avail =
                exact_gesture_reorder_available_actions(raw, 202, core::ptr::null_mut(), None);
            assert_eq!(avail, 0b11, "middle row can move both up and down");
            assert!(exact_gesture_reorder_step_action(raw, 202, 0, 0, 2.1));
            commits.clear();
            assert_eq!(
                exact_gesture_take_commits(raw, (&raw mut commits).cast(), Some(collect_commit)),
                1
            );
            assert_eq!(commits[0].2, r#"["b","a","tasks","tasks"]"#);

            exact_gesture_session_free(raw);
        }
    }
}
