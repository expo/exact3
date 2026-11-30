use super::{Engine, Prepared};
use exact_collection_api::*;
use exact_store_api::{Store, StoreDirectory};
use exact_store_sqlite::SqliteDirectory;

#[path = "fixture.rs"]
#[allow(dead_code)]
mod fixture;

#[path = "counted.rs"]
#[allow(dead_code)]
mod counted;

#[test]
fn rebuilt_engine_owes_maintenance_and_drain_clears_it() {
    use counted::Counted;
    use fixture::SCHEMA;
    use std::path::Path;

    let dirs = exact_store_memory::Directories::default();
    let path = Path::new("rebuild-maintenance");
    let mut engine = Engine::new(&SCHEMA, Counted::new(dirs.open(path, 1).unwrap())).unwrap();
    while engine.maintain().unwrap() {}
    dirs.close(engine.into_store().into_inner()).unwrap();

    let mut engine = Engine::new(&SCHEMA, Counted::new(dirs.open(path, 2).unwrap())).unwrap();
    assert!(!engine.maintain().unwrap());
    assert_eq!(engine.store().take().maintenance, 1);
    assert!(!engine.maintain().unwrap());
    assert_eq!(engine.store().take().maintenance, 0);
    dirs.close(engine.into_store().into_inner()).unwrap();

    let mut engine = Engine::new(&SCHEMA, Counted::new(dirs.open(path, 3).unwrap())).unwrap();
    engine.drain_store().unwrap();
    assert_eq!(engine.store().take().maintenance, 1);
    assert!(!engine.maintain().unwrap());
    assert_eq!(engine.store().take().maintenance, 0);
}

#[test]
fn abandoning_a_prepared_successor_preserves_every_record() {
    use fixture::*;
    let dir = tempfile::tempdir().unwrap();
    let open = || SqliteDirectory::open_exclusive(dir.path(), 1).unwrap();
    let mut engine = Engine::new(&SCHEMA, open()).unwrap();
    let initial = batch(
        1,
        [
            delta(DeltaEdit::Put(message("existing", 0.0))),
            delta(DeltaEdit::Put(message("move", 0.0))),
        ],
    );
    assert!(matches!(
        engine.source_grant(0).apply(&initial),
        ApplyReply::Accepted(_)
    ));
    let mut input = batch(
        2,
        [
            delta(DeltaEdit::Remove(key("existing"))),
            delta(DeltaEdit::Put(message("move", 1.0))),
            delta(DeltaEdit::Put(message("new", 0.0))),
        ],
    );
    input.state = SourceState::Advance(Advance {
        expected: vec![],
        next: vec![0, 255],
    });
    let read = |store: &exact_store_sqlite::Sqlite| {
        use exact_store_api::{Bound, Range};
        let mut entries = Vec::new();
        store
            .range(
                Range {
                    lo: Bound::Unbounded,
                    hi: Bound::Unbounded,
                    limit: usize::MAX,
                    reverse: false,
                },
                &mut |k, v| {
                    entries.push((k.to_vec(), v.to_vec()));
                    true
                },
            )
            .unwrap();
        entries
    };
    let before = read(engine.store());
    let Prepared::Commit(staged, _, _, _) =
        engine.prepare(0, &input, None, false, |_| Ok(())).unwrap()
    else {
        panic!("successor was not prepared")
    };
    assert_eq!(staged.entries().count(), 9);
    drop(staged);
    SqliteDirectory.close(engine.into_store()).unwrap();
    let mut engine = Engine::new(&SCHEMA, open()).unwrap();
    assert_eq!(read(engine.store()), before);
    input.deltas.clear();
    assert!(matches!(
        engine.source_grant(0).apply(&input),
        ApplyReply::Accepted(_)
    ));
    assert_eq!(
        engine.resume(CHAT).unwrap(),
        Resume {
            head: 2,
            tokens: vec![0, 255],
            durable: true,
        }
    );
    assert_eq!(engine.lookup(MESSAGES, &key("new")).unwrap(), None);
    SqliteDirectory.close(engine.into_store()).unwrap();
}

