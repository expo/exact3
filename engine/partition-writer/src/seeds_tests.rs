//! Each property of the writer as a check, and the mutation that check refuses (W1). A
//! check returns why it failed; its seed asserts that reason, so a seed that fails for
//! another reason fails.

use crate::tests::*;
use crate::*;
use exact_collection_door::{
    collection_id, CollectionOp, Collections, Edit, EditDelivery, EditReply, OperationId,
    OriginHead, Write,
};
use exact_engine_api::Verdict::Accepted;
use exact_store_api::{Refusal, StoreDirectory};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Mutex;

type Check = Result<(), String>;

fn ensure(holds: bool, why: &str) -> Check {
    holds.then_some(()).ok_or_else(|| why.to_owned())
}

type Session<B> = (tempfile::TempDir, PathBuf, Vec<u8>, Rc<Cell<u8>>, Launch<B>);

/// A session over a fresh directory, opened and served.
fn session<B: Backing>(dir: &Dir<B>, seed: Seed) -> Session<B> {
    let (root, path) = directory();
    let bytes = envelope(NOTES);
    let next = Rc::new(Cell::new(1));
    let mut launch = Launch::seeded(dir, &path, &bytes, counting(next.clone()), seed);
    assert_eq!(launch.serve(), [Accepted, Accepted]);
    (root, path, bytes, next, launch)
}

fn relaunch<B: Backing>(
    dir: &Dir<B>,
    path: &Path,
    bytes: &[u8],
    next: &Rc<Cell<u8>>,
    seed: Seed,
) -> Launch<B> {
    let mut launch = Launch::seeded(dir, path, bytes, counting(next.clone()), seed);
    assert_eq!(launch.serve(), [Accepted, Accepted]);
    launch
}

/// Seed 1. A second writer on the directory while the first holds its lease is refused
/// busy and changes nothing, and the first writer's next edit commits.
fn competing_opener<B: Backing>(dir: Dir<B>) -> Check {
    let (_root, path, bytes, _, mut first) = session(&dir, Seed::None);
    let before = files(&path);
    let second = Writer::<_, ()>::launch(dir.clone(), &path, partition(&bytes));
    let refusal = second.as_ref().err().cloned();
    drop(second);
    ensure(
        refusal == Some(Refused::Store(Refusal::Busy)),
        "the second writer was not refused busy",
    )?;
    ensure(
        files(&path) == before,
        "the refused writer changed the directory",
    )?;
    ensure(
        edit(&mut first, Some("alpha"), "add") == [Accepted, Accepted],
        "the first writer's next edit was refused",
    )?;
    ensure(
        first.window() == [(drawn(1), "alpha".into())],
        "the row is not shown",
    )
}

#[test]
fn a_competing_opener_is_refused_busy() {
    competing_opener(<Dir>::default()).unwrap();
    competing_opener(Dir::<Native>::default()).unwrap();
}

/// Seed 2. An edit's reply is lost after the store committed it; at the relaunch the row
/// is there once, the head counts it, nothing is outstanding and the next edit commits.
fn lost_reply<B: Backing>(fault: Fault) -> Check {
    let dir = Dir::<B>::default();
    let (_root, path, bytes, next, mut launch) = session(&dir, Seed::None);
    launch.type_draft("alpha");
    assert_eq!(launch.press("add"), Accepted);
    let [work] = <[_; 1]>::try_from(launch.engine.take_collection_work()).unwrap();
    launch.writer.post(Posted::Origin(work)).unwrap();
    dir.arm(fault);
    let Some(Answer::Origin { reply, .. }) = answer(&mut launch.writer) else {
        panic!("the edit is answered");
    };
    assert!(matches!(
        reply,
        CollectionReply::Edited(EditDelivery::Answer(EditReply::Committed { .. }))
    ));
    drop(launch);
    let mut launch = relaunch(&dir, &path, &bytes, &next, Seed::None);
    let alpha = (drawn(1), "alpha".to_owned());
    ensure(
        launch.window() == [alpha.clone()],
        "the committed row is not there once",
    )?;
    ensure(launch.seq() == Some(1), "the head does not count the edit")?;
    ensure(answer(&mut launch.writer).is_none(), "work is outstanding")?;
    ensure(
        edit(&mut launch, Some("beta"), "add") == [Accepted, Accepted],
        "the next edit was refused",
    )?;
    ensure(launch.seq() == Some(2), "the next edit's head is wrong")?;
    let beta = (drawn(2), "beta".to_owned());
    ensure(launch.window() == [alpha, beta], "the rows differ")
}

#[test]
fn a_lost_reply_leaves_the_row_once() {
    lost_reply::<Lite>(Fault::None).unwrap();
    lost_reply::<Native>(Fault::None).unwrap();
}

/// The mutation: a strict commit that returns before its batch is written.
#[test]
fn seeded_a_commit_that_returns_before_it_is_written() {
    for lost in [
        lost_reply::<Lite>(Fault::Unwritten),
        lost_reply::<Native>(Fault::Unwritten),
    ] {
        assert_eq!(lost, Err("the committed row is not there once".into()));
    }
}

