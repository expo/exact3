//! A host failure fences, a reopen restores the open origin, owed maintenance is the
//! engine's, and a misordered edit is refused by its head: each over SQLite and the
//! native file directory. Expected values come from each test's inputs: which call the
//! double fails, and which edits the store accepted.

use crate::tests::*;
use crate::*;
use exact_collection_api::Cut;
use exact_collection_api::{origin::StoreWhy, Row, Value as Field};
use exact_collection_door::{
    collection_id, CollectionOp, CollectionReply, CollectionWork, Edit, EditDelivery, EditReply,
    OperationId, OriginHead, OriginRefusal, Write,
};
use exact_store_api::Refusal;
use std::sync::{Arc, Mutex};

type Check = Result<(), String>;
type Raw<B> = Writer<'static, Dir<B>, ()>;

fn ensure(holds: bool, why: &str) -> Check {
    holds.then_some(()).ok_or_else(|| why.to_owned())
}

const REOPEN: OriginRefusal = OriginRefusal::Store(StoreWhy::ReopenStore);

fn open() -> CollectionOp {
    CollectionOp::Open {
        app_id: APP.into(),
        name: NAME.into(),
    }
}

fn read() -> CollectionOp {
    CollectionOp::Read {
        from: Cut::Low,
        limit: 16,
    }
}

/// An edit adding the row `key` at `head`, as operation `counter` of `epoch`.
fn add(shape: u32, head: OriginHead, epoch: u64, counter: u64, key: &str) -> CollectionOp {
    let text = |s: &str| Field::Text(s.into());
    CollectionOp::Edit(Edit {
        collection: collection_id(APP, NAME).unwrap(),
        op: OperationId { epoch, counter },
        expected_head: head,
        writes: vec![Write::Add(Row {
            shape,
            version: 1,
            fields: vec![text(key), text("title")],
        })],
    })
}

/// Post `op`, step once and return the reply.
fn run<B: Backing>(writer: &mut Raw<B>, op: CollectionOp) -> CollectionReply {
    let posted = writer.post(Posted::Origin(CollectionWork { capability: (), op }));
    assert!(posted.is_ok(), "the work is posted");
    match answer(writer) {
        Some(Answer::Origin { reply, .. }) => reply,
        None => panic!("posted work is answered"),
    }
}

/// A launched writer over a new directory, with the shape of its rows.
fn launched<B: Backing>() -> (tempfile::TempDir, PathBuf, Dir<B>, Raw<B>, u32) {
    launched_with(Seed::None)
}

fn launched_with<B: Backing>(seed: Seed) -> (tempfile::TempDir, PathBuf, Dir<B>, Raw<B>, u32) {
    let (root, path) = directory();
    let dir = Dir::<B>::default();
    let partition = partition(&envelope(NOTES));
    let shape = partition.schema.collections[0].shape;
    let writer = seeded(dir.clone(), &path, partition, seed).unwrap();
    (root, path, dir, writer, shape)
}

fn opened<B: Backing>(writer: &mut Raw<B>) -> OriginHead {
    match run(writer, open()) {
        CollectionReply::Opened(Ok(head)) => head,
        other => panic!("the origin opens: {other:?}"),
    }
}

fn refused(reply: &CollectionReply) -> Option<OriginRefusal> {
    match reply {
        CollectionReply::Opened(Err(why)) | CollectionReply::Read(Err(why)) => Some(why.clone()),
        CollectionReply::Edited(EditDelivery::Answer(EditReply::Refused { why, .. })) => {
            Some(why.clone())
        }
        _ => None,
    }
}

/// Rule 1 (i). The first open's creation commit reports a host failure after writing:
/// the answer is unchanged, the handle is dropped, later work is answered recovery
/// required, and the reopened writer's open and next edit commit on a new handle. When
/// that handle loses an edit's commit result, another writer launched while this one is
/// alive and fenced is not refused busy. `fence` is the double's mutation in force from
/// the lost result on.
fn first_open_fails<B: Backing>(fence: Mutation) -> Check {
    let (_root, path, dir, mut writer, shape) = launched::<B>();
    dir.arm(Fault::FailAfterCommit);
    let reply = run(&mut writer, open());
    ensure(
        reply == CollectionReply::Opened(Err(REOPEN)),
        "the open's answer changed",
    )?;
    ensure(writer.fenced(), "the failed open kept the handle")?;
    let edit = add(shape, OriginHead::default(), writer.epoch(), 1, "a");
    ensure(
        refused(&run(&mut writer, edit)) == Some(OriginRefusal::RecoveryRequired),
        "an edit behind the failure was not answered recovery required",
    )?;
    ensure(writer.reopen().is_ok(), "the fenced writer did not reopen")?;
    let head = opened(&mut writer);
    ensure(head == OriginHead::default(), "the retried open's head")?;
    let edit = add(shape, head, writer.epoch(), 1, "a");
    let head = match run(&mut writer, edit) {
        CollectionReply::Edited(EditDelivery::Answer(EditReply::Committed { head, .. })) => head,
        _ => return Err("the edit after the reopen did not commit".into()),
    };
    dir.arm(Fault::FailAfterCommit);
    dir.mutate(fence);
    let edit = add(shape, head, writer.epoch(), 2, "b");
    let lost = run(&mut writer, edit);
    ensure(
        matches!(
            lost,
            CollectionReply::Edited(EditDelivery::Reconcile { .. })
        ),
        "the second edit did not lose its commit's result",
    )?;
    let second = Raw::<B>::launch(dir.clone(), &path, partition(&envelope(NOTES)));
    let refused = second.as_ref().err().cloned();
    drop(second);
    ensure(
        refused.is_none(),
        "another writer was refused beside the fenced one",
    )?;
    ensure(writer.fenced(), "the lost result kept the handle")
}

