//! `motion.wasm`'s exports: numbers in, numbers out (text only in)
//! (`host/web-js/motion.js` is the one caller). Serials cross as f64,
//! exact below 2^53. One thread, one engine.
#![allow(static_mut_refs, clippy::missing_safety_doc)]

use super::{codec, Motion, TARGETS};
use exact_motion::gesture::{
    EdgeDistances, GestureProgram, PointerPhase, PointerSample, ProgramId,
};
use exact_motion::{LayoutCause, Property, Value};

static mut STATE: Option<Motion> = None;
static mut IO: Vec<u8> = Vec::new();
static mut OPS: Vec<f64> = Vec::new();
static mut F64_IN: Vec<f64> = Vec::new();
static mut GP_EVENTS: Vec<f64> = Vec::new();
static mut SCRATCH: [f64; 4] = [0.0; 4];

fn state() -> &'static mut Motion {
    unsafe { STATE.get_or_insert_with(Motion::new) }
}

fn property(p: u32) -> Option<Property> {
    match p {
        4 => Some(Property::Height),
        p => TARGETS.get(p as usize).copied(),
    }
}

/// Room for `len` bytes of input text; its address.
#[no_mangle]
pub extern "C" fn m_in(len: u32) -> *mut u8 {
    unsafe {
        IO.clear();
        IO.resize(len as usize, 0);
        IO.as_mut_ptr()
    }
}

/// The last lowering's numbers (`m_lower`).
#[no_mangle]
pub extern "C" fn m_out() -> *const f64 {
    unsafe { OPS.as_ptr() }
}

/// The numbers the last call left (a hold's value, a velocity, a pair).
#[no_mangle]
pub extern "C" fn m_scratch(i: u32) -> f64 {
    unsafe { SCRATCH[(i & 3) as usize] }
}

/// A node's `transition` row, the input's `len` bytes of CSS text.
#[no_mangle]
pub extern "C" fn m_transitions(node: f64, len: u32) -> u32 {
    let text = unsafe { String::from_utf8_lossy(&IO[..len as usize]).into_owned() };
    state().transitions(node as u64, &text) as u32
}

/// A node's four targets after a commit at `now` seconds: translate as its
/// lengths and its percentages of the box.
#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub extern "C" fn m_observe(
    node: f64,
    x: f64,
    y: f64,
    px: f64,
    py: f64,
    scale: f64,
    rotate: f64,
    opacity: f64,
    supplied: u32,
    vx: f64,
    vy: f64,
    now: f64,
) -> u32 {
    state()
        .observe(
            node as u64,
            [x, y, px, py, scale, rotate, opacity],
            (supplied != 0).then(|| Value::new(vx, vy)),
            now,
        )
        .is_ok() as u32
}

/// Like `m_observe`, distinguishing application commits (`cause == 0`) from
/// environment/viewport shifts (`cause == 1`, LLP 1214.001 D2).
#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub extern "C" fn m_observe_cause(
    node: f64,
    x: f64,
    y: f64,
    px: f64,
    py: f64,
    scale: f64,
    rotate: f64,
    opacity: f64,
    supplied: u32,
    vx: f64,
    vy: f64,
    cause: u32,
    now: f64,
) -> u32 {
    let cause = if cause == 1 {
        LayoutCause::Environment
    } else {
        LayoutCause::Application
    };
    state()
        .observe_with_cause(
            node as u64,
            [x, y, px, py, scale, rotate, opacity],
            (supplied != 0).then(|| Value::new(vx, vy)),
            cause,
            now,
        )
        .is_ok() as u32
}

/// Marks whether `node` is visible (`visible != 0`) for offscreen animation culling.
#[no_mangle]
pub extern "C" fn m_set_visible(node: f64, visible: u32) {
    state().set_visible(node as u64, visible != 0);
}

/// Sets session-scoped reduced-motion stillness (`still != 0`).
#[no_mangle]
pub extern "C" fn m_set_still(still: u32) {
    state().set_still(still != 0);
}

/// The height owner's numeric height at `now`.
#[no_mangle]
pub extern "C" fn m_height(node: f64, height: f64, now: f64) -> u32 {
    state().height(node as u64, height, now).is_ok() as u32
}

/// The node owns height no more: 1 when it had height motion.
#[no_mangle]
pub extern "C" fn m_unheight(node: f64) -> u32 {
    state().retire_height(node as u64) as u32
}

