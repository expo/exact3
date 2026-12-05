//! C ABI bridge for `WorldView.swift` (`apple/world/include/exact_world.h`, LLP 1187.000, LLP 1210.006 D2).
//!
//! Zero process-global mutable state (P12) and zero hardcoded `BridgeWorld`: every
//! mounted handle resolves its game from an externally supplied [`Registered`] table
//! and runs directly on [`exact_game_mount::Mount`].

use crate::{
    AppleEvent, AppleMount, AppleWindow, PointerPhase, Registered, ViewFacts, WorldAnchor,
    WorldHaptic, MAX_RECORD_BYTES,
};
use std::ffi::c_void;
use std::slice;
use std::sync::Arc;

type WakeFn = Option<extern "C" fn(usize)>;

struct WakeCallback {
    context: usize,
    signal: WakeFn,
    release: WakeFn,
}

impl WakeCallback {
    fn fire(&self) {
        if let Some(f) = self.signal {
            f(self.context);
        }
    }
}

impl Drop for WakeCallback {
    fn drop(&mut self) {
        if let Some(f) = self.release {
            f(self.context);
        }
    }
}

/// Opaque handle returned by [`exact_world_mount`] / [`mount_registered`] and
/// freed by [`exact_world_close`].
pub struct ExactWorldHandle {
    mount: AppleMount,
    _wake: Arc<WakeCallback>,
}

fn decode_utf8<'a>(ptr: *const u8, len: usize) -> Option<&'a str> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: Caller passes a valid UTF-8 byte buffer of length `len` for the call duration.
    let bytes = unsafe { slice::from_raw_parts(ptr, len) };
    std::str::from_utf8(bytes).ok()
}

/// Mounts a world surface resolved from `registry` onto `metal_layer` and returns
/// an owned C ABI [`ExactWorldHandle`] (null if `surface_name` is not registered).
///
/// # Safety
/// `surface_name` must point to `surface_name_len` valid UTF-8 bytes.
/// `metal_layer`, if non-null, must point to a live `CAMetalLayer` on main.
/// `wake_signal` and `wake_release`, if non-null, must be thread-safe C callbacks.
#[allow(clippy::too_many_arguments)]
pub unsafe fn mount_registered(
    registry: &[Registered<AppleEvent>],
    surface_name: *const u8,
    surface_name_len: usize,
    metal_layer: *mut c_void,
    width_px: u32,
    height_px: u32,
    scale: f32,
    wake_context: usize,
    wake_signal: WakeFn,
    wake_release: WakeFn,
) -> *mut ExactWorldHandle {
    let wake = Arc::new(WakeCallback {
        context: wake_context,
        signal: wake_signal,
        release: wake_release,
    });
    let Some(name) = decode_utf8(surface_name, surface_name_len) else {
        return std::ptr::null_mut();
    };
    let wake_for_mount = wake.clone();
    let wake_fn: Arc<dyn Fn() + Send + Sync> = Arc::new(move || wake_for_mount.fire());
    let pixels = [width_px.max(1), height_px.max(1)];
    let scale = scale.max(1.0);
    let facts = ViewFacts {
        points: [pixels[0] as f32 / scale, pixels[1] as f32 / scale],
        scale,
        safe: [0.0; 4],
    };

    #[cfg(target_vendor = "apple")]
    let window = {
        let host_layer = if !metal_layer.is_null() {
            objc2::MainThreadMarker::new().and_then(|main| {
                // SAFETY: `WorldView.swift` passes an unretained live `CAMetalLayer` pointer on main.
                let layer = unsafe { &*(metal_layer as *const objc2_quartz_core::CAMetalLayer) };
                exact_gpu_metal::HostLayer::new(layer, main).ok()
            })
        } else {
            None
        };
        AppleWindow { host_layer }
    };
    #[cfg(not(target_vendor = "apple"))]
    let window = {
        let _ = metal_layer;
        AppleWindow::default()
    };

    let Ok(mount) = AppleMount::open_registered(registry, name, "", facts, window, wake_fn) else {
        return std::ptr::null_mut();
    };
    let handle = Box::new(ExactWorldHandle { mount, _wake: wake });
    Box::into_raw(handle)
}

