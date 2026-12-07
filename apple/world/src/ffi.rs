//! C ABI bridge for `WorldView.swift` (`apple/world/include/exact_world.h`, LLP 1187.000).
//!
//! Zero process-global state: every handle is heap-allocated and owned exclusively
//! by the mounting `WorldView` until `exact_world_close` reclaims it. All frame
//! execution runs through `exact-game-mount` + `exact-game-host` + `HostLayer`.
//! No call here waits for the frame thread. `exact_world_mount` is defined by
//! the app's world table ([`crate::world_table`]) over [`mount_c`].

use crate::{WorldAnchor, WorldHaptic, WorldRow, WorldSession, MAX_RECORD_BYTES};
use exact_game_core::PointerPhase;
use exact_game_host::ViewFacts;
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

/// Opaque handle returned by `exact_world_mount` and freed by [`exact_world_close`].
pub struct ExactWorldHandle {
    session: WorldSession,
    #[cfg(target_vendor = "apple")]
    host_layer: Option<exact_gpu_metal::HostLayer>,
}

fn decode_utf8<'a>(ptr: *const u8, len: usize) -> Option<&'a str> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: Caller passes a valid UTF-8 byte buffer of length `len` for the call duration.
    let bytes = unsafe { slice::from_raw_parts(ptr, len) };
    std::str::from_utf8(bytes).ok()
}

/// The pixels the layer is given and the facts the world is sent, from one
/// rule: each side clamped to 1..=8,192 and taken through `ViewFacts::pixels`.
fn layer_facts(width_px: u32, height_px: u32, scale: f32) -> Option<([u32; 2], ViewFacts)> {
    let facts = crate::view_facts([width_px, height_px], scale);
    facts.pixels().ok().map(|pixels| (pixels, facts))
}

/// `exact_world_mount` over `registry`, the app's world table: mounts the world
/// `WorldView` names onto `metal_layer` and returns its owned handle, or null
/// for a refusal: a surface the table does not name, a save directory that is
/// not UTF-8, a layer that cannot be configured, or, in a build without a
/// headless host, no layer. With a save directory the world's save is read
/// from it and each new one written there whole (A14). A refusal after the
/// mount returns reaches the view through [`exact_world_take_refusal`].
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
    let name = decode_utf8(surface_name, surface_name_len);
    let dir = if save_dir.is_null() {
        None
    } else {
        match decode_utf8(save_dir, save_dir_len) {
            Some(dir) => Some(Path::new(dir)),
            None => return std::ptr::null_mut(),
        }
    };
    // SAFETY: The caller's guarantees are passed on unchanged.
    unsafe { mount_with(registry, name, dir, metal_layer, pixels, scale, wake) }
}

/// [`mount_c`] with the name and the directory decoded. The wake's release
/// runs once whether the mount is refused or later closed.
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
    let Some(row) = name.and_then(|name| registry.iter().find(|row| row.surface == name)) else {
        return std::ptr::null_mut();
    };
    #[allow(unused_variables)]
    let Some((pixels, facts)) = layer_facts(pixels[0], pixels[1], scale) else {
        return std::ptr::null_mut();
    };
    let wake_fn: Arc<dyn Fn() + Send + Sync> = Arc::new(move || wake.fire());
    let store = save_dir.map(Path::to_path_buf);

    #[cfg(target_vendor = "apple")]
    if !metal_layer.is_null() {
        let Some(main) = objc2::MainThreadMarker::new() else {
            return std::ptr::null_mut();
        };
        // SAFETY: `WorldView.swift` passes an unretained live `CAMetalLayer` pointer on main.
        let layer = unsafe { &*(metal_layer as *const objc2_quartz_core::CAMetalLayer) };
        let Ok(host) = exact_gpu_metal::HostLayer::new(layer, main) else {
            return std::ptr::null_mut();
        };
        let window = crate::AppleWindow::Host(host.clone());
        let started = host
            .set_pixel_size(pixels, main)
            .and_then(|()| WorldSession::start_row(row, window, facts, wake_fn, store));
        return match started {
            Ok(session) => Box::into_raw(Box::new(ExactWorldHandle {
                session,
                host_layer: Some(host),
            })),
            Err(_) => {
                let _ = host.release();
                std::ptr::null_mut()
            }
        };
    }
    #[cfg(not(target_vendor = "apple"))]
    if !metal_layer.is_null() {
        return std::ptr::null_mut();
    }
    // With no layer only a headless host can mount; a build without one refuses.
    match WorldSession::start_row(row, crate::AppleWindow::Headless, facts, wake_fn, store) {
        Ok(session) => Box::into_raw(Box::new(ExactWorldHandle {
            session,
            #[cfg(target_vendor = "apple")]
            host_layer: None,
        })),
        Err(_) => std::ptr::null_mut(),
    }
}

