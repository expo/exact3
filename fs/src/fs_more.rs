//! Extended filesystem operations: `access`, `chmod`, `symlink`, streaming `digest`, and
//! session-owned advisory locks (`LockTable`, eliminating process-wide `LOCKS`; LLP 1198 D2,
//! LLP 1172 P12).

use crate::fs::{FsOp, FsResult};
use crate::FsError;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Session-owned advisory `flock(2)` lock table. Dropping the table closes every open
/// descriptor and releases all locks held by that session.
#[derive(Debug, Default)]
pub struct LockTable {
    inner: Mutex<(u64, HashMap<u64, std::fs::File>)>,
}

impl LockTable {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).1.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Take an exclusive advisory lock on `file`, waiting up to `timeout`.
    pub fn lock(&self, file: std::fs::File, timeout: Duration) -> Result<u64, String> {
        let until = Instant::now() + timeout;
        loop {
            match try_lock(&file) {
                Ok(true) => break,
                Ok(false) if Instant::now() < until => {
                    std::thread::sleep(Duration::from_millis(20))
                }
                Ok(false) => return Err("EBUSY: the lock is held by another".into()),
                Err(e) => return Err(e),
            }
        }
        let mut locks = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        locks.0 += 1;
        let handle = locks.0;
        locks.1.insert(handle, file);
        Ok(handle)
    }

    /// Take ownership of a lock descriptor out of the table.
    pub fn take(&self, handle: &str) -> Option<std::fs::File> {
        let id: u64 = handle.parse().ok()?;
        let mut locks = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        locks.1.remove(&id)
    }

    /// Release a lock by its handle.
    pub fn unlock(&self, handle: &str) -> Result<(), String> {
        let id: u64 = handle
            .parse()
            .map_err(|_| format!("unlock: not a lock handle: {handle}"))?;
        let mut locks = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        match locks.1.remove(&id) {
            Some(_) => Ok(()),
            None => Err(format!("unlock: no lock {handle}")),
        }
    }
}

fn argument(data: Option<&[u8]>) -> String {
    String::from_utf8_lossy(data.unwrap_or(&[]))
        .trim()
        .to_string()
}

fn failed(path: &Path, e: impl std::fmt::Display) -> FsError {
    FsError::failed(format!("{}: {e}", path.display()))
}

/// The digest of `file`, read in bounded 256 KiB chunks.
pub fn digest(mut file: std::fs::File, algorithm: &str) -> Result<String, String> {
    use sha2::Digest;
    use std::io::Read;
    fn run<D: sha2::Digest>(mut hasher: D, file: &mut std::fs::File) -> Result<Vec<u8>, String> {
        let mut block = vec![0u8; 256 << 10];
        loop {
            match file.read(&mut block) {
                Ok(0) => return Ok(hasher.finalize().to_vec()),
                Ok(n) => hasher.update(&block[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e.to_string()),
            }
        }
    }
    let bytes = match algorithm.to_ascii_uppercase().as_str() {
        "SHA-256" | "SHA256" => run(sha2::Sha256::new(), &mut file)?,
        "SHA-384" | "SHA384" => run(sha2::Sha384::new(), &mut file)?,
        "SHA-512" | "SHA512" => run(sha2::Sha512::new(), &mut file)?,
        other => {
            return Err(format!(
                "TypeError: digest: SHA-256, SHA-384 or SHA-512, not {other}"
            ))
        }
    };
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(unix)]
fn try_lock(file: &std::fs::File) -> Result<bool, String> {
    use std::os::fd::AsRawFd;
    // SAFETY: a descriptor this call owns for its duration.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
        return Ok(true);
    }
    let e = std::io::Error::last_os_error();
    match e.raw_os_error() {
        Some(libc::EWOULDBLOCK) | Some(libc::EINTR) => Ok(false),
        _ => Err(e.to_string()),
    }
}

#[cfg(not(unix))]
fn try_lock(_file: &std::fs::File) -> Result<bool, String> {
    Err("unsupported: flock requires a Unix host".into())
}

