use super::{host_error, incarnation_name, names, staging, Names};
use exact_store_api::{Refusal, StoreKind};
use exact_store_web::native::{header_version, read_selector, SLOTS, UNIT};
use std::{
    fs::{self, File},
    io::{self, Read},
    os::unix::fs::FileExt,
    path::Path,
};

const DATABASE: &str = "store.sqlite";
const STAGED_DATABASE: &str = "store.sqlite-new";

fn absent(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

fn present(path: &Path) -> Result<bool, Refusal> {
    names::tally(path, names::Op::Length);
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if absent(&error) => Ok(false),
        Err(error) => Err(host_error(error)),
    }
}

fn prefix<const N: usize>(path: &Path, exact: bool) -> Result<Option<[u8; N]>, Refusal> {
    names::tally(path, names::Op::Length);
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && (!exact || metadata.len() == N as u64) => {}
        Ok(_) => return Ok(None),
        Err(error) if absent(&error) => return Ok(None),
        Err(error) => return Err(host_error(error)),
    }
    names::tally(path, names::Op::Open);
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(error) if absent(&error) => return Ok(None),
        Err(error) => return Err(host_error(error)),
    };
    let mut bytes = [0; N];
    names::tally(path, names::Op::Read(N));
    match file.read_exact(&mut bytes) {
        Ok(()) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(None),
        Err(error) => Err(host_error(error)),
    }
}

fn staged_database(path: &Path) -> Result<bool, Refusal> {
    Ok(prefix::<72>(path, false)?
        .is_some_and(|bytes| bytes.starts_with(b"SQLite format 3\0") && &bytes[68..72] == b"EXST"))
}

fn checked_header(
    path: &Path,
    slots: u64,
    accept: impl Fn(u16) -> bool,
) -> Result<Option<u16>, Refusal> {
    names::tally(path, names::Op::Open);
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if absent(&error) => return Ok(None),
        Err(error) => return Err(host_error(error)),
    };
    for at in (0..slots).map(|i| i * UNIT as u64) {
        let mut bytes = [0; 16];
        let read = file.read_at(&mut bytes, at).map_err(host_error)?;
        names::tally(path, names::Op::Read(read));
        if let Some(version) = header_version(&bytes[..read]).filter(|&v| accept(v)) {
            return Ok(Some(version));
        }
    }
    Ok(None)
}

/// The first valid header in the slots file or the second numbered file.
fn legacy_version(dir: &Path, names: &mut Names) -> Result<Option<u16>, Refusal> {
    for (name, slots) in [("0", SLOTS as u64), ("1", 1)] {
        let path = dir.join(name);
        names.read(&path).map_err(host_error)?;
        if let Some(version) = checked_header(&path, slots, |_| true)? {
            return Ok(Some(version));
        }
    }
    Ok(None)
}

pub(super) fn before_native(dir: &Path, names: &mut Names) -> Result<(), Refusal> {
    if let Some(version) = legacy_version(dir, names)? {
        return Err(if version == 1 {
            Refusal::DifferentStoreKind {
                found: StoreKind::NumberedFiles,
            }
        } else {
            Refusal::UnsupportedFormat {
                version: version.into(),
            }
        });
    }
    if present(&dir.join(DATABASE))? || staged_database(&dir.join(STAGED_DATABASE))? {
        return Err(Refusal::DifferentStoreKind {
            found: StoreKind::Sqlite,
        });
    }
    Ok(())
}

fn native_slots(path: &Path) -> Result<bool, Refusal> {
    Ok(checked_header(path, SLOTS as u64, |v| (2..=4).contains(&v))?.is_some())
}

fn incarnation(path: &Path) -> Result<bool, Refusal> {
    names::tally(path, names::Op::Listing);
    let entries = match fs::read_dir(path) {
        Ok(entries) => entries,
        Err(error) if absent(&error) => return Ok(false),
        Err(error) => return Err(host_error(error)),
    };
    for entry in entries {
        let entry = entry.map_err(host_error)?;
        let name = entry.file_name();
        if name == "0"
            && entry.file_type().map_err(host_error)?.is_file()
            && native_slots(&entry.path())?
        {
            return Ok(true);
        }
        if name
            .to_str()
            .is_some_and(|s| s.starts_with('l') && super::volume::own_name(s))
            && prefix::<16>(&entry.path(), false)?
                .is_some_and(|b| b[10] == 2 && matches!(header_version(&b), Some(2..=4)))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn evidence(dir: &Path, native_names: bool, database: bool) -> Result<Option<StoreKind>, Refusal> {
    names::tally(dir, names::Op::Listing);
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(host_error(error)),
    };
    for entry in entries {
        let entry = entry.map_err(host_error)?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if database
            && (name == DATABASE || (name == STAGED_DATABASE && staged_database(&entry.path())?))
        {
            return Ok(Some(StoreKind::Sqlite));
        }
        if native_names
            && (name == "selector"
                || (name == "selector.stage"
                    && prefix::<64>(&entry.path(), true)?
                        .is_some_and(|b| read_selector(&b).is_ok()))
                || (incarnation_name(name.strip_suffix(".stage").unwrap_or(name))
                    && entry.file_type().map_err(host_error)?.is_dir()
                    && incarnation(&entry.path())?))
        {
            return Ok(Some(StoreKind::NativeFileDirectory));
        }
    }
    Ok(None)
}

/// Runs before opening format 1's writer file, including on inode contention.
pub(crate) fn before_numbered(dir: &Path, native_names: bool) -> Result<(), Refusal> {
    names::tally(dir, names::Op::Length);
    let kind = if dir.try_exists().map_err(host_error)? {
        evidence(dir, native_names, true)?
    } else {
        let staged = match staging(dir) {
            Ok(path) => evidence(&path, native_names, true)?,
            Err(_) => None,
        };
        match staged {
            Some(kind) => Some(kind),
            None => evidence(crate::disk::Lease::parent(dir), native_names, false)?,
        }
    };
    if let Some(found) = kind {
        return Err(Refusal::DifferentStoreKind { found });
    }
    let leaf = dir.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    if native_slots(&dir.join("0"))?
        || (native_names
            && incarnation_name(leaf.strip_suffix(".stage").unwrap_or(leaf))
            && incarnation(dir)?)
    {
        return Err(Refusal::DifferentStoreKind {
            found: StoreKind::NativeFileDirectory,
        });
    }
    // These names within a partition are reserved even before creation writes a header.
    if native_names && (leaf.ends_with(".stage") || incarnation_name(leaf)) {
        return Err(Refusal::UnsupportedFormat { version: 2 });
    }
    Ok(())
}