#[test]
fn a_host_failure_at_the_first_open_fences() {
    first_open_fails::<Lite>(Mutation::None).unwrap();
    first_open_fails::<Native>(Mutation::None).unwrap();
}

#[test]
fn seeded_a_lost_result_that_keeps_the_handle() {
    let busy = Err("another writer was refused beside the fenced one".into());
    assert_eq!(first_open_fails::<Lite>(Mutation::KeepsHandle), busy);
    assert_eq!(first_open_fails::<Native>(Mutation::KeepsHandle), busy);
}

/// Rule 1 (ii). A host failure in an edit's head read or staging gather, or in a read,
/// is answered as the store reported it (refused, never reconcile) and drops the handle;
/// the edit is not applied.
fn failure_before_commit<B: Backing>(fault: Fault, read_it: bool) -> Check {
    let (_root, _path, dir, mut writer, shape) = launched::<B>();
    let head = opened(&mut writer);
    dir.arm(fault);
    let epoch = writer.epoch();
    let reply = match read_it {
        true => run(&mut writer, read()),
        false => run(&mut writer, add(shape, head, epoch, 1, "a")),
    };
    ensure(
        refused(&reply) == Some(REOPEN),
        "the answer is not the store's",
    )?;
    ensure(writer.fenced(), "the host failure kept the handle")?;
    ensure(writer.reopen().is_ok(), "the fenced writer did not reopen")?;
    match run(&mut writer, read()) {
        CollectionReply::Read(Ok(window)) => ensure(
            window.rows.is_empty() && window.head == head,
            "the refused edit was applied",
        ),
        other => Err(format!("the reopened writer did not read: {other:?}")),
    }
}

#[test]
fn a_host_failure_before_an_edits_commit_fences() {
    for fault in [Fault::GetFails, Fault::GatherFails] {
        failure_before_commit::<Lite>(fault, false).unwrap();
        failure_before_commit::<Native>(fault, false).unwrap();
    }
    failure_before_commit::<Lite>(Fault::GetFails, true).unwrap();
    failure_before_commit::<Native>(Fault::GetFails, true).unwrap();
}

/// Rule 2. A reopen runs the last successful open again: the next read and edit are
/// admitted without a posted open, and see the edit the store committed. A reopen whose
/// open is refused leaves the writer fenced.
fn reopen_restores<B: Backing>() -> Check {
    let (_root, _path, dir, mut writer, shape) = launched::<B>();
    let head = opened(&mut writer);
    dir.arm(Fault::FailAfterCommit);
    let first = add(shape, head, writer.epoch(), 1, "a");
    let reconcile = run(&mut writer, first);
    assert!(matches!(
        reconcile,
        CollectionReply::Edited(EditDelivery::Reconcile { .. })
    ));
    ensure(writer.reopen().is_ok(), "the fenced writer did not reopen")?;
    let written = OriginHead {
        seq: 1,
        last_op: Some(OperationId {
            epoch: writer.epoch(),
            counter: 1,
        }),
    };
    match run(&mut writer, read()) {
        CollectionReply::Read(Ok(window)) => ensure(
            window.rows.len() == 1 && window.head == written,
            "the reopened writer's read differs from the store",
        )?,
        other => return Err(format!("the reopened writer is not open: {other:?}")),
    }
    let second = add(shape, written, writer.epoch(), 2, "b");
    let head = match run(&mut writer, second) {
        CollectionReply::Edited(EditDelivery::Answer(EditReply::Committed { head, .. })) => head,
        other => return Err(format!("the next edit did not commit: {other:?}")),
    };
    ensure(head.seq == 2, "the next edit did not commit at seq 2")?;
    dir.arm(Fault::FailAfterCommit);
    let third = add(shape, head, writer.epoch(), 3, "c");
    let _ = run(&mut writer, third);
    ensure(writer.fenced(), "the third edit's failure kept the handle")?;
    dir.arm(Fault::GatherFails);
    ensure(
        writer.reopen() == Err(Refused::Origin(REOPEN)),
        "a reopen whose open failed was not refused by the origin's reason",
    )?;
    ensure(writer.fenced(), "a refused reopen holds a handle")
}

