//! C-ABI FFI boundary connecting `WidgetRegion` (`X3WD`), `RemoteRegion` (`X3RS`),
//! validated runtime `VectorScene` chart lowering, and Tier 2b hardened webview detent sheets
//! to iOS Swift (`sdui/apple/SduiBridge.swift`) and Android JNI/Kotlin
//! (`sdui/android/ExactSduiBridge.kt`) (`LLP 1210.000`, `LLP 1020`, `P9`, `P12`).
//!
//! Zero process-wide mutable state (`P12`): every host session owns one opaque `ExactSduiHost`.

use crate::remote_runtime::RemoteRegion;
use crate::runtime::{WidgetHost, WidgetRegion};
use crate::scene_project::ProjectedScene;
use exact_core::sub_arena::{SubArenaId, SubArenaQuota};
use exact_pkg_webview::artifact_jail::{ArtifactSessionController, SheetDetent};
use exact_sdui_wire::{ScalarValue, WireError};
use std::collections::{BTreeMap, BTreeSet};
use std::slice;

pub const SDUI_OK: i32 = 0;
pub const SDUI_ERR_INVALID_ARG: i32 = -1;
pub const SDUI_ERR_PROFILE_MISMATCH: i32 = -2;
pub const SDUI_ERR_BUDGET_EXCEEDED: i32 = -3;
pub const SDUI_ERR_INVALID_DATA: i32 = -4;
pub const SDUI_ERR_BUFFER_TOO_SMALL: i32 = -5;

/// Session-owned opaque SDUI host handle (no global state, `P12`).
pub struct ExactSduiHost {
    host: WidgetHost,
    envelope_digest: u64,
    registered_components: BTreeSet<String>,
    allowed_actions: BTreeSet<String>,
    widgets: BTreeMap<u32, WidgetRegion>,
    remotes: BTreeMap<u32, RemoteRegion>,
    artifact_ctl: ArtifactSessionController,
    last_texts_json: Vec<u8>,
    projected_scenes: BTreeMap<u32, (ProjectedScene, Option<ProjectedScene>)>,
    last_arena_id: Option<u32>,
}

impl ExactSduiHost {
    fn new(session_id: u64, envelope_digest: u64, viewport_height_px: f32) -> Self {
        Self {
            host: WidgetHost::new(session_id),
            envelope_digest,
            registered_components: BTreeSet::new(),
            allowed_actions: BTreeSet::new(),
            widgets: BTreeMap::new(),
            remotes: BTreeMap::new(),
            artifact_ctl: ArtifactSessionController::new(viewport_height_px, []),
            last_texts_json: b"[]".to_vec(),
            projected_scenes: BTreeMap::new(),
            last_arena_id: None,
        }
    }

    fn record_projection(&mut self, arena_id: u32, texts: &[String], scene: &ProjectedScene) {
        self.last_texts_json = serde_json::to_vec(texts).unwrap_or_else(|_| b"[]".to_vec());
        let prev = self.projected_scenes.remove(&arena_id).map(|(cur, _)| cur);
        self.projected_scenes
            .insert(arena_id, (scene.clone(), prev));
        self.last_arena_id = Some(arena_id);
    }
}

fn wire_err_code(err: WireError) -> i32 {
    match err {
        WireError::ProfileMismatch => SDUI_ERR_PROFILE_MISMATCH,
        WireError::BudgetExceeded | WireError::OpLimitExceeded => SDUI_ERR_BUDGET_EXCEEDED,
        _ => SDUI_ERR_INVALID_DATA,
    }
}

unsafe fn read_bytes<'a>(ptr: *const u8, len: usize) -> Option<&'a [u8]> {
    if len == 0 {
        return Some(&[]);
    }
    if ptr.is_null() {
        return None;
    }
    Some(unsafe { slice::from_raw_parts(ptr, len) })
}

unsafe fn read_str<'a>(ptr: *const u8, len: usize) -> Option<&'a str> {
    let bytes = unsafe { read_bytes(ptr, len)? };
    core::str::from_utf8(bytes).ok()
}

/// Allocate a session-owned `ExactSduiHost`. Caller releases via `exact_sdui_host_destroy`.
#[unsafe(no_mangle)]
pub extern "C" fn exact_sdui_host_create(
    session_id: u64,
    envelope_digest: u64,
    viewport_height_px: f32,
) -> *mut ExactSduiHost {
    let height = if viewport_height_px.is_finite() && viewport_height_px > 0.0 {
        viewport_height_px
    } else {
        800.0
    };
    Box::into_raw(Box::new(ExactSduiHost::new(
        session_id,
        envelope_digest,
        height,
    )))
}