/// Mounts a world surface onto `metal_layer` from the empty default registry when
/// no external game crate supplies a `Registered<AppleEvent>` table (`exact_world.h`).
/// Returns null if no external game is registered for `surface_name` (LLP 1210.006 D2).
///
/// # Safety
/// `surface_name` must point to `surface_name_len` valid UTF-8 bytes.
/// `wake_signal` and `wake_release`, if non-null, must be thread-safe C callbacks.
#[no_mangle]
pub unsafe extern "C" fn exact_world_mount(
    surface_name: *const u8,
    surface_name_len: usize,
    metal_layer: *mut c_void,
    width_px: u32,
    height_px: u32,
    scale: f32,
    wake_context: usize,
    wake_signal: WakeFn,
    wake_release: WakeFn,
) -> *mut ExactWorldHandle {
    // SAFETY: Forwards validated pointers to `mount_registered` with an empty table.
    unsafe {
        mount_registered(
            &[],
            surface_name,
            surface_name_len,
            metal_layer,
            width_px,
            height_px,
            scale,
            wake_context,
            wake_signal,
            wake_release,
        )
    }
}

/// Updates the world's drawable size and backing scale.
///
/// # Safety
/// `handle` must be null or a live pointer returned by [`exact_world_mount`] / [`mount_registered`].
#[no_mangle]
pub unsafe extern "C" fn exact_world_resize(
    handle: *mut ExactWorldHandle,
    width_px: u32,
    height_px: u32,
    scale: f32,
) {
    let Some(h) = (unsafe { handle.as_mut() }) else {
        return;
    };
    h.mount
        .resize([width_px.max(1), height_px.max(1)], scale.max(1.0));
}

/// Forwards a monotonic-timestamp touch/pointer event to the world thread.
///
/// # Safety
/// `handle` must be null or a live pointer returned by [`exact_world_mount`] / [`mount_registered`].
#[no_mangle]
pub unsafe extern "C" fn exact_world_pointer(
    handle: *mut ExactWorldHandle,
    phase: u8,
    x: f64,
    y: f64,
    timestamp_s: f64,
) {
    let Some(h) = (unsafe { handle.as_mut() }) else {
        return;
    };
    let phase = match phase {
        0 => PointerPhase::Down,
        1 => PointerPhase::Move,
        2 => PointerPhase::Up,
        _ => PointerPhase::Cancel,
    };
    h.mount.pointer(phase, [x, y], timestamp_s);
}

/// Forwards a hardware key press/release to the world thread.
///
/// # Safety
/// `handle` must be null or live; `code` must point to `code_len` UTF-8 bytes.
#[no_mangle]
pub unsafe extern "C" fn exact_world_key(
    handle: *mut ExactWorldHandle,
    code: *const u8,
    code_len: usize,
    down: bool,
    timestamp_s: f64,
) {
    let Some(h) = (unsafe { handle.as_mut() }) else {
        return;
    };
    let Some(name) = decode_utf8(code, code_len) else {
        return;
    };
    h.mount.action(name, down, timestamp_s);
}

/// Releases a Contract `postMessage(text, surface)` command to the world thread.
///
/// # Safety
/// `handle` must be null or live; `text` must point to `text_len` UTF-8 bytes.
#[no_mangle]
pub unsafe extern "C" fn exact_world_post_message(
    handle: *mut ExactWorldHandle,
    text: *const u8,
    text_len: usize,
) -> bool {
    let Some(h) = (unsafe { handle.as_mut() }) else {
        return false;
    };
    let Some(msg) = decode_utf8(text, text_len) else {
        return false;
    };
    h.mount.post_message(msg).is_ok()
}

/// Copies the newest coalesced `exactSurface` JSON record into `out_buf` and
/// returns the UTF-8 byte length written (0 if no fresher record is waiting or
/// if `out_cap` is too small).
///
/// # Safety
/// `handle` must be null or live; `out_buf` must be writable for `out_cap` bytes.
#[no_mangle]
pub unsafe extern "C" fn exact_world_take_record(
    handle: *mut ExactWorldHandle,
    out_buf: *mut u8,
    out_cap: usize,
) -> usize {
    let Some(h) = (unsafe { handle.as_mut() }) else {
        return 0;
    };
    if out_buf.is_null() || out_cap == 0 {
        return 0;
    }
    let Some(json) = h.mount.take_record() else {
        return 0;
    };
    let bytes = json.as_bytes();
    if bytes.len() > out_cap || bytes.len() > MAX_RECORD_BYTES {
        return 0;
    }
    // SAFETY: Caller guarantees `out_buf` is valid for `out_cap >= bytes.len()` bytes.
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), out_buf, bytes.len());
    }
    bytes.len()
}

