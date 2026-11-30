//! A game's shader bundle beside its executable (gpu/census README, "A game's
//! shader bundle"). A file that is not there is no bundle; one that is there
//! and cannot be read is an error, with its path and the cause.
use std::path::Path;

/// The bundle at `path`, or none where there is no such file.
pub fn read(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match std::fs::read(path) {
        Ok(bundle) => Ok(Some(bundle)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!(
            "the shader bundle {} is there and was not read: {e}; fix: make it a file this \
             user can read, or remove it",
            path.display()
        )),
    }
}

/// The bundle named `name` beside this executable.
#[allow(dead_code)]
pub fn beside(name: &str) -> Result<Option<Vec<u8>>, String> {
    let exe = std::env::current_exe().map_err(|e| {
        format!("this executable's path, which {name} is beside, was not read: {e}")
    })?;
    read(&exe.with_file_name(name))
}
