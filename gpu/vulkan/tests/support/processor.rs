//! What the processor was doing while a block of frames ran on its thread: the instrument
//! of the frame readings (`examples/reading` and `probe_frame.rs`) and the reader of the rows
//! it prints (`tests/admission.rs`).
//!
//! LLP 1187 §3 holds a frame of this executor to the reference's by the cycles its thread
//! was counted for, both executors held to the most capable core. Processor time does not
//! measure the work: a thread that sleeps part of every frame may be given a smaller core
//! or a lower clock, and its time then reads the core and the clock with the work. So
//! beside a block's times a reading says where the thread ran, how fast those cores were
//! clocked, what the frame took through its drain and, where the system counts them for a
//! thread of no privilege, the instructions and cycles the thread took. It sets nothing of
//! the system: every source is a file any process may read or a call a thread makes about
//! itself, a source that cannot be read prints `-`, and the reading goes on. A block is
//! read one frame at a time, by the same timed code as the frame rows, and everything here
//! is read between two frames or at a block's two ends, outside every timed interval.
//!
//! The rows, tab-separated, each named for its process:
//!
//! - `# cores`, once: `allowed` and the cores the thread may run on, or `allowed none:` and
//!   the error that kept them from being read; the evidence of which of them is the most
//!   capable, as the kernel publishes it with nothing set (`ranked`); and `held to` and the
//!   core a held set is held to.
//! - `# counters`, once: for the thread's cycles and then for its instructions, `opened` or
//!   `none:` and the error that refused it (`perf_event_open` on itself, user mode alone,
//!   each counter by itself), and the system's `perf_event_paranoid`.
//! - `# block`, one for each measured block: the workload, `free` or `held`, the executor
//!   and the block's number; the processor, elapsed and off-processor microseconds a frame,
//!   as the frame rows read them; the busy share, processor over elapsed; the microseconds
//!   a frame from the block's first frame to the end of its drain; the core at its start and
//!   at its end (`sched_getcpu`); the frames that ended on each core; how many times the
//!   core changed between two frames' ends; the mean capacity of the cores its frames
//!   ended on; the voluntary and involuntary context switches (the thread's `status`); the
//!   mean clock in MHz, each policy's `stats/time_in_state` between the block's two ends
//!   weighted by time and the policies by the frames that ended on their cores; the clock
//!   of the thread's core at the start and at the end (`scaling_cur_freq`); an estimate of
//!   the work in millions of cycles a frame, the processor time multiplied by the mean
//!   clock; `cycles` and the count over the block's frames, the nanoseconds the counter
//!   ran and the nanoseconds it was enabled, whole numbers as the counter gave them;
//!   `instructions` and the same three; `threads` and the process's thread count at the
//!   block's start and after its drain; and `process` and then `thread` with the user and
//!   the system microseconds the process and the frame thread took between those two
//!   readings (`stat`, in ticks of 10 ms). A reading its source did not give is `-`.
//! - `# processor`, one for each executor of a set: the median, least and most over its
//!   blocks of the processor time, the busy share, the time through the drain, the
//!   capacity, the mean clock, the estimate, and the instructions and the cycles in
//!   millions a frame; then `threads` with the least and the most thread count, and
//!   `process` and `thread` with the user and system microseconds summed over the blocks.
//! - `# sampling`, once: what the reading's sampling of the clocks and the core costs the
//!   count (`sampling_row`).
//! - `# complete`, once, the last row of a `bars` process that finished (`complete_row`).
//!
//! The counters count the thread from a block's first frame to the end of its last, the
//! reading's own work on each frame with it: its four clock reads and its core read, and
//! the check of the frame's replies. That is the same code for both executors. The
//! `# sampling` row measures the clock reads and the core read; it does not repeat the
//! check of the replies, whose cost it does not give. A block's last frame is followed by
//! its drain and only then by the files of its end, so the switches, the mean clock, the
//! thread count and the process's times are of the block through its drain, and no file
//! is read while the queue drains.
//!
//! Two more are rows of a record, which its judge reads with the `# cores` row and the
//! held sets' `# block` rows (`gpu/measurements/frame_bar.rs`):
//!
//! - `held`, for each workload: a frame row's cells for the same blocks taken with the
//!   thread held to one core, then `core` and that core; or `not read:` and why.
//! - `counted`, for each workload's free set and its held set: `vulkan` and then `wgpu`,
//!   each with the median, least and most over that executor's blocks of the cycles a
//!   block was counted for, whole numbers but for a median that ends `.5`; then `blocks`
//!   and the blocks an executor, and `frames` and the frames a block. Or `none:` and why
//!   there is no count.
//!
//! A process prints its rows only once its attempt is accepted (`Attempt`): one discarded
//! for load or temperature prints what it had read as `# discarded` lines, which no reader
//! takes for a row.
use std::time::Instant;

const CPU: &str = "/sys/devices/system/cpu";

fn text(path: &str) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

/// A value at the digits its row prints, so that a row read back gives the value it was
/// printed from.
fn at(value: f64, digits: i32) -> f64 {
    let scale = 10f64.powi(digits);
    (value * scale).round() / scale
}

fn spread(values: impl Iterator<Item = f64>) -> [f64; 3] {
    let mut sorted: Vec<_> = values.collect();
    sorted.sort_by(f64::total_cmp);
    let median = (sorted[sorted.len() / 2] + sorted[(sorted.len() - 1) / 2]) / 2.;
    [median, sorted[0], sorted[sorted.len() - 1]]
}

/// The median, least and most of a column, or `-` where a block does not hold it.
pub fn triple(values: impl Iterator<Item = Option<f64>>, digits: usize) -> String {
    match values.collect::<Option<Vec<f64>>>() {
        Some(all) if !all.is_empty() => spread(all.into_iter())
            .map(|v| format!("{v:.digits$}"))
            .join(","),
        _ => "-".into(),
    }
}

fn cell(value: Option<String>) -> String {
    value.unwrap_or_else(|| "-".into())
}

/// A list of cores as the ranges it holds: `0-5,7`.
fn ranges(cores: &[usize]) -> String {
    let mut out: Vec<[usize; 2]> = vec![];
    for &core in cores {
        match out.last_mut() {
            Some(last) if last[1] + 1 == core => last[1] = core,
            _ => out.push([core, core]),
        }
    }
    let said = out.iter().map(|[from, to]| {
        if from == to {
            from.to_string()
        } else {
            format!("{from}-{to}")
        }
    });
    cell(Some(said.collect::<Vec<_>>().join(",")).filter(|list| !list.is_empty()))
}

