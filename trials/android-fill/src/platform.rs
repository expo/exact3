use exact_engine_api::{Measurement, Metrics, Platform, StyledPlatform};
use std::{cell::Cell, rc::Rc};

/// Pin the current thread to one CPU core. Supported on Linux and Android via
/// `sched_setaffinity`; refused loudly on macOS and other targets.
#[cfg(any(target_os = "android", target_os = "linux"))]
pub fn pin_cpu(cpu: usize) -> Result<usize, String> {
    if cpu >= libc::CPU_SETSIZE as usize {
        return Err(format!(
            "CPU index {cpu} exceeds CPU_SETSIZE ({})",
            libc::CPU_SETSIZE
        ));
    }
    unsafe {
        let mut set: libc::cpu_set_t = std::mem::zeroed();
        libc::CPU_ZERO(&mut set);
        libc::CPU_SET(cpu, &mut set);
        let rc = libc::sched_setaffinity(0, std::mem::size_of::<libc::cpu_set_t>(), &set);
        if rc != 0 {
            return Err(format!(
                "sched_setaffinity(cpu={cpu}) failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        let actual = libc::sched_getcpu();
        if actual >= 0 && actual as usize != cpu {
            return Err(format!(
                "sched_setaffinity requested CPU {cpu}, but sched_getcpu reported {actual}"
            ));
        }
    }
    Ok(cpu)
}

#[cfg(not(any(target_os = "android", target_os = "linux")))]
pub fn pin_cpu(cpu: usize) -> Result<usize, String> {
    Err(format!(
        "--pin {cpu} is not supported on {}: thread CPU pinning requires sched_setaffinity on Linux or Android",
        std::env::consts::OS
    ))
}

/// CPU index currently executing this thread, where reported by the OS (`sched_getcpu`).
pub fn current_cpu() -> Option<usize> {
    #[cfg(any(target_os = "android", target_os = "linux"))]
    {
        let cpu = unsafe { libc::sched_getcpu() };
        (cpu >= 0).then_some(cpu as usize)
    }
    #[cfg(not(any(target_os = "android", target_os = "linux")))]
    {
        None
    }
}

/// Current thread CPU time in nanoseconds via `CLOCK_THREAD_CPUTIME_ID`.
pub fn thread_cpu_ns() -> u64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    let rc = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) };
    if rc == 0 {
        (ts.tv_sec as u64)
            .saturating_mul(1_000_000_000)
            .saturating_add(ts.tv_nsec as u64)
    } else {
        0
    }
}

/// Optional retired-instruction counter. Uses `proc_pid_rusage` v4 on macOS and
/// `perf_event_open(PERF_COUNT_HW_INSTRUCTIONS)` on Linux/Android when permitted,
/// degrading cleanly to `None` when the OS restricts hardware counters.
pub struct InstrCounter {
    #[cfg(any(target_os = "android", target_os = "linux"))]
    fd: Option<libc::c_int>,
}

impl InstrCounter {
    pub fn new() -> Self {
        #[cfg(any(target_os = "android", target_os = "linux"))]
        {
            Self {
                fd: open_perf_instructions(),
            }
        }
        #[cfg(not(any(target_os = "android", target_os = "linux")))]
        {
            Self {}
        }
    }

    pub fn read(&self) -> Option<InstructionSample> {
        #[cfg(target_os = "macos")]
        {
            let mut info = std::mem::MaybeUninit::<libc::rusage_info_v4>::zeroed();
            let rc = unsafe {
                libc::proc_pid_rusage(
                    std::process::id() as libc::c_int,
                    libc::RUSAGE_INFO_V4,
                    info.as_mut_ptr().cast(),
                )
            };
            if rc != 0 {
                return None;
            }
            let info = unsafe { info.assume_init() };
            (info.ri_instructions > 0).then_some(InstructionSample {
                instructions: info.ri_instructions,
            })
        }
        #[cfg(any(target_os = "android", target_os = "linux"))]
        {
            let fd = self.fd?;
            let mut sample = InstructionSample::default();
            let size = std::mem::size_of::<InstructionSample>();
            let n = unsafe { libc::read(fd, (&mut sample as *mut InstructionSample).cast(), size) };
            (n == size as isize).then_some(sample)
        }
        #[cfg(not(any(target_os = "macos", target_os = "android", target_os = "linux")))]
        {
            None
        }
    }

    pub fn instructions_since(&self, before: Option<InstructionSample>) -> Option<u64> {
        self.read()?.instructions_since(before?)
    }
}

