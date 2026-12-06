#![cfg(unix)]

#[allow(dead_code)]
#[path = "support/store.rs"]
mod observed;
#[path = "support/served_catalog.rs"]
mod served_catalog;

use exact_collection_api::origin::StoreWhy;
use exact_collection_api::{Cut, Row, Value};
use exact_collection_door::{
    CollectionOp, CollectionReply, CollectionWork, Edit, EditDelivery, EditReply, OperationId,
    OriginHead, OriginRefusal, Write,
};
use exact_partition_writer::Refused;
use exact_store_api::{Batch, Durability, Epoch, Range, Refusal, Space, Store, StoreDirectory};
use exact_store_file_host::NativeDirectory;
use exact_sync_api::{Availability, Dismissed, Handle, Installed};
use exact_sync_device::Error;
use exact_sync_door::served::{self, Answer, DoorWorker, Report, Work};
use exact_sync_door::Stepped;
use exact_sync_reference::{Limits as ServerLimits, Server};
use observed::Observed;
use served_catalog::{APP, BINDING, CATALOG, ID, INCARNATION, LIMITS, NAME, SHAPE, VERSION};
use std::collections::VecDeque;
use std::num::NonZeroU32;
use std::path::Path;
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How long a test waits for a wake or a gate. Only a failing run waits this long.
const BOUND: Duration = Duration::from_secs(10);
const RETIRED: OriginRefusal = OriginRefusal::RecoveryRequired;
type Operation = Work<u32>;
type Reply = Answer<u32>;

fn timed(test: impl FnOnce()) {
    let start = Instant::now();
    test();
    println!("wall {:.3?}", start.elapsed());
}

fn root() -> tempfile::TempDir {
    tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap()
}

fn native() -> NativeDirectory {
    NativeDirectory::new(7, Default::default())
}

/// A store action tells the test when it starts and waits for permission to continue.
struct Gate {
    entered: Sender<()>,
    resume: Receiver<()>,
}

struct Pause {
    entered: Receiver<()>,
    resume: Sender<()>,
}

impl Gate {
    fn new() -> (Self, Pause) {
        let (entered, arrival) = mpsc::channel();
        let (release, resume) = mpsc::channel();
        (
            Self { entered, resume },
            Pause {
                entered: arrival,
                resume: release,
            },
        )
    }

    fn wait(self) {
        let _ = self.entered.send(());
        let _ = self.resume.recv();
    }
}

impl Pause {
    fn entered(&self, reason: &str) {
        self.entered.recv_timeout(BOUND).expect(reason);
    }

    fn release(self) {
        self.resume.send(()).unwrap();
    }
}

enum CommitOutcome {
    Pass,
    Busy,
    Lose,
}

#[derive(Default)]
struct Hooks {
    commit: Mutex<Option<(CommitOutcome, Option<Gate>)>>,
    reopen: Mutex<Reopens>,
}

#[derive(Default)]
struct Reopens {
    scripted: VecDeque<(bool, Option<Gate>)>,
    always_busy: bool,
    attempts: Vec<Instant>,
}

impl Hooks {
    fn pause_commit(&self) -> Pause {
        self.pause_commit_with(CommitOutcome::Pass)
    }

    fn pause_commit_with(&self, outcome: CommitOutcome) -> Pause {
        let (gate, pause) = Gate::new();
        assert!(self
            .commit
            .lock()
            .unwrap()
            .replace((outcome, Some(gate)))
            .is_none());
        pause
    }

    fn lose_commit(&self) {
        assert!(self
            .commit
            .lock()
            .unwrap()
            .replace((CommitOutcome::Lose, None))
            .is_none());
    }

    fn reopen(&self, busy: bool) -> Pause {
        let (gate, pause) = Gate::new();
        self.reopen
            .lock()
            .unwrap()
            .scripted
            .push_back((busy, Some(gate)));
        pause
    }
}

struct Directory {
    inner: observed::Directory<NativeDirectory>,
    observed: Rc<Observed>,
    hooks: Arc<Hooks>,
}

impl Directory {
    fn new(hooks: Arc<Hooks>) -> Self {
        let observed = Rc::new(Observed::default());
        Self {
            inner: observed.directory(native()),
            observed,
            hooks,
        }
    }

    fn wrap(
        &self,
        inner: <observed::Directory<NativeDirectory> as StoreDirectory>::Handle,
    ) -> File {
        File {
            inner,
            observed: self.observed.clone(),
            hooks: self.hooks.clone(),
        }
    }
}

impl StoreDirectory for Directory {
    type Handle = File;

