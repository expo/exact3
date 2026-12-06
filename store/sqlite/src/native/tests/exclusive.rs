use super::*;

type Open = fn(&Path, Epoch) -> Result<Sqlite, Refusal>;
type Maintain = fn(&mut Sqlite) -> Result<bool, Refusal>;

fn shared(dir: &Path, epoch: Epoch) -> Result<Sqlite, Refusal> {
    SqliteDirectory::open_shared(dir, epoch)
}

fn ordinary(dir: &Path, epoch: Epoch) -> Result<Sqlite, Refusal> {
    SqliteDirectory.open(dir, epoch)
}

pub(super) fn open_mode(exclusive: bool, dir: &Path, epoch: Epoch) -> Result<Sqlite, Refusal> {
    let open: Open = if exclusive {
        SqliteDirectory::open_exclusive
    } else {
        shared
    };
    open(dir, epoch)
}

fn check_incompatible(
    first: Open,
    second: Open,
    release: impl FnOnce(Sqlite),
) -> Result<(), String> {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let writer = first(dir, 1).unwrap();
    for epoch in [1, 0, 2] {
        match second(dir, epoch) {
            Err(Refusal::Busy) => {}
            Err(error) => return Err(format!("second open at epoch {epoch} returned {error}")),
            Ok(_) => return Err(format!("second handle opened at epoch {epoch}")),
        }
    }
    assert_eq!(SqliteDirectory.destroy(dir), Err(Refusal::Busy));
    assert_eq!(read_epoch(&writer.db).unwrap().0, 1);
    // A duplicate keeps the same open file description alive, as a spawned child can.
    #[cfg(unix)]
    let _inherited = writer.lease.file.try_clone().unwrap();
    release(writer);
    match second(dir, 1) {
        Ok(store) => SqliteDirectory
            .close(store)
            .map_err(|error| error.to_string()),
        Err(Refusal::Busy) => Err("lease remained busy after release".into()),
        Err(error) => Err(error.to_string()),
    }
}

#[test]
fn exclusive_opens_are_busy_in_either_order_until_close_or_drop() {
    let exclusive = SqliteDirectory::open_exclusive;
    for (first, second) in [
        (shared as Open, exclusive as Open),
        (exclusive, shared),
        (exclusive, exclusive),
        (ordinary, ordinary),
        (ordinary, shared),
        (shared, ordinary),
    ] {
        check_incompatible(first, second, |store| SqliteDirectory.close(store).unwrap()).unwrap();
        check_incompatible(first, second, drop).unwrap();
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
#[ignore = "3,000 on-disk reopens and a concurrent process spawn loop"]
fn drop_releases_the_lease_during_spawn() {
    const REOPENS: usize = 3_000;
    let temp = tempfile::tempdir().unwrap();
    let open = SqliteDirectory::open_exclusive;
    let mut path = temp.path().join("first");
    let mut store = open(&path, 1).unwrap();
    let busy = std::thread::scope(|scope| {
        let (done, spawning) = std::sync::mpsc::channel::<()>();
        scope.spawn(move || {
            let mut child = std::process::Command::new("/usr/bin/true");
            while spawning.try_recv() == Err(std::sync::mpsc::TryRecvError::Empty) {
                assert!(child.status().unwrap().success());
            }
        });
        let mut busy = 0;
        for trial in 0..REOPENS {
            drop(store);
            store = match open(&path, 1) {
                Ok(store) => store,
                Err(Refusal::Busy) => {
                    busy += 1;
                    path = temp.path().join(trial.to_string());
                    open(&path, 1).unwrap()
                }
                Err(error) => panic!("unexpected reopen refusal: {error:?}"),
            };
        }
        drop(done);
        busy
    });
    let result = format!("SQLite: Busy on {busy}/{REOPENS} immediate reopens during spawn");
    assert_eq!(busy, 0, "{result}");
    println!("{result}");
}

#[test]
fn seeded_held_lease_refuses_reopen() {
    let mut held = None;
    let open = SqliteDirectory::open_exclusive;
    let refusal = check_incompatible(open, open, |store| held = Some(store)).unwrap_err();
    assert_eq!(refusal, "lease remained busy after release");
    println!("{refusal}");
    SqliteDirectory.close(held.unwrap()).unwrap();
}

#[test]
fn seeded_shared_lease_opens_a_second_handle() {
    let reason = check_incompatible(shared, shared, drop).unwrap_err();
    assert_eq!(reason, "second handle opened at epoch 1");
    println!("shared lease refused: {reason}");
}

struct ExclusiveDirectory;

impl StoreDirectory for ExclusiveDirectory {
    type Handle = Sqlite;

    fn open(&self, dir: &Path, epoch: Epoch) -> Result<Sqlite, Refusal> {
        SqliteDirectory::open_exclusive(dir, epoch)
    }

    fn open_next(&self, dir: &Path) -> Result<(Sqlite, Epoch), Refusal> {
        SqliteDirectory.open_next(dir)
    }

    fn open_next_when(
        &self,
        dir: &Path,
        admit: &mut exact_store_api::Admission<'_>,
    ) -> Result<Option<(Self::Handle, Epoch)>, Refusal> {
        SqliteDirectory.open_next_when(dir, admit)
    }

    fn close(&self, store: Sqlite) -> Result<(), Refusal> {
        SqliteDirectory.close(store)
    }

    fn destroy(&self, dir: &Path) -> Result<(), Refusal> {
        SqliteDirectory.destroy(dir)
    }
}

#[test]
fn exclusive_store_passes_named_conformance() {
    let temp = tempfile::tempdir().unwrap();
    exact_store_conformance::named_answers(&ExclusiveDirectory, temp.path());
}

fn check_lease_released(dir: &Path) -> Result<(), &'static str> {
    match Lease::open(dir, false).unwrap().claim(LeaseMode::Exclusive) {
        Ok(()) => Ok(()),
        Err(Refusal::Busy) => Err("exclusive lease remained busy after open failed"),
        Err(error) => panic!("could not probe the lease: {error}"),
    }
}

fn check_stale_open(
    dir: &Path,
    open: impl FnOnce() -> Result<Sqlite, Refusal>,
) -> Result<(), &'static str> {
    assert_eq!(
        open().err(),
        Some(Refusal::Superseded {
            requested: 1,
            recorded: 2
        }),
    );
    check_lease_released(dir)
}

