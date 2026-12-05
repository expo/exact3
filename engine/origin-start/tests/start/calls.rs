//! A start to `Ready` and its end make the store calls the development session's start and
//! end made before it moved onto this crate: launch the writer, wait for its report, open
//! the engine at its epoch, post the engine's opening and wait for its answer; at the end,
//! the writer's orderly close. Both are counted through the same logged native directory, on
//! a directory holding 4 and 32 rows: the calls do not grow with the rows (the law: one
//! `open_next`, the origin's open, and at the end one close of the handle, the store's own,
//! whatever the rows). The seed is a directory that opens once more.

use super::support::*;
use exact_collection_api::{Row, Value as Field};
use exact_collection_door::{
    collection_id, CollectionOp, CollectionReply, CollectionWork, Edit, EditDelivery, EditReply,
    OperationId, Write,
};
use exact_origin_start::{Collection, Launched, Progress};
use exact_partition_writer::{Answer, Partition, Posted, Report, Start, Step, Worker, Writer};
use exact_plan::collection::{Admission, CollectionPlan};
use std::path::Path;
use std::sync::{mpsc, Arc};

/// A directory whose collection holds `rows` notes, eight to an edit.
fn seeded(rows: usize) -> (tempfile::TempDir, std::path::PathBuf) {
    let (dir, path) = directory();
    let plan = CollectionPlan::decode(envelope(), Admission::Open).unwrap();
    let app_id = plan.plan().app_id.clone();
    let name = plan.declaration().name.clone();
    let schema = exact_core_origin::descriptor(&plan, &app_id).unwrap();
    let partition = Partition {
        origin_links: None,
        schema: &schema,
        app_id: &app_id,
        name: &name,
    };
    let mut writer = Writer::launch(native(), &path, partition).unwrap();
    let epoch = writer.epoch();
    let mut run = |op| {
        let posted = writer.post(Posted::Origin(CollectionWork { capability: (), op }));
        if let Some(Answer::Origin { reply, .. }) = posted.unwrap() {
            return reply;
        }
        loop {
            if let Step::Answered(Answer::Origin { reply, .. }) = writer.step() {
                return reply;
            }
        }
    };
    let open = CollectionOp::Open {
        app_id: app_id.clone(),
        name: name.clone(),
    };
    let CollectionReply::Opened(Ok(mut head)) = run(open) else {
        panic!("the seeding writer opens the collection");
    };
    let shape = exact_core_origin::shape_id(&plan).unwrap();
    let row = |i: usize| Row {
        shape,
        version: 1,
        fields: vec![
            Field::Text(format!("r{i:08}")),
            Field::Text(format!("note {i}")),
        ],
    };
    let collection = collection_id(&app_id, &name).unwrap();
    for (counter, chunk) in (0..rows).collect::<Vec<_>>().chunks(8).enumerate() {
        let edit = Edit {
            collection,
            op: OperationId {
                epoch,
                counter: counter as u64 + 1,
            },
            expected_head: head,
            writes: chunk.iter().map(|&i| Write::Put(row(i))).collect(),
        };
        let reply = run(CollectionOp::Edit(edit));
        let CollectionReply::Edited(EditDelivery::Answer(EditReply::Committed {
            head: next, ..
        })) = reply
        else {
            panic!("seeding: {reply:?}");
        };
        head = next;
    }
    (dir, path)
}

/// How many times the store was opened.
fn opens(calls: &[&str]) -> usize {
    let open = |what: &&&str| matches!(**what, "open" | "open_next");
    calls.iter().filter(open).count()
}

/// The session's start as it was written before this crate, over `factory`'s directory at
/// `path`, through its open's answer; then its drop.
fn the_sessions(path: &Path, factory: impl FnOnce() -> Recorded + Send + 'static) {
    let plan = CollectionPlan::decode(envelope(), Admission::Open).unwrap();
    let app_id = plan.plan().app_id.clone();
    let start = Start {
        origin_links: None,
        directory: factory,
        path: path.to_owned(),
        schema: exact_core_origin::descriptor(&plan, &app_id).unwrap(),
        app_id: app_id.clone(),
        name: plan.declaration().name.clone(),
    };
    let (send, reports) = mpsc::channel();
    let signal = Arc::new(Signal::default());
    let reply = move |report| drop(send.send(report));
    let worker = Worker::start(start, reply, waker(&signal)).unwrap();
    let reported = || reports.recv_timeout(BOUND).unwrap();
    let Report::Launched(Ok(epoch)) = reported() else {
        panic!("the launch");
    };
    let selection = exact_core_origin::CollectionLinks::FLAT
        .select(plan)
        .unwrap();
    let mut engine = open(Launched { app_id, epoch }, selection).unwrap();
    let opening = engine.opening().unwrap();
    worker.post(Posted::Origin(opening)).unwrap();
    let Report::Answered(Answer::Origin {
        reply: CollectionReply::Opened(Ok(_)),
        ..
    }) = reported()
    else {
        panic!("the open's answer");
    };
    // The session's end closes the writer after its drain.
    assert_eq!(worker.close(), Ok(0));
    drop(engine);
    drop(worker);
}

/// The crate's start over `factory`'s directory at `path`, to `Ready`; then its end.
fn the_crates(path: &Path, factory: impl FnOnce() -> Recorded + Send + 'static) {
    let Progress::Ready(mut started) = started(path, factory) else {
        panic!("the start is ready");
    };
    assert_eq!(started.end(BOUND).store_close, None);
}

/// The calls each start made on a directory of `rows` rows through its end, but the idle
/// slices the writer may run between the open's answer and its end. Both ends close the
/// handle, the store's own close, before they return. The crate's directory plan is `plan`.
fn counted(rows: usize, plan: Plan) -> (Vec<&'static str>, Vec<&'static str>) {
    let calls = |start: &dyn Fn(&Path, Log)| {
        let (_dir, path) = seeded(rows);
        let log = Log::default();
        start(&path, log.clone());
        let whats = log.whats();
        let released = whats.iter().filter(|w| matches!(**w, "close" | "drop"));
        assert_eq!(released.collect::<Vec<_>>(), [&"close"], "{whats:?}");
        let started = whats.into_iter().filter(|w| *w != "maintain");
        started.collect::<Vec<_>>()
    };
    let session = calls(&|path, log| the_sessions(path, factory(&log, Plan::default())));
    let crate_ = calls(&|path, log| the_crates(path, factory(&log, plan.clone())));
    (session, crate_)
}

#[test]
fn a_start_makes_the_store_calls_the_sessions_start_made_at_any_rows() {
    let (small, small_crate) = counted(4, Plan::default());
    let (large, large_crate) = counted(32, Plan::default());
    assert_eq!(small_crate, small);
    assert_eq!(large_crate, large);
    assert_eq!(small, large, "the start's calls do not grow with the rows");
    assert_eq!(opens(&small), 1, "{small:?}");
    println!("{} calls at 4 and 32 rows: {small:?}", small.len());
}

#[test]
fn seeded_an_extra_open_is_refused() {
    let extra = Plan {
        extra_open: true,
        ..Plan::default()
    };
    let (session, crate_) = counted(4, extra);
    assert_ne!(crate_, session);
    assert_eq!((opens(&session), opens(&crate_)), (1, 2));
}
