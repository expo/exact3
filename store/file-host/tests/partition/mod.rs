//! The acceptance harness explicitly creates each path it introduces.
use exact_store_api::{Epoch, Refusal, StoreDirectory};
use file_host::{Handle, NativeDirectory};
use std::{
    cell::RefCell,
    collections::BTreeSet,
    path::{Path, PathBuf},
};

#[derive(Default)]
pub struct Directory {
    created: RefCell<BTreeSet<PathBuf>>,
}
impl StoreDirectory for Directory {
    type Handle = Handle;
    fn open(&self, path: &Path, epoch: Epoch) -> Result<Handle, Refusal> {
        let native = NativeDirectory::new(1, Default::default());
        if self.created.borrow().contains(path) {
            return native.open(path, epoch);
        }
        let h = native.create(path, 1, epoch)?;
        self.created.borrow_mut().insert(path.to_path_buf());
        Ok(h)
    }
    fn open_next(&self, path: &Path) -> Result<(Handle, Epoch), Refusal> {
        let opened = NativeDirectory::new(1, Default::default()).open_next(path)?;
        self.created.borrow_mut().insert(path.to_path_buf());
        Ok(opened)
    }
    fn open_next_when(
        &self,
        dir: &Path,
        admit: &mut exact_store_api::Admission<'_>,
    ) -> Result<Option<(Self::Handle, Epoch)>, Refusal> {
        let opened = NativeDirectory::new(1, Default::default()).open_next_when(dir, admit)?;
        if opened.is_some() {
            self.created.borrow_mut().insert(dir.to_path_buf());
        }
        Ok(opened)
    }

    fn close(&self, h: Handle) -> Result<(), Refusal> {
        NativeDirectory::new(1, Default::default()).close(h)
    }
    fn destroy(&self, path: &Path) -> Result<(), Refusal> {
        NativeDirectory::new(1, Default::default()).destroy(path)
    }
}
