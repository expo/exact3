//! Android NDK FFI bindings confined to this module (LLP 1183.014 N4, N5, N6, N8, N11).
#![cfg(target_os = "android")]
#![allow(unsafe_code)]

use crate::crossing::{Crossing, PressureLevel};
use crate::input::{KeyAction, PointerPhase, PointerSample};
use std::ffi::{c_char, c_int, c_void, CString};
use std::ptr::NonNull;
use std::sync::Arc;

#[repr(C)]
pub struct ANativeWindow {
    _private: [u8; 0],
}

#[repr(C)]
pub struct AInputEvent {
    _private: [u8; 0],
}

#[repr(C)]
pub struct AAssetManager {
    _private: [u8; 0],
}

#[repr(C)]
pub struct AAsset {
    _private: [u8; 0],
}

#[repr(C)]
pub struct AThermalManager {
    _private: [u8; 0],
}

#[repr(C)]
struct Timespec {
    tv_sec: i64,
    tv_nsec: i64,
}

const CLOCK_BOOTTIME: c_int = 7;
const PRIO_PROCESS: c_int = 0;
const ANDROID_LOG_INFO: c_int = 4;
const ANDROID_LOG_WARN: c_int = 5;
const ANDROID_LOG_ERROR: c_int = 6;
const AASSET_MODE_BUFFER: c_int = 3;

const AMOTION_EVENT_ACTION_MASK: i32 = 0xff;
const AMOTION_EVENT_ACTION_POINTER_INDEX_MASK: i32 = 0xff00;
const AMOTION_EVENT_ACTION_POINTER_INDEX_SHIFT: i32 = 8;
const AMOTION_EVENT_ACTION_DOWN: i32 = 0;
const AMOTION_EVENT_ACTION_UP: i32 = 1;
const AMOTION_EVENT_ACTION_MOVE: i32 = 2;
const AMOTION_EVENT_ACTION_CANCEL: i32 = 3;
const AMOTION_EVENT_ACTION_POINTER_DOWN: i32 = 5;
const AMOTION_EVENT_ACTION_POINTER_UP: i32 = 6;

const AKEY_EVENT_ACTION_DOWN: i32 = 0;
const AKEY_EVENT_ACTION_UP: i32 = 1;

#[link(name = "android")]
extern "C" {
    pub(crate) fn ANativeWindow_fromSurface(
        env: *mut c_void,
        surface: *mut c_void,
    ) -> *mut ANativeWindow;
    pub(crate) fn ANativeWindow_acquire(window: *mut ANativeWindow);
    pub(crate) fn ANativeWindow_release(window: *mut ANativeWindow);
    pub(crate) fn ANativeWindow_getWidth(window: *mut ANativeWindow) -> i32;
    pub(crate) fn ANativeWindow_getHeight(window: *mut ANativeWindow) -> i32;

    pub(crate) fn AMotionEvent_fromJava(
        env: *mut c_void,
        motion_event: *mut c_void,
    ) -> *const AInputEvent;
    pub(crate) fn AKeyEvent_fromJava(
        env: *mut c_void,
        key_event: *mut c_void,
    ) -> *const AInputEvent;
    pub(crate) fn AInputEvent_release(event: *const AInputEvent);

    fn AMotionEvent_getAction(event: *const AInputEvent) -> i32;
    fn AMotionEvent_getPointerCount(event: *const AInputEvent) -> usize;
    fn AMotionEvent_getPointerId(event: *const AInputEvent, pointer_index: usize) -> i32;
    fn AMotionEvent_getEventTime(event: *const AInputEvent) -> i64;
    fn AMotionEvent_getX(event: *const AInputEvent, pointer_index: usize) -> f32;
    fn AMotionEvent_getY(event: *const AInputEvent, pointer_index: usize) -> f32;
    fn AMotionEvent_getHistorySize(event: *const AInputEvent) -> usize;
    fn AMotionEvent_getHistoricalEventTime(event: *const AInputEvent, history_index: usize) -> i64;
    fn AMotionEvent_getHistoricalX(
        event: *const AInputEvent,
        pointer_index: usize,
        history_index: usize,
    ) -> f32;
    fn AMotionEvent_getHistoricalY(
        event: *const AInputEvent,
        pointer_index: usize,
        history_index: usize,
    ) -> f32;

    fn AKeyEvent_getAction(event: *const AInputEvent) -> i32;
    fn AKeyEvent_getKeyCode(event: *const AInputEvent) -> i32;
    fn AKeyEvent_getScanCode(event: *const AInputEvent) -> i32;
    fn AKeyEvent_getRepeatCount(event: *const AInputEvent) -> i32;
    fn AKeyEvent_getEventTime(event: *const AInputEvent) -> i64;

    pub(crate) fn AAssetManager_fromJava(
        env: *mut c_void,
        asset_manager: *mut c_void,
    ) -> *mut AAssetManager;
    fn AAssetManager_open(
        mgr: *mut AAssetManager,
        filename: *const c_char,
        mode: c_int,
    ) -> *mut AAsset;
    fn AAsset_getLength64(asset: *mut AAsset) -> i64;
    fn AAsset_read(asset: *mut AAsset, buf: *mut c_void, count: usize) -> c_int;
    fn AAsset_close(asset: *mut AAsset);

    fn AThermal_acquireManager() -> *mut AThermalManager;
    fn AThermal_releaseManager(manager: *mut AThermalManager);
    fn AThermal_getCurrentThermalStatus(manager: *mut AThermalManager) -> i32;
    fn AThermal_registerThermalStatusListener(
        manager: *mut AThermalManager,
        callback: extern "C" fn(*mut c_void, i32),
        data: *mut c_void,
    ) -> c_int;
    fn AThermal_unregisterThermalStatusListener(
        manager: *mut AThermalManager,
        callback: extern "C" fn(*mut c_void, i32),
        data: *mut c_void,
    ) -> c_int;
}