/// Destroy an `ExactSduiHost` created by `exact_sdui_host_create`. Null is a safe no-op.
///
/// # Safety
/// `host` must be null or a live pointer returned by `exact_sdui_host_create` not yet destroyed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn exact_sdui_host_destroy(host: *mut ExactSduiHost) {
    if !host.is_null() {
        drop(unsafe { Box::from_raw(host) });
    }
}

/// Register a pre-compiled `.contract` Client `ComponentDef` island name on this host session.
///
/// # Safety
/// `host` must be a valid `ExactSduiHost` pointer; `name_ptr..name_ptr+name_len` must be readable UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn exact_sdui_register_component(
    host: *mut ExactSduiHost,
    name_ptr: *const u8,
    name_len: usize,
) -> i32 {
    let Some(h) = (unsafe { host.as_mut() }) else {
        return SDUI_ERR_INVALID_ARG;
    };
    let Some(name) = (unsafe { read_str(name_ptr, name_len) }) else {
        return SDUI_ERR_INVALID_ARG;
    };
    h.registered_components.insert(name.to_owned());
    for remote in h.remotes.values_mut() {
        remote.registered_components.insert(name.to_owned());
    }
    SDUI_OK
}

/// Register an allowed Server Action or outbound `WidgetEvent` action name.
///
/// # Safety
/// `host` must be a valid `ExactSduiHost` pointer; `name_ptr..name_ptr+name_len` must be readable UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn exact_sdui_register_action(
    host: *mut ExactSduiHost,
    name_ptr: *const u8,
    name_len: usize,
) -> i32 {
    let Some(h) = (unsafe { host.as_mut() }) else {
        return SDUI_ERR_INVALID_ARG;
    };
    let Some(name) = (unsafe { read_str(name_ptr, name_len) }) else {
        return SDUI_ERR_INVALID_ARG;
    };
    h.allowed_actions.insert(name.to_owned());
    h.artifact_ctl.allowed_actions.insert(name.to_owned());
    for remote in h.remotes.values_mut() {
        remote.allowed_actions.insert(name.to_owned());
    }
    SDUI_OK
}

/// Mount a sealed `Sandboxed` (`X3WD`) widget skeleton inside `arena_id`.
/// Refuses `FirstParty` (`X3RS`) frames with `SDUI_ERR_PROFILE_MISMATCH`.
///
/// # Safety
/// `host` must be valid; byte slices must be readable for their lengths.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn exact_sdui_mount_x3wd_widget(
    host: *mut ExactSduiHost,
    arena_id: u32,
    message_id: u64,
    widget_hash: u64,
    frame_ptr: *const u8,
    frame_len: usize,
    fallback_ptr: *const u8,
    fallback_len: usize,
) -> i32 {
    let Some(h) = (unsafe { host.as_mut() }) else {
        return SDUI_ERR_INVALID_ARG;
    };
    let Some(frame) = (unsafe { read_bytes(frame_ptr, frame_len) }) else {
        return SDUI_ERR_INVALID_ARG;
    };
    let Some(fallback) = (unsafe { read_str(fallback_ptr, fallback_len) }) else {
        return SDUI_ERR_INVALID_ARG;
    };
    let mut region = WidgetRegion::new(SubArenaId(arena_id), message_id, widget_hash, fallback);
    match region.mount_skeleton_frame(&mut h.host, frame, SubArenaQuota::SANDBOXED_DEFAULT) {
        Ok(outcome) => {
            let _ = h.host.acknowledge_and_bless(message_id, widget_hash);
            h.record_projection(arena_id, &outcome.rendered_texts, &outcome.projected);
            h.widgets.insert(arena_id, region);
            SDUI_OK
        }
        Err(e) => wire_err_code(e),
    }
}

