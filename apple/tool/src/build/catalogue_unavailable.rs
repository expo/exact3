//! Apple recipes require Unix file identities and executable modes.
use super::inputs::FileState;
use std::{
    io,
    path::{Path, PathBuf},
};

pub(super) fn unsupported() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        "Apple build recipes require a Unix host",
    )
}

#[derive(Default)]
pub(super) struct DirWatch;

impl DirWatch {
    pub(super) fn watch(&mut self, _: &Path) -> io::Result<()> {
        Err(unsupported())
    }
    pub(super) fn watch_symlink(&mut self, _: &Path) -> io::Result<()> {
        Err(unsupported())
    }
    pub(super) fn first_changed(&mut self) -> io::Result<Option<PathBuf>> {
        Err(unsupported())
    }
}

pub(super) fn file_state(_: &Path, _: Option<&FileState>) -> io::Result<Option<FileState>> {
    Err(unsupported())
}

pub(super) fn publish_wrapper(_: &Path, _: &str, _: &[u8]) -> io::Result<PathBuf> {
    Err(unsupported())
}
