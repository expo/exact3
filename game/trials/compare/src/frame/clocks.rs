//! Thread and process CPU clocks accumulate user and system time, in nanoseconds.
#[cfg(target_os = "macos")]
fn read(thread: bool) -> u64 {
    let id = if thread { 16 } else { 12 }; // CLOCK_THREAD_CPUTIME_ID or CLOCK_PROCESS_CPUTIME_ID
    extern "C" {
        fn clock_gettime_nsec_np(clock: u32) -> u64;
    }
    // SAFETY: libSystem takes a supported clock id by value and returns nanoseconds.
    unsafe { clock_gettime_nsec_np(id) }
}
#[cfg(target_os = "linux")]
fn read(thread: bool) -> u64 {
    use rustix::time::{clock_gettime, ClockId};
    let clock = if thread {
        ClockId::ThreadCPUTime
    } else {
        ClockId::ProcessCPUTime
    };
    let now = clock_gettime(clock);
    now.tv_sec as u64 * 1_000_000_000 + now.tv_nsec as u64
}
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn read(_: bool) -> u64 {
    0
}

pub fn cpu() -> u64 {
    read(true)
}

pub fn process() -> u64 {
    read(false)
}