/// Seed 3. A posted edit is answered only from its own strict commit's result, whatever
/// the maintenance that follows reports.
fn refused_commit(seed: Seed) -> Check {
    let dir = <Dir>::default();
    let (_root, path, bytes, next, mut launch) = session(&dir, seed);
    dir.arm(Fault::Full);
    edit(&mut launch, Some("alpha"), "add");
    let refused = launch.replies.iter().any(|reply| {
        matches!(
            reply,
            CollectionReply::Edited(EditDelivery::Answer(EditReply::Refused { .. }))
        )
    });
    ensure(refused, "a refused commit was answered as committed")?;
    ensure(launch.seq() == Some(0), "the head moved without a commit")?;
    drop(launch);
    let launch = relaunch(&dir, &path, &bytes, &next, Seed::None);
    ensure(
        launch.window().is_empty() && launch.seq() == Some(0),
        "a row was stored",
    )
}

#[test]
fn idle_maintenance_is_not_success() {
    refused_commit(Seed::None).unwrap();
}

#[test]
fn seeded_maintenance_answers_a_refused_commit() {
    let answered = refused_commit(Seed::MaintenanceAnswers);
    assert_eq!(
        answered,
        Err("a refused commit was answered as committed".into())
    );
}

/// Seed 5. A relaunch's writer takes the previous epoch plus one; a reopen inside a launch,
/// fenced or live, keeps its epoch and writes nothing; a reopen after a later writer took the directory is
/// refused as superseded and changes nothing.
fn epochs<B: Backing>(mutation: Mutation) -> Check {
    let dir = Dir::<B>::default();
    dir.mutate(mutation);
    let (_root, path, bytes, next, launch) = session(&dir, Seed::None);
    ensure(
        launch.writer.epoch() == 1,
        "a new directory's writer is not epoch 1",
    )?;
    drop(launch);
    let mut launch = relaunch(&dir, &path, &bytes, &next, Seed::None);
    ensure(
        launch.writer.epoch() == 2,
        "a relaunch did not take the next epoch",
    )?;
    dir.arm(Fault::FailAfterCommit);
    edit(&mut launch, Some("alpha"), "add");
    let reconcile = CollectionReply::Edited(EditDelivery::Reconcile {
        op: OperationId {
            epoch: 2,
            counter: 1,
        },
    });
    assert_eq!(launch.replies.last(), Some(&reconcile));
    assert!(launch.writer.fenced(), "a host failure fences the handle");
    let before = files(&path);
    launch.writer.reopen().map_err(|e| e.to_string())?;
    ensure(launch.writer.epoch() == 2, "a reopen changed the epoch")?;
    // The native store's open after a handle dropped without a close recovers its log:
    // it writes a new log file and manifest, so only SQLite's directory is compared.
    let unchanged = B::RECOVERS_AT_OPEN || files(&path) == before;
    ensure(unchanged, "a reopen wrote to the directory")?;
    // A live writer's reopen drops its handle first; the store refuses an open beside it.
    let live = launch.writer.reopen().map_err(|e| e.to_string());
    ensure(live == Ok(()), "a live writer's reopen was refused")?;
    drop(launch);
    ensure(recorded::<B>(&path) == 2, "a reopen advanced the epoch")
}

/// Raw origin work for a writer driven without an engine.
fn work(op: CollectionOp) -> Posted<()> {
    Posted::Origin(CollectionWork { capability: (), op })
}

fn add(shape: u32, head: OriginHead, epoch: u64, key: &str) -> CollectionOp {
    let text = |s: &str| exact_collection_api::Value::Text(s.into());
    CollectionOp::Edit(Edit {
        collection: collection_id(APP, NAME).unwrap(),
        op: OperationId { epoch, counter: 1 },
        expected_head: head,
        writes: vec![Write::Add(exact_collection_api::Row {
            shape,
            version: 1,
            fields: vec![text(key), text("title")],
        })],
    })
}

/// A writer fenced by a host failure reopens after a later writer took the directory: the
/// store refuses it as superseded and nothing changes.
fn superseded<B: Backing>(mutation: Mutation) -> Check {
    let (_root, path) = directory();
    let dir = Dir::<B>::default();
    dir.mutate(mutation);
    let partition = partition(&envelope(NOTES));
    let shape = partition.schema.collections[0].shape;
    let mut first = Writer::launch(dir.clone(), &path, partition).unwrap();
    let open = CollectionOp::Open {
        app_id: APP.into(),
        name: NAME.into(),
    };
    first.post(work(open)).unwrap();
    let Some(Answer::Origin {
        reply: CollectionReply::Opened(Ok(head)),
        ..
    }) = answer(&mut first)
    else {
        panic!("the first writer opens");
    };
    dir.arm(Fault::FailAfterCommit);
    first
        .post(work(add(shape, head, first.epoch(), "a")))
        .unwrap();
    let reply = answer(&mut first).map(|Answer::Origin { reply, .. }| reply);
    assert!(matches!(
        reply,
        Some(CollectionReply::Edited(EditDelivery::Reconcile { .. }))
    ));
    assert!(first.fenced(), "the failure dropped the handle");
    let later = Writer::<_, ()>::launch(dir.clone(), &path, partition).unwrap();
    assert_eq!(later.epoch(), first.epoch() + 1);
    drop(later);
    let before = files(&path);
    let refused = first.reopen();
    let superseded = Refusal::Superseded {
        requested: first.epoch(),
        recorded: first.epoch() + 1,
    };
    ensure(
        refused == Err(Refused::Store(superseded)),
        "a superseded writer reopened",
    )?;
    ensure(
        files(&path) == before,
        "the refused reopen changed the directory",
    )?;
    ensure(first.fenced(), "the refused writer holds a handle")
}

