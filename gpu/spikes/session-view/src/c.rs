//! The same mount for a host written in Swift: plain calls and plain values.
use crate::{HostLayer, Input, Mount};
use std::ffi::c_void;

/// The host's wake: a function and the context it is called with.
struct Wake(extern "C" fn(*mut c_void), *mut c_void);

// SAFETY: the host gives a function that may be called from any thread with
// this context (it only posts to the main queue).
unsafe impl Send for Wake {}

fn copy(text: &str, out: *mut u8, capacity: usize) -> usize {
    let count = text.len().min(capacity);
    if !out.is_null() && count > 0 {
        // SAFETY: the caller gave `capacity` writable bytes at `out`.
        unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), out, count) };
    }
    count
}

/// Mounts the world on `layer` (a `CAMetalLayer` the host's view owns) at
/// `width` by `height` pixels, measuring `frames` frames. Null on a refusal,
/// which is logged.
///
/// # Safety
/// `layer` is a live `CAMetalLayer`; `wake` may be called from any thread
/// with `context` until `exact_spike_end` returns.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn exact_spike_mount(
    layer: *mut c_void,
    width: u32,
    height: u32,
    frames: u32,
    wake: extern "C" fn(*mut c_void),
    context: *mut c_void,
) -> *mut Mount {
    // SAFETY: the caller's contract.
    let Some(layer) = (unsafe { HostLayer::retain(layer) }) else {
        return std::ptr::null_mut();
    };
    let wake = Wake(wake, context);
    let wake = move || {
        let wake = &wake;
        (wake.0)(wake.1)
    };
    match Mount::start(layer, [width, height], frames as usize, wake) {
        Ok(mount) => Box::into_raw(Box::new(mount)),
        Err(reason) => {
            eprintln!("spike refused: {reason}");
            std::ptr::null_mut()
        }
    }
}

/// Hands over one input with the event's own timestamp.
///
/// # Safety
/// `mount` came from `exact_spike_mount` and has not ended.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn exact_spike_input(mount: *const Mount, stamp: f64, kind: u32) {
    // SAFETY: the caller's contract.
    unsafe { &*mount }.input(Input { stamp, kind });
}

/// Copies the newest record not yet taken into `out`; zero when none waits.
///
/// # Safety
/// As `exact_spike_input`; `out` has `capacity` writable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn exact_spike_record(
    mount: *const Mount,
    out: *mut u8,
    capacity: usize,
) -> usize {
    // SAFETY: the caller's contract.
    match unsafe { &*mount }.take_record() {
        Some(record) => copy(&record, out, capacity),
        None => 0,
    }
}

/// # Safety
/// As `exact_spike_input`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn exact_spike_measuring(mount: *const Mount) -> bool {
    // SAFETY: the caller's contract.
    unsafe { &*mount }.measuring()
}

/// # Safety
/// As `exact_spike_input`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn exact_spike_finished(mount: *const Mount) -> bool {
    // SAFETY: the caller's contract.
    unsafe { &*mount }.finished()
}

/// Ends the mount and copies its report, or why it stopped, into `out`.
///
/// # Safety
/// `mount` came from `exact_spike_mount` and is not used again; `out` has
/// `capacity` writable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn exact_spike_end(
    mount: *mut Mount,
    out: *mut u8,
    capacity: usize,
) -> usize {
    // SAFETY: the caller's contract.
    let mount = unsafe { Box::from_raw(mount) };
    let text = match mount.end() {
        Ok(report) => report.to_string(),
        Err(reason) => format!("the spike stopped: {reason}"),
    };
    copy(&text, out, capacity)
}

/// The calling thread's CPU time in seconds, for the host's main-thread reading.
#[unsafe(no_mangle)]
pub extern "C" fn exact_spike_thread_cpu() -> f64 {
    crate::thread_cpu()
}
