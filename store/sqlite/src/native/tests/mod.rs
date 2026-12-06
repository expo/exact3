use super::*;
use exact_store_api::Operation;

mod exclusive;
mod format;
pub(super) mod opening;
mod range_cost;
#[path = "../../../../conformance/tests/file_host/store_kind/creation_sqlite.rs"]
mod store_kind_creation;

fn put(key: u8, value: Vec<u8>) -> Operation {
    Operation::Put(vec![key], value)
}

#[test]
fn seeded_foreign_and_future_formats_are_refused() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let path = dir.join(FILE);
    let unrelated = Connection::open(&path).unwrap();
    scalar::<String>(&unrelated, "PRAGMA journal_mode=WAL").unwrap();
    unrelated
        .execute_batch("CREATE TABLE other (data TEXT)")
        .unwrap();
    unrelated.close().unwrap();
    let foreign = fs::read(&path).unwrap();
    for bytes in [&[][..], b"unrecognized file", &foreign] {
        fs::write(&path, bytes).unwrap();
        assert_eq!(
            SqliteDirectory.open(dir, 1).err(),
            Some(Refusal::NotAByteStore)
        );
        assert_eq!(SqliteDirectory.destroy(dir), Err(Refusal::NotAByteStore));
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(fs::read(dir.join(LOCK)).unwrap(), b"");
        assert_eq!(fs::read_dir(dir).unwrap().count(), 2);
    }
    fs::remove_file(&path).unwrap();
    let orphan = dir.join("store.sqlite-wal");
    fs::write(&orphan, b"orphaned sidecar").unwrap();
    assert!(matches!(
        SqliteDirectory.open(dir, 1),
        Err(Refusal::CannotRecover(_))
    ));
    assert_eq!(fs::read(&orphan).unwrap(), b"orphaned sidecar");
    assert!(!path.exists());
    fs::remove_file(orphan).unwrap();

    let store = SqliteDirectory.open(dir, 1).unwrap();
    SqliteDirectory.close(store).unwrap();
    let db = Connection::open(&path).unwrap();
    db.pragma_update(None, "user_version", 3).unwrap();
    db.close().unwrap();
    let before = fs::read(&path).unwrap();
    assert_eq!(
        SqliteDirectory.open(dir, 1).err(),
        Some(Refusal::UnsupportedFormat { version: 3 })
    );
    assert_eq!(
        SqliteDirectory.destroy(dir),
        Err(Refusal::UnsupportedFormat { version: 3 })
    );
    assert_eq!(fs::read(&path).unwrap(), before);
    assert!(SIDECARS.into_iter().all(|name| !dir.join(name).exists()));

    fs::write(&path, &before[..74]).unwrap();
    let refusal = SqliteDirectory.open(dir, 1).err();
    assert!(matches!(refusal, Some(Refusal::CannotRecover(reason)) if reason.contains("header")));
    assert_eq!(fs::read(&path).unwrap(), before[..74]);
}

#[test]
fn seeded_sqlite_abort_rolls_back_every_change() {
    let temp = tempfile::tempdir().unwrap();
    let mut store = SqliteDirectory.open(temp.path(), 1).unwrap();
    let initial = Batch::new([put(1, vec![11])]).unwrap();
    store.commit(&initial, Durability::Strict).unwrap();
    let before = read_epoch(&store.db).unwrap();
    store
        .db
        .execute_batch(
            "CREATE TRIGGER refuse_second BEFORE INSERT ON kv WHEN new.k=X'02' BEGIN
         SELECT raise(ABORT,'forced abort'); END",
        )
        .unwrap();
    let batch = Batch::new([Operation::Delete(vec![1]), put(2, vec![22])]).unwrap();
    let error = store.commit(&batch, Durability::Strict);
    assert!(
        matches!(error, Err(Refusal::CannotRecover(ref why)) if why.contains("forced abort")),
        "{error:?}"
    );
    assert_eq!(read_epoch(&store.db).unwrap(), before);
    assert_eq!(
        store.get_many(&[&[1], &[2]]).unwrap(),
        [Some(vec![11]), None]
    );
    store
        .db
        .execute_batch("DROP TRIGGER refuse_second")
        .unwrap();
    SqliteDirectory.close(store).unwrap();
    let mut reopened = SqliteDirectory.open(temp.path(), 1).unwrap();
    assert_eq!(
        reopened.get_many(&[&[1], &[2]]).unwrap(),
        [Some(vec![11]), None]
    );
    reopened.commit(&batch, Durability::Strict).unwrap();
    assert_eq!(
        reopened.get_many(&[&[1], &[2]]).unwrap(),
        [None, Some(vec![22])]
    );
}

#[test]
fn seeded_full_store_refuses_the_whole_batch() {
    let temp = tempfile::tempdir().unwrap();
    let mut store = SqliteDirectory.open(temp.path(), 1).unwrap();
    assert_eq!(
        scalar::<i64>(&store.db, "PRAGMA max_page_count=3").unwrap(),
        3
    );
    let batch = Batch::new([put(1, vec![11]), put(2, vec![22; 512 * 1024])]).unwrap();
    assert_eq!(
        store.commit(&batch, Durability::Relaxed),
        Err(Refusal::Full)
    );
    assert_eq!(store.get_many(&[&[1], &[2]]).unwrap(), [None, None]);
    format::check_links(&store.db, 0);
    store
        .commit(
            &Batch::new([put(1, vec![11])]).unwrap(),
            Durability::Relaxed,
        )
        .unwrap();
    assert_eq!(store.get(&[1]).unwrap(), Some(vec![11]));
}

#[test]
fn strict_empty_commit_syncs_after_relaxed_writes() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut store = SqliteDirectory.open(dir, 1).unwrap();
    let reader = Connection::open(dir.join(FILE)).unwrap();
    let tx = reader.unchecked_transaction().unwrap();
    assert!(read(&tx, EPOCH_KEY).unwrap().is_some());
    for value in [11, 22] {
        let batch = Batch::new([put(1, vec![value])]).unwrap();
        store.commit(&batch, Durability::Relaxed).unwrap();
        assert_eq!(scalar::<i64>(&store.db, "PRAGMA synchronous").unwrap(), 1);
        let wal = dir.join("store.sqlite-wal");
        let relaxed_length = fs::metadata(&wal).unwrap().len();
        let relaxed_stamp = read_epoch(&store.db).unwrap().1;
        store.commit(&Batch::default(), Durability::Strict).unwrap();
        assert_eq!(scalar::<i64>(&store.db, "PRAGMA synchronous").unwrap(), 2);
        assert_ne!(read_epoch(&store.db).unwrap().1, relaxed_stamp);
        assert!(fs::metadata(&wal).unwrap().len() > relaxed_length);
    }
    assert_eq!(read(&tx, &[1]).unwrap(), None);
    tx.commit().unwrap();
    assert_eq!(read(&reader, &[1]).unwrap(), Some(vec![22]));
}

