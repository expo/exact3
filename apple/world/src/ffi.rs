//! C ABI bridge for `WorldView.swift` (`apple/world/include/exact_world.h`, LLP 1187.000).
//!
//! Zero process-global state: every handle is heap-allocated and owned exclusively
//! by the mounting `WorldView` until `exact_world_close` reclaims it.

use crate::{WorldSession, WorldSurface, MAX_RECORD_BYTES};
use exact_game_core::{
    components, Data, Game, Identity, Input, Player, PointerPhase, Registration, Sim, World,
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

/// Opaque handle returned by [`exact_world_mount`] and freed by [`exact_world_close`].
pub struct ExactWorldHandle {
    inner: HandleInner,
}

enum HandleInner {
    #[cfg(target_vendor = "apple")]
    Metal(crate::metal_mount::MetalWorldMount),
    Hostless(WorldSession),
}

fn level_from_u8(v: u8) -> exact_game_host::Level {
    match v {
        0 => exact_game_host::Level::Nominal,
        1 => exact_game_host::Level::Fair,
        2 => exact_game_host::Level::Serious,
        _ => exact_game_host::Level::Critical,
    }
}

// Built-in minimal deterministic world used when no external game crate is linked
// into the thin static archive (exercises the complete frame thread + exactSurface
// + postMessage + touch pipeline on iOS Simulator & device).
const BRIDGE_IDENTITY: Identity = Identity {
    logic: 0x1187_0001,
    content: 1,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
struct BridgeState {
    taps: u32,
    messages: u32,
    width_px: u32,
    height_px: u32,
}

components! {
    saved: [BridgeState],
}

struct BridgeWorld;

impl Game for BridgeWorld {
    type Args = [u32; 2];

    fn registration() -> Registration {
        Registration::new().list(list())
    }

    fn setup(world: &mut World, size: &[u32; 2]) {
        world.spawn(BridgeState {
            taps: 0,
            messages: 0,
            width_px: size[0],
            height_px: size[1],
        });
    }

    fn tick(world: &mut World, input: &Input, _: &[u32; 2]) {
        let msgs = input
            .messages()
            .iter()
            .filter(|m| m.topic == "world.say")
            .count() as u32;
        let taps = input
            .player(Player(0))
            .pointers()
            .filter(|p| p.phase == PointerPhase::Down)
            .count() as u32;
        if msgs == 0 && taps == 0 {
            return;
        }
        world.query::<&mut BridgeState>().for_each(|mut st| {
            st.messages = st.messages.saturating_add(msgs);
            st.taps = st.taps.saturating_add(taps);
        });
    }
}

struct BridgeSurface {
    last: Option<(u32, u32, u32, u32)>,
}

impl WorldSurface for BridgeSurface {
    fn command_topic(&self) -> &str {
        "world.say"
    }

    fn record(&mut self, sim: &Sim) -> Option<String> {
        let mut st = BridgeState::default();
        sim.world().query::<&BridgeState>().for_each(|r| st = *r);
        let key = (st.taps, st.messages, st.width_px, st.height_px);
        if self.last == Some(key) {
            return None;
        }
        self.last = Some(key);
        Some(format!(
            "{{\"presented\":true,\"taps\":{},\"messages\":{},\"width\":{},\"height\":{}}}",
            st.taps, st.messages, st.width_px, st.height_px
        ))
    }
}

fn decode_utf8<'a>(ptr: *const u8, len: usize) -> Option<&'a str> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: Caller passes a valid UTF-8 byte buffer of length `len` for the call duration.
    let bytes = unsafe { slice::from_raw_parts(ptr, len) };
    std::str::from_utf8(bytes).ok()
}

/// Per-app factory resolving a surface name to its [`exact_game_hosted::HostSpec`].
pub type SpecFactory = fn(&str) -> Option<exact_game_hosted::HostSpec>;

/// Mounts a world surface onto `metal_layer` using the app-specific `factory`
/// and returns its owned handle (P9: links only the game(s) the app declares).
///
/// # Safety
/// `surface_name` must point to `surface_name_len` valid UTF-8 bytes.
/// `wake_signal` and `wake_release`, if non-null, must be thread-safe C callbacks.
#[allow(clippy::too_many_arguments)]
pub unsafe fn mount_world_with_factory(
    factory: SpecFactory,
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
    let wake_fn: Arc<dyn Fn() + Send + Sync> = Arc::new(move || wake.fire());
    #[cfg(not(target_vendor = "apple"))]
    let _ = factory;
    #[cfg(target_vendor = "apple")]
    if !metal_layer.is_null() {
        if let Some(main) = objc2::MainThreadMarker::new() {
            // SAFETY: UIKit main thread passes a valid retained/live `CAMetalLayer *`.
            let layer = unsafe { &*(metal_layer as *const objc2_quartz_core::CAMetalLayer) };
            match crate::metal_mount::MetalWorldMount::start(
                factory,
                name,
                layer,
                main,
                [width_px.max(1), height_px.max(1)],
                scale.max(1.0),
                wake_fn.clone(),
            ) {
                Ok(mount) => {
                    return Box::into_raw(Box::new(ExactWorldHandle {
                        inner: HandleInner::Metal(mount),
                    }));
                }
                Err(err) => {
                    eprintln!("exact_world_mount({name}) refused: {err}");
                    return std::ptr::null_mut();
                }
            }
        }
    }
    let Ok(session) = WorldSession::start::<BridgeWorld, _>(
        name,
        [width_px.max(1), height_px.max(1)],
        1,
        BRIDGE_IDENTITY,
        BridgeSurface { last: None },
        wake_fn,
    ) else {
        return std::ptr::null_mut();
    };
    session.resize([width_px.max(1), height_px.max(1)], scale.max(1.0));
    let handle = Box::new(ExactWorldHandle {
        inner: HandleInner::Hostless(session),
    });
    Box::into_raw(handle)
}

/// Updates the world's drawable size and backing scale.
///
/// # Safety
/// `handle` must be null or a live pointer returned by [`exact_world_mount`].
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
    let pixels = [width_px.max(1), height_px.max(1)];
    let scale = scale.max(1.0);
    match &h.inner {
        #[cfg(target_vendor = "apple")]
        HandleInner::Metal(m) => m.resize(pixels, scale),
        HandleInner::Hostless(s) => {
            let _ = s.resize(pixels, scale);
        }
    }
}