#[test]
fn abandoning_prepared_marks_preserves_coverage_jobs_and_counter() {
    use fixture::*;
    let dir = tempfile::tempdir().unwrap();
    let open = || SqliteDirectory::open_exclusive(dir.path(), 1).unwrap();
    let mut engine = Engine::new(&SCHEMA, open()).unwrap();
    let row = message("existing", 0.0);
    assert!(matches!(
        engine
            .source_grant(0)
            .apply(&batch(1, [delta(DeltaEdit::Put(row.clone()))])),
        ApplyReply::Accepted(_)
    ));
    let hole = delta(DeltaEdit::Mark(Mark {
        span: all(),
        coverage: Coverage::Hole,
    }));
    let input = batch(2, [hole.clone(), hole]);
    let Prepared::Commit(staged, _, jobs, _) =
        engine.prepare(0, &input, None, false, |_| Ok(())).unwrap()
    else {
        panic!("mark successor was not prepared");
    };
    assert_eq!(staged.entries().count(), 8);
    assert_eq!(jobs[&MESSAGES].len(), 2);
    drop(staged);
    drop(jobs);
    assert!(engine.jobs.is_empty());
    assert_eq!(
        engine.lookup(MESSAGES, &key("existing")).unwrap(),
        Some(row.clone())
    );
    SqliteDirectory.close(engine.into_store()).unwrap();
    let mut engine = Engine::new(&SCHEMA, open()).unwrap();
    assert!(engine.jobs.is_empty());
    assert_eq!(engine.resume(CHAT).unwrap().head, 1);
    assert_eq!(
        engine.lookup(MESSAGES, &key("existing")).unwrap(),
        Some(row)
    );
    assert!(matches!(
        engine.source_grant(0).apply(&input),
        ApplyReply::Accepted(_)
    ));
    assert_eq!(
        engine.jobs[&MESSAGES].keys().copied().collect::<Vec<_>>(),
        [1, 2]
    );
}

#[test]
fn abandoning_a_prepared_page_preserves_tickets_remove_stamps_and_rows() {
    use fixture::*;
    let dir = tempfile::tempdir().unwrap();
    let mut engine = Engine::new(
        &SCHEMA,
        SqliteDirectory::open_exclusive(dir.path(), 1).unwrap(),
    )
    .unwrap();
    let ticket = engine.source_grant(1).begin_page(MESSAGES, all()).unwrap();
    let absent = |id| delta(DeltaEdit::Remove(key(id)));
    assert!(matches!(
        engine
            .source_grant(0)
            .apply(&batch(1, [absent("committed")])),
        ApplyReply::Accepted(_)
    ));
    let fill = delta(DeltaEdit::Replace(Page {
        ticket,
        served_position: None,
        rows: vec![message("committed", 0.0), message("aborted", 1.0)],
    }));
    let input = batch(2, [absent("aborted"), fill.clone()]);
    let prepared = engine.prepare(1, &input, None, false, |_| Ok(())).unwrap();
    assert!(matches!(prepared, Prepared::Commit(..)));
    drop(prepared);
    assert_eq!(engine.resume(CHAT).unwrap().head, 1);
    assert_eq!(
        engine.coverage(MESSAGES, &all().prefix, &Cut::Low, false),
        Ok(Coverage::Hole)
    );
    assert_eq!(engine.lookup(MESSAGES, &key("aborted")).unwrap(), None);
    assert!(matches!(
        engine.source_grant(1).apply(&batch(2, [fill])),
        ApplyReply::Accepted(_)
    ));
    assert_eq!(engine.lookup(MESSAGES, &key("committed")).unwrap(), None);
    assert_eq!(
        engine.lookup(MESSAGES, &key("aborted")).unwrap(),
        Some(message("aborted", 1.0))
    );
}