#[test]
fn a_range_keeps_one_committed_state_across_a_real_write() {
    for reverse in [false, true] {
        for limit in [1, 10] {
            let temp = tempfile::tempdir().unwrap();
            let dir = temp.path();
            let mut reader = SqliteDirectory::open_shared(dir, 1).unwrap();
            let before = [(1, vec![11]), (2, vec![22; 2048]), (3, vec![33; 2048])];
            reader
                .commit(
                    &Batch::new(before.iter().map(|(key, value)| put(*key, value.clone())))
                        .unwrap(),
                    Durability::Relaxed,
                )
                .unwrap();
            let mut writer = SqliteDirectory::open_shared(dir, 2).unwrap();
            let changes = Batch::new([
                Operation::Delete(vec![2]),
                put(3, vec![44; 2048]),
                put(4, vec![55; 2048]),
            ])
            .unwrap();
            let window = Range {
                lo: Bound::Unbounded,
                hi: Bound::Unbounded,
                reverse,
                limit,
            };
            let mut expected = before.to_vec();
            if reverse {
                expected.reverse();
            }
            let mut snapshot = Vec::new();
            reader
                .range(window, &mut |key, value| {
                    if snapshot.is_empty() {
                        writer.commit(&changes, Durability::Strict).unwrap();
                        assert_eq!(reader.get(&[2]), Ok(Some(vec![22; 2048])));
                        assert_eq!(
                            reader.get_many(&[&[2], &[3], &[4]]),
                            Ok(vec![Some(vec![22; 2048]), Some(vec![33; 2048]), None])
                        );
                        let mut nested = Vec::new();
                        reader
                            .range(
                                Range {
                                    limit: 10,
                                    ..window
                                },
                                &mut |key, value| {
                                    nested.push((key[0], value.to_vec()));
                                    true
                                },
                            )
                            .unwrap();
                        assert_eq!(nested, expected);
                        reader.space().unwrap();
                    }
                    snapshot.push((key[0], value.to_vec()));
                    limit != 1
                })
                .unwrap();
            assert_eq!(snapshot, expected[..limit.min(expected.len())]);
            assert_eq!(
                reader.get_many(&[&[1], &[2], &[3], &[4]]).unwrap(),
                [
                    Some(vec![11]),
                    None,
                    Some(vec![44; 2048]),
                    Some(vec![55; 2048])
                ]
            );
        }
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_sqlite_work_follows_requests_and_rows_visited() {
    use rusqlite::StatementStatus::{Sort, VmStep};
    use std::time::Instant;

    // A point lookup takes at most 40 VM steps. One range seek takes
    // at most 80, including the epoch row and exhaustion, plus 40 per row
    // visited. A small-only commit executes BEGIN, the epoch read and COMMIT,
    // plus one statement per entry, one stamp if strict and one PRAGMA on a mode change.
    // Every statement the connection runs is counted, so a PRAGMA set through
    // rusqlite's checked call, which looks the name up first in the build these
    // tests take, is over the bound by the lookup's two statements.
    const SCAN: &str = range_query!("+k ASC");
    for retained in [128_u32, 1024] {
        let temp = tempfile::tempdir().unwrap();
        let mut store = SqliteDirectory.open(temp.path(), 1).unwrap();
        let initial =
            Batch::new((0..retained).map(|id| Operation::Put(id.to_be_bytes().to_vec(), vec![1])))
                .unwrap();
        store.commit(&initial, Durability::Relaxed).unwrap();

        let steps = |db: &Connection, sql| {
            let statement = db.prepare_cached(sql).unwrap();
            let count = statement.get_status(VmStep);
            statement.reset_status(VmStep);
            count
        };
        let key = 0_u32.to_be_bytes();
        let other = 1_u32.to_be_bytes();
        steps(&store.db, GET);
        let started = Instant::now();
        assert_eq!(store.get(&key).unwrap(), Some(vec![1]));
        let get = steps(&store.db, GET);
        assert!(get <= 40, "point read took {get} VM steps");
        assert_eq!(
            store.get_many(&[&other, &key, &key]).unwrap(),
            [Some(vec![1]), Some(vec![1]), Some(vec![1])]
        );
        let many = steps(&store.db, GET);
        assert!(many <= 40 * 3, "gather took {many} VM steps");

        let mut ranges = Vec::new();
        let upper = retained.to_be_bytes();
        for reverse in [false, true] {
            for lo in [
                Bound::Unbounded,
                Bound::Included(&key[..]),
                Bound::Excluded(&key[..]),
            ] {
                for hi in [
                    Bound::Unbounded,
                    Bound::Included(&upper[..]),
                    Bound::Excluded(&upper[..]),
                ] {
                    let sql = RANGE_SQL[usize::from(reverse)];
                    for (limit, stop) in [(3, 3), (usize::MAX, 3), (1, 1)] {
                        let mut delivered = 0;
                        store
                            .range(
                                Range {
                                    lo,
                                    hi,
                                    limit,
                                    reverse,
                                },
                                &mut |_, _| {
                                    delivered += 1;
                                    delivered < stop
                                },
                            )
                            .unwrap();
                        let work = steps(&store.db, sql);
                        assert_eq!(delivered, stop);
                        assert!(work <= 80 + 40 * delivered, "range took {work} VM steps");
                        assert_eq!(store.db.prepare_cached(sql).unwrap().get_status(Sort), 0);
                        ranges.push(work);
                    }
                }
            }
        }
        let mut delivered = 0;
        visit_rows(
            &store.db,
            SCAN,
            Range {
                lo: Bound::Unbounded,
                hi: Bound::Unbounded,
                reverse: false,
                limit: 3,
            },
            &mut |key, value| {
                assert_eq!(key, (delivered as u32).to_be_bytes());
                assert_eq!(value, [1]);
                delivered += 1;
                true
            },
        )
        .unwrap();
        let scan = steps(&store.db, SCAN);
        assert_eq!(delivered, 3);
        assert!(
            scan > 80 + 40 * delivered,
            "the range law accepted {scan} VM steps"
        );

        let batch = Batch::new([
            Operation::Put(key.to_vec(), vec![7]),
            Operation::Delete(other.to_vec()),
        ])
        .unwrap();
        use std::sync::atomic::Ordering;

        type Commit = fn(&mut Sqlite, &Batch, Durability) -> Result<(), Refusal>;
        let [statements, lookups] = statement_counts(&mut store.db);
        let mut commits = Vec::new();
        for commit in [
            Sqlite::commit as Commit,
            |store, batch, mode| {
                let _: i64 = scalar(&store.db, "SELECT count(*) FROM kv")?;
                store.commit(batch, mode)
            },
            |store, batch, mode| {
                // A store that names its mode at every commit.
                let word = ["FULL", "NORMAL"][usize::from(mode == Durability::Relaxed)];
                let named = format!("PRAGMA synchronous={word}");
                store.db.execute_batch(&named).refusal()?;
                store.commit(batch, mode)
            },
            |store, batch, mode| {
                // A store that changes its mode through the binding's checked call.
                if store.durability != mode {
                    let word = ["FULL", "NORMAL"][usize::from(mode == Durability::Relaxed)];
                    store
                        .db
                        .pragma_update(None, "synchronous", word)
                        .refusal()?;
                    store.durability = mode;
                }
                store.commit(batch, mode)
            },
        ] {
            // The store is relaxed here: each mode is met at a change and at none.
            for mode in [Durability::Strict, Durability::Relaxed] {
                for changed in [1, 0] {
                    assert_eq!(usize::from(mode != store.durability), changed);
                    let bound = 3
                        + batch.entries().count()
                        + usize::from(mode == Durability::Strict)
                        + changed;
                    for sql in [KEY_GET, PUT, PUT_INLINE, DELETE] {
                        steps(&store.db, sql);
                    }
                    statements.store(0, Ordering::Relaxed);
                    lookups.store(0, Ordering::Relaxed);
                    let commit_start = Instant::now();
                    commit(&mut store, &batch, mode).unwrap();
                    let elapsed = commit_start.elapsed();
                    let count = statements.load(Ordering::Relaxed);
                    let looked = lookups.load(Ordering::Relaxed);
                    let synchronous: i64 = scalar(&store.db, "PRAGMA synchronous").unwrap();
                    assert_eq!(synchronous, 1 + i64::from(mode == Durability::Strict));
                    let row_steps: i32 = [KEY_GET, PUT, PUT_INLINE, DELETE]
                        .into_iter()
                        .map(|sql| steps(&store.db, sql))
                        .sum();
                    let row_bound = if mode == Durability::Strict { 80 } else { 40 };
                    assert!(row_steps <= row_bound + 70 * batch.entries().count() as i32);
                    commits.push((count, bound, looked, changed, row_steps, elapsed));
                }
            }
        }
        let [normal, seeded, naming, checked] = commits.as_chunks::<4>().0 else {
            panic!("four kinds of commit were run");
        };
        for (count, bound, looked, changed, ..) in normal {
            assert!(
                count <= bound && *looked == 0,
                "a commit with {changed} mode changes used {count} statements, limit {bound}, {looked} of them a PRAGMA name's lookup"
            );
        }
        for ((count, bound, ..), (named, limit, looked, ..)) in seeded.iter().zip(naming) {
            assert_eq!(
                *count,
                bound + 1,
                "commit count seed used {count} statements, limit {bound}"
            );
            assert_eq!(
                (*named, *looked),
                (limit + 1, 0),
                "mode naming seed used {named} statements, limit {limit}"
            );
        }
        for (count, bound, looked, changed, ..) in checked {
            assert_eq!(
                (*count, *looked),
                (bound + 2 * changed, 2 * changed),
                "a mode set through the checked call at {changed} mode changes used {count} statements, limit {bound}"
            );
        }
        let space = store.space().unwrap();
        assert!(space.disk > 0 && space.reclaimable <= space.disk);
        let low = ranges.iter().min().unwrap();
        let high = ranges.iter().max().unwrap();
        println!(
            "{retained} retained: get {get}, many {many}, {} ranges {low}–{high}, commits as (statements, limit, name lookups, mode changes, row steps, time) {commits:?}, rejected sort {scan}, {:?}",
            ranges.len(), started.elapsed()
        );
    }
}

#[test]
fn seeded_refusals_preserve_retry_and_host_failure() {
    for (code, expected) in [
        (rusqlite::ffi::SQLITE_BUSY, Refusal::Busy),
        (rusqlite::ffi::SQLITE_LOCKED, Refusal::Busy),
        (rusqlite::ffi::SQLITE_INTERRUPT, Refusal::Busy),
        (
            rusqlite::ffi::SQLITE_IOERR,
            Refusal::HostFailure("read failed".into()),
        ),
        (
            rusqlite::ffi::SQLITE_CORRUPT,
            Refusal::CannotRecover("read failed".into()),
        ),
    ] {
        assert_eq!(
            sqlite_refusal(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(code),
                Some("read failed".into()),
            )),
            expected
        );
    }
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("file");
    fs::write(&file, []).unwrap();
    assert!(matches!(
        SqliteDirectory.open(&file.join("store"), 1),
        Err(Refusal::HostFailure(_))
    ));
    assert_eq!(io_refusal(io::ErrorKind::StorageFull.into()), Refusal::Full);
    assert_eq!(
        io_refusal(io::ErrorKind::QuotaExceeded.into()),
        Refusal::Full
    );
    #[cfg(target_os = "linux")]
    {
        use std::io::Write;
        let error = OpenOptions::new()
            .write(true)
            .open("/dev/full")
            .unwrap()
            .write_all(&[1])
            .unwrap_err();
        assert_eq!(io_refusal(error), Refusal::Full);
    }
    if let Some(path) = std::env::var_os("EXACT_STORE_FULL_FILE") {
        use std::io::Write;
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .unwrap();
        let block = vec![0x5a; 256 * 1024];
        let error = (0..80)
            .try_for_each(|_| file.write_all(&block))
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::StorageFull);
        println!("a direct file write returned {}", error.kind());
        assert_eq!(io_refusal(error), Refusal::Full);
    }
}

