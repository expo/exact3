//! The worker's rules, each a check that returns why it failed and the seed it refuses
//! (W1), over the counted directory.

use crate::session_tests::{start, Signal, BOUND};
use crate::tests::*;
use crate::worker::{Report, Start, Worker};
use crate::*;
use exact_collection_api::{Cut, Row, Value as Field};
use exact_collection_door::{
    collection_id, CollectionOp, CollectionReply, CollectionWork, Edit, EditDelivery, EditReply,
    OperationId, OriginHead, OriginRefusal, Write,
};
use exact_core_origin::{field_number, port_write};
use exact_engine_api::door::{CapturedField::Text, CapturedPoint as Point};
use exact_store_api::Refusal;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;

pub type Check = Result<(), String>;

pub fn ensure(holds: bool, why: &str) -> Check {
    holds.then_some(()).ok_or_else(|| why.to_owned())
}

pub fn open() -> CollectionOp {
    CollectionOp::Open {
        app_id: APP.into(),
        name: NAME.into(),
    }
}

pub fn read(limit: usize) -> CollectionOp {
    CollectionOp::Read {
        from: Cut::Low,
        limit,
    }
}

/// An edit of `writes` at `head`, as operation `counter` of `epoch`.
pub fn edit(head: OriginHead, epoch: u64, counter: u64, writes: Vec<Write>) -> CollectionOp {
    CollectionOp::Edit(Edit {
        collection: collection_id(APP, NAME).unwrap(),
        op: OperationId { epoch, counter },
        expected_head: head,
        writes,
    })
}

/// A put of the row `key` titled `title`.
pub fn put(shape: u32, key: &str, title: &str) -> Write {
    let text = |s: &str| Field::Text(s.into());
    Write::Put(Row {
        shape,
        version: 1,
        fields: vec![text(key), text(title)],
    })
}

pub fn shape() -> u32 {
    partition(&envelope(NOTES)).schema.collections[0].shape
}

/// The reply closure a test owner gives: it counts and sends each report. Its seeds:
/// while `twice` is set it sends each a second time, a report delivered twice; while
/// `each` holds a signal it wakes that signal for every report, a wake per answer.
pub fn reply(
    send: Sender<Report<u32>>,
    sent: Arc<AtomicU64>,
    twice: Arc<AtomicBool>,
    each: Option<Arc<Signal>>,
) -> impl Fn(Report<u32>) + Send + Sync + 'static {
    let send = std::sync::Mutex::new(send);
    move |report| {
        let again = twice.load(Ordering::Acquire).then(|| match &report {
            Report::Launched(launched) => Report::Launched(launched.clone()),
            Report::Answered(answer) => Report::Answered(answer.clone()),
        });
        for report in std::iter::once(report).chain(again) {
            sent.fetch_add(1, Ordering::Relaxed);
            let _ = send.lock().unwrap().send(report);
            if let Some(each) = &each {
                each.wake();
            }
        }
    }
}

/// An owner of a worker over the counted directory: it counts wakes, the items it posted
/// and the reports the reply closure sent, and it can wait for the thread to block.
pub struct Owner {
    pub worker: Worker<u32>,
    pub reports: Receiver<Report<u32>>,
    pub signal: Arc<Signal>,
    /// Reports the reply closure sent.
    pub sent: Arc<AtomicU64>,
    /// Arms the reply closure's seed: each report is then sent twice.
    pub twice: Arc<AtomicBool>,
    pub posts: u64,
    pub epoch: u64,
    /// Wakes seen by the last pump.
    seen: u64,
}

impl Owner {
    /// Start a worker, take its launch report and wait until its thread first blocks.
    /// `seed` is armed on the worker after its launch; [`Seed::None`] arms none.
    pub fn new<B: Backing>(dir: &Dir<B>, path: &Path, seed: Seed) -> Result<Self, Refused> {
        Self::with(dir, path, seed, false)
    }

    /// As [`Owner::new`]; `each` arms the reply closure's wake per answer.
    pub fn with<B: Backing>(
        dir: &Dir<B>,
        path: &Path,
        seed: Seed,
        each: bool,
    ) -> Result<Self, Refused> {
        Self::over(dir, path, seed, each, &envelope(NOTES))
    }

    /// As [`Owner::with`], over the lowered plan `bytes`.
    pub fn over<B: Backing>(
        dir: &Dir<B>,
        path: &Path,
        seed: Seed,
        each: bool,
        bytes: &[u8],
    ) -> Result<Self, Refused> {
        let (send, reports) = mpsc::channel();
        let (sent, twice) = (Arc::new(AtomicU64::new(0)), Arc::default());
        let signal = Arc::new(Signal::default());
        let every = each.then(|| signal.clone());
        let reply = reply(send, sent.clone(), Arc::clone(&twice), every);
        let waker = signal.clone();
        let wake = move || waker.wake();
        let launch = start(dir, path, bytes);
        let worker = Worker::start(launch, reply, wake)?;
        worker.seed(seed);
        assert!(signal.after(0, BOUND) >= 1, "the launch wakes the owner");
        worker.pumped();
        let epoch = match reports.try_recv() {
            Ok(Report::Launched(launched)) => launched?,
            other => panic!("the first report is the launch: {other:?}"),
        };
        let owner = Self {
            worker,
            reports,
            signal,
            sent,
            twice,
            posts: 0,
            epoch,
            seen: 0,
        };
        let mut owner = owner;
        owner.seen = owner.signal.wakes();
        owner.parked();
        Ok(owner)
    }

    pub fn post(&mut self, capability: u32, op: CollectionOp) -> Result<(), NotPosted<u32>> {
        let work = Posted::Origin(CollectionWork { capability, op });
        self.worker.post(work)?;
        self.posts += 1;
        Ok(())
    }

    /// Wait until the thread blocks for the next post after answering every item posted.
    pub fn parked(&self) {
        let parked = self.worker.parked_after(self.posts as usize);
        assert!(
            parked,
            "the worker did not block after {} answers",
            self.posts
        );
    }

    /// Wakes since the last pump.
    pub fn wakes(&self) -> u64 {
        self.signal.wakes() - self.seen
    }

    /// The one pump: every queued answer, with its capability.
    pub fn pump(&mut self) -> Vec<(u32, CollectionReply)> {
        self.seen = self.signal.wakes();
        self.worker.pumped();
        let mut answers = Vec::new();
        while let Ok(report) = self.reports.try_recv() {
            let Report::Answered(Answer::Origin { capability, reply }) = report else {
                panic!("a second launch report: {report:?}");
            };
            answers.push((capability, reply));
        }
        answers
    }

    /// Post `op`, wait until the thread blocks again, and pump its one answer.
    pub fn run(&mut self, capability: u32, op: CollectionOp) -> Result<CollectionReply, String> {
        self.post(capability, op).unwrap();
        self.parked();
        once(self.pump(), capability)
    }

