use crate::{
    counted::{Counted, Counts},
    durable::{Fault, FaultStore},
    fixture::{self, CHAT, MESSAGES, SCHEMA},
};
use exact_collection::Engine;
use exact_collection_api as port;
use exact_store_api::StoreDirectory;
use exact_store_memory::Directories;
use std::{path::Path, time::Instant};

fn prepared() -> Engine<'static, FaultStore<Counted<exact_store_memory::Memory>>> {
    let directories = Directories::default();
    let store = directories.open(Path::new("point-work"), 1).unwrap();
    Engine::new(&SCHEMA, FaultStore::new(Counted::new(store))).unwrap()
}

fn spend(before: Counts, after: Counts) -> (usize, usize, usize, usize, usize) {
    (
        after.seeks - before.seeks,
        after.returned - before.returned,
        after.submitted - before.submitted,
        after.order_submitted - before.order_submitted,
        after.maintenance - before.maintenance,
    )
}

fn measure<T>(
    engine: &mut Engine<'static, FaultStore<Counted<exact_store_memory::Memory>>>,
    n: u32,
    label: &str,
    operation: impl FnOnce(&mut Engine<'static, FaultStore<Counted<exact_store_memory::Memory>>>) -> T,
) -> (T, (usize, usize, usize, usize, usize)) {
    let before = engine.store().inner().counts();
    let start = Instant::now();
    let reply = operation(engine);
    let counts = spend(before, engine.store().inner().counts());
    println!(
        "{n} rows, {label} in {:?}: seeks={}, returned={}, submitted={}, order={}, maintenance={}",
        start.elapsed(),
        counts.0,
        counts.1,
        counts.2,
        counts.3,
        counts.4
    );
    (reply, counts)
}

fn put(id: &str, order: f64) -> port::Delta {
    fixture::delta(port::DeltaEdit::Put(fixture::message(id, order)))
}

fn accepted(reply: port::ApplyReply) -> port::Counts {
    let port::ApplyReply::Accepted(ack) = reply else {
        panic!("{reply:?}")
    };
    ack.counts
}

#[test]
fn plain_apply_store_call_counts() {
    for retained in [8, 64] {
        let directories = Directories::default();
        let store = directories.open(Path::new("plain-apply"), 1).unwrap();
        let mut engine = Engine::new(&SCHEMA, Counted::new(store)).unwrap();
        assert_eq!(engine.store().take().open_answers, 1);
        let fill = fixture::batch(1, (0..retained).map(|n| put(&n.to_string(), f64::from(n))));
        assert_eq!(
            accepted(engine.source_grant(0).apply(&fill)).inserted,
            retained
        );
        engine.store().take();

        let edit = fixture::batch(2, [put("new", 0.0)]);
        assert_eq!(accepted(engine.source_grant(0).apply(&edit)).inserted, 1);
        let counts = engine.store().take();
        let calls = [
            counts.gets,
            counts.gathers,
            counts.ranges,
            counts.commits,
            counts.maintenance,
            counts.space,
            counts.open_answers,
        ];
        println!("{retained} retained rows: plain apply store calls {calls:?}");
        assert_eq!(calls, [1, 1, 1, 1, 0, 0, 0]);
    }
}

fn check_work(n: u32, fault: Fault) -> Result<(), &'static str> {
    use port::DeltaEdit::*;
    let mut engine = prepared();
    let chunk_size = 1_000;
    let mut seq = 0;
    for base in (0..n).step_by(chunk_size) {
        seq += 1;
        let input = fixture::batch(
            seq,
            (base..n.min(base + chunk_size as u32)).map(|i| put(&i.to_string(), f64::from(i))),
        );
        assert_eq!(
            accepted(engine.source_grant(0).apply(&input)).inserted,
            n.min(base + chunk_size as u32) - base
        );
    }
    while engine.maintain().unwrap() {}

    let (resumed, resume) = measure(&mut engine, n, "resume", |engine| engine.resume(CHAT));
    assert_eq!(resumed.unwrap().head, seq);
    assert!(resume.0 <= 2 && resume.1 <= 2);
    assert_eq!((resume.2, resume.3, resume.4), (0, 0, 0));
    for (key, expected) in [("0", Some(fixture::message("0", 0.0))), ("absent", None)] {
        let (row, lookup) = measure(&mut engine, n, "lookup", |engine| {
            engine.lookup(MESSAGES, &fixture::key(key))
        });
        assert_eq!(row.unwrap(), expected);
        assert_eq!(
            lookup.0,
            if expected.is_some() { 2 } else { 1 },
            "lookup uses one primary and a covering predecessor for a row"
        );
        assert!(lookup.1 <= 1);
        assert_eq!((lookup.2, lookup.3, lookup.4), (0, 0, 0));
    }

    let mut body = fixture::message("0", 0.0);
    body.fields[4] = port::Value::Text("different length\0".into());
    let body_edit = fixture::batch(seq + 1, [fixture::delta(Put(body))]);
    engine.store().fault.set(fault);
    let (reply, work) = measure(&mut engine, n, "same-position edit", |engine| {
        engine.source_grant(0).apply(&body_edit)
    });
    if work.3 != 0 {
        return Err("same-position edit submitted an order entry");
    }
    check_apply(work, body_edit.deltas.len())?;
    assert_eq!(accepted(reply).edited, 1);

    let mut mixed = fixture::batch(
        seq + 2,
        [
            put("0", 9.0),
            put("new", 1.0),
            put("new", 1.0),
            fixture::delta(Remove(fixture::key("0"))),
            fixture::delta(Remove(fixture::key("absent"))),
        ],
    );
    mixed.state = port::SourceState::Advance(port::Advance {
        expected: vec![],
        next: vec![0, 255],
    });
    let (reply, work) = measure(&mut engine, n, "mixed apply", |engine| {
        engine.source_grant(0).apply(&mixed)
    });
    check_apply(work, mixed.deltas.len())?;
    assert_eq!(
        accepted(reply),
        port::Counts {
            inserted: 1,
            edited: 0,
            moved: 1,
            identical: 1,
            absent: 1,
            removed: 1,
        }
    );
    let (more, idle) = measure(&mut engine, n, "rest", |engine| engine.maintain().unwrap());
    assert!(!more);
    assert_eq!(idle, (0, 0, 0, 0, 1));
    Ok(())
}