#[test]
fn seeded_identity_is_in_the_first_hundred_bytes() {
    let temp = tempfile::tempdir().unwrap();
    let store = SqliteDirectory.open(temp.path(), 1).unwrap();
    SqliteDirectory.close(store).unwrap();
    let bytes = fs::read(temp.path().join(FILE)).unwrap();
    assert_eq!(&bytes[68..72], b"EXST");
    assert_eq!(&bytes[60..64], &2_u32.to_be_bytes());
}

#[test]
fn seeded_destroy_refuses_a_live_handle() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut store = SqliteDirectory.open(dir, 1).unwrap();
    let batch = Batch::new([put(1, vec![11])]).unwrap();
    store.commit(&batch, Durability::Strict).unwrap();
    assert_eq!(SqliteDirectory.destroy(dir), Err(Refusal::Busy));
    assert_eq!(store.get(&[1]), Ok(Some(vec![11])));
    SqliteDirectory.close(store).unwrap();
    fs::write(dir.join("unrelated"), b"keep").unwrap();
    SqliteDirectory.destroy(dir).unwrap();
    assert_eq!(fs::read(dir.join("unrelated")).unwrap(), b"keep");
    assert!([FILE]
        .into_iter()
        .chain(SIDECARS)
        .all(|name| !dir.join(name).exists()));
    let store = SqliteDirectory.open(dir, 0).unwrap();
    assert_eq!(store.get(&[1]), Ok(None));
    SqliteDirectory.close(store).unwrap();
}

