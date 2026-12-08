//! Pruning guards against an incorrect root, an empty selection, foreign names, symbolic
//! links, volume boundaries, configured destinations and concurrent hourly runs.
//! The checkout lock is the only coordination, so a process running as the same user
//! can still move, replace or mount entries in `target/hourly` during pruning.
use super::{PREBUILT_ARTIFACTS, STORAGE_NAME};
use crate::process::capture;
use rustix::{
    fd::{AsFd, BorrowedFd, OwnedFd},
    fs::{self, AtFlags, Dir, FileType, Mode, OFlags, CWD},
    io::{Errno, Result},
};
use std::collections::HashSet;
use std::ffi::{CStr, OsStr};
use std::fs::{File, TryLockError};
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};

pub(super) const MIN_FREE_BYTES: u64 = 32 * 1024 * 1024 * 1024;

pub(super) fn lock(root: &Path) -> std::result::Result<File, String> {
    let deadline = std::time::Instant::now() + super::deadlines::HELPER_LIMIT;
    let git = capture(
        root,
        &["git", "rev-parse", "--show-toplevel", "--absolute-git-dir"],
        &[],
        Some(deadline),
    )
    .map_err(|e| format!("hourly-root: use the Git worktree's top level ({e})."))?;
    let git = root
        .to_str()
        .and_then(|root| git.strip_prefix(root)?.strip_prefix('\n'))
        .ok_or("hourly-root: use the Git worktree's top level for --root.")?;
    let path = Path::new(git.trim_end_matches('\n')).join("exact-hourly.lock");
    let file = fs::open(
        &path,
        OFlags::WRONLY | OFlags::CREATE | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )
    .map(File::from)
    .map_err(|e| {
        format!(
            "hourly-lock: cannot open {} ({e}). Make the Git directory writable.",
            path.display()
        )
    })?;
    // A child another thread forked holds a copy of a released lock's descriptor until it
    // execs, so the lock can read as held for a moment after its run ended.
    for _ in 0..20 {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) => {
                std::thread::sleep(std::time::Duration::from_millis(50))
            }
            Err(TryLockError::Error(e)) => {
                return Err(format!(
                    "hourly-lock: cannot lock the Git directory ({e}). Check its filesystem."
                ));
            }
        }
    }
    Err("hourly-lock-busy: this checkout already has an hourly run. Retry after it exits.".into())
}

const OPEN_DIR: OFlags =
    OFlags::RDONLY.union(OFlags::DIRECTORY).union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC);

fn directory(parent: BorrowedFd<'_>, name: impl rustix::path::Arg) -> Result<OwnedFd> {
    fs::openat(parent, name, OPEN_DIR, Mode::empty())
}

fn descent(parent: BorrowedFd<'_>, name: impl rustix::path::Arg) -> Result<OwnedFd> {
    #[cfg(target_os = "linux")]
    let child = fs::openat2(parent, name, OPEN_DIR, Mode::empty(), fs::ResolveFlags::NO_XDEV)?;
    #[cfg(not(target_os = "linux"))]
    let child = directory(parent, name)?;
    if fs::fstat(parent)?.st_dev != fs::fstat(&child)?.st_dev {
        return Err(Errno::XDEV);
    }
    Ok(child)
}

fn target(root: &Path) -> Result<OwnedFd> {
    directory(CWD, root.join("target"))
}

fn protect(removed: &HashSet<(fs::Dev, u64)>, configured: &Path) -> std::io::Result<bool> {
    let mut path = std::path::absolute(configured)?;
    'links: for _ in 0..=40 {
        let mut prefix = PathBuf::new();
        let mut parts = path.components();
        while let Some(part) = parts.next() {
            if part == Component::ParentDir {
                prefix.pop();
                continue;
            }
            prefix.push(part);
            let stat = match fs::statat(CWD, &prefix, AtFlags::SYMLINK_NOFOLLOW) {
                Ok(stat) => stat,
                Err(Errno::NOENT) => continue,
                Err(error) => return Err(error.into()),
            };
            if removed.contains(&(stat.st_dev, stat.st_ino)) {
                return Ok(false);
            }
            if FileType::from_raw_mode(stat.st_mode) == FileType::Symlink {
                let link = prefix.read_link()?;
                prefix.pop();
                path = prefix.join(link).join(parts);
                continue 'links;
            }
        }
        return Ok(true);
    }
    Err(Errno::LOOP.into())
}

