//! The native directory, optionally measured at the store boundary.
#[cfg(feature = "startup-probe")]
use crate::probe::MeasuredDirectory as NativeDirectory;
use exact_store_api::{Admission, Epoch, Refusal, StoreDirectory};
#[cfg(not(feature = "startup-probe"))]
use exact_store_file_host::NativeDirectory;
use std::path::Path;

pub(super) struct Directory(pub NativeDirectory);

impl StoreDirectory for Directory {
    type Handle = <NativeDirectory as StoreDirectory>::Handle;

    fn open_next(&self, path: &Path) -> Result<(Self::Handle, Epoch), Refusal> {
        self.0.open_next(path)
    }

    fn open_next_when(
        &self,
        path: &Path,
        admit: &mut Admission<'_>,
    ) -> Result<Option<(Self::Handle, Epoch)>, Refusal> {
        self.0.open_next_when(path, admit)
    }

    fn open(&self, path: &Path, epoch: Epoch) -> Result<Self::Handle, Refusal> {
        self.0.open(path, epoch)
    }

    fn close(&self, handle: Self::Handle) -> Result<(), Refusal> {
        self.0.close(handle)
    }

    fn destroy(&self, path: &Path) -> Result<(), Refusal> {
        self.0.destroy(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use exact_store_api::{Batch, Durability, OpenDecision, Operation, Range, Store, StoreRead};
    use std::panic::{catch_unwind, AssertUnwindSafe};

    #[test]
    fn refusing_a_missing_nested_path_creates_no_directories() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp
            .path()
            .canonicalize()
            .unwrap()
            .join("missing/support/partition");
        let native = exact_store_file_host::NativeDirectory::new(1, Default::default());
        #[cfg(feature = "startup-probe")]
        let native = crate::probe::MeasuredDirectory(native, Default::default());
        let directory = Directory(native);
        let mut calls = 0;
        assert!(directory
            .open_next_when(&path, &mut |store| {
                assert_eq!(store.read(b"row").unwrap(), None);
                calls += 1;
                OpenDecision::Reject
            })
            .unwrap()
            .is_none());
        assert_eq!(calls, 1);
        assert_eq!(std::fs::read_dir(temp.path()).unwrap().count(), 0);
    }

    #[test]
    fn checked_open_forwards_admission_before_claiming_the_epoch() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp
            .path()
            .canonicalize()
            .unwrap()
            .join("support/partition");
        let native = exact_store_file_host::NativeDirectory::new(1, Default::default());
        #[cfg(feature = "startup-probe")]
        let native = crate::probe::MeasuredDirectory(native, Default::default());
        let directory = Directory(native);

        let mut checked_empty = false;
        let (mut store, epoch) = directory
            .open_next_when(&path, &mut |committed| {
                assert_eq!(committed.read(b"row").unwrap(), None);
                checked_empty = true;
                OpenDecision::Accept
            })
            .unwrap()
            .expect("admit a store under a new parent");
        assert!(checked_empty);
        assert_eq!(epoch, 1);
        let saved = Some(b"saved".to_vec());
        let batch = Batch::new([Operation::Put(b"row".to_vec(), b"saved".to_vec())]).unwrap();
        store.commit(&batch, Durability::Strict).unwrap();
        directory.close(store).unwrap();

        let mut checks = 0;
        let mut check_saved = |committed: &dyn StoreRead| {
            #[cfg(feature = "startup-probe")]
            let calls = directory.0 .1.byte_calls();
            assert_eq!(committed.read(b"row").unwrap(), saved);
            assert_eq!(committed.read_many(&[b"row"]).unwrap(), [saved.clone()]);
            let mut visited = Vec::new();
            committed
                .visit(
                    Range {
                        lo: std::ops::Bound::Unbounded,
                        hi: std::ops::Bound::Unbounded,
                        limit: 1,
                        reverse: false,
                    },
                    &mut |key, value| {
                        visited.push((key.to_vec(), value.to_vec()));
                        false
                    },
                )
                .unwrap();
            assert_eq!(visited, [(b"row".to_vec(), b"saved".to_vec())]);
            #[cfg(feature = "startup-probe")]
            assert_eq!(directory.0 .1.byte_calls() - calls, 3);
            checks += 1;
        };
        assert!(directory
            .open_next_when(&path, &mut |committed| {
                check_saved(committed);
                OpenDecision::Reject
            })
            .unwrap()
            .is_none());

        let aborted = catch_unwind(AssertUnwindSafe(|| {
            let _ = directory.open_next_when(&path, &mut |_| panic!("abort checked open"));
        }))
        .expect_err("admission can unwind");
        assert_eq!(aborted.downcast_ref::<&str>(), Some(&"abort checked open"));

        let (store, epoch) = directory
            .open_next_when(&path, &mut |committed| {
                check_saved(committed);
                OpenDecision::Accept
            })
            .unwrap()
            .expect("admit the existing store");
        assert_eq!(checks, 2);
        assert_eq!(epoch, 2);
        assert_eq!(store.get(b"row").unwrap(), saved);
        directory.close(store).unwrap();
    }
}

#[cfg(all(test, not(feature = "startup-probe")))]
#[test]
fn the_carrier_leaves_ancestor_publication_to_the_store() {
    let root = tempfile::tempdir().unwrap();
    let support = root.path().join("Application Support");
    let path = support.join("Accounts/Origin");
    let directory = Directory(NativeDirectory::new(1, Default::default()));
    assert!(!support.exists());
    let (handle, _) = directory.open_next(&path).unwrap();
    directory.close(handle).unwrap();
    assert!(path.join("selector").is_file());

    let stage = support.join("account.stage");
    let result = directory.open_next(&stage.join("nested/Origin"));
    assert!(
        matches!(result, Err(Refusal::CannotRecover(reason)) if reason.contains("name ends in .stage"))
    );
    assert!(!stage.exists());
}