/// A list of cores from the ranges that hold it: `0-5,7`.
fn listed(ranges: &str) -> Option<Vec<usize>> {
    let mut all = vec![];
    for range in ranges.trim().split(',') {
        let (from, to) = range.split_once('-').unwrap_or((range, range));
        all.extend(from.parse::<usize>().ok()?..=to.parse().ok()?);
    }
    Some(all)
}

/// What a thread asks of itself.
#[cfg(any(target_os = "android", target_os = "linux"))]
mod thread {
    use rustix::thread::{CpuSet, sched_getaffinity, sched_getcpu, sched_setaffinity};

    pub fn core() -> Option<usize> {
        Some(sched_getcpu())
    }

    /// The cores the calling thread may run on, or the error that kept them unread.
    pub fn allowed() -> Result<Vec<usize>, String> {
        let set = sched_getaffinity(None).map_err(|e| format!("errno {}", e.raw_os_error()))?;
        Ok((0..CpuSet::MAX_CPU)
            .filter(|&core| set.is_set(core))
            .collect())
    }

    /// Lets the calling thread, and no other, run on these cores alone.
    pub fn allow(cores: &[usize]) -> bool {
        let mut set = CpuSet::new();
        cores.iter().for_each(|&core| set.set(core));
        sched_setaffinity(None, &set).is_ok()
    }
}

#[cfg(not(any(target_os = "android", target_os = "linux")))]
mod thread {
    pub fn core() -> Option<usize> {
        None
    }

    pub fn allowed() -> Result<Vec<usize>, String> {
        Err("no affinity on this system".into())
    }

    pub fn allow(_: &[usize]) -> bool {
        false
    }
}

/// The time a frequency policy has spent at each frequency: kHz, and ticks of 10 ms.
pub type States = Vec<[u64; 2]>;

fn states(policy: &str) -> Option<States> {
    let text = text(&format!("{CPU}/cpufreq/{policy}/stats/time_in_state"))?;
    let rows = text.lines().map(|line| {
        let mut fields = line.split_whitespace().map(|field| field.parse().ok());
        Some([fields.next()??, fields.next()??])
    });
    rows.collect()
}

/// A policy's mean frequency in kHz between two readings of its states, each frequency
/// weighted by the time spent at it. None where no time passed on the policy's clock.
pub fn mean_khz(from: &States, to: &States) -> Option<f64> {
    let (mut ticks, mut sum) = (0, 0);
    for [khz, until] in to {
        let since = from
            .iter()
            .find(|was| was[0] == *khz)
            .map_or(0, |was| was[1]);
        let spent = until.checked_sub(since)?;
        ticks += spent;
        sum += khz * spent;
    }
    (ticks > 0).then(|| sum as f64 / ticks as f64)
}

/// The thread's voluntary and involuntary context switches so far.
fn switches() -> Option<[u64; 2]> {
    let status = text("/proc/thread-self/status")?;
    let count = |name: &str| {
        let line = status.lines().find_map(|line| line.strip_prefix(name))?;
        line.trim().parse().ok()
    };
    Some([
        count("voluntary_ctxt_switches:")?,
        count("nonvoluntary_ctxt_switches:")?,
    ])
}

/// The process's threads now.
fn threads() -> Option<u32> {
    let status = text("/proc/self/status")?;
    let line = status.lines().find_map(|l| l.strip_prefix("Threads:"))?;
    line.trim().parse().ok()
}

/// The user and the system microseconds a `stat` file gives so far: its fourteenth and
/// fifteenth fields, in ticks of 10 ms.
fn spent(stat: &str) -> Option<[u64; 2]> {
    let stat = text(stat)?;
    // The second field is a name in brackets, which may hold a space.
    let mut fields = stat.rsplit_once(')')?.1.split_whitespace().skip(11);
    let mut micros = || Some(fields.next()?.parse::<u64>().ok()? * 10_000);
    Some([micros()?, micros()?])
}

/// One of a hybrid processor's two lists of its cores, as the kernel publishes it.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Class {
    /// The kernel publishes no such list.
    #[default]
    Absent,
    Listed(Vec<usize>),
    /// The list is there and was not read.
    Unread,
}

/// What a process reads of its cores once, with nothing of the system set.
#[derive(Clone, Debug, Default)]
pub struct System {
    /// The cores the thread may run on (`sched_getaffinity`), or the error that kept them
    /// unread.
    pub allowed: Option<Result<Vec<usize>, String>>,
    /// Each present core's `cpu_capacity`.
    pub capacities: Vec<Option<u32>>,
    /// A hybrid processor's own lists of its performance cores and of its others
    /// (`/sys/devices/cpu_core/cpus` and `/sys/devices/cpu_atom/cpus`).
    pub classes: [Class; 2],
    /// Each present core's `cpufreq/cpuinfo_max_freq`, in kHz.
    pub greatest: Vec<Option<u64>>,
    /// Each present core's processor identity (`identities`).
    pub identities: Vec<Option<String>>,
    /// Each present core's cache sizes, its `cache/index*/size` in the order of their
    /// numbers.
    pub caches: Vec<Option<String>>,
    /// Whether `/proc/cpuinfo` says the cores are a hypervisor's.
    pub guest: bool,
    /// The core the thread is on.
    pub on: Option<usize>,
}

/// The fields of a core's part of `/proc/cpuinfo` that name its kind.
const IDENTITY: [&str; 9] = [
    "vendor_id",
    "cpu family",
    "model",
    "stepping",
    "CPU implementer",
    "CPU architecture",
    "CPU variant",
    "CPU part",
    "CPU revision",
];

/// Each core of a `/proc/cpuinfo` with its processor identity, the fields of `IDENTITY`
/// its part holds as `name=value` with `_` for a space, and whether any core's flags name
/// a hypervisor.
pub fn identities(cpuinfo: &str) -> (Vec<(usize, String)>, bool) {
    let (mut each, mut guest) = (vec![], false);
    for part in cpuinfo.split("\n\n") {
        let fields = part.lines().filter_map(|line| line.split_once(':'));
        let fields: Vec<(&str, &str)> = fields.map(|(k, v)| (k.trim(), v.trim())).collect();
        let field = |named: &str| fields.iter().find(|(k, _)| *k == named).map(|(_, v)| *v);
        let flags = field("flags").unwrap_or_default();
        guest |= flags.split(' ').any(|flag| flag == "hypervisor");
        let Some(core) = field("processor").and_then(|n| n.parse().ok()) else {
            continue;
        };
        let named = IDENTITY.iter().filter_map(|name| {
            let value = field(name)?.replace(char::is_whitespace, "_");
            Some(format!("{}={value}", name.replace(' ', "_")))
        });
        each.push((core, named.collect::<Vec<_>>().join(",")));
    }
    (each, guest)
}

