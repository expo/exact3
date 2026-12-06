use super::*;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

type Observer = Box<dyn Fn(&str)>;

thread_local! {
    static OPEN_STAGE: RefCell<Option<Observer>> = const { RefCell::new(None) };
    static PUBLISHED_SYNC: Cell<Option<io::ErrorKind>> = const { Cell::new(None) };
}

/// The failure the next directory sync after a first store's rename answers, once.
pub(in crate::native) fn published_sync_fault() -> Option<io::Error> {
    PUBLISHED_SYNC.take().map(io::Error::from)
}

pub(in crate::native) fn observe_stage(stage: &str) {
    OPEN_STAGE.with(|observer| {
        let callback = observer.take();
        if let Some(callback) = callback {
            callback(stage);
            observer.replace(Some(callback));
        }
    });
}

fn during<T>(observer: Observer, call: impl FnOnce() -> T) -> T {
    OPEN_STAGE.with(|slot| assert!(slot.replace(Some(observer)).is_none()));
    let result = call();
    OPEN_STAGE.with(|slot| slot.take());
    result
}

fn leave_staged_journal(dir: &Path) {
    let source = tempfile::tempdir().unwrap();
    let store = open_selected(source.path(), None, OpenMode::Exclusive, |stage| {
        if stage == "uncommitted" {
            for name in [LOCK, STAGED_JOURNAL] {
                fs::copy(source.path().join(name), dir.join(name)).unwrap();
            }
        }
    })
    .unwrap();
    SqliteDirectory.close(store).unwrap();
    assert_eq!(fs::read(dir.join(LOCK)).unwrap(), b"");
    assert!(!dir.join(STAGED[0]).exists());
}

fn assert_empty(store: &Sqlite) {
    let mut rows = 0;
    store
        .range(
            Range {
                lo: Bound::Unbounded,
                hi: Bound::Unbounded,
                reverse: false,
                limit: usize::MAX,
            },
            &mut |_, _| {
                rows += 1;
                true
            },
        )
        .unwrap();
    assert_eq!(rows, 0);
}

#[test]
fn checked_open_rechecks_the_lease_after_a_competing_first_creation() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let path = dir.to_owned();
    let absent = Rc::new(Cell::new(0));
    let observed = absent.clone();
    let mut calls = 0;
    let refused = during(
        Box::new(move |stage| {
            if stage == "lease absent" {
                assert_eq!(observed.replace(1), 0);
                let (mut owner, epoch) = SqliteDirectory.open_next(&path).unwrap();
                assert_eq!(epoch, 1);
                owner
                    .commit(&Batch::new([put(1, vec![7])]).unwrap(), Durability::Strict)
                    .unwrap();
                SqliteDirectory.close(owner).unwrap();
            }
        }),
        || {
            SqliteDirectory.open_next_when(dir, &mut |store| {
                calls += 1;
                assert_eq!(store.read(&[1]), Ok(Some(vec![7])));
                OpenDecision::Reject
            })
        },
    )
    .unwrap();
    assert!(refused.is_none());
    assert_eq!((calls, absent.get()), (1, 1));
    let (store, epoch) = during(
        Box::new(|stage| assert_ne!(stage, "lease absent", "ordinary reopen entered bootstrap")),
        || {
            SqliteDirectory.open_next_when(dir, &mut |store| {
                assert_eq!(store.read(&[1]), Ok(Some(vec![7])));
                OpenDecision::Accept
            })
        },
    )
    .unwrap()
    .unwrap();
    assert_eq!(epoch, 2);
    assert_eq!(store.get(&[1]), Ok(Some(vec![7])));
    SqliteDirectory.close(store).unwrap();
}

#[test]
fn checked_open_admits_a_restored_database_without_its_lease_file() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let (mut store, epoch) = SqliteDirectory.open_next(dir).unwrap();
    store
        .commit(&Batch::new([put(1, vec![7])]).unwrap(), Durability::Strict)
        .unwrap();
    SqliteDirectory.close(store).unwrap();
    fs::remove_file(dir.join(LOCK)).unwrap();

    let mut calls = 0;
    let (store, next) = SqliteDirectory
        .open_next_when(dir, &mut |store| {
            calls += 1;
            assert_eq!(store.read(&[1]), Ok(Some(vec![7])));
            assert_eq!(SqliteDirectory.open_next(dir).err(), Some(Refusal::Busy));
            OpenDecision::Accept
        })
        .unwrap()
        .unwrap();
    assert_eq!((calls, next), (1, epoch + 1));
    assert_eq!(store.get(&[1]), Ok(Some(vec![7])));
    SqliteDirectory.close(store).unwrap();
    assert_eq!(
        SqliteDirectory.open(dir, epoch).err(),
        Some(Refusal::Superseded {
            requested: epoch,
            recorded: next,
        })
    );
}

