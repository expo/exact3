use super::support::*;
use exact_engine_api::{Acknowledgement, Answered, Engine as _, Event, Question, Verdict};
use exact_origin_start::{
    account_directory, AccountDirectory, AsyncClose, CloseProgress, Door, Ended, Progress, Retry,
    StartRefused, Started, Why, Writer,
};
use exact_partition_writer::{NotPosted, Posted, Refused};
use exact_plan::{
    collection::{Admission, CollectionPlan},
    Value,
};
use exact_store_api::Refusal;
use exact_store_file_host::{account_collection_partition, NativeDirectory};
use std::{
    cell::Cell,
    path::Path,
    sync::{mpsc, Arc},
    time::Instant,
};

const FIRST_KEY: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SECOND_KEY: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn number(issuer: &str, subject: &str) -> u128 {
    let plan = CollectionPlan::decode(envelope(), Admission::Open).unwrap();
    account_collection_partition(
        &plan.plan().app_id,
        issuer,
        subject,
        &plan.declaration().name,
    )
}

fn launch<D: exact_store_api::StoreDirectory>(
    path: &Path,
    factory: impl FnOnce() -> D + Send + 'static,
) -> (Progress<Engine>, Arc<Signal>) {
    let signal = Arc::new(Signal::default());
    (drive(begin(path, factory, &signal), &signal).0, signal)
}

fn account(partition: u128) -> impl FnOnce() -> NativeDirectory {
    move || NativeDirectory::new(partition, Default::default())
}

fn settle(started: &mut Started<Engine>, signal: &Signal) {
    let mut seen = 0;
    while started.outstanding != 0 {
        let next = signal.after(seen, Instant::now() + STALL);
        assert!(next > seen, "a posted unit must wake the host");
        seen = next;
        started.pump();
    }
}

fn screen(mut started: Started<Engine>, signal: &Signal) -> Started<Engine> {
    started.engine.0.open("/").unwrap();
    started.post_released();
    settle(&mut started, signal);
    started
}

fn rows(started: &Started<Engine>) -> Vec<(String, String)> {
    let Some(Value::List(rows)) = started.engine.0.runner().unwrap().slot("notes") else {
        panic!("the opened window is a list");
    };
    rows.iter()
        .map(|row| {
            let Value::Record(fields) = row else {
                panic!("a note is a record")
            };
            (
                fields[0].as_str().unwrap().into(),
                fields[1].as_str().unwrap().into(),
            )
        })
        .collect()
}

fn add(started: &mut Started<Engine>, title: &str) {
    let engine = &mut started.engine.0;
    let present = |engine: &mut exact_engine_origin::Collecting| {
        while let Some(revision) = engine.take_revision().unwrap() {
            let h = revision.header;
            assert_eq!(
                engine.acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)),
                Verdict::Accepted
            );
        }
    };
    present(engine);
    for id in ["draft", "add"] {
        let Ok(Answered::Node(Some(node))) = engine.sync(Question::Find { test_id: id.into() })
        else {
            panic!("the note control {id} is missing");
        };
        let event = if id == "draft" {
            Event::Text {
                node,
                text: title.into(),
            }
        } else {
            Event::Press { node }
        };
        assert_eq!(engine.post(event), Verdict::Queued);
        assert_eq!(engine.run(), Verdict::Accepted);
        present(engine);
    }
    started.post_released();
}

fn closed(started: Started<Engine>) -> Ended {
    let (wake, ready) = mpsc::channel();
    let closing = started.begin_close(move || {
        let _ = wake.send(());
    });
    ready.recv_timeout(STALL).unwrap();
    let CloseProgress::Closed(ended) = closing.pump() else {
        panic!("the close wake was early")
    };
    assert_eq!(
        ready.recv_timeout(STALL),
        Err(mpsc::RecvTimeoutError::Disconnected)
    );
    assert_eq!((ended.unsaved, &ended.store_close), (0, &None));
    ended
}

fn ready(progress: Progress<Engine>) -> Started<Engine> {
    match progress {
        Progress::Ready(started) => started,
        Progress::Refused(why) => panic!("first start refused: {why:?}"),
        Progress::Waiting(_) => panic!("the start must have answered"),
    }
}

fn mismatch(path: &Path, partition: u128) -> Result<(), StartRefused> {
    match launch(path, account(partition)).0 {
        Progress::Refused(why) => Err(why),
        progress => {
            closed(ready(progress));
            Ok(())
        }
    }
}

