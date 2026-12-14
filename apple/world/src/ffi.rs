//! C ABI bridge for `WorldView.swift` (`apple/world/include/exact_world.h`, LLP 1187.000,
//! LLP 1225.004 D2-D3).
//!
//! Zero process-global state: every handle is heap-allocated and owned exclusively
//! by the mounting `WorldView` until `exact_world_close` reclaims it. All frame
//! execution runs through `exact-game-mount` + `exact-game-host` + `HostLayer`.
//! No call here waits for the frame thread. `exact_world_mount` is defined by
//! the app's world table ([`crate::world_table`]) over [`mount_c`].

use crate::host::Status;
use crate::{WorldAnchor, WorldHaptic, WorldRow, WorldSession, MAX_RECORD_BYTES};
use exact_game_core::PointerPhase;
use exact_game_host::{Level, ViewFacts};
use std::ffi::c_void;
use std::path::Path;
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

enum HandleInner {
    Live {
        session: WorldSession,
        #[cfg(target_vendor = "apple")]
        host_layer: Option<exact_gpu_metal::HostLayer>,
        /// Retains the host wake source until `exact_world_close` so a terminal frame-thread
        /// refusal never cancels the wake before the main queue drains it (`Wave 6d B6`).
        _wake: Arc<WakeCallback>,
    },
    Ended {
        status: Status,
        _wake: Arc<WakeCallback>,
    },
}

/// Opaque handle returned by `exact_world_mount` and freed by [`exact_world_close`].
pub struct ExactWorldHandle {
    inner: HandleInner,
}

impl ExactWorldHandle {
    fn ended(reason: impl Into<String>, wake: Arc<WakeCallback>) -> *mut Self {
        Box::into_raw(Box::new(Self {
            inner: HandleInner::Ended {
                status: Status::ended_refused(reason.into()),
                _wake: wake,
            },
        }))
    }

    fn live_session(&self) -> Option<&WorldSession> {
        match &self.inner {
            HandleInner::Live { session, .. } => Some(session),
            HandleInner::Ended { .. } => None,
        }
    }
}

/// Borrows a caller-owned UTF-8 byte buffer strictly for the scope of `f`,
/// preventing any caller from fabricating an escaping or `'static` reference
/// (LLP 1225.004 D3).
unsafe fn with_utf8<R>(ptr: *const u8, len: usize, f: impl FnOnce(&str) -> R) -> Option<R> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: Caller guarantees `ptr` is valid for `len` bytes for this FFI call.
    let bytes = unsafe { slice::from_raw_parts(ptr, len) };
    let text = std::str::from_utf8(bytes).ok()?;
    Some(f(text))
}

/// Maps USB HID Keyboard/Keypad usage page `0x07` (`UIKeyboardHIDUsage.rawValue`)
/// to canonical W3C `KeyboardEvent.code` names consumed by `game/input`
/// (LLP 1225.004 D2).
pub fn hid_usage_to_w3c_code(usage: u32) -> Option<&'static str> {
    match usage {
        0x04 => Some("KeyA"),
        0x05 => Some("KeyB"),
        0x06 => Some("KeyC"),
        0x07 => Some("KeyD"),
        0x08 => Some("KeyE"),
        0x09 => Some("KeyF"),
        0x0A => Some("KeyG"),
        0x0B => Some("KeyH"),
        0x0C => Some("KeyI"),
        0x0D => Some("KeyJ"),
        0x0E => Some("KeyK"),
        0x0F => Some("KeyL"),
        0x10 => Some("KeyM"),
        0x11 => Some("KeyN"),
        0x12 => Some("KeyO"),
        0x13 => Some("KeyP"),
        0x14 => Some("KeyQ"),
        0x15 => Some("KeyR"),
        0x16 => Some("KeyS"),
        0x17 => Some("KeyT"),
        0x18 => Some("KeyU"),
        0x19 => Some("KeyV"),
        0x1A => Some("KeyW"),
        0x1B => Some("KeyX"),
        0x1C => Some("KeyY"),
        0x1D => Some("KeyZ"),
        0x1E => Some("Digit1"),
        0x1F => Some("Digit2"),
        0x20 => Some("Digit3"),
        0x21 => Some("Digit4"),
        0x22 => Some("Digit5"),
        0x23 => Some("Digit6"),
        0x24 => Some("Digit7"),
        0x25 => Some("Digit8"),
        0x26 => Some("Digit9"),
        0x27 => Some("Digit0"),
        0x28 => Some("Enter"),
        0x29 => Some("Escape"),
        0x2A => Some("Backspace"),
        0x2B => Some("Tab"),
        0x2C => Some("Space"),
        0x2D => Some("Minus"),
        0x2E => Some("Equal"),
        0x2F => Some("BracketLeft"),
        0x30 => Some("BracketRight"),
        0x31 => Some("Backslash"),
        0x33 => Some("Semicolon"),
        0x34 => Some("Quote"),
        0x35 => Some("Backquote"),
        0x36 => Some("Comma"),
        0x37 => Some("Period"),
        0x38 => Some("Slash"),
        0x4F => Some("ArrowRight"),
        0x50 => Some("ArrowLeft"),
        0x51 => Some("ArrowDown"),
        0x52 => Some("ArrowUp"),
        0xE0 => Some("ControlLeft"),
        0xE1 => Some("ShiftLeft"),
        0xE2 => Some("AltLeft"),
        0xE3 => Some("MetaLeft"),
        0xE4 => Some("ControlRight"),
        0xE5 => Some("ShiftRight"),
        0xE6 => Some("AltRight"),
        0xE7 => Some("MetaRight"),
        _ => None,
    }
}