    pub fn opened(&mut self) -> Result<OriginHead, String> {
        match self.run(0, open())? {
            CollectionReply::Opened(Ok(head)) => Ok(head),
            other => Err(format!("the origin did not open: {other:?}")),
        }
    }
}

/// The one answer to `capability` in `answers`, or which capability was answered more
/// than once.
pub fn once(
    answers: Vec<(u32, CollectionReply)>,
    capability: u32,
) -> Result<CollectionReply, String> {
    let again = |at: &usize| answers[..*at].iter().any(|a| a.0 == answers[*at].0);
    if let Some(at) = (1..answers.len()).find(again) {
        return Err(format!("capability {} was answered twice", answers[at].0));
    }
    match <[_; 1]>::try_from(answers) {
        Ok([(answered, reply)]) if answered == capability => Ok(reply),
        _ => Err("an item was not answered exactly once".into()),
    }
}

pub fn committed(reply: &CollectionReply) -> Option<OriginHead> {
    match reply {
        CollectionReply::Edited(EditDelivery::Answer(EditReply::Committed { head, .. })) => {
            Some(*head)
        }
        _ => None,
    }
}

/// Rule 1. The directory is built and the writer launched on the worker's thread, named
/// `exact.partition`, which is neither the owner's nor any other; a launch the store
/// refuses is the one report, and every post after it is given back as ended. `elsewhere`
/// is the factory double's seed: it builds the directory on a thread of its own.
fn launches_on_its_thread(elsewhere: bool, twice: bool) -> Check {
    let (_root, path) = directory();
    let dir = <Dir>::default();
    let built = Arc::new(std::sync::Mutex::new(None));
    let (fresh, on) = (dir.fresh(), built.clone());
    let directory = move || {
        let record = move || *on.lock().unwrap() = Some(std::thread::current().id());
        match elsewhere {
            true => std::thread::spawn(record).join().unwrap(),
            false => record(),
        }
        fresh()
    };
    let launch = Start {
        origin_links: None,
        directory,
        path: path.clone(),
        schema: descriptor(&envelope(NOTES)),
        app_id: APP.into(),
        name: NAME.into(),
    };
    let (send, reports) = mpsc::channel();
    let replies = reply(send, Arc::default(), Arc::default(), None);
    let owner = Worker::<u32>::start(launch, replies, || {}).map_err(|e| e.to_string())?;
    match reports.recv_timeout(BOUND) {
        Ok(Report::Launched(Ok(_))) => {}
        other => return Err(format!("the first report: {other:?}")),
    }
    let threads = dir.meter.lock().unwrap().threads.clone();
    ensure(
        threads == ["exact.partition"],
        "the launch did not run on the worker's thread",
    )?;
    let built = *built.lock().unwrap();
    let here = std::thread::current().id();
    ensure(
        built == Some(owner.thread_id()) && built != Some(here),
        "the directory was not built on the worker's thread",
    )?;
    // The first worker holds the lease: a second's launch is refused, once.
    let (send, reports) = mpsc::channel();
    let signal = Arc::new(Signal::default());
    let waker = signal.clone();
    let reply = reply(send, Arc::default(), Arc::new(AtomicBool::new(twice)), None);
    let launch = start(&dir, &path, &envelope(NOTES));
    let second = Worker::<u32>::start(launch, reply, move || waker.wake()).unwrap();
    ensure(signal.after(0, BOUND) == 1, "the refusal did not wake")?;
    let busy = Refused::Store(Refusal::Busy);
    let first = reports.recv_timeout(BOUND).map_err(|e| e.to_string())?;
    ensure(
        matches!(first, Report::Launched(Err(ref why)) if *why == busy),
        "the refused launch is not the first report",
    )?;
    let work = Posted::Origin(CollectionWork {
        capability: 1,
        op: open(),
    });
    let back = second.post(work.clone());
    let why = Refused::Ended;
    ensure(
        back == Err(NotPosted { why, work }),
        "a post to a refused worker was not given back as ended",
    )?;
    drop(second);
    ensure(
        reports.try_recv().is_err(),
        "the refusal was reported twice",
    )?;
    drop(owner);
    Ok(())
}

#[test]
fn a_worker_launches_on_its_own_thread() {
    launches_on_its_thread(false, false).unwrap();
}

#[test]
fn seeded_a_refused_launch_reported_twice() {
    assert_eq!(
        launches_on_its_thread(false, true),
        Err("the refusal was reported twice".into())
    );
}

#[test]
fn seeded_a_directory_built_on_another_thread() {
    assert_eq!(
        launches_on_its_thread(true, false),
        Err("the directory was not built on the worker's thread".into())
    );
}

/// What a post made while the launch was held at the take of the next epoch came to.
struct HeldLaunch {
    worker: Worker<u32>,
    reports: Receiver<Report<u32>>,
    posted: Result<(), NotPosted<u32>>,
    launched: Result<(), Refused>,
}

fn held_work() -> Posted<u32> {
    Posted::Origin(CollectionWork {
        capability: 1,
        op: open(),
    })
}

/// `early` is the seed: admission is opened while the launch is held.
fn post_while_held(dir: &Dir, path: &Path, early: bool) -> Result<HeldLaunch, String> {
    let (send, reports) = mpsc::channel();
    let reply = reply(send, Arc::default(), Arc::default(), None);
    let gate = dir.hold('n');
    let launch = start(dir, path, &envelope(NOTES));
    let worker = Worker::<u32>::start(launch, reply, || {}).unwrap();
    if !gate.entered() {
        drop(gate);
        return Err("the launch did not start".into());
    }
    if early {
        worker.admit();
    }
    let posted = worker.post(held_work());
    drop(gate);
    let launched = match reports.recv_timeout(BOUND) {
        Ok(Report::Launched(launched)) => launched.map(|_| ()),
        other => return Err(format!("the first report: {other:?}")),
    };
    Ok(HeldLaunch {
        worker,
        reports,
        posted,
        launched,
    })
}

/// Rule 4. Admission opens when the launch has succeeded: a post while the launch is held
/// is given back ended, capability and all, on a launch that then succeeds and on one the
/// store refuses, so a refused launch drops nothing it accepted. After the launch report,
/// a post is taken.
fn admission(early: bool) -> Check {
    let (_root, path) = directory();
    let dir = <Dir>::default();
    let first = post_while_held(&dir, &path, early)?;
    ensure(first.launched.is_ok(), "the first launch was refused")?;
    // The first worker holds the lease, so the second's launch is refused.
    let second = post_while_held(&dir, &path, early)?;
    ensure(
        second.launched.is_err(),
        "the second launch was not refused",
    )?;
    drop(second.worker);
    let answered = second.reports.try_iter().count();
    let ended = Err(NotPosted {
        why: Refused::Ended,
        work: held_work(),
    });
    ensure(
        first.posted == ended,
        "a post before the launch report was taken",
    )?;
    ensure(
        second.posted == ended || answered == 1,
        "a refused launch dropped a post it took",
    )?;
    let taken = first.worker.post(held_work());
    ensure(taken.is_ok(), "a post after the launch report was refused")?;
    match first.reports.recv_timeout(BOUND) {
        Ok(Report::Answered(Answer::Origin { capability: 1, .. })) => Ok(()),
        other => Err(format!("the post after the launch: {other:?}")),
    }
}

