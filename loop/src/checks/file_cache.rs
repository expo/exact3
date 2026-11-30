use super::CheckReport;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

const PACK_SIZE: usize = 2_000;
const PACK_LIMIT: usize = 32;
type Pack = BTreeMap<String, CheckReport>;

pub(super) struct FileCache {
    directory: PathBuf,
    loose: BTreeSet<String>,
    packed: Pack,
    paths: BTreeSet<PathBuf>,
    fresh: Pack,
    #[cfg(test)]
    pub(super) publications: usize,
}

impl FileCache {
    pub(super) fn open(directory: PathBuf) -> Result<Self, String> {
        let mut cache = Self {
            directory,
            loose: BTreeSet::new(),
            packed: Pack::new(),
            paths: BTreeSet::new(),
            fresh: Pack::new(),
            #[cfg(test)]
            publications: 0,
        };
        let listing = match fs::read_dir(&cache.directory) {
            Ok(listing) => listing,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(cache),
            Err(error) => return Err(format!("{}: {error}", cache.directory.display())),
        };
        for entry in listing {
            let entry = entry.map_err(|error| error.to_string())?;
            let name = entry.file_name();
            let Some(stem) = name.to_str().and_then(|s| s.strip_suffix(".json")) else {
                continue;
            };
            if let Some(digest) = stem.strip_prefix("pack-").filter(|digest| is_digest(digest)) {
                let path = entry.path();
                let Some(bytes) = read_pack(&path)? else { continue };
                if !digest.eq_ignore_ascii_case(&format!("{:x}", Sha256::digest(&bytes))) {
                    continue;
                }
                let Ok(pack) = serde_json::from_slice::<Pack>(&bytes) else { continue };
                cache.packed.extend(pack);
                cache.paths.insert(path);
            } else if is_digest(stem) {
                cache.loose.insert(stem.into());
            }
        }
        // Concurrent writers can publish from the same listing.
        if cache.paths.len() > PACK_LIMIT {
            cache.compact()?;
        }
        Ok(cache)
    }

    pub(super) fn contains(&self, fingerprint: &str) -> bool {
        self.packed.contains_key(fingerprint) || self.loose.contains(fingerprint)
    }

    pub(super) fn packed(&self, fingerprint: &str) -> Option<&CheckReport> {
        self.packed.get(fingerprint)
    }

    pub(super) fn read_loose(&self, fingerprint: &str) -> Result<Option<CheckReport>, String> {
        if self.loose.contains(fingerprint) {
            crate::read_json(&self.directory.join(format!("{fingerprint}.json")))
        } else {
            Ok(None)
        }
    }

    pub(super) fn record(&mut self, fingerprint: &str, report: CheckReport) -> Result<(), String> {
        self.fresh.insert(fingerprint.into(), report);
        if self.fresh.len() == PACK_SIZE {
            self.flush()?;
        }
        Ok(())
    }

    pub(super) fn flush(&mut self) -> Result<(), String> {
        if self.fresh.is_empty() {
            return Ok(());
        }
        if self.paths.len() < PACK_LIMIT {
            let path = write_pack(
                &self.directory,
                &self.fresh,
                #[cfg(test)]
                &mut self.publications,
            )?;
            self.paths.insert(path);
            self.packed.extend(std::mem::take(&mut self.fresh));
        } else {
            self.packed.extend(std::mem::take(&mut self.fresh));
            self.compact()?;
        }
        Ok(())
    }

    fn compact(&mut self) -> Result<(), String> {
        // Publish the replacement before unlinking any pack a reader may have listed.
        let replacement = write_pack(
            &self.directory,
            &self.packed,
            #[cfg(test)]
            &mut self.publications,
        )?;
        for path in std::mem::take(&mut self.paths) {
            if path != replacement {
                match fs::remove_file(&path) {
                    Ok(()) => {}
                    Err(error) if error.kind() == ErrorKind::NotFound => {}
                    Err(error) => return Err(format!("{}: {error}", path.display())),
                }
            }
        }
        self.paths.insert(replacement);
        Ok(())
    }
}

fn is_digest(stem: &str) -> bool {
    stem.len() == 64 && stem.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn read_pack(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

fn write_pack(
    directory: &Path,
    pack: &Pack,
    #[cfg(test)] publications: &mut usize,
) -> Result<PathBuf, String> {
    let bytes = serde_json::to_vec(pack).map_err(|error| error.to_string())?;
    let path = directory.join(format!("pack-{:x}.json", Sha256::digest(&bytes)));
    fs::create_dir_all(directory).map_err(|error| error.to_string())?;
    let mut file = tempfile::NamedTempFile::new_in(directory).map_err(|error| error.to_string())?;
    file.write_all(&bytes).map_err(|error| error.to_string())?;
    file.persist(&path).map_err(|error| error.to_string())?;
    #[cfg(test)]
    {
        *publications += 1;
    }
    Ok(path)
}
