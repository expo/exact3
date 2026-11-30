use super::io_refusal;
use exact_store_api::{Refusal, StoreKind};
use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom},
    path::Path,
};

const SELECTOR: &str = "selector";
const STAGED_SELECTOR: &str = "selector.stage";
const STAGE_SUFFIX: &str = ".stage";
const SLOTS: &str = "0";
const SECOND_NUMBERED: &str = "1";
const UNIT: u64 = 4096;
const SLOT_COUNT: u64 = 7;

fn absent(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

fn read<const N: usize>(file: &mut File) -> io::Result<Option<[u8; N]>> {
    let mut bytes = [0; N];
    match file.read_exact(&mut bytes) {
        Ok(()) => Ok(Some(bytes)),
        Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => Ok(None),
        Err(err) => Err(err),
    }
}

fn crc(bytes: &[u8], polynomial: u32) -> [u8; 4] {
    let mut sum = !0u32;
    for &byte in bytes {
        sum ^= u32::from(byte);
        for _ in 0..8 {
            sum = (sum >> 1) ^ (polynomial & 0u32.wrapping_sub(sum & 1));
        }
    }
    (!sum).to_le_bytes()
}

fn version(bytes: &[u8; 16]) -> Option<u16> {
    (bytes.starts_with(b"ExBS\r\n\x1a\0") && bytes[12..] == crc(&bytes[..12], 0x82f63b78))
        .then(|| u16::from_le_bytes([bytes[8], bytes[9]]))
}

fn open(path: &Path) -> io::Result<Option<File>> {
    match File::open(path) {
        Ok(file) => Ok(Some(file)),
        Err(err) if absent(&err) => Ok(None),
        Err(err) => Err(err),
    }
}

fn slots(path: &Path, units: u64) -> io::Result<Option<StoreKind>> {
    let Some(mut file) = open(path)? else {
        return Ok(None);
    };
    for unit in 0..units {
        if unit != 0 {
            file.seek(SeekFrom::Start(unit * UNIT))?;
        }
        let Some(bytes) = read::<16>(&mut file)? else {
            break;
        };
        match version(&bytes) {
            Some(1) => return Ok(Some(StoreKind::NumberedFiles)),
            Some(2..=4) => return Ok(Some(StoreKind::NativeFileDirectory)),
            _ => {}
        }
    }
    Ok(None)
}

fn selector(path: &Path) -> io::Result<bool> {
    let Some(mut file) = open(path)? else {
        return Ok(false);
    };
    let Some(bytes) = read::<64>(&mut file)? else {
        return Ok(false);
    };
    let header = bytes[..16].try_into().unwrap();
    Ok(version(header) == Some(2)
        && bytes[10..12] == [4, 0]
        && bytes[48..52] == 2u32.to_le_bytes()
        && bytes[52..60] == [0; 8]
        && bytes[60..] == crc(&bytes[..60], 0xedb88320)
        && read::<1>(&mut file)?.is_none())
}

fn incarnation_name(name: &str) -> bool {
    let name = name.strip_suffix(STAGE_SUFFIX).unwrap_or(name);
    name.len() == 32
        && name
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn incarnation(path: &Path) -> io::Result<bool> {
    let entries = match fs::read_dir(path) {
        Ok(entries) => entries,
        Err(err) if absent(&err) => return Ok(false),
        Err(err) => return Err(err),
    };
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if name == SLOTS && entry.file_type()?.is_file() {
            if slots(&entry.path(), SLOT_COUNT)? == Some(StoreKind::NativeFileDirectory) {
                return Ok(true);
            }
        } else if name
            .strip_prefix('l')
            .and_then(|n| n.parse::<u32>().ok())
            .is_some_and(|n| format!("l{n}") == name)
            && entry.file_type()?.is_file()
        {
            if let Some(mut file) = open(&entry.path())? {
                if read::<16>(&mut file)?
                    .is_some_and(|b| b[10] == 2 && matches!(version(&b), Some(2..=4)))
                {
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}

fn marker(
    dir: &Path,
    name: &str,
    file_type: impl Fn() -> io::Result<fs::FileType>,
) -> io::Result<Option<StoreKind>> {
    Ok(match name {
        SELECTOR => Some(StoreKind::NativeFileDirectory),
        SLOTS | SECOND_NUMBERED if file_type()?.is_file() => {
            slots(&dir.join(name), if name == SLOTS { SLOT_COUNT } else { 1 })?
        }
        STAGED_SELECTOR if file_type()?.is_file() && selector(&dir.join(name))? => {
            Some(StoreKind::NativeFileDirectory)
        }
        name if incarnation_name(name)
            && file_type()?.is_dir()
            && incarnation(&dir.join(name))? =>
        {
            Some(StoreKind::NativeFileDirectory)
        }
        _ => None,
    })
}

fn evidence(dir: &Path, entries: fs::ReadDir) -> io::Result<Option<StoreKind>> {
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if let Some(found) = marker(dir, name, || entry.file_type())? {
            return Ok(Some(found));
        }
    }
    Ok(None)
}

/// SQLite can unlink its own files in a searchable directory that it cannot list.
fn fixed_evidence(dir: &Path) -> io::Result<Option<StoreKind>> {
    for name in [SELECTOR, SLOTS, SECOND_NUMBERED, STAGED_SELECTOR] {
        let path = dir.join(name);
        match fs::symlink_metadata(&path) {
            Ok(metadata) => {
                if let Some(found) = marker(dir, name, || Ok(metadata.file_type()))? {
                    return Ok(Some(found));
                }
            }
            Err(err) if absent(&err) => {}
            Err(err) => return Err(err),
        }
    }
    Ok(None)
}

fn inspect(dir: &Path) -> io::Result<Option<StoreKind>> {
    match fs::read_dir(dir) {
        Ok(entries) => evidence(dir, entries),
        Err(err) if err.kind() == io::ErrorKind::PermissionDenied => fixed_evidence(dir),
        Err(err) => Err(err),
    }
}

fn other_kind(dir: &Path) -> io::Result<Option<StoreKind>> {
    match inspect(dir) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            let Some(leaf) = dir.file_name() else {
                return Ok(None);
            };
            let mut staged = leaf.to_owned();
            staged.push(STAGE_SUFFIX);
            match inspect(&dir.with_file_name(staged)) {
                Err(err) if absent(&err) => Ok(None),
                result => result,
            }
        }
        result => result,
    }
}

pub(super) fn before_sqlite(dir: &Path) -> Result<(), Refusal> {
    match other_kind(dir).map_err(io_refusal)? {
        Some(found) => Err(Refusal::DifferentStoreKind { found }),
        None => Ok(()),
    }
}
