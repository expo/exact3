//! Thread CPU clock accumulating user and system time, in nanoseconds.
#[cfg(target_os = "macos")]
pub fn cpu() -> u64 {
    const CLOCK_THREAD_CPUTIME_ID: u32 = 16;
    extern "C" {
        fn clock_gettime_nsec_np(clock: u32) -> u64;
    }
    // SAFETY: libSystem takes a supported clock id by value and returns nanoseconds.
    unsafe { clock_gettime_nsec_np(CLOCK_THREAD_CPUTIME_ID) }
}
#[cfg(target_os = "linux")]
pub fn cpu() -> u64 {
    use rustix::time::{clock_gettime, ClockId};
    let now = clock_gettime(ClockId::ThreadCPUTime);
    now.tv_sec as u64 * 1_000_000_000 + now.tv_nsec as u64
}
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn cpu() -> u64 {
    0
}