/// A node left the tree.
#[no_mangle]
pub extern "C" fn m_remove(node: f64) {
    state().remove(node as u64);
}

/// Begin a hold: its serial (0 for none), its value in the scratch.
#[no_mangle]
pub extern "C" fn m_begin(node: f64, p: u32, x: f64, y: f64, now: f64) -> f64 {
    let Some(p) = property(p) else { return 0.0 };
    match state().begin(node as u64, p, Value::new(x, y), now) {
        Ok(Some((serial, value))) => {
            unsafe { SCRATCH[..2].copy_from_slice(&[value.x, value.y]) };
            serial as f64
        }
        _ => 0.0,
    }
}

/// Begin a transform pair on `node`: its translate serial (0 for none);
/// the scale serial and the values taken (x, y, scale) in the scratch.
#[no_mangle]
pub extern "C" fn m_pair_begin(node: f64, x: f64, y: f64, scale: f64, now: f64) -> f64 {
    match state().begin_pair(node as u64, [x, y, scale], now) {
        Ok(Some((t, s, v))) => {
            unsafe { SCRATCH = [v[0], v[1], v[2], s as f64] };
            t as f64
        }
        _ => 0.0,
    }
}

/// Move a pair by its translate serial: 1 when accepted.
#[no_mangle]
pub extern "C" fn m_pair_update(serial: f64, x: f64, y: f64, scale: f64, now: f64) -> u32 {
    matches!(
        state().update_pair(serial as u64, [x, y, scale], now),
        Ok(true)
    ) as u32
}

/// Move a hold: 1 when accepted.
#[no_mangle]
pub extern "C" fn m_update(serial: f64, x: f64, y: f64, now: f64) -> u32 {
    matches!(
        state().update(serial as u64, Value::new(x, y), now),
        Ok(true)
    ) as u32
}

/// End a hold: `mode` 0 releases at (vx, vy), 1 cancels, 2 releases at the
/// engine's measured velocity. 1 when accepted, 0 stale, 2 refused input.
#[no_mangle]
pub extern "C" fn m_end(serial: f64, vx: f64, vy: f64, mode: u32, now: f64) -> u32 {
    let s = state();
    let velocity = match mode {
        0 => Some(Value::new(vx, vy)),
        2 => Some(s.measured(serial as u64, now)),
        _ => None,
    };
    match s.end(serial as u64, velocity, now) {
        Ok(true) => 1,
        Ok(false) => 0,
        Err(_) => 2,
    }
}

/// The engine's velocity over a live hold's values at `now` (x in the
/// scratch, then y), where the platform measures none.
#[no_mangle]
pub extern "C" fn m_measured(serial: f64, now: f64) {
    let v = state().measured(serial as u64, now);
    unsafe { SCRATCH[..2].copy_from_slice(&[v.x, v.y]) };
}

/// Record a constrained display's value for a hold.
#[no_mangle]
pub extern "C" fn m_track(serial: f64, x: f64, y: f64, now: f64) -> u32 {
    state().track(serial as u64, now, Value::new(x, y)) as u32
}

/// A live hold's node (0 for none); its property index in the scratch.
#[no_mangle]
pub extern "C" fn m_held(serial: f64) -> f64 {
    match state().held(serial as u64) {
        Some((node, p)) => {
            let i = TARGETS.iter().position(|t| *t == p).unwrap_or(4);
            unsafe { SCRATCH[0] = i as f64 };
            node as f64
        }
        None => 0.0,
    }
}

/// Seek to `now` and lower: how many numbers `m_out` holds.
#[no_mangle]
pub extern "C" fn m_lower(now: f64) -> u32 {
    unsafe {
        OPS.clear();
        if state().lower(now, &mut OPS).is_err() {
            OPS.clear();
        }
        OPS.len() as u32
    }
}

/// When the last spring ends, seconds; -1 when none runs.
#[no_mangle]
pub extern "C" fn m_settle() -> f64 {
    state().settle_time().unwrap_or(-1.0)
}

/// exact2's gesture thresholds (LLP 1057.001 §3): knee, resistance, edge, slop.
#[no_mangle]
pub extern "C" fn m_gesture(i: u32) -> f64 {
    exact_motion::gesture::CONSTANTS
        .get(i as usize)
        .copied()
        .unwrap_or(0.0)
}

