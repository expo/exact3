//! The start's three promises to a host whose thread may not wait.
//!
//! 1. No file or store work on the caller's thread: every call the directory's factory, the
//!    directory and its store make is logged with its thread, and none is the caller's. The
//!    seed builds the directory on the caller (the factory called in `start`).
//! 2. Wakes on any thread, any number of times, coalesced by the host into one pump a burst,
//!    reach `Ready`; a pump with nothing queued returns `Waiting` and changes nothing. The
//!    seed is a door whose pump does not mark the writer pumped: the next answer never wakes.
//! 3. Dropping a start that waits on its store's open, or a started collection without its
//!    end, returns at once; the writer's thread drops the store's handle when the open
//!    returns, and a fresh start on the path reaches `Ready`. The seed is a handle whose drop
//!    forgets its store, so the lease outlives it: the fresh start is refused busy.

use super::support::*;
use exact_core_origin::CollectionCapability;
use exact_engine_api::{Acknowledgement, Engine as _, Verdict};
use exact_origin_start::{Door, Progress, Retry, StartRefused, Started, Why};
use exact_partition_writer::{NotPosted, Posted};
use exact_store_api::Refusal;
use std::sync::Arc;
use std::thread::ThreadId;
use std::time::{Duration, Instant};

/// How many calls were logged, or each call made on `caller`.
fn off_caller(log: &Log, caller: ThreadId) -> Result<usize, Vec<&'static str>> {
    let calls = log.calls();
    let on: Vec<_> = calls
        .iter()
        .filter(|c| c.thread == caller)
        .map(|c| c.what)
        .collect();
    match on.is_empty() {
        true => Ok(calls.len()),
        false => Err(on),
    }
}

/// A start to `Ready` and its drop, its directory built by `build` from the factory; the
/// check's verdict on where its calls ran.
fn calls_of(
    build: impl FnOnce(&Log) -> Box<dyn FnOnce() -> Recorded + Send>,
) -> Result<usize, Vec<&'static str>> {
    let (_dir, path) = directory();
    let log = Log::default();
    let caller = std::thread::current().id();
    let factory = build(&log);
    let Progress::Ready(started) = started(&path, factory) else {
        panic!("the start is ready");
    };
    drop(started);
    log.until_released();
    let whats = log.whats();
    assert_eq!(whats[..2], ["factory", "open_next"], "{whats:?}");
    off_caller(&log, caller)
}

#[test]
fn a_start_does_no_file_or_store_work_on_its_caller() {
    let calls = calls_of(|log| Box::new(factory(log, Plan::default())));
    assert!(
        calls.unwrap() >= 4,
        "the factory, the open, its reads and the drop"
    );
}

#[test]
fn seeded_a_directory_built_on_the_caller_is_refused() {
    let calls = calls_of(|log| {
        let built = factory(log, Plan::default())();
        Box::new(move || built)
    });
    assert_eq!(calls, Err(vec!["factory"]));
}

#[test]
fn wakes_from_any_thread_reach_ready_with_one_pump_a_burst() {
    let (_dir, path) = directory();
    let signal = Arc::new(Signal::default());
    let noise = |n| {
        let wake = waker(&signal);
        std::thread::spawn(move || (0..n).for_each(|_| wake()))
    };
    // Wakes before the start, during it, and after it is ready, from other threads.
    noise(8).join().unwrap();
    let during = noise(64);
    let starting = begin(&path, factory(&Log::default(), Plan::default()), &signal);
    let (progress, pumps) = drive(starting, &signal);
    during.join().unwrap();
    let Progress::Ready(mut started) = progress else {
        panic!("the start is ready");
    };
    noise(64).join().unwrap();
    assert!(
        pumps as u64 <= signal.wakes(),
        "{pumps} pumps, {} wakes",
        signal.wakes()
    );
    assert_eq!(
        started.pump(),
        0,
        "a wake with nothing queued delivers nothing"
    );
    assert_eq!(
        served(&mut started, &signal, BOUND),
        Ok(2),
        "the open and the read"
    );
}

