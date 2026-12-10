use super::{
    sync_data::{token, Case, GRANT},
    sync_reopen::{self, Archive, Ledger},
    sync_run::{accepted, capture, hole, reclaim, setup, Session},
    sync_store::SessionStore,
    sync_work::{self, Work},
};
use crate::{durable::Fault, fixture::*};
use exact_collection::{storage::state_key, Engine};
use exact_collection_api::{decode, encode, ApplyReply, Durability, Refusal};
use exact_store_api::{Batch, Operation, Store, StoreDirectory};
use exact_store_file_host::Directory;
use exact_store_sqlite::SqliteDirectory;

fn reopen<S: Store>(store: S, case: Case, ledger: &Ledger) -> (Session<S>, usize) {
    let engine = Engine::new(&SCHEMA, SessionStore::new(store)).unwrap();
    let cursor = sync_reopen::resume(&engine, ledger).unwrap();
    sync_reopen::verify(&engine, case, ledger);
    engine.store().take();
    (engine, cursor)
}

fn checkpoint(backend: &str, case: Case, path: &std::path::Path, stop: usize) {
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "sync_interrupt::first_sync_interrupted_writer",
            "--nocapture",
        ])
        .env(
            "EXACT_COLLECTION_FIRST_SYNC_STOP",
            format!("{backend},{},{stop}", case.rows),
        )
        .env("EXACT_COLLECTION_FIRST_SYNC_DIR", path)
        .status()
        .unwrap();
    assert_eq!(
        status.code(),
        Some(STOPPED),
        "{backend} stop {stop} exited with {status}"
    );
}

const STOPPED: i32 = 73;
const FIRST_RECLAIM_ROWS: usize = 998;

fn control(rows: usize) -> Case {
    Case {
        rows,
        mixed: false,
        scattered: rows == 8_000,
        reverse: rows == 8_000,
    }
}

fn reference(case: Case, pages: usize) -> Ledger {
    let mut ledger = Ledger::default();
    for _ in 0..pages {
        let rows = case.next(ledger.cursor, case.rows / 12);
        if rows.is_empty() {
            break;
        }
        ledger.accept_page(rows);
    }
    ledger
}

fn abort_page<S: Store>(case: Case, store: S) {
    let mut engine = setup(store);
    let mut ledger = Ledger::default();
    let chunk = case.rows / 12;
    let first = case.next(0, chunk);
    let input = capture(
        &mut engine,
        case,
        &ledger,
        first.clone(),
        Durability::Relaxed,
        GRANT,
    );
    accepted(engine.source_grant(GRANT).apply(&input));
    ledger.accept_page(first);
    engine.store().take();

    let second = case.next(ledger.cursor, chunk);
    let input = capture(
        &mut engine,
        case,
        &ledger,
        second,
        Durability::Relaxed,
        GRANT,
    );
    engine
        .store()
        .fault(Fault::Refuse(exact_store_api::Refusal::Full));
    assert_eq!(
        engine.source_grant(GRANT).apply(&input),
        ApplyReply::Refused(Refusal::Full)
    );
    sync_reopen::resume(&engine, &ledger).unwrap();
    sync_reopen::verify(&engine, case, &ledger);
    engine.store().take();

    engine.store().interrupt_page_after(23);
    assert_eq!(
        engine.source_grant(GRANT).apply(&input),
        ApplyReply::Refused(Refusal::HostFailure)
    );
    let aborted = engine.store().take();
    assert_eq!((aborted.gathers, aborted.commits), (23, 0));
    assert_eq!(engine.resume(CHAT), Err(Refusal::LostAuthority));
    std::process::exit(STOPPED);
}

fn fill_to_stop<S: Store>(case: Case, store: S, after: usize, retry: &std::path::Path) {
    let mut ledger = reference(case, after);
    let (mut engine, mut cursor) = reopen(store, case, &ledger);
    let mut work = Work::default();
    let grant = GRANT + if after == 10 { 2 } else { 1 };
    if after == 10 {
        let repeated = decode(&SCHEMA, &std::fs::read(retry).unwrap()).unwrap();
        assert_eq!(
            engine.source_grant(grant).apply(&repeated),
            ApplyReply::Repeated(ledger.head)
        );
        let repeated = engine.store().take();
        assert_eq!(
            (repeated.seeks, repeated.order_reads, repeated.commits),
            (1, 0, 0)
        );
    }
    let mut page = after + 1;
    while cursor != case.rows {
        while engine.maintain().unwrap() {}
        let rows = case.next(cursor, case.rows / 12);
        let durability = if page.is_multiple_of(10) {
            Durability::Strict
        } else {
            Durability::Relaxed
        };
        let input = capture(&mut engine, case, &ledger, rows.clone(), durability, grant);
        engine.store().take();
        if page == 10 {
            std::fs::write(retry, encode(&SCHEMA, &input).unwrap()).unwrap();
            engine.store().fault(Fault::Unknown(true));
            assert_eq!(
                engine.source_grant(grant).apply(&input),
                ApplyReply::Refused(Refusal::HostFailure)
            );
            assert_eq!(engine.resume(CHAT), Err(Refusal::LostAuthority));
        } else {
            let ack = accepted(engine.source_grant(grant).apply(&input));
            assert_eq!(ack.counts.inserted as usize, rows.len());
        }
        let counts = engine.store().take();
        assert_eq!(counts.commits, 1);
        sync_work::page(&mut work, counts, rows.len()).unwrap();
        if page == 10 {
            std::process::exit(STOPPED);
        }
        ledger.accept_page(rows);
        cursor = ledger.cursor;
        page += 1;
    }
    assert_eq!(after, 10, "schedule did not reach the tenth batch");
    engine.store().barrier();
    engine.store().take();

    hole(&mut engine, &mut ledger, &mut work);
    assert!(reclaim(&mut engine, &mut ledger, &mut work));
    assert!(matches!(
        ledger.archive,
        Archive::Detached(FIRST_RECLAIM_ROWS)
    ));
    std::process::exit(STOPPED);
}

