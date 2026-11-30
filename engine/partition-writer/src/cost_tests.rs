//! The writer's counted work (W10) at 1,000 and 8,000 rows, beside the same work done by
//! the port with no writer.

use crate::tests::*;
use crate::*;
use exact_collection::Engine;
use exact_collection_api::{Cut, Row, Value as Field};
use exact_collection_door::{
    collection_id, CollectionOp, CollectionReply, CollectionWork, Edit, EditDelivery, EditReply,
    OperationId, OriginHead, OriginPort, Write,
};
use exact_store_api::{Batch, Durability, Operation, Refusal, Store};
use std::time::Instant;

pub fn row(i: usize, title: &str) -> Row {
    Row {
        shape: SHAPE.with(|s| s.get()),
        version: 1,
        fields: vec![Field::Text(format!("r{i:08}")), Field::Text(title.into())],
    }
}

thread_local! {
    static SHAPE: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// One write to standard error under `--nocapture`, so a system-call trace can attribute
/// calls to a phase.
fn mark(phase: &str) {
    let line = format!("MARK {phase}\n");
    eprint!("{line}");
}

fn edit(
    port: &mut impl OriginPort,
    epoch: u64,
    counter: u64,
    head: OriginHead,
    writes: Vec<Write>,
) -> OriginHead {
    let collection = collection_id(APP, NAME).unwrap();
    let op = OperationId { epoch, counter };
    let delivery = port.edit(Edit {
        collection,
        op,
        expected_head: head,
        writes,
    });
    let EditDelivery::Answer(EditReply::Committed { head, .. }) = delivery else {
        panic!("edit: {delivery:?}");
    };
    head
}

/// Fill `size` rows in edits of eight points, maintaining whenever the store owes it.
fn fill<S: exact_store_api::Store>(
    port: &mut Engine<'_, S>,
    mut head: OriginHead,
    size: usize,
) -> OriginHead {
    for (counter, chunk) in (0..size).collect::<Vec<_>>().chunks(8).enumerate() {
        let writes: Vec<_> = chunk.iter().map(|&i| Write::Put(row(i, "note"))).collect();
        loop {
            let op = OperationId {
                epoch: 1,
                counter: counter as u64 + 1,
            };
            let collection = collection_id(APP, NAME).unwrap();
            let edit = Edit {
                collection,
                op,
                expected_head: head,
                writes: writes.clone(),
            };
            match port.edit(edit) {
                EditDelivery::Answer(EditReply::Committed { head: next, .. }) => {
                    head = next;
                    break;
                }
                EditDelivery::Answer(EditReply::Refused {
                    why:
                        exact_collection_door::OriginRefusal::Store(
                            exact_collection_api::origin::StoreWhy::RetryWhenAvailable,
                        ),
                    ..
                }) => while port.maintain().unwrap() {},
                other => panic!("fill: {other:?}"),
            }
        }
    }
    head
}

/// Minute 25: the port alone, on `main`, over SQLite.
#[test]
#[ignore = "a study: run with --ignored --nocapture"]
fn port_costs_without_a_writer() {
    let bytes = envelope(NOTES);
    let partition = partition(&bytes);
    SHAPE.with(|s| s.set(partition.schema.collections[0].shape));
    for size in [1_000usize, 8_000] {
        let (_root, path) = directory();
        let dir = <Dir>::default();
        let delta = |before: Counts| dir.counts() - before;
        // (a) A first open.
        mark(&format!("{size} a begin"));
        let before = dir.counts();
        let started = Instant::now();
        let handle = dir.open(&path, 1).unwrap();
        let mut port = Engine::new_origin(partition.schema, handle, APP, NAME).unwrap();
        let mut head = OriginPort::open(&mut port, APP, NAME).unwrap();
        println!(
            "{size} (a) first open: {:?} {:?}",
            delta(before),
            started.elapsed()
        );
        mark(&format!("{size} a end"));
        let started = Instant::now();
        dir.meter.lock().unwrap().relax = true;
        head = fill(&mut port, head, size);
        dir.meter.lock().unwrap().relax = false;
        println!("{size} fill: {:?}", started.elapsed());
        drop(port);
        // (b) An open at a new epoch on a store with rows.
        mark(&format!("{size} b begin"));
        let before = dir.counts();
        let started = Instant::now();
        let handle = dir.open(&path, 2).unwrap();
        let mut port = Engine::new_origin(partition.schema, handle, APP, NAME).unwrap();
        let head = OriginPort::open(&mut port, APP, NAME).unwrap();
        println!(
            "{size} (b) new epoch: {:?} {:?}",
            delta(before),
            started.elapsed()
        );
        mark(&format!("{size} b end"));
        // (c) One edit of one point.
        mark(&format!("{size} c begin"));
        let before = dir.counts();
        let started = Instant::now();
        edit(
            &mut port,
            2,
            1,
            head,
            vec![Write::Put(row(size / 2, "changed"))],
        );
        println!(
            "{size} (c) one point: {:?} {:?}",
            delta(before),
            started.elapsed()
        );
        mark(&format!("{size} c end"));
        // (d) A window read of 136 rows.
        mark(&format!("{size} d begin"));
        let before = dir.counts();
        let started = Instant::now();
        let window = OriginPort::read(&port, &Cut::Low, false, 136).unwrap();
        assert_eq!(window.rows.len(), 136);
        println!(
            "{size} (d) 136 rows: {:?} {:?}",
            delta(before),
            started.elapsed()
        );
        mark(&format!("{size} d end"));
    }
}

/// The work one call to the writer caused, at the store interface.
/// Step the idle writer until a step runs no maintenance slice.
fn settle<B: Backing>(dir: &Dir<B>, writer: &mut Raw<'_, B>) {
    loop {
        let before = dir.counts().maintains;
        assert!(answer(writer).is_none());
        if dir.counts().maintains == before {
            return;
        }
    }
}

fn delta<B: Backing>(dir: &Dir<B>, before: Counts) -> Counts {
    dir.counts() - before
}

type Raw<'a, B> = Writer<'a, Dir<B>, ()>;

/// Post `op`, step the writer once and return the reply.
fn run<B: Backing>(writer: &mut Raw<'_, B>, op: CollectionOp) -> CollectionReply {
    let work = CollectionWork { capability: (), op };
    writer.post(Posted::Origin(work)).unwrap();
    let Some(Answer::Origin { reply, .. }) = answer(writer) else {
        panic!("posted work is answered");
    };
    reply
}

fn committed(reply: CollectionReply) -> OriginHead {
    let CollectionReply::Edited(EditDelivery::Answer(EditReply::Committed { head, .. })) = reply
    else {
        panic!("edit: {reply:?}");
    };
    head
}

/// Fill `size` rows through the same engine over the sorted-map store, then copy every
/// entry into the directory in batches of 256: the directory holds what the engine
/// writes, without a thousand edits and their maintenance before the measurement.
pub fn filled<B: Backing>(dir: &Dir<B>, path: &Path, partition: Partition<'static>, size: usize) {
    SHAPE.with(|s| s.set(partition.schema.collections[0].shape));
    let memory = exact_store_memory::Directories::default();
    let mut port = Engine::new_origin(partition.schema, memory.open(path, 1).unwrap(), APP, NAME);
    let port = port.as_mut().unwrap();
    let head = OriginPort::open(port, APP, NAME).unwrap();
    assert_eq!(fill(port, head, size).seq as usize, size.div_ceil(8));
    let mut puts = Vec::new();
    let copy = &mut |key: &[u8], value: &[u8]| {
        puts.push(Operation::Put(key.to_vec(), value.to_vec()));
        true
    };
    port.store().range(ALL, copy).unwrap();
    let mut handle = dir.open(path, 1).unwrap();
    for chunk in puts.chunks(256) {
        let batch = Batch::new(chunk.to_vec()).unwrap();
        // A store whose log is full refuses the commit busy until maintenance drains it;
        // every other answer but success stops the fixture.
        loop {
            match handle.commit(&batch, Durability::Strict) {
                Ok(()) => break,
                Err(Refusal::Busy) => while handle.maintain().unwrap() {},
                Err(other) => panic!("a copy batch was refused: {other}"),
            }
        }
    }
    while handle.maintain().unwrap() {}
    dir.close(handle).unwrap();
}

/// What a first launch, a relaunch, one edit of one point, the maintenance after it and
/// a second idle step, one window read of 136 rows and a reopen inside the launch cost
/// through the writer, over a store of `size` rows.
#[derive(Debug, PartialEq, Eq)]
struct Law {
    first: Counts,
    launch: Counts,
    edit: Counts,
    idle: Counts,
    clear: Counts,
    read: Counts,
    reopen: Counts,
}

fn law_at<B: Backing>(size: usize, mutation: Mutation) -> Law {
    let partition = partition(&envelope(NOTES));
    SHAPE.with(|s| s.set(partition.schema.collections[0].shape));
    let (_root, path) = directory();
    let dir = Dir::<B>::default();
    dir.mutate(mutation);
    let open = || CollectionOp::Open {
        app_id: APP.into(),
        name: NAME.into(),
    };
    let collection = collection_id(APP, NAME).unwrap();
    let edit = |epoch, counter, expected_head, writes| {
        CollectionOp::Edit(Edit {
            collection,
            op: OperationId { epoch, counter },
            expected_head,
            writes,
        })
    };
    mark(&format!("{size} first begin"));
    let before = dir.counts();
    let started = Instant::now();
    let mut writer = Raw::launch(dir.clone(), &path, partition).unwrap();
    let CollectionReply::Opened(Ok(_)) = run(&mut writer, open()) else {
        panic!("the first launch opens");
    };
    let first = (delta(&dir, before), started.elapsed());
    mark(&format!("{size} first end"));
    drop(writer);
    let started = Instant::now();
    filled(&dir, &path, partition, size);
    let fill = started.elapsed();
    mark(&format!("{size} launch begin"));
    let before = dir.counts();
    let started = Instant::now();
    let mut writer = Raw::launch(dir.clone(), &path, partition).unwrap();
    let CollectionReply::Opened(Ok(head)) = run(&mut writer, open()) else {
        panic!("the relaunch opens");
    };
    let launch = (delta(&dir, before), started.elapsed());
    mark(&format!("{size} launch end"));
    // The launch's own debt (a new engine owes one slice) is run before the edit.
    settle(&dir, &mut writer);
    mark(&format!("{size} edit begin"));
    let before = dir.counts();
    let started = Instant::now();
    let point = vec![Write::Put(row(size / 2, "changed"))];
    let epoch = writer.epoch();
    let head = committed(run(&mut writer, edit(epoch, 1, head, point)));
    let edited = (delta(&dir, before), started.elapsed());
    mark(&format!("{size} edit end"));
    mark(&format!("{size} idle begin"));
    let before = dir.counts();
    let started = Instant::now();
    assert!(answer(&mut writer).is_none());
    let idle = (delta(&dir, before), started.elapsed());
    mark(&format!("{size} idle end"));
    settle(&dir, &mut writer);
    let before = dir.counts();
    let started = Instant::now();
    assert!(answer(&mut writer).is_none());
    let clear = (delta(&dir, before), started.elapsed());
    mark(&format!("{size} read begin"));
    let before = dir.counts();
    let started = Instant::now();
    let read = CollectionOp::Read {
        from: Cut::Low,
        limit: 136,
    };
    let CollectionReply::Read(Ok(window)) = run(&mut writer, read) else {
        panic!("the window is read");
    };
    assert_eq!(window.rows.len(), 136);
    let read = (delta(&dir, before), started.elapsed());
    mark(&format!("{size} read end"));
    // A host failure fences the handle; the reopen inside this launch is counted, and
    // the next read is admitted with no open posted.
    dir.arm(Fault::FailAfterCommit);
    let point = vec![Write::Put(row(size / 2, "fenced"))];
    let fenced = run(&mut writer, edit(epoch, 2, head, point));
    assert!(matches!(
        fenced,
        CollectionReply::Edited(EditDelivery::Reconcile { .. })
    ));
    mark(&format!("{size} reopen begin"));
    let before = dir.counts();
    let started = Instant::now();
    writer.reopen().unwrap();
    assert_eq!(writer.epoch(), epoch, "a reopen keeps the epoch");
    let reopen = (delta(&dir, before), started.elapsed());
    mark(&format!("{size} reopen end"));
    let probe = CollectionOp::Read {
        from: Cut::Low,
        limit: 1,
    };
    let CollectionReply::Read(Ok(_)) = run(&mut writer, probe) else {
        panic!("the reopened writer reads with no open posted");
    };
    println!("{size} rows, filled in {fill:?}:");
    for (name, (counts, time)) in [
        ("first launch", first),
        ("launch", launch),
        ("edit", edited),
        ("idle", idle),
        ("clear", clear),
        ("read", read),
        ("reopen", reopen),
    ] {
        println!("  {name}: {counts:?} in {time:?}");
    }
    Law {
        first: first.0,
        launch: launch.0,
        edit: edited.0,
        idle: idle.0,
        clear: clear.0,
        read: read.0,
        reopen: reopen.0,
    }
}

/// The default sizes, eightfold apart: a fill of at most sixteen strict commits and
/// 300 KB. The hourly sizes, 1,000 and 8,000 rows, fill with over sixty and 1.4 MB.
pub const SIZES: [usize; 2] = [200, 1_600];
pub const HOURLY: [usize; 2] = [1_000, 8_000];

/// The bound, stated before it was read (LLP 1172.026.006 §9, "Open and points", "Window"
/// and "Native dispatch"), and the same counts at both `sizes`.
fn law<B: Backing>(sizes: [usize; 2], mutation: Mutation) -> Result<(), String> {
    let small = law_at::<B>(sizes[0], mutation);
    let within = |law: &Law| -> Result<(), String> {
        let Law {
            first,
            launch,
            edit,
            idle,
            clear,
            read,
            reopen,
        } = law;
        let none = Counts::default();
        // A first launch: one take creates the store at epoch 1, the engine asks once
        // whether the open is durable, and the origin's creation is one metadata gather,
        // one range read and one strict commit.
        let created = Counts {
            nexts: 1,
            durables: 1,
            gathers: 1,
            gathered: 3,
            ranges: 1,
            strict: 1,
            ..none
        };
        let created = *first == created;
        // A launch: one take of the next epoch, one durability question, then one metadata
        // gather; nothing written.
        let launched = *launch
            == Counts {
                nexts: 1,
                durables: 1,
                gathers: 1,
                gathered: 3,
                ..none
            };
        // One point: one head get, one gather of at most 1 + 2k keys, one strict commit.
        let point = Counts {
            gets: 1,
            gathers: 1,
            strict: 1,
            ..none
        };
        let one = edit.gathered <= 3
            && Counts {
                gathered: 0,
                ..*edit
            } == point;
        // Maintenance after it: one slice and no other call; a second idle step after the
        // debt is cleared calls nothing.
        let slice = *idle
            == Counts {
                maintains: 1,
                ..none
            }
            && *clear == none;
        // A window of e = 136 entering rows, exactly: one head get, two seeks and 2e
        // returned entries, inside the LLP's 8 + 3e seeks and 10 + 4e entries.
        let window = *read
            == Counts {
                gets: 1,
                ranges: 2,
                entries: 2 * 136,
                ..none
            };
        // A reopen inside a launch: one open at the same epoch, one durability question and
        // the origin's open, one metadata gather; nothing written.
        let reopened = *reopen
            == Counts {
                opens: 1,
                durables: 1,
                gathers: 1,
                gathered: 3,
                ..none
            };
        for (holds, what) in [
            (created, "first launch"),
            (launched, "launch"),
            (one, "edit"),
            (slice, "maintenance"),
            (window, "read"),
            (reopened, "reopen"),
        ] {
            holds
                .then_some(())
                .ok_or(format!("the {what} exceeds its bound: {law:?}"))?;
        }
        Ok(())
    };
    within(&small)?;
    let large = law_at::<B>(sizes[1], mutation);
    within(&large)?;
    (small == large)
        .then_some(())
        .ok_or_else(|| format!("the work grows with the rows: {small:?} and {large:?}"))
}

#[test]
fn the_writers_work_is_bounded_and_equal_at_200_and_1600_rows() {
    law::<Lite>(SIZES, Mutation::None).unwrap();
    law::<Native>(SIZES, Mutation::None).unwrap();
}

/// Over fifty strict commits and 1 MB on a real store: hourly (`partition-writer-hourly`).
#[test]
#[ignore = "an 8,000-row fill on a real store: hourly"]
fn the_writers_work_is_bounded_and_equal_at_1000_and_8000_rows() {
    law::<Lite>(HOURLY, Mutation::None).unwrap();
}

#[test]
#[ignore = "an 8,000-row fill on a real store: hourly"]
fn the_writers_work_on_the_native_store_is_bounded_and_equal() {
    law::<Native>(HOURLY, Mutation::None).unwrap();
}

/// The mutation: a store whose commit reads the whole collection back.
#[test]
fn seeded_a_writer_that_reads_back_every_row() {
    for refused in [
        law::<Lite>(SIZES, Mutation::ReadsAll).unwrap_err(),
        law::<Native>(SIZES, Mutation::ReadsAll).unwrap_err(),
    ] {
        assert!(refused.starts_with("the first launch exceeds"), "{refused}");
    }
}

/// The mutation: a maintenance slice that also reads a key and the store's space.
#[test]
fn seeded_an_idle_step_that_reads() {
    for refused in [
        law::<Lite>(SIZES, Mutation::MaintainReads).unwrap_err(),
        law::<Native>(SIZES, Mutation::MaintainReads).unwrap_err(),
    ] {
        assert!(
            refused.starts_with("the maintenance exceeds its bound"),
            "{refused}"
        );
    }
}

/// The mutation: a window read that makes one seek more than it does today.
#[test]
fn seeded_a_window_read_with_an_extra_seek() {
    for refused in [
        law::<Lite>(SIZES, Mutation::ExtraSeek).unwrap_err(),
        law::<Native>(SIZES, Mutation::ExtraSeek).unwrap_err(),
    ] {
        assert!(
            refused.starts_with("the read exceeds its bound"),
            "{refused}"
        );
    }
}