#[test]
fn a_reopen_restores_the_open_origin() {
    reopen_restores::<Lite>().unwrap();
    reopen_restores::<Native>().unwrap();
}

/// Maintenance slices one idle step runs.
fn idle<B: Backing>(dir: &Dir<B>, writer: &mut Raw<B>) -> usize {
    let before = dir.counts();
    assert!(!matches!(writer.step(), Step::Answered(_)));
    (dir.counts() - before).maintains
}

/// Rule 3 (a). The debt the first open's creation commit leaves is run, though the
/// launch's own debt was cleared before it.
fn open_debt<B: Backing>() -> Check {
    let (_root, _path, dir, mut writer, _) = launched::<B>();
    while idle(&dir, &mut writer) > 0 {}
    opened(&mut writer);
    ensure(
        idle(&dir, &mut writer) == 1,
        "the open's commit left debt the writer did not run",
    )?;
    while idle(&dir, &mut writer) > 0 {}
    ensure(idle(&dir, &mut writer) == 0, "a clear writer maintained")
}

/// Rule 3 (b). A slice refused busy stays owed and runs at the next idle step.
fn busy_debt<B: Backing>() -> Check {
    let (_root, _path, dir, mut writer, shape) = launched::<B>();
    let head = opened(&mut writer);
    let edit = add(shape, head, writer.epoch(), 1, "a");
    let _ = run(&mut writer, edit);
    dir.arm(Fault::MaintainBusy);
    ensure(idle(&dir, &mut writer) == 1, "the busy slice was not run")?;
    ensure(
        idle(&dir, &mut writer) == 1,
        "the busy slice was not run again",
    )?;
    ensure(!writer.fenced(), "a busy slice fenced the writer")
}

/// Rule 3 (c). A slice refused because the handle lost its authority fences.
fn lost_debt<B: Backing>() -> Check {
    let (_root, _path, dir, mut writer, shape) = launched::<B>();
    let head = opened(&mut writer);
    let edit = add(shape, head, writer.epoch(), 1, "a");
    let _ = run(&mut writer, edit);
    dir.arm(Fault::MaintainSuperseded);
    ensure(idle(&dir, &mut writer) == 1, "the slice was not run")?;
    ensure(writer.fenced(), "a lost authority kept the handle")
}

#[test]
fn the_first_opens_debt_is_run() {
    open_debt::<Lite>().unwrap();
    open_debt::<Native>().unwrap();
}

#[test]
fn a_busy_slice_is_run_again() {
    busy_debt::<Lite>().unwrap();
    busy_debt::<Native>().unwrap();
}

#[test]
fn a_slice_that_lost_authority_fences() {
    lost_debt::<Lite>().unwrap();
    lost_debt::<Native>().unwrap();
}

/// Rule 5. The writer does not learn of delivery: a second edit posted after the first is
/// run and before its answer is delivered is admitted, and its head refuses it: the
/// head it expects is not the store's, which the origin answers as damaged.
fn misordered<B: Backing>() -> Check {
    let (_root, _path, _dir, mut writer, shape) = launched::<B>();
    let head = opened(&mut writer);
    let first = add(shape, head, writer.epoch(), 1, "a");
    let second = add(shape, head, writer.epoch(), 2, "b");
    let work = |op| Posted::Origin(CollectionWork { capability: (), op });
    ensure(writer.post(work(first)).is_ok(), "the first edit")?;
    ensure(writer.post(work(read())).is_ok(), "a read behind it")?;
    ensure(
        writer.post(work(second.clone())).is_err(),
        "a second edit was queued behind the first",
    )?;
    let _read = answer(&mut writer);
    let Some(_) = answer(&mut writer) else {
        return Err("the first edit was not run".into());
    };
    ensure(
        writer.post(work(second)).is_ok(),
        "the second edit was refused after the first ran",
    )?;
    let reply = answer(&mut writer).map(|Answer::Origin { reply, .. }| reply);
    let refused = matches!(
        reply,
        Some(CollectionReply::Edited(EditDelivery::Answer(
            EditReply::Refused {
                why: OriginRefusal::Damaged,
                ..
            }
        )))
    );
    ensure(refused, "the misordered edit was not refused by its head")?;
    ensure(
        Refused::Full.to_string() == "one of this kind is unanswered; post after its answer",
        "the refusal says the edit is outstanding until it is answered",
    )
}