/// Update a numeric scalar State Cell on a mounted `X3WD` widget (e.g., slider drag).
///
/// # Safety
/// `host` must be a valid `ExactSduiHost` pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn exact_sdui_widget_set_number_cell(
    host: *mut ExactSduiHost,
    arena_id: u32,
    cell_idx: u16,
    value: f64,
) -> i32 {
    let Some(h) = (unsafe { host.as_mut() }) else {
        return SDUI_ERR_INVALID_ARG;
    };
    let Some(region) = h.widgets.get_mut(&arena_id) else {
        return SDUI_ERR_INVALID_ARG;
    };
    match region.set_cell(&mut h.host, cell_idx, ScalarValue::Number(value)) {
        Ok(outcome) => {
            h.record_projection(arena_id, &outcome.rendered_texts, &outcome.projected);
            SDUI_OK
        }
        Err(e) => wire_err_code(e),
    }
}

/// Update a boolean scalar State Cell on a mounted `X3WD` widget (e.g., native switch).
///
/// # Safety
/// `host` must be a valid `ExactSduiHost` pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn exact_sdui_widget_set_bool_cell(
    host: *mut ExactSduiHost,
    arena_id: u32,
    cell_idx: u16,
    value: bool,
) -> i32 {
    let Some(h) = (unsafe { host.as_mut() }) else {
        return SDUI_ERR_INVALID_ARG;
    };
    let Some(region) = h.widgets.get_mut(&arena_id) else {
        return SDUI_ERR_INVALID_ARG;
    };
    match region.set_bool_cell(&mut h.host, cell_idx, value) {
        Ok(outcome) => {
            h.record_projection(arena_id, &outcome.rendered_texts, &outcome.projected);
            SDUI_OK
        }
        Err(e) => wire_err_code(e),
    }
}

/// Update a bounded (`<= 1,024 B` UTF-8) string State Cell on a mounted `X3WD` widget (e.g., input).
///
/// # Safety
/// `host` must be a valid `ExactSduiHost` pointer; `value_ptr..value_ptr+value_len` must be readable UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn exact_sdui_widget_set_string_cell(
    host: *mut ExactSduiHost,
    arena_id: u32,
    cell_idx: u16,
    value_ptr: *const u8,
    value_len: usize,
) -> i32 {
    let Some(h) = (unsafe { host.as_mut() }) else {
        return SDUI_ERR_INVALID_ARG;
    };
    let Some(value) = (unsafe { read_str(value_ptr, value_len) }) else {
        return SDUI_ERR_INVALID_ARG;
    };
    let Some(region) = h.widgets.get_mut(&arena_id) else {
        return SDUI_ERR_INVALID_ARG;
    };
    match region.set_string_cell(&mut h.host, cell_idx, value) {
        Ok(outcome) => {
            h.record_projection(arena_id, &outcome.rendered_texts, &outcome.projected);
            SDUI_OK
        }
        Err(e) => wire_err_code(e),
    }
}

/// Trigger a button press on a mounted `X3WD` widget with explicit user-activation flag.
///
/// # Safety
/// `host` must be a valid `ExactSduiHost` pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn exact_sdui_widget_press_node(
    host: *mut ExactSduiHost,
    arena_id: u32,
    node_idx: u32,
    user_gesture: bool,
) -> i32 {
    let Some(h) = (unsafe { host.as_mut() }) else {
        return SDUI_ERR_INVALID_ARG;
    };
    let Some(region) = h.widgets.get_mut(&arena_id) else {
        return SDUI_ERR_INVALID_ARG;
    };
    match region.press_node(&mut h.host, node_idx as usize, user_gesture) {
        Ok(outcome) => {
            h.record_projection(arena_id, &outcome.rendered_texts, &outcome.projected);
            SDUI_OK
        }
        Err(e) => wire_err_code(e),
    }
}