#[cfg(any(target_os = "android", target_os = "linux"))]
impl Drop for InstrCounter {
    fn drop(&mut self) {
        if let Some(fd) = self.fd.take() {
            unsafe {
                libc::close(fd);
            }
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct InstructionSample {
    instructions: u64,
    #[cfg(any(target_os = "android", target_os = "linux"))]
    enabled: u64,
    #[cfg(any(target_os = "android", target_os = "linux"))]
    running: u64,
}

impl InstructionSample {
    fn instructions_since(self, before: Self) -> Option<u64> {
        #[cfg(any(target_os = "android", target_os = "linux"))]
        {
            let enabled = self.enabled.checked_sub(before.enabled)?;
            let running = self.running.checked_sub(before.running)?;
            if enabled == 0 || running != enabled {
                return None;
            }
        }
        self.instructions.checked_sub(before.instructions)
    }
}

#[cfg(any(target_os = "android", target_os = "linux"))]
fn open_perf_instructions() -> Option<libc::c_int> {
    // Minimal `struct perf_event_attr` prefix (Linux UAPI, ABI-stable across kernels).
    // type = PERF_TYPE_HARDWARE (0), config = PERF_COUNT_HW_INSTRUCTIONS (1),
    // flags = exclude_kernel (bit 5) | exclude_hv (bit 6).
    #[repr(C)]
    struct PerfEventAttr {
        type_: u32,
        size: u32,
        config: u64,
        sample_period: u64,
        sample_type: u64,
        read_format: u64,
        flags: u64,
        _rest: [u64; 10],
    }
    const PERF_TYPE_HARDWARE: u32 = 0;
    const PERF_COUNT_HW_INSTRUCTIONS: u64 = 1;
    const PERF_FORMAT_TOTAL_TIME_ENABLED: u64 = 1 << 0;
    const PERF_FORMAT_TOTAL_TIME_RUNNING: u64 = 1 << 1;
    const PERF_FLAG_FD_CLOEXEC: libc::c_ulong = 1 << 3;
    const EXCLUDE_KERNEL_AND_HV: u64 = (1 << 5) | (1 << 6);

    let attr = PerfEventAttr {
        type_: PERF_TYPE_HARDWARE,
        size: std::mem::size_of::<PerfEventAttr>() as u32,
        config: PERF_COUNT_HW_INSTRUCTIONS,
        sample_period: 0,
        sample_type: 0,
        read_format: PERF_FORMAT_TOTAL_TIME_ENABLED | PERF_FORMAT_TOTAL_TIME_RUNNING,
        flags: EXCLUDE_KERNEL_AND_HV,
        _rest: [0; 10],
    };
    let fd = unsafe {
        libc::syscall(
            libc::SYS_perf_event_open,
            &attr as *const PerfEventAttr,
            0 as libc::pid_t,
            -1 as libc::c_int,
            -1 as libc::c_int,
            PERF_FLAG_FD_CLOEXEC,
        )
    };
    if fd >= 0 {
        Some(fd as libc::c_int)
    } else {
        None
    }
}

/// Hostless text-measurement stand-in matching `engine/cost::Font`.
/// Real platform shaping (`TextRunShaper` / `StaticLayout`) is NOT measured here.
pub struct StandInFont {
    measures: Rc<Cell<u64>>,
}

impl StandInFont {
    pub fn new(measures: Rc<Cell<u64>>) -> Self {
        Self { measures }
    }
}

impl Platform for StandInFont {
    fn measure(&self, text: &str, size: f32, width: f32) -> Metrics {
        self.measures.set(self.measures.get() + 1);
        let natural = text.chars().count() as f32 * size * 0.5;
        let lines = if width > 0. {
            (natural / width).ceil().max(1.)
        } else {
            text.len().max(1) as f32
        };
        Metrics {
            width: natural.min(width),
            height: size * lines,
            baseline: size * 0.8,
        }
    }
}

impl StyledPlatform for StandInFont {
    fn measure(&self, r: &Measurement<'_>) -> Metrics {
        let width = match r.width {
            exact_scene::text::AxisOffer::Definite(w) => w,
            exact_scene::text::AxisOffer::MinContent => 0.,
            exact_scene::text::AxisOffer::MaxContent => f32::INFINITY,
        };
        let text: String = r.runs.iter().map(|run| run.text.as_ref()).collect();
        Platform::measure(self, &text, r.runs[0].style.font_size, width)
    }
}

#[cfg(all(test, any(target_os = "android", target_os = "linux")))]
mod tests {
    use super::*;

    #[test]
    fn seeded_multiplexed_counter_interval_is_null() {
        let before = InstructionSample {
            instructions: 100,
            enabled: 50,
            running: 25,
        };
        let full = InstructionSample {
            instructions: 140,
            enabled: 70,
            running: 45,
        };
        let partial = InstructionSample {
            instructions: 120,
            enabled: 70,
            running: 35,
        };
        assert_eq!(full.instructions_since(before), Some(40));
        assert_eq!(
            serde_json::to_value(partial.instructions_since(before)).unwrap(),
            serde_json::Value::Null
        );
    }
}