#[test]
fn next_writer_recovers_an_orphaned_staged_journal() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    leave_staged_journal(dir);
    assert!(!dir.join(FILE).exists());
    let (mut store, epoch) = SqliteDirectory.open_next(dir).unwrap();
    assert_eq!(epoch, 1);
    assert_empty(&store);
    assert!(!dir.join(STAGED_JOURNAL).exists());
    store
        .commit(&Batch::new([put(1, vec![11])]).unwrap(), Durability::Strict)
        .unwrap();
    SqliteDirectory.close(store).unwrap();
    let reopened = SqliteDirectory.open(dir, epoch).unwrap();
    assert_eq!(reopened.get(&[1]), Ok(Some(vec![11])));
}

#[test]
fn requested_epochs_create_after_an_orphaned_staged_journal() {
    for open in [
        SqliteDirectory::open_shared,
        SqliteDirectory::open_exclusive,
    ] {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        leave_staged_journal(dir);
        let store = open(dir, 9).unwrap();
        assert_empty(&store);
        assert_eq!(store.epoch, 9);
        assert!(!dir.join(STAGED_JOURNAL).exists());
        SqliteDirectory.close(store).unwrap();
        let (_, next) = SqliteDirectory.open_next(dir).unwrap();
        assert_eq!(next, 10);
    }
}

#[test]
fn a_published_store_keeps_its_rows_beside_a_staged_journal() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut store = SqliteDirectory.open(dir, 1).unwrap();
    store
        .commit(&Batch::new([put(1, vec![11])]).unwrap(), Durability::Strict)
        .unwrap();
    SqliteDirectory.close(store).unwrap();
    leave_staged_journal(dir);
    let reopened = SqliteDirectory.open(dir, 1).unwrap();
    assert_eq!(reopened.get(&[1]), Ok(Some(vec![11])));
    assert!(!dir.join(STAGED_JOURNAL).exists());
}

#[test]
fn unrecognized_staged_files_are_refused() {
    for name in STAGED {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let path = dir.join(name);
        let foreign = b"unrecognized staged file";
        fs::write(&path, foreign).unwrap();
        assert_eq!(
            SqliteDirectory.open_next(dir).err(),
            Some(Refusal::NotAByteStore)
        );
        assert_eq!(fs::read(path).unwrap(), foreign);
        assert!(!dir.join(FILE).exists());
    }
}

#[test]
fn next_writer_holds_the_lease_through_sqlite_open() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().to_owned();
    SqliteDirectory
        .close(SqliteDirectory.open(&dir, 7).unwrap())
        .unwrap();
    let probes = Rc::new(RefCell::new(Vec::new()));
    let (candidate, observed) = (dir.clone(), probes.clone());
    let first = during(
        Box::new(move |stage| {
            let next = SqliteDirectory
                .open_next(&candidate)
                .map(|(handle, epoch)| {
                    SqliteDirectory.close(handle).unwrap();
                    epoch
                });
            let ordinary = SqliteDirectory.open(&candidate, 8).map(|handle| {
                SqliteDirectory.close(handle).unwrap();
            });
            observed
                .borrow_mut()
                .push((stage.to_owned(), ordinary, next));
        }),
        || SqliteDirectory.open_next(&dir),
    );
    let (first, epoch) = first.unwrap();
    let probes = probes.borrow();
    assert_eq!(
        probes.first().map(|probe| probe.0.as_str()),
        Some("reading recorded epoch")
    );
    assert_eq!(
        probes.last().map(|probe| probe.0.as_str()),
        Some("returning handle")
    );
    for (stage, ordinary, next) in probes.iter() {
        assert_eq!(
            (ordinary, next),
            (&Err(Refusal::Busy), &Err(Refusal::Busy)),
            "{stage}"
        );
    }
    assert_eq!(epoch, 8);
    assert_eq!(SqliteDirectory.open_next(&dir).err(), Some(Refusal::Busy));
    assert_eq!(SqliteDirectory.open(&dir, epoch).err(), Some(Refusal::Busy));
    SqliteDirectory.close(first).unwrap();
    let (second, next) = SqliteDirectory.open_next(&dir).unwrap();
    assert_eq!(next, epoch + 1);
    SqliteDirectory.close(second).unwrap();
    let raised_syncs = Rc::new(Cell::new(0));
    let observed = raised_syncs.clone();
    let raised = during(
        Box::new(move |stage| {
            if stage == "syncing directory" {
                observed.set(observed.get() + 1);
            }
        }),
        || SqliteDirectory.open(&dir, next + 1),
    );
    SqliteDirectory.close(raised.unwrap()).unwrap();
    let next_syncs = probes
        .iter()
        .filter(|(stage, ..)| stage == "syncing directory")
        .count();
    assert_eq!(next_syncs, raised_syncs.get());
    assert_eq!(next_syncs, 1);
    println!("SQLite open_next held the lease at {} stages", probes.len());
}

