//! One holder of unpublished appends, 512 KiB a call (LLP 1172.026.004.002.003 §9, C6).
//! On the service's histories, after every maintenance call: no call appends more than
//! 512 KiB and one part, no publication more than 4 MiB (4.5 with a value above 3 MiB), at
//! most one job holds appends, and by the slower phone's cost model no step of a job takes
//! more than 25 ms. The calls are counted by kind and step, with the offers the service
//! held and the longest wait of one, in calls; time is not read.
use crate::pace::{commits, history_edits, one_mib_directory, EditKind, History};
use exact_store_api::{Batch, Durability, Operation, Refusal, Store, StoreDirectory};
use exact_store_file_host::{Handle, NativeDirectory};
use exact_store_web::native::runs::{Counts, Seed};
use exact_store_web::Options;
use std::{fs, path::Path};

/// The phone's cost of a MiB written and of a barrier, in milliseconds.
const MIB_MS: f64 = 17.6;
const BARRIER_MS: f64 = 5.6;
/// The most a job's step may take by that model.
const STEP_MS: f64 = 25.0;
/// A call's appends: 512 KiB, then the part or page it ends at, and the slots' and a
/// witness's units.
const CALL_BYTES: u64 = (512 << 10) + (256 << 10) + (16 << 10);
/// A publication's appends: 4 MiB, or a value above 3 MiB alone with its part.
const PUBLICATION_BYTES: u64 = (4 << 20) + (512 << 10);

const JOBS: [&str; 5] = ["", "flush", "merge", "cleaning", "relocation"];
const STEPS: [&str; 3] = ["append", "sync", "root"];
const OTHERS: [&str; 5] = ["reply", "freeze", "spare", "other", "idle"];

#[derive(Clone, Copy, Default)]
struct Call {
    bytes: u64,
    barriers: u64,
    directories: u64,
}

impl Call {
    fn ms(&self) -> f64 {
        self.bytes as f64 / f64::from(1 << 20) * MIB_MS
            + (self.barriers + self.directories) as f64 * BARRIER_MS
    }
}

#[derive(Default)]
struct Reading {
    batches: u64,
    /// Calls by label: a job's step, or another kind of call.
    calls: std::collections::BTreeMap<String, Vec<Call>>,
    /// Offers refused, offers held before their first try, and the most calls one offer
    /// waited.
    refused: u64,
    held: u64,
    wait: u64,
    held_slices: u64,
    log: (u64, u64, u64),
    /// The largest physical log file and the open at the largest occupied extent.
    log_file: u64,
    replay: (u64, u64),
    /// Payload bytes put into frozen memtables, including superseded entries.
    frozen_payload: u64,
    flush_publication: u64,
    counts: Counts,
    input: u64,
    written: u64,
    /// The most bytes the value files held after a call.
    peak: u64,
    findings: Vec<String>,
}

struct Driver {
    h: Handle,
    counts: Counts,
    live: u32,
    recording: bool,
    calls: u64,
    live_payload: u64,
    r: Reading,
}

impl Driver {
    /// What the call just made did.
    fn label(&mut self, more: bool) -> String {
        let (was, now) = (self.counts, self.h.layout_counts());
        self.counts = now;
        let live = self.h.witnesses().live;
        let froze = std::mem::replace(&mut self.live, live) != live;
        if froze {
            self.r.frozen_payload = self.r.frozen_payload.max(self.live_payload);
            self.live_payload = 0;
        }
        if self.recording && now.written[0] > was.written[0] {
            // The flush that began here prepared all its parts, pages and values.
            let bytes = [0, 4, 5]
                .into_iter()
                .map(|i| now.written[i] - was.written[i])
                .sum();
            self.r.flush_publication = self.r.flush_publication.max(bytes);
        }
        let step = (0..3).rev().find(|&i| now.steps[i] > was.steps[i]);
        match step {
            Some(step) => format!("{} {}", JOBS[now.holding as usize], STEPS[step]),
            None if now.created > was.created => OTHERS[2].into(),
            None if froze => OTHERS[1].into(),
            None if more => OTHERS[3].into(),
            None => OTHERS[4].into(),
        }
    }