/// Updates the world's drawable size and backing scale.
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
    let Some((pixels, facts)) = layer_facts(width_px, height_px, scale) else {
        return;
    };
    #[cfg(target_vendor = "apple")]
    if let Some(ref layer) = h.host_layer {
        let Some(main) = objc2::MainThreadMarker::new() else {
            return;
        };
        if layer.set_pixel_size(pixels, main).is_err() {
            return;
        }
    }
    #[cfg(not(target_vendor = "apple"))]
    let _ = pixels;
    h.session.resize_facts(facts);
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
    let Some(h) = (unsafe { handle.as_ref() }) else {
        return;
    };
    let phase = match phase {
        0 => PointerPhase::Down,
        1 => PointerPhase::Move,
        2 => PointerPhase::Up,
        _ => PointerPhase::Cancel,
    };
    h.session.pointer(phase, [x, y], timestamp_s);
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
    h.session.action(name, down, timestamp_s);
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
    h.session.post_message(msg).is_ok()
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
    let Some(json) = h.session.take_record() else {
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
    let Some(anchors) = h.session.take_anchors() else {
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
    let haptics = h.session.take_haptics();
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
    let Some(why) = h.session.take_refusal() else {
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
    unsafe { handle.as_ref() }.is_some_and(|h| h.session.ended())
}

/// Returns the cumulative number of frames presented while visible.
///
/// # Safety
/// `handle` must be null or a live pointer returned by `exact_world_mount`.
#[no_mangle]
pub unsafe extern "C" fn exact_world_frame_count(handle: *mut ExactWorldHandle) -> u64 {
    unsafe { handle.as_ref() }
        .map(|h| h.session.frame_count())
        .unwrap_or(0)
}

/// Sets view visibility (`didMoveToWindow`).
///
/// # Safety
/// `handle` must be null or a live pointer returned by `exact_world_mount`.
#[no_mangle]
pub unsafe extern "C" fn exact_world_set_visible(handle: *mut ExactWorldHandle, visible: bool) {
    if let Some(h) = unsafe { handle.as_ref() } {
        h.session.set_visible(visible);
    }
}

/// Sets lifecycle suspension (`willResignActive` / `didBecomeActive`).
///
/// # Safety
/// `handle` must be null or a live pointer returned by `exact_world_mount`.
#[no_mangle]
pub unsafe extern "C" fn exact_world_set_suspended(handle: *mut ExactWorldHandle, suspended: bool) {
    if let Some(h) = unsafe { handle.as_ref() } {
        h.session.set_suspended(suspended);
    }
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
    #[cfg(target_vendor = "apple")]
    let layer = handle.host_layer;
    handle.session.close_detached(move || {
        #[cfg(target_vendor = "apple")]
        if let Some(layer) = layer {
            dispatch2::DispatchQueue::main().exec_async(move || {
                let _ = layer.release();
            });
        }
    });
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
            session,
            #[cfg(target_vendor = "apple")]
            host_layer: None,
        }))
    }

    fn record(handle: *mut ExactWorldHandle) -> Option<String> {
        let mut buf = [0u8; 256];
        let n = unsafe { exact_world_take_record(handle, buf.as_mut_ptr(), buf.len()) };
        (n > 0).then(|| String::from_utf8(buf[..n].to_vec()).unwrap())
    }

    /// Reclaims the handle and closes its session whole, joining its thread.
    fn close_joined(handle: *mut ExactWorldHandle) -> Option<Vec<u8>> {
        unsafe { Box::from_raw(handle) }.session.close()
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
}