/// A pan's pointer sample (LLP 1057 §10.6).
#[no_mangle]
pub extern "C" fn m_pan_sample(view: u32, first: u32, x: f64, y: f64, ms: f64) {
    state().pan_sample(view, first != 0, x, y, ms);
}

/// A pan's release velocity, in the scratch.
#[no_mangle]
pub extern "C" fn m_pan_release(view: u32, ms: f64) {
    let v = state().pan_release(view, ms);
    unsafe { SCRATCH[..2].copy_from_slice(&[v.x, v.y]) };
}

/// Allocates an 8-byte-aligned `f64` input buffer (`len <= MAX_F64_IN`) for Gesture Program calls.
#[no_mangle]
pub extern "C" fn m_in_f64(len: u32) -> *mut f64 {
    let n = len as usize;
    if n > codec::MAX_F64_IN {
        return core::ptr::null_mut();
    }
    unsafe {
        F64_IN.clear();
        F64_IN.resize(n, 0.0);
        F64_IN.as_mut_ptr()
    }
}

/// Number of floats currently queued in the dedicated `GP_EVENTS` output stream.
#[no_mangle]
pub extern "C" fn m_gp_events() -> u32 {
    unsafe { GP_EVENTS.len() as u32 }
}

/// Pointer to the dedicated `GP_EVENTS` `f64` stream (zero aliasing with `OPS` / `m_lower`).
#[no_mangle]
pub extern "C" fn m_gp_events_out() -> *const f64 {
    unsafe { GP_EVENTS.as_ptr() }
}

/// Registers a UTF-8 `gesture="..."` DSL declaration from `IO[..len]` on `node` (`LLP 1215.002` D3).
#[no_mangle]
pub extern "C" fn m_gp_register_dsl(node: f64, len: u32) -> u32 {
    let Some(node_id) = codec::node_from_f64(node) else {
        return 0;
    };
    let n = len as usize;
    let text = unsafe {
        if n > IO.len() {
            return 0;
        }
        String::from_utf8_lossy(&IO[..n]).into_owned()
    };
    state()
        .register_gesture_dsl(node_id, &text)
        .ok()
        .and_then(|ids| ids.first().map(|p| p.0))
        .unwrap_or(0)
}

/// Registers a horizontal swipe Gesture Program on `node`; returns `ProgramId` (`0` on refusal).
#[no_mangle]
pub extern "C" fn m_gp_register_swipe(
    node: f64,
    direction: u32,
    knee: f64,
    resistance: f64,
    has_committed: u32,
    committed_target: f64,
) -> u32 {
    let Some(node_id) = codec::node_from_f64(node) else {
        return 0;
    };
    let Some(dir) = codec::commit_direction_from_u32(direction) else {
        return 0;
    };
    let target = (has_committed != 0).then_some(committed_target);
    let prog = GestureProgram::swipe(node_id, dir, knee, resistance, target);
    state()
        .register_gesture_program(prog)
        .map(|p| p.0)
        .unwrap_or(0)
}

/// Registers a multi-detent sheet or height-drag Gesture Program reading `count` detents from `F64_IN`.
#[no_mangle]
pub extern "C" fn m_gp_register_detents(
    node: f64,
    property: u32,
    count: u32,
    resistance: f64,
) -> u32 {
    let Some(node_id) = codec::node_from_f64(node) else {
        return 0;
    };
    let Some(prop) = codec::property_from_u32(property) else {
        return 0;
    };
    let n = count as usize;
    let detents = unsafe {
        if n == 0 || n > F64_IN.len() {
            return 0;
        }
        F64_IN[..n].to_vec()
    };
    let prog = GestureProgram::sheet_detents(node_id, prop, detents, resistance);
    state()
        .register_gesture_program(prog)
        .map(|p| p.0)
        .unwrap_or(0)
}

/// Registers a paired `(Translate, Scale)` photo-transform Gesture Program on `node`.
#[no_mangle]
pub extern "C" fn m_gp_register_photo_transform(
    node: f64,
    cx: f64,
    cy: f64,
    min_scale: f64,
    max_scale: f64,
) -> u32 {
    let Some(node_id) = codec::node_from_f64(node) else {
        return 0;
    };
    let prog = GestureProgram::photo_transform(node_id, [cx, cy], min_scale, max_scale);
    state()
        .register_gesture_program(prog)
        .map(|p| p.0)
        .unwrap_or(0)
}