#[test]
fn a_post_before_the_launch_is_given_back() {
    admission(false).unwrap();
}

#[test]
fn seeded_a_worker_that_takes_posts_before_its_launch() {
    assert_eq!(
        admission(true),
        Err("a post before the launch report was taken".into())
    );
}

/// A failed launch with a post taken early drops it: the same check names that.
#[test]
fn seeded_a_failed_launch_that_drops_what_it_took() {
    let (_root, path) = directory();
    let dir = <Dir>::default();
    let first = post_while_held(&dir, &path, false).unwrap();
    let second = post_while_held(&dir, &path, true).unwrap();
    assert!(second.launched.is_err() && second.posted.is_ok());
    drop(second.worker);
    assert_eq!(second.reports.try_iter().count(), 0, "the dropped post");
    drop(first.worker);
}

/// Rule 8. A thread that ends by unwinding closes admission: a post after it is given
/// back ended. The reply closure panics at the open's answer.
fn unwound(seed: Seed) -> Check {
    let (_root, path) = directory();
    let dir = <Dir>::default();
    let (send, reports) = mpsc::channel();
    let send = std::sync::Mutex::new(send);
    let reply = move |report: Report<u32>| {
        if let Report::Answered(_) = report {
            panic!("a reply closure that fails");
        }
        let _ = send.lock().unwrap().send(report);
    };
    let worker = Worker::<u32>::start(start(&dir, &path, &envelope(NOTES)), reply, || {});
    let worker = worker.unwrap();
    worker.seed(seed);
    assert!(matches!(
        reports.recv_timeout(BOUND),
        Ok(Report::Launched(Ok(_)))
    ));
    worker.post(held_work()).unwrap();
    ensure(worker.ended_within(BOUND), "the thread did not end")?;
    let back = worker.post(held_work());
    let why = Refused::Ended;
    let ended = Err(NotPosted {
        why,
        work: held_work(),
    });
    ensure(back == ended, "a post after the thread ended was taken")
}

#[test]
fn a_post_after_the_thread_unwound_is_given_back() {
    unwound(Seed::None).unwrap();
}

#[test]
fn seeded_a_thread_that_unwinds_without_closing() {
    assert_eq!(
        unwound(Seed::Unguarded),
        Err("a post after the thread ended was taken".into())
    );
}

/// Rule 5. Dropping the worker while it runs an edit waits for the edit and the thread:
/// the store's handle is released (`x`) before `drop` returns (`D`). The edit is held at
/// a gate that opens once the drop has begun; a drop that does not join returns while
/// the edit still waits for its commit.
fn drop_joins<B: Backing>(seed: Seed) -> Check {
    let (_root, path) = directory();
    let dir = Dir::<B>::default();
    let mut owner = Owner::new(&dir, &path, seed).map_err(|e| e.to_string())?;
    let head = owner.opened()?;
    let gate = dir.hold('c');
    let writes = vec![put(shape(), "a", "title")];
    owner.post(1, edit(head, owner.epoch, 1, writes)).unwrap();
    ensure(gate.entered(), "the edit did not start")?;
    let stopping = owner.worker.stopping();
    let from = dir.log().len();
    std::thread::scope(|scope| {
        scope.spawn(move || {
            stopping();
            drop(gate);
        });
        drop(owner);
        dir.mark('D');
    });
    let log = dir.log()[from..].to_owned();
    let (released, dropped) = (log.find('x'), log.find('D'));
    ensure(
        matches!((released, dropped), (Some(x), Some(d)) if x < d),
        "the dropped worker still held the lease",
    )?;
    let next = Writer::<_, ()>::launch(dir.clone(), &path, partition(&envelope(NOTES)));
    ensure(next.is_ok(), "a launch after the drop was refused")
}

#[test]
fn dropping_the_worker_releases_the_directory() {
    drop_joins::<Lite>(Seed::None).unwrap();
    drop_joins::<Native>(Seed::None).unwrap();
}

#[test]
fn seeded_a_drop_that_does_not_wait() {
    let held = Err("the dropped worker still held the lease".into());
    assert_eq!(drop_joins::<Lite>(Seed::Detach), held);
}

/// A capability whose drop records whether the worker's lock was held then.
struct Dropped {
    locked: Arc<dyn Fn() -> bool + Send + Sync>,
    seen: Arc<std::sync::Mutex<Vec<bool>>>,
}

impl std::fmt::Debug for Dropped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Dropped")
    }
}

impl Drop for Dropped {
    fn drop(&mut self) {
        self.seen.lock().unwrap().push((self.locked)());
    }
}

/// Rule 9. Dropping the worker discards a read still waiting in its slot outside the
/// worker's lock: the capability's own drop may take any lock, the worker's included.
#[test]
fn a_dropped_worker_releases_waiting_work_outside_its_lock() {
    let (_root, path) = directory();
    let dir = <Dir>::default();
    let (send, reports) = mpsc::channel();
    let send = std::sync::Mutex::new(send);
    // Each report leaves the lock in the channel, so a capability is dropped under the
    // worker's lock only by the worker itself.
    let reply = move |report: Report<Dropped>| {
        let _ = send.lock().unwrap().send(report);
    };
    let launch = start(&dir, &path, &envelope(NOTES));
    let worker = Worker::<Dropped>::start(launch, reply, || {}).unwrap();
    let launched = reports.recv_timeout(BOUND);
    assert!(
        matches!(launched, Ok(Report::Launched(Ok(_)))),
        "{launched:?}"
    );
    let locked: Arc<dyn Fn() -> bool + Send + Sync> = Arc::new(worker.locked());
    let seen = Arc::default();
    let capability = || Dropped {
        locked: locked.clone(),
        seen: Arc::clone(&seen),
    };
    let post = |op| {
        Posted::Origin(CollectionWork {
            capability: capability(),
            op,
        })
    };
    worker.post(post(open())).unwrap();
    let opened = reports.recv_timeout(BOUND);
    assert!(matches!(opened, Ok(Report::Answered(_))), "{opened:?}");
    let gate = dir.hold('g');
    worker.post(post(read(16))).unwrap();
    assert!(gate.entered(), "the read did not start");
    worker.post(post(read(16))).unwrap();
    let stopping = worker.stopping();
    std::thread::scope(|scope| {
        scope.spawn(move || {
            stopping();
            drop(gate);
        });
        drop(worker);
    });
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen, [false], "dropped under the lock: {seen:?}");
    drop((opened, reports));
}