#[test]
fn exclusive_open_errors_release_the_lease() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut writer = SqliteDirectory::open_exclusive(dir, 2).unwrap();
    writer
        .commit(&Batch::new([put(1, vec![11])]).unwrap(), Durability::Strict)
        .unwrap();
    SqliteDirectory.close(writer).unwrap();

    check_stale_open(dir, || SqliteDirectory::open_exclusive(dir, 1)).unwrap();

    let change_schema = |sql| {
        let db = Connection::open(dir.join(FILE)).unwrap();
        db.execute_batch(sql).unwrap();
        db.close().unwrap();
    };
    change_schema("CREATE TABLE extra (value BLOB)");
    let error = SqliteDirectory::open_exclusive(dir, 3).err();
    assert!(
        matches!(error, Some(Refusal::CannotRecover(_))),
        "{error:?}"
    );
    check_lease_released(dir).unwrap();
    change_schema("DROP TABLE extra");

    let writer = SqliteDirectory::open_exclusive(dir, 2).unwrap();
    assert_eq!(read_epoch(&writer.db).unwrap().0, 2);
    assert_eq!(writer.get(&[1]), Ok(Some(vec![11])));
    SqliteDirectory.close(writer).unwrap();
    let writer = SqliteDirectory::open_exclusive(dir, 3).unwrap();
    assert_eq!(read_epoch(&writer.db).unwrap().0, 3);
    SqliteDirectory.close(writer).unwrap();
}

#[test]
fn seeded_leaked_exclusive_lease_prevents_reopen() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    SqliteDirectory
        .close(SqliteDirectory::open_exclusive(dir, 2).unwrap())
        .unwrap();
    let mut retained_lease = None;
    let reason = check_stale_open(dir, || {
        let result = SqliteDirectory::open_exclusive(dir, 1);
        let mut lease = Lease::open(dir, false).unwrap();
        lease.claim(LeaseMode::Exclusive).unwrap();
        retained_lease = Some(lease);
        result
    })
    .unwrap_err();
    assert_eq!(reason, "exclusive lease remained busy after open failed");
    println!("leaked lease refused: {reason}");
}