fn check_apply(work: (usize, usize, usize, usize, usize), d: usize) -> Result<(), &'static str> {
    if work.1 > 4 + 8 * d {
        return Err("point edit returned entries beyond 4+8d");
    }
    if work.0 > 4 + 6 * d {
        return Err("point edit made seeks beyond 4+6d");
    }
    if work.2 > 2 + 3 * d {
        return Err("point edit submitted entries beyond 2+3d");
    }
    assert!(
        work.4 <= 1,
        "map store is idle after a single maintenance slice"
    );
    Ok(())
}

#[test]
fn point_work_tracks_inputs_at_two_sizes() {
    for n in [1_000, 8_000] {
        check_work(n, Fault::None).unwrap();
    }
}

#[test]
#[ignore = "hourly point workload"]
fn large_point_work() {
    for n in [64_000, 512_000] {
        check_work(n, Fault::None).unwrap();
    }
}

#[test]
fn seeded_prefix_scan_breaks_point_work_bound() {
    for n in [1_000, 8_000] {
        let refusal = check_work(n, Fault::ScanPrimary).unwrap_err();
        assert_eq!(refusal, "point edit returned entries beyond 4+8d");
        println!("{refusal}");
    }
}

#[test]
fn seeded_body_edit_rewrites_order_entry() {
    let refusal = check_work(1_000, Fault::RewriteOrder).unwrap_err();
    assert_eq!(refusal, "same-position edit submitted an order entry");
    println!("{refusal}");
}

#[cfg(not(target_arch = "wasm32"))]
fn native_maintenance(fault: Fault, explicit_idle: bool) -> Result<(), &'static str> {
    use exact_store_sqlite::SqliteDirectory;
    let dir = tempfile::tempdir().unwrap();
    let sqlite = SqliteDirectory::open_exclusive(dir.path(), 1).unwrap();
    let mut engine = Engine::new(&SCHEMA, FaultStore::new(Counted::new(sqlite))).unwrap();
    let mut row = fixture::message("crossing", 0.0);
    row.fields[4] = port::Value::Text("x".repeat(2 * 1024 * 1024));
    let crossing = fixture::batch(1, [fixture::delta(port::DeltaEdit::Put(row))]);
    accepted(engine.source_grant(0).apply(&crossing));

    let wal = dir.path().join("store.sqlite-wal");
    let physical_size = || std::fs::metadata(&wal).unwrap().len();
    // Read the page size from the WAL header. Native admission truncates only
    // above 256 frames, each with a 24-byte frame header.
    use std::io::Read;
    let mut header = [0; 12];
    std::fs::File::open(&wal)
        .unwrap()
        .read_exact(&mut header)
        .unwrap();
    let page = u32::from_be_bytes(header[8..12].try_into().unwrap());
    let limit = 32 + 256 * (u64::from(page) + 24);
    let before = physical_size();
    assert!(before > limit);
    engine.store().fault.set(fault);
    let start = Instant::now();
    if explicit_idle {
        while engine.maintain().unwrap() {}
        if physical_size() > limit {
            return Err("WAL still exceeds admission threshold after idle maintenance");
        }
    }
    let after_idle = physical_size();
    let tiny = fixture::batch(2, [put("tiny", 1.0)]);
    accepted(engine.source_grant(0).apply(&tiny));
    let after = physical_size();
    if explicit_idle {
        assert_eq!(engine.store().inner().counts().maintenance, 1);
        let admission_checkpoints = usize::from(after_idle > limit);
        assert_eq!(admission_checkpoints, 0);
        assert!(after > 0 && after <= limit);
        println!(
            "SQLite WAL: {before} crossing, {after_idle} idle, {after} next apply; {admission_checkpoints} admission checkpoints in {:?}",
            start.elapsed()
        );
    } else {
        assert_eq!(engine.store().inner().counts().maintenance, 0);
        assert!(after >= before);
        let mut bulk = fixture::message("bulk", 2.0);
        bulk.fields[4] = port::Value::Text("x".repeat(96 * 1024));
        let bulk = fixture::batch(3, [fixture::delta(port::DeltaEdit::Put(bulk))]);
        assert_eq!(
            engine.source_grant(0).apply(&bulk),
            port::ApplyReply::Refused(port::Refusal::Busy)
        );
        assert_eq!(physical_size(), after);
        assert_eq!(engine.resume(CHAT).unwrap().head, 2);
        assert_eq!(engine.store().inner().counts().maintenance, 0);
        while engine.maintain().unwrap() {}
        assert_eq!(accepted(engine.source_grant(0).apply(&bulk)).inserted, 1);
    }
    SqliteDirectory
        .close(engine.into_store().into_inner().into_inner())
        .unwrap();
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn native_engine_maintains_before_small_apply() {
    native_maintenance(Fault::None, true).unwrap();
    native_maintenance(Fault::None, false).unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn seeded_idle_maintenance_leaves_long_wal() {
    let refusal = native_maintenance(Fault::SkipMaintenance, true).unwrap_err();
    assert_eq!(
        refusal,
        "WAL still exceeds admission threshold after idle maintenance"
    );
    println!("{refusal}");
}