#[test]
fn account_partitions_are_isolated_and_persist_offline() {
    let (root, _) = directory();
    let path_a = account_directory(root.path(), FIRST_KEY).unwrap();
    let path_b = account_directory(root.path(), SECOND_KEY).unwrap();
    assert!(
        !root.path().join("Accounts").exists(),
        "derivation creates no files"
    );
    let first_partition = number("issuer", "first");
    let second_partition = number("issuer", "second");
    let expected = |path, partition, title| {
        let (progress, signal) = launch(path, account(partition));
        let mut started = screen(ready(progress), &signal);
        assert!(rows(&started).is_empty());
        add(&mut started, title);
        settle(&mut started, &signal);
        let saved = rows(&started);
        assert_eq!(
            saved
                .iter()
                .map(|(_, title)| title.as_str())
                .collect::<Vec<_>>(),
            [title]
        );
        closed(started);
        saved
    };
    let read = |path, partition, expected| {
        let (progress, signal) = launch(path, account(partition));
        let started = screen(ready(progress), &signal);
        assert_eq!(rows(&started), expected);
        closed(started);
    };
    let first = expected(&path_a, first_partition, "first account note");
    read(&path_a, first_partition, first.clone());
    let second = expected(&path_b, second_partition, "second account note");
    for wrong in [second_partition, number("another issuer", "first")] {
        let why = mismatch(&path_a, wrong).expect_err("the wrong account must be refused");
        assert_eq!(
            why.why,
            Why::Store(Refused::Store(Refusal::DifferentPartition))
        );
        assert_eq!(why.retry(), Retry::Never);
    }
    read(&path_a, first_partition, first);
    read(&path_b, second_partition, second);
}

#[test]
fn an_account_directory_refuses_an_installation_origin_before_any_file() {
    let (temp, _) = directory();
    let plan = CollectionPlan::decode(envelope(), Admission::Open).unwrap();
    let links = exact_origin_start::ProductLinks {
        collection: exact_engine_origin::CollectionLinks::for_admitted_plan(&plan),
        writer: None,
    };
    let base = temp.path().canonicalize().unwrap();
    let place = AccountDirectory::new(&base, FIRST_KEY).unwrap();
    assert_eq!(place.path(), account_directory(&base, FIRST_KEY).unwrap());
    let refused = exact_origin_start::start_account(
        plan,
        links,
        place,
        account(number("https://issuer.test", "alice")),
        exact_engine_origin::descriptor,
        BOUND,
        || {},
        open,
    )
    .err()
    .expect("an installation origin is refused synchronously");
    assert!(
        matches!(&refused.why, Why::Envelope(why) if why.contains("an account's directory holds only")),
        "{refused:?}"
    );
    assert_eq!(refused.retry(), Retry::Never);
    assert_eq!(base.read_dir().unwrap().count(), 0);
}

#[test]
fn account_directory_refuses_invalid_inputs() {
    let (root, _) = directory();
    assert_eq!(
        account_directory(root.path(), FIRST_KEY).unwrap(),
        root.path().join("Accounts").join(FIRST_KEY).join("Origin")
    );
    assert_eq!(
        account_directory(Path::new("relative"), FIRST_KEY)
            .unwrap_err()
            .why,
        Why::Relative
    );
    reject_traversal(root.path(), account_directory).unwrap();
    for key in [
        "",
        &FIRST_KEY[..63],
        &FIRST_KEY.to_uppercase(),
        &format!("{}../", &FIRST_KEY[..61]),
    ] {
        let why = account_directory(root.path(), key).expect_err("a malformed key must be refused");
        assert_eq!(why.retry(), Retry::Never);
        assert_eq!(why.why, Why::AccountKey);
        assert!(why.message().contains("the collection `origin`"));
    }
    assert!(!root.path().join("Accounts").exists());
}

fn reject_traversal(
    base: &Path,
    derive: impl Fn(&Path, &str) -> Result<std::path::PathBuf, StartRefused>,
) -> Result<(), std::path::PathBuf> {
    match derive(base, "../escape") {
        Err(why) => {
            assert_eq!(why.retry(), Retry::Never);
            assert_eq!(why.why, Why::AccountKey);
            Ok(())
        }
        Ok(path) => Err(path),
    }
}