#[test]
fn killed_writer_keeps_the_acknowledged_batches() {
    use rusqlite::trace::{TraceEvent, TraceEventCodes};
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Command, Stdio};

    const DIRECTORY: &str = "EXACT_STORE_CHILD_DIR";
    const RELAXED: &str = "EXACT_STORE_CHILD_RELAXED";
    const EXCLUSIVE: &str = "EXACT_STORE_CHILD_EXCLUSIVE";
    if let Some(dir) = std::env::var_os(DIRECTORY) {
        let exclusive = std::env::var_os(EXCLUSIVE).unwrap() == "yes";
        let mut store = exclusive::open_mode(exclusive, Path::new(&dir), 1).unwrap();
        if std::env::var_os(RELAXED).unwrap() == "yes" {
            for key in [1, 2] {
                store
                    .commit(
                        &Batch::new([put(key, vec![key])]).unwrap(),
                        Durability::Relaxed,
                    )
                    .unwrap();
            }
        }
        let batch = Batch::new([put(3, vec![33; 16 * 1024]), put(4, vec![])]).unwrap();
        store.commit(&batch, Durability::Strict).unwrap();
        println!("store-acknowledged");
        io::stdout().flush().unwrap();
        store.db.execute_batch("PRAGMA cache_size=8").unwrap();
        store
            .db
            .trace_v2(
                TraceEventCodes::SQLITE_TRACE_STMT,
                Some(|event: TraceEvent<'_>| {
                    if matches!(event, TraceEvent::Stmt(_, "COMMIT")) {
                        println!("store-before-commit");
                        io::stdout().flush().unwrap();
                        let mut byte = [0];
                        io::stdin().read_exact(&mut byte).unwrap();
                    }
                }),
            )
            .unwrap();
        let pending = Batch::new([
            put(3, vec![3]),
            put(4, vec![44; 16 * 1024]),
            put(5, vec![55; 512 * 1024]),
        ])
        .unwrap();
        store.commit(&pending, Durability::Strict).unwrap();
        panic!("writer was not killed");
    }
    for (relaxed, exclusive) in [(false, false), (true, false), (false, true), (true, true)] {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "native::tests::killed_writer_keeps_the_acknowledged_batches",
                "--nocapture",
            ])
            .env(DIRECTORY, dir)
            .env(RELAXED, if relaxed { "yes" } else { "no" })
            .env(EXCLUSIVE, if exclusive { "yes" } else { "no" })
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let acknowledged = lines.any(|line| line.unwrap() == "store-acknowledged");
        let interrupted = lines.any(|line| line.unwrap() == "store-before-commit");
        let wal_length = file_bytes(dir, WAL).unwrap();
        let refused = SqliteDirectory.destroy(dir);
        let exclusive_open = exclusive::open_mode(true, dir, 1).map(drop);
        let shared_open = exclusive.then(|| exclusive::open_mode(false, dir, 1).map(drop));
        let killed = child.kill();
        let status = child.wait().unwrap();
        assert!(acknowledged && interrupted);
        assert!(
            wal_length > 16 * (4096 + FRAME_HEADER),
            "uncommitted side pages reached the WAL"
        );
        assert_eq!(refused, Err(Refusal::Busy));
        assert_eq!(
            exclusive_open,
            Err(Refusal::Busy),
            "exclusive contender opened beside a child writer"
        );
        if let Some(shared_open) = shared_open {
            assert_eq!(
                shared_open,
                Err(Refusal::Busy),
                "shared contender opened beside an exclusive child writer"
            );
        }
        killed.unwrap();
        assert!(!status.success());
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            assert_eq!(status.signal(), Some(9));
        }
        assert!(file_bytes(dir, WAL).unwrap() > WAL_HEADER);
        let want = [
            relaxed.then(|| vec![1]),
            relaxed.then(|| vec![2]),
            Some(vec![33; 16 * 1024]),
            Some(vec![]),
            None,
        ];
        let mut store = exclusive::open_mode(true, dir, 1).unwrap();
        assert_eq!(
            store.get_many(&[&[1], &[2], &[3], &[4], &[5]]).unwrap(),
            want
        );
        assert!(!store.maintain().unwrap());
        SqliteDirectory.close(store).unwrap();
        let store = exclusive::open_mode(true, dir, 1).unwrap();
        assert_eq!(
            store.get_many(&[&[1], &[2], &[3], &[4], &[5]]).unwrap(),
            want
        );
        format::check_links(&store.db, 1);
        SqliteDirectory.close(store).unwrap();
        SqliteDirectory.destroy(dir).unwrap();
    }
}

#[test]
fn seeded_open_recovers_a_destroy_stopped_before_unlink() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut store = SqliteDirectory.open(dir, 2).unwrap();
    store
        .commit(&Batch::new([put(1, vec![11])]).unwrap(), Durability::Strict)
        .unwrap();
    SqliteDirectory.close(store).unwrap();
    let db = Connection::open(dir.join(FILE)).unwrap();
    assert_eq!(
        scalar::<String>(&db, "PRAGMA journal_mode=DELETE").unwrap(),
        "delete"
    );
    db.close().unwrap();

    assert_eq!(
        SqliteDirectory.open(dir, 1).err(),
        Some(Refusal::Superseded {
            requested: 1,
            recorded: 2
        })
    );
    let db = Connection::open(dir.join(FILE)).unwrap();
    assert_eq!(
        scalar::<String>(&db, "PRAGMA journal_mode").unwrap(),
        "delete"
    );
    db.close().unwrap();
    let store = SqliteDirectory.open(dir, 2).unwrap();
    assert_eq!(
        scalar::<String>(&store.db, "PRAGMA journal_mode").unwrap(),
        "wal"
    );
    assert_eq!(store.get(&[1]), Ok(Some(vec![11])));
    SqliteDirectory.close(store).unwrap();
}

#[cfg(debug_assertions)]
fn trace_count(
    db: &mut Connection,
    event: rusqlite::trace::TraceEventCodes,
    count: impl Fn(rusqlite::trace::TraceEvent<'_>) -> usize + Send + 'static,
) -> std::sync::Arc<std::sync::atomic::AtomicUsize> {
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };
    let total = Arc::new(AtomicUsize::new(0));
    let observed = total.clone();
    db.trace_v2(
        event,
        Some(move |event: rusqlite::trace::TraceEvent<'_>| {
            observed.fetch_add(count(event), Ordering::Relaxed);
        }),
    )
    .unwrap();
    total
}