/// Lower chart `chart_idx` from a mounted `X3WD` widget into validated binary `VectorRecord` bytes
/// for UIKit `VectorRecord.decodeRuntime` or Android HWUI `HwuiVectorScene::decode`.
///
/// # Safety
/// `host` and `out_len` must be valid; `out_ptr..out_ptr+out_cap` must be writable when `out_cap > 0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn exact_sdui_widget_lower_chart(
    host: *mut ExactSduiHost,
    arena_id: u32,
    chart_idx: u32,
    viewport_w: f32,
    viewport_h: f32,
    out_ptr: *mut u8,
    out_cap: usize,
    out_len: *mut usize,
) -> i32 {
    let (Some(h), Some(out_len_ref)) = (unsafe { host.as_ref() }, unsafe { out_len.as_mut() })
    else {
        return SDUI_ERR_INVALID_ARG;
    };
    let Some(region) = h.widgets.get(&arena_id) else {
        return SDUI_ERR_INVALID_ARG;
    };
    let charts = match region.lower_charts(viewport_w, viewport_h) {
        Ok(c) => c,
        Err(e) => return wire_err_code(e),
    };
    let Some(chart) = charts.get(chart_idx as usize) else {
        return SDUI_ERR_INVALID_ARG;
    };
    *out_len_ref = chart.wire.len();
    if chart.wire.len() > out_cap {
        return SDUI_ERR_BUFFER_TOO_SMALL;
    }
    if !chart.wire.is_empty() {
        if out_ptr.is_null() {
            return SDUI_ERR_INVALID_ARG;
        }
        unsafe { std::ptr::copy_nonoverlapping(chart.wire.as_ptr(), out_ptr, chart.wire.len()) };
    }
    SDUI_OK
}

/// Deliver a `FirstParty` (`X3RS`) skeleton or slot-delta frame into `arena_id`.
/// Refuses `Sandboxed` (`X3WD`) frames with `SDUI_ERR_PROFILE_MISMATCH`.
///
/// # Safety
/// `host` must be valid; `frame_ptr..frame_ptr+frame_len` must be readable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn exact_sdui_deliver_x3rs_frame(
    host: *mut ExactSduiHost,
    arena_id: u32,
    stream_id: u64,
    frame_ptr: *const u8,
    frame_len: usize,
) -> i32 {
    let Some(h) = (unsafe { host.as_mut() }) else {
        return SDUI_ERR_INVALID_ARG;
    };
    let Some(frame) = (unsafe { read_bytes(frame_ptr, frame_len) }) else {
        return SDUI_ERR_INVALID_ARG;
    };
    let digest = h.envelope_digest;
    let comps = h.registered_components.clone();
    let actions = h.allowed_actions.clone();
    let remote = h
        .remotes
        .entry(arena_id)
        .or_insert_with(|| RemoteRegion::new(SubArenaId(arena_id), digest, comps, actions));
    match remote.deliver_frame(&mut h.host.session, &mut h.host.arenas, stream_id, frame) {
        Ok(texts) => {
            let scene = remote.projected.clone();
            h.record_projection(arena_id, &texts, &scene);
            SDUI_OK
        }
        Err(e) => wire_err_code(e),
    }
}

/// Decode and apply a bounded finite length-prefixed `[u32_le len][frame]` `X3RS` stream into `arena_id`.
///
/// # Safety
/// `host` must be valid; `stream_ptr..stream_ptr+stream_len` must be readable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn exact_sdui_deliver_x3rs_stream(
    host: *mut ExactSduiHost,
    arena_id: u32,
    stream_id: u64,
    stream_ptr: *const u8,
    stream_len: usize,
) -> i32 {
    let Some(h) = (unsafe { host.as_mut() }) else {
        return SDUI_ERR_INVALID_ARG;
    };
    let Some(stream) = (unsafe { read_bytes(stream_ptr, stream_len) }) else {
        return SDUI_ERR_INVALID_ARG;
    };
    let digest = h.envelope_digest;
    let comps = h.registered_components.clone();
    let actions = h.allowed_actions.clone();
    let remote = h
        .remotes
        .entry(arena_id)
        .or_insert_with(|| RemoteRegion::new(SubArenaId(arena_id), digest, comps, actions));
    match remote.feed_stream_bytes(&mut h.host.session, &mut h.host.arenas, stream_id, stream) {
        Ok(texts) => {
            let scene = remote.projected.clone();
            h.record_projection(arena_id, &texts, &scene);
            SDUI_OK
        }
        Err(e) => wire_err_code(e),
    }
}