fn pressure_level(code: u8) -> Option<Level> {
    match code {
        0 => Some(Level::Nominal),
        1 => Some(Level::Fair),
        2 => Some(Level::Serious),
        3 => Some(Level::Critical),
        _ => None,
    }
}

/// The pixels the layer is given and the facts the world is sent, from one
/// rule: each side clamped to 1..=8,192 and taken through `ViewFacts::pixels`.
fn layer_facts(width_px: u32, height_px: u32, scale: f32) -> Option<([u32; 2], ViewFacts)> {
    let facts = crate::view_facts([width_px, height_px], scale);
    facts.pixels().ok().map(|pixels| (pixels, facts))
}

/// `exact_world_mount` over `registry`, the app's world table: mounts the world
/// `WorldView` names onto `metal_layer` and returns its owned handle. On any
/// synchronous mount refusal, returns a non-null ended handle carrying the
/// exact refusal diagnostic readable via [`exact_world_ended`] +
/// [`exact_world_take_refusal`] and freed via [`exact_world_close`]
/// (LLP 1225.004 D3).
///
/// # Safety
/// `surface_name` must point to `surface_name_len` valid UTF-8 bytes;
/// `save_dir` must be null or point to `save_dir_len` bytes. `metal_layer`
/// must be null or a live `CAMetalLayer`, passed on the main thread.
/// `wake_signal` and `wake_release`, if non-null, must be thread-safe C callbacks.
#[allow(clippy::too_many_arguments)]
pub unsafe fn mount_c(
    registry: &[WorldRow],
    surface_name: *const u8,
    surface_name_len: usize,
    save_dir: *const u8,
    save_dir_len: usize,
    metal_layer: *mut c_void,
    pixels: [u32; 2],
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
    // Decode UTF-8 strictly scoped to this call; never escape borrowed slices.
    let name_owned = unsafe { with_utf8(surface_name, surface_name_len, str::to_owned) };
    let Some(name_owned) = name_owned else {
        return ExactWorldHandle::ended("world surface name is null or not valid UTF-8", wake);
    };
    let dir_owned = if save_dir.is_null() {
        None
    } else {
        match unsafe { with_utf8(save_dir, save_dir_len, |s| Path::new(s).to_path_buf()) } {
            Some(dir) => Some(dir),
            None => {
                return ExactWorldHandle::ended("world save directory is not valid UTF-8", wake);
            }
        }
    };
    // SAFETY: The caller's guarantees are passed on unchanged.
    unsafe {
        mount_with(
            registry,
            Some(name_owned.as_str()),
            dir_owned.as_deref(),
            metal_layer,
            pixels,
            scale,
            wake,
        )
    }
}

/// [`mount_c`] with the name and the directory decoded. The wake's release
/// runs once when the returned handle is closed via [`exact_world_close`].
///
/// # Safety
/// As [`mount_c`] for `metal_layer` and the callbacks.
#[allow(clippy::too_many_arguments)]
pub unsafe fn mount_in(
    registry: &[WorldRow],
    name: Option<&str>,
    save_dir: Option<&Path>,
    metal_layer: *mut c_void,
    pixels: [u32; 2],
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
    // SAFETY: The caller's guarantees are passed on unchanged.
    unsafe { mount_with(registry, name, save_dir, metal_layer, pixels, scale, wake) }
}

unsafe fn mount_with(
    registry: &[WorldRow],
    name: Option<&str>,
    save_dir: Option<&Path>,
    metal_layer: *mut c_void,
    pixels: [u32; 2],
    scale: f32,
    wake: Arc<WakeCallback>,
) -> *mut ExactWorldHandle {
    let Some(surface_name) = name else {
        return ExactWorldHandle::ended("world surface name is missing", wake);
    };
    let Some(row) = registry.iter().find(|row| row.surface == surface_name) else {
        return ExactWorldHandle::ended(
            format!("the world table names no surface \"{surface_name}\""),
            wake,
        );
    };
    #[allow(unused_variables)]
    let Some((pixels, facts)) = layer_facts(pixels[0], pixels[1], scale) else {
        return ExactWorldHandle::ended("invalid world drawable size or scale", wake);
    };
    let wake_for_cb = Arc::clone(&wake);
    let wake_fn: Arc<dyn Fn() + Send + Sync> = Arc::new(move || wake_for_cb.fire());
    let store = save_dir.map(Path::to_path_buf);

    #[cfg(target_vendor = "apple")]
    if !metal_layer.is_null() {
        let Some(main) = objc2::MainThreadMarker::new() else {
            return ExactWorldHandle::ended(
                "CAMetalLayer must be mounted on the main thread",
                wake,
            );
        };
        // SAFETY: `WorldView.swift` passes an unretained live `CAMetalLayer` pointer on main.
        let layer = unsafe { &*(metal_layer as *const objc2_quartz_core::CAMetalLayer) };
        let host = match exact_gpu_metal::HostLayer::new(layer, main) {
            Ok(host) => host,
            Err(why) => {
                return ExactWorldHandle::ended(
                    format!("Metal host layer setup failed: {why}"),
                    wake,
                );
            }
        };
        let window = crate::AppleWindow::Host(host.clone());
        let started = host
            .set_pixel_size(pixels, main)
            .and_then(|()| WorldSession::start_row(row, window, facts, wake_fn, store));
        return match started {
            Ok(session) => Box::into_raw(Box::new(ExactWorldHandle {
                inner: HandleInner::Live {
                    session,
                    host_layer: Some(host),
                    _wake: wake,
                },
            })),
            Err(why) => {
                let _ = host.release();
                ExactWorldHandle::ended(why, wake)
            }
        };
    }
    #[cfg(not(target_vendor = "apple"))]
    if !metal_layer.is_null() {
        return ExactWorldHandle::ended(
            "CAMetalLayer pointer is unsupported on non-Apple targets",
            wake,
        );
    }
    // With no layer only a headless host can mount; a build without one refuses.
    match WorldSession::start_row(row, crate::AppleWindow::Headless, facts, wake_fn, store) {
        Ok(session) => Box::into_raw(Box::new(ExactWorldHandle {
            inner: HandleInner::Live {
                session,
                #[cfg(target_vendor = "apple")]
                host_layer: None,
                _wake: wake,
            },
        })),
        Err(why) => ExactWorldHandle::ended(why, wake),
    }
}

