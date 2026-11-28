//! The strict reply window and the worker calls made inside it.
use super::{
    values::EditKind,
    workload::{self, count_io, Reading},
    FileIo,
};
use exact_store_api::{Refusal, Store};
use exact_store_file_host::{Handle, Retired};
use exact_store_web::native::runs::{Job, JobStep, Maintenance};
use std::{
    collections::BTreeMap,
    fmt,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Kind {
    Job(Job, JobStep),
    Prepare(Job),
    Freeze,
    Staging,
    Retirement,
    Floor,
    TailCount,
    Idle,
    Checkpoint,
    Other,
}

fn job_name(job: Job) -> &'static str {
    match job {
        Job::Flush => "flush",
        Job::Merge => "merge",
        Job::PartCleaning => "part-cleaning",
        Job::ValueRelocation => "value-relocation",
    }
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Job(job, step) => {
                let step = match step {
                    JobStep::Append => "append",
                    JobStep::Sync => "sync",
                    JobStep::Root => "root",
                };
                return write!(f, "{}-{step}", job_name(*job));
            }
            Self::Prepare(job) => return write!(f, "{}-prepare", job_name(*job)),
            Self::Freeze => "freeze",
            Self::Staging => "staging",
            Self::Retirement => "retirement",
            Self::Floor => "floor",
            Self::TailCount => "tail-count",
            Self::Idle => "idle",
            Self::Checkpoint => "checkpoint",
            Self::Other => "other",
        })
    }
}

pub(super) enum Activity {
    Native(Maintenance, Retired, [u64; 4]),
    Sqlite(usize),
    Other,
}

pub(super) fn native_activity(store: &Handle) -> Activity {
    let (step, retired, witnesses) = store.service_work();
    Activity::Native(step, retired, witnesses)
}

struct NativeEffects {
    /// Retired files unlinked, those a directory sync for another cause carried, and
    /// retirement's own directory syncs.
    retired: u64,
    carried: u64,
    syncs: u64,
    witnesses: Vec<&'static str>,
}

impl Activity {
    fn kind(before: Self, after: Self) -> (Kind, Option<NativeEffects>) {
        match (before, after) {
            (Self::Sqlite(before), Self::Sqlite(after)) if after > before => {
                (Kind::Checkpoint, None)
            }
            (Self::Native(_, was, seen), Self::Native(step, now, written)) => {
                let (retired, carried) = (now.unlinked - was.unlinked, now.carried - was.carried);
                let syncs = now.syncs - was.syncs;
                let witnesses: Vec<_> = ["freeze", "deadline", "idle", "slice"]
                    .into_iter()
                    .zip(seen.into_iter().zip(written))
                    .filter_map(|(cause, (seen, written))| (written > seen).then_some(cause))
                    .collect();
                let kind = match step {
                    Maintenance::Job(job, step) => Kind::Job(job, step),
                    Maintenance::Prepare(job) => Kind::Prepare(job),
                    Maintenance::TailCount => Kind::TailCount,
                    Maintenance::Freeze => Kind::Freeze,
                    Maintenance::Staging => Kind::Staging,
                    Maintenance::Idle if retired > 0 || syncs > 0 => Kind::Retirement,
                    Maintenance::Idle if !witnesses.is_empty() => Kind::Floor,
                    Maintenance::Idle => Kind::Idle,
                    Maintenance::None => Kind::Other,
                };
                let effects = NativeEffects {
                    retired,
                    carried,
                    syncs,
                    witnesses,
                };
                (kind, Some(effects))
            }
            _ => (Kind::Other, None),
        }
    }
}

pub(super) struct Call {
    kind: Kind,
    time: Duration,
    pub io: FileIo,
    effects: Option<NativeEffects>,
}

impl Call {
    pub fn time(&self) -> Duration {
        self.time
    }

    pub fn nanos(&self) -> u64 {
        ns(self.time)
    }

    pub fn measure<S: Store>(
        store: &mut S,
        meter: &dyn Fn(&S) -> FileIo,
        observe: &dyn Fn(&S) -> Activity,
    ) -> (Result<bool, Refusal>, Instant, Instant, Self) {
        let before = observe(store);
        let start = Instant::now();
        let result = store.maintain();
        let end = Instant::now();
        let io = meter(store);
        let (kind, effects) = Activity::kind(before, observe(store));
        let time = end.duration_since(start);
        (
            result,
            start,
            end,
            Self {
                kind,
                time,
                io,
                effects,
            },
        )
    }
}