#[test]
fn a_misordered_edit_is_refused_by_its_head() {
    misordered::<Lite>().unwrap();
    misordered::<Native>().unwrap();
}

/// Rule 4. A post the writer refuses gives the work back, capability and all, with the
/// reason; the queue is unchanged.
#[test]
fn a_refused_post_gives_its_work_back() {
    let (_root, path) = directory();
    let partition = partition(&envelope(NOTES));
    let shape = partition.schema.collections[0].shape;
    let mut writer = Writer::<_, u32>::launch(<Dir>::default(), &path, partition).unwrap();
    let edit = |capability, counter| {
        let op = add(shape, OriginHead::default(), 1, counter, "a");
        Posted::Origin(CollectionWork { capability, op })
    };
    assert!(writer.post(edit(7, 1)).is_ok());
    let NotPosted { why, work } = writer.post(edit(8, 2)).unwrap_err();
    assert_eq!(why, Refused::Full);
    assert_eq!(work, edit(8, 2));
    let Some(Answer::Origin { capability, .. }) = answer(&mut writer) else {
        panic!("the first edit is answered");
    };
    assert_eq!(capability, 7);
    assert!(answer(&mut writer).is_none(), "the refused work was queued");
}

/// A session's edit loses its commit's result and the writer is fenced. A second launch
/// takes the store, opens the origin and commits one edit at the head number the lost
/// edit would have had. The first writer's reopen is refused superseded, it stays fenced
/// for good, and nothing it returns reports its edit saved.
fn lost_then_superseded<B: Backing>() -> Check {
    let (_root, path, dir, mut first, shape) = launched::<B>();
    let head = opened(&mut first);
    let mut answers = Vec::new();
    dir.arm(Fault::LostCommit);
    let lost = add(shape, head, first.epoch(), 1, "a");
    let CollectionOp::Edit(Edit { op: lost_op, .. }) = lost else {
        unreachable!()
    };
    answers.push(run(&mut first, lost));
    let reconcile = CollectionReply::Edited(EditDelivery::Reconcile { op: lost_op });
    ensure(
        answers[0] == reconcile,
        "the lost commit was not answered reconcile",
    )?;
    ensure(first.fenced(), "the lost commit kept the handle")?;
    let mut second = Raw::<B>::launch(dir.clone(), &path, partition(&envelope(NOTES))).unwrap();
    ensure(
        second.epoch() == first.epoch() + 1,
        "the second launch's epoch",
    )?;
    let theirs = opened(&mut second);
    ensure(theirs == head, "the lost edit is in the store")?;
    let edit = add(shape, theirs, second.epoch(), 1, "b");
    let saved = OriginHead {
        seq: head.seq + 1,
        last_op: Some(OperationId {
            epoch: second.epoch(),
            counter: 1,
        }),
    };
    let committed = run(&mut second, edit);
    let at_the_same_seq = matches!(
        committed,
        CollectionReply::Edited(EditDelivery::Answer(EditReply::Committed { head, .. }))
            if head == saved
    );
    ensure(
        at_the_same_seq,
        "the second launch did not commit at the lost seq",
    )?;
    drop(second);
    let superseded = Refusal::Superseded {
        requested: first.epoch(),
        recorded: first.epoch() + 1,
    };
    for _ in 0..2 {
        ensure(
            first.reopen() == Err(Refused::Store(superseded.clone())),
            "the first writer reopened",
        )?;
        ensure(first.fenced(), "a refused reopen holds a handle")?;
        let retried = add(shape, head, first.epoch(), 1, "a");
        for op in [open(), read(), retried] {
            let reply = run(&mut first, op);
            ensure(
                refused(&reply) == Some(OriginRefusal::RecoveryRequired),
                "fenced work was not answered recovery required",
            )?;
            answers.push(reply);
        }
    }
    let reports_saved = answers.iter().any(|reply| match reply {
        CollectionReply::Edited(EditDelivery::Answer(EditReply::Committed { op, .. })) => {
            *op == lost_op
        }
        CollectionReply::Opened(Ok(head)) => head.last_op == Some(lost_op),
        CollectionReply::Read(Ok(window)) => window.head.last_op == Some(lost_op),
        _ => false,
    });
    ensure(!reports_saved, "the first writer reported its edit saved")?;
    let mut third = Raw::<B>::launch(dir.clone(), &path, partition(&envelope(NOTES))).unwrap();
    opened(&mut third);
    match run(&mut third, read()) {
        CollectionReply::Read(Ok(window)) => ensure(
            window.head == saved && window.rows.len() == 1,
            "the store holds other than the second launch's edit",
        ),
        other => Err(format!("the third launch did not read: {other:?}")),
    }
}