fn finish<S: Store>(case: Case, open: impl Fn() -> S) {
    // The first slice visits two coverage cuts at the low edge and then
    // 998 order positions before it persists its cursor.
    let mut ledger = reference(case, usize::MAX);
    ledger.head += 1;
    ledger.archive = Archive::Detached(FIRST_RECLAIM_ROWS);
    let (mut engine, cursor) = reopen(open(), case, &ledger);
    assert_eq!(cursor, case.rows);
    let mut work = Work::default();
    while reclaim(&mut engine, &mut ledger, &mut work) {}
    while engine.store().debt() {}
    assert!(!engine.reclaim().unwrap());
    drop(engine);
    let (_, cursor) = reopen(open(), case, &ledger);
    assert_eq!(cursor, case.rows);
}

#[test]
fn first_sync_interruptions() {
    for rows in [1_000, 8_000] {
        let case = control(rows);
        for backend in ["files", "sqlite"] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("store");
            for stop in [0, 1, 10] {
                checkpoint(backend, case, &path, stop);
            }
            if backend == "files" {
                let directory = Directory::default();
                finish(case, || directory.open(&path, 1).unwrap());
            } else {
                finish(case, || SqliteDirectory::open_exclusive(&path, 1).unwrap());
            }
            println!("{} {backend}: refused commit, aborted staging, lost strict reply and mid-reclaim process exits", case.label());
        }
    }
}

#[test]
fn first_sync_interrupted_writer() {
    let Ok(selection) = std::env::var("EXACT_COLLECTION_FIRST_SYNC_STOP") else {
        return;
    };
    let [backend, rows, stop]: [&str; 3] =
        selection.split(',').collect::<Vec<_>>().try_into().unwrap();
    let case = control(rows.parse().unwrap());
    let stop = stop.parse().unwrap();
    let path =
        std::path::PathBuf::from(std::env::var_os("EXACT_COLLECTION_FIRST_SYNC_DIR").unwrap());
    fn run(case: Case, store: impl Store, stop: usize, retry: &std::path::Path) {
        if stop == 0 {
            abort_page(case, store);
        } else {
            fill_to_stop(case, store, stop, retry);
        }
    }
    let retry = path.with_extension("retry");
    match backend {
        "files" => run(
            case,
            Directory::default().open(&path, 1).unwrap(),
            stop,
            &retry,
        ),
        "sqlite" => run(
            case,
            SqliteDirectory::open_exclusive(&path, 1).unwrap(),
            stop,
            &retry,
        ),
        _ => panic!("unknown interruption backend {backend}"),
    }
}

#[test]
fn seeded_first_sync_token_precedes_page() {
    let dir = tempfile::tempdir().unwrap();
    let open = || SqliteDirectory::open_exclusive(dir.path(), 1).unwrap();
    let mut engine = setup(open());
    let ledger = Ledger::default();
    let case = Case {
        rows: 1_000,
        mixed: false,
        scattered: false,
        reverse: false,
    };
    let input = capture(&mut engine, case, &ledger, 0..50, Durability::Strict, GRANT);
    engine.store().interrupt_page_after(23);
    assert_eq!(
        engine.source_grant(GRANT).apply(&input),
        ApplyReply::Refused(Refusal::HostFailure)
    );
    drop(engine);

    let mut store = open();
    store
        .commit(
            &Batch::new([Operation::Put(state_key(CHAT), token(50))]).unwrap(),
            exact_store_api::Durability::Strict,
        )
        .unwrap();
    drop(store);
    let engine = Engine::new(&SCHEMA, open()).unwrap();
    let error = sync_reopen::resume(&engine, &ledger).unwrap_err();
    assert!(error.starts_with("source head/token differs from committed pages:"));
    println!("{error}");
}
