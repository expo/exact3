use exact_store_api::{Batch, Durability, Epoch, Operation, Refusal, Store, StoreDirectory};
use std::path::Path;

pub fn next_starts_at_one(directory: &impl StoreDirectory, path: &Path) {
    let (mut first, epoch) = directory.open_next(path).unwrap();
    assert_eq!(epoch, 1);
    write_row(&mut first);
    directory.close(first).unwrap();

    let (second, epoch) = directory.open_next(path).unwrap();
    assert_eq!(epoch, 2);
    read_row(&second);
    directory.close(second).unwrap();
}

pub fn next_fences_lower_open<I: std::fmt::Debug + PartialEq>(
    directory: &impl StoreDirectory,
    path: &Path,
    image: impl Fn() -> I,
) {
    let (mut store, epoch) = directory.open_next(path).unwrap();
    write_row(&mut store);
    directory.close(store).unwrap();

    let before = image();
    assert_eq!(
        directory.open(path, epoch - 1).err(),
        Some(Refusal::Superseded {
            requested: epoch - 1,
            recorded: epoch,
        }),
    );
    assert_eq!(image(), before);
    let same = directory.open(path, epoch).unwrap();
    read_row(&same);
    directory.close(same).unwrap();
}

pub fn next_is_exclusive<I: std::fmt::Debug + PartialEq>(
    directory: &impl StoreDirectory,
    path: &Path,
    image: impl Fn() -> I,
    ordinary_is_exclusive: bool,
) {
    let (mut store, epoch) = directory.open_next(path).unwrap();
    write_row(&mut store);
    let refused = || {
        let before = image();
        assert_eq!(directory.open_next(path).err(), Some(Refusal::Busy));
        for requested in [0, epoch, epoch + 1, Epoch::MAX] {
            assert_eq!(directory.open(path, requested).err(), Some(Refusal::Busy));
        }
        assert_eq!(image(), before);
    };
    refused();
    read_row(&store);
    directory.close(store).unwrap();

    let ordinary = directory.open(path, epoch).unwrap();
    let before = image();
    assert_eq!(directory.open_next(path).err(), Some(Refusal::Busy));
    if ordinary_is_exclusive {
        refused();
    }
    assert_eq!(image(), before);
    directory.close(ordinary).unwrap();
}

pub fn next_follows_ordinary_open(directory: &impl StoreDirectory, path: &Path) {
    let initial = directory.open(path, 9).unwrap();
    directory.close(initial).unwrap();
    let (mut next, epoch) = directory.open_next(path).unwrap();
    assert_eq!(epoch, 10);
    write_row(&mut next);
    directory.close(next).unwrap();
    let same = directory.open(path, 10).unwrap();
    read_row(&same);
    directory.close(same).unwrap();
    let (last, epoch) = directory.open_next(path).unwrap();
    assert_eq!(epoch, 11);
    directory.close(last).unwrap();
}

pub fn next_refuses_max<I: std::fmt::Debug + PartialEq>(
    directory: &impl StoreDirectory,
    path: &Path,
    image: impl Fn() -> I,
    refusal: Refusal,
) {
    let mut store = directory.open(path, Epoch::MAX).unwrap();
    write_row(&mut store);
    directory.close(store).unwrap();
    let before = image();
    assert_eq!(directory.open_next(path).err(), Some(refusal));
    assert_eq!(image(), before);
    let same = directory.open(path, Epoch::MAX).unwrap();
    read_row(&same);
    directory.close(same).unwrap();
}

pub fn write_row(store: &mut impl Store) {
    let batch = Batch::new([Operation::Put(vec![1], vec![7, 0, 9])]).unwrap();
    store.commit(&batch, Durability::Strict).unwrap();
}

pub fn read_row(store: &impl Store) {
    assert_eq!(store.get(&[1]), Ok(Some(vec![7, 0, 9])));
}

/// The split take used by the previous launcher. The callback drives a second caller
/// in the gap between reading and claiming.
pub fn two_call_next<D: StoreDirectory>(
    directory: &D,
    path: &Path,
    between: impl FnOnce(Epoch),
) -> Result<(D::Handle, Epoch), Refusal> {
    let recorded = match directory.open(path, 0) {
        Ok(probe) => {
            directory.close(probe)?;
            0
        }
        Err(Refusal::Superseded { recorded, .. }) => recorded,
        Err(error) => return Err(error),
    };
    let epoch = recorded
        .checked_add(1)
        .ok_or_else(|| Refusal::CannotRecover("the epoch cannot advance".into()))?;
    between(epoch);
    directory.open(path, epoch).map(|store| (store, epoch))
}

/// Checks the split launcher at the point it could stop before publishing its claim.
pub fn split_creates_at_zero(directory: &impl StoreDirectory, path: &Path) {
    let (handle, epoch) = two_call_next(directory, path, |next| {
        assert_eq!(next, 1);
        let probe = directory.open(path, 0).unwrap();
        directory.close(probe).unwrap();
    })
    .unwrap();
    assert_eq!(epoch, 1);
    directory.close(handle).unwrap();
}

/// The names and bytes of an on-disk directory used by a conformance case.
/// For a refused open, image the case's parent to include names beside the partition.
pub fn files(path: &Path) -> std::collections::BTreeMap<std::path::PathBuf, Option<Vec<u8>>> {
    let mut files = std::collections::BTreeMap::new();
    for entry in std::fs::read_dir(path).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            files.insert(entry.path(), None);
            files.extend(self::files(&entry.path()));
        } else {
            files.insert(entry.path(), Some(std::fs::read(entry.path()).unwrap()));
        }
    }
    files
}