#[test]
fn a_pump_with_nothing_queued_returns_waiting_and_changes_nothing() {
    let (_dir, path) = directory();
    let (log, gate) = (Log::default(), Arc::new(Gate::default()));
    let plan = Plan {
        hold: Some(gate.clone()),
        ..Plan::default()
    };
    let signal = Arc::new(Signal::default());
    let starting = begin(&path, factory(&log, plan), &signal);
    log.until("open_next");
    let before = (log.whats(), signal.wakes());
    let pumped = Instant::now();
    let Progress::Waiting(starting) = starting.pump() else {
        panic!("waiting on the open");
    };
    let Progress::Waiting(starting) = starting.pump() else {
        panic!("waiting on the open");
    };
    assert!(
        pumped.elapsed() < Duration::from_secs(1),
        "{:?}",
        pumped.elapsed()
    );
    assert_eq!((log.whats(), signal.wakes()), before);
    gate.release();
    assert!(matches!(drive(starting, &signal).0, Progress::Ready(_)));
}

/// A door whose pump does not mark the writer pumped: the seed.
struct Unmarked(exact_origin_start::Writer<CollectionCapability>);

impl Door<CollectionCapability> for Unmarked {
    fn post(
        &self,
        work: Posted<CollectionCapability>,
    ) -> Result<(), Box<NotPosted<CollectionCapability>>> {
        self.0.post(work)
    }
    fn pumped(&self) {}
    fn close(&self) -> Result<usize, exact_partition_writer::Refused> {
        self.0.close()
    }
}

#[test]
fn seeded_a_pump_that_does_not_mark_the_writer_is_refused() {
    let (_dir, path) = directory();
    let signal = Arc::new(Signal::default());
    let starting = begin(&path, factory(&Log::default(), Plan::default()), &signal);
    let Progress::Ready(started) = drive(starting, &signal).0 else {
        panic!("the start is ready");
    };
    let mut started = started.with_door(Unmarked);
    let stranded = served(&mut started, &signal, Duration::from_secs(1));
    assert_eq!(
        stranded,
        Err((1, 1)),
        "the open's answer woke the host; the read's never does"
    );
}

/// Open the screen, then pump once for each burst of wakes until nothing posted is
/// unanswered: how many answers were delivered, or, when `bound` passes with no delivery,
/// how many are still unanswered and how many were delivered.
fn served<D: Door<CollectionCapability>>(
    started: &mut Started<Engine, D>,
    signal: &Signal,
    bound: Duration,
) -> Result<usize, (usize, usize)> {
    let engine = &mut started.engine.0;
    engine.open("/").unwrap();
    while let Some(revision) = engine.take_revision().unwrap() {
        let h = revision.header;
        let shown = Acknowledgement::new(h.session, h.revision, h.generation);
        assert_eq!(engine.acknowledge(shown), Verdict::Accepted);
    }
    // The count before the post: a writer that answers at once wakes after it.
    let seen = signal.wakes();
    started.post_released();
    assert!(started.outstanding > 0, "the screen's open is posted");
    let (mut seen, mut delivered, mut last) = (seen, 0, Instant::now());
    while started.outstanding > 0 {
        if last.elapsed() >= bound {
            return Err((started.outstanding, delivered));
        }
        let wakes = signal.wakes();
        if wakes == seen {
            std::thread::sleep(Duration::from_millis(1));
            continue;
        }
        seen = wakes;
        let pumped = started.pump();
        if pumped > 0 {
            (delivered, last) = (delivered + pumped, Instant::now());
        }
    }
    Ok(delivered)
}