    fn judge(&mut self, label: &str, call: Call) {
        self.calls += 1;
        let at = self.calls;
        let counts = self.h.layout_counts();
        let r = &mut self.r;
        if counts.holders > 1 && r.counts.holders <= 1 {
            r.findings
                .push(format!("two jobs held appends at once, at call {at}"));
        }
        r.counts = counts;
        let job = JOBS[1..].iter().any(|j| label.starts_with(j));
        if job && call.bytes > CALL_BYTES {
            r.findings.push(format!(
                "a {label} call appended {} bytes, above {CALL_BYTES}, at call {at}",
                call.bytes
            ));
        }
        if job && call.ms() > STEP_MS {
            r.findings.push(format!(
                "a {label} call took {:.1} ms by the model ({} B, {} barriers), above {STEP_MS}, at call {at}",
                call.ms(),
                call.bytes,
                call.barriers
            ));
        }
        if counts.largest > PUBLICATION_BYTES
            && !r.findings.iter().any(|f| f.contains("publication"))
        {
            r.findings.push(format!(
                "a publication appended {} bytes, above {PUBLICATION_BYTES}, by call {at}",
                counts.largest
            ));
        }
        if self.recording {
            r.calls.entry(label.to_string()).or_default().push(call);
            let values = self.h.value_files();
            r.peak = r.peak.max(values.iter().map(|v| v.1).sum());
            let (records, entries, extent) = self.h.log_occupancy();
            r.log = (
                r.log.0.max(records),
                r.log.1.max(entries),
                r.log.2.max(extent),
            );
        }
    }

    fn slice(&mut self) -> Result<bool, String> {
        self.h.take_io();
        let more = self.h.maintain();
        let io = self.h.take_io();
        let label = self.label(*more.as_ref().unwrap_or(&true));
        let call = Call {
            bytes: io.write_bytes,
            barriers: io.sync_calls,
            directories: io.directory_syncs,
        };
        self.r.written += io.write_bytes;
        self.judge(&label, call);
        more.map_err(|e| format!("a {label} call refused {e:?} at call {}", self.calls))
    }

    fn offer(&mut self, batch: &Batch, durability: Durability) -> Result<(), String> {
        let payload = batch
            .entries()
            .map(|(k, v)| k.len() + v.map_or(0, <[u8]>::len))
            .sum::<usize>();
        let entries = batch.entries().count();
        let bytes = 4 + 8 * entries + payload;
        let (mut idle, mut waited) = (0, 0);
        self.r.held += u64::from(self.h.commit_held(bytes, entries));
        loop {
            while self.h.commit_held(bytes, entries) && self.slice()? {
                waited += 1;
                self.r.held_slices += 1;
            }
            self.h.take_io();
            let reply = self.h.commit(batch, durability);
            let io = self.h.take_io();
            self.r.written += io.write_bytes;
            self.label(true);
            self.judge(
                OTHERS[0],
                Call {
                    bytes: io.write_bytes,
                    barriers: io.sync_calls,
                    directories: io.directory_syncs,
                },
            );
            match reply {
                Ok(()) => {
                    self.live_payload += payload as u64;
                    break;
                }
                Err(Refusal::Busy) if idle < 3 => {
                    self.r.refused += 1;
                    waited += 1;
                    self.r.held_slices += 1;
                    idle += usize::from(!self.slice()?);
                }
                Err(e) => return Err(format!("refused {e:?}")),
            }
        }
        self.r.wait = self.r.wait.max(waited);
        Ok(())
    }
}

/// `history` at `rows` under the service, the aged and edit histories after a sequential
/// fill, with `backlog` a 300 KiB strict commit at the end, on a layout seeded `seed`.
fn drive(history: History, rows: u32, backlog: bool, seed: Seed) -> Reading {
    let host = NativeDirectory::new(1, Options::default()).with_seed(seed);
    drive_on(&host, history, rows, backlog, false)
}