#[link(name = "log")]
extern "C" {
    fn __android_log_write(prio: c_int, tag: *const c_char, text: *const c_char) -> c_int;
}

extern "C" {
    fn clock_gettime(clk_id: c_int, tp: *mut Timespec) -> c_int;
    fn setpriority(which: c_int, who: u32, prio: c_int) -> c_int;
}

/// Owned reference to an `ANativeWindow`, released automatically on drop (N5).
pub struct NativeWindow {
    ptr: NonNull<ANativeWindow>,
}

// SAFETY: Android's ANativeWindow reference count is thread-safe, and by N5 the
// frame thread is the sole user after hand-over from the main thread.
unsafe impl Send for NativeWindow {}

impl NativeWindow {
    /// Wrap a newly acquired `ANativeWindow*` (such as from `ANativeWindow_fromSurface`).
    ///
    /// # Safety
    /// Caller transfers ownership of one acquired `ANativeWindow` reference.
    pub unsafe fn from_raw(ptr: *mut ANativeWindow) -> Option<Self> {
        NonNull::new(ptr).map(|ptr| Self { ptr })
    }

    /// Raw pointer for `vkCreateAndroidSurfaceKHR`.
    pub fn as_ptr(&self) -> *mut c_void {
        self.ptr.as_ptr().cast()
    }

    /// Clone by acquiring an additional NDK reference (for Vulkan surface ownership).
    pub fn acquire_clone(&self) -> Self {
        unsafe { ANativeWindow_acquire(self.ptr.as_ptr()) };
        Self { ptr: self.ptr }
    }

    pub fn dimensions(&self) -> [u32; 2] {
        let w = unsafe { ANativeWindow_getWidth(self.ptr.as_ptr()) };
        let h = unsafe { ANativeWindow_getHeight(self.ptr.as_ptr()) };
        [w.max(0) as u32, h.max(0) as u32]
    }
}

impl Drop for NativeWindow {
    fn drop(&mut self) {
        unsafe { ANativeWindow_release(self.ptr.as_ptr()) };
    }
}

/// Read-only handle to the APK's `AAssetManager`, backed by a JNI global ref held
/// for the Activity's lifetime (N5, N11).
pub struct AssetStore {
    mgr: NonNull<AAssetManager>,
}

// SAFETY: `AAssetManager` is safe for concurrent read-only opens across threads
// while its backing Java `AssetManager` global ref stays alive for the Activity's life.
unsafe impl Send for AssetStore {}
unsafe impl Sync for AssetStore {}

impl AssetStore {
    /// # Safety
    /// `mgr` must remain valid for the lifetime of this `AssetStore`.
    pub unsafe fn from_raw(mgr: *mut AAssetManager) -> Option<Self> {
        NonNull::new(mgr).map(|mgr| Self { mgr })
    }