/// Counts every statement the connection runs, and apart those of a PRAGMA name's lookup.
#[cfg(debug_assertions)]
fn statement_counts(db: &mut Connection) -> [std::sync::Arc<std::sync::atomic::AtomicUsize>; 2] {
    use rusqlite::trace::{TraceEvent, TraceEventCodes};
    let lookups = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let looked = lookups.clone();
    let statements = trace_count(db, TraceEventCodes::SQLITE_TRACE_STMT, move |event| {
        if matches!(event, TraceEvent::Stmt(_, sql) if sql.contains("pragma_list")) {
            looked.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        1
    });
    [statements, lookups]
}

#[cfg(debug_assertions)]
#[test]
fn seeded_creation_sends_seven_statements_and_looks_no_name_up() {
    use std::sync::atomic::Ordering;

    // BEGIN, two tables, the application's identity, the format, the epoch and COMMIT.
    const BOUND: usize = 7;
    let counted = |prepare: fn(&Connection)| {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let mut db = connect(&dir.join(STAGED[0]), RW | OpenFlags::SQLITE_OPEN_CREATE).unwrap();
        let [statements, lookups] = statement_counts(&mut db);
        prepare(&db);
        create(db, dir, 1, None, |_| {}).unwrap();
        assert_eq!(store_version(&dir.join(FILE)), Ok(Some(FORMAT)));
        (
            statements.load(Ordering::Relaxed),
            lookups.load(Ordering::Relaxed),
        )
    };
    let (statements, lookups) = counted(|_| {});
    assert!(
        statements <= BOUND && lookups == 0,
        "creation used {statements} statements, limit {BOUND}, {lookups} of them a PRAGMA name's lookup"
    );
    // A store that sets its format through the binding's checked call.
    let seeded = counted(|db| db.pragma_update(None, "user_version", FORMAT).unwrap());
    assert_eq!(
        seeded,
        (statements + 3, 2),
        "a format set through the checked call was accepted"
    );
    println!("creation: {statements} statements, {lookups} name lookups, seeded {seeded:?}");
}

#[cfg(debug_assertions)]
#[test]
fn seeded_synchronous_is_only_prepared_on_change() {
    use rusqlite::trace::{TraceEvent, TraceEventCodes};
    use std::sync::atomic::Ordering;
    use std::time::Instant;

    const MODES: [Durability; 5] = [
        Durability::Strict,
        Durability::Strict,
        Durability::Relaxed,
        Durability::Relaxed,
        Durability::Strict,
    ];
    for retained in [128_u32, 1024] {
        let temp = tempfile::tempdir().unwrap();
        let mut store = SqliteDirectory.open(temp.path(), 1).unwrap();
        let initial =
            Batch::new((0..retained).map(|id| Operation::Put(id.to_be_bytes().to_vec(), vec![1])))
                .unwrap();
        store.commit(&initial, Durability::Strict).unwrap();
        let batch = Batch::new([put(1, vec![11])]).unwrap();
        let prepares = trace_count(&mut store.db, TraceEventCodes::SQLITE_TRACE_STMT, |event| {
            usize::from(matches!(event, TraceEvent::Stmt(_, sql) if sql.contains("synchronous")))
        });
        let started = Instant::now();
        for mode in MODES {
            store.commit(&batch, mode).unwrap();
        }
        let normal = prepares.swap(0, Ordering::Relaxed);
        assert_eq!(normal, 2);
        let elapsed = started.elapsed();
        for mode in MODES {
            store.durability = match mode {
                Durability::Strict => Durability::Relaxed,
                Durability::Relaxed => Durability::Strict,
            };
            store.commit(&batch, mode).unwrap();
        }
        let seeded = prepares.load(Ordering::Relaxed);
        assert!(seeded > 2);
        println!(
            "{retained} retained: {normal} synchronous prepares, seeded {seeded}, {elapsed:?}"
        );
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_space_reads_no_rows() {
    use rusqlite::trace::{TraceEvent, TraceEventCodes};
    use rusqlite::StatementStatus::VmStep;
    use std::sync::atomic::Ordering;
    use std::time::Instant;

    for retained in [128_u32, 1024] {
        let temp = tempfile::tempdir().unwrap();
        let mut store = SqliteDirectory.open(temp.path(), 1).unwrap();
        let initial =
            Batch::new((0..retained).map(|id| Operation::Put(id.to_be_bytes().to_vec(), vec![1])))
                .unwrap();
        store.commit(&initial, Durability::Relaxed).unwrap();
        let observed = trace_count(
            &mut store.db,
            TraceEventCodes::SQLITE_TRACE_PROFILE,
            |event| match event {
                TraceEvent::Profile(statement, _) => statement.get_status(VmStep) as usize,
                _ => 0,
            },
        );
        let check = |inspect: fn(&Sqlite) -> Result<Space, Refusal>| {
            observed.store(0, Ordering::Relaxed);
            let began = Instant::now();
            let result = inspect(&store).unwrap();
            assert!(result.disk > 0 && result.reclaimable <= result.disk);
            (observed.load(Ordering::Relaxed), began.elapsed())
        };
        let (steps, elapsed) = check(Sqlite::space);
        assert_eq!(steps, 0);
        let (seeded, seeded_elapsed) = check(|store| {
            // The old space implementation walks every logical row.
            let _: i64 = scalar(&store.db, "SELECT sum(length(k)+length(v)) FROM kv")?;
            store.space()
        });
        assert!(seeded > 0, "space work limit accepted the row walk");
        println!("{retained} retained: space {steps} VM steps in {elapsed:?}, seeded {seeded} in {seeded_elapsed:?}");
    }
}

#[test]
fn checkpoint_is_explicit() {
    let temp = tempfile::tempdir().unwrap();
    let store = SqliteDirectory.open(temp.path(), 1).unwrap();
    assert_eq!(
        scalar::<i64>(&store.db, "PRAGMA wal_autocheckpoint").unwrap(),
        0
    );
}

#[test]
fn seeded_checkpoint_backpressure_leaves_the_commit_unpublished() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut store = SqliteDirectory.open(dir, 1).unwrap();
    let initial = Batch::new([put(1, vec![11])]).unwrap();
    store.commit(&initial, Durability::Strict).unwrap();
    let reader = Connection::open(dir.join(FILE)).unwrap();
    let snapshot = reader.unchecked_transaction().unwrap();
    assert_eq!(read(&snapshot, &[1]).unwrap(), Some(vec![11]));

    store.wal_limit = 1;
    let changes = Batch::new([put(1, vec![22])]).unwrap();
    assert_eq!(
        store.commit(&changes, Durability::Strict),
        Err(Refusal::Busy)
    );
    assert_eq!(store.get(&[1]), Ok(Some(vec![11])));
    store.wal_limit = u64::MAX;
    store.commit(&changes, Durability::Strict).unwrap();
    assert!(store.maintain().unwrap());
    assert_eq!(read(&snapshot, &[1]).unwrap(), Some(vec![11]));
    snapshot.commit().unwrap();
    assert!(!store.maintain().unwrap());
    assert_eq!(store.get(&[1]), Ok(Some(vec![22])));
}

#[cfg(debug_assertions)]
#[test]
fn checkpoint_runs_only_in_maintenance() {
    checkpoint_work(40, 16);
}

#[cfg(debug_assertions)]
#[test]
#[ignore = "the hourly store unit measures device flushes"]
fn hourly_checkpoint_runs_only_in_maintenance() {
    checkpoint_work(2_001, MAX_WAL_PAGES);
}

#[cfg(debug_assertions)]
fn checkpoint_work(commits: u32, bound: u64) {
    use rusqlite::trace::{TraceEvent, TraceEventCodes};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::Instant;

    std::thread::scope(|scope| {
        let scenarios: Vec<_> = [(true, 128_u32), (false, 128), (true, 1024), (false, 1024)]
            .into_iter().map(|(maintain, retained)| scope.spawn(move || {
            let temp = tempfile::tempdir().unwrap();
            let dir = temp.path();
            let mut store = SqliteDirectory.open(dir, 1).unwrap();
            let initial = Batch::new((0..retained).map(|id| Operation::Put(
                id.to_be_bytes().to_vec(), vec![1],
            ))).unwrap();
            store.commit(&initial, Durability::Strict).unwrap();
            let checkpoints = Arc::new(AtomicUsize::new(0));
            let observed = checkpoints.clone();
            let statements = trace_count(&mut store.db, TraceEventCodes::SQLITE_TRACE_STMT, move |event| {
                if matches!(event, TraceEvent::Stmt(_, sql) if sql == TRUNCATE || sql == PASSIVE) {
                    observed.fetch_add(1, Ordering::Relaxed);
                }
                1
            });
            let started = Instant::now();
            let mut peak = 0;
            let mut backpressure = 0;
            let mut previous = store.get(&[1]).unwrap();
            let frame = FRAME_HEADER + u64::from(scalar::<u32>(&store.db, "PRAGMA page_size").unwrap());
            store.wal_limit = WAL_HEADER + frame * bound;
            for value in 0..commits {
                let value = value.to_be_bytes().to_vec();
                let batch = Batch::new([put(1, value.clone())]).unwrap();
                let before = statements.load(Ordering::Relaxed);
                let prior_checkpoints = checkpoints.load(Ordering::Relaxed);
                let result = store.commit(&batch, Durability::Strict);
                assert_eq!(checkpoints.load(Ordering::Relaxed), prior_checkpoints);
                if result == Err(Refusal::Busy) {
                    assert!(!maintain);
                    assert_eq!(store.get(&[1]).unwrap(), previous);
                    backpressure += 1;
                    assert!(!store.maintain().unwrap());
                    let after = checkpoints.load(Ordering::Relaxed);
                    assert_eq!(after, prior_checkpoints + 1);
                    store.commit(&batch, Durability::Strict).unwrap();
                    assert_eq!(checkpoints.load(Ordering::Relaxed), after);
                } else {
                    result.unwrap();
                    assert_eq!(statements.load(Ordering::Relaxed) - before, 5);
                }
                peak = peak.max(file_bytes(dir, WAL).unwrap());
                assert_eq!(store.get(&[1]).unwrap(), Some(value.clone()));
                assert_ne!(previous, Some(value.clone()));
                previous = Some(value);
                if maintain {
                    assert!(!store.maintain().unwrap());
                    assert_eq!(checkpoints.load(Ordering::Relaxed), prior_checkpoints + 1);
                }
            }
            let pages = peak.saturating_sub(WAL_HEADER).div_ceil(frame);
            let checkpoints = checkpoints.load(Ordering::Relaxed);
            if maintain {
                assert!(pages < bound);
                assert_eq!(checkpoints, commits as usize);
            } else {
                assert!(pages <= bound + 2);
                assert!(backpressure > 0 && backpressure <= commits as usize / (bound as usize / 2));
                assert_eq!(checkpoints, backpressure);
            }
            println!("{retained} retained, paced {maintain}: {commits} strict commits, peak {pages} frames, {checkpoints} maintenance checkpoints, {backpressure} busy replies, {:?}", started.elapsed());
        })).collect();
        for scenario in scenarios {
            scenario.join().unwrap();
        }
    });
}

#[cfg(not(debug_assertions))]
#[test]
fn checkpoint_bounds_the_log_on_the_release_path() {
    for maintain in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let mut store = SqliteDirectory.open(dir, 1).unwrap();
        let frame = FRAME_HEADER + u64::from(scalar::<u32>(&store.db, "PRAGMA page_size").unwrap());
        store.wal_limit = WAL_HEADER + 8 * frame;
        let mut peak = 0;
        for value in 0..24 {
            let batch = Batch::new([put(1, vec![value])]).unwrap();
            if store.commit(&batch, Durability::Strict) == Err(Refusal::Busy) {
                assert!(!maintain);
                assert_ne!(store.get(&[1]).unwrap(), Some(vec![value]));
                assert!(!store.maintain().unwrap());
                store.commit(&batch, Durability::Strict).unwrap();
            }
            assert_eq!(store.get(&[1]).unwrap(), Some(vec![value]));
            peak = peak.max(file_bytes(dir, WAL).unwrap());
            if maintain {
                assert!(!store.maintain().unwrap());
            }
        }
        assert!(peak <= WAL_HEADER + 9 * frame);
        if maintain {
            assert!(peak < store.wal_limit);
        } else {
            assert!(peak > store.wal_limit);
        }
    }
}

#[test]
fn seeded_destroy_during_staged_open_is_busy() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let destroyed = std::cell::Cell::new(None);
    let mut store = opening::open(dir, 1, false, |stage| {
        if stage == "committed" {
            // This callback runs after the staged commit and before the rename.
            destroyed.set(Some(SqliteDirectory.destroy(dir)));
        }
    })
    .unwrap();
    assert_eq!(destroyed.into_inner(), Some(Err(Refusal::Busy)));
    store.commit(&Batch::default(), Durability::Strict).unwrap();
}