/// Forwards a monotonic-timestamp touch/pointer event to the world thread.
///
/// # Safety
/// `handle` must be null or a live pointer returned by [`exact_world_mount`].
#[no_mangle]
pub unsafe extern "C" fn exact_world_pointer(
    handle: *mut ExactWorldHandle,
    phase: u8,
    x: f64,
    y: f64,
    timestamp_s: f64,
) {
    let Some(h) = (unsafe { handle.as_ref() }) else {
        return;
    };
    let phase = match phase {
        0 => PointerPhase::Down,
        1 => PointerPhase::Move,
        2 => PointerPhase::Up,
        _ => PointerPhase::Cancel,
    };
    match &h.inner {
        #[cfg(target_vendor = "apple")]
        HandleInner::Metal(m) => m.pointer(phase, [x, y], timestamp_s),
        HandleInner::Hostless(s) => {
            let _ = s.pointer(phase, [x, y], timestamp_s);
        }
    }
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
    let Some(h) = (unsafe { handle.as_ref() }) else {
        return;
    };
    let Some(name) = decode_utf8(code, code_len) else {
        return;
    };
    match &h.inner {
        #[cfg(target_vendor = "apple")]
        HandleInner::Metal(m) => m.key(name, down, timestamp_s),
        HandleInner::Hostless(s) => {
            let _ = s.action(name, down, timestamp_s);
        }
    }
}

/// Forwards window/scene focus changes to the world thread.
///
/// # Safety
/// `handle` must be null or a live pointer returned by [`exact_world_mount`].
#[no_mangle]
pub unsafe extern "C" fn exact_world_focus(
    handle: *mut ExactWorldHandle,
    focused: bool,
    timestamp_s: f64,
) {
    let Some(h) = (unsafe { handle.as_ref() }) else {
        return;
    };
    match &h.inner {
        #[cfg(target_vendor = "apple")]
        HandleInner::Metal(m) => m.focus(focused, timestamp_s),
        HandleInner::Hostless(s) => {
            if !focused {
                s.set_suspended(true);
            } else {
                s.set_suspended(false);
            }
        }
    }
}