    /// Read an asset file from the APK `assets/` directory into a byte buffer.
    pub fn read(&self, path: &str) -> Result<Vec<u8>, String> {
        let c_path = CString::new(path)
            .map_err(|_| format!("invalid asset path `{path}`; fix: avoid interior NUL bytes"))?;
        let asset =
            unsafe { AAssetManager_open(self.mgr.as_ptr(), c_path.as_ptr(), AASSET_MODE_BUFFER) };
        if asset.is_null() {
            return Err(format!(
                "missing APK asset `{path}`; fix: package it under assets/ in the APK"
            ));
        }
        let len = unsafe { AAsset_getLength64(asset) };
        if len < 0 {
            unsafe { AAsset_close(asset) };
            return Err(format!("unreadable APK asset `{path}`"));
        }
        let mut buf = vec![0u8; len as usize];
        let mut offset = 0usize;
        while offset < buf.len() {
            let n = unsafe {
                AAsset_read(asset, buf[offset..].as_mut_ptr().cast(), buf.len() - offset)
            };
            if n <= 0 {
                break;
            }
            offset += n as usize;
        }
        unsafe { AAsset_close(asset) };
        buf.truncate(offset);
        Ok(buf)
    }
}

/// Read `CLOCK_BOOTTIME` in nanoseconds (monotonic, includes sleep; N8).
pub fn boot_time_ns() -> u64 {
    let mut ts = Timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    let rc = unsafe { clock_gettime(CLOCK_BOOTTIME, &mut ts) };
    if rc != 0 || ts.tv_sec < 0 || ts.tv_nsec < 0 {
        return 0;
    }
    (ts.tv_sec as u64)
        .saturating_mul(1_000_000_000)
        .saturating_add(ts.tv_nsec as u64)
}

/// Raise the current frame thread to Android's display-thread priority (`THREAD_PRIORITY_DISPLAY = -4`, N5).
pub fn set_display_thread_priority() {
    unsafe {
        let _ = setpriority(PRIO_PROCESS, 0, -4);
    }
}

/// Emit a single log line to Android logcat.
pub fn log_info(msg: &str) {
    log_raw(ANDROID_LOG_INFO, msg);
}

pub fn log_warn(msg: &str) {
    log_raw(ANDROID_LOG_WARN, msg);
}

pub fn log_error(msg: &str) {
    log_raw(ANDROID_LOG_ERROR, msg);
}

fn log_raw(prio: c_int, msg: &str) {
    if let Ok(c_msg) = CString::new(msg) {
        unsafe {
            let _ = __android_log_write(prio, c"ExactGame".as_ptr(), c_msg.as_ptr());
        }
    }
}

/// Decode an NDK `AMotionEvent` into ordered historical samples + current sample(s) (N6).
///
/// # Safety
/// `event` must be a valid `AInputEvent` returned by `AMotionEvent_fromJava`.
pub unsafe fn decode_motion_event(
    event: *const AInputEvent,
    historical: &mut Vec<PointerSample>,
    current: &mut Vec<PointerSample>,
) {
    let action_full = unsafe { AMotionEvent_getAction(event) };
    let action = action_full & AMOTION_EVENT_ACTION_MASK;
    let action_index = ((action_full & AMOTION_EVENT_ACTION_POINTER_INDEX_MASK)
        >> AMOTION_EVENT_ACTION_POINTER_INDEX_SHIFT) as usize;
    let pointer_count = unsafe { AMotionEvent_getPointerCount(event) };
    if pointer_count == 0 {
        return;
    }

    // Historical samples oldest first, every pointer at each time, phase = Move (N6).
    let history_size = unsafe { AMotionEvent_getHistorySize(event) };
    for h in 0..history_size {
        let time_ns = unsafe { AMotionEvent_getHistoricalEventTime(event, h) }.max(0) as u64;
        for p in 0..pointer_count {
            let pointer_id = unsafe { AMotionEvent_getPointerId(event, p) };
            let x_px = unsafe { AMotionEvent_getHistoricalX(event, p, h) };
            let y_px = unsafe { AMotionEvent_getHistoricalY(event, p, h) };
            historical.push(PointerSample {
                pointer_id,
                phase: PointerPhase::Move,
                x_px,
                y_px,
                time_ns,
            });
        }
    }

    let time_ns = unsafe { AMotionEvent_getEventTime(event) }.max(0) as u64;
    match action {
        AMOTION_EVENT_ACTION_DOWN | AMOTION_EVENT_ACTION_POINTER_DOWN => {
            if action_index < pointer_count {
                let pointer_id = unsafe { AMotionEvent_getPointerId(event, action_index) };
                let x_px = unsafe { AMotionEvent_getX(event, action_index) };
                let y_px = unsafe { AMotionEvent_getY(event, action_index) };
                current.push(PointerSample {
                    pointer_id,
                    phase: PointerPhase::Down,
                    x_px,
                    y_px,
                    time_ns,
                });
            }
        }
        AMOTION_EVENT_ACTION_UP | AMOTION_EVENT_ACTION_POINTER_UP => {
            if action_index < pointer_count {
                let pointer_id = unsafe { AMotionEvent_getPointerId(event, action_index) };
                let x_px = unsafe { AMotionEvent_getX(event, action_index) };
                let y_px = unsafe { AMotionEvent_getY(event, action_index) };
                current.push(PointerSample {
                    pointer_id,
                    phase: PointerPhase::Up,
                    x_px,
                    y_px,
                    time_ns,
                });
            }
        }
        AMOTION_EVENT_ACTION_MOVE => {
            for p in 0..pointer_count {
                let pointer_id = unsafe { AMotionEvent_getPointerId(event, p) };
                let x_px = unsafe { AMotionEvent_getX(event, p) };
                let y_px = unsafe { AMotionEvent_getY(event, p) };
                current.push(PointerSample {
                    pointer_id,
                    phase: PointerPhase::Move,
                    x_px,
                    y_px,
                    time_ns,
                });
            }
        }
        AMOTION_EVENT_ACTION_CANCEL => {
            let pointer_id = unsafe { AMotionEvent_getPointerId(event, 0) };
            let x_px = unsafe { AMotionEvent_getX(event, 0) };
            let y_px = unsafe { AMotionEvent_getY(event, 0) };
            current.push(PointerSample {
                pointer_id,
                phase: PointerPhase::Cancel,
                x_px,
                y_px,
                time_ns,
            });
        }
        _ => {}
    }
}