/// Start over a directory whose `open_next` waits on a gate, drop the start while it
/// waits, open the gate, wait for the writer's thread to drop the handle, then start again
/// on the path: the fresh start's outcome. `forget` is the seed.
fn dropped_while_opening(forget: bool) -> Result<(), StartRefused> {
    let (_dir, path) = directory();
    let (log, gate) = (Log::default(), Arc::new(Gate::default()));
    let plan = Plan {
        hold: Some(gate.clone()),
        forget,
        ..Plan::default()
    };
    let signal = Arc::new(Signal::default());
    let starting = begin(&path, factory(&log, plan), &signal);
    log.until("open_next");
    let caller = std::thread::current().id();
    let dropping = Instant::now();
    drop(starting);
    let took = dropping.elapsed();
    assert!(took < Duration::from_secs(1), "the drop waited {took:?}");
    gate.release();
    log.until_released();
    assert_eq!(off_caller(&log, caller).map(|_| ()), Ok(()));
    let again = Log::default();
    match started(&path, factory(&again, Plan::default())) {
        Progress::Ready(_) => Ok(()),
        Progress::Refused(why) => Err(why),
        Progress::Waiting(_) => unreachable!("driven to its end"),
    }
}

/// Start to `Ready` and drop the started collection without its end; then start again on
/// the path: the fresh start's outcome. `forget` is the seed.
fn dropped_without_end(forget: bool) -> Result<(), StartRefused> {
    let (_dir, path) = directory();
    let log = Log::default();
    let plan = Plan {
        forget,
        ..Plan::default()
    };
    let Progress::Ready(started) = started(&path, factory(&log, plan)) else {
        panic!("the start is ready");
    };
    let dropping = Instant::now();
    drop(started);
    let took = dropping.elapsed();
    assert!(took < Duration::from_secs(1), "the drop waited {took:?}");
    log.until_released();
    let caller = std::thread::current().id();
    assert_eq!(off_caller(&log, caller).map(|_| ()), Ok(()));
    match started_again(&path) {
        Progress::Ready(_) => Ok(()),
        Progress::Refused(why) => Err(why),
        Progress::Waiting(_) => unreachable!("driven to its end"),
    }
}

fn started_again(path: &std::path::Path) -> Progress<Engine> {
    started(path, factory(&Log::default(), Plan::default()))
}

/// The seed's refusal: the forgotten handle's lease, busy, which a retry may outlast.
fn busy(refused: Result<(), StartRefused>) {
    let refused = refused.expect_err("the lease outlived its handle");
    let lease = exact_partition_writer::Refused::Store(Refusal::Busy);
    assert_eq!(refused.why, Why::Store(lease), "{}", refused.message());
    assert_eq!(refused.retry(), Retry::Later);
}

#[test]
fn a_start_dropped_while_its_store_opens_frees_the_path() {
    assert_eq!(dropped_while_opening(false), Ok(()));
}

#[test]
fn seeded_a_handle_forgotten_after_a_dropped_start_is_refused() {
    busy(dropped_while_opening(true));
}

#[test]
fn a_started_collection_dropped_without_its_end_frees_the_path() {
    assert_eq!(dropped_without_end(false), Ok(()));
}

#[test]
fn seeded_a_handle_forgotten_after_a_dropped_collection_is_refused() {
    busy(dropped_without_end(true));
}

/// Set in a re-run of this binary: the check runs alone in its process, so the threads it
/// counts are its own.
const ALONE: &str = "EXACT_TEST_START_ALONE";

/// This process's threads, and those named as the writer's. Linux keeps 15 bytes of a
/// thread's name, so the writer's `exact.partition` and any `exact.partition.…` read alike.
/// A thread that ends while it is listed is not counted.
#[cfg(target_os = "linux")]
fn threads() -> (usize, usize) {
    let tasks = std::fs::read_dir("/proc/self/task").unwrap();
    let names: Vec<_> = tasks
        .filter_map(|task| std::fs::read_to_string(task.ok()?.path().join("comm")).ok())
        .collect();
    let writers = names.iter().filter(|n| n.trim_end() == "exact.partition");
    (names.len(), writers.count())
}

/// `threads` after each of 200 ms of polls: a thread made by the drop names itself at once.
#[cfg(target_os = "linux")]
fn threads_for_a_while() -> Vec<(usize, usize)> {
    let since = Instant::now();
    let mut seen = vec![threads()];
    while since.elapsed() < Duration::from_millis(200) {
        std::thread::sleep(Duration::from_millis(2));
        let now = threads();
        if seen.last() != Some(&now) {
            seen.push(now);
        }
    }
    seen
}