    fn open(&self, path: &Path, epoch: Epoch) -> Result<File, Refusal> {
        let (busy, gate) = {
            let mut reopen = self.hooks.reopen.lock().unwrap();
            reopen.attempts.push(Instant::now());
            let always_busy = reopen.always_busy;
            reopen.scripted.pop_front().unwrap_or((always_busy, None))
        };
        if let Some(gate) = gate {
            gate.wait();
        }
        if busy {
            self.observed.refuse_open.set(Some(Refusal::Busy));
        }
        self.inner.open(path, epoch).map(|file| self.wrap(file))
    }

    fn open_next(&self, path: &Path) -> Result<(File, Epoch), Refusal> {
        self.inner
            .open_next(path)
            .map(|(file, epoch)| (self.wrap(file), epoch))
    }

    fn open_next_when(
        &self,
        dir: &Path,
        admit: &mut exact_store_api::Admission<'_>,
    ) -> Result<Option<(Self::Handle, Epoch)>, Refusal> {
        Ok(self
            .inner
            .open_next_when(dir, admit)?
            .map(|(file, epoch)| (self.wrap(file), epoch)))
    }

    fn close(&self, file: File) -> Result<(), Refusal> {
        self.inner.close(file.inner)
    }

    fn destroy(&self, path: &Path) -> Result<(), Refusal> {
        self.inner.destroy(path)
    }
}

struct File {
    inner: <observed::Directory<NativeDirectory> as StoreDirectory>::Handle,
    observed: Rc<Observed>,
    hooks: Arc<Hooks>,
}

impl Store for File {
    fn opened_durable(&self) -> bool {
        self.inner.opened_durable()
    }

    fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>, Refusal> {
        self.inner.get(key)
    }

    fn get_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<Vec<u8>>>, Refusal> {
        self.inner.get_many(keys)
    }

    fn range(
        &self,
        range: Range<'_>,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), Refusal> {
        self.inner.range(range, visit)
    }

    fn commit(&mut self, batch: &Batch, durability: Durability) -> Result<(), Refusal> {
        let action = self.hooks.commit.lock().unwrap().take();
        if let Some((outcome, gate)) = action {
            if let Some(gate) = gate {
                gate.wait();
            }
            match outcome {
                CommitOutcome::Pass => {}
                CommitOutcome::Busy => self.observed.refuse_commit.set(Some(Refusal::Busy)),
                CommitOutcome::Lose => self.observed.lose_commit.set(Some(true)),
            }
        }
        self.inner.commit(batch, durability)
    }

    fn maintain(&mut self) -> Result<bool, Refusal> {
        self.inner.maintain()
    }

    fn space(&self) -> Result<Space, Refusal> {
        self.inner.space()
    }
}

struct Owner {
    worker: DoorWorker<u32>,
    wake: Receiver<()>,
    reports: Receiver<Report<u32>>,
    pumped: VecDeque<Report<u32>>,
    epoch: Epoch,
    head: OriginHead,
    installation: [u8; 16],
}

impl Owner {
    fn launch(path: &Path, candidate: u8, budget: u32, directory: Arc<Hooks>) -> Self {
        let (reply, reports) = mpsc::channel();
        let (wake, wakes) = mpsc::channel();
        let installation = [candidate; 16];
        let worker = served::start(
            served::Start {
                directory: move || {
                    assert_eq!(std::thread::current().name(), Some("exact.partition"));
                    Directory::new(directory)
                },
                path: path.into(),
                catalog: CATALOG,
                binding: BINDING,
                incarnation: INCARNATION,
                installation,
                limits: LIMITS,
                app_id: APP.into(),
                name: NAME.into(),
                shape: SHAPE,
                version: VERSION,
                recovery_rounds: NonZeroU32::new(budget).unwrap(),
            },
            move |report| reply.send(report).map_err(|error| error.0),
            move || wake.send(()).unwrap(),
        )
        .unwrap();
        let mut owner = Self {
            worker,
            wake: wakes,
            reports,
            pumped: VecDeque::new(),
            epoch: 0,
            head: OriginHead::default(),
            installation,
        };
        let Report::Launched(Ok(epoch)) = owner.report() else {
            panic!("expected successful launch");
        };
        owner.epoch = epoch;
        owner
    }

    fn start(path: &Path, candidate: u8, budget: u32, directory: Arc<Hooks>) -> Self {
        let mut owner = Self::launch(path, candidate, budget, directory);
        owner.post(open(0));
        assert_eq!(owner.collection(0), CollectionReply::Opened(Ok(owner.head)));
        owner
    }