/// The one reading every allowed core gives, or why there is none: a core that gives
/// none, or two that differ.
fn alike<T: Clone + PartialEq>(
    allowed: &[usize],
    each: &[Option<T>],
    named: &str,
) -> Result<T, String> {
    let of = |core: usize| each.get(core).cloned().flatten();
    let none = |core: usize| format!("core {core} gives no {named}");
    let first = of(allowed[0]).ok_or_else(|| none(allowed[0]))?;
    for &core in &allowed[1..] {
        if of(core).ok_or_else(|| none(core))? != first {
            return Err(format!("cores {} and {core} differ in {named}", allowed[0]));
        }
    }
    Ok(first)
}

impl System {
    /// Reads them, on the thread that will run the frames.
    pub fn read() -> Self {
        let present = |core: &usize| std::path::Path::new(&format!("{CPU}/cpu{core}")).exists();
        let cores: Vec<usize> = (0..1024).take_while(present).collect();
        let of = |file: &str| -> Vec<Option<u64>> {
            let read = |core: &usize| text(&format!("{CPU}/cpu{core}/{file}"));
            let number = |text: Option<String>| text?.trim().parse::<u64>().ok();
            cores.iter().map(|core| number(read(core))).collect()
        };
        let capacities = of("cpu_capacity").into_iter();
        let capacities = capacities.map(|c| c?.try_into().ok());
        // A list that is there and cannot be read is not a list that is absent.
        let class = |named: &str| {
            let there = std::path::Path::new("/sys/devices").join(named);
            match text(&format!("/sys/devices/{named}/cpus")) {
                Some(list) => listed(&list).map_or(Class::Unread, Class::Listed),
                None if there.try_exists().unwrap_or(true) => Class::Unread,
                None => Class::Absent,
            }
        };
        let (named, guest) =
            text("/proc/cpuinfo").map_or_else(Default::default, |t| identities(&t));
        let identity = |core: &usize| {
            let (_, identity) = named.iter().find(|(of, _)| of == core)?;
            Some(identity.clone()).filter(|identity| !identity.is_empty())
        };
        let caches = |core: &usize| -> Option<String> {
            let index = |n: &usize| format!("{CPU}/cpu{core}/cache/index{n}");
            let there = (0..64).take_while(|n| std::path::Path::new(&index(n)).exists());
            let size = |n| Some(text(&format!("{}/size", index(&n)))?.trim().to_owned());
            let sizes = there.map(size).collect::<Option<Vec<String>>>()?;
            let whole = |size: &String| !size.is_empty() && !size.contains(char::is_whitespace);
            (!sizes.is_empty() && sizes.iter().all(whole)).then(|| sizes.join(","))
        };
        Self {
            allowed: Some(thread::allowed()),
            capacities: capacities.collect(),
            classes: [class("cpu_core"), class("cpu_atom")],
            greatest: of("cpufreq/cpuinfo_max_freq"),
            identities: cores.iter().map(identity).collect(),
            caches: cores.iter().map(caches).collect(),
            guest,
            on: thread::core(),
        }
    }

    /// The evidence of which allowed core is the most capable, as a `# cores` row carries
    /// it for the judge to check, and the core a held set is held to. In order:
    ///
    /// - `capacity` and each present core's, `-` for a core that names none, where any
    ///   allowed core names one: held to the allowed core of greatest capacity, the last of
    ///   equals. An allowed core that names none beside one that does may be the larger,
    ///   and the judge reads no bar from such a row.
    /// - `single`, where the thread may run on one core: it needs no ranking.
    /// - `classes core` and the performance cores, then `atom` and the others, where a
    ///   hybrid processor publishes both lists: held to the last allowed performance core.
    ///   Where the thread may run on none it is held to the core it is on, which the row
    ///   does not establish, and the judge reads no bar.
    /// - `symmetric`, where there is neither list and every allowed core is alike in each
    ///   thing the kernel publishes of its kind, with what was compared: `cpuinfo_max_freq`
    ///   and the one greatest frequency, `cpuinfo` and the one processor identity, `cache`
    ///   and the one list of cache sizes, then `on` and those cores. Any allowed core is
    ///   the most capable, and the thread is held to the one it is on.
    /// - `none:` and why, where the kernel ranks the cores by none of these: one list of
    ///   the two read and not the other, a virtual machine, a core that gives one of the
    ///   three no reading, or two cores that differ in one. The thread is still held to
    ///   the core it is on, and the judge reads no bar.
    pub fn ranked(&self) -> (String, Option<usize>) {
        let allowed = match &self.allowed {
            Some(Ok(allowed)) if !allowed.is_empty() => allowed,
            _ => return ("none: its allowed cores were not read".into(), None),
        };
        let on = self.on.filter(|on| allowed.contains(on));
        let on = on.or(allowed.last().copied());
        let capacity = |core: &usize| self.capacities.get(*core).copied().flatten();
        let named = allowed.iter().filter_map(|c| Some((capacity(c)?, *c)));
        if let Some((_, most)) = named.max() {
            let each = self.capacities.iter();
            let each: Vec<_> = each.map(|c| cell(c.map(|c| c.to_string()))).collect();
            return (format!("capacity {}", each.join(",")), Some(most));
        }
        if let [only] = allowed[..] {
            return ("single".into(), Some(only));
        }
        match &self.classes {
            [Class::Listed(performance), Class::Listed(others)] => {
                let most = allowed.iter().rfind(|c| performance.contains(c)).copied();
                let said = format!(
                    "classes core {} atom {}",
                    ranges(performance),
                    ranges(others)
                );
                return (said, most.or(on));
            }
            [Class::Absent, Class::Absent] => {}
            _ => {
                let why = "one list of a hybrid processor's cores was read and not the other";
                return (format!("none: {why}"), on);
            }
        }
        if self.guest {
            let why = "a virtual machine, by the hypervisor flag of /proc/cpuinfo";
            return (format!("none: {why}"), on);
        }
        let compared = || -> Result<String, String> {
            let khz = alike(allowed, &self.greatest, "cpuinfo_max_freq")?;
            let identity = alike(allowed, &self.identities, "processor identity")?;
            let caches = alike(allowed, &self.caches, "cache sizes")?;
            Ok(format!(
                "symmetric cpuinfo_max_freq {khz} cpuinfo {identity} cache {caches} on {}",
                ranges(allowed)
            ))
        };
        (compared().unwrap_or_else(|why| format!("none: {why}")), on)
    }
}

/// Opens the thread's cycles and then its instructions, each by itself, with `open`: one
/// refused leaves the other counting, and keeps its error number.
pub fn counters(
    open: impl Fn(u64) -> Result<std::fs::File, i32>,
) -> [Result<std::fs::File, String>; 2] {
    [0, 1].map(|event| open(event).map_err(|errno| format!("errno {errno}")))
}