/// Decode an NDK `AKeyEvent` into `(key_code, scan_code, action, repeat, time_ns)` (N6).
///
/// # Safety
/// `event` must be a valid `AInputEvent` returned by `AKeyEvent_fromJava`.
pub unsafe fn decode_key_event(
    event: *const AInputEvent,
) -> Option<(i32, i32, KeyAction, i32, u64)> {
    let action = match unsafe { AKeyEvent_getAction(event) } {
        AKEY_EVENT_ACTION_DOWN => KeyAction::Down,
        AKEY_EVENT_ACTION_UP => KeyAction::Up,
        _ => return None,
    };
    let key_code = unsafe { AKeyEvent_getKeyCode(event) };
    let scan_code = unsafe { AKeyEvent_getScanCode(event) };
    let repeat = unsafe { AKeyEvent_getRepeatCount(event) };
    let time_ns = unsafe { AKeyEvent_getEventTime(event) }.max(0) as u64;
    Some((key_code, scan_code, action, repeat, time_ns))
}

/// NDK thermal listener publishing status updates into `Crossing` from the system thread (N5, A1).
pub struct ThermalWatcher {
    mgr: *mut AThermalManager,
    ctx: *mut Arc<Crossing<NativeWindow>>,
}

// SAFETY: ThermalWatcher is created and destroyed on the Activity main thread and
// unregisters its callback before freeing `ctx`.
unsafe impl Send for ThermalWatcher {}

extern "C" fn on_thermal_status(data: *mut c_void, status: i32) {
    if data.is_null() {
        return;
    }
    let crossing = unsafe { &*(data as *const Arc<Crossing<NativeWindow>>) };
    crossing.set_thermal(PressureLevel::from_ndk_thermal(status));
}

impl ThermalWatcher {
    pub fn start(crossing: Arc<Crossing<NativeWindow>>) -> (PressureLevel, Option<Self>) {
        let mgr = unsafe { AThermal_acquireManager() };
        if mgr.is_null() {
            return (PressureLevel::Nominal, None);
        }
        let initial =
            PressureLevel::from_ndk_thermal(unsafe { AThermal_getCurrentThermalStatus(mgr) });
        let ctx = Box::into_raw(Box::new(crossing));
        let rc =
            unsafe { AThermal_registerThermalStatusListener(mgr, on_thermal_status, ctx.cast()) };
        if rc != 0 {
            unsafe {
                drop(Box::from_raw(ctx));
                AThermal_releaseManager(mgr);
            }
            return (initial, None);
        }
        (initial, Some(Self { mgr, ctx }))
    }
}

impl Drop for ThermalWatcher {
    fn drop(&mut self) {
        unsafe {
            let _ = AThermal_unregisterThermalStatusListener(
                self.mgr,
                on_thermal_status,
                self.ctx.cast(),
            );
            AThermal_releaseManager(self.mgr);
            drop(Box::from_raw(self.ctx));
        }
    }
}