    fn report(&mut self) -> Report<u32> {
        while self.pumped.is_empty() {
            self.wake
                .recv_timeout(BOUND)
                .expect("a report should wake the owner");
            self.worker.pumped();
            self.pumped.extend(self.reports.try_iter());
        }
        self.pumped.pop_front().unwrap()
    }

    fn post(&self, command: Operation) {
        self.worker.post(command).unwrap();
    }

    fn answer(&mut self) -> Reply {
        let Report::Answered(answer) = self.report() else {
            panic!("expected an answer");
        };
        answer
    }

    fn collection(&mut self, capability: u32) -> CollectionReply {
        collection(self.answer(), capability)
    }

    fn add(&self, capability: u32, key: &str, title: &str) -> Operation {
        Work::Collection(CollectionWork {
            capability,
            op: CollectionOp::Edit(Edit {
                collection: ID,
                expected_head: self.head,
                op: OperationId {
                    epoch: self.epoch,
                    counter: u64::from(capability),
                },
                writes: vec![Write::Add(Row {
                    shape: SHAPE,
                    version: VERSION,
                    fields: vec![Value::Text(key.into()), Value::Text(title.into())],
                })],
            }),
        })
    }

    fn saved(&mut self, capability: u32) {
        let Some(head) = committed(self.collection(capability)) else {
            panic!("the edit should commit");
        };
        assert_eq!(head.seq, self.head.seq + 1);
        assert_eq!(head.last_op.unwrap().counter, u64::from(capability));
        self.head = head;
    }

    fn request(&mut self) -> Vec<u8> {
        self.post(Work::Request);
        let Answer::Request(Some(bytes)) = self.answer() else {
            panic!("expected request bytes");
        };
        bytes
    }

    fn install(&mut self, bytes: Vec<u8>) -> Installed<Error> {
        self.post(Work::Install(bytes));
        let Answer::Door(Stepped::Installed(answer)) = self.answer() else {
            panic!("expected install answer");
        };
        answer
    }

    fn exchange(&mut self, server: &mut Server) -> Installed<Error> {
        let bytes = self.request();
        self.install(server.request(&bytes))
    }

    fn rows(&mut self, cap: u32) -> Vec<Vec<Value>> {
        self.post(read(cap));
        rows(self.collection(cap))
    }
}

fn committed(reply: CollectionReply) -> Option<OriginHead> {
    let CollectionReply::Edited(EditDelivery::Answer(EditReply::Committed { head, .. })) = reply
    else {
        return None;
    };
    Some(head)
}

fn collection(answer: Reply, expected: u32) -> CollectionReply {
    let Answer::Door(Stepped::Collection { capability, reply }) = answer else {
        panic!("expected collection answer {expected}, got {answer:?}");
    };
    assert_eq!(capability, expected, "answer order");
    reply
}

fn rows(reply: CollectionReply) -> Vec<Vec<Value>> {
    let CollectionReply::Read(Ok(window)) = reply else {
        panic!("expected a window, got {reply:?}");
    };
    window.rows.into_iter().map(|row| row.row.fields).collect()
}

fn values(key: &str, title: &str) -> Vec<Value> {
    vec![Value::Text(key.into()), Value::Text(title.into())]
}

fn open(capability: u32) -> Operation {
    Work::Collection(CollectionWork {
        capability,
        op: CollectionOp::Open {
            app_id: APP.into(),
            name: NAME.into(),
        },
    })
}

fn read(capability: u32) -> Operation {
    Work::Collection(CollectionWork {
        capability,
        op: CollectionOp::Read {
            from: Cut::Low,
            limit: 10,
        },
    })
}

fn server() -> Server {
    let mut server = Server::start(INCARNATION, ServerLimits::V1, 0);
    for candidate in [1, 2] {
        server.register([candidate; 16]);
    }
    server
}

#[test]
fn two_workers_exchange_written_values() {
    timed(|| {
        let root = root();
        let mut a = Owner::start(&root.path().join("a"), 1, 4, Arc::default());
        let mut b = Owner::start(&root.path().join("b"), 2, 4, Arc::default());
        let mut server = server();
        let written = [values("alpha", "On first device")];
        a.post(a.add(1, "alpha", "On first device"));
        a.saved(1);
        assert_eq!(a.rows(2), written);
        assert!(b.rows(2).is_empty());
        assert_eq!(a.exchange(&mut server), Installed::Installed);
        assert_eq!(b.exchange(&mut server), Installed::Installed);
        assert_eq!(b.rows(3), written);
        assert_eq!(a.rows(3), b.rows(4));
    });
}

