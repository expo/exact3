use super::*;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

type Observer = Box<dyn Fn(&str)>;

thread_local! {
    static OPEN_STAGE: RefCell<Option<Observer>> = const { RefCell::new(None) };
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