fn drive_on(
    host: &NativeDirectory,
    history: History,
    rows: u32,
    backlog: bool,
    measure_replay: bool,
) -> Reading {
    let dir = tempfile::tempdir().unwrap();
    let h = host.create(dir.path(), 1, 1).unwrap();
    let mut x = Driver {
        h,
        counts: Counts::default(),
        live: 0,
        recording: false,
        calls: 0,
        live_payload: 0,
        r: Reading::default(),
    };
    x.live = x.h.witnesses().live;
    let run = |x: &mut Driver| -> Result<(), String> {
        if matches!(history, History::Aged | History::Edits) {
            for (batch, durability) in commits(History::Sequential, rows, EditKind::Stamp) {
                x.offer(&batch, durability)?;
            }
            while x.slice()? {}
            x.r = Reading {
                findings: std::mem::take(&mut x.r.findings),
                ..Reading::default()
            };
        }
        x.recording = true;
        let mut fullest = 0;
        for (batch, durability) in commits(history, rows, history_edits()) {
            x.r.input += batch
                .entries()
                .map(|(k, v)| (k.len() + v.map_or(0, <[u8]>::len)) as u64)
                .sum::<u64>();
            x.offer(&batch, durability)?;
            x.r.batches += 1;
            if measure_replay {
                let selector = fs::read(dir.path().join("selector")).unwrap();
                let active = exact_store_reader::native_directory(1, &selector).unwrap();
                for (log, _, _) in x.h.witnesses().logs {
                    let len = fs::metadata(dir.path().join(&active).join(format!("l{log}")))
                        .unwrap()
                        .len();
                    x.r.log_file = x.r.log_file.max(len);
                }
                if x.r.log.2 > fullest {
                    fullest = x.r.log.2;
                    x.r.replay = replay_open(host, dir.path(), &active);
                }
            }
        }
        if backlog {
            let large = Operation::Put(b"large".to_vec(), vec![7; 300 << 10]);
            x.offer(&Batch::new([large]).unwrap(), Durability::Strict)?;
        }
        while x.slice()? {}
        Ok(())
    };
    if let Err(e) = run(&mut x) {
        x.r.findings.push(e);
    }
    x.r.batches = x.r.batches.max(1);
    x.r
}

/// Opens an image of the live store without a sealing close.
fn replay_open(host: &NativeDirectory, path: &Path, active: &str) -> (u64, u64) {
    let image = tempfile::tempdir().unwrap();
    let root = image.path();
    fs::copy(path.join("selector"), root.join("selector")).unwrap();
    fs::create_dir(root.join(active)).unwrap();
    for file in fs::read_dir(path.join(active)).unwrap() {
        let file = file.unwrap();
        fs::copy(file.path(), root.join(active).join(file.file_name())).unwrap();
    }
    NativeDirectory::take_work();
    let reopened = host.open(root, 1).unwrap();
    let log_reads = NativeDirectory::take_work().by[4].read_bytes;
    (log_reads, reopened.log_occupancy().1)
}

fn at(calls: &[Call], q: f64, by: impl Fn(&Call) -> f64) -> f64 {
    let mut v: Vec<f64> = calls.iter().map(by).collect();
    v.sort_by(f64::total_cmp);
    v.get(((v.len().max(1) - 1) as f64 * q).round() as usize)
        .copied()
        .unwrap_or(0.0)
}

fn report(name: &str, r: &Reading) {
    for (label, calls) in &r.calls {
        let most = calls
            .iter()
            .copied()
            .max_by(|a, b| a.ms().total_cmp(&b.ms()));
        let most = most.unwrap_or_default();
        println!(
            "CALLS {name} {label:>17}: {:>7.3} a batch; bytes p95 {:>9.0} most {:>9}; barriers p95 {:>3.0} most {:>3}; longest {:>5.1} ms ({} B, {} barriers)",
            calls.len() as f64 / r.batches as f64,
            at(calls, 0.95, |c| c.bytes as f64),
            calls.iter().map(|c| c.bytes).max().unwrap_or(0),
            at(calls, 0.95, |c| (c.barriers + c.directories) as f64),
            calls
                .iter()
                .map(|c| c.barriers + c.directories)
                .max()
                .unwrap_or(0),
            most.ms(),
            most.bytes,
            most.barriers + most.directories,
        );
    }
    println!(
        "OFFERS {name}: {} refused, {} held, longest wait {} calls; {:.3} bytes written an input byte; value files at most {} B; largest publication {} B; holders at most {}; discarded {}",
        r.refused,
        r.held,
        r.wait,
        r.written as f64 / r.input.max(1) as f64,
        r.peak,
        r.counts.largest,
        r.counts.holders,
        r.counts.discarded,
    );
}