#[test]
fn a_kept_refusal_is_dismissed_and_both_workers_agree() {
    timed(|| {
        let root = root();
        let mut a = Owner::start(&root.path().join("a"), 1, 4, Arc::default());
        let mut b = Owner::start(&root.path().join("b"), 2, 4, Arc::default());
        let mut server = server();
        let good = [values("good", "Kept on both devices")];
        a.post(a.add(1, "good", "Kept on both devices"));
        a.saved(1);
        let long = "x".repeat(65);
        a.post(a.add(2, "long", &long));
        a.saved(2);
        assert_eq!(a.rows(3), good);
        assert_eq!(a.exchange(&mut server), Installed::Installed);
        assert_eq!(b.exchange(&mut server), Installed::Installed);
        assert_eq!(a.rows(4), good);
        drop(a);
        let mut a = Owner::start(&root.path().join("a"), 1, 4, Arc::default());
        let handle = Handle {
            installation: a.installation,
            number: 2,
        };
        for expected in [Dismissed::Dismissed, Dismissed::NotKept] {
            a.post(Work::Dismiss(handle));
            let Answer::Door(Stepped::Dismissed(answer)) = a.answer() else {
                panic!("expected dismissal");
            };
            assert_eq!(answer, expected);
        }
        assert_eq!(a.rows(5), good);
        assert_eq!(b.rows(5), good);
    });
}

#[test]
fn unanswered_install_dismissal_and_edit_give_the_second_work_back() {
    timed(|| {
        let root = root();
        let hooks = Arc::new(Hooks::default());
        let mut owner = Owner::start(&root.path().join("notes"), 1, 4, hooks.clone());
        let mut server = server();
        let outside =
            exact_sync_client::notes::operation(0, b"remote", Some(b"installed first")).unwrap();
        server.other(&outside);
        let bytes = server.request(&owner.request());
        let commit = hooks.pause_commit();
        owner.post(owner.add(1, "a", "first"));
        commit.entered("the first edit reached the store");
        owner.post(Work::Install(bytes));
        let handle = Handle {
            installation: owner.installation,
            number: 1,
        };
        owner.post(Work::Dismiss(handle));
        let back = owner
            .worker
            .post(Work::Install(vec![9]))
            .expect_err("second install must be full");
        assert_eq!(back.why, Refused::Full);
        assert!(matches!(back.work, Work::Install(bytes) if bytes == [9]));
        let later_handle = Handle {
            number: 2,
            ..handle
        };
        let back = owner
            .worker
            .post(Work::Dismiss(later_handle))
            .expect_err("second dismissal must be full");
        assert_eq!(back.why, Refused::Full);
        assert!(matches!(back.work, Work::Dismiss(handle) if handle == later_handle));
        let Work::Collection(later_edit) = owner.add(2, "b", "second") else {
            unreachable!();
        };
        let back = owner
            .worker
            .post(Work::Collection(later_edit.clone()))
            .expect_err("second edit must be full");
        assert_eq!(back.why, Refused::Full);
        assert!(matches!(back.work, Work::Collection(work) if work == later_edit));
        owner.post(read(3));
        commit.release();
        owner.saved(1);
        assert!(matches!(
            owner.answer(),
            Answer::Door(Stepped::Installed(_))
        ));
        assert!(matches!(
            owner.answer(),
            Answer::Door(Stepped::Dismissed(_))
        ));
        assert_eq!(
            rows(owner.collection(3)),
            [values("a", "first"), values("remote", "installed first")]
        );
    });
}

#[test]
fn newer_read_supersedes_a_waiting_read_before_the_next_thread_report() {
    timed(|| {
        let root = root();
        let hooks = Arc::new(Hooks::default());
        let mut owner = Owner::start(&root.path().join("notes"), 1, 4, hooks.clone());
        let commit = hooks.pause_commit();
        owner.post(owner.add(1, "a", "first"));
        commit.entered("the edit reached the store");
        owner.post(read(2));
        owner.post(read(3));
        assert_eq!(
            owner.wake.try_recv(),
            Ok(()),
            "the superseded read must wake the owner before the post returns"
        );
        owner.worker.pumped();
        let Report::Answered(replaced) = owner.reports.try_recv().unwrap() else {
            panic!("expected the superseded read");
        };
        assert_eq!(
            collection(replaced, 2),
            CollectionReply::Read(Err(OriginRefusal::Store(StoreWhy::RetryWhenAvailable)))
        );
        commit.release();
        owner.saved(1);
        assert_eq!(rows(owner.collection(3)), [values("a", "first")]);
    });
}

