#![cfg(unix)]
extern crate exact_store_file_host as file_host;
extern crate self as exact_store_file_host;
mod partition;
pub use file_host::Io;
pub use partition::Directory;
#[path = "../../conformance/tests/file_host/mod.rs"]
mod schedules;

#[cfg(feature = "powercut-native")]
#[test]
fn external_recorder_observes_the_strict_barrier() {
    use exact_store_api::{Batch, Durability, Operation, Store};
    use exact_store_faults::NativeOp;

    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("partition");
    let mut dir = file_host::NativeDirectory::new(7, Default::default());
    dir.record_file_operations();
    let mut handle = dir.create(&path, 11, 1).unwrap();
    let open = dir.take_file_operations();
    assert!(open.iter().any(|op| matches!(op, NativeOp::Create(..))));
    let batch = Batch::new([Operation::Put(vec![1], vec![2])]).unwrap();
    handle.commit(&batch, Durability::Relaxed).unwrap();
    let relaxed = dir.take_file_operations();
    assert!(relaxed.iter().any(|op| matches!(op, NativeOp::Write(..))));
    assert!(!relaxed.iter().any(|op| matches!(op, NativeOp::Sync(_))));
    handle.commit(&batch, Durability::Strict).unwrap();
    assert!(dir
        .take_file_operations()
        .iter()
        .any(|op| matches!(op, NativeOp::Sync(_))));
}

mod next_writer {
    use exact_store_conformance::next::*;
    #[test]
    fn native_next_starts_at_one() {
        let temp = tempfile::tempdir().unwrap();
        let host = file_host::NativeDirectory::new(7, Default::default());
        next_starts_at_one(&host, &temp.path().join("next"));
    }

    #[test]
    fn native_next_fences_lower_open() {
        let temp = tempfile::tempdir().unwrap();
        let host = file_host::NativeDirectory::new(7, Default::default());
        let path = temp.path().join("next");
        next_fences_lower_open(&host, &path, || files(temp.path()));
    }

    #[test]
    fn native_next_is_exclusive() {
        let temp = tempfile::tempdir().unwrap();
        let host = file_host::NativeDirectory::new(7, Default::default());
        let path = temp.path().join("next");
        next_is_exclusive(&host, &path, || files(temp.path()), true);
    }

    #[test]
    fn native_next_follows_ordinary_open() {
        let temp = tempfile::tempdir().unwrap();
        let host = super::native();
        let path = temp.path().join("next");
        drop(host.create(&path, 0, 1).unwrap());
        next_follows_ordinary_open(&host, &path);
    }
}

#[path = "../../conformance/tests/next/race.rs"]
mod race;

fn native() -> file_host::NativeDirectory {
    file_host::NativeDirectory::new(7, Default::default())
}

#[test]
fn native_next_child() {
    race::child(native());
}

#[test]
#[ignore = "1,000 on-disk thread races and 1,000 split-open controls"]
fn native_next_races_in_threads() {
    let temp = tempfile::tempdir().unwrap();
    race::threads(&temp.path().join("partition"), native);
}

#[test]
#[ignore = "1,000 on-disk process races and 1,000 split-open controls"]
fn native_next_races_in_processes() {
    let temp = tempfile::tempdir().unwrap();
    race::processes(
        &temp.path().join("partition"),
        native(),
        "native_next_child",
    );
}

mod sqlite_sync;