#[test]
fn a_superseded_writer_stays_fenced_and_reports_nothing_saved() {
    lost_then_superseded::<Lite>().unwrap();
    lost_then_superseded::<Native>().unwrap();
}

/// Two launches interleaved: the second runs whole between the first's take of its epoch
/// and the first's return. It is refused busy, and the two never share an epoch. Before a
/// launch took its epoch in one call, the hook ran between the probe's close and the open
/// at its successor, and both launches took epoch 1.
fn interleaved<B: Backing>() -> Check {
    let (_root, path) = directory();
    let dir = Dir::<B>::default();
    let other = Arc::new(Mutex::new(None));
    let (inner, epoch, at) = (dir.fresh(), other.clone(), path.clone());
    *dir.between.lock().unwrap() = Some(Box::new(move || {
        let second = Raw::<B>::launch(inner(), &at, partition(&envelope(NOTES)));
        *epoch.lock().unwrap() = Some(second.map(|writer| writer.epoch()));
    }));
    let first = Raw::<B>::launch(dir.clone(), &path, partition(&envelope(NOTES)));
    let first = first
        .map(|writer| writer.epoch())
        .map_err(|e| e.to_string())?;
    let second = other.lock().unwrap().take();
    let second = second.ok_or("the second launch did not run")?;
    ensure(second != Ok(first), "two launches took the same epoch")?;
    ensure(
        second == Err(Refused::Store(Refusal::Busy)),
        "the second launch was not refused busy",
    )
}

#[test]
fn two_launches_interleaved_do_not_share_an_epoch() {
    interleaved::<Lite>().unwrap();
    interleaved::<Native>().unwrap();
}

/// A store at its last epoch refuses the take and is unchanged. A first launch on a
/// missing path publishes epoch 1, never 0. Neither store promises that a failed first
/// take leaves the path missing: each makes the directory before it takes the lease, and
/// stages its creation so that a take which fails after it began leaves at most the
/// directory and staged files, which the next take removes before it creates the store
/// at epoch 1.
fn refused_launch<B: Backing>() -> Check {
    let (_root, path) = directory();
    let dir = Dir::<B>::default();
    let notes = || partition(&envelope(NOTES));
    let first = Raw::<B>::launch(dir.clone(), &path, notes()).map_err(|e| e.to_string())?;
    ensure(first.epoch() == 1, "a first launch did not take epoch 1")?;
    drop(first);
    ensure(
        recorded::<B>(&path) == 1,
        "a first launch did not publish epoch 1",
    )?;
    let store = B::default();
    let last = store
        .directory()
        .open(&path, B::LAST)
        .map_err(|e| e.to_string())?;
    store.directory().close(last).map_err(|e| e.to_string())?;
    let before = files(&path);
    let refused = Raw::<B>::launch(dir.clone(), &path, notes()).err();
    ensure(
        matches!(refused, Some(Refused::Store(Refusal::CannotRecover(_)))),
        "the last epoch was not refused by the store",
    )?;
    ensure(
        files(&path) == before,
        "the refused launch changed the store",
    )
}

#[test]
fn a_refused_launch_leaves_the_path_as_it_found_it() {
    refused_launch::<Lite>().unwrap();
    refused_launch::<Native>().unwrap();
}

/// Rule 6 (b). A read of more than 256 rows is refused at the post, its work given back,
/// by the writer and by its worker; a read of 256 is posted.
fn read_limit(seed: Seed) -> Check {
    let (_root, path, dir, mut writer, _) = launched_with::<Lite>(seed);
    let long = Posted::Origin(CollectionWork {
        capability: (),
        op: CollectionOp::Read {
            from: Cut::Low,
            limit: 257,
        },
    });
    let why = Refused::ReadLimit(257);
    let back = || NotPosted {
        why: why.clone(),
        work: long.clone(),
    };
    ensure(
        writer.post(long.clone()) == Err(back()),
        "a read of 257 rows was posted",
    )?;
    let at_limit = CollectionOp::Read {
        from: Cut::Low,
        limit: 256,
    };
    let posted = writer.post(Posted::Origin(CollectionWork {
        capability: (),
        op: at_limit,
    }));
    ensure(posted.is_ok(), "a read of 256 rows was refused")?;
    drop(writer);
    let launch = crate::session_tests::start(&dir, &path, &envelope(NOTES));
    let worker = Worker::<()>::start(launch, |_| {}, || {}).map_err(|e| e.to_string())?;
    ensure(
        worker.post(long.clone()) == Err(back()),
        "the worker posted a read of 257 rows",
    )
}