#[test]
fn seeded_destroy_clears_interrupted_files_and_torn_headers() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let store = SqliteDirectory.open(dir, 9).unwrap();
    SqliteDirectory.close(store).unwrap();
    let bytes = fs::read(dir.join(FILE)).unwrap();
    for header in [&[][..], &bytes[..74], &bytes[..100]] {
        if header.is_empty() {
            fs::remove_file(dir.join(FILE)).unwrap();
        } else {
            fs::write(dir.join(FILE), header).unwrap();
            assert!(SqliteDirectory.open(dir, 1).is_err());
        }
        for name in SIDECARS.into_iter().chain(STAGED) {
            let bytes: &[u8] = if name == STAGED[0] { &bytes[..74] } else { &[] };
            fs::write(dir.join(name), bytes).unwrap();
        }
        SqliteDirectory.destroy(dir).unwrap();
        assert!([FILE]
            .into_iter()
            .chain(SIDECARS)
            .chain(STAGED)
            .all(|name| !dir.join(name).exists()));
        SqliteDirectory.destroy(dir).unwrap();
        SqliteDirectory
            .close(SqliteDirectory.open(dir, 0).unwrap())
            .unwrap();
    }
}

#[cfg(unix)]
#[test]
fn seeded_destroy_syncs_the_directory_even_after_the_last_unlink() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    fs::write(dir.join(WAL), b"orphaned sidecar").unwrap();
    let permissions = fs::metadata(dir).unwrap().permissions();
    fs::set_permissions(dir, fs::Permissions::from_mode(0o300)).unwrap();
    let directory_can_be_read = File::open(dir).is_ok();
    let first = SqliteDirectory.destroy(dir);
    let second = SqliteDirectory.destroy(dir);
    fs::set_permissions(dir, permissions).unwrap();

    if directory_can_be_read {
        first.unwrap();
        second.unwrap();
    } else {
        assert!(matches!(first, Err(Refusal::AccessDenied(_))), "{first:?}");
        assert!(
            matches!(second, Err(Refusal::AccessDenied(_))),
            "{second:?}"
        );
    }
    assert!(!dir.join(WAL).exists());
    SqliteDirectory.destroy(dir).unwrap();
}