/// The row a process prints last, once it has finished: the judge reads no bar from a
/// process whose rows do not end with it.
pub fn complete_row(process: usize) -> String {
    format!("# complete\t{process}")
}

/// The two counters of a thread, in the order of a block's cells after them.
pub const COUNTERS: [&str; 2] = ["cycles", "instructions"];

/// What one process reads its blocks from.
pub struct Sources {
    system: System,
    /// The `# cores` row's evidence, and the core a held set is held to.
    ranked: (String, Option<usize>),
    /// Each frequency policy's name and the cores it clocks.
    policies: Vec<(String, Vec<usize>)>,
    /// The thread's cycles and its instructions, each a counter by itself that reads its
    /// count and the nanoseconds it was enabled and running, or why there is none.
    counters: [Result<std::fs::File, String>; 2],
}

/// A counter's count, and the nanoseconds it has been enabled and running.
fn counted(mut counter: &std::fs::File) -> Option<[u64; 3]> {
    let mut words = [[0; 8]; 3];
    let bytes = words.as_flattened_mut();
    if std::io::Read::read(&mut counter, bytes).ok()? != bytes.len() {
        return None;
    }
    Some(words.map(u64::from_ne_bytes))
}

/// What is read at a block's start and again after its drain, from files.
struct Files {
    khz: Option<u64>,
    switches: Option<[u64; 2]>,
    states: Vec<Option<States>>,
    threads: Option<u32>,
    /// The user and system microseconds of the process, then of the thread.
    spent: [Option<[u64; 2]>; 2],
}

/// One end of a block's frames: the counters and the clock are read nearest the frames.
struct End {
    at: Instant,
    core: Option<usize>,
    counted: [Option<[u64; 3]>; 2],
}

impl Sources {
    /// Reads what does not change in a process, on the thread that will run the frames.
    /// `counters` are the thread's cycles and then its instructions.
    pub fn new(counters: [Result<std::fs::File, String>; 2]) -> Self {
        Self::of(System::read(), counters)
    }

    /// The same of a system already read, or one a test states.
    pub fn of(system: System, counters: [Result<std::fs::File, String>; 2]) -> Self {
        let mut policies = vec![];
        let listed = std::fs::read_dir(format!("{CPU}/cpufreq"));
        for entry in listed.into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let cores = text(&format!("{CPU}/cpufreq/{name}/related_cpus")).unwrap_or_default();
            let cores = cores.split_whitespace();
            let cores: Vec<usize> = cores.filter_map(|core| core.parse().ok()).collect();
            if name.starts_with("policy") && !cores.is_empty() {
                policies.push((name, cores));
            }
        }
        policies.sort_by_key(|(_, cores)| cores[0]);
        Self {
            ranked: system.ranked(),
            system,
            policies,
            counters,
        }
    }

    /// The `# cores` and `# counters` rows.
    pub fn rows(&self, process: usize) -> [String; 2] {
        let allowed = match &self.system.allowed {
            Some(Ok(allowed)) => ranges(allowed),
            Some(Err(why)) => format!("none: {why}"),
            None => "none: unread".into(),
        };
        let (evidence, most) = &self.ranked;
        let counters = COUNTERS.iter().zip(&self.counters);
        let counters = counters.map(|(name, counter)| match counter {
            Ok(_) => format!("{name} opened"),
            Err(why) => format!("{name} none: {why}"),
        });
        let paranoid = text("/proc/sys/kernel/perf_event_paranoid");
        [
            format!(
                "# cores\t{process}\tallowed {allowed}\t{evidence}\theld to {}",
                cell(most.map(|core| core.to_string()))
            ),
            format!(
                "# counters\t{process}\t{}\tperf_event_paranoid {}",
                counters.collect::<Vec<_>>().join("\t"),
                cell(paranoid.map(|level| level.trim().to_owned()))
            ),
        ]
    }

    /// Holds the calling thread to the core its `# cores` row names, until what this
    /// returns is dropped, or says why it is not held. Nothing else is asked of the system,
    /// and a thread may ask this of itself. A thread made while it is held is held with it.
    pub fn hold(&self) -> Result<Held, String> {
        let allowed = match &self.system.allowed {
            Some(Ok(allowed)) => allowed.clone(),
            Some(Err(why)) => return Err(format!("its allowed cores were not read: {why}")),
            None => return Err("its allowed cores were not read".into()),
        };
        let held = self.ranked.1.filter(|&core| thread::allow(&[core]));
        match held.filter(|&core| thread::core() == Some(core)) {
            Some(core) => Ok(Held(allowed, core)),
            None => {
                thread::allow(&allowed);
                Err("the thread was not held".into())
            }
        }
    }

    /// Why the thread's cycles are not counted, where they are not.
    pub fn uncounted(&self) -> Option<&str> {
        self.counters[0].as_ref().err().map(String::as_str)
    }

    fn counted(&self) -> [Option<[u64; 3]>; 2] {
        let read = |counter: &Result<std::fs::File, String>| counted(counter.as_ref().ok()?);
        [read(&self.counters[0]), read(&self.counters[1])]
    }

    fn files(&self, core: Option<usize>) -> Files {
        let khz = |core| text(&format!("{CPU}/cpu{core}/cpufreq/scaling_cur_freq"));
        let states = self.policies.iter().map(|(name, _)| states(name));
        Files {
            khz: core.and_then(khz).and_then(|khz| khz.trim().parse().ok()),
            switches: switches(),
            states: states.collect(),
            threads: threads(),
            spent: [spent("/proc/self/stat"), spent("/proc/thread-self/stat")],
        }
    }

    /// A block begins with the next frame.
    pub fn begin(&self) -> Reading<'_> {
        let core = thread::core();
        let files = self.files(core);
        let counted = self.counted();
        Reading {
            sources: self,
            last: core,
            from: End {
                at: Instant::now(),
                core,
                counted,
            },
            files,
            nanos: [0; 2],
            frames: 0,
            cores: vec![],
            changes: 0,
        }
    }
}

/// A thread held to one core, and let back onto the cores it was allowed when dropped.
pub struct Held(Vec<usize>, usize);

impl Held {
    /// The core the thread is held to.
    pub fn core(&self) -> usize {
        self.1
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        thread::allow(&self.0);
    }
}

/// A block in progress.
pub struct Reading<'a> {
    sources: &'a Sources,
    from: End,
    files: Files,
    nanos: [u64; 2],
    frames: u64,
    last: Option<usize>,
    cores: Vec<(usize, u32)>,
    changes: u32,
}