#[test]
fn a_request_due_coalesces_and_can_be_repeated_without_an_install() {
    timed(|| {
        let root = root();
        let hooks = Arc::new(Hooks::default());
        let mut owner = Owner::start(&root.path().join("notes"), 1, 4, hooks.clone());
        let commit = hooks.pause_commit();
        owner.post(owner.add(1, "a", "first"));
        commit.entered("the edit reached the store");
        owner.post(Work::Request);
        owner.post(Work::Request);
        commit.release();
        owner.saved(1);
        let Answer::Request(Some(first)) = owner.answer() else {
            panic!("the coalesced posts issue one request");
        };
        assert_eq!(owner.rows(2), [values("a", "first")]);
        owner.post(Work::Request);
        let next = owner.answer();
        assert!(
            matches!(&next, Answer::Request(Some(bytes)) if *bytes == first),
            "a due post without an install must report request bytes, got {next:?}"
        );
    });
}

#[test]
fn a_coalesced_request_keeps_its_place_before_a_read() {
    let root = root();
    let hooks = Arc::new(Hooks::default());
    let mut owner = Owner::start(&root.path().join("notes"), 1, 4, hooks.clone());
    let edit = hooks.pause_commit();
    owner.post(owner.add(1, "local", "first"));
    edit.entered("the edit reached the store");
    owner.post(Work::Request);
    owner.post(read(2));
    owner.post(Work::Request);
    edit.release();

    owner.saved(1);
    let request = owner.answer();
    assert!(
        matches!(request, Answer::Request(Some(_))),
        "the coalesced request must answer before the read, got {request:?}"
    );
    assert_eq!(rows(owner.collection(2)), [values("local", "first")]);
}

#[test]
fn a_missing_dismissal_frees_its_slot_and_leaves_the_request_waiting() {
    let root = root();
    let hooks = Arc::new(Hooks::default());
    let mut owner = Owner::start(&root.path().join("notes"), 1, 4, hooks.clone());
    let edit = hooks.pause_commit();
    owner.post(owner.add(1, "local", "first"));
    edit.entered("the edit reached the store");
    let missing = Handle {
        installation: owner.installation,
        number: 2,
    };
    owner.post(Work::Dismiss(missing));
    owner.post(Work::Request);
    edit.release();

    owner.saved(1);
    assert!(matches!(
        owner.answer(),
        Answer::Door(Stepped::Dismissed(Dismissed::NotKept))
    ));
    owner
        .worker
        .post(Work::Dismiss(missing))
        .expect("the dismissal answer frees its slot");
    assert!(matches!(owner.answer(), Answer::Request(Some(_))));
    assert!(matches!(
        owner.answer(),
        Answer::Door(Stepped::Dismissed(Dismissed::NotKept))
    ));
}

#[test]
fn a_busy_dismissal_answers_before_the_later_request() {
    let root = root();
    let hooks = Arc::new(Hooks::default());
    let mut owner = Owner::start(&root.path().join("notes"), 1, 4, hooks.clone());
    owner.post(owner.add(1, "refused", &"x".repeat(65)));
    owner.saved(1);
    assert_eq!(owner.exchange(&mut server()), Installed::Installed);
    let kept = Handle {
        installation: owner.installation,
        number: 1,
    };
    let first = hooks.pause_commit_with(CommitOutcome::Busy);
    owner.post(Work::Dismiss(kept));
    first.entered("the first dismissal attempt reached the store");
    owner.post(Work::Request);
    first.release();

    let dismissal = owner.answer();
    assert!(
        matches!(
            dismissal,
            Answer::Door(Stepped::Dismissed(Dismissed::Dismissed))
        ),
        "the busy dismissal must answer before the request, got {dismissal:?}"
    );
    assert!(matches!(owner.answer(), Answer::Request(Some(_))));
}

#[test]
fn a_busy_first_open_answers_without_another_post() {
    let root = root();
    let hooks = Arc::new(Hooks::default());
    let mut owner = Owner::launch(&root.path().join("notes"), 1, 4, hooks.clone());
    let first = hooks.pause_commit_with(CommitOutcome::Busy);
    owner.post(open(1));
    first.entered("the first certification reached the store");
    first.release();

    assert_eq!(owner.collection(1), CollectionReply::Opened(Ok(owner.head)));
}

#[test]
fn a_read_waiting_during_first_open_answers_before_a_later_request() {
    let root = root();
    let hooks = Arc::new(Hooks::default());
    let mut owner = Owner::launch(&root.path().join("notes"), 1, 4, hooks.clone());
    let first = hooks.pause_commit_with(CommitOutcome::Busy);
    owner.post(open(1));
    first.entered("the first certification reached the store");
    owner.post(read(2));
    let retry = hooks.pause_commit();
    first.release();
    retry.entered("certification retried with a read waiting");
    owner.post(Work::Request);
    retry.release();

    assert_eq!(owner.collection(1), CollectionReply::Opened(Ok(owner.head)));
    assert!(rows(owner.collection(2)).is_empty());
    assert!(matches!(owner.answer(), Answer::Request(Some(_))));
}