/// Updates the world's drawable size and backing scale while preserving safe-area insets.
///
/// # Safety
/// `handle` must be null or a live pointer returned by `exact_world_mount`.
#[no_mangle]
pub unsafe extern "C" fn exact_world_resize(
    handle: *mut ExactWorldHandle,
    width_px: u32,
    height_px: u32,
    scale: f32,
) {
    let Some(h) = (unsafe { handle.as_ref() }) else {
        return;
    };
    let HandleInner::Live {
        session,
        #[cfg(target_vendor = "apple")]
        host_layer,
        ..
    } = &h.inner
    else {
        return;
    };
    let Some((pixels, _)) = layer_facts(width_px, height_px, scale) else {
        return;
    };
    #[cfg(target_vendor = "apple")]
    if let Some(ref layer) = host_layer {
        let Some(main) = objc2::MainThreadMarker::new() else {
            return;
        };
        if layer.set_pixel_size(pixels, main).is_err() {
            return;
        }
    }
    session.resize(pixels, scale);
}

/// Updates safe-area insets `[top, right, bottom, left]` in points without
/// requiring a bounds or scale change (LLP 1225.004 D2).
///
/// # Safety
/// `handle` must be null or a live pointer returned by `exact_world_mount`.
#[no_mangle]
pub unsafe extern "C" fn exact_world_set_safe_area(
    handle: *mut ExactWorldHandle,
    top: f32,
    right: f32,
    bottom: f32,
    left: f32,
) {
    let Some(session) = (unsafe { handle.as_ref() }).and_then(ExactWorldHandle::live_session)
    else {
        return;
    };
    session.set_safe_area([top, right, bottom, left]);
}

/// Forwards a monotonic-timestamp touch/pointer event to the world thread.
///
/// # Safety
/// `handle` must be null or a live pointer returned by `exact_world_mount`.
#[no_mangle]
pub unsafe extern "C" fn exact_world_pointer(
    handle: *mut ExactWorldHandle,
    phase: u8,
    x: f64,
    y: f64,
    timestamp_s: f64,
) {
    let Some(session) = (unsafe { handle.as_ref() }).and_then(ExactWorldHandle::live_session)
    else {
        return;
    };
    let phase = match phase {
        0 => PointerPhase::Down,
        1 => PointerPhase::Move,
        2 => PointerPhase::Up,
        _ => PointerPhase::Cancel,
    };
    session.pointer(phase, [x, y], timestamp_s);
}

/// Enqueues a sample from a logical slot held by one UIKit touch.
/// Returns true only after reserving room for its release or accepting its next sample.
///
/// # Safety
/// `handle` must be null or a live pointer returned by `exact_world_mount`.
#[cfg(exact_game_two_contacts)]
#[no_mangle]
pub unsafe extern "C" fn exact_world_contact(
    handle: *mut ExactWorldHandle,
    slot: u8,
    phase: u8,
    x: f64,
    y: f64,
    timestamp_s: f64,
) -> bool {
    let Some(session) = (unsafe { handle.as_ref() }).and_then(ExactWorldHandle::live_session)
    else {
        return false;
    };
    use exact_game_core::ContactSlot;
    let slot = match slot {
        0 => ContactSlot::First,
        1 => ContactSlot::Second,
        _ => return false,
    };
    let phase = match phase {
        0 => PointerPhase::Down,
        1 => PointerPhase::Move,
        2 => PointerPhase::Up,
        3 => PointerPhase::Cancel,
        _ => return false,
    };
    x.is_finite()
        && y.is_finite()
        && timestamp_s.is_finite()
        && session.contact(slot, phase, [x, y], timestamp_s)
}

/// Forwards a hardware key press/release by W3C code string to the world thread.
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
    let Some(session) = (unsafe { handle.as_ref() }).and_then(ExactWorldHandle::live_session)
    else {
        return;
    };
    let _ = unsafe {
        with_utf8(code, code_len, |name| {
            session.action(name, down, timestamp_s);
        })
    };
}

/// Forwards a hardware key press/release by USB HID usage code (`UIKeyboardHIDUsage`)
/// mapped via [`hid_usage_to_w3c_code`] (LLP 1225.004 D2).
///
/// # Safety
/// `handle` must be null or a live pointer returned by `exact_world_mount`.
#[no_mangle]
pub unsafe extern "C" fn exact_world_key_usage(
    handle: *mut ExactWorldHandle,
    usage: u32,
    down: bool,
    timestamp_s: f64,
) -> bool {
    let Some(session) = (unsafe { handle.as_ref() }).and_then(ExactWorldHandle::live_session)
    else {
        return false;
    };
    let Some(code) = hid_usage_to_w3c_code(usage) else {
        return false;
    };
    session.action(code, down, timestamp_s)
}