/// Mutate numeric local state inside a mounted Client `ComponentDef` island (survives X3RS refreshes).
///
/// # Safety
/// `host` and UTF-8 string pointers must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn exact_sdui_remote_set_island_number(
    host: *mut ExactSduiHost,
    arena_id: u32,
    comp_ptr: *const u8,
    comp_len: usize,
    slot_ptr: *const u8,
    slot_len: usize,
    key_ptr: *const u8,
    key_len: usize,
    value: f64,
) -> i32 {
    let Some(h) = (unsafe { host.as_mut() }) else {
        return SDUI_ERR_INVALID_ARG;
    };
    let (Some(comp), Some(slot), Some(key)) = (
        unsafe { read_str(comp_ptr, comp_len) },
        unsafe { read_str(slot_ptr, slot_len) },
        unsafe { read_str(key_ptr, key_len) },
    ) else {
        return SDUI_ERR_INVALID_ARG;
    };
    let Some(remote) = h.remotes.get_mut(&arena_id) else {
        return SDUI_ERR_INVALID_ARG;
    };
    match remote.set_island_local_state(comp, slot, key, ScalarValue::Number(value)) {
        Ok(()) => SDUI_OK,
        Err(e) => wire_err_code(e),
    }
}

/// Read numeric local state from a mounted Client `ComponentDef` island.
///
/// # Safety
/// `host`, string pointers, and `out_value` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn exact_sdui_remote_get_island_number(
    host: *const ExactSduiHost,
    arena_id: u32,
    comp_ptr: *const u8,
    comp_len: usize,
    slot_ptr: *const u8,
    slot_len: usize,
    key_ptr: *const u8,
    key_len: usize,
    out_value: *mut f64,
) -> i32 {
    let (Some(h), Some(out)) = (unsafe { host.as_ref() }, unsafe { out_value.as_mut() }) else {
        return SDUI_ERR_INVALID_ARG;
    };
    let (Some(comp), Some(slot), Some(key)) = (
        unsafe { read_str(comp_ptr, comp_len) },
        unsafe { read_str(slot_ptr, slot_len) },
        unsafe { read_str(key_ptr, key_len) },
    ) else {
        return SDUI_ERR_INVALID_ARG;
    };
    let Some(remote) = h.remotes.get(&arena_id) else {
        return SDUI_ERR_INVALID_ARG;
    };
    let Some(inst) = remote.islands.get(&(comp.to_owned(), slot.to_owned())) else {
        return SDUI_ERR_INVALID_DATA;
    };
    match inst.local_state.get(key) {
        Some(ScalarValue::Number(v)) => {
            *out = *v;
            SDUI_OK
        }
        _ => SDUI_ERR_INVALID_DATA,
    }
}

/// Open the single ephemeral Tier 2b hardened webview detent sheet (`0` live WebViews in chat rows).
///
/// # Safety
/// `host` and `id_ptr..id_ptr+id_len` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn exact_sdui_open_artifact_sheet(
    host: *mut ExactSduiHost,
    id_ptr: *const u8,
    id_len: usize,
    large_detent: bool,
) -> i32 {
    let Some(h) = (unsafe { host.as_mut() }) else {
        return SDUI_ERR_INVALID_ARG;
    };
    let Some(id) = (unsafe { read_str(id_ptr, id_len) }) else {
        return SDUI_ERR_INVALID_ARG;
    };
    let detent = if large_detent {
        SheetDetent::Large
    } else {
        SheetDetent::Medium
    };
    h.artifact_ctl.open_detent_sheet(id, detent);
    SDUI_OK
}

/// Dismiss the active Tier 2b artifact sheet, releasing the ephemeral WebView process.
///
/// # Safety
/// `host` must be a valid `ExactSduiHost` pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn exact_sdui_dismiss_artifact_sheet(host: *mut ExactSduiHost) -> i32 {
    let Some(h) = (unsafe { host.as_mut() }) else {
        return SDUI_ERR_INVALID_ARG;
    };
    h.artifact_ctl.dismiss_sheet();
    SDUI_OK
}

/// Copy the latest UTF-8 JSON array of projected visible texts into caller-owned buffer.
///
/// # Safety
/// `host` and `out_len` must be valid; `out_ptr..out_ptr+out_cap` must be writable when `out_cap > 0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn exact_sdui_copy_last_texts_json(
    host: *const ExactSduiHost,
    out_ptr: *mut u8,
    out_cap: usize,
    out_len: *mut usize,
) -> i32 {
    let (Some(h), Some(len_ref)) = (unsafe { host.as_ref() }, unsafe { out_len.as_mut() }) else {
        return SDUI_ERR_INVALID_ARG;
    };
    *len_ref = h.last_texts_json.len();
    if h.last_texts_json.len() > out_cap {
        return SDUI_ERR_BUFFER_TOO_SMALL;
    }
    if !h.last_texts_json.is_empty() {
        if out_ptr.is_null() {
            return SDUI_ERR_INVALID_ARG;
        }
        unsafe {
            std::ptr::copy_nonoverlapping(
                h.last_texts_json.as_ptr(),
                out_ptr,
                h.last_texts_json.len(),
            );
        }
    }
    SDUI_OK
}