/// A start dropped while its store opens makes no thread: the writer's own thread finishes
/// the open, runs the store's close and ends by itself, unjoined. Run alone in a re-run of
/// this binary, so the process's threads are the check's: on Linux they are counted through
/// `/proc/self/task`; elsewhere the check asserts the close and the end without a count.
#[test]
fn a_start_dropped_while_its_store_opens_makes_no_thread_and_its_writer_ends_itself() {
    let name = "promises::a_start_dropped_while_its_store_opens_makes_no_thread_and_its_writer_ends_itself";
    if std::env::var_os(ALONE).is_none() {
        let run = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name, "--nocapture", "--test-threads=1"])
            .env(ALONE, "1")
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&run.stdout);
        let failed = String::from_utf8_lossy(&run.stderr);
        assert!(run.status.success(), "{said}{failed}");
        assert!(
            said.contains("1 passed"),
            "the re-run ran the check: {said}"
        );
        return;
    }
    let (_dir, path) = directory();
    let (log, gate) = (Log::default(), Arc::new(Gate::default()));
    let plan = Plan {
        hold: Some(gate.clone()),
        ..Plan::default()
    };
    let signal = Arc::new(Signal::default());
    let starting = begin(&path, factory(&log, plan), &signal);
    log.until("open_next");
    #[cfg(target_os = "linux")]
    let (before, writers) = threads();
    #[cfg(target_os = "linux")]
    assert_eq!(writers, 1, "the writer's thread, waiting in the open");
    let dropping = Instant::now();
    drop(starting);
    let took = dropping.elapsed();
    assert!(took < Duration::from_secs(1), "the drop waited {took:?}");
    #[cfg(target_os = "linux")]
    assert_eq!(
        threads_for_a_while(),
        [(before, 1)],
        "the drop made no thread; the writer's waits in the open"
    );
    gate.release();
    log.until_released();
    assert_eq!(
        log.whats().last(),
        Some(&"close"),
        "the store's own close ran"
    );
    #[cfg(target_os = "linux")]
    {
        let since = Instant::now();
        while threads().1 > 0 {
            assert!(
                since.elapsed() < BOUND,
                "the writer's thread ends by itself"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(threads().0, before - 1, "no thread was left behind");
    }
}

/// The writer behind a door whose close does not close it: the seed.
struct Unclosed(exact_origin_start::Writer<CollectionCapability>);

impl Door<CollectionCapability> for Unclosed {
    fn post(
        &self,
        work: Posted<CollectionCapability>,
    ) -> Result<(), Box<NotPosted<CollectionCapability>>> {
        self.0.post(work)
    }
    fn pumped(&self) {
        self.0.pumped()
    }
    fn close(&self) -> Result<usize, exact_partition_writer::Refused> {
        Ok(0)
    }
}

/// A started collection's end, through `door`: whether the store's handle was closed when
/// the end returned, and what the end said.
fn ended<D: Door<CollectionCapability>>(
    door: impl FnOnce(exact_origin_start::Writer<CollectionCapability>) -> D,
) -> (Vec<&'static str>, exact_origin_start::Ended) {
    let (_dir, path) = directory();
    let log = Log::default();
    let Progress::Ready(started) = started(&path, factory(&log, Plan::default())) else {
        panic!("the start is ready");
    };
    let mut started = started.with_door(door);
    let ended = started.end(BOUND);
    let released = log.whats().into_iter();
    let released = released.filter(|w| matches!(*w, "close" | "drop"));
    (released.collect(), ended)
}

#[test]
fn an_end_closes_the_store_before_it_returns() {
    let (released, ended) = ended(|writer| writer);
    assert_eq!(released, ["close"]);
    let said = (ended.unsaved, ended.unstored_replies, ended.store_close);
    assert_eq!(said, (0, 0, None));
}

#[test]
fn seeded_an_end_that_does_not_close_is_refused() {
    assert_eq!(ended(Unclosed).0, Vec::<&str>::new());
}
