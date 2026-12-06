//! Live process and system monitor over Exact 3's terminal host.
//!
//! [`MonitorHost`] answers the `snapshot(...)` resource declared in
//! `apps/tui-monitor/terminal.contract`. Sorting, filtering, windowing,
//! PID-tracked selection, inspector binding, pinning, pause, and tick counting
//! all live here so the contract stays declarative; the contract owns layout,
//! dialogs, and keyboard dispatch. [`PsSource`] reads `ps` on Unix and surfaces
//! an explicit error when `ps` cannot be executed; [`DemoSource`] (and
//! `--demo`) serves fixed offline data whose CPU values jitter deterministically
//! per tick.

mod source;

/// Build-time generated product links for `apps/tui-monitor/terminal.contract`.
pub mod terminal_links {
    include!(concat!(env!("OUT_DIR"), "/terminal_links.rs"));
}

pub use source::{
    extract_command_name, parse_ps_output, parse_ps_output_nlwp, DemoSource, ProcInfo, ProcSource,
    PsSource, Readout,
};

use exact_plan::Value;
use exact_terminal::CallHandler;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Maximum number of process rows serialized into each Contract snapshot.
pub const MAX_WINDOW_ROWS: usize = 100;

/// Path to `apps/tui-monitor/terminal.contract`.
pub fn terminal_contract_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("terminal.contract")
}

fn clean_pct(v: f64) -> f64 {
    if !v.is_finite() || v <= 0.0 {
        0.0
    } else {
        v
    }
}

/// One-decimal display formatting done host-side so the contract never sees
/// binary float noise (`48.799999...`) or negative zero (`-0.0`).
fn fmt1(v: f32) -> String {
    let c = if v.is_finite() && v > 0.0 { v } else { 0.0 };
    format!("{c:.1}")
}

fn fmt_threads(threads: Option<u32>) -> String {
    match threads {
        Some(n) if n > 0 => n.to_string(),
        _ => "n/a".into(),
    }
}

fn bar_n(pct: f64, width: usize) -> String {
    let clamped = clean_pct(pct).clamp(0.0, 100.0);
    let filled = ((clamped / 100.0 * width as f64).round() as usize).min(width);
    "█".repeat(filled) + &"░".repeat(width - filled)
}

fn bar(pct: f64) -> String {
    bar_n(pct, 12)
}

fn sparkline(samples: &[f32]) -> String {
    const LEVELS: [char; 9] = [' ', '▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    if samples.is_empty() {
        return "—".into();
    }
    let max = samples.iter().cloned().fold(0.0f32, f32::max).max(1.0);
    samples
        .iter()
        .map(|v| {
            let idx = ((v.max(0.0) / max) * 8.0).round().clamp(0.0, 8.0) as usize;
            LEVELS[idx]
        })
        .collect()
}

/// Live monitor answering `snapshot(...)` via `CoreEngine`'s native
/// `Calls::take_calls()` -> `Reply::Called` door.
pub struct MonitorHost {
    source: Box<dyn ProcSource>,
    pins: HashSet<u32>,
    history: HashMap<u32, Vec<f32>>,
    ticks: u64,
    paused: bool,
    auto_tick: bool,
    interval: Duration,
    last_tick: Instant,
    last_seq: Option<f64>,
    last_act: Option<f64>,
    raw: Vec<ProcInfo>,
    host: String,
    uptime: String,
    error: Option<String>,
    cpu_cores: usize,
    selected_pid: Option<u32>,
    selected_rank: usize,
    window_start: usize,
    inspected_pid: Option<u32>,
    /// Cached on-demand thread lookup `(tick, pid, count)` for the inspected PID.
    inspected_threads_cache: Option<(u64, u32, Option<u32>)>,
}