pub(super) fn open(root: &Path) -> std::result::Result<Option<OwnedFd>, String> {
    match target(root).and_then(|target| descent(target.as_fd(), STORAGE_NAME)) {
        Ok(hourly) => Ok(Some(hourly)),
        Err(Errno::NOENT) => Ok(None),
        Err(Errno::XDEV) => Err("hourly-storage: target/hourly left alone at a mount boundary. Keep it on the volume holding target/.".into()),
        Err(e) => Err(format!("hourly-storage: cannot open target/hourly ({e}). Use real directories for target/ and target/hourly.")),
    }
}

pub(super) fn prune_before_run(
    root: &Path,
    cache: &Path,
    units: &crate::units::Units,
    targets: &[String],
    pruning: super::Pruning,
) -> std::result::Result<(), String> {
    use super::Pruning;
    let live: std::collections::HashSet<_> = targets.iter().map(String::as_str).collect();
    if live.is_empty() {
        eprintln!("hourly prune: skipped because no private targets are live");
    } else if let Some(directory) = open(root)? {
        // Every tier's records, so one tier's prune never removes another's records or logs.
        let mut owned: Vec<(String, PathBuf)> = Vec::new();
        for name in super::Tier::EVERY.map(super::Tier::records) {
            owned.push((format!("{name} record directory"), cache.join(name)));
            let subset = format!("{name}-subset");
            owned.push((format!("{name} subset record directory"), cache.join(subset)));
        }
        for (label, child) in [
            ("receipt directory", "receipts"),
            ("qualification record directory", "qualifications"),
            ("qualification input directory", "qualification-inputs"),
            ("failed qualification directory", "failed-qualifications"),
        ] {
            owned.push((label.into(), cache.join(child)));
        }
        owned.push(("shared preparation directory".into(), super::shared_products(root)));
        let protected: Vec<_> = [
            ("Cargo target directory", units.target.as_path()),
            ("Cargo build directory", units.build.as_path()),
        ]
        .into_iter()
        .chain(owned.iter().map(|(label, path)| (label.as_str(), path.as_path())))
        .collect();
        let pruned = prune(directory, &live, &protected).map_err(|e| {
            format!("hourly-prune: cannot prune target/hourly ({e}). Check the reported path before retrying.")
        })?;
        if pruning == Pruning::Only && !pruned.partial.is_empty() {
            return Err("hourly-prune: some stale targets remain at volume boundaries. Move the mounted volumes outside target/hourly and retry.".into());
        }
    }
    Ok(())
}

pub(super) fn check_free_space(root: &Path, minimum: u64) -> std::result::Result<(), String> {
    let volume = match target(root) {
        Ok(target) => dispatch_volume(target, STORAGE_NAME),
        Err(Errno::NOENT) => directory(CWD, root),
        Err(error) => Err(error),
    };
    let available = volume.and_then(available_bytes).map_err(|error| {
        format!("hourly-disk-space: cannot measure the volume for target/hourly ({error}). Check the volume and retry.")
    })?;
    if available < minimum {
        return Err(format!(
            "hourly-disk-space: {available} bytes available on the volume for target/hourly. To dispatch, free disk space until {minimum} bytes are available and retry scripts/hourly."
        ));
    }
    Ok(())
}

fn dispatch_volume(target: OwnedFd, child: &str) -> Result<OwnedFd> {
    match directory(target.as_fd(), child) {
        Err(Errno::NOENT) => Ok(target),
        opened => opened,
    }
}

fn available_bytes(fd: impl AsFd) -> Result<u64> {
    let blocks = fs::fstatvfs(fd)?;
    Ok(blocks.f_bavail.saturating_mul(blocks.f_frsize))
}

#[derive(Default)]
pub(super) struct Pruned {
    directories: usize,
    left: Vec<Box<CStr>>,
    pub(super) partial: Vec<PathBuf>,
    #[cfg(test)]
    work: [usize; 3],
}