pub(super) fn mode(exclusive: bool) -> OpenMode {
    if exclusive {
        OpenMode::Reserved
    } else {
        OpenMode::Shared
    }
}

pub(super) fn open(
    dir: &Path,
    epoch: Epoch,
    exclusive: bool,
    stage: impl Fn(&str),
) -> Result<Sqlite, Refusal> {
    open_selected(dir, Some(epoch), mode(exclusive), stage)
}

#[test]
fn seeded_concurrent_creation_is_busy_before_publication() {
    for requested in [Some(1), None] {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let store = open_selected(dir, requested, OpenMode::Exclusive, |stage| {
            for epoch in [0, 1, 2] {
                assert_eq!(
                    SqliteDirectory.open(dir, epoch).err(),
                    Some(Refusal::Busy),
                    "{stage}"
                );
            }
            assert_eq!(
                SqliteDirectory.open_next(dir).err(),
                Some(Refusal::Busy),
                "{stage}"
            );
            if stage == "renamed" {
                let reader = connect(&dir.join(FILE), OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
                assert_eq!(read_epoch(&reader).unwrap().0, 1);
            }
        })
        .unwrap();
        assert_eq!(SqliteDirectory.open(dir, 2).err(), Some(Refusal::Busy));
        SqliteDirectory.close(store).unwrap();
        let mut newer = SqliteDirectory.open(dir, 2).unwrap();
        newer
            .commit(&Batch::new([put(2, vec![22])]).unwrap(), Durability::Strict)
            .unwrap();
        assert_eq!(newer.get(&[2]), Ok(Some(vec![22])));
    }
}

#[test]
fn absent_sqlite_siblings_can_create_under_the_same_parent() {
    let temp = tempfile::tempdir().unwrap();
    let first = temp.path().join("first");
    let sibling = temp.path().join("second");
    std::thread::scope(|scope| {
        let first = scope.spawn(|| {
            SqliteDirectory
                .open_next_when(&first, &mut |_| {
                    let other = scope.spawn(|| {
                        let (store, epoch) = SqliteDirectory.open_next(&sibling).unwrap();
                        assert_eq!(epoch, 1);
                        SqliteDirectory.close(store).unwrap();
                    });
                    other
                        .join()
                        .expect("an absent sibling must acquire its own lease");
                    OpenDecision::Accept
                })
                .map(|opened| {
                    let (store, epoch) = opened.unwrap();
                    assert_eq!(epoch, 1);
                    SqliteDirectory.close(store).unwrap();
                })
        });
        first.join().unwrap().unwrap();
    });
}

#[test]
fn sqlite_initialization_keeps_a_one_byte_value_inline() {
    let temp = tempfile::tempdir().unwrap();
    let (store, epoch) = SqliteDirectory
        .open_next_when(temp.path(), &mut |_| {
            OpenDecision::Commit(Batch::new([put(1, vec![7])]).unwrap())
        })
        .unwrap()
        .unwrap();
    assert_eq!(epoch, 1);
    assert_eq!(store.get(&[1]), Ok(Some(vec![7])));
    assert_eq!(
        scalar::<u32>(&store.db, "SELECT count(*) FROM bodies").unwrap(),
        0
    );
    SqliteDirectory.close(store).unwrap();
}

fn first_store(dir: &Path) {
    let (mut store, epoch) = SqliteDirectory.open_next(dir).unwrap();
    assert_eq!(epoch, 1);
    store
        .commit(&Batch::new([put(1, vec![7])]).unwrap(), Durability::Strict)
        .unwrap();
    SqliteDirectory.close(store).unwrap();
}

/// A checked open of a store the open refuses: the check never reads it, and its bytes
/// are left as they were.
fn refused_unread(dir: &Path) -> Refusal {
    let before = fs::read(dir.join(FILE)).unwrap();
    let mut calls = 0;
    let refused = SqliteDirectory.open_next_when(dir, &mut |_| {
        calls += 1;
        OpenDecision::Commit(Batch::new([put(2, vec![9])]).unwrap())
    });
    assert_eq!(calls, 0, "the check read a store the open refuses");
    assert_eq!(fs::read(dir.join(FILE)).unwrap(), before);
    refused.err().expect("the open is refused")
}

#[test]
fn checked_open_refuses_a_damaged_schema_before_its_check() {
    for change in [
        "DROP TABLE kv",
        "DROP TABLE bodies",
        "ALTER TABLE bodies ADD COLUMN extra BLOB",
    ] {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        first_store(dir);
        let db = Connection::open(dir.join(FILE)).unwrap();
        db.execute_batch(change).unwrap();
        db.close().unwrap();
        assert_eq!(
            refused_unread(dir),
            damaged("store schema is missing or damaged"),
            "{change}"
        );
    }
}

#[test]
fn checked_open_refuses_a_store_whose_epoch_cannot_advance_before_its_check() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    first_store(dir);
    let db = Connection::open(dir.join(FILE)).unwrap();
    write_epoch(&db, Epoch::MAX, 0).unwrap();
    db.close().unwrap();
    assert_eq!(refused_unread(dir), damaged("the epoch cannot advance"));
    let db = Connection::open(dir.join(FILE)).unwrap();
    db.execute("DELETE FROM kv WHERE k = ?1", [EPOCH_KEY])
        .unwrap();
    db.close().unwrap();
    assert_eq!(
        refused_unread(dir),
        damaged("writer epoch is missing or damaged")
    );
}