impl MonitorHost {
    pub fn with_source(source: Box<dyn ProcSource>) -> Self {
        let cpu_cores = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1)
            .max(1);
        Self {
            source,
            pins: HashSet::new(),
            history: HashMap::new(),
            ticks: 0,
            paused: false,
            auto_tick: true,
            interval: Duration::from_secs(1),
            last_tick: Instant::now(),
            last_seq: None,
            last_act: None,
            raw: Vec::new(),
            host: String::new(),
            uptime: String::new(),
            error: None,
            cpu_cores,
            selected_pid: None,
            selected_rank: 0,
            window_start: 0,
            inspected_pid: None,
            inspected_threads_cache: None,
        }
    }

    /// Deterministic offline data for `--demo` and tests.
    pub fn demo() -> Self {
        Self::with_source(Box::new(DemoSource::new()))
    }

    /// Live Unix `ps` reader.
    pub fn live() -> Self {
        Self::with_source(Box::new(PsSource::new()))
    }

    /// Override detected logical core count (useful for deterministic tests).
    pub fn set_cpu_cores(&mut self, cores: usize) {
        self.cpu_cores = cores.max(1);
    }

    /// Whether `poll_changed` may report a pending refresh.
    pub fn set_auto_tick(&mut self, on: bool) {
        self.auto_tick = on;
    }

    /// Tick cadence observed by `poll_changed` (tests shrink this).
    pub fn set_tick_interval(&mut self, interval: Duration) {
        self.interval = interval;
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }

    /// Number of fresh snapshots taken so far.
    pub fn ticks(&self) -> u64 {
        self.ticks
    }

    /// Currently selected PID (resolved across refreshes and re-sorts).
    pub fn selected_pid(&self) -> Option<u32> {
        self.selected_pid
    }

    /// Currently inspected PID while the Inspector modal is open.
    pub fn inspected_pid(&self) -> Option<u32> {
        self.inspected_pid
    }

    /// Current number of entries retained in CPU sparkline history.
    pub fn history_len(&self) -> usize {
        self.history.len()
    }

    /// Current number of pinned PIDs.
    pub fn pinned_len(&self) -> usize {
        self.pins.len()
    }

    fn num(args: &[Value], i: usize) -> f64 {
        args.get(i).and_then(Value::as_number).unwrap_or(0.0)
    }

    fn text<'a>(args: &'a [Value], i: usize) -> &'a str {
        args.get(i).and_then(Value::as_str).unwrap_or("")
    }

    fn prune_exited(&mut self) {
        if self.error.is_some() {
            return;
        }
        let live_pids: HashSet<u32> = self.raw.iter().map(|p| p.pid).collect();
        let keep = self.inspected_pid;
        self.history
            .retain(|pid, _| live_pids.contains(pid) || keep == Some(*pid));
        self.pins
            .retain(|pid| live_pids.contains(pid) || keep == Some(*pid));
    }

    fn filtered_sorted_indices(&self, sort: &str, rev: bool, filter: &str) -> Vec<usize> {
        let needle = filter.trim().to_lowercase();
        let mut indices: Vec<usize> = (0..self.raw.len()).collect();
        if !needle.is_empty() {
            indices.retain(|&idx| {
                let p = &self.raw[idx];
                p.command.to_lowercase().contains(&needle)
                    || p.full.to_lowercase().contains(&needle)
                    || p.user.to_lowercase().contains(&needle)
                    || p.pid.to_string() == needle
            });
        }
        match sort {
            "mem" => indices.sort_by(|&a, &b| {
                self.raw[b]
                    .mem
                    .partial_cmp(&self.raw[a].mem)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| self.raw[a].pid.cmp(&self.raw[b].pid))
            }),
            "pid" => indices.sort_by_key(|&idx| self.raw[idx].pid),
            "name" => indices.sort_by(|&a, &b| {
                self.raw[a]
                    .command
                    .cmp(&self.raw[b].command)
                    .then_with(|| self.raw[a].pid.cmp(&self.raw[b].pid))
            }),
            _ => indices.sort_by(|&a, &b| {
                self.raw[b]
                    .cpu
                    .partial_cmp(&self.raw[a].cpu)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| self.raw[a].pid.cmp(&self.raw[b].pid))
            }),
        }
        if rev {
            indices.reverse();
        }
        indices
    }

    fn resolve_selection(&mut self, indices: &[usize]) -> Option<usize> {
        if indices.is_empty() {
            return None;
        }
        if let Some(pid) = self.selected_pid {
            if let Some(pos) = indices.iter().position(|&idx| self.raw[idx].pid == pid) {
                self.selected_rank = pos;
                return Some(pos);
            }
        }
        let clamped = self.selected_rank.min(indices.len() - 1);
        self.selected_rank = clamped;
        self.selected_pid = Some(self.raw[indices[clamped]].pid);
        Some(clamped)
    }

    fn update_window(&mut self, matched: usize, sel_pos: Option<usize>) -> (usize, usize) {
        if matched <= MAX_WINDOW_ROWS {
            self.window_start = 0;
            return (0, matched);
        }
        if let Some(pos) = sel_pos {
            if pos < self.window_start {
                self.window_start = pos;
            } else if pos >= self.window_start + MAX_WINDOW_ROWS {
                self.window_start = pos + 1 - MAX_WINDOW_ROWS;
            }
        }
        let max_start = matched.saturating_sub(MAX_WINDOW_ROWS);
        self.window_start = self.window_start.min(max_start);
        let end = (self.window_start + MAX_WINDOW_ROWS).min(matched);
        (self.window_start, end)
    }

    fn resolve_inspected_threads(&mut self, proc_info: &ProcInfo) -> Option<u32> {
        if proc_info.threads.is_some() {
            return proc_info.threads;
        }
        if let Some((tick, pid, cached)) = self.inspected_threads_cache {
            if tick == self.ticks && pid == proc_info.pid {
                return cached;
            }
        }
        let looked_up = self.source.threads_for(proc_info.pid);
        self.inspected_threads_cache = Some((self.ticks, proc_info.pid, looked_up));
        looked_up
    }

    fn build_inspected(&mut self) -> Value {
        let Some(pid) = self.inspected_pid else {
            return Value::record(vec![
                Value::Bool(false),
                Value::Bool(false),
                Value::Number(0.0),
                Value::str(""),
                Value::str("0.0"),
                Value::str("0.0"),
                Value::str(""),
                Value::str(""),
                Value::str(""),
                Value::str("n/a"),
                Value::Number(0.0),
                Value::str("—"),
                Value::Bool(false),
            ]);
        };
        let found = self.raw.iter().find(|p| p.pid == pid).cloned();
        match found {
            Some(p) => {
                let threads = self.resolve_inspected_threads(&p);
                let spark = self
                    .history
                    .get(&p.pid)
                    .map(|s| sparkline(s))
                    .unwrap_or_else(|| "—".into());
                Value::record(vec![
                    Value::Bool(true),
                    Value::Bool(true),
                    Value::Number(f64::from(p.pid)),
                    Value::str(&p.user),
                    Value::str(&fmt1(p.cpu)),
                    Value::str(&fmt1(p.mem)),
                    Value::str(&p.state),
                    Value::str(&p.command),
                    Value::str(&p.full),
                    Value::str(&fmt_threads(threads)),
                    Value::Number(p.rss_kb as f64),
                    Value::str(&spark),
                    Value::Bool(self.pins.contains(&p.pid)),
                ])
            }
            None => Value::record(vec![
                Value::Bool(true),
                Value::Bool(false),
                Value::Number(f64::from(pid)),
                Value::str(""),
                Value::str("0.0"),
                Value::str("0.0"),
                Value::str(""),
                Value::str(""),
                Value::str(""),
                Value::str("n/a"),
                Value::Number(0.0),
                Value::str("—"),
                Value::Bool(false),
            ]),
        }
    }

    fn build(&mut self, indices: &[usize], sel_pos: Option<usize>) -> Value {
        let matched = indices.len();
        let (win_start, win_end) = self.update_window(matched, sel_pos);

        // Compute host CPU/MEM totals over ALL sampled processes, never filtered rows.
        let raw_cpu_sum = clean_pct(self.raw.iter().map(|p| f64::from(p.cpu.max(0.0))).sum());
        let raw_mem_sum = clean_pct(self.raw.iter().map(|p| f64::from(p.mem.max(0.0))).sum());
        let cores = self.cpu_cores.max(1) as f64;
        let cpu_norm = clean_pct(raw_cpu_sum / cores).clamp(0.0, 100.0);
        let mem_clamped = raw_mem_sum.clamp(0.0, 100.0);

        let cpu_sum_label = format!("{cpu_norm:.1}%");
        let cpu_detail_label = if self.cpu_cores > 1 {
            format!("{cpu_norm:.1}% (sum {raw_cpu_sum:.0}%)")
        } else {
            format!("{raw_cpu_sum:.1}%")
        };
        let mem_sum_label = format!("{raw_mem_sum:.1}%");

        let selected_pid = sel_pos.map(|pos| self.raw[indices[pos]].pid).unwrap_or(0);
        let inspected = self.build_inspected();

        let window = &indices[win_start..win_end];
        let procs: Vec<Value> = window
            .iter()
            .map(|&idx| {
                let p = &self.raw[idx];
                let spark = self
                    .history
                    .get(&p.pid)
                    .map(|s| sparkline(s))
                    .unwrap_or_else(|| "—".into());
                Value::record(vec![
                    Value::Number(f64::from(p.pid)),
                    Value::str(&p.user),
                    Value::str(&fmt1(p.cpu)),
                    Value::str(&fmt1(p.mem)),
                    Value::str(&p.state),
                    Value::str(&p.command),
                    Value::str(&p.full),
                    Value::str(&fmt_threads(p.threads)),
                    Value::Number(p.rss_kb as f64),
                    Value::str(&spark),
                    Value::Bool(self.pins.contains(&p.pid)),
                    Value::Bool(p.pid == selected_pid),
                ])
            })
            .collect();

        let truncated = procs.len() < matched;
        let win_start_1 = if procs.is_empty() { 0 } else { win_start + 1 };
        let win_end_1 = if procs.is_empty() { 0 } else { win_end };

        Value::record(vec![
            Value::str(&self.host),
            Value::str(&cpu_sum_label),
            Value::str(&cpu_detail_label),
            Value::str(&mem_sum_label),
            Value::str(&bar(cpu_norm)),
            Value::str(&bar(mem_clamped)),
            Value::str(&bar_n(cpu_norm, 5)),
            Value::str(&bar_n(mem_clamped, 5)),
            Value::str(&self.uptime),
            Value::Number(self.ticks as f64),
            Value::Bool(self.paused),
            Value::Number(self.raw.len() as f64),
            Value::Number(matched as f64),
            Value::Number(procs.len() as f64),
            Value::Number(win_start_1 as f64),
            Value::Number(win_end_1 as f64),
            Value::Bool(truncated),
            Value::Number(f64::from(selected_pid)),
            Value::str(self.error.as_deref().unwrap_or("")),
            inspected,
            Value::list(procs),
        ])
    }
}