impl fmt::Display for Call {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            r#"{{"kind":"{}","ns":{},"io":{}"#,
            self.kind,
            self.time.as_nanos(),
            Traffic(self.io),
        )?;
        if let Some(effects) = &self.effects {
            write!(
                f,
                r#","retirements":{},"carried":{},"retirement_syncs":{},"witnesses":{:?}"#,
                effects.retired, effects.carried, effects.syncs, effects.witnesses
            )?;
        }
        f.write_str("}")
    }
}

struct Traffic(FileIo);

impl Traffic {
    fn counts(&self) -> [u64; 3] {
        [
            self.0.write_bytes,
            self.0.sync_calls,
            self.0.directory_syncs,
        ]
    }
}

impl fmt::Display for Traffic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [bytes, barriers, directories] = self.counts();
        write!(
            f,
            r#"{{"write_bytes":{bytes},"barriers":{barriers},"directory_syncs":{directories}}}"#
        )
    }
}

pub(super) struct Timeline {
    start: Instant,
    last: Instant,
    offer: Duration,
    offer_io: FileIo,
    total: FileIo,
    calls: Vec<Call>,
    background_wait: Duration,
}

impl Timeline {
    pub fn new() -> Self {
        Self::since(Instant::now(), Duration::ZERO)
    }

    pub fn since(start: Instant, background_wait: Duration) -> Self {
        Self {
            start,
            last: start + background_wait,
            offer: Duration::ZERO,
            offer_io: FileIo::default(),
            total: FileIo::default(),
            calls: Vec::new(),
            background_wait,
        }
    }

    fn account_offer(&mut self, until: Instant, io: FileIo) {
        self.offer += until.duration_since(self.last);
        count_io(&mut self.offer_io, io);
        count_io(&mut self.total, io);
    }

    pub fn maintain<S: Store>(
        &mut self,
        store: &mut S,
        meter: &dyn Fn(&S) -> FileIo,
        observe: &dyn Fn(&S) -> Activity,
    ) -> Result<bool, Refusal> {
        let offer_io = meter(store);
        let (result, start, end, call) = Call::measure(store, meter, observe);
        self.account_offer(start, offer_io);
        self.last = end;
        count_io(&mut self.total, call.io);
        self.calls.push(call);
        result
    }

    pub fn finish(mut self, end: Instant, offer_io: FileIo, retries: u64) -> BatchWork {
        self.account_offer(end, offer_io);
        BatchWork {
            reply: end.duration_since(self.start),
            offer: self.offer,
            offer_io: self.offer_io,
            total: self.total,
            calls: self.calls,
            retries,
            background_wait: self.background_wait,
        }
    }
}

pub(super) struct BatchWork {
    pub reply: Duration,
    offer: Duration,
    offer_io: FileIo,
    total: FileIo,
    calls: Vec<Call>,
    retries: u64,
    background_wait: Duration,
}

impl BatchWork {
    fn service_time(&self) -> Duration {
        self.background_wait + self.calls.iter().map(|call| call.time).sum::<Duration>()
    }

    fn split(&self, index: usize) -> impl fmt::Display + '_ {
        let longest = self.calls.iter().max_by_key(|call| call.time);
        BatchFields {
            batch: self,
            index,
            longest,
        }
    }
}

struct BatchFields<'a> {
    batch: &'a BatchWork,
    index: usize,
    longest: Option<&'a Call>,
}

impl fmt::Display for BatchFields<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let batch = self.batch;
        write!(
            f,
            r#""batch":{},"reply_ns":{},"offer_ns":{},"service_ns":{},"service_calls":{},"busy_retries":{},"io":{},"offer_io":{},"largest_call":"#,
            self.index,
            batch.reply.as_nanos(),
            batch.offer.as_nanos(),
            batch.service_time().as_nanos(),
            batch.calls.len(),
            batch.retries,
            Traffic(batch.total),
            Traffic(batch.offer_io),
        )?;
        match self.longest {
            Some(call) => call.fmt(f),
            None => f.write_str("null"),
        }
    }
}