#[test]
fn a_full_directory_sync_after_publishing_a_first_store_is_of_unknown_outcome() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("store");
    PUBLISHED_SYNC.set(Some(io::ErrorKind::StorageFull));
    let refused = SqliteDirectory.open_next_when(&dir, &mut |_| {
        OpenDecision::Commit(Batch::new([put(1, vec![7])]).unwrap())
    });
    assert_eq!(PUBLISHED_SYNC.get(), None, "the published sync ran");
    let Err(Refusal::HostFailure(reason)) = refused else {
        panic!("a published store answered {:?}", refused.map(|_| ()));
    };
    assert!(reason.contains("may be found on reopen"), "{reason}");
    let full = io::Error::from(io::ErrorKind::StorageFull).to_string();
    assert!(reason.ends_with(&full), "{reason}");
    let mut seen = Vec::new();
    let (store, epoch) = SqliteDirectory
        .open_next_when(&dir, &mut |store| {
            seen.push(store.read(&[1]).unwrap());
            OpenDecision::Accept
        })
        .unwrap()
        .unwrap();
    assert_eq!((seen, epoch), (vec![Some(vec![7])], 2));
    SqliteDirectory.close(store).unwrap();
}

#[test]
fn a_reserved_checked_open_keeps_its_lease_and_reserved_room() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    first_store(dir);
    let (ordinary, epoch) = SqliteDirectory
        .open_next_when(dir, &mut |_| OpenDecision::Accept)
        .unwrap()
        .unwrap();
    assert_eq!((epoch, ordinary.edit_limit), (2, 0));
    SqliteDirectory.close(ordinary).unwrap();
    // One open returns the handle its check ran under: none closes it and opens again.
    let returned = Rc::new(Cell::new(0));
    let counted = returned.clone();
    let opened = during(
        Box::new(move |stage| {
            counted.set(counted.get() + usize::from(stage == "returning handle"))
        }),
        || {
            SqliteDirectory::open_next_reserved_when(dir, &mut |store| {
                assert_eq!(store.read(&[1]), Ok(Some(vec![7])));
                assert_eq!(SqliteDirectory.open_next(dir).err(), Some(Refusal::Busy));
                OpenDecision::Accept
            })
        },
    );
    let (store, epoch) = opened.unwrap().unwrap();
    assert_eq!((epoch, returned.get()), (3, 1));
    assert!(
        store.edit_limit > 0,
        "the checked open reserved no room for edits"
    );
    assert_eq!(SqliteDirectory.open_next(dir).err(), Some(Refusal::Busy));
    SqliteDirectory.close(store).unwrap();
    assert_eq!(
        SqliteDirectory::open_exclusive(dir, 2).err(),
        Some(Refusal::Superseded {
            requested: 2,
            recorded: 3
        })
    );
}