impl CallHandler for MonitorHost {
    fn call(&mut self, source: &str, args: &[Value]) -> Result<Value, String> {
        match source {
            "snapshot" => {
                let seq = Self::num(args, 0);
                let act = Self::num(args, 1);
                let kind = Self::text(args, 2);
                let arg = Self::num(args, 3);
                let sort = Self::text(args, 4);
                let rev = Self::num(args, 5) != 0.0;
                let filter = Self::text(args, 6);

                let new_act = self.last_act != Some(act);
                let mut force = false;
                if new_act {
                    self.last_act = Some(act);
                    match kind {
                        "togglePause" => self.paused = !self.paused,
                        "refresh" => force = true,
                        _ => {}
                    }
                }

                let fresh = force
                    || self.last_seq.is_none()
                    || (!self.paused && self.last_seq != Some(seq));
                if fresh {
                    let readout = self.source.read();
                    self.ticks += 1;
                    self.last_seq = Some(seq);
                    self.raw = readout.procs;
                    self.host = readout.host;
                    self.uptime = readout.uptime;
                    self.error = readout.error;
                    self.inspected_threads_cache = None;
                    for p in &self.raw {
                        let entry = self.history.entry(p.pid).or_default();
                        entry.push(p.cpu.max(0.0));
                        if entry.len() > 14 {
                            entry.remove(0);
                        }
                    }
                    self.prune_exited();
                }

                let indices = self.filtered_sorted_indices(sort, rev, filter);
                let mut sel_pos = self.resolve_selection(&indices);

                if new_act {
                    match kind {
                        "move" => {
                            if !indices.is_empty() {
                                let delta = arg.round() as isize;
                                let cur = sel_pos.unwrap_or(0) as isize;
                                let next =
                                    (cur + delta).clamp(0, (indices.len() - 1) as isize) as usize;
                                self.selected_rank = next;
                                self.selected_pid = Some(self.raw[indices[next]].pid);
                                sel_pos = Some(next);
                            }
                        }
                        "top" => {
                            if !indices.is_empty() {
                                self.selected_rank = 0;
                                self.selected_pid = Some(self.raw[indices[0]].pid);
                                self.window_start = 0;
                                sel_pos = Some(0);
                            }
                        }
                        "bottom" => {
                            if !indices.is_empty() {
                                let last = indices.len() - 1;
                                self.selected_rank = last;
                                self.selected_pid = Some(self.raw[indices[last]].pid);
                                sel_pos = Some(last);
                            }
                        }
                        "selectPid" if arg > 0.0 => {
                            let pid = arg as u32;
                            if let Some(pos) =
                                indices.iter().position(|&idx| self.raw[idx].pid == pid)
                            {
                                self.selected_pid = Some(pid);
                                self.selected_rank = pos;
                                sel_pos = Some(pos);
                            }
                        }
                        "inspect" => {
                            let pid = if arg > 0.0 {
                                Some(arg as u32)
                            } else {
                                sel_pos.map(|pos| self.raw[indices[pos]].pid)
                            };
                            self.inspected_pid = pid;
                            self.inspected_threads_cache = None;
                        }
                        "closeInspect" => {
                            self.inspected_pid = None;
                            self.inspected_threads_cache = None;
                            self.prune_exited();
                        }
                        "pin" if arg > 0.0 => {
                            let pid = arg as u32;
                            if !self.pins.remove(&pid) {
                                self.pins.insert(pid);
                            }
                        }
                        _ => {}
                    }
                }

                Ok(self.build(&indices, sel_pos))
            }
            other => Err(format!("unknown monitor source `{other}`")),
        }
    }

