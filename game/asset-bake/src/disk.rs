//! The bake on a directory: reads every file under `assets/` in path order and
//! the memo an earlier bake left, bakes, and writes into the output directory
//! each record not there with its bytes (`records/<digest>`), the catalogue,
//! its paths, the facts, the memo and the runtime file list, each under a name of
//! its own and renamed into it, under the output directory's lock. A memo's
//! row is taken only if its record's bytes are its digest's (`bake` checks).

use crate::bake::{bake, Baked, Inputs, Made, Memo, Named};
use crate::{Seed, Seeds};
use exact_game_core::authoring::Asset;
use std::path::Path;

/// What a bake on a directory did: what it baked, and the records it wrote.
pub struct Report {
    pub baked: Baked,
    pub written: u64,
}

fn walk(
    dir: &Path,
    prefix: &str,
    out: &mut Vec<(String, Vec<u8>)>,
    seeds: Seeds,
) -> Result<(), String> {
    let read = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let injected = (prefix.is_empty() && seeds.has(Seed::WalkEntryError))
        .then(|| Err(std::io::Error::other("seeded directory entry error")));
    let mut names: Vec<_> = read
        .chain(injected)
        .map(|entry| {
            entry
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .map_err(|e| format!("{}: {e}", dir.display()))
        })
        .collect::<Result<_, _>>()?;
    names.sort_unstable();
    for name in names.into_iter().filter(|n| !n.starts_with('.')) {
        let (path, rel) = (dir.join(&name), format!("{prefix}{name}"));
        if path.is_dir() {
            walk(&path, &format!("{rel}/"), out, seeds)?;
        } else {
            out.push((
                rel,
                std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?,
            ));
        }
    }
    Ok(())
}

/// The memo: rows of an input's key, its record's digest and its file's width
/// and height, each record read from `records/`; a row whose record is gone is
/// left out.
fn read_memo(out: &Path) -> Memo {
    let mut memo = Memo::default();
    let Ok(bytes) = std::fs::read(out.join("memo")) else {
        return memo;
    };
    for row in bytes.chunks_exact(24) {
        let word = |at: usize| u64::from_le_bytes(row[at..at + 8].try_into().expect("eight bytes"));
        let (key, digest, size) = (word(0), word(8), word(16));
        if let Ok(record) = std::fs::read(out.join(format!("records/{digest:016x}"))) {
            let source = [size as u32, (size >> 32) as u32];
            memo.0.insert(
                key,
                Made {
                    digest,
                    clips: Vec::new(),
                    source,
                    record: record.into(),
                },
            );
        }
    }
    memo
}

/// A temporary file's last word: a file so named in an output directory is
/// one a bake left while writing.
const PART: &str = ".part";

/// One bake's publication into a directory, under its lock.
struct Publish<'a> {
    seeds: Seeds,
    written: u32,
    between: &'a mut dyn FnMut(&Path),
}

impl Publish<'_> {
    /// Writes `bytes` into a temporary file of this bake's own beside `path`
    /// and renames it into place, so a bake killed while writing leaves the
    /// file as it was or whole. `between` runs once the file is open.
    fn write(&mut self, path: &Path, bytes: &[u8]) -> Result<(), String> {
        use std::io::Write;
        self.written += 1;
        let mut part = path.as_os_str().to_owned();
        if !self.seeds.has(Seed::SharedPart) {
            part.push(format!(".{}-{}", std::process::id(), self.written));
        }
        part.push(PART);
        let fail = |e: std::io::Error| format!("{}: {e}", path.display());
        let mut file = std::fs::File::create(&part).map_err(fail)?;
        (self.between)(path);
        file.write_all(bytes).map_err(fail)?;
        drop(file);
        std::fs::rename(&part, path).map_err(fail)
    }
}

/// Takes the lock on `out` (`out/.lock`), held until the file is dropped, and
/// removes what a bake killed while writing left. A second bake while one
/// publishes is refused rather than made to wait: what it prepared was read
/// from the outputs the first is replacing.
fn lock(out: &Path, records: &Path, seeds: Seeds) -> Result<Option<std::fs::File>, String> {
    let path = out.join(".lock");
    let fail = |e: std::io::Error| format!("{}: {e}", path.display());
    if seeds.has(Seed::Unlocked) || seeds.has(Seed::SharedPart) {
        return Ok(None);
    }
    let file = std::fs::File::create(&path).map_err(fail)?;
    match file.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => {
            return Err(format!(
                "{}: another bake is writing into this directory; bake again once it has finished",
                path.display()
            ))
        }
        Err(std::fs::TryLockError::Error(e)) => return Err(fail(e)),
    }
    for dir in [out, records] {
        let read = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let injected = (dir == out && seeds.has(Seed::CleanupEntryError))
            .then(|| Err(std::io::Error::other("seeded directory entry error")));
        for entry in read.chain(injected) {
            let entry = entry.map_err(|e| format!("{}: {e}", dir.display()))?;
            let at = entry.path();
            if entry.file_name().to_string_lossy().ends_with(PART)
                && !seeds.has(Seed::LeftoversKept)
            {
                std::fs::remove_file(&at).map_err(|e| format!("{}: {e}", at.display()))?;
            }
        }
    }
    Ok(Some(file))
}

