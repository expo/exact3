use crate::{
    counted::{Counted, Counts},
    durable::{audit_order, Fault, FaultStore},
    fixture::*,
    marks::{cut, mark, put},
};
use exact_collection::Engine;
use exact_collection_api::{ApplyReply, Coverage, Cut, DeltaEdit};
use exact_store_api::{Batch as Writes, Durability, Range, Refusal, Space, Store, StoreDirectory};
use exact_store_memory::Directories;
use std::{cell::Cell, path::Path, time::Instant};

fn accepted(reply: ApplyReply) {
    assert!(matches!(reply, ApplyReply::Accepted(_)), "{reply:?}");
}

fn hole_law(work: Counts) -> Result<(), &'static str> {
    if work.seeks > 5 || work.cut_reads > 2 || work.order_reads > 0 {
        return Err("standalone hole walked its span");
    }
    if work.primary_seeks > 0 || work.primary_bytes > 0 {
        return Err("standalone hole read a primary body");
    }
    let inner = work.submitted_bytes + 2 * work.submitted + 4;
    assert_eq!((work.submitted, work.commits, work.receipts), (5, 1, 0));
    assert!(inner <= 4096);
    Ok(())
}

fn slice_law(work: Counts) -> Result<(), &'static str> {
    if work.primary_seeks > 0 || work.primary_bytes > 0 {
        return Err("reclaim read a primary key or body");
    }
    let (r, c) = (work.order_reads, work.cut_reads);
    let bound = 5 + 3 * r + 4 * c;
    assert!(r + c <= 1_000);
    assert!(work.seeks <= bound && work.returned <= bound);
    assert!(work.submitted <= 2 * r + c + 2);
    assert_eq!(work.receipts, 0);
    Ok(())
}

fn control(n: u32, fault: Fault) -> Result<(), &'static str> {
    let map = Directories::default();
    let path = Path::new("marks-law");
    let store = || Counted::new(map.open(path, 1).unwrap());
    let mut engine = Engine::new(&SCHEMA, FaultStore::new(store())).unwrap();
    let mut head = 0;
    for base in (0..n).step_by(1_000) {
        head += 1;
        accepted(engine.source_grant(0).apply(&batch(
            head,
            (base..(base + 1_000).min(n)).map(|i| put(&i.to_string(), f64::from(i))),
        )));
    }
    for start in [25, 50, 75] {
        head += 1;
        accepted(engine.source_grant(0).apply(&batch(
            head,
            [mark(
                cut(&start.to_string(), f64::from(start)),
                cut(&(start + 8).to_string(), f64::from(start + 8)),
                Coverage::Loaded,
            )],
        )));
    }
    engine.store().inner().take();
    if matches!(fault, Fault::WalkHole) {
        engine.store().fault.set(Fault::WalkHole);
    }
    let start = Instant::now();
    accepted(engine.source_grant(0).apply(&batch(
        head + 1,
        [mark(Cut::Low, Cut::High, Coverage::Hole)],
    )));
    let work = engine.store().inner().take();
    println!(
        "{n} rows hole {:?}: seeks={}, cuts={}, entries={}, stored={}, inner={}",
        start.elapsed(),
        work.seeks,
        work.cut_reads,
        work.submitted,
        work.submitted_bytes,
        work.submitted_bytes + 2 * work.submitted + 4
    );
    hole_law(work)?;
    accepted(
        engine
            .source_grant(0)
            .apply(&batch(head + 2, [put("0", 0.0)])),
    );
    accepted(engine.source_grant(0).apply(&batch(
        head + 3,
        [
            mark(Cut::Low, Cut::High, Coverage::Hole),
            mark(cut("10", 10.0), cut("90", 90.0), Coverage::Hole),
        ],
    )));
    accepted(
        engine
            .source_grant(0)
            .apply(&batch(head + 4, [put("0", 0.0)])),
    );
    engine.store().inner().take();
    if matches!(fault, Fault::ReadRetiredPrimary) {
        engine.store().fault.set(fault);
    }
    let start = Instant::now();
    let more = engine.reclaim().unwrap();
    let first = engine.store().inner().take();
    slice_law(first)?;
    println!(
        "{n} rows first reclaim {:?}: seeks={}, rows={}, cuts={}, submitted={}",
        start.elapsed(),
        first.seeks,
        first.order_reads,
        first.cut_reads,
        first.submitted
    );
    assert!(more);
    map.close(engine.into_store().into_inner().into_inner())
        .unwrap();
    let mut engine = Engine::new(&SCHEMA, FaultStore::new(store())).unwrap();
    let open = engine.store().inner().take();
    // One layout read and one job range per collection, plus each source head.
    assert_eq!(
        open.seeks,
        2 * SCHEMA.collections.len() + SCHEMA.sources.len()
    );
    assert_eq!(open.job_reads, 3);
    let start = Instant::now();
    let mut remaining = n - 1 - first.order_reads as u32;
    let mut slices = 1;
    loop {
        let more = engine.reclaim().unwrap();
        let work = engine.store().inner().take();
        slice_law(work)?;
        remaining -= work.order_reads as u32;
        slices += 1;
        if !more {
            break;
        }
        assert!(slices <= n / 990 + 8, "reclaim made no bounded progress");
    }
    assert_eq!(remaining, 0);
    assert_eq!(engine.resume(CHAT).unwrap().head, head + 4);
    assert_eq!(
        engine.lookup(MESSAGES, &key("0")).unwrap(),
        Some(message("0", 0.0))
    );
    audit_order(&SCHEMA, engine.store()).unwrap();
    println!(
        "{n} rows reclaimed in {slices} slices including a reopen, {:?} to rest",
        start.elapsed()
    );
    Ok(())
}