fn check_maintenance(retained: u32, backfill: bool, maintain: Maintain) -> Result<(), String> {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut writer = SqliteDirectory::open_exclusive(dir, 1).unwrap();
    let initial =
        Batch::new((0..retained).map(|id| Operation::Put(id.to_be_bytes().to_vec(), vec![1])))
            .unwrap();
    writer.commit(&initial, Durability::Strict).unwrap();
    let crossing = Batch::new([put(1, vec![11; 2 * 1024 * 1024])]).unwrap();
    writer.commit(&crossing, Durability::Strict).unwrap();
    let before = file_bytes(dir, WAL).unwrap();
    assert!(
        before > writer.wal_limit,
        "crossing batch left a WAL of {before} bytes"
    );
    if backfill {
        assert!(!checkpoint(&writer.db, PASSIVE).unwrap());
        assert_eq!(file_bytes(dir, WAL).unwrap(), before);
    }

    #[cfg(debug_assertions)]
    let checkpoints = {
        use rusqlite::trace::{TraceEvent, TraceEventCodes};
        trace_count(
            &mut writer.db,
            TraceEventCodes::SQLITE_TRACE_STMT,
            |event| {
                usize::from(
                    matches!(event, TraceEvent::Stmt(_, sql) if sql.starts_with("PRAGMA wal_checkpoint(")),
                )
            },
        )
    };
    let started = std::time::Instant::now();
    assert!(
        !maintain(&mut writer).unwrap(),
        "maintenance still owed after one slice"
    );
    let elapsed = started.elapsed();
    let after = file_bytes(dir, WAL).unwrap();
    #[cfg(debug_assertions)]
    let maintenance = checkpoints.swap(0, std::sync::atomic::Ordering::Relaxed);

    writer
        .commit(&Batch::new([put(2, vec![22])]).unwrap(), Durability::Strict)
        .unwrap();
    #[cfg(debug_assertions)]
    {
        let admission = checkpoints.load(std::sync::atomic::Ordering::Relaxed);
        if admission != 0 {
            return Err(format!(
                "next strict commit ran {admission} admission checkpoint SQL calls"
            ));
        }
        assert_eq!(
            maintenance, 1,
            "maintenance checkpoint statements above the WAL limit"
        );
        assert!(!maintain(&mut writer).unwrap());
        let under_limit = checkpoints.load(std::sync::atomic::Ordering::Relaxed);
        assert!(
            under_limit <= 1,
            "{under_limit} checkpoint statements below the WAL limit"
        );
        println!("{retained} retained: WAL {before} to {after} bytes, maintenance {maintenance} checkpoint in {elapsed:?}, admission {admission}, under-limit maintenance {under_limit}");
    }
    if after > writer.wal_limit {
        return Err(format!(
            "maintenance left a WAL of {after} bytes above {}",
            writer.wal_limit
        ));
    }
    SqliteDirectory.close(writer).unwrap();
    let reopened = SqliteDirectory::open_exclusive(dir, 1).unwrap();
    assert_eq!(reopened.get(&[2]), Ok(Some(vec![22])));
    #[cfg(not(debug_assertions))]
    println!("{retained} retained: WAL {before} to {after} bytes in {elapsed:?}");
    Ok(())
}

#[test]
fn exclusive_maintenance_truncates_before_the_next_commit() {
    for (retained, backfill) in [(128, false), (1024, true)] {
        check_maintenance(retained, backfill, Sqlite::maintain).unwrap();
    }
}

#[test]
fn only_small_strict_edits_can_use_the_exclusive_wal_reserve() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut writer = SqliteDirectory::open_exclusive(dir, 1).unwrap();
    let crossing = Batch::new([put(1, vec![11; 2 * 1024 * 1024])]).unwrap();
    writer.commit(&crossing, Durability::Relaxed).unwrap();
    assert!(file_bytes(dir, WAL).unwrap() > writer.wal_limit);

    let small = Batch::new([put(2, vec![22])]).unwrap();
    let large = Batch::new([put(2, vec![33; EDIT_BYTES])]).unwrap();
    let many = Batch::new((0..=EDIT_ENTRIES).map(|id| put(2 + id as u8, vec![33]))).unwrap();
    assert_eq!(
        writer.commit(&small, Durability::Relaxed),
        Err(Refusal::Busy)
    );
    for bulk in [&large, &many] {
        assert_eq!(writer.commit(bulk, Durability::Strict), Err(Refusal::Busy));
    }
    assert_eq!(writer.get(&[2]).unwrap(), None);
    writer.commit(&small, Durability::Strict).unwrap();
    assert_eq!(writer.get(&[2]).unwrap(), Some(vec![22]));

    writer.edit_limit = writer.wal_limit;
    let next = Batch::new([put(2, vec![44])]).unwrap();
    assert_eq!(writer.commit(&next, Durability::Strict), Err(Refusal::Busy));
    assert_eq!(writer.get(&[2]).unwrap(), Some(vec![22]));
    assert!(!writer.maintain().unwrap());
    assert_eq!(file_bytes(dir, WAL).unwrap(), 0);
    writer.commit(&large, Durability::Strict).unwrap();
    assert_eq!(writer.get(&[2]).unwrap(), Some(vec![33; EDIT_BYTES]));
}

#[test]
fn seeded_passive_maintenance_leaves_a_full_log() {
    let reason =
        check_maintenance(128, false, |writer| checkpoint(&writer.db, PASSIVE)).unwrap_err();
    assert!(reason.starts_with("maintenance left a WAL of "), "{reason}");
    println!("passive maintenance refused: {reason}");
}