impl<'a> Reading<'a> {
    /// One frame ended: its processor and elapsed microseconds, as a block of one frame
    /// read them, and the core its thread is on now.
    pub fn frame(&mut self, times: [f64; 3]) {
        for (sum, micros) in self.nanos.iter_mut().zip(times) {
            *sum += (micros * 1000.).round() as u64;
        }
        self.frames += 1;
        self.place(1);
    }

    /// The thread's core read once more, as each frame's end reads it, for no frame: what
    /// the `# sampling` row's blocks repeat.
    pub fn again(&mut self) {
        self.place(0);
    }

    fn place(&mut self, frames: u32) {
        let Some(core) = thread::core() else { return };
        self.changes += u32::from(self.last.replace(core) != Some(core));
        match self.cores.iter_mut().find(|(seen, _)| *seen == core) {
            Some((_, seen)) => *seen += frames,
            None => self.cores.push((core, frames)),
        }
    }

    /// The block's last frame has ended, and its drain begins. Nothing is read here but
    /// the clock, the counters and the thread's core.
    pub fn end(self) -> Ended<'a> {
        let to = End {
            at: Instant::now(),
            counted: self.sources.counted(),
            core: thread::core(),
        };
        Ended(self, to)
    }
}

/// A block whose frames have ended.
pub struct Ended<'a>(Reading<'a>, End);

impl Ended<'_> {
    /// The block's drain has ended: its time is taken, and then the files are read.
    pub fn drained(self) -> Block {
        let Ended(read, to) = self;
        let (sources, from) = (read.sources, &read.from);
        let frames = read.frames.max(1);
        let through = (from.at.elapsed().as_nanos() / u128::from(frames)) as f64 / 1000.;
        let (before, after) = (&read.files, sources.files(to.core));
        let [cpu, wall] = read.nanos;
        let mut cores = read.cores;
        cores.sort();
        let over = |of: &dyn Fn(usize) -> Option<f64>| -> Option<f64> {
            let weighed = cores
                .iter()
                .map(|&(core, n)| Some(of(core)? * f64::from(n)));
            let sum = weighed.sum::<Option<f64>>()?;
            (!cores.is_empty()).then_some(sum / frames as f64)
        };
        let capacity = over(&|core| sources.system.capacities.get(core).copied()?.map(f64::from));
        let clocks = before.states.iter().zip(&after.states);
        let clocks: Vec<Option<f64>> = clocks
            .map(|(from, to)| mean_khz(from.as_ref()?, to.as_ref()?))
            .collect();
        let policy = |core| {
            sources
                .policies
                .iter()
                .position(|(_, of)| of.contains(&core))
        };
        let khz = over(&|core| clocks[policy(core)?]);
        let switches = before.switches.zip(after.switches);
        // Whole numbers as the counter gave them: nothing is divided or rounded here.
        let counted = [0, 1].map(|counter| {
            let (from, to) = (from.counted[counter]?, to.counted[counter]?);
            Some([0, 2, 1].map(|word| to[word].wrapping_sub(from[word])))
        });
        let spent = [0, 1].map(|of| {
            let (from, to) = (before.spent[of]?, after.spent[of]?);
            Some([0, 1].map(|mode| to[mode].saturating_sub(from[mode])))
        });
        Block {
            frames,
            times: [cpu, wall, wall.saturating_sub(cpu)].map(|t| t as f64 / (1000 * frames) as f64),
            drained: through,
            ends: [from.core, to.core],
            cores,
            changes: read.changes,
            capacity: capacity.map(|c| at(c, 2)),
            switches: switches.map(|(from, to)| [0, 1].map(|s| to[s].saturating_sub(from[s]))),
            mhz: khz.map(|khz| at(khz / 1000., 3)),
            clocks: [before.khz, after.khz].map(|khz| khz.map(|khz| khz as f64 / 1000.)),
            counted,
            threads: before.threads.zip(after.threads).map(|(a, b)| [a, b]),
            spent,
        }
    }
}

/// What one block read.
#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    /// Its frames.
    pub frames: u64,
    /// The processor, elapsed and off-processor microseconds a frame.
    pub times: [f64; 3],
    /// The microseconds a frame from the block's first frame to the end of its drain.
    pub drained: f64,
    /// The core at the block's start and at its end.
    pub ends: [Option<usize>; 2],
    /// The frames that ended on each core.
    pub cores: Vec<(usize, u32)>,
    pub changes: u32,
    pub capacity: Option<f64>,
    /// Voluntary and involuntary context switches.
    pub switches: Option<[u64; 2]>,
    pub mhz: Option<f64>,
    /// The clock of the thread's core at the block's start and after its drain, in MHz.
    pub clocks: [Option<f64>; 2],
    /// The thread's cycles and then its instructions: each counter's count over the
    /// block's frames, the nanoseconds it ran and the nanoseconds it was enabled.
    pub counted: [Option<[u64; 3]>; 2],
    /// The process's threads at the block's start and after its drain.
    pub threads: Option<[u32; 2]>,
    /// The user and system microseconds the process took between those, then the thread.
    pub spent: [Option<[u64; 2]>; 2],
}

/// A column's cell of whole numbers, or `-`.
fn whole<const N: usize>(named: &str, of: Option<[u64; N]>) -> String {
    let of = of.map(|of| of.map(|n| n.to_string()).join(","));
    format!("{named} {}", cell(of))
}

impl Block {
    pub fn busy(&self) -> f64 {
        self.times[0] / self.times[1]
    }

    /// An estimate of the work, in millions of cycles a frame: the processor time
    /// multiplied by the mean clock.
    pub fn estimate(&self) -> Option<f64> {
        self.mhz.map(|mhz| self.times[0] * mhz / 1e6)
    }

    /// A counter's count in millions a frame, to print beside the whole numbers.
    fn millions(&self, counter: usize) -> Option<f64> {
        self.counted[counter].map(|[count, ..]| count as f64 / self.frames as f64 / 1e6)
    }