#[test]
fn bounded_marks_and_reclaim() {
    for n in [1_000, 8_000] {
        control(n, Fault::None).unwrap();
        at_allowance(n, false).unwrap();
    }
}

#[test]
#[ignore = "hourly coverage and reclaim workloads"]
fn large_marks_and_reclaim() {
    for n in [64_000, 512_000] {
        control(n, Fault::None).unwrap();
        at_allowance(n, false).unwrap();
    }
}

#[test]
fn seeded_work_walks_hole_or_reads_retired_body() {
    for (fault, expected) in [
        (Fault::WalkHole, "standalone hole walked its span"),
        (
            Fault::ReadRetiredPrimary,
            "reclaim read a primary key or body",
        ),
    ] {
        let refused = control(1_000, fault).unwrap_err();
        assert_eq!(refused, expected);
        println!("{refused}");
    }
}

#[derive(Default)]
struct Allowance {
    fixed: Cell<bool>,
    cursor_on_every_batch: bool,
    refused: Cell<usize>,
    delete_parts: Cell<usize>,
    largest: Cell<usize>,
    freed: Cell<usize>,
}

struct Limited<'a, S>(&'a Allowance, S);

impl<S: Store> Store for Limited<'_, S> {
    fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>, Refusal> {
        self.1.get(key)
    }

    fn get_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<Vec<u8>>>, Refusal> {
        self.1.get_many(keys)
    }

    fn range(
        &self,
        range: Range<'_>,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), Refusal> {
        self.1.range(range, visit)
    }

    fn commit(&mut self, batch: &Writes, mode: Durability) -> Result<(), Refusal> {
        let allowance = self.0;
        if !allowance.fixed.get() {
            return self.1.commit(batch, mode);
        }
        let bytes = 32
            + batch
                .entries()
                .map(|(key, value)| 6 + key.len() + value.map_or(0, <[u8]>::len))
                .sum::<usize>();
        let mixed = batch.entries().any(|(_, value)| value.is_some());
        if bytes > 4096
            || (mixed && allowance.freed.get() < 128)
            || (allowance.cursor_on_every_batch && !mixed && bytes > 32)
        {
            allowance.refused.set(allowance.refused.get() + 1);
            return Err(Refusal::Full);
        }
        self.1.commit(batch, mode)?;
        if !mixed && bytes > 32 {
            allowance.delete_parts.set(allowance.delete_parts.get() + 1);
            allowance.largest.set(allowance.largest.get().max(bytes));
            allowance.freed.set(
                allowance.freed.get()
                    + batch
                        .entries()
                        .filter(|(key, _)| key.get(6) == Some(&1))
                        .count(),
            );
        }
        Ok(())
    }

    fn maintain(&mut self) -> Result<bool, Refusal> {
        self.1.maintain()
    }

    fn space(&self) -> Result<Space, Refusal> {
        self.1.space()
    }
}

fn at_allowance(n: u32, cursor_on_every_batch: bool) -> Result<(), &'static str> {
    let map = Directories::default();
    let path = Path::new("reclaim-full");
    let allowance = Allowance {
        cursor_on_every_batch,
        ..Allowance::default()
    };
    let open = || {
        Engine::new(
            &SCHEMA,
            Counted::new(Limited(&allowance, map.open(path, 1).unwrap())),
        )
        .unwrap()
    };
    let mut engine = open();
    let mut head = 0;
    for base in (0..n).step_by(1_000) {
        head += 1;
        accepted(engine.source_grant(0).apply(&batch(
            head,
            (base..(base + 1_000).min(n)).map(|i| put(&i.to_string(), f64::from(i))),
        )));
    }
    accepted(engine.source_grant(0).apply(&batch(
        head + 1,
        [mark(Cut::Low, cut("256", 256.0), Coverage::Hole)],
    )));
    accepted(
        engine
            .source_grant(0)
            .apply(&batch(head + 2, [put("0", 0.0)])),
    );
    allowance.fixed.set(true);
    engine.store().take();
    let start = Instant::now();
    if engine.reclaim() != Ok(true) || allowance.delete_parts.get() != 1 {
        return Err("full store made no bounded delete-only progress");
    }
    map.close(engine.into_store().into_inner().1).unwrap();
    let mut engine = open();
    assert_eq!(engine.store().take().job_reads, 1);
    for i in 0..32 {
        let more = engine
            .reclaim()
            .map_err(|_| "full store made no bounded delete-only progress")?;
        let work = engine.store().take();
        let (r, c) = (work.order_reads, work.cut_reads);
        assert!(r + c <= 1_000 && work.seeks <= 5 + 3 * r + 4 * c);
        assert_eq!(
            (work.primary_seeks, work.primary_bytes, work.receipts),
            (0, 0, 0)
        );
        assert!(work.commits <= 3);
        if !more {
            break;
        }
        assert!(i < 31, "reclaim at allowance must finish in 32 calls");
    }
    assert_eq!(
        engine.lookup(MESSAGES, &key("0")).unwrap(),
        Some(message("0", 0.0))
    );
    assert_eq!(engine.lookup(MESSAGES, &key("255")).unwrap(), None);
    assert!(!engine.reclaim().unwrap());
    assert_eq!(engine.resume(CHAT).unwrap().head, head + 2);
    accepted(engine.source_grant(0).apply(&batch(
        head + 3,
        [delta(DeltaEdit::Put(message("after", 900.0)))],
    )));
    audit_order(&SCHEMA, engine.store()).unwrap();
    assert!(allowance.refused.get() > 0 && allowance.delete_parts.get() <= 256);
    println!(
        "{n} at allowance: {} Full, {} delete-only parts, largest {} bytes, {:?}",
        allowance.refused.get(),
        allowance.delete_parts.get(),
        allowance.largest.get(),
        start.elapsed()
    );
    Ok(())
}

