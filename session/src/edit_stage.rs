//! Atomic file staging and commit for checked source edits (`session/src/edit.rs`).

use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};

#[derive(Debug)]
pub(crate) enum WriteError {
    Moved(String),
    Failed(String),
}

impl From<WriteError> for String {
    fn from(error: WriteError) -> Self {
        match error {
            WriteError::Moved(message) | WriteError::Failed(message) => message,
        }
    }
}

pub(crate) struct Staged {
    path: PathBuf,
    before: String,
    temporary: PathBuf,
    committed: bool,
    claim: Option<exact_session_host::lease::Claim>,
}

impl Staged {
    pub fn commit(mut self) -> Result<(), WriteError> {
        self.check_preimage()?;
        fs::rename(&self.temporary, &self.path)
            .map_err(|error| WriteError::Failed(file_error(&self.path, error)))?;
        self.committed = true;
        drop(self.claim.take());
        Ok(())
    }

    fn check_preimage(&self) -> Result<(), WriteError> {
        let bytes = fs::read(&self.path).map_err(|error| source_write_error(&self.path, error))?;
        if bytes != self.before.as_bytes() {
            return Err(WriteError::Moved(file_error(
                &self.path,
                io::Error::other("the source changed since this edit was checked"),
            )));
        }
        Ok(())
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        if !self.committed {
            let _ = fs::remove_file(&self.temporary);
        }
    }
}

pub(crate) fn stage(edit: &super::Edit) -> Result<Staged, String> {
    stage_text(&edit.path, &edit.before, &edit.after)
}

pub(crate) fn stage_text(path: &Path, before: &str, after: &str) -> Result<Staged, String> {
    let session = format!("writer-{}", std::process::id());
    let holder = exact_session_host::lease::Holder::current(&session, path)?;
    stage_text_for(path, before, after, holder).map_err(Into::into)
}

pub(crate) fn stage_text_for(
    path: &Path,
    before: &str,
    after: &str,
    holder: exact_session_host::lease::Holder,
) -> Result<Staged, WriteError> {
    let failed = |error| WriteError::Failed(file_error(path, error));
    let source_error = |error| source_write_error(path, error);
    let metadata = fs::symlink_metadata(path).map_err(source_error)?;
    if !metadata.is_file() {
        return Err(failed(io::Error::other(
            "the source must be a regular file",
        )));
    }
    OpenOptions::new()
        .write(true)
        .open(path)
        .map_err(source_error)?;
    let temporary = path.with_added_extension("edit");
    let canonical = path.canonicalize().map_err(source_error)?;
    let registry = exact_session_host::lease::Registry::machine().map_err(WriteError::Failed)?;
    let claim = registry
        .claim(&format!("edit:{}", canonical.display()), holder, None)
        .map_err(WriteError::Failed)?;
    match fs::remove_file(&temporary) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(WriteError::Failed(file_error(&temporary, error))),
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .map_err(failed)?;
    let staged = Staged {
        path: path.into(),
        before: before.into(),
        temporary,
        committed: false,
        claim: Some(claim),
    };
    file.set_permissions(metadata.permissions())
        .map_err(failed)?;
    file.write_all(after.as_bytes()).map_err(failed)?;
    file.sync_all().map_err(failed)?;
    staged.check_preimage()?;
    Ok(staged)
}

fn source_write_error(path: &Path, error: io::Error) -> WriteError {
    if error.kind() == io::ErrorKind::NotFound {
        WriteError::Moved(file_error(path, error))
    } else {
        WriteError::Failed(file_error(path, error))
    }
}

fn file_error(path: &Path, error: io::Error) -> String {
    format!(
        "{}: {error}. Restore write access or read the current source and retry.",
        path.display()
    )
}