type Descend = fn(BorrowedFd<'_>, &CStr) -> Result<OwnedFd>;

impl Pruned {
    fn scan(&mut self, directory: impl AsFd) -> Result<Vec<Box<CStr>>> {
        let mut names = Vec::new();
        for entry in Dir::read_from(directory)? {
            let entry = entry?;
            if !matches!(entry.file_name().to_bytes(), b"." | b"..") {
                names.push(entry.file_name().into());
            }
        }
        #[cfg(test)]
        {
            self.work[0] += 1;
            self.work[1] += names.len();
        }
        Ok(names)
    }

    fn remove(
        &mut self,
        parent: BorrowedFd<'_>,
        name: &CStr,
        descend: Descend,
    ) -> Result<Option<PathBuf>> {
        let path = Path::new(OsStr::from_bytes(name.to_bytes()));
        let flags = match descend(parent, name) {
            Ok(child) => {
                for entry in self.scan(&child)? {
                    if let Some(boundary) = self.remove(child.as_fd(), &entry, descend)? {
                        return Ok(Some(path.join(boundary)));
                    }
                }
                AtFlags::REMOVEDIR
            }
            Err(Errno::NOTDIR | Errno::LOOP) => AtFlags::empty(),
            Err(Errno::XDEV | Errno::BUSY) => return Ok(Some(path.to_owned())),
            Err(error) => return Err(error),
        };
        fs::unlinkat(parent, name, flags)?;
        #[cfg(test)]
        {
            self.work[2] += 1;
        }
        Ok(None)
    }
}

pub(super) fn prune(
    hourly: OwnedFd,
    live: &HashSet<&str>,
    protected: &[(&str, &Path)],
) -> std::io::Result<Pruned> {
    prune_with(hourly, live, protected, |parent, name| descent(parent, name))
}

fn prune_with(
    hourly: OwnedFd,
    live: &HashSet<&str>,
    protected: &[(&str, &Path)],
    descend: Descend,
) -> std::io::Result<Pruned> {
    let mut report = Pruned::default();
    let before = available_bytes(&hourly)?;
    let mut pending = Vec::new();
    let mut removed = HashSet::new();
    for name in report.scan(&hourly)? {
        let bytes = name.to_bytes();
        let shared = bytes == PREBUILT_ARTIFACTS.as_bytes();
        if !shared
            && !(bytes.len() == 64 && bytes.iter().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')))
        {
            report.left.push(name);
            continue;
        }
        let stat = fs::statat(&hourly, &*name, AtFlags::SYMLINK_NOFOLLOW)?;
        let retained = shared || name.to_str().is_ok_and(|name| live.contains(name));
        let kind = FileType::from_raw_mode(stat.st_mode);
        match kind {
            FileType::Directory if retained => continue,
            FileType::Directory | FileType::Symlink => {
                removed.insert((stat.st_dev, stat.st_ino));
                pending.push((name, kind == FileType::Directory));
            }
            _ => report.left.push(name),
        }
    }
    for (label, path) in protected.iter().filter(|(_, path)| !path.as_os_str().is_empty()) {
        if !protect(&removed, path).map_err(|e| {
            std::io::Error::other(format!("{label} {path:?} cannot be resolved ({e})"))
        })? {
            return Err(std::io::Error::other(format!(
                "{label} {path:?} uses an hourly entry due for pruning. Move the destination outside stale targets before retrying"
            )));
        }
    }
    for (name, directory) in pending {
        match report.remove(hourly.as_fd(), &name, descend)? {
            Some(boundary) if boundary.components().count() == 1 => report.left.push(name),
            Some(boundary) => report.partial.push(Path::new("target/hourly").join(boundary)),
            None => report.directories += usize::from(directory),
        }
    }
    let after = available_bytes(&hourly)?;
    let change = i128::from(after) - i128::from(before);
    let mut summary = format!(
        "hourly prune: {} directories removed, free space {before} -> {after} bytes (change about {change:+} bytes), {} entries left alone {:?}",
        report.directories, report.left.len(), report.left,
    );
    for path in &report.partial {
        use std::fmt::Write as _;
        let _ = write!(summary, ", partly removed, stopped at a volume boundary: {path:?}");
    }
    eprintln!("{summary}");
    Ok(report)
}

#[cfg(test)]
#[path = "storage_tests.rs"]
mod tests;