#[test]
fn seeded_account_directory_accepts_traversal() {
    let base = Path::new("/data");
    let seed = |base: &Path, key: &str| Ok(base.join("Accounts").join(key).join("Origin"));
    assert_eq!(
        reject_traversal(base, seed),
        Err(base.join("Accounts/../escape/Origin"))
    );
}

fn held(
    joining: bool,
    unwind_after_held_commit: bool,
) -> (
    tempfile::TempDir,
    Started<Engine>,
    Arc<Signal>,
    Log,
    Arc<Gate>,
) {
    let (root, path) = directory();
    let (inside, entered) = mpsc::channel();
    let plan = Plan {
        committing: Some(inside),
        unwind_after_held_commit,
        ..Plan::default()
    };
    let hold = plan.hold_commit.clone();
    let log = Log::default();
    let signal = Arc::new(Signal::default());
    let start = begin(&path, factory(&log, plan), &signal);
    let start = if joining { start.joining() } else { start };
    let mut started = screen(ready(drive(start, &signal).0), &signal);
    let gate = Arc::new(Gate::default());
    *hold.lock().unwrap() = Some(gate.clone());
    add(&mut started, "held note");
    entered.recv_timeout(STALL).unwrap();
    hold.lock().unwrap().take();
    (root, started, signal, log, gate)
}

fn probe(path: &Path) -> Result<(), Refusal> {
    use exact_store_api::StoreDirectory;
    let store = native();
    let (handle, _) = store.open_next(path)?;
    store.close(handle)
}

struct CloseDoor<D>(D, bool);

impl<C, D: Door<C>> Door<C> for CloseDoor<D> {
    fn post(&self, work: Posted<C>) -> Result<(), Box<NotPosted<C>>> {
        self.0.post(work)
    }
    fn pumped(&self) {
        self.0.pumped();
    }
    fn close(&self) -> Result<usize, Refused> {
        self.0.close()
    }
}

impl<D: AsyncClose> AsyncClose for CloseDoor<D> {
    fn detach_on_drop(&mut self) {
        self.0.detach_on_drop();
    }
    fn worker_ended(&self) -> bool {
        self.0.worker_ended()
    }
    fn begin_close(&mut self, closed: impl FnOnce(Result<usize, Refused>) + Send + 'static) {
        if self.1 {
            closed(Ok(0));
            self.0.begin_close(|_| {});
        } else {
            self.0.begin_close(closed);
        }
    }
}

fn close_with_probe(early: bool) -> Result<(), Refusal> {
    let (root, mut started, signal, log, gate) = held(false, false);
    let path = root.path().join("data");
    let reopen = path.clone();
    add(&mut started, "waiting note");
    assert_eq!(started.outstanding, 1, "only the held edit was posted");
    assert_eq!(started.engine.0.unsaved(), 2, "both edits were admitted");

    let (wake, notified) = mpsc::channel();
    let signal_close = signal.clone();
    let closing = started
        .with_door(|door| CloseDoor(door, early))
        .begin_close(move || {
            wake.send(probe(&reopen)).unwrap();
            signal_close.wake();
        });
    let CloseProgress::Closing(mut closing) = closing.pump() else {
        panic!("a held unit prevents completion")
    };
    assert_eq!(notified.try_recv(), Err(mpsc::TryRecvError::Empty));
    let mut seen = signal.wakes();
    gate.release();
    let ended = loop {
        let next = signal.after(seen, Instant::now() + STALL);
        assert!(next > seen, "the close stalled");
        seen = next;
        match closing.pump() {
            CloseProgress::Closing(next) => closing = next,
            CloseProgress::Closed(ended) => break ended,
        }
    };
    let probed = notified.recv_timeout(STALL).unwrap();
    assert_eq!(
        notified.recv_timeout(STALL),
        Err(mpsc::RecvTimeoutError::Disconnected)
    );
    assert_eq!(ended, Ended::default());
    log.until_released();
    assert_eq!(
        log.whats().iter().filter(|&&call| call == "close").count(),
        1
    );
    let (progress, signal) = launch(&path, native);
    let reopened = screen(ready(progress), &signal);
    assert_eq!(
        rows(&reopened)
            .into_iter()
            .map(|(_, title)| title)
            .collect::<Vec<_>>(),
        ["held note", "waiting note"]
    );
    closed(reopened);
    probed
}