#[test]
fn a_read_above_256_rows_is_refused_at_post() {
    read_limit(Seed::None).unwrap();
}

#[test]
fn seeded_a_read_of_any_length() {
    assert_eq!(
        read_limit(Seed::NoReadLimit),
        Err("a read of 257 rows was posted".into())
    );
}

/// Rule 6 (i). Three items queued before the first step are each answered once, in the
/// order they run, with their capabilities.
#[test]
fn three_items_queued_before_a_step_are_answered_once_in_order() {
    let (_root, path) = directory();
    let notes = partition(&envelope(NOTES));
    let shape = notes.schema.collections[0].shape;
    let mut writer = Writer::<_, u32>::launch(Dir::<Lite>::default(), &path, notes).unwrap();
    let edit = add(shape, OriginHead::default(), writer.epoch(), 1, "a");
    for (capability, op) in [(1, open()), (2, read()), (3, edit)] {
        writer
            .post(Posted::Origin(CollectionWork { capability, op }))
            .unwrap();
    }
    let mut answered = Vec::new();
    while let Some(Answer::Origin { capability, reply }) = answer(&mut writer) {
        answered.push((capability, reply.kind()));
    }
    use exact_collection_door::CollectionKind::{Edit as Edited, Open, Read};
    assert_eq!(answered, [(1, Open), (2, Read), (3, Edited)]);
}

/// Rule 6 (i). Two points on one key in one edit apply in order: a second put replaces
/// the first in the same commit, and an add after a write to the key, or after an add of
/// a key that was absent, is refused at its index with nothing stored.
fn one_key_twice<B: Backing>() -> Check {
    let (_root, _path, dir, mut writer, shape) = launched::<B>();
    let head = opened(&mut writer);
    let row = |title: &str| {
        let text = |s: &str| Field::Text(s.into());
        Row {
            shape,
            version: 1,
            fields: vec![text("k"), text(title)],
        }
    };
    let edit = |counter, head, writes| {
        CollectionOp::Edit(Edit {
            collection: collection_id(APP, NAME).unwrap(),
            op: OperationId { epoch: 1, counter },
            expected_head: head,
            writes,
        })
    };
    let before = dir.counts();
    let puts = vec![Write::Put(row("one")), Write::Put(row("two"))];
    let head = match run(&mut writer, edit(1, head, puts)) {
        CollectionReply::Edited(EditDelivery::Answer(EditReply::Committed { head, .. })) => head,
        other => return Err(format!("two puts on one key: {other:?}")),
    };
    let spent = dir.counts() - before;
    ensure(
        spent.strict == 1 && spent.gathered == 2,
        "two puts on one key were not one staged key in one commit",
    )?;
    let titles = |reply: CollectionReply| match reply {
        CollectionReply::Read(Ok(window)) => {
            window.rows.iter().map(|r| r.row.fields.clone()).collect()
        }
        other => vec![vec![Field::Text(format!("{other:?}"))]],
    };
    let text = |s: &str| Field::Text(s.into());
    ensure(
        titles(run(&mut writer, read())) == [vec![text("k"), text("two")]],
        "the first put's title outlived the second",
    )?;
    let absent = |title: &str| {
        Write::Add(Row {
            shape,
            version: 1,
            fields: vec![text("j"), text(title)],
        })
    };
    let adds = vec![absent("one"), absent("two")];
    let refused_add = refused(&run(&mut writer, edit(2, head, adds)));
    ensure(
        refused_add == Some(OriginRefusal::KeyPresent { index: 1 }),
        "a second add of an absent key was not refused at its index",
    )?;
    ensure(
        titles(run(&mut writer, read())) == [vec![text("k"), text("two")]],
        "a refused edit stored an add",
    )?;
    let adds = vec![Write::Add(row("three")), Write::Add(row("four"))];
    let refused = refused(&run(&mut writer, edit(2, head, adds)));
    ensure(
        refused == Some(OriginRefusal::KeyPresent { index: 0 }),
        "an add on a present key was not refused at its index",
    )?;
    let key = vec![Field::Text("k".into())];
    let removed = vec![Write::Remove(key), Write::Add(row("five"))];
    let head = match run(&mut writer, edit(2, head, removed)) {
        CollectionReply::Edited(EditDelivery::Answer(EditReply::Committed { head, .. })) => head,
        other => return Err(format!("a remove then an add on one key: {other:?}")),
    };
    match run(&mut writer, read()) {
        CollectionReply::Read(Ok(window)) => ensure(
            window.head == head && window.rows.len() == 1,
            "the key is not there once",
        ),
        other => Err(format!("the read: {other:?}")),
    }
}