/// A bake on a directory, made and checked, nothing yet written.
pub struct Prepared {
    pub baked: Baked,
    seeds: Seeds,
}

/// Bakes the files under `assets` with the memo `out` holds, and writes
/// nothing. Refused: every refusal, as text.
pub fn prepare_dir(
    assets: &Path,
    out: &Path,
    declared: Vec<Asset>,
    named: Vec<Named>,
    hz: u32,
    seeds: Seeds,
) -> Result<Prepared, Vec<String>> {
    let mut files = Vec::new();
    walk(assets, "", &mut files, seeds).map_err(|e| vec![e])?;
    let root = assets.display().to_string();
    let inputs = Inputs {
        root,
        files,
        declared,
        named,
        hz,
    };
    let baked = bake(&inputs, &read_memo(out), seeds)
        .map_err(|r| r.iter().map(|r| r.to_string()).collect::<Vec<_>>())?;
    Ok(Prepared { baked, seeds })
}

/// Writes a prepared bake into `out`: each record not there with its bytes,
/// then the catalogue, its paths, the facts and the memo, holding the
/// directory's lock throughout. Refused, naming the lock, while another bake
/// holds it.
pub fn write_dir(out: &Path, prepared: Prepared) -> Result<Report, Vec<String>> {
    write_dir_between(out, prepared, &mut |_| {})
}

/// [`write_dir`], running `between` with each output's path once its
/// temporary file is open and before a byte is written to it.
#[doc(hidden)]
pub fn write_dir_between(
    out: &Path,
    prepared: Prepared,
    between: &mut dyn FnMut(&Path),
) -> Result<Report, Vec<String>> {
    let Prepared { baked, seeds } = prepared;
    let records = out.join("records");
    std::fs::create_dir_all(&records).map_err(|e| vec![format!("{}: {e}", records.display())])?;
    let _lock = lock(out, &records, seeds).map_err(|e| vec![e])?;
    let mut publish = Publish {
        seeds,
        written: 0,
        between,
    };
    // Old digests remain usable in the cache. Only this bake's files belong in a delivery.
    let mut runtime = Vec::new();
    let mut written = 0;
    for (digest, bytes) in &baked.records {
        let name = format!("records/{digest:016x}");
        let path = out.join(&name);
        runtime.push(name);
        let there = match seeds.has(Seed::RecordTrusted) {
            true => path.exists(),
            false => std::fs::read(&path).is_ok_and(|b| b[..] == bytes[..]),
        };
        if !there {
            publish.write(&path, bytes).map_err(|e| vec![e])?;
            written += 1;
        }
    }
    let mut memo = Vec::new();
    for (key, m) in &baked.memo.0 {
        let size = u64::from(m.source[0]) | u64::from(m.source[1]) << 32;
        [*key, m.digest, size]
            .iter()
            .for_each(|w| memo.extend(w.to_le_bytes()));
    }
    if !baked.clips.is_empty() {
        runtime.push("model-clips".to_string());
        let bytes = exact_game_core::data::encode(&baked.clips);
        publish
            .write(&out.join("model-clips"), &bytes)
            .map_err(|e| vec![e])?;
    } else if out.join("model-clips").exists() {
        std::fs::remove_file(out.join("model-clips")).map_err(|e| vec![e.to_string()])?;
    }
    let files = [
        ("catalogue", &baked.catalogue[..]),
        ("catalogue.paths", baked.paths.as_bytes()),
        ("facts", &baked.facts[..]),
    ];
    for (name, bytes) in files {
        publish.write(&out.join(name), bytes).map_err(|e| vec![e])?;
        runtime.push(name.to_string());
    }
    runtime.sort_unstable();
    publish
        .write(&out.join("memo"), &memo)
        .map_err(|e| vec![e])?;
    publish
        .write(&out.join("runtime-files"), runtime.join("\n").as_bytes())
        .map_err(|e| vec![e])?;
    Ok(Report { baked, written })
}

/// Bakes the files under `assets` into `out`. Refused: every refusal, as text,
/// and nothing written.
pub fn bake_dir(
    assets: &Path,
    out: &Path,
    declared: Vec<Asset>,
    named: Vec<Named>,
    hz: u32,
    seeds: Seeds,
) -> Result<Report, Vec<String>> {
    write_dir(out, prepare_dir(assets, out, declared, named, hz, seeds)?)
}