#[test]
fn begin_close_drains_both_edits_and_releases_the_lease_before_notifying() {
    close_with_probe(false).unwrap();
}

#[test]
fn seeded_begin_close_notifies_before_handle_drop() {
    assert_eq!(close_with_probe(true), Err(Refusal::Busy));
}

#[test]
fn dropping_a_joining_close_does_not_wait_for_the_held_unit() {
    let (root, started, _, log, gate) = held(true, false);
    let closing = started.begin_close(|| {});
    drop(closing);
    assert_eq!(probe(&root.path().join("data")), Err(Refusal::Busy));
    gate.release();
    log.until("close");
}

#[test]
fn dropped_close_receivers_allow_the_worker_to_release_its_lease() {
    let strategy = if cfg!(panic = "abort") {
        "abort"
    } else {
        "unwind"
    };
    println!("close receiver regression with panic = {strategy}");
    for abandon in [false, true] {
        let (_root, path) = directory();
        let log = Log::default();
        let hold = Arc::new(Gate::default());
        let plan = Plan {
            hold_drop: Some(hold.clone()),
            ..Plan::default()
        };
        let (progress, signal) = launch(&path, factory(&log, plan));
        let started = screen(ready(progress), &signal);
        assert_eq!(started.outstanding, 0, "the close registers immediately");
        let (send, received) = mpsc::channel();
        let (finished, observed) = mpsc::channel();
        let closing = started.begin_close(move || {
            let _ = send.send(());
            let _ = finished.send(());
        });
        if abandon {
            drop(closing);
            hold.release();
            assert_eq!(
                received.recv_timeout(STALL),
                Err(mpsc::RecvTimeoutError::Disconnected)
            );
            assert_eq!(
                observed.recv_timeout(STALL),
                Err(mpsc::RecvTimeoutError::Disconnected)
            );
        } else {
            drop(received);
            hold.release();
            observed.recv_timeout(STALL).unwrap();
            let CloseProgress::Closed(ended) = closing.pump() else {
                panic!("the close answered");
            };
            assert_eq!(ended, Ended::default());
        }
        log.until("close");
        probe(&path).unwrap();
    }
}

struct UnwindDoor<C: Send + 'static> {
    writer: Writer<C>,
    release: Cell<Option<Arc<Gate>>>,
    marked: Cell<bool>,
}

impl<C: Send + 'static> Door<C> for UnwindDoor<C> {
    fn post(&self, work: Posted<C>) -> Result<(), Box<NotPosted<C>>> {
        self.writer.post(work)
    }

    fn pumped(&self) {
        self.writer.pumped();
        self.marked.set(true);
    }

    fn close(&self) -> Result<usize, Refused> {
        self.writer.close()
    }
}

impl<C: Send + 'static> AsyncClose for UnwindDoor<C> {
    fn detach_on_drop(&mut self) {
        self.writer.detach_on_drop();
    }

    fn worker_ended(&self) -> bool {
        let ended = self.writer.worker_ended();
        if let Some(gate) = self.release.take() {
            let marked = self.marked.get();
            gate.release();
            assert!(
                marked,
                "the close sampled end before clearing the wake mark"
            );
            assert!(!ended, "the held commit still owns the lease");
            let deadline = Instant::now() + STALL;
            while !self.writer.worker_ended() {
                assert!(Instant::now() < deadline, "the worker did not unwind");
                std::thread::yield_now();
            }
        }
        ended
    }

    fn begin_close(&mut self, closed: impl FnOnce(Result<usize, Refused>) + Send + 'static) {
        self.writer.begin_close(closed);
    }
}

#[test]
fn async_close_wakes_when_the_worker_unwinds_after_the_end_sample() {
    let (root, started, signal, _, gate) = held(false, true);
    let seen = signal.wakes();
    let (send, received) = mpsc::channel();
    let closing = started
        .with_door(|writer| UnwindDoor {
            writer,
            release: Cell::new(Some(gate)),
            marked: Cell::new(false),
        })
        .begin_close(move || send.send(()).unwrap());
    assert!(
        signal.after(seen, Instant::now() + STALL) > seen,
        "no terminal wake"
    );
    let CloseProgress::Closed(ended) = closing.pump() else {
        panic!("the worker ended and released its lease");
    };
    received.recv_timeout(STALL).unwrap();
    assert_eq!(ended.store_close, Some(Refused::Ended));
    assert_eq!(ended.unsaved, 1, "the owner received no commit reply");
    let (progress, signal) = launch(&root.path().join("data"), native);
    let reopened = screen(ready(progress), &signal);
    let rows = rows(&reopened);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].1, "held note");
    closed(reopened);
}