#[test]
fn a_stopped_exchange_answers_each_request_with_no_bytes() {
    let root = root();
    let mut owner = Owner::start(&root.path().join("notes"), 1, 4, Arc::default());
    let mut wrong_peer = Server::start(INCARNATION + 1, ServerLimits::V1, 0);
    wrong_peer.register(owner.installation);
    let wrong_reply = wrong_peer.request(&owner.request());
    assert_eq!(owner.install(wrong_reply), Installed::RefusedByServer(2));

    for _ in 0..2 {
        owner.post(Work::Request);
        assert!(matches!(owner.answer(), Answer::Request(None)));
    }
}

#[test]
fn replaying_an_older_reply_does_not_change_the_next_request() {
    timed(|| {
        let root = root();
        let mut owner = Owner::start(&root.path().join("notes"), 1, 4, Arc::default());
        owner.post(owner.add(1, "a", "first"));
        owner.saved(1);
        let older = server().request(&owner.request());
        assert_eq!(owner.install(older.clone()), Installed::Installed);
        owner.post(owner.add(2, "b", "second"));
        owner.saved(2);
        let newer = owner.request();
        owner.post(Work::Request);
        let before_replay = owner.answer();
        assert_eq!(owner.install(older), Installed::NothingNew);
        let after_replay = owner.request();
        assert!(
            matches!(&before_replay, Answer::Request(Some(bytes)) if *bytes == after_replay),
            "replay must leave request bytes unchanged, before replay: {before_replay:?}"
        );
        assert_eq!(newer, after_replay);
    });
}

#[test]
fn read_waiting_behind_busy_install_answers_before_a_later_request() {
    timed(|| {
        let root = root();
        let hooks = Arc::new(Hooks::default());
        let mut owner = Owner::start(&root.path().join("notes"), 1, 4, hooks.clone());
        owner.post(owner.add(1, "local", "first"));
        owner.saved(1);
        let mut server = server();
        let bytes = server.request(&owner.request());
        let first = hooks.pause_commit_with(CommitOutcome::Busy);
        owner.post(Work::Install(bytes));
        first.entered("the first install attempt reached the store");
        owner.post(read(2));
        let retry = hooks.pause_commit();
        first.release();
        retry.entered("the install retried with a read waiting");
        owner.post(Work::Request);
        retry.release();
        assert!(matches!(
            owner.answer(),
            Answer::Door(Stepped::Installed(Installed::Installed))
        ));
        assert_eq!(rows(owner.collection(2)), [values("local", "first")]);
        assert!(matches!(owner.answer(), Answer::Request(Some(_))));
    });
}

#[test]
fn replacement_read_runs_after_the_earlier_install() {
    timed(|| {
        let root = root();
        let hooks = Arc::new(Hooks::default());
        let mut owner = Owner::start(&root.path().join("notes"), 1, 4, hooks.clone());
        let mut server = server();
        let outside =
            exact_sync_client::notes::operation(0, b"remote", Some(b"installed")).unwrap();
        server.other(&outside);
        let bytes = server.request(&owner.request());
        let commit = hooks.pause_commit();
        owner.post(owner.add(1, "a", "first"));
        commit.entered("the edit reached the store");
        owner.post(read(2));
        owner.post(Work::Install(bytes));
        owner.post(read(3));
        assert_eq!(
            owner.collection(2),
            CollectionReply::Read(Err(OriginRefusal::Store(StoreWhy::RetryWhenAvailable)))
        );
        commit.release();
        owner.saved(1);
        let installed = owner.answer();
        assert!(
            matches!(
                installed,
                Answer::Door(Stepped::Installed(Installed::Installed))
            ),
            "the install must answer before the replacement read, got {installed:?}"
        );
        assert_eq!(
            rows(owner.collection(3)),
            [values("a", "first"), values("remote", "installed")]
        );
    });
}

#[test]
fn waiting_edit_runs_before_the_later_dismissal() {
    timed(|| {
        let root = root();
        let hooks = Arc::new(Hooks::default());
        let mut owner = Owner::start(&root.path().join("notes"), 1, 4, hooks.clone());
        let mut server = server();
        let outside =
            exact_sync_client::notes::operation(0, b"remote", Some(b"installed")).unwrap();
        server.other(&outside);
        let bytes = server.request(&owner.request());
        let commit = hooks.pause_commit();
        owner.post(Work::Install(bytes));
        commit.entered("the install reached the store");
        owner.post(owner.add(1, "a", "first"));
        owner.post(Work::Dismiss(Handle {
            installation: owner.installation,
            number: 1,
        }));
        commit.release();
        assert!(matches!(
            owner.answer(),
            Answer::Door(Stepped::Installed(_))
        ));
        owner.saved(1);
        assert!(matches!(
            owner.answer(),
            Answer::Door(Stepped::Dismissed(Dismissed::NotKept))
        ));
    });
}