#[test]
#[ignore = "the freeze watermark on the aged histories and mixed fills, hourly"]
fn freeze_watermark_keeps_flush_barriers_and_waits_bounded() {
    let start = std::time::Instant::now();
    let mut failures = Vec::new();
    let options = Options::default();
    for rows in [3_000_u32, 24_000] {
        for history in [History::Aged, History::Sequential, History::Scattered] {
            let expected = if history == History::Aged {
                128 * u64::from(rows / 3_000)
            } else {
                u64::from(rows.div_ceil(350))
            };
            let read = |host| drive_on(&host, history, rows, false, true);
            let before = read(one_mib_directory());
            let after = read(NativeDirectory::new(1, options));
            for (which, r) in [("1 MiB", &before), ("candidate", &after)] {
                let count = |name: &str| r.calls.get(name).map_or(0, Vec::len);
                let flush = r
                    .calls
                    .get("flush sync")
                    .into_iter()
                    .flatten()
                    .map(|c| c.barriers)
                    .sum::<u64>();
                let calls = r.calls.values().flatten();
                let barriers = calls.clone().map(|c| c.barriers).sum::<u64>();
                let dirs = calls.map(|c| c.directories).sum::<u64>();
                // The empty final strict commit seals the history but contributes no batch.
                let batches = r.batches - 1;
                let holder = r.counts.largest;
                println!(
                    "WATERMARK {history:?} {rows} {which}: batches {batches}, freezes {}, flushes {}, \
                     flush barriers {flush}, all file barriers {barriers}, dirs {dirs}, held slices {}, \
                     offers held {}, max wait {}, log occupancy {:?}, largest file {}, replay {:?}, \
                     flush publication {}, frozen payload {}, holder appends {holder}, findings {:?}, {:?}",
                    count("freeze"),
                    count("flush root"),
                    r.held_slices,
                    r.held,
                    r.wait,
                    r.log,
                    r.log_file,
                    r.replay,
                    r.flush_publication,
                    r.frozen_payload,
                    r.findings,
                    start.elapsed(),
                );
                failures.extend(
                    r.findings
                        .iter()
                        .map(|f| format!("{history:?} {rows} {which}: {f}")),
                );
                if batches != expected {
                    failures.push(format!(
                        "{history:?} {rows} {which}: accepted {batches} batches, expected {expected}"
                    ));
                }
                if r.log.0 > options.replay_bytes
                    || r.log.1 > options.replay_entries
                    || r.log.2 > options.backpressure_bytes
                {
                    failures.push(format!(
                        "{history:?} {rows} {which}: log occupancy {:?} is above its bound",
                        r.log
                    ));
                }
                if !(1..=12 << 20).contains(&r.log_file) {
                    failures.push(format!(
                        "{history:?} {rows} {which}: largest log is {} B, outside the file bound",
                        r.log_file
                    ));
                }
                if !(1..=24 << 20).contains(&r.replay.0) || r.replay.1 != r.log.1 {
                    failures.push(format!("{history:?} {rows} {which}: replay read {} B and kept {} entries, expected at most 24 MiB and exactly {} entries", r.replay.0, r.replay.1, r.log.1));
                }
                if which == "candidate" && history == History::Aged {
                    failures.extend(
                        flush_barrier_bound(flush, batches)
                            .err()
                            .map(|e| format!("{history:?} {rows}: {e}")),
                    );
                }
                if which == "1 MiB" && history == History::Aged {
                    match flush_barrier_bound(flush, batches) {
                        Err(seed) => println!("1 MiB seed {history:?} {rows}: {seed}"),
                        Ok(()) => failures.push(format!(
                            "{history:?} {rows}: the 1 MiB seed met the flush barrier bound"
                        )),
                    }
                }
            }
            if after.held_slices > before.held_slices {
                failures.push(format!(
                    "{history:?} {rows}: {} held slices, above the 1 MiB count {}",
                    after.held_slices, before.held_slices
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

fn flush_barrier_bound(flush: u64, batches: u64) -> Result<(), String> {
    if flush * 4 > batches * 3 {
        return Err(format!(
            "{flush}/{batches} flush file barriers a batch, above 0.75"
        ));
    }
    Ok(())
}

fn judged(history: History, rows: u32, backlog: bool, seed: Seed) -> Result<(), String> {
    let r = drive(history, rows, backlog, seed);
    report(
        &format!(
            "{history:?} {rows}{}",
            if backlog { " backlog" } else { "" }
        ),
        &r,
    );
    match r.findings.first() {
        Some(first) => Err(format!("{} findings; first: {first}", r.findings.len())),
        None => Ok(()),
    }
}

/// The law on the aged history, with and without a backlog, the sustained edits and the
/// sequential fill at 3,000 rows.
#[test]
#[ignore = "the law at 3,000 rows, about three minutes, hourly"]
fn every_call_of_a_job_appends_at_most_a_slice_and_one_holder_holds() {
    let mut failures = Vec::new();
    for (history, backlog) in [
        (History::Aged, false),
        (History::Aged, true),
        (History::Edits, false),
        (History::Sequential, false),
    ] {
        if let Err(e) = judged(history, 3_000, backlog, Seed::None) {
            failures.push(format!("{history:?}: {e}"));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
#[ignore = "the law at 24,000 rows, eightfold the gate's histories, and the scattered fill, hourly"]
fn every_call_of_a_job_appends_at_most_a_slice_at_24_000_rows() {
    let mut failures = Vec::new();
    for (history, backlog) in [
        (History::Aged, false),
        (History::Aged, true),
        (History::Edits, false),
        (History::Sequential, false),
        (History::Scattered, false),
    ] {
        if let Err(e) = judged(history, 24_000, backlog, Seed::None) {
            failures.push(format!("{history:?}: {e}"));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// The seeds the law refuses: a job in one call, a relocation in one call, and a flush
/// that begins while another job holds appends.
#[test]
#[ignore = "three seeded histories at 3,000 rows, about a minute, hourly"]
fn seeded_whole_calls_and_two_holders_are_refused() {
    let whole = judged(History::Aged, 3_000, false, Seed::WholeCall).unwrap_err();
    assert!(whole.contains("flush root call appended"), "{whole}");
    println!("seed WholeCall: {whole}");
    let relocation = judged(History::Edits, 3_000, false, Seed::RelocationInOneCall);
    let relocation = relocation.unwrap_err();
    assert!(
        relocation.contains("relocation root call appended"),
        "{relocation}"
    );
    println!("seed RelocationInOneCall: {relocation}");
    let two = judged(History::Aged, 3_000, false, Seed::TwoHolders).unwrap_err();
    assert!(two.contains("two jobs held appends at once"), "{two}");
    println!("seed TwoHolders: {two}");
}

/// A value of 2 MiB is appended across five calls, and every get between calls answers
/// it whole; seeded, a value cut at a call's end is published without its rest.
fn large_value(seed: Seed) -> Result<u64, String> {
    let dir = tempfile::tempdir().unwrap();
    let mut h = NativeDirectory::new(1, Options::default())
        .with_seed(seed)
        .create(dir.path(), 1, 1)
        .unwrap();
    while h.maintain().unwrap() {}
    let value: Vec<u8> = (0..2u32 << 20).map(|n| (n % 251) as u8).collect();
    let batch = Batch::new([Operation::Put(b"v".to_vec(), value.clone())]).unwrap();
    h.commit(&batch, Durability::Strict).unwrap();
    let (mut calls, mut appends) = (0, 0);
    let mut more = true;
    while more {
        let was = h.layout_counts().steps[0];
        more = h.maintain().map_err(|e| format!("a call refused {e:?}"))?;
        appends += h.layout_counts().steps[0] - was;
        calls += 1;
        match h.get(b"v") {
            Ok(Some(v)) if v == value => {}
            Ok(other) => {
                return Err(format!(
                    "after call {calls} the value read {:?} bytes",
                    other.map(|v| v.len())
                ))
            }
            Err(e) => return Err(format!("after call {calls} a get refused {e:?}")),
        }
    }
    drop(h);
    let h = NativeDirectory::new(1, Options::default())
        .open(dir.path(), 1)
        .unwrap();
    match h.get(b"v") {
        Ok(Some(v)) if v == value => Ok(appends),
        other => Err(format!(
            "after reopen the value read {:?}",
            other.map(|v| v.map(|v| v.len()))
        )),
    }
}

#[test]
fn a_value_above_a_slice_is_appended_across_calls_and_published_whole() {
    let appends = large_value(Seed::None).unwrap();
    assert!(appends >= 4, "the 2 MiB value took {appends} append calls");
    let seeded = large_value(Seed::PublishBeforeWhole).unwrap_err();
    assert!(
        seeded.contains("refused") || seeded.contains("read"),
        "{seeded}"
    );
    println!("{appends} append calls; seed PublishBeforeWhole: {seeded}");
}