#[test]
fn rejected_reports_release_capabilities_outside_the_inbox_lock() {
    let (_root, path) = directory();
    let dir = <Dir>::default();
    let (send, reports) = mpsc::channel();
    let launch = start(&dir, &path, &envelope(NOTES));
    let reply = move |report| send.send(report).map_err(|error| error.0);
    let worker = Worker::start_reporting(launch, reply, || {}).unwrap();
    assert!(matches!(
        reports.recv_timeout(BOUND),
        Ok(Report::Launched(Ok(_)))
    ));
    let seen = Arc::default();
    let locked: Arc<dyn Fn() -> bool + Send + Sync> = Arc::new(worker.locked());
    let capability = || Dropped {
        locked: locked.clone(),
        seen: Arc::clone(&seen),
    };
    let post = |capability, op| worker.post(Posted::Origin(CollectionWork { capability, op }));
    post(None, open()).unwrap();
    assert!(matches!(
        reports.recv_timeout(BOUND),
        Ok(Report::Answered(_))
    ));
    let gate = dir.hold('g');
    post(None, read(16)).unwrap();
    assert!(gate.entered(), "the read did not start");
    drop(reports);
    post(Some(capability()), read(16)).unwrap();
    post(Some(capability()), read(16)).unwrap();
    drop(gate);
    assert!(
        worker.parked_after(4),
        "the worker did not report all answers"
    );
    assert_eq!(*seen.lock().unwrap(), [false, false]);
}

/// Slots. While an edit is unanswered, a second edit and a second open are given back
/// full, capability and all, without waiting; every item taken is answered once.
#[test]
fn an_edit_posted_while_one_is_unanswered_is_given_back() {
    let (_root, path) = directory();
    let dir = <Dir>::default();
    let mut owner = Owner::new(&dir, &path, Seed::None).unwrap();
    let head = owner.opened().unwrap();
    let gate = dir.hold('g');
    let writes = || vec![put(shape(), "a", "title")];
    owner.post(1, edit(head, owner.epoch, 1, writes())).unwrap();
    assert!(gate.entered(), "the edit did not start");
    owner.post(2, open()).unwrap();
    let work = |capability, op| Posted::Origin(CollectionWork { capability, op });
    let second = work(3, edit(head, owner.epoch, 2, writes()));
    let full = |work| {
        Err(NotPosted {
            why: Refused::Full,
            work,
        })
    };
    assert_eq!(owner.worker.post(second.clone()), full(second));
    assert_eq!(owner.worker.post(work(4, open())), full(work(4, open())));
    drop(gate);
    owner.parked();
    let answered: Vec<_> = owner.pump().into_iter().map(|(c, _)| c).collect();
    assert_eq!(answered, [1, 2]);
}

#[test]
fn an_edit_and_a_replace_share_one_worker_slot() {
    let (_root, path) = directory();
    let dir = <Dir>::default();
    let mut owner = Owner::new(&dir, &path, Seed::None).unwrap();
    let head = owner.opened().unwrap();
    let gate = dir.hold('c');
    let edit = edit(head, owner.epoch, 1, vec![put(shape(), "a", "title")]);
    owner.post(1, edit).unwrap();
    assert!(gate.entered(), "the edit did not start");
    let replace = work(2, CollectionOp::Replace { rows: vec![] });
    assert_eq!(
        owner.worker.post(replace.clone()),
        Err(NotPosted {
            why: Refused::Full,
            work: replace,
        })
    );
    drop(gate);
    owner.parked();
    let reply = once(owner.pump(), 1).unwrap();
    assert!(committed(&reply).is_some());
}

/// The reply a replaced read is given.
fn retried(reply: &CollectionReply) -> bool {
    let busy = OriginRefusal::Store(exact_collection_api::origin::StoreWhy::RetryWhenAvailable);
    *reply == CollectionReply::Read(Err(busy))
}

/// Slots, rule 3. With an edit held inside its first store call, reads 11, 12 and 13 are
/// posted: 12 replaces 11 and 13 replaces 12, and each replaced read is answered at once,
/// asking again, before the edit; then the edit and read 13 are answered, under one wake,
/// each once. `twice` arms the reply closure's seed after the setup; `each` the wake per
/// answer.
fn burst(twice: bool, each: bool) -> Check {
    let (_root, path) = directory();
    let dir = <Dir>::default();
    let mut owner = Owner::with(&dir, &path, Seed::None, each).map_err(|e| e.to_string())?;
    let head = owner.opened()?;
    owner.twice.store(twice, Ordering::Release);
    let gate = dir.hold('g');
    let writes = vec![put(shape(), "a", "title")];
    owner.post(10, edit(head, owner.epoch, 1, writes)).unwrap();
    ensure(gate.entered(), "the edit did not start")?;
    for capability in 11..=13 {
        owner.post(capability, read(16)).unwrap();
    }
    let early: Vec<_> = owner.reports.try_iter().collect();
    ensure(early.len() >= 2, "a replaced read was not answered at once")?;
    drop(gate);
    owner.parked();
    let wakes = owner.wakes();
    let mut answered = owner.pump();
    let early = early.into_iter().map(|report| match report {
        Report::Answered(Answer::Origin { capability, reply }) => (capability, reply),
        other => panic!("a launch report: {other:?}"),
    });
    answered.splice(0..0, early);
    for capability in 10..=13 {
        let mine = answered.iter().filter(|a| a.0 == capability).cloned();
        once(mine.collect(), capability)?;
    }
    let order: Vec<_> = answered.iter().map(|a| a.0).collect();
    ensure(order == [11, 12, 10, 13], "the answers' order")?;
    ensure(
        retried(&answered[0].1) && retried(&answered[1].1),
        "a replaced read was not asked to ask again",
    )?;
    ensure(
        matches!(answered[3].1, CollectionReply::Read(Ok(_))),
        "the last read did not run",
    )?;
    ensure(wakes == 1, "the burst woke the owner more than once")
}

#[test]
fn one_wake_covers_a_burst_answered_once_each() {
    burst(false, false).unwrap();
}

#[test]
fn seeded_an_answer_delivered_twice() {
    assert_eq!(
        burst(true, false),
        Err("capability 10 was answered twice".into())
    );
}

#[test]
fn seeded_a_wake_per_answer() {
    assert_eq!(
        burst(false, true),
        Err("the burst woke the owner more than once".into())
    );
}

/// Slots. A read posted while one runs is not replaced: it waits, and both are answered,
/// in order, each with rows. Three reads in a burst behind a running one leave at most
/// two unanswered: the running one and the last.
#[test]
fn a_read_posted_while_one_runs_waits() {
    let (_root, path) = directory();
    let dir = <Dir>::default();
    let mut owner = Owner::new(&dir, &path, Seed::None).unwrap();
    owner.opened().unwrap();
    let gate = dir.hold('g');
    owner.post(1, read(16)).unwrap();
    assert!(gate.entered(), "the read did not start");
    owner.post(2, read(16)).unwrap();
    assert!(
        owner.reports.try_recv().is_err(),
        "a running read was replaced"
    );
    drop(gate);
    owner.parked();
    let answered = owner.pump();
    let order: Vec<_> = answered.iter().map(|a| a.0).collect();
    assert_eq!(order, [1, 2]);
    let rows = |reply: &CollectionReply| matches!(reply, CollectionReply::Read(Ok(_)));
    assert!(answered.iter().all(|a| rows(&a.1)), "{answered:?}");
    // Three more behind a running read: two are replaced and answered at once.
    let gate = dir.hold('g');
    owner.post(3, read(16)).unwrap();
    assert!(gate.entered(), "the read did not start");
    for capability in 4..=6 {
        owner.post(capability, read(16)).unwrap();
    }
    let replaced: Vec<_> = owner.reports.try_iter().collect();
    let unanswered = 4 - replaced.len();
    assert_eq!(unanswered, 2, "{replaced:?}");
    drop(gate);
    owner.parked();
    let order: Vec<_> = owner.pump().into_iter().map(|a| a.0).collect();
    assert_eq!(order, [3, 6]);
}