/// The partition's own writer takes a waiting open ahead of work posted before it
/// (`Serve::OPEN_FIRST`); the door answers in posting order, an open among the rest.
#[test]
fn a_later_open_waits_behind_the_dismissal_posted_before_it() {
    timed(|| {
        let root = root();
        let hooks = Arc::new(Hooks::default());
        let mut owner = Owner::start(&root.path().join("notes"), 1, 4, hooks.clone());
        let mut server = server();
        let outside =
            exact_sync_client::notes::operation(0, b"remote", Some(b"installed")).unwrap();
        server.other(&outside);
        let bytes = server.request(&owner.request());
        let commit = hooks.pause_commit();
        owner.post(Work::Install(bytes));
        commit.entered("the install reached the store");
        owner.post(Work::Dismiss(Handle {
            installation: owner.installation,
            number: 1,
        }));
        owner.post(open(2));
        commit.release();
        assert!(matches!(
            owner.answer(),
            Answer::Door(Stepped::Installed(_))
        ));
        assert!(matches!(
            owner.answer(),
            Answer::Door(Stepped::Dismissed(Dismissed::NotKept))
        ));
        assert_eq!(owner.collection(2), CollectionReply::Opened(Ok(owner.head)));
    });
}

#[test]
fn wrong_collection_open_reports_its_refusal_and_frees_the_slot() {
    timed(|| {
        let root = root();
        let mut owner = Owner::start(&root.path().join("notes"), 1, 4, Arc::default());
        let Work::Collection(mut wrong) = open(1) else {
            unreachable!();
        };
        wrong.op = CollectionOp::Open {
            app_id: APP.into(),
            name: "other".into(),
        };
        owner.post(Work::Collection(wrong));
        assert_eq!(
            owner.collection(1),
            CollectionReply::Opened(Err(OriginRefusal::Descriptor))
        );
        owner.post(open(2));
        assert_eq!(owner.collection(2), CollectionReply::Opened(Ok(owner.head)));
    });
}

#[test]
fn recovered_install_reports_its_settlement_and_frees_the_slot() {
    timed(|| {
        let root = root();
        let hooks = Arc::new(Hooks::default());
        let mut owner = Owner::start(&root.path().join("notes"), 1, 4, hooks.clone());
        let mut server = server();
        let outside =
            exact_sync_client::notes::operation(0, b"remote", Some(b"installed")).unwrap();
        server.other(&outside);
        let bytes = server.request(&owner.request());
        hooks.lose_commit();
        let immediate = hooks.reopen(true);
        owner.post(Work::Install(bytes.clone()));
        immediate.entered("the install lost its outcome and tried to reopen");
        immediate.release();
        let settled = owner.answer();
        assert!(
            matches!(
                settled,
                Answer::Door(Stepped::Installed(Installed::Reopened))
            ),
            "recovery must report the held install, got {settled:?}"
        );
        assert_eq!(owner.install(bytes), Installed::NothingNew);
        assert_eq!(owner.rows(1), [values("remote", "installed")]);
    });
}

#[test]
fn a_lost_commit_recovers_and_drains_behind_it_without_another_post() {
    timed(|| {
        let root = root();
        let hooks = Arc::new(Hooks::default());
        let mut owner = Owner::start(&root.path().join("notes"), 1, 4, hooks.clone());
        hooks.lose_commit();
        hooks
            .reopen
            .lock()
            .unwrap()
            .scripted
            .push_back((true, None));
        let first = hooks.reopen(true);
        let second = hooks.reopen(false);
        owner.post(owner.add(1, "a", "committed before the reply was lost"));
        first.entered("the first recovery round ran");
        first.release();
        second.entered("recovery continued without another post");
        owner.post(read(2));
        owner.post(Work::Request);
        second.release();
        owner.saved(1);
        assert_eq!(
            rows(owner.collection(2)),
            [values("a", "committed before the reply was lost")]
        );
        assert!(matches!(owner.answer(), Answer::Request(Some(_))));
        assert_eq!(hooks.reopen.lock().unwrap().attempts.len(), 3);
    });
}