/// Register a pan and pinch on a clipped ancestor, in coordinates relative to the photo centre.
#[no_mangle]
pub extern "C" fn m_gp_register_photo_drag(node: f64) -> u32 {
    codec::node_from_f64(node)
        .and_then(|id| state().gestures.register_photo_drag(id).ok())
        .map_or(0, |p| p.0)
}

/// Retire a captured contact at the arena's current sample time.
#[no_mangle]
pub extern "C" fn m_gp_cancel_pointer(pointer_id: u32) -> u32 {
    let time = state().gestures.arena().now();
    m_gp_pointer(
        pointer_id,
        3,
        0.0,
        0.0,
        time,
        f64::INFINITY,
        f64::INFINITY,
        0,
    )
}

/// Unregisters a Gesture Program by `program_id`, queueing any cancellation events into `GP_EVENTS`.
#[no_mangle]
pub extern "C" fn m_gp_remove(program_id: u32) -> u32 {
    if program_id == 0 {
        return 0;
    }
    let events = state().remove_gesture_program(ProgramId(program_id));
    unsafe {
        codec::encode_program_events(&events, &mut GP_EVENTS);
        codec::status_bitmask(&events)
    }
}

/// Returns the 6-bit CSS `TouchAction` bitmask for `node` (`TouchAction::AUTO` when absent/invalid).
#[no_mangle]
pub extern "C" fn m_gp_touch_action(node: f64) -> u32 {
    let Some(node_id) = codec::node_from_f64(node) else {
        return codec::touch_action_to_u32(exact_motion::gesture::TouchAction::AUTO);
    };
    codec::touch_action_to_u32(state().gesture_touch_action(node_id))
}

/// Steps one pointer sample through `GestureRuntime`; on `Down` reads `hit_len` node IDs from `F64_IN`.
#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub extern "C" fn m_gp_pointer(
    pointer_id: u32,
    phase: u32,
    x: f64,
    y: f64,
    time_s: f64,
    edge_leading: f64,
    edge_trailing: f64,
    hit_len: u32,
) -> u32 {
    let Some(phase) = codec::pointer_phase_from_u32(phase) else {
        unsafe { GP_EVENTS.clear() };
        return 0;
    };
    let hit_chain = if phase == PointerPhase::Down {
        let n = hit_len as usize;
        let slice = unsafe {
            if n > F64_IN.len() {
                GP_EVENTS.clear();
                return 0;
            }
            &F64_IN[..n]
        };
        let Some(chain) = codec::decode_hit_chain(slice) else {
            unsafe { GP_EVENTS.clear() };
            return 0;
        };
        chain
    } else {
        Vec::new()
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
    match state().gesture_pointer(sample, &hit_chain) {
        Ok(events) => unsafe {
            codec::encode_program_events(&events, &mut GP_EVENTS);
            codec::status_bitmask(&events)
        },
        Err(_) => {
            unsafe { GP_EVENTS.clear() };
            0
        }
    }
}

/// Advances recognizer deadlines to `now_s`, queueing emitted events into `GP_EVENTS`.
#[no_mangle]
pub extern "C" fn m_gp_advance(now_s: f64) -> u32 {
    match state().gesture_advance(now_s) {
        Ok(events) => unsafe {
            codec::encode_program_events(&events, &mut GP_EVENTS);
            codec::status_bitmask(&events)
        },
        Err(_) => {
            unsafe { GP_EVENTS.clear() };
            0
        }
    }
}

/// Returns the earliest active gesture deadline in seconds, or `-1.0` when idle.
#[no_mangle]
pub extern "C" fn m_gp_next_deadline() -> f64 {
    state().gesture_next_deadline().unwrap_or(-1.0)
}

/// Cancels and detaches all gesture programs on `node`, queueing cancellation events into `GP_EVENTS`.
#[no_mangle]
pub extern "C" fn m_gp_cancel_node(node: f64) -> u32 {
    let Some(node_id) = codec::node_from_f64(node) else {
        unsafe { GP_EVENTS.clear() };
        return 0;
    };
    let events = state().gesture_cancel_node(node_id);
    unsafe {
        codec::encode_program_events(&events, &mut GP_EVENTS);
        codec::status_bitmask(&events)
    }
}