    /// The block's row. `of` is its process, workload, set and executor, tab-separated.
    pub fn row(&self, of: &str, n: usize) -> String {
        let core = |core: Option<usize>| cell(core.map(|core| core.to_string()));
        let cores = self.cores.iter().map(|(core, n)| format!("{core}:{n}"));
        let cores = cell(Some(cores.collect::<Vec<_>>().join(",")).filter(|c| !c.is_empty()));
        let switched = |which: usize| cell(self.switches.map(|s| s[which].to_string()));
        let mhz = |mhz: Option<f64>| cell(mhz.map(|mhz| format!("{mhz:.3}")));
        let [cpu, wall, off] = self.times.map(|t| format!("{t:.5}"));
        let cells = [
            format!("# block\t{of}\t{n}"),
            cpu,
            wall,
            off,
            format!("{:.4}", self.busy()),
            format!("{:.3}", self.drained),
            core(self.ends[0]),
            core(self.ends[1]),
            cores,
            self.changes.to_string(),
            cell(self.capacity.map(|c| format!("{c:.2}"))),
            switched(0),
            switched(1),
            mhz(self.mhz),
            mhz(self.clocks[0]),
            mhz(self.clocks[1]),
            cell(self.estimate().map(|e| format!("{e:.4}"))),
            whole(COUNTERS[0], self.counted[0]),
            whole(COUNTERS[1], self.counted[1]),
            whole("threads", self.threads.map(|t| t.map(u64::from))),
            whole("process", self.spent[0]),
            whole("thread", self.spent[1]),
        ];
        cells.join("\t")
    }
}

/// The `# processor` row of one executor's blocks of a set.
pub fn summary(of: &str, blocks: &[Block]) -> String {
    let column =
        |digits: usize, of: &dyn Fn(&Block) -> Option<f64>| triple(blocks.iter().map(of), digits);
    let threads = blocks.iter().map(|b| b.threads).collect::<Option<Vec<_>>>();
    let threads = threads.filter(|all| !all.is_empty()).map(|all| {
        let all = all.as_flattened();
        [all.iter().min(), all.iter().max()].map(|n| u64::from(*n.unwrap()))
    });
    let summed = |of: usize| {
        let each = blocks.iter().map(|b| b.spent[of]);
        let each = each.collect::<Option<Vec<_>>>()?;
        Some([0, 1].map(|mode| each.iter().map(|spent| spent[mode]).sum::<u64>()))
    };
    let cells = [
        format!("# processor\t{of}"),
        column(5, &|b| Some(b.times[0])),
        column(4, &|b| Some(b.busy())),
        column(3, &|b| Some(b.drained)),
        column(2, &|b| b.capacity),
        column(3, &|b| b.mhz),
        column(4, &|b| b.estimate()),
        column(6, &|b| b.millions(1)),
        column(6, &|b| b.millions(0)),
        whole("threads", threads),
        whole("process", summed(0)),
        whole("thread", summed(1)),
    ];
    cells.join("\t")
}

/// The median, least and most of whole numbers, the median exact: it ends `.5` where the
/// two middle numbers' sum is odd.
fn exact(mut of: Vec<u64>) -> String {
    of.sort_unstable();
    let twice = u128::from(of[of.len() / 2]) + u128::from(of[(of.len() - 1) / 2]);
    let half = if twice % 2 == 1 { ".5" } else { "" };
    format!("{}{half},{},{}", twice / 2, of[0], of[of.len() - 1])
}

/// The executors of the bars' reading, as its rows name them: this one and the reference.
pub const EXECUTORS: [&str; 2] = ["vulkan", "wgpu"];

/// The `counted` row of one set: `of` is its process, workload and `free` or `held`, `read`
/// this executor's blocks and then the reference's, and `uncounted` why the thread has no
/// counter of its cycles. Its cells are each executor's name with the median, least and
/// most over its blocks of the cycles a block was counted for, whole as the counter gave
/// them, then the blocks an executor and the frames a block. A set with a block that holds
/// no count says so and gives none. Whether a count is of all the thread's time is not
/// said here: the blocks' rows hold the nanoseconds, and the judge reads them.
pub fn counted_row(of: &str, read: [&[Block]; 2], uncounted: Option<&str>) -> String {
    if let Some(why) = uncounted {
        return format!("counted\t{of}\tnone: {why}");
    }
    let cycles = |of: &[Block]| -> Option<Vec<u64>> {
        let each = of.iter().map(|b| b.counted[0].map(|[count, ..]| count));
        each.collect::<Option<Vec<_>>>()
            .filter(|all| !all.is_empty())
    };
    let (Some(ours), Some(reference)) = (cycles(read[0]), cycles(read[1])) else {
        return format!("counted\t{of}\tnone: a block was not counted");
    };
    format!(
        "counted\t{of}\t{} {}\t{} {}\tblocks {}\tframes {}",
        EXECUTORS[0],
        exact(ours),
        EXECUTORS[1],
        exact(reference),
        read[0].len(),
        read[0][0].frames
    )
}

/// The `# sampling` row: what the reading's sampling of the clocks and the core costs a
/// frame's count; the check of a frame's replies is not in it. `plain`
/// are the cycles blocks of `frames` frames were counted for, each with the nanoseconds
/// its counter ran and was enabled, and `more` those of blocks that took the sampling
/// `times` more times each frame. One sampling is the difference of the two medians over
/// the frames and the times, in cycles a frame, and the row gives it beside the plain
/// frame's count and as a share of it; `nanos` is the processor time one sampling took,
/// the kernel's part with it. Blocks that were not counted whole give no cost.
pub fn sampling_row(
    of: &str,
    [plain, more]: [&[Option<[u64; 3]>]; 2],
    (times, frames): (u64, u64),
    nanos: f64,
) -> String {
    let whole = |of: &[Option<[u64; 3]>]| -> Option<f64> {
        let counted =
            |block: &Option<[u64; 3]>| block.filter(|[_, ran, enabled]| *ran > 0 && ran == enabled);
        let mut counts: Vec<u64> = of
            .iter()
            .map(|b| Some(counted(b)?[0]))
            .collect::<Option<_>>()?;
        counts.sort_unstable();
        let middle = [
            counts.get(counts.len() / 2)?,
            &counts[(counts.len() - 1) / 2],
        ];
        Some((*middle[0] as f64 + *middle[1] as f64) / 2. / frames as f64)
    };
    let cost = match (whole(plain), whole(more)) {
        (Some(plain), Some(more)) => {
            let one = (more - plain) / times as f64;
            format!(
                "{one:.1} cycles a sampling\t{plain:.1} cycles a frame\t{:.6} of the frame",
                one / plain
            )
        }
        _ => "none: a block was not counted whole".into(),
    };
    format!(
        "# sampling\t{of}\t{times} more a frame\t{cost}\t{nanos:.1} ns of processor time a sampling"
    )
}

/// The rows one attempt at a process's reading has said. They are a record's only once the
/// attempt is accepted: an attempt discarded for load or temperature is taken again under
/// the same process number, and a record holds each of a process's rows once.
#[derive(Default)]
pub struct Attempt(Vec<String>);

impl Attempt {
    pub fn say(&mut self, row: String) {
        self.0.push(row);
    }

    /// The attempt's rows, to print.
    pub fn accepted(self) -> Vec<String> {
        self.0
    }