type Opened = (Writer<'static, Dir, u32>, OriginHead);

/// A writer over the counted directory, with the origin open; the head it opened at.
fn opened(dir: &Dir, path: &Path, seed: Seed) -> Result<Opened, String> {
    let notes = partition(&envelope(NOTES));
    let mut writer = seeded(dir.clone(), path, notes, seed).map_err(|e| e.to_string())?;
    writer.post(work(0, open())).unwrap();
    match answer(&mut writer) {
        Some(Answer::Origin {
            reply: CollectionReply::Opened(Ok(head)),
            ..
        }) => Ok((writer, head)),
        other => Err(format!("the origin did not open: {other:?}")),
    }
}

fn work(capability: u32, op: CollectionOp) -> Posted<u32> {
    Posted::Origin(CollectionWork { capability, op })
}

/// What one step answered: the capability and reply, or none for a unit that answered
/// nothing.
fn stepped(writer: &mut Writer<'_, Dir, u32>) -> Result<Option<(u32, CollectionReply)>, String> {
    match writer.step() {
        Step::Answered(Answer::Origin { capability, reply }) => Ok(Some((capability, reply))),
        Step::Ran => Ok(None),
        Step::Owed | Step::Idle => Err("the writer tended its store with work posted".into()),
        Step::Waiting => Err("an origin's work waited for its store".into()),
    }
}

/// Rule 2. An edit and then a read posted before any step: the read is answered first, at
/// the head before the edit, and the edit commits after it.
fn read_first(seed: Seed) -> Check {
    let (_root, path) = directory();
    let (mut writer, head) = opened(&<Dir>::default(), &path, seed)?;
    let writes = vec![put(shape(), "a", "title")];
    writer.post(work(1, edit(head, 1, 1, writes))).unwrap();
    writer.post(work(2, read(16))).unwrap();
    let first = answer(&mut writer).map(|Answer::Origin { capability, reply }| (capability, reply));
    let at_head = matches!(&first, Some((2, CollectionReply::Read(Ok(w)))) if w.head == head);
    ensure(at_head, "the read waited behind the posted edit")?;
    let second = answer(&mut writer).map(|Answer::Origin { reply, .. }| reply);
    ensure(
        second.as_ref().and_then(committed).map(|h| h.seq) == Some(head.seq + 1),
        "the edit did not commit after the read",
    )
}

#[test]
fn a_read_goes_before_a_posted_edit() {
    read_first(Seed::None).unwrap();
}

#[test]
fn seeded_a_read_run_behind_a_queued_edit() {
    assert_eq!(
        read_first(Seed::OldestFirst),
        Err("the read waited behind the posted edit".into())
    );
}

/// Rule 2. With an edit active between its slices, a read posted then is answered before
/// the edit's next unit, at the head before it; a second read posted after that waits
/// for the edit's next unit, and then passes it in turn.
fn read_passes_once(seed: Seed) -> Check {
    let (_root, path) = directory();
    let dir = <Dir>::default();
    let (mut writer, head) = opened(&dir, &path, seed)?;
    let mut meter = dir.meter.lock().unwrap();
    (meter.busy, meter.owe) = (1, 3);
    drop(meter);
    let from = dir.log().len();
    let writes = vec![put(shape(), "a", "title")];
    writer.post(work(1, edit(head, 1, 1, writes))).unwrap();
    ensure(
        stepped(&mut writer)?.is_none(),
        "the busy edit was answered",
    )?;
    writer.post(work(2, read(16))).unwrap();
    let mut order = vec![stepped(&mut writer)?];
    writer.post(work(3, read(16))).unwrap();
    while order.last().map(|a| a.as_ref().map(|a| a.0)) != Some(Some(1)) {
        order.push(stepped(&mut writer)?);
        ensure(order.len() < 32, "the edit was not answered")?;
    }
    let heads: Vec<_> = (order.iter().flatten())
        .filter_map(|(_, reply)| match reply {
            CollectionReply::Read(Ok(window)) => Some(window.head),
            _ => None,
        })
        .collect();
    let order: Vec<_> = order.into_iter().map(|a| a.map(|a| a.0)).collect();
    ensure(
        order[0] == Some(2),
        "the read waited behind the active edit",
    )?;
    ensure(order[1].is_none(), "a second read passed the same edit")?;
    ensure(
        order[2] == Some(3),
        &format!("the second read did not pass the next unit: {order:?}"),
    )?;
    ensure(
        heads == [head, head],
        "a read saw the edit before its answer",
    )?;
    let log = dir.log()[from..].to_owned();
    let expected = "gGcbgrrmgrrmmmgGc";
    ensure(log == expected, &format!("the calls ran as {log}"))
}

#[test]
fn a_read_passes_an_active_edit_once() {
    read_passes_once(Seed::None).unwrap();
}

#[test]
fn seeded_reads_that_pass_an_edit_without_limit() {
    assert_eq!(
        read_passes_once(Seed::ReadsPass),
        Err("a second read passed the same edit".into())
    );
}

#[test]
fn seeded_a_read_that_waits_for_the_active_edit() {
    assert_eq!(
        read_passes_once(Seed::OldestFirst),
        Err("the read waited behind the active edit".into())
    );
}

/// Each step's store calls until the writer answers, and the answer.
fn steps(dir: &Dir, writer: &mut Writer<'_, Dir, u32>) -> (Vec<String>, Option<CollectionReply>) {
    let mut calls = Vec::new();
    loop {
        let from = dir.log().len();
        let step = writer.step();
        calls.push(dir.log()[from..].to_owned());
        match step {
            Step::Answered(Answer::Origin { reply, .. }) => return (calls, Some(reply)),
            Step::Ran if calls.len() < 64 => {}
            _ => return (calls, None),
        }
    }
}

/// Rule 1. An edit its store refuses busy runs, one step each, the slices the engine owes,
/// at most 16, a refused one counted, then once more: each step makes store calls, and the
/// steps are commit, slices, commit. Refused busy twice, it is answered busy, run twice
/// and absent.
fn busy_edit(seed: Seed) -> Check {
    let (_root, path) = directory();
    let dir = <Dir>::default();
    let (mut writer, head) = opened(&dir, &path, seed)?;
    let mut run = |n: u64, head: OriginHead, busy: usize, owe: usize, refuse: bool| {
        let mut meter = dir.meter.lock().unwrap();
        (meter.busy, meter.owe) = (busy, owe);
        drop(meter);
        let writes = vec![put(shape(), &format!("k{n}"), "title")];
        writer
            .post(work(n as u32, edit(head, 1, n, writes)))
            .unwrap();
        let first = writer.step();
        if refuse {
            dir.arm(Fault::MaintainBusy);
        }
        if let Step::Answered(Answer::Origin { reply, .. }) = first {
            return (Some(reply), vec!["answered".into()]);
        }
        let (mut calls, reply) = steps(&dir, &mut writer);
        calls.insert(0, "busy".into());
        (reply, calls)
    };
    let joined = |calls: &[String]| calls[1..].join(" ");
    let (once, calls) = run(1, head, 1, 0, false);
    let once = once.ok_or("the first edit was not answered")?;
    ensure(
        committed(&once).map(|h| h.seq) == Some(1),
        "a busy edit was not retried",
    )?;
    ensure(
        joined(&calls) == "m gGc",
        &format!("one owed slice: the steps ran {calls:?}"),
    )?;
    let (more, calls) = run(2, committed(&once).unwrap(), 1, 20, false);
    let bounded = format!("{}gGc", "m ".repeat(16));
    ensure(
        joined(&calls) == bounded,
        &format!("more owed than allowed: the steps ran {calls:?}"),
    )?;
    let head = more.as_ref().and_then(committed);
    let head = head.ok_or("the bounded retry did not commit")?;
    dir.meter.lock().unwrap().owe = 0;
    let (refused, calls) = run(3, head, 1, 0, true);
    ensure(
        joined(&calls) == "m m gGc",
        &format!("a refused slice: the steps ran {calls:?}"),
    )?;
    let head = refused.as_ref().and_then(committed);
    let head = head.ok_or("the edit after a refused slice did not commit")?;
    let (twice, calls) = run(4, head, 2, 0, false);
    let busy = OriginRefusal::Store(exact_collection_api::origin::StoreWhy::RetryWhenAvailable);
    ensure(
        matches!(twice, Some(CollectionReply::Edited(EditDelivery::Answer(EditReply::Refused { why, .. }))) if why == busy),
        "a second busy refusal was not the answer",
    )?;
    ensure(
        joined(&calls) == "m gGcb",
        &format!("refused twice: the steps ran {calls:?}"),
    )?;
    writer.post(work(9, read(16))).unwrap();
    match answer(&mut writer).map(|Answer::Origin { reply, .. }| reply) {
        Some(CollectionReply::Read(Ok(window))) => ensure(
            window.rows.len() == 3 && window.head == head,
            "the refused retry left a row",
        ),
        other => Err(format!("the read: {other:?}")),
    }
}

#[test]
fn a_busy_edit_runs_the_owed_slices_and_once_more() {
    busy_edit(Seed::None).unwrap();
}

#[test]
fn seeded_a_busy_edit_answered_without_a_retry() {
    assert_eq!(
        busy_edit(Seed::NoRetry),
        Err("a busy edit was not retried".into())
    );
}

#[test]
fn seeded_a_refused_slice_that_spends_the_allowance() {
    let refused = busy_edit(Seed::SpendAll).unwrap_err();
    assert!(refused.starts_with("a refused slice: "), "{refused}");
}

/// Rule 1. A slice that loses the handle while an edit is active fences the writer, and
/// the edit is answered recovery required at once: the steps are the busy commit, the
/// one failing slice with that capability's answer. `fault` is the slice's fault; the
/// seed is one the writer does not fence on.
fn failing_slice(fault: Fault) -> Check {
    let (_root, path) = directory();
    let dir = <Dir>::default();
    let (mut writer, head) = opened(&dir, &path, Seed::None)?;
    dir.meter.lock().unwrap().busy = 1;
    let writes = vec![put(shape(), "a", "title")];
    writer.post(work(7, edit(head, 1, 1, writes))).unwrap();
    let from = dir.log().len();
    ensure(
        stepped(&mut writer)?.is_none(),
        "the busy edit was answered",
    )?;
    let busy = dir.log()[from..].to_owned();
    dir.arm(fault);
    let from = dir.log().len();
    let answered = stepped(&mut writer)?;
    let slice = dir.log()[from..].to_owned();
    let why = OriginRefusal::RecoveryRequired;
    let recovery = match &answered {
        Some((
            7,
            CollectionReply::Edited(EditDelivery::Answer(EditReply::Refused { why: w, .. })),
        )) => *w == why,
        _ => false,
    };
    ensure(
        busy == "gGcb" && slice == "mx" && recovery,
        &format!("the failing slice did not answer the edit: {busy} {slice} {answered:?}"),
    )?;
    ensure(writer.fenced(), "the failing slice kept the handle")
}

#[test]
fn a_slice_that_fails_answers_the_active_edit_recovery_required() {
    failing_slice(Fault::MaintainLost).unwrap();
}

#[test]
fn seeded_a_slice_failure_the_writer_tends_through() {
    let refused = failing_slice(Fault::MaintainBusy).unwrap_err();
    assert!(
        refused.starts_with("the failing slice did not answer the edit"),
        "{refused}"
    );
}

/// Rule 5 (b). With nothing posted the thread runs owed slices before it blocks, and an
/// item posted during a slice runs before the next slice.
fn slices_before_blocking(seed: Seed) -> Check {
    let (_root, path) = directory();
    let dir = <Dir>::default();
    let mut owner = Owner::new(&dir, &path, seed).map_err(|e| e.to_string())?;
    let head = owner.opened()?;
    dir.meter.lock().unwrap().owe = 3;
    let gate = dir.hold('m');
    let from = dir.log().len();
    let writes = vec![put(shape(), "a", "title")];
    owner.post(1, edit(head, owner.epoch, 1, writes)).unwrap();
    let entered = gate.entered();
    owner.post(2, read(16)).unwrap();
    drop(gate);
    owner.parked();
    // The edit's head get, gather and commit; one slice; the read's get and two ranges;
    // the three slices still owed, all before the thread blocks.
    let log = dir.log()[from..].to_owned();
    let owed = !entered || log.matches('m').count() < 4;
    ensure(!owed, "the thread blocked with maintenance owed")?;
    let answered: Vec<_> = owner.pump().into_iter().map(|(c, _)| c).collect();
    ensure(answered == [1, 2], "the items were not answered")?;
    ensure(
        log == "gGcmgrrmmm",
        &format!("the calls ran in another order: {log}"),
    )
}

#[test]
fn the_worker_tends_its_store_between_posts() {
    slices_before_blocking(Seed::None).unwrap();
}

#[test]
fn seeded_the_worker_blocking_with_maintenance_owed() {
    assert_eq!(
        slices_before_blocking(Seed::BlockOwed),
        Err("the thread blocked with maintenance owed".into())
    );
}

/// Rule 6. With nothing posted, sixteen consecutive idle slices that each report more
/// owed make the thread rest before the next: after an edit, forty owed make two rests
/// and forty-one slices, then the thread waits for a post.
fn rests(seed: Seed) -> Check {
    let (_root, path) = directory();
    let dir = <Dir>::default();
    let mut owner = Owner::new(&dir, &path, seed).map_err(|e| e.to_string())?;
    let head = owner.opened()?;
    dir.meter.lock().unwrap().owe = 40;
    let from = dir.log().len();
    let writes = vec![put(shape(), "a", "title")];
    let reply = owner.run(1, edit(head, owner.epoch, 1, writes))?;
    ensure(committed(&reply).is_some(), "the edit did not commit")?;
    let slices = dir.log()[from..].matches('m').count();
    ensure(slices == 41, &format!("{slices} idle slices ran"))?;
    let rested = owner.worker.rests();
    ensure(rested == 2, &format!("the thread rested {rested} times"))
}

#[test]
fn the_thread_rests_after_sixteen_owed_slices() {
    rests(Seed::None).unwrap();
}

#[test]
fn seeded_a_thread_that_never_rests() {
    assert_eq!(
        rests(Seed::Restless),
        Err("the thread rested 0 times".into())
    );
}

/// Rule 1, whose debt bit. A native store parked with a log below its freeze threshold
/// owes no slice, so an idle step calls no store method. A bulk edit that would fit an
/// empty log but not the replay room the log leaves is refused busy; the engine then owes
/// the slice that makes room, and the edit is tended and saved.
fn bulk_after_parked(seed: Seed) -> Check {
    let (_root, path) = directory();
    let dir = Dir::<Native>::default();
    let notes = partition(&envelope(NOTES));
    let mut writer = seeded(dir.clone(), &path, notes, seed).map_err(|e| e.to_string())?;
    writer.post(work(0, open())).unwrap();
    let Some(Answer::Origin {
        reply: CollectionReply::Opened(Ok(mut head)),
        ..
    }) = answer(&mut writer)
    else {
        return Err("the origin did not open".into());
    };
    let mut counter = 0;
    let mut edit_of = |head, keys: std::ops::Range<usize>, bytes: usize| {
        counter += 1;
        let title = "t".repeat(bytes);
        let writes = keys
            .map(|k| put(shape(), &format!("k{k:04}"), &title))
            .collect();
        work(counter as u32, edit(head, 1, counter, writes))
    };
    // About 1.5 MiB in the log, under the 2 MiB freeze threshold.
    for at in 0..25 {
        writer.post(edit_of(head, at..at + 1, 60 << 10)).unwrap();
        match answer(&mut writer).map(|Answer::Origin { reply, .. }| reply) {
            Some(reply) => head = committed(&reply).ok_or(format!("a fill edit: {reply:?}"))?,
            None => return Err("a fill edit was not answered".into()),
        }
    }
    ensure(answer(&mut writer).is_none(), "the parked writer answered")?;
    let from = dir.log().len();
    ensure(answer(&mut writer).is_none(), "the parked writer answered")?;
    ensure(dir.log().len() == from, "the parked store was tended")?;
    // About 2.6 MiB in one edit of eight rows: under the 4 MiB replay room of an empty log.
    writer.post(edit_of(head, 100..108, 330 << 10)).unwrap();
    let reply = answer(&mut writer).map(|Answer::Origin { reply, .. }| reply);
    let log = dir.log()[from..].to_owned();
    ensure(
        log.starts_with("gGcb"),
        &format!("the bulk edit was not refused busy: {log} {reply:?}"),
    )?;
    let saved = reply.as_ref().and_then(committed).is_some();
    ensure(
        saved,
        &format!("the bulk edit was not tended and saved: {log} {reply:?}"),
    )?;
    let tended = log.trim_end_matches("gGc").trim_start_matches("gGcb");
    ensure(
        !tended.is_empty() && tended.chars().all(|c| c == 'm'),
        &format!("the bulk edit was saved without slices between: {log}"),
    )
}

/// About 4 MB written to a real store: hourly (`partition-writer-hourly`). The rule's
/// default check is the busy edit's, over the counted double.
#[test]
#[ignore = "about 4 MB written to a real store: hourly"]
fn a_bulk_edit_refused_busy_on_a_parked_store_is_tended_and_saved() {
    bulk_after_parked(Seed::None).unwrap();
}

#[test]
#[ignore = "about 4 MB written to a real store: hourly"]
fn seeded_a_bulk_edit_answered_busy_without_tending() {
    let refused = bulk_after_parked(Seed::NoRetry).unwrap_err();
    assert!(
        refused.starts_with("the bulk edit was not tended and saved: gGcb"),
        "{refused}"
    );
}

/// The packages under these directories never depend on the writer: an app that selects
/// no collection engine links none of it.
const INDEPENDENT: [&str; 3] = ["store", "runner", "engine/interim"];

/// Each package under an independent directory from which the writer is reachable through
/// normal dependencies of the resolved graph.
fn dependents(metadata: &serde_json::Value) -> Vec<String> {
    use std::collections::{BTreeMap, BTreeSet};
    let root = Path::new(metadata["workspace_root"].as_str().unwrap());
    let packages = metadata["packages"].as_array().unwrap();
    let writer = packages
        .iter()
        .find(|p| p["name"] == env!("CARGO_PKG_NAME"))
        .and_then(|p| p["id"].as_str());
    let normal = |dep: &&serde_json::Value| {
        let kinds = dep["dep_kinds"].as_array().unwrap();
        kinds.iter().any(|k| k["kind"].is_null())
    };
    let mut edges = BTreeMap::new();
    for node in metadata["resolve"]["nodes"].as_array().unwrap() {
        let deps = node["deps"].as_array().unwrap().iter().filter(normal);
        let to: Vec<&str> = deps.map(|d| d["pkg"].as_str().unwrap()).collect();
        edges.insert(node["id"].as_str().unwrap(), to);
    }
    let mut found = Vec::new();
    for package in packages {
        let manifest = Path::new(package["manifest_path"].as_str().unwrap());
        let independent = INDEPENDENT
            .iter()
            .any(|d| manifest.starts_with(root.join(d)));
        let id = package["id"].as_str().unwrap();
        if !independent || Some(id) == writer {
            continue;
        }
        let (mut seen, mut next) = (BTreeSet::new(), vec![id]);
        while let Some(at) = next.pop() {
            for &to in edges.get(at).into_iter().flatten() {
                if seen.insert(to) {
                    next.push(to);
                }
            }
        }
        if writer.is_some_and(|w| seen.contains(w)) {
            found.push(package["name"].as_str().unwrap().to_owned());
        }
    }
    found
}

/// The running target's triple, as the pinned compiler names its host.
fn host() -> String {
    let output = std::process::Command::new("rustc")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .arg("-vV")
        .output()
        .expect("run rustc");
    let text = String::from_utf8_lossy(&output.stdout);
    let host = text.lines().find_map(|l| l.strip_prefix("host: "));
    host.expect("rustc names its host").to_owned()
}

/// A set through the worker after a relaunch reads the merged row (LLP 1203.001 §3).
fn set_after_relaunch<B: Backing>(dir: Dir<B>) -> Check {
    let (_root, path) = directory();
    let mut owner = Owner::new(&dir, &path, Seed::None).map_err(|e| e.to_string())?;
    let zero = owner.opened()?;
    let writes = vec![put(shape(), "a", "title")];
    let put = owner.run(1, edit(zero, owner.epoch, 1, writes))?;
    let one = committed(&put).ok_or("the put was refused")?;
    drop(owner);
    let mut owner = Owner::new(&dir, &path, Seed::None).map_err(|e| e.to_string())?;
    ensure(owner.opened()? == one, "relaunched at another head")?;
    let set = Write::Set {
        key: vec![Field::Text("a".into())],
        fields: vec![(field_number(1), Field::Text("set".into()))],
    };
    let reply = owner.run(2, edit(one, owner.epoch, 1, vec![set]))?;
    ensure(committed(&reply).is_some(), "the set was refused")?;
    let CollectionReply::Read(Ok(window)) = owner.run(3, read(8))? else {
        return Err("the read was refused".into());
    };
    let rows: Vec<_> = window.rows.into_iter().map(|p| p.row.fields).collect();
    let merged = [Field::Text("a".into()), Field::Text("set".into())];
    ensure(rows == [merged], "the read does not hold the merged row")
}

#[test]
fn a_set_after_a_relaunch_reads_the_merged_row() {
    set_after_relaunch(<Dir>::default()).unwrap();
    set_after_relaunch(Dir::<Native>::default()).unwrap();
}

/// Notes of three fields: the runner names a set's field by its place in the row, the
/// store by its number in the descriptor.
const BODIES: &str = r#"shape Note
  id: string
  title: string
  body: string
collection notes: Note key id origin
  order (id)
component Notes
  view
    list virtualized=true height=384 estimated-item-height=48
      for n in notes
        row height=48
          text n.title
"#;

/// Points posted as the origin engine posts them (`port`) to a worker over the descriptor
/// its plan builds: a put, a set of the title alone, then a set of the body alone. After
/// each the store holds the row the runner's fold shows (`fold_tests`,
/// `a_set_of_one_place_folds_as_the_store_holds_it`): a set changes the field at its
/// place and no other (LLP 1203.001 §3).
fn sets_change_the_field_at_their_place(port: fn(u32, &Point) -> Write) -> Check {
    let (_root, path) = directory();
    let bytes = envelope(BODIES);
    let shape = descriptor(&bytes).collections[0].shape;
    let dir = <Dir>::default();
    let mut owner =
        Owner::over(&dir, &path, Seed::None, false, &bytes).map_err(|e| e.to_string())?;
    let mut head = owner.opened()?;
    let text = |s: &str| Text(s.into());
    let points = [
        Point::Put(vec![text("a"), text("title"), text("body")]),
        Point::Set {
            key: "a".into(),
            fields: vec![(1, text("renamed"))],
        },
        Point::Set {
            key: "a".into(),
            fields: vec![(2, text("rewritten"))],
        },
    ];
    let held = [
        ["a", "title", "body"],
        ["a", "renamed", "body"],
        ["a", "renamed", "rewritten"],
    ];
    for (counter, (point, held)) in (1..).zip(points.iter().zip(held)) {
        let reply = owner.run(
            1,
            edit(head, owner.epoch, counter, vec![port(shape, point)]),
        )?;
        head = committed(&reply).ok_or_else(|| format!("point {counter} refused: {reply:?}"))?;
        let CollectionReply::Read(Ok(window)) = owner.run(2, read(8))? else {
            return Err("the read was refused".into());
        };
        let rows: Vec<_> = window.rows.into_iter().map(|p| p.row.fields).collect();
        let held = held.map(|s| Field::Text(s.into()));
        ensure(
            rows == [held],
            &format!("after point {counter} the store holds {rows:?}"),
        )?;
    }
    Ok(())
}

#[test]
fn a_set_changes_the_field_at_its_place_and_no_other() {
    sets_change_the_field_at_their_place(port_write).unwrap();
}

/// Seed: a port that numbers a field one past its number sets the body for the title.
#[test]
fn seeded_numbers_one_past_the_place_set_another_field() {
    let error = sets_change_the_field_at_their_place(|shape, point| {
        let mut write = port_write(shape, point);
        if let Write::Set { fields, .. } = &mut write {
            fields.iter_mut().for_each(|(number, _)| *number += 1);
        }
        write
    })
    .unwrap_err();
    assert!(error.contains("after point 2 the store holds"), "{error}");
    assert!(error.contains("\"title\""), "{error}");
    println!("{error}");
}

#[test]
fn the_descriptor_numbers_each_field_by_its_place() {
    let descriptor = descriptor(&envelope(BODIES));
    let collection = &descriptor.collections[0];
    for (place, field) in (0..).zip(collection.fields) {
        assert_eq!(
            field.number,
            field_number(place),
            "the field at place {place}"
        );
    }
    assert_eq!(collection.primary, [field_number(0)]);
}

#[test]
fn no_store_runner_or_interim_engine_depends_on_the_writer() {
    let output = std::process::Command::new(env!("CARGO"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["metadata", "--offline", "--locked", "--format-version", "1"])
        .args(["--filter-platform", &host()])
        .output()
        .expect("run Cargo metadata");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let metadata: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let found = dependents(&metadata);
    assert!(found.is_empty(), "these reach the writer: {found:?}");
    // The seed: a store package that reaches the writer through another package is named;
    // a host package that depends on it directly, and a development dependency, are not.
    let root = Path::new(metadata["workspace_root"].as_str().unwrap());
    let normal = serde_json::json!([{"kind": null}]);
    let dev = serde_json::json!([{"kind": "dev"}]);
    let package = |id: &str, name: &str, at: &str| {
        let manifest = root.join(at).join("Cargo.toml");
        serde_json::json!({"id": id, "name": name, "manifest_path": manifest})
    };
    let node = |id: &str, to: &str, kinds: &serde_json::Value| serde_json::json!({"id": id, "deps": [{"pkg": to, "dep_kinds": kinds}]});
    let seeded = serde_json::json!({
        "workspace_root": root,
        "packages": [
            package("w", env!("CARGO_PKG_NAME"), "engine/partition-writer"),
            package("s", "a-store", "store/a"),
            package("t", "a-tested-store", "store/t"),
            package("m", "a-middle", "engine/middle"),
            package("h", "a-host", "apple/a"),
        ],
        "resolve": {"nodes": [
            node("s", "m", &normal),
            node("m", "w", &normal),
            node("t", "w", &dev),
            node("h", "w", &normal),
            {"id": "w", "deps": []},
        ]}
    });
    assert_eq!(dependents(&seeded), ["a-store"]);
}
