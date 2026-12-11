use crate::{io, refuse, Result};
use rustix::{
    fd::AsFd,
    fs::{openat, statat, AtFlags, FileType, Mode, OFlags, CWD},
    io::Errno,
};
use std::{
    fs::{self, File, Metadata},
    io::{ErrorKind::NotFound, Read, Write},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

pub fn directory(parent: impl AsFd, name: &Path) -> Result<File> {
    openat(
        parent,
        name,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map(File::from)
    .map_err(|error| {
        refuse(
            "toolchain.origin-invalid",
            format!("use a real directory for {}: {error}", name.display()),
        )
    })
}

pub(crate) fn regular(
    parent: impl AsFd,
    name: &Path,
    unavailable: &'static str,
    invalid: &'static str,
) -> Result<(File, Metadata)> {
    let wrong_type = || {
        refuse(
            invalid,
            format!("use a regular file for {}", name.display()),
        )
    };
    let seen =
        statat(&parent, name, AtFlags::SYMLINK_NOFOLLOW).map_err(|e| refuse(unavailable, e))?;
    if FileType::from_raw_mode(seen.st_mode) != FileType::RegularFile {
        return Err(wrong_type());
    }
    let file = openat(
        parent,
        name,
        OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map(File::from)
    .map_err(|e| {
        refuse(
            if e == Errno::LOOP {
                invalid
            } else {
                unavailable
            },
            e,
        )
    })?;
    let metadata = file.metadata().map_err(|e| refuse(unavailable, e))?;
    if !metadata.is_file() {
        return Err(wrong_type());
    }
    Ok((file, metadata))
}

/// Opens a regular file confined beneath `root` by traversing component by component,
/// opening every intermediate directory with `O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC` and
/// the final leaf with `O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC` + `fstat` regular check
/// (LLP 1193 D2.2).
pub(crate) fn open_confined(
    root: impl AsFd,
    relative: &Path,
    unavailable: &'static str,
    invalid: &'static str,
) -> Result<(File, Metadata)> {
    use std::path::Component;
    let mut parts: Vec<&std::ffi::OsStr> = Vec::new();
    for component in relative.components() {
        match component {
            Component::Normal(part) if !part.is_empty() => parts.push(part),
            _ => {
                return Err(refuse(
                    invalid,
                    format!(
                        "confined path must use normal segments only: {}",
                        relative.display()
                    ),
                ));
            }
        }
    }
    let Some((leaf, parents)) = parts.split_last() else {
        return Err(refuse(invalid, "confined path must not be empty"));
    };
    let mut current: Option<File> = None;
    for dir_name in parents {
        let opened = match &current {
            Some(dir) => openat(
                dir,
                *dir_name,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            ),
            None => openat(
                &root,
                *dir_name,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            ),
        }
        .map(File::from)
        .map_err(|e| {
            refuse(
                if matches!(e, Errno::LOOP | Errno::NOTDIR) {
                    invalid
                } else {
                    unavailable
                },
                format!(
                    "use a real directory for {}: {e}",
                    Path::new(dir_name).display()
                ),
            )
        })?;
        current = Some(opened);
    }
    match &current {
        Some(dir) => regular(dir, Path::new(leaf), unavailable, invalid),
        None => regular(root, Path::new(leaf), unavailable, invalid),
    }
}

/// Reads an optional regular file confined beneath `root` by traversing component
/// by component with `O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC` and final leaf
/// `O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC`. Returns `Ok(None)` ONLY on genuine
/// `ENOENT`; permission errors, I/O errors, symlinks, non-regular files, and
/// oversized files ALWAYS return `Err(...)` (LLP 1193 D1/D2.2).
pub fn read_confined_optional(
    root: &File,
    relative: &Path,
    limit: u64,
    invalid: &'static str,
) -> Result<Option<Vec<u8>>> {
    read_confined_held(root, relative, limit, invalid).map(|read| read.map(|(bytes, _)| bytes))
}

/// `read_confined_optional`, with the metadata of the handle the bytes were read through.
pub(crate) fn read_confined_held(
    root: &File,
    relative: &Path,
    limit: u64,
    invalid: &'static str,
) -> Result<Option<(Vec<u8>, Metadata)>> {
    use std::path::Component;
    let mut parts: Vec<&std::ffi::OsStr> = Vec::new();
    for component in relative.components() {
        match component {
            Component::Normal(part) if !part.is_empty() => parts.push(part),
            _ => {
                return Err(refuse(
                    invalid,
                    format!(
                        "confined path must use normal segments only: {}",
                        relative.display()
                    ),
                ));
            }
        }
    }
    let Some((leaf, parents)) = parts.split_last() else {
        return Err(refuse(invalid, "confined path must not be empty"));
    };
    let mut current: Option<File> = None;
    for dir_name in parents {
        let opened = match &current {
            Some(dir) => openat(
                dir,
                *dir_name,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            ),
            None => openat(
                root,
                *dir_name,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            ),
        };
        match opened {
            Ok(fd) => current = Some(File::from(fd)),
            Err(Errno::NOENT) => return Ok(None),
            Err(e) if matches!(e, Errno::LOOP | Errno::NOTDIR) => {
                return Err(refuse(invalid, e));
            }
            Err(e) => return Err(refuse("toolchain.io", e)),
        }
    }
    let leaf_path = Path::new(leaf);
    let parent_fd = current.as_ref().unwrap_or(root);
    let seen = match statat(parent_fd, leaf_path, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(st) => st,
        Err(Errno::NOENT) => return Ok(None),
        Err(e) => return Err(refuse("toolchain.io", e)),
    };
    if FileType::from_raw_mode(seen.st_mode) != FileType::RegularFile {
        return Err(refuse(
            invalid,
            format!("use a regular file for {}", relative.display()),
        ));
    }
    let file = match openat(
        parent_fd,
        leaf_path,
        OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(fd) => File::from(fd),
        Err(Errno::NOENT) => return Ok(None),
        Err(Errno::LOOP) => return Err(refuse(invalid, Errno::LOOP)),
        Err(e) => return Err(refuse("toolchain.io", e)),
    };
    let metadata = file.metadata().map_err(io)?;
    if !metadata.is_file() {
        return Err(refuse(
            invalid,
            format!("use a regular file for {}", relative.display()),
        ));
    }
    if metadata.len() > limit {
        return Err(refuse(invalid, format!("file exceeds {limit} byte cap")));
    }
    let mut bytes = Vec::with_capacity((metadata.len().min(limit)) as usize);
    file.take(limit.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(io)?;
    if bytes.len() as u64 > limit {
        return Err(refuse(invalid, format!("file grew past {limit} byte cap")));
    }
    Ok(Some((bytes, metadata)))
}

/// Reads a regular file confined beneath `root` by traversing component by component,
/// opening every intermediate directory with `O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC` and
/// the final leaf with `O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC` + `fstat` regular check
/// + streaming byte cap `limit` (LLP 1193 D2.2).
pub fn read_confined(
    root: &File,
    relative: &Path,
    limit: u64,
    unavailable: &'static str,
    invalid: &'static str,
) -> Result<Vec<u8>> {
    let (file, metadata) = open_confined(root, relative, unavailable, invalid)?;
    if metadata.len() > limit {
        return Err(refuse(invalid, format!("file exceeds {limit} byte cap")));
    }
    let mut bytes = Vec::with_capacity((metadata.len().min(limit)) as usize);
    file.take(limit.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(io)?;
    if bytes.len() as u64 > limit {
        return Err(refuse(invalid, format!("file grew past {limit} byte cap")));
    }
    Ok(bytes)
}

pub(crate) const ENROLLMENT_APP_LIMIT: u64 = 1024 * 1024;

pub(crate) fn read_app(path: &Path) -> Result<(Vec<u8>, Metadata)> {
    read_app_at(CWD, path)
}

pub(crate) fn read_app_at(parent: impl AsFd, path: &Path) -> Result<(Vec<u8>, Metadata)> {
    let invalid = || {
        refuse(
            "toolchain.app-invalid",
            format!("app.json must be within {ENROLLMENT_APP_LIMIT} bytes"),
        )
    };
    let (file, metadata) = regular(
        parent,
        path,
        "toolchain.app-invalid",
        "toolchain.app-invalid",
    )?;
    if metadata.len() > ENROLLMENT_APP_LIMIT {
        return Err(invalid());
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(ENROLLMENT_APP_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(io)?;
    if bytes.len() as u64 > ENROLLMENT_APP_LIMIT {
        return Err(invalid());
    }
    Ok((bytes, metadata))
}

pub(crate) fn read_enrollment_app(parent: &File, path: &Path) -> Result<(Vec<u8>, Metadata)> {
    let invalid = || {
        refuse(
            "toolchain.app-invalid",
            format!("app.json must be within {ENROLLMENT_APP_LIMIT} bytes"),
        )
    };
    let (file, metadata) = regular(
        parent,
        path,
        "toolchain.app-invalid",
        "toolchain.app-invalid",
    )?;
    if metadata.len() > ENROLLMENT_APP_LIMIT {
        return Err(invalid());
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(ENROLLMENT_APP_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(io)?;
    if bytes.len() as u64 > ENROLLMENT_APP_LIMIT {
        return Err(invalid());
    }
    Ok((bytes, metadata))
}

pub(crate) fn resolve_cache(path: &Path) -> Result<(PathBuf, PathBuf)> {
    let absolute = std::path::absolute(path).map_err(io)?;
    let mut existing = absolute.as_path();
    let mut suffix = Vec::new();
    let canonical = loop {
        match fs::canonicalize(existing) {
            Ok(path) => break path,
            Err(e) if e.kind() == NotFound => {
                if fs::symlink_metadata(existing).is_ok() {
                    return Err(refuse(
                        "toolchain.cache-invalid",
                        "repair the dangling directory path",
                    ));
                }
                let leaf = existing
                    .file_name()
                    .ok_or_else(|| io("use a directory path"))?;
                suffix.push(leaf);
                existing = existing
                    .parent()
                    .ok_or_else(|| io("use a directory path"))?;
            }
            Err(e) => return Err(io(e)),
        }
    };
    if !canonical.is_dir() {
        return Err(refuse(
            "toolchain.cache-invalid",
            "use a directory, not a file",
        ));
    }
    let mut resolved = canonical.clone();
    resolved.extend(suffix.into_iter().rev());
    Ok((resolved, canonical))
}

/// Directories as `separate` resolved them, in the order given. Every later open goes
/// through these paths, never the spelling the operator gave.
pub struct Places(Vec<Place>);
type Place = (PathBuf, Option<(u64, u64)>);

impl Places {
    pub fn path(&self, index: usize) -> &Path {
        &self.0[index].0
    }

    /// Refuses when a resolved path no longer names the directory that was checked. Run
    /// immediately before the first write that depends on the check.
    pub fn confirm(&self) -> Result<()> {
        let same = |(path, seen): &Place| seen.is_none() || identity(path).ok() == Some(*seen);
        let changed = || refuse("toolchain.directory-changed", CHANGED);
        self.0.iter().all(same).then_some(()).ok_or_else(changed)
    }

    /// Refuses unless `held`, opened through the path at `index`, is the directory that was
    /// checked there. Run before the first read or write through it.
    pub fn holds(&self, index: usize, held: &File) -> Result<()> {
        let seen = held.metadata().ok().map(|meta| (meta.dev(), meta.ino()));
        if seen.is_none() || seen != self.0[index].1 {
            return Err(refuse("toolchain.directory-changed", CHANGED));
        }
        Ok(())
    }
}

pub(crate) const CHANGED: &str = "retry with directories no other writer can move: one this command checked was replaced while it ran";

/// The device and inode at a path, none where nothing is there; a failed read is an error.
fn identity(path: &Path) -> Result<Option<(u64, u64)>> {
    let read = fs::metadata(path).map(|meta| Some((meta.dev(), meta.ino())));
    read.or_else(|e| (e.kind() == NotFound).then_some(None).ok_or_else(|| io(e)))
}

/// Every directory a spelling looks a name up in on its way, a link followed one component
/// at a time, and last the directory it names (or its deepest existing ancestor). A step to
/// `..` is no lookup the directory's writer decides, so it is not counted. A link met past
/// the bound of lookups is refused, never left unread. A name that could not be read as a
/// link is stepped into, and the identity read there fails if it was one.
fn entered(spelt: &Path) -> Result<Vec<(u64, u64)>> {
    let parts = |path: &Path| path.iter().rev().map(PathBuf::from).collect::<Vec<_>>();
    let (mut at, mut rest, mut seen) = (PathBuf::new(), parts(spelt), Vec::new());
    while let Some(part) = rest.pop() {
        seen.extend(identity(&at)?.filter(|_| part != Path::new("..")));
        match fs::read_link(at.join(&part)) {
            Ok(_) if seen.len() > 4096 => return Err(refuse("toolchain.io", UNWALKED)),
            Ok(target) => rest.extend(parts(&target)),
            Err(_) => at.push(part),
        }
    }
    seen.extend(identity(&at)?);
    Ok(seen)
}

const OVERLAP: &str = "use separate directories: no two of the origin, pack, signer, qualification, cache and app directories may be the same or nested, except a cache under its app";
const UNSEEN: &str = "run `exact update` with the origin reachable, or name a cache outside the origin: this app has no record that this cache was checked against this origin, and the origin does not resolve";
const UNWALKED: &str = "spell the directory through fewer links: its spelling passes 4096 lookups";
const LOCATION: &str = "use a directory, not a location with a scheme";
const RECORD: &str = ".exact/toolchain-checked.json";
/// Development builds make no hard link while this is set, as a volume without them.
const NO_LINKS: &str = "EXACT_TOOLCHAIN_NO_LINKS";

/// The one reading of an origin's spelling. A location begins with a scheme (a letter, then
/// letters, digits, `+`, `-` or `.`) and `://`; every other spelling is a directory path.
pub fn located(origin: &str) -> bool {
    let scheme = origin.split_once("://").map_or("", |(scheme, _)| scheme);
    let rest = |c: char| c.is_ascii_alphanumeric() || "+-.".contains(c);
    scheme.starts_with(|c: char| c.is_ascii_alphabetic()) && scheme.chars().all(rest)
}

pub fn require_origin(origin: &Path, airgapped: bool) -> Result<()> {
    if !cfg!(debug_assertions) && !airgapped && !origin.to_str().is_some_and(located) {
        return Err(refuse(
            "toolchain.origin-invalid",
            "use an HTTPS origin, or trust a directory explicitly: exact-bootstrap APP DIRECTORY CACHE --airgapped-origin -- ARGS",
        ));
    }
    Ok(())
}

/// What an app keeps beside its pin once the full separation held: the origin's absolute
/// spelling and the cache's resolved path, compared as bytes. Only a writer of the cache's
/// ancestors can change what that path names, and they are trusted, as the app directory
/// is, so the record is not signed.
fn record(origin: &Path, cache: &Path) -> Option<String> {
    serde_json::to_string(&(origin, cache)).ok()
}

/// Whether the app's record is of this spelling and this cache path. The record is read as
/// the pin is (a regular file, not followed, not waited on) and within a bound; anything
/// else is no record. No call here names the origin.
pub(crate) fn checked(origin: &str, cache: &Path, app: &Path) -> bool {
    let read = |(file, _): (File, _)| std::io::read_to_string(file.take(1 << 16)).ok();
    let kept = regular(CWD, &app.join(RECORD), "", "").ok().and_then(read);
    kept.is_some() && kept == record(origin.as_ref(), cache)
}

/// Writes the record when the app can be written, as a new file beside it and a rename, so
/// a link at either name is never followed; an app that cannot be written takes the full
/// check at each launch. Only a new file this call made is removed when a later step fails.
/// Nothing is made before the record is formed, so a cache whose path is not text leaves
/// nothing in the app. The new file's name holds the process id and a reading of the clock,
/// so one left behind (only by a kill between its creation and the rename) never holds the
/// name a later launch takes. An `.exact` without a `.gitignore` is given one that ignores
/// everything in it, as the session gives the directory when it makes it, and one there as a
/// regular file of no length is filled; any other file or link is left; an `.exact` that
/// is a link is given none, since its target is not this app's to mark.
pub(crate) fn keep(origin: impl AsRef<Path>, cache: &Path, app: &Path) {
    let now = std::time::UNIX_EPOCH.elapsed().map_or(0, |t| t.as_nanos());
    let new = app.join(format!("{RECORD}.{}.{now}", std::process::id()));
    if let Some(record) = record(origin.as_ref(), cache) {
        let _ = fs::create_dir_all(app.join(".exact"));
        let own = fs::symlink_metadata(app.join(".exact")).is_ok_and(|m| m.is_dir());
        // Whole or not at all: written beside its name and linked there only if no name is.
        let (ignore, id) = (app.join(".exact/.gitignore"), std::process::id());
        let rule = app.join(format!(".exact/.gitignore.{id}.{now}"));
        let found = fs::symlink_metadata(&ignore);
        let absent = own && found.is_err();
        let links = !cfg!(debug_assertions) || std::env::var_os(NO_LINKS).is_none();
        let fill = |mut file: File| file.write_all(b"*\n");
        if let Some(mut file) = absent.then(|| File::create_new(&rule).ok()).flatten() {
            let whole = file.write_all(b"*\n");
            let linked = links.then(|| whole.and_then(|()| fs::hard_link(&rule, &ignore)));
            let _ = fs::remove_file(rule);
            // No link was made: made in place, and removed if its write fails, being this call's own.
            if !matches!(linked, Some(Ok(())))
                && File::create_new(&ignore).is_ok_and(|file| fill(file).is_err())
            {
                let _ = fs::remove_file(&ignore);
            }
        } else if own && found.is_ok_and(|m| m.is_file() && m.len() == 0) {
            // A file of no length is nobody's content (a kill between creation and write leaves it).
            let _ = File::options().append(true).open(&ignore).and_then(fill);
        }
        if let Ok(mut file) = File::create_new(&new) {
            let kept = file.write_all(record.as_bytes());
            let moved = kept.and_then(|_| fs::rename(&new, app.join(RECORD)));
            let _ = moved.or_else(|_| fs::remove_file(new));
        }
    }
}

/// The full separation of a launch, and the paths it resolved for the origin and the cache.
/// One that fetches keeps its directory origin, its cache and its app apart. One from a
/// complete entry (`warm`) reads no origin and runs only what the cache holds complete, so
/// those two may nest; its origin must resolve, since nothing is inferred from one that
/// does not. `at` is the cache as it was spelt, which must not pass through the origin
/// either, and then the directory the hit probe resolved from that spelling.
pub fn apart(origin: &str, at: [&Path; 2], app: &Path, warm: bool) -> Result<[PathBuf; 2]> {
    crate::release::observe("resolve", "origin", 1);
    let mut path = (!located(origin)).then(|| PathBuf::from(origin));
    if warm {
        let unseen = |_| refuse("toolchain.origin-unchecked", UNSEEN);
        path = path.map(fs::canonicalize).transpose().map_err(unseen)?;
    }
    let among = |origin: Option<&Path>, cache: &Path, app: Option<&Path>| {
        let directories: Vec<_> = origin.into_iter().chain([cache]).chain(app).collect();
        let last = directories.len() - 1;
        separate(&directories, app.map(|_| (last, last - 1)))
    };
    let (beside, whole) = (warm.then_some(app), (!warm).then_some(app));
    let through = among(path.as_deref(), at[0], None).and(among(None, at[1], beside));
    let places = through.and(among(path.as_deref(), at[1], whole))?;
    let cache = places.path(path.iter().len()).into();
    Ok([
        path.map_or_else(|| origin.into(), |_| places.path(0).into()),
        cache,
    ])
}

/// Refuses two directories that are one directory or one inside the other, by the device
/// and inode of each ancestor, and a spelling that is a location, which is no directory.
/// The first directory is the origin wherever there is one: no other may be spelt through
/// it either, since its writer decides where a name inside it leads. `nested` names the one
/// (outer, inner) pair that may nest.
pub fn separate(directories: &[&Path], nested: Option<(usize, usize)>) -> Result<Places> {
    let mut places = Vec::new();
    for path in directories {
        if path.to_str().is_some_and(located) {
            return Err(refuse("toolchain.origin-invalid", LOCATION));
        }
        let (resolved, existing) = resolve_cache(path)?;
        let way = entered(&std::path::absolute(path).map_err(io)?)?;
        let own = identity(&existing)?.filter(|_| resolved == existing);
        places.push((own, entered(&existing)?, way, resolved));
    }
    for (outer, (own, _, _, _)) in places.iter().enumerate() {
        for (inner, (_, line, way, _)) in places.iter().enumerate() {
            let through = if outer == 0 { way } else { line };
            let holds = own.is_some_and(|own| through.contains(&own));
            if outer != inner && holds && nested != Some((outer, inner)) {
                return Err(refuse("toolchain.directory-overlap", OVERLAP));
            }
        }
    }
    let seen = places
        .into_iter()
        .map(|(own, _, _, resolved)| (resolved, own));
    Ok(Places(seen.collect()))
}

#[cfg(test)]
mod bounded_read_tests {
    use super::*;

    #[test]
    fn read_app_at_enforces_enrollment_app_limit() {
        let dir = tempfile::tempdir().unwrap();
        let big = dir.path().join("app.json");
        std::fs::write(&big, vec![b' '; (ENROLLMENT_APP_LIMIT as usize) + 1]).unwrap();
        let err = read_app(&big).expect_err("oversized app.json must be refused");
        assert_eq!(err.code, "toolchain.app-invalid");
    }
}
