//! Darwin's CPU clocks accumulate user and system time, in nanoseconds.
#[cfg(target_os = "macos")]
fn read(id: u32) -> u64 {
    extern "C" {
        fn clock_gettime_nsec_np(clock: u32) -> u64;
    }
    // SAFETY: libSystem takes a supported clock id by value and returns nanoseconds.
    unsafe { clock_gettime_nsec_np(id) }
}
#[cfg(not(target_os = "macos"))]
fn read(_: u32) -> u64 {
    0
}

pub fn cpu() -> u64 {
    read(16) // CLOCK_THREAD_CPUTIME_ID
}

pub fn process() -> u64 {
    read(12) // CLOCK_PROCESS_CPUTIME_ID
}