#[test]
fn a_superseded_writer_is_refused() {
    superseded::<Lite>(Mutation::None).unwrap();
    superseded::<Native>(Mutation::None).unwrap();
}

#[test]
fn seeded_a_superseded_writer_steals_the_directory() {
    let stole = Err("a superseded writer reopened".into());
    assert_eq!(superseded::<Lite>(Mutation::Steals), stole);
    assert_eq!(superseded::<Native>(Mutation::Steals), stole);
}

/// A second edit posted before the first is run is refused by name, not queued.
#[test]
fn one_posted_edit_at_a_time() {
    let (_root, path) = directory();
    let partition = partition(&envelope(NOTES));
    let shape = partition.schema.collections[0].shape;
    let mut writer = Writer::launch(<Dir>::default(), &path, partition).unwrap();
    let edit = || work(add(shape, OriginHead::default(), 1, "a"));
    writer.post(edit()).unwrap();
    let why = Refused::Full;
    assert_eq!(writer.post(edit()), Err(NotPosted { why, work: edit() }));
    assert!(answer(&mut writer).is_some());
    assert_eq!(writer.post(edit()), Ok(None));
}

/// Run `check` on a thread with an 8 MiB stack: the engine's runner, unoptimized, takes
/// within a few percent of the test harness's 2 MiB on this path.
fn deep(check: impl FnOnce() -> Check + Send + 'static) -> Check {
    let thread = std::thread::Builder::new().stack_size(8 << 20);
    thread.spawn(check).unwrap().join().unwrap()
}

#[test]
fn a_writer_takes_the_next_epoch_and_a_reopen_keeps_it() {
    deep(|| epochs::<Lite>(Mutation::None)).unwrap();
    deep(|| epochs::<Native>(Mutation::None)).unwrap();
}

/// The mutation: an open at an epoch already opened opens at the next. SQLite's directory
/// shows the write; the native store rewrites its log at that open anyway, so its recorded
/// epoch shows it.
#[test]
fn seeded_a_reopen_takes_the_next_epoch() {
    assert_eq!(
        deep(|| epochs::<Lite>(Mutation::OpenAdvances)),
        Err("a reopen wrote to the directory".into())
    );
    assert_eq!(
        deep(|| epochs::<Native>(Mutation::OpenAdvances)),
        Err("a reopen advanced the epoch".into())
    );
}

/// A catalog that does not select the origin is refused before the directory is touched:
/// nothing is created, and no epoch is taken. The launch runs on the worker; `early` is
/// the directory factory's seed, which takes the next epoch as it builds the directory.
fn refused_partition(early: bool) -> Check {
    let (_root, path) = directory();
    let dir = <Dir>::default();
    let (fresh, at) = (dir.fresh(), path.clone());
    let directory = move || {
        let built = fresh();
        if early {
            drop(built.open_next(&at));
        }
        built
    };
    let launch = crate::worker::Start {
        directory,
        path: path.clone(),
        schema: descriptor(&envelope(NOTES)),
        app_id: APP.into(),
        name: "other".into(),
    };
    let (send, reports) = std::sync::mpsc::channel();
    let send = Mutex::new(send);
    let reply = move |report| drop(send.lock().unwrap().send(report));
    let worker = Worker::<()>::start(launch, reply, || {}).map_err(|e| e.to_string())?;
    let refused = match reports.recv_timeout(crate::session_tests::BOUND) {
        Ok(crate::worker::Report::Launched(Err(why))) => Some(why),
        _ => None,
    };
    drop(worker);
    let descriptor = Refused::Partition(exact_collection_door::OriginRefusal::Descriptor);
    ensure(refused == Some(descriptor), "the catalog was not refused")?;
    let Counts { opens, nexts, .. } = dir.counts();
    ensure(
        opens + nexts == 0,
        "the refused launch opened the directory",
    )?;
    ensure(!path.exists(), "the refused launch created the directory")
}

#[test]
fn a_refused_partition_opens_no_directory() {
    refused_partition(false).unwrap();
}

#[test]
fn seeded_a_launch_that_opens_before_it_admits() {
    assert_eq!(
        refused_partition(true),
        Err("the refused launch opened the directory".into())
    );
}
