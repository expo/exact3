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