#[test]
fn seeded_cursor_put_stalls_full_store() {
    let refusal = at_allowance(1_000, true).unwrap_err();
    assert_eq!(refusal, "full store made no bounded delete-only progress");
    println!("{refusal}");
}

fn reopen_at_each_cursor<S: Store>(
    open: impl Fn() -> S,
    close: impl Fn(S),
    position: usize,
    fault: Fault,
) -> Result<(), &'static str> {
    let allowance = Allowance::default();
    let open = || FaultStore::new(Limited(&allowance, open()));
    let mut engine = Engine::new(&SCHEMA, open()).unwrap();
    let ids: Vec<_> = (0..8).map(|i| format!("{i}{}", "x".repeat(950))).collect();
    accepted(engine.source_grant(0).apply(&batch(
        1,
        ids.iter().enumerate().map(|(i, id)| put(id, i as f64)),
    )));
    accepted(engine.source_grant(0).apply(&batch(
        2,
        [mark(cut("interior", 5.5), Cut::High, Coverage::Loaded)],
    )));
    accepted(
        engine
            .source_grant(0)
            .apply(&batch(3, [mark(Cut::Low, Cut::High, Coverage::Hole)])),
    );
    accepted(
        engine
            .source_grant(0)
            .apply(&batch(4, [put("refill", 4.5)])),
    );
    allowance.fixed.set(true);
    let mut owed = true;
    for _ in 0..position {
        assert!(owed, "the fixture must reach each saved cursor");
        owed = engine.reclaim().unwrap();
    }
    assert_eq!(allowance.delete_parts.get(), position);
    close(engine.into_store().into_inner().1);

    let store = open();
    store.fault.set(fault);
    let mut engine = Engine::new(&SCHEMA, store).unwrap();
    for step in 0..16 {
        if ids
            .iter()
            .any(|id| engine.lookup(MESSAGES, &key(id)).unwrap().is_some())
        {
            return Err("reopen revealed a detached row");
        }
        assert_eq!(
            engine.lookup(MESSAGES, &key("refill")).unwrap(),
            Some(message("refill", 4.5))
        );
        assert_eq!(engine.resume(CHAT).unwrap().head, 4);
        audit_order(&SCHEMA, engine.store()).unwrap();
        if !engine.reclaim().unwrap() {
            close(engine.into_store().into_inner().1);
            return Ok(());
        }
        assert!(step < 15, "reopened job must finish");
    }
    unreachable!("bounded loop returns or refuses")
}

#[test]
fn seeded_reopen_without_overlay_and_every_delete_only_cursor() {
    for position in 0..=4 {
        let map = Directories::default();
        let path = Path::new("cursor-map");
        reopen_at_each_cursor(
            || map.open(path, 1).unwrap(),
            |store| map.close(store).unwrap(),
            position,
            Fault::None,
        )
        .unwrap();
        #[cfg(not(target_arch = "wasm32"))]
        {
            use exact_store_sqlite::SqliteDirectory;
            let directory = tempfile::tempdir().unwrap();
            reopen_at_each_cursor(
                || SqliteDirectory::open_exclusive(directory.path(), 1).unwrap(),
                |store| SqliteDirectory.close(store).unwrap(),
                position,
                Fault::None,
            )
            .unwrap();
        }
    }
    let map = Directories::default();
    let path = Path::new("cursor-seed");
    let refusal = reopen_at_each_cursor(
        || map.open(path, 1).unwrap(),
        |store| map.close(store).unwrap(),
        1,
        Fault::SkipOpenJob,
    )
    .unwrap_err();
    assert_eq!(refusal, "reopen revealed a detached row");
    println!("{refusal}");
}