/// Copies the newest coalesced projected 3D anchors into `out_buf` and returns
/// the number of anchors written (0 if no fresher anchor set is waiting).
///
/// # Safety
/// `handle` must be null or live; `out_buf` must be writable for `out_cap` elements.
#[no_mangle]
pub unsafe extern "C" fn exact_world_take_anchors(
    handle: *mut ExactWorldHandle,
    out_buf: *mut WorldAnchor,
    out_cap: usize,
) -> usize {
    let Some(h) = (unsafe { handle.as_ref() }) else {
        return 0;
    };
    if out_buf.is_null() || out_cap == 0 {
        return 0;
    }
    let Some(anchors) = h.mount.take_anchors() else {
        return 0;
    };
    let count = anchors.len().min(out_cap);
    // SAFETY: Caller guarantees `out_buf` is writable for `out_cap >= count` elements.
    unsafe {
        std::ptr::copy_nonoverlapping(anchors.as_ptr(), out_buf, count);
    }
    count
}

/// Drains queued haptic cues into `out_buf` and returns the number written.
///
/// # Safety
/// `handle` must be null or live; `out_buf` must be writable for `out_cap` elements.
#[no_mangle]
pub unsafe extern "C" fn exact_world_take_haptics(
    handle: *mut ExactWorldHandle,
    out_buf: *mut WorldHaptic,
    out_cap: usize,
) -> usize {
    let Some(h) = (unsafe { handle.as_ref() }) else {
        return 0;
    };
    if out_buf.is_null() || out_cap == 0 {
        return 0;
    }
    let haptics = h.mount.take_haptics();
    let count = haptics.len().min(out_cap);
    // SAFETY: Caller guarantees `out_buf` is writable for `out_cap >= count` elements.
    unsafe {
        std::ptr::copy_nonoverlapping(haptics.as_ptr(), out_buf, count);
    }
    count
}

/// Returns the cumulative number of frames presented while visible.
///
/// # Safety
/// `handle` must be null or a live pointer returned by [`exact_world_mount`] / [`mount_registered`].
#[no_mangle]
pub unsafe extern "C" fn exact_world_frame_count(handle: *mut ExactWorldHandle) -> u64 {
    unsafe { handle.as_ref() }
        .map(|h| h.mount.frame_count())
        .unwrap_or(0)
}

/// Sets view visibility (`didMoveToWindow`).
///
/// # Safety
/// `handle` must be null or a live pointer returned by [`exact_world_mount`] / [`mount_registered`].
#[no_mangle]
pub unsafe extern "C" fn exact_world_set_visible(handle: *mut ExactWorldHandle, visible: bool) {
    if let Some(h) = unsafe { handle.as_mut() } {
        h.mount.set_visible(visible);
    }
}

/// Sets lifecycle suspension (`willResignActive` / `didBecomeActive`).
///
/// # Safety
/// `handle` must be null or a live pointer returned by [`exact_world_mount`] / [`mount_registered`].
#[no_mangle]
pub unsafe extern "C" fn exact_world_set_suspended(handle: *mut ExactWorldHandle, suspended: bool) {
    if let Some(h) = unsafe { handle.as_mut() } {
        h.mount.set_suspended(suspended);
    }
}

/// Stops and joins the world thread and releases the handle and wake context.
///
/// # Safety
/// `handle` must be null or a pointer returned by [`exact_world_mount`] / [`mount_registered`]
/// that has not already been closed.
#[no_mangle]
pub unsafe extern "C" fn exact_world_close(handle: *mut ExactWorldHandle) {
    if handle.is_null() {
        return;
    }
    // SAFETY: Ownership transfers back from the host to Rust exactly once.
    let boxed = unsafe { Box::from_raw(handle) };
    boxed.mount.close();
}