/// Forwards current memory and thermal pressure levels (`0..=3`) to the world thread.
///
/// # Safety
/// `handle` must be null or a live pointer returned by [`exact_world_mount`].
#[no_mangle]
pub unsafe extern "C" fn exact_world_pressure(
    handle: *mut ExactWorldHandle,
    memory_level: u8,
    thermal_level: u8,
) {
    let Some(h) = (unsafe { handle.as_ref() }) else {
        return;
    };
    match &h.inner {
        #[cfg(target_vendor = "apple")]
        HandleInner::Metal(m) => {
            m.pressure(level_from_u8(memory_level), level_from_u8(thermal_level))
        }
        HandleInner::Hostless(_) => {}
    }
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
    let Some(h) = (unsafe { handle.as_ref() }) else {
        return false;
    };
    let Some(msg) = decode_utf8(text, text_len) else {
        return false;
    };
    match &h.inner {
        #[cfg(target_vendor = "apple")]
        HandleInner::Metal(m) => m.post_message(msg),
        HandleInner::Hostless(s) => s.post_message(msg).is_ok(),
    }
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
    let Some(h) = (unsafe { handle.as_ref() }) else {
        return 0;
    };
    if out_buf.is_null() || out_cap == 0 {
        return 0;
    }
    let json = match &h.inner {
        #[cfg(target_vendor = "apple")]
        HandleInner::Metal(m) => m.take_record(),
        HandleInner::Hostless(s) => s.take_record(),
    };
    let Some(json) = json else {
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

/// Sets view visibility (`didMoveToWindow`).
///
/// # Safety
/// `handle` must be null or a live pointer returned by [`exact_world_mount`].
#[no_mangle]
pub unsafe extern "C" fn exact_world_set_visible(handle: *mut ExactWorldHandle, visible: bool) {
    if let Some(h) = unsafe { handle.as_ref() } {
        match &h.inner {
            #[cfg(target_vendor = "apple")]
            HandleInner::Metal(m) => m.set_visible(visible),
            HandleInner::Hostless(s) => {
                let _ = s.set_visible(visible);
            }
        }
    }
}

/// Sets lifecycle suspension (`willResignActive` / `didBecomeActive`).
///
/// # Safety
/// `handle` must be null or a live pointer returned by [`exact_world_mount`].
#[no_mangle]
pub unsafe extern "C" fn exact_world_set_suspended(handle: *mut ExactWorldHandle, suspended: bool) {
    if let Some(h) = unsafe { handle.as_ref() } {
        match &h.inner {
            #[cfg(target_vendor = "apple")]
            HandleInner::Metal(m) => m.set_suspended(suspended),
            HandleInner::Hostless(s) => {
                let _ = s.set_suspended(suspended);
            }
        }
    }
}

/// Stops and joins the world thread and releases the handle and wake context.
///
/// # Safety
/// `handle` must be null or a pointer returned by [`exact_world_mount`] that
/// has not already been closed.
#[no_mangle]
pub unsafe extern "C" fn exact_world_close(handle: *mut ExactWorldHandle) {
    if handle.is_null() {
        return;
    }
    // SAFETY: Ownership transfers back from the host to Rust exactly once.
    let boxed = unsafe { Box::from_raw(handle) };
    match boxed.inner {
        #[cfg(target_vendor = "apple")]
        HandleInner::Metal(m) => m.close_nonblocking(),
        HandleInner::Hostless(s) => s.close(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    struct Counters {
        signals: AtomicUsize,
        releases: AtomicUsize,
    }

    extern "C" fn on_signal(ctx: usize) {
        let c = unsafe { &*(ctx as *const Counters) };
        c.signals.fetch_add(1, Ordering::SeqCst);
    }

    extern "C" fn on_release(ctx: usize) {
        let c = unsafe { &*(ctx as *const Counters) };
        c.releases.fetch_add(1, Ordering::SeqCst);
    }

    #[test]
    fn c_abi_mount_pointer_post_take_and_close_lifecycle() {
        let counters = Box::new(Counters {
            signals: AtomicUsize::new(0),
            releases: AtomicUsize::new(0),
        });
        let ctx = (&*counters as *const Counters) as usize;
        let name = b"world";
        let handle = unsafe {
            mount_world_with_factory(
                |_| None,
                name.as_ptr(),
                name.len(),
                std::ptr::null_mut(),
                1170,
                2532,
                3.0,
                ctx,
                Some(on_signal),
                Some(on_release),
            )
        };
        assert!(!handle.is_null());

        let mut buf = vec![0u8; 4096];
        let n = unsafe { exact_world_take_record(handle, buf.as_mut_ptr(), buf.len()) };
        let initial = std::str::from_utf8(&buf[..n]).unwrap().to_string();
        assert!(initial.contains(r#""presented":true"#), "{initial}");
        assert!(initial.contains(r#""width":1170"#), "{initial}");
        assert!(counters.signals.load(Ordering::SeqCst) >= 1);

        let cmd = b"buy 0";
        unsafe {
            exact_world_pointer(handle, 0, 100.0, 200.0, 12.25);
            exact_world_pointer(handle, 2, 100.0, 200.0, 12.30);
            assert!(exact_world_post_message(handle, cmd.as_ptr(), cmd.len()));
            exact_world_resize(handle, 1290, 2796, 3.0);
            exact_world_set_visible(handle, true);
            exact_world_set_suspended(handle, false);
        }

        let mut updated = String::new();
        for _ in 0..100 {
            let n = unsafe { exact_world_take_record(handle, buf.as_mut_ptr(), buf.len()) };
            if n > 0 {
                updated = std::str::from_utf8(&buf[..n]).unwrap().to_string();
                if updated.contains(r#""taps":1"#) && updated.contains(r#""messages":1"#) {
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            updated.contains(r#""taps":1"#) && updated.contains(r#""messages":1"#),
            "expected updated record, got: {updated}"
        );

        unsafe { exact_world_close(handle) };
        assert_eq!(counters.releases.load(Ordering::SeqCst), 1);
    }
}