#[test]
fn seeded_foreign_staging_file_is_preserved() {
    fn refuses_foreign(operation: impl Fn() -> Result<(), Refusal>) {
        assert_eq!(operation(), Err(Refusal::NotAByteStore));
    }

    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    for has_store in [false, true] {
        if has_store {
            SqliteDirectory
                .close(SqliteDirectory.open(dir, 3).unwrap())
                .unwrap();
        }
        for name in STAGED {
            let path = dir.join(name);
            fs::write(&path, b"unrelated bytes").unwrap();
            refuses_foreign(|| SqliteDirectory.open(dir, 4).map(drop));
            refuses_foreign(|| SqliteDirectory.destroy(dir));
            assert_eq!(fs::read(&path).unwrap(), b"unrelated bytes");
            assert_eq!(dir.join(FILE).exists(), has_store);
            fs::remove_file(&path).unwrap();
        }
    }

    // An empty staging database does not identify arbitrary bytes as its journal.
    let base = dir.join(STAGED[0]);
    let journal = dir.join(STAGED_JOURNAL);
    fs::write(&base, []).unwrap();
    fs::write(&journal, [0; 100]).unwrap();
    refuses_foreign(|| SqliteDirectory.open(dir, 4).map(drop));
    refuses_foreign(|| SqliteDirectory.destroy(dir));
    assert_eq!(fs::read(journal).unwrap(), [0; 100]);
    assert_eq!(fs::metadata(base).unwrap().len(), 0);
}

#[test]
fn seeded_lease_is_created_before_header_inspection() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    fs::write(dir.join(FILE), b"foreign header").unwrap();
    assert_eq!(
        SqliteDirectory.open(dir, 1).err(),
        Some(Refusal::NotAByteStore)
    );
    assert!(dir.join(LOCK).is_file());
    assert_eq!(fs::read(dir.join(FILE)).unwrap(), b"foreign header");
}

#[test]
fn seeded_nested_open_syncs_each_new_directory_into_its_parent() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("outer/inner/store");
    let absolute = std::path::absolute(&dir).unwrap();
    let parents = absolute.ancestors().skip(1);
    #[cfg(target_os = "android")]
    let parents = parents.take_while(|parent| {
        use rustix::{fs::Access, io::Errno};
        let denied = |mode| rustix::fs::access(*parent, mode) == Err(Errno::ACCESS);
        !(denied(Access::READ_OK) && denied(Access::WRITE_OK))
    });
    #[cfg(not(target_os = "android"))]
    let parents = parents.take_while(|parent| {
        !matches!(
            open_directory(parent).and_then(|file| file.sync_all()),
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied
        )
    });
    let expected = parents.count();
    assert!(expected >= 3, "all three new names need a parent sync");
    let syncs = std::cell::Cell::new(0);
    let mut store = opening::open(&dir, 1, false, |stage| {
        if stage == "parent synced" {
            syncs.set(syncs.get() + 1);
        }
        if stage == "created" {
            assert_eq!(syncs.get(), expected);
        }
    })
    .unwrap();
    store.commit(&Batch::default(), Durability::Strict).unwrap();
    SqliteDirectory.close(store).unwrap();
    assert!(SqliteDirectory.open(&dir, 1).is_ok());
}

#[test]
fn seeded_epoch_write_stops_at_the_same_log_bound() {
    for retained in [128_u32, 1024] {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let mut store = SqliteDirectory::open_shared(dir, 1).unwrap();
        let initial =
            Batch::new((0..retained).map(|id| Operation::Put(id.to_be_bytes().to_vec(), vec![1])))
                .unwrap();
        store.commit(&initial, Durability::Relaxed).unwrap();
        assert!(!checkpoint(&store.db, TRUNCATE).unwrap());
        let page = scalar::<u32>(&store.db, "PRAGMA page_size").unwrap() as u64;
        let frame = FRAME_HEADER + page;
        let snapshot = SqliteDirectory::open_shared(dir, 1).unwrap();
        let read = snapshot.db.unchecked_transaction().unwrap();
        assert_eq!(read_epoch(&read).unwrap().0, 1);
        let start = std::time::Instant::now();
        let fill = Batch::new([put(1, vec![0; (page * (MAX_WAL_PAGES - 6)) as usize])]).unwrap();
        store.commit(&fill, Durability::Relaxed).unwrap();

        let mut recorded = 1;
        for epoch in 2..=12 {
            match SqliteDirectory::open_shared(dir, epoch) {
                Ok(writer) => {
                    recorded = epoch;
                    SqliteDirectory.close(writer).unwrap();
                }
                Err(Refusal::Busy) => break,
                Err(error) => panic!("{error}"),
            }
        }
        assert!((2..12).contains(&recorded), "recorded epoch {recorded}");
        assert_eq!(read_epoch(&read).unwrap().0, 1);
        let length = file_bytes(dir, WAL).unwrap();
        assert!(length > store.wal_limit && length <= store.wal_limit + frame);
        assert!(SqliteDirectory::open_shared(dir, recorded).is_ok());
        read.commit().unwrap();
        assert!(matches!(
            SqliteDirectory::open_shared(dir, recorded + 1),
            Err(Refusal::Busy)
        ));
        assert!(!store.maintain().unwrap());
        let mut writer = SqliteDirectory::open_shared(dir, recorded + 1).unwrap();
        assert_eq!(
            store.commit(&Batch::default(), Durability::Strict),
            Err(Refusal::Superseded {
                requested: 1,
                recorded: recorded + 1
            })
        );
        writer
            .commit(&Batch::default(), Durability::Strict)
            .unwrap();
        println!(
            "{retained} retained: {} epoch writes, {} frames, {:?}",
            recorded - 1,
            (length - WAL_HEADER) / frame,
            start.elapsed()
        );
    }
}