    /// What a discarded attempt prints in place of its rows: why, and each row as a line no
    /// reader takes for a row.
    pub fn discarded(self, why: &str) -> Vec<String> {
        let rows = self.0.into_iter().map(|row| format!("# discarded\t{row}"));
        std::iter::once(format!("# discarded\t{why}"))
            .chain(rows)
            .collect()
    }
}

/// One executor's blocks of one set of a record, in the order they were read.
#[derive(Debug)]
pub struct Set {
    pub process: String,
    pub workload: String,
    pub held: bool,
    pub executor: String,
    pub blocks: Vec<Block>,
}

impl Set {
    fn named(&self) -> (&str, &str, bool, &str) {
        (&self.process, &self.workload, self.held, &self.executor)
    }

    fn of(&self) -> String {
        let set = if self.held { "held" } else { "free" };
        let Self {
            process,
            workload,
            executor,
            ..
        } = self;
        format!("{process}\t{workload}\t{set}\t{executor}")
    }
}

fn read<T: std::str::FromStr>(cell: &str) -> Result<T, String> {
    cell.parse().map_err(|_| format!("{cell:?} is no reading"))
}

fn or_none<T: std::str::FromStr>(cell: &str) -> Result<Option<T>, String> {
    if cell == "-" {
        Ok(None)
    } else {
        read(cell).map(Some)
    }
}

/// A cell of whole numbers after its name, or `-`.
fn wholes<const N: usize>(cell: &str, named: &str) -> Result<Option<[u64; N]>, String> {
    let lacking = || format!("{cell:?} is no {named} cell");
    let of = cell.strip_prefix(named).and_then(|c| c.strip_prefix(' '));
    let of = of.ok_or_else(lacking)?;
    if of == "-" {
        return Ok(None);
    }
    let each = of.split(',').map(read).collect::<Result<Vec<u64>, _>>()?;
    each.try_into().map(Some).map_err(|_| lacking())
}

/// A `# block` row's cells after its number, as a block of `frames` frames.
fn block(cells: &[&str], frames: u32) -> Result<Block, String> {
    let [
        cpu,
        wall,
        off,
        busy,
        drained,
        from,
        to,
        cores,
        changes,
        capacity,
        rest @ ..,
    ] = cells
    else {
        return Err("a block row is not of its 21 readings".into());
    };
    let [
        voluntary,
        involuntary,
        mhz,
        before,
        after,
        estimate,
        cycles,
        instructions,
        threads,
        process,
        thread,
    ] = rest
    else {
        return Err("a block row is not of its 21 readings".into());
    };
    let seen = |pair: &str| -> Result<(usize, u32), String> {
        let (core, frames) = pair.split_once(':').ok_or(format!("{pair:?} is no core"))?;
        Ok((read(core)?, read(frames)?))
    };
    let cores = match *cores {
        "-" => vec![],
        cores => cores.split(',').map(seen).collect::<Result<_, _>>()?,
    };
    let threads = wholes::<2>(threads, "threads")?;
    let this = Block {
        frames: u64::from(frames),
        times: [read(cpu)?, read(wall)?, read(off)?],
        drained: read(drained)?,
        ends: [or_none(from)?, or_none(to)?],
        cores,
        changes: read(changes)?,
        capacity: or_none(capacity)?,
        switches: or_none::<u64>(voluntary)?
            .zip(or_none(involuntary)?)
            .map(|(v, i)| [v, i]),
        mhz: or_none(mhz)?,
        clocks: [or_none(before)?, or_none(after)?],
        counted: [
            wholes(cycles, COUNTERS[0])?,
            wholes(instructions, COUNTERS[1])?,
        ],
        threads: threads.map(|t| t.map(|n| n as u32)),
        spent: [wholes(process, "process")?, wholes(thread, "thread")?],
    };
    if *busy != format!("{:.4}", this.busy()) {
        return Err("the busy share is not the processor time over the elapsed".into());
    }
    if *estimate != cell(this.estimate().map(|e| format!("{e:.4}"))) {
        return Err("the estimate is not the processor time multiplied by the mean clock".into());
    }
    Ok(this)
}

/// What a process said of itself: each core's capacity, the core its held sets are held
/// to, and whether its cycles and its instructions are counted.
#[derive(Default)]
struct Process {
    capacities: Vec<Option<u32>>,
    most: Option<usize>,
    counting: Option<[bool; 2]>,
}

/// What a record has said of a process so far.
fn said<'a, 'r>(processes: &'a mut Vec<(&'r str, Process)>, process: &'r str) -> &'a mut Process {
    let known = processes.iter().position(|(name, _)| *name == process);
    let at = known.unwrap_or_else(|| {
        processes.push((process, Process::default()));
        processes.len() - 1
    });
    &mut processes[at].1
}

/// Holds one block to what its process said and to the frames it read.
fn held_to(block: &Block, set: &Set, process: &Process, frames: u32) -> Result<(), String> {
    let [cpu, wall, off] = block.times;
    if format!("{off:.5}") != format!("{:.5}", (wall - cpu).max(0.)) {
        return Err("the time off the processor is not the elapsed less the processor's".into());
    }
    if block.drained + 0.0005 < wall {
        return Err("the frames took longer than the block through its drain".into());
    }
    if !block.cores.is_empty() {
        if block.cores.iter().map(|(_, n)| n).sum::<u32>() != frames {
            return Err(format!("its cores hold other than {frames} frames"));
        }
        let moved = block
            .cores
            .iter()
            .filter(|(c, _)| Some(*c) != block.ends[0]);
        if (block.changes as usize) < moved.count() || block.changes > frames {
            return Err("the core changed fewer times than it moved to another".into());
        }
        let capacity = |&(core, n): &(usize, u32)| {
            Some(f64::from(process.capacities.get(core).copied()??) * f64::from(n))
        };
        let mean = block.cores.iter().map(capacity).sum::<Option<f64>>();
        if block.capacity != mean.map(|sum| at(sum / f64::from(frames), 2)) {
            return Err("the capacity is not the mean of its cores'".into());
        }
    }
    if set.held {
        let one = process
            .most
            .ok_or("a held block of a process that held no core")?;
        if block.cores != [(one, frames)] || block.ends != [Some(one); 2] || block.changes != 0 {
            return Err(format!("a held block left core {one}"));
        }
    }
    for (counter, name) in COUNTERS.iter().enumerate() {
        let counting = process.counting.map(|open| open[counter]);
        match (block.counted[counter], counting) {
            (Some(_), Some(false) | None) => {
                return Err(format!("a count of {name} where no counter opened"));
            }
            (None, Some(true)) => {
                return Err(format!("no count of {name} where its counter opened"));
            }
            (Some([_, ran, enabled]), _) if ran > enabled => {
                return Err(format!(
                    "the counter of {name} ran longer than it was enabled"
                ));
            }
            _ => {}
        }
    }
    Ok(())
}