/// Publishes the binding decision once the input queue is ready.
///
/// # Safety
/// `handle` must be null or a live handle returned by `exact_world_mount`.
/// `enabled` must be null or point to a writable bool.
#[no_mangle]
pub unsafe extern "C" fn exact_world_gamepad_ready(
    handle: *mut ExactWorldHandle,
    enabled: *mut bool,
) -> bool {
    let Some(session) = (unsafe { handle.as_ref() }).and_then(ExactWorldHandle::live_session)
    else {
        return false;
    };
    let Some(enabled) = (unsafe { enabled.as_mut() }) else {
        return false;
    };
    if !session.ready() {
        return false;
    }
    *enabled = session.wants_gamepad();
    true
}

/// Enqueues one controller's departure, in order with its samples.
///
/// # Safety
/// `handle` must be null or a live handle returned by `exact_world_mount`.
#[no_mangle]
pub unsafe extern "C" fn exact_world_gamepad_left(
    handle: *mut ExactWorldHandle,
    pad: u32,
    timestamp_s: f64,
) -> bool {
    (unsafe { handle.as_ref() })
        .and_then(ExactWorldHandle::live_session)
        .is_some_and(|session| session.gamepad_left(pad, timestamp_s))
}

/// Forwards a gamepad button press/release (`button` in `0..=16`, `LLP 1226.002 D3`).
///
/// # Safety
/// `handle` must be null or a live handle returned by [`exact_world_mount`].
#[no_mangle]
pub unsafe extern "C" fn exact_world_gamepad_button(
    handle: *mut ExactWorldHandle,
    pad: u32,
    button: u8,
    down: bool,
    timestamp_s: f64,
) -> bool {
    let Some(session) = (unsafe { handle.as_ref() }).and_then(ExactWorldHandle::live_session)
    else {
        return false;
    };
    session.gamepad_button(pad, button, down, timestamp_s)
}

/// Forwards a gamepad axis sample (`axis` in `0..=5`, finite value, `LLP 1226.002 D3`).
///
/// # Safety
/// `handle` must be null or a live handle returned by [`exact_world_mount`].
#[no_mangle]
pub unsafe extern "C" fn exact_world_gamepad_axis(
    handle: *mut ExactWorldHandle,
    pad: u32,
    axis: u8,
    value: f32,
    timestamp_s: f64,
) -> bool {
    let Some(session) = (unsafe { handle.as_ref() }).and_then(ExactWorldHandle::live_session)
    else {
        return false;
    };
    session.gamepad_axis(pad, axis, value, timestamp_s)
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
    let Some(session) = (unsafe { handle.as_ref() }).and_then(ExactWorldHandle::live_session)
    else {
        return false;
    };
    unsafe { with_utf8(text, text_len, |msg| session.post_message(msg).is_ok()) }.unwrap_or(false)
}