#[test]
fn busy_recovery_rests_then_retires_at_the_bound_and_drains_every_kind() {
    timed(|| {
        let root = root();
        let hooks = Arc::new(Hooks::default());
        let budget = 18;
        let attempts_at_retirement = 1 + budget as usize;
        let mut owner = Owner::start(&root.path().join("notes"), 1, budget, hooks.clone());
        hooks.lose_commit();
        hooks.reopen.lock().unwrap().always_busy = true;
        let immediate = hooks.reopen(true);
        owner.post(owner.add(1, "a", "outcome unknown"));
        immediate.entered("the immediate reopen ran");
        owner.post(read(2));
        immediate.release();
        assert_eq!(
            owner.collection(1),
            CollectionReply::Edited(EditDelivery::Reconcile {
                op: OperationId {
                    epoch: owner.epoch,
                    counter: 1
                },
            }),
            "the held call retires at the bound"
        );
        assert_eq!(owner.collection(2), CollectionReply::Read(Err(RETIRED)));
        {
            let reopen = hooks.reopen.lock().unwrap();
            assert_eq!(
                reopen.attempts.len(),
                attempts_at_retirement,
                "exact retirement bound"
            );
            assert!(
                reopen.attempts[17] - reopen.attempts[16] >= Duration::from_millis(45),
                "sixteen owed recovery rounds must rest even with a read waiting"
            );
        }
        owner.post(open(3));
        assert_eq!(owner.collection(3), CollectionReply::Opened(Err(RETIRED)));
        owner.post(owner.add(4, "b", "not applied"));
        assert!(matches!(
            owner.collection(4),
            CollectionReply::Edited(EditDelivery::Answer(EditReply::Refused {
                why: RETIRED,
                ..
            }))
        ));
        owner.post(read(5));
        assert_eq!(owner.collection(5), CollectionReply::Read(Err(RETIRED)));
        assert_eq!(
            owner.install(vec![]),
            Installed::Unavailable(Availability::Unsettled)
        );
        owner.post(Work::Dismiss(Handle {
            installation: owner.installation,
            number: 1,
        }));
        assert!(matches!(
            owner.answer(),
            Answer::Door(Stepped::Dismissed(Dismissed::Unavailable(
                Availability::Unsettled
            )))
        ));
        owner.post(Work::Request);
        assert!(matches!(owner.answer(), Answer::Request(None)));
        assert_eq!(
            hooks.reopen.lock().unwrap().attempts.len(),
            attempts_at_retirement
        );
    });
}

#[test]
fn reports_follow_the_store_and_one_wake_covers_each_unpumped_burst() {
    timed(|| {
        let root = root();
        let path = root.path().join("notes");
        let hooks = Arc::new(Hooks::default());
        let owner = Owner::start(&path, 1, 4, hooks.clone());
        let commit = hooks.pause_commit();
        owner.post(owner.add(1, "a", "first"));
        commit.entered("the edit reached the store");
        owner.post(read(2));
        owner.post(Work::Request);
        commit.release();
        owner.wake.recv_timeout(BOUND).expect("first wake");
        let answers: Vec<_> = (0..3)
            .map(|_| {
                let Report::Answered(answer) = owner
                    .reports
                    .recv_timeout(BOUND)
                    .expect("all three reports")
                else {
                    panic!("unexpected launch");
                };
                answer
            })
            .collect();

        // Wait for the reply closure and its wake to leave the worker's lock.
        let Work::Collection(mut too_long) = read(3) else {
            unreachable!()
        };
        too_long.op = CollectionOp::Read {
            from: Cut::Low,
            limit: 257,
        };
        assert_eq!(
            owner
                .worker
                .post(Work::Collection(too_long))
                .unwrap_err()
                .why,
            Refused::ReadLimit(257)
        );
        assert_eq!(owner.wake.try_recv(), Err(TryRecvError::Empty));
        let [edit, read_answer, request]: [Reply; 3] = answers.try_into().unwrap();
        assert!(committed(collection(edit, 1)).is_some());
        assert_eq!(rows(collection(read_answer, 2)), [values("a", "first")]);
        assert!(matches!(request, Answer::Request(Some(_))));

        owner.worker.pumped();
        owner.post(read(3));
        owner
            .wake
            .recv_timeout(BOUND)
            .expect("a report after pumped must wake again");
        let Report::Answered(answer) = owner.reports.recv_timeout(BOUND).unwrap() else {
            panic!("unexpected launch");
        };
        assert_eq!(rows(collection(answer, 3)), [values("a", "first")]);

        let epoch = owner.epoch;
        drop(owner);
        let relaunched = Owner::start(&path, 1, 4, Arc::default());
        assert_eq!(relaunched.epoch, epoch + 1, "drop releases the lease");
    });
}
