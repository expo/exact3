//! The process's retired instructions and system time, and one bracket around a closure.
//! The file reads only `std` and `libc`, so a measuring test outside this crate includes
//! it by path.
use std::time::Instant;

#[cfg(target_os = "macos")]
fn record() -> (u64, u64) {
    let mut r = std::mem::MaybeUninit::<libc::rusage_info_v4>::zeroed();
    // The SDK's v4 record is provided by libc; the kernel writes the entire record.
    let status =
        unsafe { libc::proc_pid_rusage(std::process::id() as i32, 4, r.as_mut_ptr().cast()) };
    assert_eq!(
        status, 0,
        "proc_pid_rusage failed; run on macOS with process counters available"
    );
    let r = unsafe { r.assume_init() };
    assert!(
        r.ri_instructions > 0,
        "instruction counter unavailable; use a host exposing ri_instructions"
    );
    (r.ri_instructions, r.ri_system_time)
}
#[cfg(not(target_os = "macos"))]
fn record() -> (u64, u64) {
    panic!("instruction measurements need macOS ri_instructions; run on a counter-capable host");
}
#[derive(Clone, Default)]
pub struct Cost {
    pub instructions: u64,
    pub ns: u64,
}
pub fn measured<T>(f: impl FnOnce() -> T) -> (T, Cost) {
    let (v, cost, _) = marked(f);
    (v, cost)
}
/// `measured`, with the system time billed to the process between the same two records,
/// in the record's units. The counter includes the kernel's instructions on a page the
/// bracket touches, and that work shows here: a reading's disturbance marker.
pub fn marked<T>(f: impl FnOnce() -> T) -> (T, Cost, u64) {
    let (a, before) = record();
    let t = Instant::now();
    let v = f();
    let ns = t.elapsed().as_nanos() as u64;
    let (b, after) = record();
    (
        v,
        Cost {
            instructions: b - a,
            ns,
        },
        after - before,
    )
}