#[cfg(unix)]
fn access(path: &Path, mode: i32) -> Result<(), FsError> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).map_err(|e| failed(path, e))?;
    // SAFETY: a NUL-terminated path.
    if unsafe { libc::faccessat(libc::AT_FDCWD, c.as_ptr(), mode, crate::AT_EACCESS) } == 0 {
        Ok(())
    } else {
        Err(FsError::from_io(
            path.display(),
            std::io::Error::last_os_error(),
        ))
    }
}

#[cfg(not(unix))]
fn access(path: &Path, mode: i32) -> Result<(), FsError> {
    let meta = std::fs::metadata(path).map_err(|e| FsError::from_io(path.display(), e))?;
    if mode & 2 != 0 && meta.permissions().readonly() {
        return Err(FsError::PermissionDenied(format!(
            "{}: EACCES",
            path.display()
        )));
    }
    Ok(())
}

pub(crate) fn perform(
    locks: Option<&LockTable>,
    op: FsOp,
    path: &Path,
    data: Option<&[u8]>,
) -> Result<FsResult, FsError> {
    match op {
        FsOp::Access => {
            let mode = argument(data)
                .parse::<i32>()
                .map_err(|_| FsError::InvalidArgument("access needs a mode".into()))?;
            access(path, mode).map(|()| FsResult::Done)
        }
        FsOp::Chmod => {
            let mode = argument(data)
                .parse::<u32>()
                .map_err(|_| FsError::InvalidArgument("chmod needs a mode".into()))?;
            #[cfg(unix)]
            let permissions = std::os::unix::fs::PermissionsExt::from_mode(mode & 0o7777);
            #[cfg(not(unix))]
            let permissions = {
                let mut p = std::fs::metadata(path)
                    .map_err(|e| FsError::from_io(path.display(), e))?
                    .permissions();
                p.set_readonly(mode & 0o222 == 0);
                p
            };
            std::fs::set_permissions(path, permissions)
                .map(|()| FsResult::Done)
                .map_err(|e| FsError::from_io(path.display(), e))
        }
        FsOp::Symlink => {
            let target = argument(data);
            #[cfg(unix)]
            let made = std::os::unix::fs::symlink(&target, path);
            #[cfg(windows)]
            let made = std::os::windows::fs::symlink_file(&target, path);
            #[cfg(not(any(unix, windows)))]
            let made: std::io::Result<()> = Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "symlink requires a Unix or Windows host",
            ));
            made.map(|()| FsResult::Done)
                .map_err(|e| FsError::from_io(path.display(), e))
        }
        FsOp::Digest => {
            let file =
                std::fs::File::open(path).map_err(|e| FsError::from_io(path.display(), e))?;
            digest(file, &argument(data))
                .map(FsResult::Text)
                .map_err(|e| failed(path, e))
        }
        FsOp::Flock => {
            let table = locks
                .ok_or_else(|| FsError::Unavailable("flock requires a session LockTable".into()))?;
            let timeout = argument(data).parse::<u64>().unwrap_or(0);
            let file = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(path)
                .map_err(|e| FsError::from_io(path.display(), e))?;
            table
                .lock(file, Duration::from_millis(timeout.min(600_000)))
                .map(|handle| FsResult::Text(handle.to_string()))
                .map_err(|e| {
                    if e.starts_with("EBUSY:") {
                        FsError::Locked(format!("{}: {e}", path.display()))
                    } else {
                        failed(path, e)
                    }
                })
        }
        FsOp::Unlock => {
            let table = locks.ok_or_else(|| {
                FsError::Unavailable("unlock requires a session LockTable".into())
            })?;
            table
                .unlock(&path.to_string_lossy())
                .map(|()| FsResult::Done)
                .map_err(FsError::failed)
        }
        _ => Err(FsError::InvalidArgument(
            "not an extended fs operation".into(),
        )),
    }
}