/// Copies the newest coalesced `exactSurface` JSON record into `out_buf` and
/// returns the UTF-8 byte length written. Returns 0 when none waits or when
/// `out_cap` is too small, preserving any unread record for retry (LLP 1225.004 D3).
///
/// # Safety
/// `handle` must be null or live; `out_buf` must be writable for `out_cap` bytes.
#[no_mangle]
pub unsafe extern "C" fn exact_world_take_record(
    handle: *mut ExactWorldHandle,
    out_buf: *mut u8,
    out_cap: usize,
) -> usize {
    let Some(session) = (unsafe { handle.as_ref() }).and_then(ExactWorldHandle::live_session)
    else {
        return 0;
    };
    if out_buf.is_null() || out_cap == 0 {
        return 0;
    }
    let Some(json) = session.take_record_fit(out_cap) else {
        return 0;
    };
    let bytes = json.as_bytes();
    debug_assert!(bytes.len() <= out_cap && bytes.len() <= MAX_RECORD_BYTES);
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
    let Some(session) = (unsafe { handle.as_ref() }).and_then(ExactWorldHandle::live_session)
    else {
        return 0;
    };
    if out_buf.is_null() || out_cap == 0 {
        return 0;
    }
    let Some(anchors) = session.take_anchors() else {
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
    let Some(session) = (unsafe { handle.as_ref() }).and_then(ExactWorldHandle::live_session)
    else {
        return 0;
    };
    if out_buf.is_null() || out_cap == 0 {
        return 0;
    }
    let haptics = session.take_haptics();
    let count = haptics.len().min(out_cap);
    // SAFETY: Caller guarantees `out_buf` is writable for `out_cap >= count` elements.
    unsafe {
        std::ptr::copy_nonoverlapping(haptics.as_ptr(), out_buf, count);
    }
    count
}

/// Copies the oldest refusal the world reported that the view has not taken
/// into `out_buf` and returns the UTF-8 byte length written: the whole text,
/// or its longest whole-character prefix that fits. Returns 0 when none waits.
///
/// # Safety
/// `handle` must be null or live; `out_buf` must be writable for `out_cap` bytes.
#[no_mangle]
pub unsafe extern "C" fn exact_world_take_refusal(
    handle: *mut ExactWorldHandle,
    out_buf: *mut u8,
    out_cap: usize,
) -> usize {
    let Some(h) = (unsafe { handle.as_ref() }) else {
        return 0;
    };
    if out_buf.is_null() || out_cap == 0 {
        return 0;
    }
    let why = match &h.inner {
        HandleInner::Live { session, .. } => session.take_refusal(),
        HandleInner::Ended { status, .. } => status.take_refusal(),
    };
    let Some(why) = why else {
        return 0;
    };
    let mut len = why.0.len().min(out_cap);
    while !why.0.is_char_boundary(len) {
        len -= 1;
    }
    // SAFETY: Caller guarantees `out_buf` is writable for `out_cap >= len` bytes.
    unsafe {
        std::ptr::copy_nonoverlapping(why.0.as_ptr(), out_buf, len);
    }
    len
}

/// Whether the world has ended: its construction or its device was refused,
/// or a turn failed. The handle then only closes; the refusal says why.
///
/// # Safety
/// `handle` must be null or a live pointer returned by `exact_world_mount`.
#[no_mangle]
pub unsafe extern "C" fn exact_world_ended(handle: *mut ExactWorldHandle) -> bool {
    unsafe { handle.as_ref() }.is_some_and(|h| match &h.inner {
        HandleInner::Live { session, .. } => session.ended(),
        HandleInner::Ended { .. } => true,
    })
}

/// Returns the cumulative number of frames presented while visible.
///
/// # Safety
/// `handle` must be null or a live pointer returned by `exact_world_mount`.
#[no_mangle]
pub unsafe extern "C" fn exact_world_frame_count(handle: *mut ExactWorldHandle) -> u64 {
    unsafe { handle.as_ref() }
        .and_then(ExactWorldHandle::live_session)
        .map(WorldSession::frame_count)
        .unwrap_or(0)
}

/// Sets view visibility (`didMoveToWindow`).
///
/// # Safety
/// `handle` must be null or a live pointer returned by `exact_world_mount`.
#[no_mangle]
pub unsafe extern "C" fn exact_world_set_visible(handle: *mut ExactWorldHandle, visible: bool) {
    if let Some(session) = (unsafe { handle.as_ref() }).and_then(ExactWorldHandle::live_session) {
        session.set_visible(visible);
    }
}

/// Sets lifecycle suspension (`willResignActive` / `didBecomeActive`).
///
/// # Safety
/// `handle` must be null or a live pointer returned by `exact_world_mount`.
#[no_mangle]
pub unsafe extern "C" fn exact_world_set_suspended(handle: *mut ExactWorldHandle, suspended: bool) {
    if let Some(session) = (unsafe { handle.as_ref() }).and_then(ExactWorldHandle::live_session) {
        session.set_suspended(suspended);
    }
}

/// Posts UIKit scene activation or AppKit key-window focus in device input order.
///
/// # Safety
/// `handle` must be null or a live pointer returned by `exact_world_mount`.
#[no_mangle]
pub unsafe extern "C" fn exact_world_set_focus(
    handle: *mut ExactWorldHandle,
    focused: bool,
) -> bool {
    (unsafe { handle.as_ref() })
        .and_then(ExactWorldHandle::live_session)
        .is_some_and(|session| session.set_focus(focused))
}

/// Enables present-time BGRA8 snapshot readback (`LLP 1258.000` D3).
/// Compiled strictly under `--cfg exact_world_snapshot` (`P9`).
///
/// # Safety
/// `handle` must be null or a live pointer returned by `exact_world_mount`.
#[cfg(all(target_vendor = "apple", exact_world_snapshot))]
#[no_mangle]
pub unsafe extern "C" fn exact_world_enable_snapshot(
    handle: *mut ExactWorldHandle,
    offscreen_probe: bool,
) {
    if let Some(session) = (unsafe { handle.as_ref() }).and_then(ExactWorldHandle::live_session) {
        session.enable_snapshot(offscreen_probe);
    }
}

/// Copies the newest completed BGRA8 snapshot frame into `out_buf` on main without blocking
/// (`LLP 1258.000` D3). Returns the number of bytes copied, or `0` before frame 1 completes
/// or if `out_cap` is too small.
///
/// # Safety
/// `handle` must be null or live; non-null output pointers must be writable (`out_buf` for `out_cap` bytes).
#[cfg(all(target_vendor = "apple", exact_world_snapshot))]
#[no_mangle]
pub unsafe extern "C" fn exact_world_take_snapshot(
    handle: *mut ExactWorldHandle,
    out_w: *mut u32,
    out_h: *mut u32,
    out_gen: *mut u64,
    out_buf: *mut u8,
    out_cap: usize,
) -> usize {
    let Some(session) = (unsafe { handle.as_ref() }).and_then(ExactWorldHandle::live_session)
    else {
        return 0;
    };
    let Some(frame) = session.read_snapshot() else {
        return 0;
    };
    if !out_w.is_null() {
        unsafe { *out_w = frame.width };
    }
    if !out_h.is_null() {
        unsafe { *out_h = frame.height };
    }
    if !out_gen.is_null() {
        unsafe { *out_gen = frame.generation };
    }
    let len = frame.bgra8.len();
    if out_buf.is_null() || out_cap < len || len == 0 {
        return 0;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(frame.bgra8.as_ptr(), out_buf, len);
    }
    len
}

/// Reports independent host memory and thermal pressure levels (`0..=3`) to
/// the world's rate governor (LLP 1225.004 D2). Returns `false` if either level
/// is out of range or the handle is null/ended.
///
/// # Safety
/// `handle` must be null or a live pointer returned by `exact_world_mount`.
#[no_mangle]
pub unsafe extern "C" fn exact_world_set_pressure(
    handle: *mut ExactWorldHandle,
    memory: u8,
    thermal: u8,
) -> bool {
    let Some(session) = (unsafe { handle.as_ref() }).and_then(ExactWorldHandle::live_session)
    else {
        return false;
    };
    let (Some(memory), Some(thermal)) = (pressure_level(memory), pressure_level(thermal)) else {
        return false;
    };
    session.set_pressure(memory, thermal)
}

/// Opaque ref-counted handle to a mounted world's real-time audio pull node
/// (`LLP 1227 D2`). Holds its own `Arc<dyn exact_game_host::AudioPull>` so
/// CoreAudio callbacks stay memory-safe even if `exact_world_close` races teardown.
pub struct ExactWorldAudioHandle {
    audio: Arc<dyn exact_game_host::AudioPull>,
}

/// Retains an independent ref-counted handle to the world's real-time audio
/// render node (`LLP 1227 D2`). Returns null for silent worlds, ended worlds,
/// or before the world constructor finishes attaching audio.
///
/// # Safety
/// `handle` must be null or a live pointer returned by `exact_world_mount`.
#[no_mangle]
pub unsafe extern "C" fn exact_world_audio_retain(
    handle: *mut ExactWorldHandle,
) -> *mut ExactWorldAudioHandle {
    let Some(session) = (unsafe { handle.as_ref() }).and_then(ExactWorldHandle::live_session)
    else {
        return std::ptr::null_mut();
    };
    if session.ended() {
        return std::ptr::null_mut();
    }
    let Some(audio) = session.audio_output() else {
        return std::ptr::null_mut();
    };
    Box::into_raw(Box::new(ExactWorldAudioHandle { audio }))
}

/// Configures or reconfigures the audio mixer off the real-time thread for
/// `sample_rate_hz`. Returns `false` on null handle or unsupported sample rate.
///
/// # Safety
/// `audio` must be null or a live pointer returned by `exact_world_audio_retain`.
#[no_mangle]
pub unsafe extern "C" fn exact_world_audio_configure(
    audio: *mut ExactWorldAudioHandle,
    sample_rate_hz: u32,
) -> bool {
    let Some(h) = (unsafe { audio.as_ref() }) else {
        return false;
    };
    h.audio.configure(sample_rate_hz).is_ok()
}

/// Real-time-safe planar stereo `f32` render callback (zero allocations, zero
/// blocking locks). Writes `frames` samples into `left` and `right` and returns
/// `0` on success, or the mismatched `sample_rate_hz` when the host must
/// reconfigure off the real-time thread.
///
/// # Safety
/// `audio` must be null or a live pointer returned by `exact_world_audio_retain`.
/// `left` and `right` must be non-overlapping writable buffers of `frames` `f32`s.
#[no_mangle]
pub unsafe extern "C" fn exact_world_audio_render_planar(
    audio: *mut ExactWorldAudioHandle,
    left: *mut f32,
    right: *mut f32,
    frames: u32,
    sample_rate_hz: u32,
) -> u32 {
    let Some(h) = (unsafe { audio.as_ref() }) else {
        return 0;
    };
    if left.is_null() || right.is_null() || frames == 0 || std::ptr::eq(left, right) {
        return 0;
    }
    let n = frames as usize;
    // Check buffer non-overlap to refuse aliased pointers before creating &mut slices.
    let l_addr = left as usize;
    let r_addr = right as usize;
    let byte_len = n.saturating_mul(std::mem::size_of::<f32>());
    if l_addr.abs_diff(r_addr) < byte_len {
        return 0;
    }
    // SAFETY: Caller guarantees `left` and `right` are valid, aligned, writable
    // buffers for `n` `f32`s, and we verified above that they do not overlap.
    let (l_slice, r_slice) = unsafe {
        (
            std::slice::from_raw_parts_mut(left, n),
            std::slice::from_raw_parts_mut(right, n),
        )
    };
    h.audio
        .render_planar_realtime(l_slice, r_slice, sample_rate_hz)
}

/// Toggles the OS audio interruption pause bit (`PAUSE_OS_AUDIO`, 1 ms anti-click
/// fade). Safe to call from any thread; ignores null.
///
/// # Safety
/// `audio` must be null or a live pointer returned by `exact_world_audio_retain`.
#[no_mangle]
pub unsafe extern "C" fn exact_world_audio_set_interrupted(
    audio: *mut ExactWorldAudioHandle,
    interrupted: bool,
) {
    if let Some(h) = unsafe { audio.as_ref() } {
        h.audio
            .set_pause_bit(exact_game_host::PAUSE_OS_AUDIO, interrupted);
    }
}

/// Releases a handle previously returned by `exact_world_audio_retain`.
///
/// # Safety
/// `audio` must be null or a live pointer returned by `exact_world_audio_retain`
/// that has not already been released.
#[no_mangle]
pub unsafe extern "C" fn exact_world_audio_release(audio: *mut ExactWorldAudioHandle) {
    if audio.is_null() {
        return;
    }
    // SAFETY: Ownership transfers back from the host to Rust exactly once.
    let _ = unsafe { Box::from_raw(audio) };
}

/// Unmounts the world with a final save and returns at once. A thread of the
/// handle's own joins the frame thread, then hands the retained layer back to
/// the main queue for release and drops the wake context.
///
/// # Safety
/// `handle` must be null or a pointer returned by `exact_world_mount` that
/// has not already been closed.
#[no_mangle]
pub unsafe extern "C" fn exact_world_close(handle: *mut ExactWorldHandle) {
    if handle.is_null() {
        return;
    }
    // SAFETY: Ownership transfers back from the host to Rust exactly once.
    let handle = *unsafe { Box::from_raw(handle) };
    match handle.inner {
        HandleInner::Live {
            session,
            #[cfg(target_vendor = "apple")]
            host_layer,
            _wake,
        } => {
            session.close_detached(move || {
                drop(_wake);
                #[cfg(target_vendor = "apple")]
                if let Some(layer) = host_layer {
                    dispatch2::DispatchQueue::main().exec_async(move || {
                        let _ = layer.release();
                    });
                }
            });
        }
        HandleInner::Ended { _wake, .. } => {
            drop(_wake);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Facts = fn(u32, u32, f32) -> Option<([u32; 2], ViewFacts)>;

    /// The layer and the world get the same pixels, each side within 1..=8,192.
    fn clamps(facts_of: Facts) -> Result<(), String> {
        for (w, h, scale, want) in [
            (20_000, 20_000, 2.0, [8_192, 8_192]),
            (8_193, 10, 1.0, [8_192, 10]),
            (0, 0, 3.0, [1, 1]),
            (390, 844, f32::NAN, [390, 844]),
            (1_170, 2_532, 3.0, [1_170, 2_532]),
        ] {
            let (pixels, facts) = facts_of(w, h, scale).ok_or("refused")?;
            if pixels != want || facts.pixels() != Ok(pixels) {
                return Err(format!(
                    "{w}x{h}@{scale}: layer {pixels:?}, world {facts:?}"
                ));
            }
        }
        Ok(())
    }

    #[test]
    fn the_layer_and_the_world_get_the_same_clamped_pixels() {
        clamps(layer_facts).unwrap();
    }

    /// Seed: the layer given the pixels as passed, unclamped.
    #[test]
    fn seeded_unclamped_layer_pixels_are_refused() {
        let unclamped: Facts = |w, h, scale| Some(([w, h], crate::view_facts([w, h], scale)));
        assert!(clamps(unclamped).is_err());
    }

    #[test]
    fn hid_usage_maps_letters_digits_arrows_and_rejects_unknown() {
        assert_eq!(hid_usage_to_w3c_code(0x04), Some("KeyA"));
        assert_eq!(hid_usage_to_w3c_code(0x08), Some("KeyE"));
        assert_eq!(hid_usage_to_w3c_code(0x1A), Some("KeyW"));
        assert_eq!(hid_usage_to_w3c_code(0x1D), Some("KeyZ"));
        assert_eq!(hid_usage_to_w3c_code(0x1E), Some("Digit1"));
        assert_eq!(hid_usage_to_w3c_code(0x27), Some("Digit0"));
        assert_eq!(hid_usage_to_w3c_code(0x28), Some("Enter"));
        assert_eq!(hid_usage_to_w3c_code(0x29), Some("Escape"));
        assert_eq!(hid_usage_to_w3c_code(0x2C), Some("Space"));
        assert_eq!(hid_usage_to_w3c_code(0x52), Some("ArrowUp"));
        assert_eq!(hid_usage_to_w3c_code(0xE1), Some("ShiftLeft"));
        assert_eq!(hid_usage_to_w3c_code(0xFFFF), None);
    }

    use crate::hosted::{Seed, FIXTURE};
    use crate::{AppleDeviceEvent, AppleWindow, Sides};
    use exact_game_host::{Made, Refusal, WallTime};
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    fn until<T>(bound: Duration, mut f: impl FnMut() -> Option<T>) -> Option<T> {
        let end = Instant::now() + bound;
        loop {
            if let Some(value) = f() {
                return Some(value);
            }
            if Instant::now() > end {
                return None;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// A headless session of `row` with a seed, as `exact_world_mount` makes one.
    fn mounted(row: &WorldRow, seed: Seed, store: Option<PathBuf>) -> *mut ExactWorldHandle {
        let mut sides = Sides::new(Arc::new(|| {}));
        sides.seed = seed;
        let facts = crate::view_facts([64, 64], 1.0);
        let session =
            WorldSession::start_row_with(row, AppleWindow::Headless, facts, sides, store).unwrap();
        Box::into_raw(Box::new(ExactWorldHandle {
            inner: HandleInner::Live {
                session,
                #[cfg(target_vendor = "apple")]
                host_layer: None,
                _wake: Arc::new(WakeCallback {
                    context: 0,
                    signal: None,
                    release: None,
                }),
            },
        }))
    }

    fn record(handle: *mut ExactWorldHandle) -> Option<String> {
        let mut buf = [0u8; 256];
        let n = unsafe { exact_world_take_record(handle, buf.as_mut_ptr(), buf.len()) };
        (n > 0).then(|| String::from_utf8(buf[..n].to_vec()).unwrap())
    }

    /// Reclaims the handle and closes its session whole, joining its thread.
    fn close_joined(handle: *mut ExactWorldHandle) -> Option<Vec<u8>> {
        match unsafe { Box::from_raw(handle) }.inner {
            HandleInner::Live { session, .. } => session.close(),
            HandleInner::Ended { .. } => None,
        }
    }

    /// A world posted to once is closed and joined; a second session on its
    /// directory, with `seed`, answers its first record.
    fn relaunched(seed: Seed) -> String {
        let dir = std::env::temp_dir().join(format!(
            "exact-world-ffi-relaunch-{seed:?}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let bound = Duration::from_secs(3);
        let first = mounted(&FIXTURE, Seed::None, Some(dir.clone()));
        until(bound, || record(first)).expect("ready");
        let text = "hi";
        assert!(unsafe { exact_world_post_message(first, text.as_ptr(), text.len()) });
        let posted = r#"{"presented":true,"taps":0,"messages":1}"#;
        until(bound, || record(first).filter(|r| r == posted)).expect("the post ran");
        assert!(close_joined(first).is_some(), "the close saved");
        let second = mounted(&FIXTURE, seed, Some(dir.clone()));
        let restored = until(bound, || record(second)).expect("the relaunch's record");
        close_joined(second);
        std::fs::remove_dir_all(&dir).unwrap();
        restored
    }

    #[test]
    fn a_relaunch_reads_the_save_its_directory_holds() {
        assert_eq!(
            relaunched(Seed::None),
            r#"{"presented":true,"taps":0,"messages":1}"#
        );
    }

    #[test]
    fn seeded_relaunch_that_ignores_the_save_on_disk_is_refused() {
        assert_eq!(
            relaunched(Seed::IgnoreStore),
            r#"{"presented":true,"taps":0,"messages":0}"#
        );
    }

    fn refuses(
        _args: &str,
        _kept: Option<&[u8]>,
        _at: WallTime,
        _sides: Sides,
    ) -> Result<Made<AppleDeviceEvent>, Refusal> {
        Err(Refusal("refused".into()))
    }

    /// Answers whether a world whose constructor refused after the mount
    /// returned is seen to have ended within a second, and its refusal.
    fn ends_after_a_refusal(seed: Seed) -> (bool, Option<String>) {
        let row = WorldRow {
            surface: "refused",
            make: refuses,
        };
        let handle = mounted(&row, seed, None);
        let bound = Duration::from_secs(1);
        let ended = until(bound, || unsafe { exact_world_ended(handle) }.then_some(())).is_some();
        let mut buf = [0u8; 64];
        let n = unsafe { exact_world_take_refusal(handle, buf.as_mut_ptr(), buf.len()) };
        let why = (n > 0).then(|| String::from_utf8(buf[..n].to_vec()).unwrap());
        unsafe { exact_world_close(handle) };
        (ended, why)
    }

    #[test]
    fn a_world_whose_constructor_refused_ends_with_the_reason() {
        assert_eq!(
            ends_after_a_refusal(Seed::None),
            (true, Some("refused".into()))
        );
    }

    #[test]
    fn seeded_end_left_unmarked_is_refused() {
        assert_eq!(
            ends_after_a_refusal(Seed::SilentEnd),
            (false, Some("refused".into()))
        );
    }

    #[test]
    fn set_focus_and_null_guards_succeed_without_panicking() {
        let handle = mounted(&FIXTURE, Seed::None, None);
        let bound = Duration::from_secs(3);
        until(bound, || record(handle)).expect("ready");
        unsafe {
            assert!(!exact_world_set_focus(std::ptr::null_mut(), false));
            assert!(exact_world_set_focus(handle, false));
            assert!(exact_world_set_focus(handle, true));
        }
        assert!(!unsafe { exact_world_ended(handle) });
        close_joined(handle);
    }

    #[cfg(all(target_vendor = "apple", exact_world_snapshot))]
    #[test]
    fn offscreen_snapshot_captures_bgra8_frame_and_reads_on_main() {
        let mut sides = Sides::new(Arc::new(|| {}));
        sides.seed = Seed::None;
        let facts = crate::view_facts([64, 64], 1.0);
        let session =
            WorldSession::start_row_with(&FIXTURE, AppleWindow::Standalone, facts, sides, None)
                .unwrap();
        let handle = Box::into_raw(Box::new(ExactWorldHandle {
            inner: HandleInner::Live {
                session,
                host_layer: None,
                _wake: Arc::new(WakeCallback {
                    context: 0,
                    signal: None,
                    release: None,
                }),
            },
        }));
        let mut w = 0u32;
        let mut h = 0u32;
        let mut gen = 0u64;
        // Before frame 1 completes, take_snapshot returns 0 cleanly (non-blocking).
        assert_eq!(
            unsafe {
                exact_world_take_snapshot(handle, &mut w, &mut h, &mut gen, std::ptr::null_mut(), 0)
            },
            0
        );
        unsafe {
            exact_world_enable_snapshot(handle, true);
            exact_world_set_visible(handle, true);
        }
        let bound = Duration::from_secs(5);
        let got_gen = until(bound, || {
            let mut lw = 0u32;
            let mut lh = 0u32;
            let mut lgen = 0u64;
            unsafe {
                exact_world_take_snapshot(
                    handle,
                    &mut lw,
                    &mut lh,
                    &mut lgen,
                    std::ptr::null_mut(),
                    0,
                );
            }
            (lgen > 0 && lw == 64 && lh == 64).then_some(lgen)
        })
        .expect("offscreen Metal snapshot completed");
        assert!(got_gen >= 1);
        let mut buf = vec![0u8; 64 * 64 * 4];
        let copied = unsafe {
            exact_world_take_snapshot(
                handle,
                &mut w,
                &mut h,
                &mut gen,
                buf.as_mut_ptr(),
                buf.len(),
            )
        };
        assert_eq!(copied, 64 * 64 * 4);
        assert_eq!((w, h), (64, 64));
        assert!(unsafe { exact_world_frame_count(handle) } >= 1);
        close_joined(handle);
    }
}