#[test]
fn seeded_host_failure_stops_only_the_affected_handle() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut store = SqliteDirectory::open_shared(dir, 1).unwrap();
    let batch = Batch::new([put(1, vec![11]), put(2, vec![22])]).unwrap();
    store.db.pragma_update(None, "query_only", true).unwrap();
    let failure = store.commit(&batch, Durability::Strict);
    assert!(matches!(&failure, Err(Refusal::HostFailure(reason)) if reason.contains("readonly")));
    assert_eq!(store.get_many(&[&[1], &[2]]).unwrap(), [None, None]);
    store.db.pragma_update(None, "query_only", false).unwrap();
    assert_eq!(store.commit(&batch, Durability::Relaxed), failure);
    assert_eq!(store.get_many(&[&[1], &[2]]).unwrap(), [None, None]);
    let mut other = SqliteDirectory::open_shared(dir, 1).unwrap();
    other
        .commit(&Batch::new([put(3, vec![33])]).unwrap(), Durability::Strict)
        .unwrap();
    assert_eq!(store.get(&[3]).unwrap(), Some(vec![33]));
    SqliteDirectory.close(other).unwrap();
    SqliteDirectory.close(store).unwrap();
    let mut reopened = SqliteDirectory::open_shared(dir, 1).unwrap();
    reopened.commit(&batch, Durability::Strict).unwrap();
    assert_eq!(
        reopened.get_many(&[&[1], &[2]]).unwrap(),
        [Some(vec![11]), Some(vec![22])]
    );
}

#[test]
fn batched_get_keeps_a_snapshot_across_an_interleaved_write() {
    use rusqlite::trace::{TraceEvent, TraceEventCodes};

    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut reader = SqliteDirectory::open_shared(dir, 1).unwrap();
    let writer = SqliteDirectory::open_shared(dir, 1).unwrap();
    exact_store_conformance::drive_interleaved_many(
        &mut reader,
        writer,
        |reader, keys, writer, changes| {
            let mut write = Some((writer, changes));
            reader
                .db
                .trace_v2(
                    TraceEventCodes::SQLITE_TRACE_PROFILE,
                    Some(move |event: TraceEvent<'_>| {
                        if matches!(event, TraceEvent::Profile(statement, _) if statement.sql() == GET) {
                            if let Some((mut writer, changes)) = write.take() {
                                writer.commit(&changes, Durability::Strict).unwrap();
                            }
                        }
                    }),
                )
                .unwrap();
            let answer = reader.get_many(keys);
            reader
                .db
                .trace_v2(TraceEventCodes::empty(), None::<fn(TraceEvent<'_>)>)
                .unwrap();
            answer
        },
    )
    .unwrap();
}

#[test]
fn wal_admission_measures_under_the_write_lock() {
    use rusqlite::trace::{TraceEvent, TraceEventCodes};

    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut store = SqliteDirectory::open_shared(dir, 1).unwrap();
    store
        .commit(&Batch::new([put(1, vec![11])]).unwrap(), Durability::Strict)
        .unwrap();
    let writer = SqliteDirectory::open_shared(dir, 1).unwrap();
    let mut writer = Some(writer);
    store.wal_limit = file_bytes(dir, WAL).unwrap();
    store
        .db
        .trace_v2(
            TraceEventCodes::SQLITE_TRACE_STMT,
            Some(move |event: TraceEvent<'_>| {
                if matches!(event, TraceEvent::Stmt(_, "BEGIN IMMEDIATE")) {
                    if let Some(mut writer) = writer.take() {
                        writer
                            .commit(
                                &Batch::new([put(2, vec![22])]).unwrap(),
                                Durability::Relaxed,
                            )
                            .unwrap();
                    }
                }
            }),
        )
        .unwrap();
    let refused = store.commit(&Batch::new([put(3, vec![33])]).unwrap(), Durability::Strict);
    assert_eq!(
        store.get_many(&[&[1], &[2], &[3]]).unwrap(),
        [Some(vec![11]), Some(vec![22]), None]
    );
    assert_eq!(refused, Err(Refusal::Busy));
}

#[cfg(unix)]
#[test]
fn open_succeeds_under_traverse_only_ancestor_and_still_syncs_new_parents() {
    use std::os::unix::fs::PermissionsExt;

    struct Restore(PathBuf, fs::Permissions);
    impl Drop for Restore {
        fn drop(&mut self) {
            let _ = fs::set_permissions(&self.0, self.1.clone());
        }
    }

    let temp = tempfile::tempdir().unwrap();
    let restricted = temp.path().join("exec_only");
    let app_data = restricted.join("app_data");
    let existing = app_data.join("existing");
    fs::create_dir_all(&existing).unwrap();
    let saved = fs::metadata(&restricted).unwrap().permissions();
    fs::set_permissions(&restricted, fs::Permissions::from_mode(0o111)).unwrap();
    let _restore = Restore(restricted.clone(), saved);

    let ancestor_denied = File::open(&restricted).is_err();

    // Opening a brand-new nested store beneath the traverse-only ancestor must succeed
    // and still sync the newly created directories into their readable parents.
    let nested = app_data.join("outer/inner/store");
    let syncs = std::cell::Cell::new(0);
    let mut store = opening::open(&nested, 1, false, |stage| {
        if stage == "parent synced" {
            syncs.set(syncs.get() + 1);
        }
    })
    .unwrap();
    if ancestor_denied {
        // Synced: `inner`, `outer`, and `app_data`, then stopped at `exec_only`.
        assert_eq!(syncs.get(), 3);
    }
    store
        .commit(&Batch::new([put(1, vec![7])]).unwrap(), Durability::Strict)
        .unwrap();
    SqliteDirectory.close(store).unwrap();
    let reopened = SqliteDirectory.open(&nested, 1).unwrap();
    assert_eq!(reopened.get(&[1]), Ok(Some(vec![7])));
    SqliteDirectory.close(reopened).unwrap();

    // Opening a new store inside a pre-existing empty directory beneath the ancestor must succeed.
    let mut in_existing = SqliteDirectory.open(&existing, 1).unwrap();
    in_existing
        .commit(&Batch::new([put(2, vec![9])]).unwrap(), Durability::Strict)
        .unwrap();
    SqliteDirectory.close(in_existing).unwrap();

    // The target store directory itself is still synced strictly (PermissionDenied fails open).
    let unreadable = app_data.join("unreadable");
    fs::create_dir(&unreadable).unwrap();
    let unreadable_saved = fs::metadata(&unreadable).unwrap().permissions();
    fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o300)).unwrap();
    let _restore_target = Restore(unreadable.clone(), unreadable_saved);
    if File::open(&unreadable).is_err() {
        assert!(matches!(
            SqliteDirectory.open(&unreadable, 1),
            Err(Refusal::AccessDenied(_))
        ));
    }
}