#[test]
fn two_points_on_one_key_in_one_edit_apply_in_order() {
    one_key_twice::<Lite>().unwrap();
    one_key_twice::<Native>().unwrap();
}

/// Rule 6 (a). A launch makes its path absolute once and a reopen uses it: a writer
/// launched on a relative path reopens its own store after the working directory moves.
/// `relative` is the double's mutation that opens by the path relative to the working
/// directory at launch.
fn moved_working_directory(relative: Mutation) -> Check {
    let (root, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    std::env::set_current_dir(root.path()).unwrap();
    let dir = <Dir>::default();
    let notes = partition(&envelope(NOTES));
    let shape = notes.schema.collections[0].shape;
    dir.mutate(relative);
    let mut writer = Raw::<Lite>::launch(dir.clone(), Path::new("partition"), notes).unwrap();
    let head = opened(&mut writer);
    std::env::set_current_dir(other.path()).unwrap();
    dir.arm(Fault::FailAfterCommit);
    let edit = add(shape, head, writer.epoch(), 1, "a");
    let lost = run(&mut writer, edit);
    assert!(matches!(
        lost,
        CollectionReply::Edited(EditDelivery::Reconcile { .. })
    ));
    writer.reopen().map_err(|e| e.to_string())?;
    match run(&mut writer, read()) {
        CollectionReply::Read(Ok(window)) => ensure(
            window.rows.len() == 1 && window.head.seq == 1,
            "the reopened writer read another directory",
        ),
        other => Err(format!("the reopened writer did not read: {other:?}")),
    }
}

/// Marks the child process a check that moves the working directory runs in.
const ALONE: &str = "EXACT_PARTITION_WRITER_ALONE";

/// Whether this process is the child `alone` started; a check that moves the working
/// directory returns at once anywhere else, so `--ignored` leaves this process's alone.
fn child() -> bool {
    std::env::var_os(ALONE).is_some()
}

/// The working directory belongs to the process, so each check that moves it runs alone
/// in a child process of this test binary; one test must run there and pass.
fn alone(name: &str) {
    let test = format!("repairs_tests::{name}");
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .env(ALONE, "1")
        .args(["--exact", &test, "--ignored", "--test-threads=1"])
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && out.contains("test result: ok. 1 passed"),
        "{out}{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn a_reopen_finds_its_store_after_the_working_directory_moves() {
    alone("alone_a_reopen_after_the_working_directory_moves");
}

#[test]
fn seeded_a_launch_that_keeps_a_relative_path() {
    alone("alone_seeded_a_relative_path");
}

#[test]
#[ignore = "moves the working directory: run alone by its parent test"]
fn alone_a_reopen_after_the_working_directory_moves() {
    if !child() {
        return;
    }
    moved_working_directory(Mutation::None).unwrap();
}

#[test]
#[ignore = "moves the working directory: run alone by its parent test"]
fn alone_seeded_a_relative_path() {
    if !child() {
        return;
    }
    assert_eq!(
        moved_working_directory(Mutation::Relative),
        Err("the reopened writer read another directory".into())
    );
}

#[test]
fn worker_confirms_a_lost_result_before_answering() {
    fn exercise<B: Backing>(fault: Fault, applied: bool) {
        let (_root, _path, dir, mut writer, shape) = launched::<B>();
        let head = opened(&mut writer);
        let epoch = writer.epoch();
        let before = dir.counts().strict;
        dir.arm(fault);
        let op = add(shape, head, epoch, 1, "a");
        assert!(writer
            .post(Posted::Origin(CollectionWork { capability: (), op }))
            .is_ok());
        let ServedStep::Answered(Answer::Origin { reply, .. }) = Serve::step(&mut writer) else {
            panic!("expected a settled edit")
        };
        let op = OperationId { epoch, counter: 1 };
        let expected = if applied {
            EditReply::Committed {
                op,
                head: OriginHead {
                    seq: 1,
                    last_op: Some(op),
                },
            }
        } else {
            EditReply::Refused {
                op,
                why: OriginRefusal::Store(StoreWhy::RetryWhenAvailable),
            }
        };
        assert_eq!(
            reply,
            CollectionReply::Edited(EditDelivery::Answer(expected))
        );
        assert_eq!(dir.counts().strict - before, 1 + usize::from(applied));
        assert_eq!(writer.epoch(), epoch);
        assert!(!writer.fenced());
        let restored = opened(&mut writer);
        assert_eq!(restored.seq, u64::from(applied));
        let next = add(shape, restored, epoch, 2, "b");
        assert!(matches!(
            run(&mut writer, next),
            CollectionReply::Edited(EditDelivery::Answer(EditReply::Committed { .. }))
        ));
    }
    for (fault, applied) in [(Fault::FailAfterCommit, true), (Fault::LostCommit, false)] {
        exercise::<Lite>(fault, applied);
        exercise::<Native>(fault, applied);
    }
}

#[test]
fn worker_never_acknowledges_an_unconfirmed_successor() {
    fn exercise<B: Backing>(failure: Injected) {
        let (_root, _path, dir, mut writer, shape) = launched::<B>();
        let head = opened(&mut writer);
        let epoch = writer.epoch();
        let op = add(shape, head, epoch, 1, "a");
        assert!(writer
            .post(Posted::Origin(CollectionWork { capability: (), op }))
            .is_ok());
        let trace = || dir.meter.lock().unwrap().trace.clone();
        dir.schedule(&[]);
        dir.arm(Fault::FailAfterCommit);
        let ServedStep::Answered(Answer::Origin { reply, .. }) = Serve::step(&mut writer) else {
            panic!("expected a reply")
        };
        let confirm = trace().rfind('c').unwrap();
        assert!(matches!(
            reply,
            CollectionReply::Edited(EditDelivery::Answer(EditReply::Committed { .. }))
        ));

        let restored = opened(&mut writer);
        let next = add(shape, restored, epoch, 2, "b");
        assert!(writer
            .post(Posted::Origin(CollectionWork {
                capability: (),
                op: next
            }))
            .is_ok());
        dir.schedule(&[(confirm, failure)]);
        dir.arm(Fault::FailAfterCommit);
        let ServedStep::Answered(Answer::Origin { reply, .. }) = Serve::step(&mut writer) else {
            panic!("expected reconciliation")
        };
        let op = OperationId { epoch, counter: 2 };
        if failure == Injected::Full {
            assert_eq!(
                reply,
                CollectionReply::Edited(EditDelivery::Reconcile { op })
            );
            assert!(writer.fenced());
        } else {
            let head = OriginHead {
                seq: 2,
                last_op: Some(op),
            };
            assert_eq!(
                reply,
                CollectionReply::Edited(EditDelivery::Answer(EditReply::Committed { op, head }))
            );
            assert_eq!(trace().matches('c').count(), 3);
            assert_eq!(opened(&mut writer), head);
        }
    }
    for fault in [Injected::Full, Injected::Written] {
        exercise::<Lite>(fault);
        exercise::<Native>(fault);
    }
}

#[test]
fn a_held_preference_reply_cannot_undo_an_edit_or_recreate_an_evicted_row_after_reopen() {
    use crate::worker_tests::{edit, put};

    let (_root, path, dir, mut writer, shape) = launched::<Lite>();
    let reopen = || Writer::launch(dir.clone(), &path, partition(&envelope(NOTES))).unwrap();
    let key = "climate-preference";
    let committed = |reply| match reply {
        CollectionReply::Edited(EditDelivery::Answer(EditReply::Committed { head, .. })) => head,
        other => panic!("a deliberate change must commit: {other:?}"),
    };
    let saved_values = |writer: &mut Raw<Lite>| match run(writer, read()) {
        CollectionReply::Read(Ok(window)) => window
            .rows
            .into_iter()
            .map(|r| r.row.fields)
            .collect::<Vec<_>>(),
        other => panic!("read the reopened preference: {other:?}"),
    };

    let before = opened(&mut writer);
    let epoch = writer.epoch();
    let loaded = committed(run(
        &mut writer,
        edit(before, epoch, 1, vec![put(shape, key, "off")]),
    ));
    // Both network requests observed this row before the author saved a replacement.
    let previous_value = |counter| edit(loaded, epoch, counter, vec![put(shape, key, "off")]);
    let held_at_edit = previous_value(3);
    let held_at_retirement = previous_value(4);
    committed(run(
        &mut writer,
        edit(loaded, epoch, 2, vec![put(shape, key, "on")]),
    ));
    assert_eq!(
        refused(&run(&mut writer, held_at_edit)),
        Some(OriginRefusal::Damaged)
    );
    drop(writer);

    let mut writer = reopen();
    let saved = opened(&mut writer);
    let key_field = Field::Text(key.to_owned());
    assert_eq!(
        saved_values(&mut writer),
        [vec![key_field.clone(), Field::Text("on".into())]]
    );
    let next_epoch = writer.epoch();
    let removed = committed(run(
        &mut writer,
        edit(saved, next_epoch, 1, vec![Write::Remove(vec![key_field])]),
    ));
    let late = run(&mut writer, held_at_retirement);
    assert!(
        refused(&late).is_some(),
        "a reply from the retired owner: {late:?}"
    );
    drop(writer);

    let mut reader = reopen();
    assert_eq!(opened(&mut reader), removed);
    assert!(saved_values(&mut reader).is_empty());
}