#[derive(Default)]
struct Work<'a> {
    time: Duration,
    io: FileIo,
    count: usize,
    longest: Option<&'a Call>,
}

impl<'a> Work<'a> {
    fn add(&mut self, call: &'a Call) {
        self.time += call.time;
        count_io(&mut self.io, call.io);
        self.count += 1;
        if self.longest.is_none_or(|longest| call.time > longest.time) {
            self.longest = Some(call);
        }
    }
}

fn emit_kinds(reading: Reading<'_>, phase: &str, kinds: BTreeMap<Kind, Work<'_>>, batches: usize) {
    if reading.backend == "native" {
        let other = kinds.get(&Kind::Other).map_or(0, |work| work.count);
        reading.detail(
            &format!("{phase}-unnamed"),
            format_args!(r#""calls":{other}"#),
        );
        assert_eq!(other, 0, "native has unnamed service calls in {phase}");
    }
    for (kind, work) in kinds {
        let rates = if reading.backend == "native" {
            let batches = batches as f64;
            let [bytes, barriers, directories] = Traffic(work.io).counts();
            format!(
                r#", "calls_per_100_batches":{:.6},"ms_per_batch":{:.6},"write_bytes_per_batch":{:.6},"barriers_per_batch":{:.6},"directory_syncs_per_batch":{:.6}"#,
                100.0 * work.count as f64 / batches,
                work.time.as_secs_f64() * 1e3 / batches,
                bytes as f64 / batches,
                barriers as f64 / batches,
                directories as f64 / batches,
            )
        } else {
            String::new()
        };
        reading.detail(
            &format!("{phase}-kind"),
            format_args!(
                r#""service_kind":"{kind}","calls":{},"ns":{},"io":{},"largest_call":{}{rates}"#,
                work.count,
                work.time.as_nanos(),
                Traffic(work.io),
                work.longest.unwrap(),
            ),
        );
    }
}

fn by_kind<'a>(calls: impl Iterator<Item = &'a Call>) -> BTreeMap<Kind, Work<'a>> {
    let mut kinds = BTreeMap::<Kind, Work>::new();
    for call in calls {
        kinds.entry(call.kind).or_default().add(call);
    }
    kinds
}

fn check_kind_totals(
    kinds: &BTreeMap<Kind, Work<'_>>,
    expected_calls: usize,
    mut accounted: FileIo,
    total: FileIo,
) -> Result<(), &'static str> {
    let mut calls = 0;
    for work in kinds.values() {
        count_io(&mut accounted, work.io);
        calls += work.count;
    }
    if calls != expected_calls || Traffic(accounted).counts() != Traffic(total).counts() {
        return Err("per-kind service totals omit calls or I/O");
    }
    Ok(())
}

pub(super) const STRICT_WIDTH: u32 = 100;
pub(super) const STRICT_BATCHES: u32 = 100;

#[derive(Default)]
pub(super) struct Batches(pub Vec<BatchWork>);

impl Batches {
    pub fn check(&self, backend: &str, expected: usize) {
        assert_eq!(self.0.len(), expected);
        for batch in &self.0 {
            check_clock(batch.reply, batch.offer, batch.service_time()).unwrap();
            match backend {
                "native" => assert_eq!(batch.calls.len() as u64, batch.total.maintenance_slices),
                "sqlite" => assert_eq!(batch.calls.len() as u64, batch.retries),
                _ => {}
            }
        }
        self.check_kinds(&self.by_kind()).unwrap();
    }

    fn check_kinds(&self, kinds: &BTreeMap<Kind, Work<'_>>) -> Result<(), &'static str> {
        let (offer, total) = self.io();
        check_kind_totals(
            kinds,
            self.0.iter().map(|batch| batch.calls.len()).sum(),
            offer,
            total,
        )
    }

    pub fn io(&self) -> (FileIo, FileIo) {
        let (mut offer, mut total) = (FileIo::default(), FileIo::default());
        for batch in &self.0 {
            count_io(&mut offer, batch.offer_io);
            count_io(&mut total, batch.total);
        }
        (offer, total)
    }

    fn by_kind(&self) -> BTreeMap<Kind, Work<'_>> {
        by_kind(self.0.iter().flat_map(|batch| &batch.calls))
    }