/// Copy the latest UTF-8 JSON `ProjectedScene` tree (real `CoreSession` slots, tags, labels,
/// values, slider bounds, bound cells, islands, charts, and actions) into caller-owned buffer.
///
/// # Safety
/// `host` and `out_len` must be valid; `out_ptr..out_ptr+out_cap` must be writable when `out_cap > 0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn exact_sdui_copy_projected_scene_json(
    host: *const ExactSduiHost,
    out_ptr: *mut u8,
    out_cap: usize,
    out_len: *mut usize,
) -> i32 {
    let (Some(h), Some(len_ref)) = (unsafe { host.as_ref() }, unsafe { out_len.as_mut() }) else {
        return SDUI_ERR_INVALID_ARG;
    };
    let bytes = h
        .last_arena_id
        .and_then(|id| {
            h.projected_scenes
                .get(&id)
                .map(|(cur, _)| cur.to_json_bytes())
        })
        .unwrap_or_else(|| b"{}".to_vec());
    *len_ref = bytes.len();
    if bytes.len() > out_cap {
        return SDUI_ERR_BUFFER_TOO_SMALL;
    }
    if !bytes.is_empty() {
        if out_ptr.is_null() {
            return SDUI_ERR_INVALID_ARG;
        }
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), out_ptr, bytes.len());
        }
    }
    SDUI_OK
}

/// Copy the UTF-8 JSON `ProjectedScene` tree for a specific `arena_id` without cross-arena clobbering
/// (`LLP 1219.002` D1).
///
/// # Safety
/// `host` and `out_len` must be valid; `out_ptr..out_ptr+out_cap` must be writable when `out_cap > 0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn exact_sdui_copy_arena_projected_scene_json(
    host: *const ExactSduiHost,
    arena_id: u32,
    out_ptr: *mut u8,
    out_cap: usize,
    out_len: *mut usize,
) -> i32 {
    let (Some(h), Some(len_ref)) = (unsafe { host.as_ref() }, unsafe { out_len.as_mut() }) else {
        return SDUI_ERR_INVALID_ARG;
    };
    let Some((cur, _)) = h.projected_scenes.get(&arena_id) else {
        return SDUI_ERR_INVALID_ARG;
    };
    let bytes = cur.to_json_bytes();
    *len_ref = bytes.len();
    if bytes.len() > out_cap {
        return SDUI_ERR_BUFFER_TOO_SMALL;
    }
    if !bytes.is_empty() {
        if out_ptr.is_null() {
            return SDUI_ERR_INVALID_ARG;
        }
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), out_ptr, bytes.len());
        }
    }
    SDUI_OK
}

/// Copy compact binary `PRJ1` projection bytes for `arena_id` (`LLP 1220.000` D1).
/// When `since_revision` matches the arena's previous revision with identical topology, emits a
/// compact `Delta` (`frame_kind = 2`) carrying only changed nodes; otherwise emits `Full` (`1`).
///
/// # Safety
/// `host` and `out_len` must be valid; `out_ptr..out_ptr+out_cap` must be writable when `out_cap > 0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn exact_sdui_copy_arena_projected_scene_bin(
    host: *const ExactSduiHost,
    arena_id: u32,
    since_revision: u32,
    out_ptr: *mut u8,
    out_cap: usize,
    out_len: *mut usize,
) -> i32 {
    let (Some(h), Some(len_ref)) = (unsafe { host.as_ref() }, unsafe { out_len.as_mut() }) else {
        return SDUI_ERR_INVALID_ARG;
    };
    let Some((cur, prev)) = h.projected_scenes.get(&arena_id) else {
        return SDUI_ERR_INVALID_ARG;
    };
    let bytes = cur.to_prj1_bytes(prev.as_ref(), since_revision);
    *len_ref = bytes.len();
    if bytes.len() > out_cap {
        return SDUI_ERR_BUFFER_TOO_SMALL;
    }
    if !bytes.is_empty() {
        if out_ptr.is_null() {
            return SDUI_ERR_INVALID_ARG;
        }
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), out_ptr, bytes.len());
        }
    }
    SDUI_OK
}