    fn poll_changed(&mut self) -> bool {
        if !self.auto_tick || self.paused {
            return false;
        }
        if self.last_tick.elapsed() >= self.interval {
            self.last_tick = Instant::now();
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct ScriptedSource {
        reads: Vec<Readout>,
        idx: usize,
    }

    impl ScriptedSource {
        fn new(reads: Vec<Readout>) -> Self {
            Self { reads, idx: 0 }
        }
    }

    impl ProcSource for ScriptedSource {
        fn read(&mut self) -> Readout {
            let i = self.idx.min(self.reads.len() - 1);
            self.idx += 1;
            self.reads[i].clone()
        }
    }

    fn host() -> MonitorHost {
        MonitorHost::demo()
    }

    fn snap(
        host: &mut MonitorHost,
        seq: f64,
        act: f64,
        kind: &str,
        arg: f64,
        sort: &str,
        rev: f64,
        filter: &str,
    ) -> Value {
        host.call(
            "snapshot",
            &[
                Value::Number(seq),
                Value::Number(act),
                Value::str(kind),
                Value::Number(arg),
                Value::str(sort),
                Value::Number(rev),
                Value::str(filter),
            ],
        )
        .expect("snapshot")
    }

    fn fields_of(value: &Value) -> &[Value] {
        let Value::Record(fields) = value else {
            panic!("snapshot is a record");
        };
        fields
    }

    fn procs_of(value: &Value) -> &[Value] {
        let Value::List(items) = &fields_of(value)[20] else {
            panic!("procs is a list");
        };
        items
    }

    fn pid_of(row: &Value) -> u32 {
        let Value::Record(fields) = row else {
            panic!("proc is a record");
        };
        fields[0].as_number().unwrap_or(0.0) as u32
    }

    #[test]
    fn sorts_by_cpu_mem_pid_and_name() {
        let mut h = host();
        let cpu = snap(&mut h, 0.0, 0.0, "", 0.0, "cpu", 0.0, "");
        let rows = procs_of(&cpu);
        assert_eq!(pid_of(&rows[0]), 412, "top CPU first");
        let mem = snap(&mut h, 0.0, 0.0, "", 0.0, "mem", 0.0, "");
        assert_eq!(pid_of(&procs_of(&mem)[0]), 7, "top MEM first");
        let pid = snap(&mut h, 0.0, 0.0, "", 0.0, "pid", 0.0, "");
        assert_eq!(pid_of(&procs_of(&pid)[0]), 1, "lowest PID first");
        let name = snap(&mut h, 0.0, 0.0, "", 0.0, "name", 0.0, "");
        let Value::Record(first) = &procs_of(&name)[0] else {
            panic!("row");
        };
        assert_eq!(first[5].as_str().unwrap_or(""), "agent", "name order");
        let rev = snap(&mut h, 0.0, 0.0, "", 0.0, "cpu", 1.0, "");
        assert_eq!(
            pid_of(&procs_of(&rev)[0]),
            pid_of(&procs_of(&cpu).last().expect("rows")),
            "reverse flips order"
        );
    }

    #[test]
    fn filters_by_name_user_and_pid() {
        let mut h = host();
        let by_name = snap(&mut h, 0.0, 0.0, "", 0.0, "cpu", 0.0, "rend");
        assert_eq!(procs_of(&by_name).len(), 1);
        assert_eq!(pid_of(&procs_of(&by_name)[0]), 412);
        let by_user = snap(&mut h, 0.0, 0.0, "", 0.0, "cpu", 0.0, "svc");
        assert_eq!(procs_of(&by_user).len(), 3);
        let by_pid = snap(&mut h, 0.0, 0.0, "", 0.0, "cpu", 0.0, "334");
        assert_eq!(procs_of(&by_pid).len(), 1);
        assert_eq!(pid_of(&procs_of(&by_pid)[0]), 334);
        let none = snap(&mut h, 0.0, 0.0, "", 0.0, "cpu", 0.0, "zzz-nope");
        assert!(procs_of(&none).is_empty());
    }

    #[test]
    fn pin_pause_and_refresh_actions() {
        let mut h = host();
        let before = snap(&mut h, 0.0, 1.0, "none", 0.0, "cpu", 0.0, "");
        assert_eq!(fields_of(&before)[10], Value::Bool(false));
        let pinned = snap(&mut h, 0.0, 2.0, "pin", 412.0, "cpu", 0.0, "");
        let Value::Record(first) = &procs_of(&pinned)[0] else {
            panic!("row");
        };
        assert_eq!(first[10], Value::Bool(true), "pin toggles on");
        snap(&mut h, 0.0, 3.0, "togglePause", 0.0, "cpu", 0.0, "");
        assert!(h.is_paused());
        assert!(!h.poll_changed());
        h.set_tick_interval(Duration::from_millis(0));
        snap(&mut h, 9.0, 4.0, "refresh", 0.0, "cpu", 0.0, "");
        assert!(h.ticks() >= 2, "manual refresh forces a read while paused");
    }

    #[test]
    fn bars_and_sparklines_render_blocks() {
        assert_eq!(bar(100.0).chars().count(), 12);
        assert!(bar(0.0).chars().all(|c| c == '░'));
        assert!(bar(100.0).chars().all(|c| c == '█'));
        assert!(bar(-5.0).chars().all(|c| c == '░'));
        assert!(bar(250.0).chars().all(|c| c == '█'));
        let spark = sparkline(&[0.0, 5.0, 10.0]);
        assert_eq!(spark.chars().count(), 3);
        assert!(spark.contains('█'));
    }

    #[test]
    fn parse_ps_skips_malformed_lines_handles_commas_spaces_and_brackets() {
        let sample = "\
  PID  %CPU %MEM    RSS STAT USER COMMAND
  bad   1.0  2.0   1024 S    root /sbin/broken
  101  12,3  4,5  12345 R    ops  /Applications/QA Sample.app/Contents/MacOS/QA Sample --flag
  202   0.5  0.1      0 S    root [kworker/0:0]
  303   2.0  1.0   4096 S    ops  -zsh
  404   notnum 1.0 1000 S    ops  /bin/badcpu
  505   1.5  0.2   2048 S    svc  /bin/agent run
";
        let procs = parse_ps_output(sample);
        assert_eq!(procs.len(), 4, "malformed rows skipped without aborting");
        assert_eq!(procs[0].pid, 101);
        assert!((procs[0].cpu - 12.3).abs() < 0.01);
        assert!((procs[0].mem - 4.5).abs() < 0.01);
        assert_eq!(procs[0].command, "QA Sample");
        assert_eq!(procs[0].threads, None);
        assert_eq!(procs[1].pid, 202);
        assert_eq!(procs[1].command, "[kworker/0:0]");
        assert_eq!(procs[2].pid, 303);
        assert_eq!(procs[2].command, "zsh");
        assert_eq!(procs[3].pid, 505);
        assert_eq!(procs[3].command, "agent");
    }

    #[test]
    fn header_totals_sum_all_procs_and_avoid_negative_zero() {
        let mut h = host();
        h.set_cpu_cores(4);
        let all = snap(&mut h, 0.0, 0.0, "", 0.0, "cpu", 0.0, "");
        let filtered = snap(&mut h, 0.0, 0.0, "", 0.0, "cpu", 0.0, "zzz-no-match");
        assert_eq!(fields_of(&all)[1], fields_of(&filtered)[1]);
        assert_eq!(fields_of(&all)[3], fields_of(&filtered)[3]);
        assert!(!fields_of(&filtered)[1]
            .as_str()
            .unwrap_or("")
            .contains("-0.0"));

        let empty_source = ScriptedSource::new(vec![Readout {
            procs: Vec::new(),
            host: "empty".into(),
            uptime: "up 1m".into(),
            error: None,
        }]);
        let mut eh = MonitorHost::with_source(Box::new(empty_source));
        let empty = snap(&mut eh, 0.0, 0.0, "", 0.0, "cpu", 0.0, "");
        assert_eq!(fields_of(&empty)[1].as_str(), Some("0.0%"));
        assert_eq!(fields_of(&empty)[3].as_str(), Some("0.0%"));
    }

    #[test]
    fn prunes_exited_pids_from_history_and_pins_keeping_inspected() {
        let p1 = ProcInfo {
            pid: 10,
            user: "ops".into(),
            cpu: 20.0,
            mem: 5.0,
            state: "R".into(),
            command: "alpha".into(),
            full: "/bin/alpha".into(),
            threads: Some(2),
            rss_kb: 1000,
        };
        let p2 = ProcInfo {
            pid: 20,
            user: "ops".into(),
            cpu: 10.0,
            mem: 3.0,
            state: "S".into(),
            command: "beta".into(),
            full: "/bin/beta".into(),
            threads: Some(1),
            rss_kb: 500,
        };
        let src = ScriptedSource::new(vec![
            Readout {
                procs: vec![p1.clone(), p2.clone()],
                host: "h".into(),
                uptime: "up 1m".into(),
                error: None,
            },
            Readout {
                procs: vec![p2],
                host: "h".into(),
                uptime: "up 2m".into(),
                error: None,
            },
        ]);
        let mut h = MonitorHost::with_source(Box::new(src));
        snap(&mut h, 0.0, 0.0, "", 0.0, "cpu", 0.0, "");
        snap(&mut h, 0.0, 1.0, "pin", 10.0, "cpu", 0.0, "");
        snap(&mut h, 0.0, 2.0, "inspect", 10.0, "cpu", 0.0, "");
        assert_eq!(h.history_len(), 2);
        assert_eq!(h.pinned_len(), 1);

        // PID 10 exits while inspected: retained until inspector closes.
        snap(&mut h, 1.0, 2.0, "inspect", 10.0, "cpu", 0.0, "");
        assert_eq!(h.history_len(), 2);
        assert_eq!(h.pinned_len(), 1);

        // Closing inspector prunes exited PID 10 immediately.
        snap(&mut h, 1.0, 3.0, "closeInspect", 0.0, "cpu", 0.0, "");
        assert_eq!(h.history_len(), 1);
        assert_eq!(h.pinned_len(), 0);
    }

    #[test]
    fn windows_large_process_lists_and_slides_to_bottom() {
        let procs: Vec<ProcInfo> = (1..=4000u32)
            .map(|i| ProcInfo {
                pid: i,
                user: "ops".into(),
                cpu: (4001 - i) as f32 * 0.01,
                mem: 0.01,
                state: "S".into(),
                command: format!("worker-{i}"),
                full: format!("/bin/worker-{i}"),
                threads: None,
                rss_kb: 1024,
            })
            .collect();
        let src = ScriptedSource::new(vec![Readout {
            procs,
            host: "big".into(),
            uptime: "up 5d".into(),
            error: None,
        }]);
        let mut h = MonitorHost::with_source(Box::new(src));
        let top = snap(&mut h, 0.0, 0.0, "", 0.0, "cpu", 0.0, "");
        assert_eq!(fields_of(&top)[11].as_number(), Some(4000.0));
        assert_eq!(fields_of(&top)[12].as_number(), Some(4000.0));
        assert_eq!(procs_of(&top).len(), MAX_WINDOW_ROWS);
        assert_eq!(fields_of(&top)[16], Value::Bool(true));
        assert_eq!(pid_of(&procs_of(&top)[0]), 1);

        let bot = snap(&mut h, 0.0, 1.0, "bottom", 0.0, "cpu", 0.0, "");
        assert_eq!(procs_of(&bot).len(), MAX_WINDOW_ROWS);
        assert_eq!(h.selected_pid(), Some(4000));
        assert_eq!(pid_of(procs_of(&bot).last().expect("last row")), 4000);
    }
}