#[cfg(target_os = "linux")]
mod work {
    use super::*;
    use std::{fs, path::Component, process::Command};

    #[derive(Debug, Default, PartialEq, Eq)]
    struct Work {
        opens: usize,
        metadata: usize,
        partition_listings: usize,
        outside_listings: usize,
    }

    impl Work {
        fn within_bound(&self) -> bool {
            (1..=64).contains(&self.opens)
                && (1..=64).contains(&self.metadata)
                && self.partition_listings <= 8
                && self.outside_listings == 0
        }

        fn record(&mut self, line: &str, root: &Path, partition: &Path) {
            let Some((call, args)) = line.split_once('(') else {
                return;
            };
            if matches!(call, "getdents" | "getdents64") {
                if let Some(dir) = descriptor_path(args.split(',').next().unwrap()) {
                    if dir.starts_with(partition) {
                        self.partition_listings += 1;
                    } else if dir.starts_with(root) {
                        self.outside_listings += 1;
                    }
                }
            } else if attempted_path(call, args, root).is_some_and(|path| path.starts_with(root)) {
                match call {
                    "open" | "openat" | "openat2" => self.opens += 1,
                    "stat" | "lstat" | "fstat" | "newfstatat" | "statx" => self.metadata += 1,
                    _ => {}
                }
            }
        }
    }

    fn attempted_path(call: &str, args: &str, root: &Path) -> Option<std::path::PathBuf> {
        if call == "fstat" {
            return descriptor_path(args.split(',').next()?).map(Path::to_owned);
        }
        let mut fields = args.split('"');
        let descriptor = fields.next()?;
        let name = Path::new(fields.next()?);
        let dir = match descriptor_path(descriptor) {
            Some(dir) => dir,
            None if name.is_absolute()
                || matches!(call, "open" | "stat" | "lstat")
                || descriptor.starts_with("AT_FDCWD") =>
            {
                root
            }
            None => return None,
        };
        // A failed lookup has no returned fd. AT_EMPTY_PATH describes the input fd.
        let mut path = std::path::PathBuf::new();
        for component in dir.join(name).components() {
            match component {
                Component::ParentDir => {
                    path.pop();
                }
                _ => path.push(component),
            }
        }
        Some(path)
    }

    fn descriptor_path(argument: &str) -> Option<&Path> {
        let (_, path) = argument.split_once('<')?;
        Some(Path::new(path.split_once('>')?.0))
    }

    #[test]
    fn trace_resolves_failed_and_directory_opens_separately_from_listings() {
        let root = Path::new("/data");
        let partition = root.join("Accounts/key/Origin");
        for (line, expected) in [
            (
            "openat(3</data/Accounts/key>, \"../key/Origin/missing\", O_RDONLY) = -1 ENOENT",
            Work { opens: 1, ..Work::default() },
            ), (
            "openat(3</data/Accounts/key>, \"../../../elsewhere\", O_DIRECTORY) = 4</elsewhere>",
            Work::default(),
            ), (
            "openat2(AT_FDCWD</data>, \"Accounts\", {flags=O_DIRECTORY}, 24) = 5</data/Accounts>",
            Work { opens: 1, ..Work::default() },
            ), (
            "newfstatat(3</data/Accounts>, \"absent\", {}, AT_SYMLINK_NOFOLLOW) = -1 ENOENT",
            Work { metadata: 1, ..Work::default() },
            ), (
            "newfstatat(3</data/Accounts>, \"\", {}, AT_EMPTY_PATH) = 0",
            Work { metadata: 1, ..Work::default() },
            ), (
            "stat(\"/data/Accounts\", {}) = 0",
            Work { metadata: 1, ..Work::default() },
            ), (
            "lstat(\"/data/Accounts/missing\", {}) = -1 ENOENT",
            Work { metadata: 1, ..Work::default() },
            ), (
            "getdents(5</data/Accounts>, [], 32768) = 0",
            Work { outside_listings: 1, ..Work::default() },
            ), (
            "getdents64(6</data/Accounts/key/Origin>, [], 32768) = 0",
            Work { partition_listings: 1, ..Work::default() },
            ),
        ] {
            let mut work = Work::default();
            work.record(line, root, &partition);
            assert_eq!(work, expected, "{line}");
        }
    }