    pub fn emit_waits(&self, reading: Reading<'_>) {
        let mut calls: Vec<_> = self.0.iter().map(|batch| batch.calls.len()).collect();
        calls.sort_unstable();
        let [p50, p95, most] = [50, 95, 100].map(|pct| calls[rank_index(pct, calls.len())]);
        reading.detail(
            "strict-100-call-waits",
            format_args!(r#""p50":{p50},"p95":{p95},"most":{most}"#),
        );
    }

    pub fn emit(&self, reading: Reading<'_>, phase: &str, width: u64, expected: usize) {
        self.check(reading.backend, expected);
        let mut ranks: Vec<_> = (0..self.0.len()).collect();
        ranks.sort_unstable_by_key(|&index| (self.0[index].reply, index));
        for (pct, rank) in [(50, "p50"), (95, "p95"), (99, "p99"), (100, "slowest")] {
            let index = ranks[rank_index(pct, ranks.len())];
            reading.detail(
                &format!("{phase}-rank"),
                format_args!(r#""rank":"{rank}",{}"#, self.0[index].split(index + 1)),
            );
        }

        let (offer, total) = self.io();
        let reply: Duration = self.0.iter().map(|batch| batch.reply).sum();
        let offer_time: Duration = self.0.iter().map(|batch| batch.offer).sum();
        let service_time: Duration = self.0.iter().map(BatchWork::service_time).sum();
        let service_calls: usize = self.0.iter().map(|batch| batch.calls.len()).sum();
        reading.detail(
            &format!("{phase}-summary"),
            format_args!(
                r#""batches":{},"reply_ns":{},"offer_ns":{},"service_ns":{},"service_calls":{},"io":{},"offer_io":{}"#,
                self.0.len(),
                reply.as_nanos(),
                offer_time.as_nanos(),
                service_time.as_nanos(),
                service_calls,
                Traffic(total),
                Traffic(offer),
            ),
        );
        emit_kinds(reading, phase, self.by_kind(), self.0.len());

        let replies: Vec<_> = self.0.iter().map(|batch| ns(batch.reply)).collect();
        reading.samples(phase, &replies, total, width, 0);
        for (index, batch) in self.0.iter().enumerate() {
            reading.detail(
                &format!("{phase}-batch"),
                format_args!("{}", batch.split(index + 1)),
            );
            emit_calls(
                reading,
                &format!("{phase}-service"),
                format_args!(r#""batch":{}"#, index + 1),
                &batch.calls,
            );
        }
    }
}

#[derive(Default)]
pub(super) struct ServiceWindow {
    pub calls: Vec<Call>,
    pub idle: bool,
    pub background_wait: Duration,
}

pub(super) fn emit_windows(reading: Reading<'_>, phase: &str, windows: &[ServiceWindow]) {
    let mut total = Work::default();
    for (index, window) in windows.iter().enumerate() {
        let mut work = Work::default();
        for call in &window.calls {
            work.add(call);
            total.add(call);
        }
        let batch = index + 2;
        reading.detail(
            phase,
            format_args!(
                r#""before_batch":{batch},"idle_before_arrival":{},"calls":{},"ns":{},"background_wait_ns":{},"io":{}"#,
                window.idle, work.count, ns(work.time), ns(window.background_wait), Traffic(work.io),
            ),
        );
        emit_calls(
            reading,
            &format!("{phase}-service"),
            format_args!(r#""before_batch":{batch}"#),
            &window.calls,
        );
    }
    let kinds = by_kind(windows.iter().flat_map(|window| &window.calls));
    check_kind_totals(&kinds, total.count, FileIo::default(), total.io).unwrap();
    if reading.backend == "native" {
        assert_eq!(total.count as u64, total.io.maintenance_slices);
    }
    let idle = windows.iter().filter(|window| window.idle).count();
    reading.detail(
        &format!("{phase}-summary"),
        format_args!(
            r#""windows":{},"idle_before_arrival":{idle},"calls":{},"ns":{},"io":{}"#,
            windows.len(),
            total.count,
            ns(total.time),
            Traffic(total.io),
        ),
    );
    emit_kinds(reading, phase, kinds, windows.len());
}

pub(super) struct Drain {
    barrier: Option<BatchWork>,
    pub calls: Vec<Call>,
}

impl Drain {
    pub fn new(barrier: Option<BatchWork>) -> Self {
        Self {
            barrier,
            calls: Vec::new(),
        }
    }

    pub fn io(&self) -> FileIo {
        let mut total = self
            .barrier
            .as_ref()
            .map_or_else(FileIo::default, |batch| batch.total);
        for call in &self.calls {
            count_io(&mut total, call.io);
        }
        total
    }

    pub fn emit(&self, reading: Reading<'_>, phase: &str, elapsed: Duration) {
        let mut work = Work::default();
        let barrier_calls = self.barrier.as_ref().map_or(&[][..], |batch| &batch.calls);
        for call in barrier_calls.iter().chain(&self.calls) {
            work.add(call);
        }
        let count = work.count;
        let reply = elapsed.as_nanos();
        let service = work.time.as_nanos();
        let barrier = self.barrier.as_ref().map_or_else(
            || "null".to_string(),
            |batch| format!("{{{}}}", batch.split(0)),
        );
        reading.detail(
            &format!("{phase}-summary"),
            format_args!(
                r#""reply_ns":{reply},"offer_ns":{},"service_ns":{service},"service_calls":{count},"io":{},"barrier":{barrier},"largest_call":{}"#,
                reply - service,
                Traffic(self.io()),
                work.longest.unwrap(),
            ),
        );
        let phase = format!("{phase}-service");
        emit_calls(
            reading,
            &phase,
            format_args!(r#""stage":"barrier""#),
            barrier_calls,
        );
        emit_calls(
            reading,
            &phase,
            format_args!(r#""stage":"drain""#),
            &self.calls,
        );
    }
}

fn emit_calls(reading: Reading<'_>, phase: &str, source: fmt::Arguments<'_>, calls: &[Call]) {
    for (index, call) in calls.iter().enumerate() {
        reading.detail(
            phase,
            format_args!(r#"{source},"call":{},"service":{call}"#, index + 1),
        );
    }
}

fn ns(time: Duration) -> u64 {
    time.as_nanos().try_into().unwrap()
}

fn rank_index(pct: usize, samples: usize) -> usize {
    (pct * samples).div_ceil(100) - 1
}

fn check_clock(reply: Duration, offer: Duration, service: Duration) -> Result<(), &'static str> {
    if reply == offer + service {
        Ok(())
    } else {
        Err("reply clock omits time accounted for by offer and service")
    }
}

pub(super) fn check(shapes: &[&str]) {
    let root = tempfile::tempdir().unwrap();
    for &shape in shapes {
        let [native, sqlite] = ["native", "sqlite"].map(|backend| {
            let path = tempfile::tempdir_in(root.path()).unwrap();
            let run =
                |mode| workload::dispatch(mode, backend, shape, 0, path.path(), EditKind::Whole);
            run("fill");
            let reading = run("write-strict").unwrap();
            reading.batches.check(backend, STRICT_BATCHES as usize);
            reading.batches
        });
        assert_eq!(native.0.len(), sqlite.0.len());
        let mut kinds = native.by_kind();
        let omitted = *kinds.keys().next().expect("native must run service calls");
        kinds.remove(&omitted);
        let refusal = native.check_kinds(&kinds).unwrap_err();
        println!("{shape}: SEED dropped {omitted}: {refusal}");
        if let Some(unknown) = native.by_kind().get(&Kind::Other) {
            panic!(
                "native has {} unnamed calls, largest: {}",
                unknown.count,
                unknown.longest.unwrap()
            );
        }
        let busy = sqlite
            .0
            .iter()
            .find(|batch| batch.retries > 0)
            .expect("the real SQLite workload must run maintenance after Busy");
        assert!(busy.calls.iter().any(|call| call.kind == Kind::Checkpoint));
        // The old SQLite clock returned only offer time after a Busy retry.
        let refusal = check_clock(busy.offer, busy.offer, busy.service_time()).unwrap_err();
        println!(
            "{shape}: {} batches per store; SEED refused: {refusal}",
            sqlite.0.len()
        );
    }
}