/// Reads a record's rows of this instrument and holds them to each other and to the
/// record's own frame rows (`frame` and `held` of the bars, `time` and `held time` of the
/// frame reading): every block to its process and its `frames` frames, each `# processor`
/// row to its blocks, each frame row's spreads to the blocks of its set, a `held` row's
/// core to the one its blocks stayed on, and each `counted` row to its set's counts. A row
/// of two executors is held to their blocks by the executors' names, in whatever order the
/// blocks were read. It returns the sets in the order they were read.
pub fn checked(record: &str, frames: u32) -> Result<Vec<Set>, String> {
    let mut processes: Vec<(&str, Process)> = vec![];
    let mut sets: Vec<Set> = vec![];
    let (mut later, mut summarized) = (vec![], vec![]);
    for line in record.lines() {
        let refused = |why: String| format!("{why}: {line}");
        let fields: Vec<&str> = line.split('\t').collect();
        match fields[..] {
            ["# cores", process, _, evidence, most] => {
                let most = most
                    .strip_prefix("held to ")
                    .ok_or_else(|| refused("a cores row names the core it holds to".into()))?;
                let process = said(&mut processes, process);
                if let Some(capacities) = evidence.strip_prefix("capacity ") {
                    let each = capacities.split(',').map(or_none);
                    process.capacities = each.collect::<Result<_, _>>().map_err(refused)?;
                }
                process.most = or_none(most).map_err(refused)?;
            }
            ["# counters", process, cycles, instructions, _] => {
                let opened = [cycles, instructions].map(|state| state.ends_with(" opened"));
                said(&mut processes, process).counting = Some(opened);
            }
            [
                "# block",
                process,
                workload,
                held,
                executor,
                n,
                ref cells @ ..,
            ] => {
                let held = match held {
                    "free" => false,
                    "held" => true,
                    _ => return Err(refused("a block is free or held".into())),
                };
                let key = (process, workload, held, executor);
                let known = sets.iter().position(|set| set.named() == key);
                let at = known.unwrap_or_else(|| {
                    let [process, workload, executor] =
                        [process, workload, executor].map(Into::into);
                    let blocks = vec![];
                    sets.push(Set {
                        process,
                        workload,
                        held,
                        executor,
                        blocks,
                    });
                    sets.len() - 1
                });
                if read::<usize>(n).map_err(refused)? != sets[at].blocks.len() + 1 {
                    return Err(refused("a set's blocks are numbered in order".into()));
                }
                let read = block(cells, frames).map_err(refused)?;
                held_to(&read, &sets[at], said(&mut processes, process), frames)
                    .map_err(refused)?;
                sets[at].blocks.push(read);
            }
            _ => later.push((line, fields)),
        }
    }
    for (line, fields) in later {
        let refused = |why: &str| Err(format!("{why}: {line}"));
        let of = |held: bool, executor: Option<&str>, process: Option<[&str; 2]>| {
            let named = |set: &&Set| {
                set.held == held
                    && executor.is_none_or(|executor| set.executor == executor)
                    && process.is_none_or(|of| [&*set.process, &*set.workload] == of)
            };
            sets.iter().filter(named).collect::<Vec<_>>()
        };
        // The two executors' sets of one process and workload, each by its name.
        let both = |held: bool, process: [&str; 2]| -> Option<[&Set; 2]> {
            let [ours, reference] = EXECUTORS.map(|name| of(held, Some(name), Some(process)));
            match (&ours[..], &reference[..]) {
                ([ours], [reference]) => Some([ours, reference]),
                _ => None,
            }
        };
        let times = |set: &Set, digits: usize| -> Vec<String> {
            let column = |c: usize| triple(set.blocks.iter().map(|b| Some(b.times[c])), digits);
            (0..3).map(column).collect()
        };
        match fields[..] {
            ["# processor", process, workload, held, executor, ..] => {
                let [set] = of(held == "held", Some(executor), Some([process, workload]))[..]
                else {
                    return refused("a processor row is of one set of blocks");
                };
                if summary(&set.of(), &set.blocks) != line {
                    return refused("a processor row is not the spread of its blocks");
                }
                summarized.push(set.of());
            }
            ["counted", process, workload, set, ..] => {
                let Some([ours, reference]) = both(set == "held", [process, workload]) else {
                    return refused("a counted row is of two executors' blocks");
                };
                // A set with a block that holds no count gives none, whatever reason it names.
                let of = format!("{process}\t{workload}\t{set}");
                let read = counted_row(&of, [&ours.blocks, &reference.blocks], None);
                let none = format!("counted\t{of}\tnone: ");
                let agrees = match read.starts_with(&none) {
                    true => line.starts_with(&none),
                    false => line == read,
                };
                if !agrees {
                    return refused("a counted row is not the counts of its blocks");
                }
            }
            [
                row @ ("frame" | "held"),
                process,
                workload,
                _,
                _,
                ratio,
                ref spreads @ ..,
            ] => {
                let Some([ours, reference]) = both(row != "frame", [process, workload]) else {
                    return refused("a frame row is of two executors' blocks");
                };
                // A held row ends with the core its blocks stayed on.
                let spreads = match (row, spreads) {
                    ("held", [spreads @ .., core]) => {
                        let on = ours.blocks.first().and_then(|block| block.ends[0]);
                        if on.map(|core| format!("core {core}")).as_deref() != Some(core) {
                            return refused("a held row names another core than its blocks'");
                        }
                        spreads
                    }
                    _ => spreads,
                };
                let pairs = ours.blocks.iter().zip(&reference.blocks);
                let paired = triple(pairs.map(|(v, w)| Some(v.times[0] / w.times[0])), 5);
                let read = [times(ours, 5), times(reference, 5)].concat();
                if ours.blocks.len() != reference.blocks.len() || ratio != paired || spreads != read
                {
                    return refused("a frame row is not the spread of its blocks");
                }
            }
            [row @ ("time" | "held time"), executor, ref spreads @ ..] if executor != "phases" => {
                let [set] = of(row != "time", Some(executor), None)[..] else {
                    return refused("a time row is of one set of blocks");
                };
                if spreads != times(set, 3) {
                    return refused("a time row is not the spread of its blocks");
                }
            }
            _ => {}
        }
    }
    match sets.iter().find(|set| !summarized.contains(&set.of())) {
        Some(set) => Err(format!(
            "a set of blocks has no processor row: {}",
            set.of()
        )),
        None => Ok(sets),
    }
}