    fn trace_open(siblings: usize, seed: Option<&str>) -> Work {
        let (_root, path) = directory();
        let root = path.parent().unwrap();
        for i in 0..siblings {
            let accounts = root.join("Accounts");
            fs::create_dir_all(accounts.join(format!("{i:064x}"))).unwrap();
            fs::write(
                accounts.join(format!(".exact-ancestor-marker-{i}.stage")),
                b"draft",
            )
            .unwrap();
        }
        let traces = tempfile::tempdir().unwrap();
        let mut trace = Command::new("strace");
        trace
            .current_dir(root)
            .args([
                "-ff",
                "-y",
                "-s",
                "4096",
                "-e",
                "trace=open,openat,openat2,stat,lstat,fstat,newfstatat,statx,getdents,getdents64",
                "-o",
            ])
            .arg(traces.path().join("open"))
            .arg(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "accounts::work::opening_an_account_does_constant_name_work",
                "--ignored",
                "--nocapture",
            ])
            .env("EXACT_ACCOUNT_COST_ROOT", root)
            .env_remove("EXACT_ACCOUNT_COST_SCAN");
        if let Some(seed) = seed {
            trace.env("EXACT_ACCOUNT_COST_SCAN", seed);
        }
        let run = trace
            .output()
            .expect("strace is required to count Linux account opens");
        let stdout = String::from_utf8_lossy(&run.stdout);
        assert!(
            run.status.success() && stdout.contains("1 passed"),
            "{stdout}\n{}",
            String::from_utf8_lossy(&run.stderr)
        );

        let partition = root.join("Accounts").join(FIRST_KEY).join("Origin");
        let mut work = Work::default();
        for file in fs::read_dir(traces.path()).unwrap() {
            let calls = fs::read_to_string(file.unwrap().path()).unwrap();
            for line in calls.lines() {
                work.record(line, root, &partition);
            }
        }
        println!("{siblings} siblings, {work:?}\n{stdout}");
        work
    }

    #[test]
    #[ignore = "hourly: counts ancestor and partition syscalls with strace"]
    fn opening_an_account_does_constant_name_work() {
        if let Some(root) = std::env::var_os("EXACT_ACCOUNT_COST_ROOT") {
            let since = Instant::now();
            let path = account_directory(Path::new(&root), FIRST_KEY).unwrap();
            let (progress, _) = launch(&path, move || {
                let accounts = Path::new(&root).join("Accounts");
                match std::env::var("EXACT_ACCOUNT_COST_SCAN").as_deref() {
                    Ok("list") => assert!(fs::read_dir(&accounts).unwrap().count() > 0),
                    Ok("drafts") => {
                        let found = (0..)
                            .take_while(|i| {
                                accounts
                                    .join(format!(".exact-ancestor-marker-{i}.stage"))
                                    .symlink_metadata()
                                    .is_ok()
                            })
                            .count();
                        assert_eq!(found, 64);
                    }
                    _ => {}
                }
                account(number("issuer", "first"))()
            });
            let opened = since.elapsed();
            closed(ready(progress));
            println!("first open {opened:?}, through close {:?}", since.elapsed());
            return;
        }
        // The bound covers first open, worker slices before close, and close itself.
        let small = trace_open(8, None);
        let large = trace_open(64, None);
        assert!(
            small.within_bound() && large.within_bound(),
            "{small:?}, {large:?}"
        );
    }

    #[test]
    #[ignore = "hourly: counts the seeded ancestor listing with strace"]
    fn seeded_scanning_sibling_accounts_exceeds_the_cost_law() {
        let work = trace_open(8, Some("list"));
        assert!(work.outside_listings > 0);
        assert!(!work.within_bound());
    }

    #[test]
    #[ignore = "hourly: counts seeded draft prefix probes with strace"]
    fn seeded_probing_occupied_drafts_exceeds_the_cost_law() {
        let work = trace_open(64, Some("drafts"));
        assert!((1..=64).contains(&work.opens));
        assert!(work.partition_listings <= 8);
        assert_eq!(work.outside_listings, 0);
        assert!(work.metadata > 64);
        assert!(!work.within_bound());
    }
}
