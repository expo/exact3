use crate::CompileError;
use exact_filesystem::Directory;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    ffi::OsString,
    fs::{self, File, OpenOptions},
    hash::BuildHasher,
    io::{self, Read},
    path::{Path, PathBuf},
};

/// The stage's journal while it is written; renamed to `journal` when whole.
const JOURNAL_PENDING: &str = "journal.pending";
/// Created empty and exclusively in the new stage before anything else, so a
/// pending journal of any length beside it is this writer's. Without it, or
/// with an entry of that name that is not an empty regular file, a pending
/// journal is another writer's, refused and kept without being opened.
const OWNER: &str = "exact-publication.owner";
/// The first line of every journal this writer writes. A `journal` without
/// it is another writer's, and stays as found.
const JOURNAL_HEADER: &[u8] = b"exact-publication-journal 1\n";
/// Every slot beside an output that is not in the stage's directory.
const SLOT_PREFIX: &str = ".exact-publication-";

/// Install a plan and its build records with a single writer and rollback.
pub fn publish_plan<'a>(
    output: &'a Path,
    plan: &'a [u8],
    publication: impl IntoIterator<Item = (&'a Path, Option<&'a [u8]>)>,
) -> Result<(), CompileError> {
    publish_plan_output(output, Some(plan), publication)
}

/// A render of a saved plan can preserve the installed plan while updating its outputs.
pub fn publish_plan_output<'a>(
    output: &'a Path,
    plan: Option<&'a [u8]>,
    publication: impl IntoIterator<Item = (&'a Path, Option<&'a [u8]>)>,
) -> Result<(), CompileError> {
    let publication = publication
        .into_iter()
        .chain(plan.map(|bytes| (output, Some(bytes))));
    publish(output, publication)
}

fn publish<'a>(
    output: &Path,
    publication: impl IntoIterator<Item = (&'a Path, Option<&'a [u8]>)>,
) -> Result<(), CompileError> {
    let refuse = |error| output_error(output, error);
    let primary = absolute_file(output).map_err(refuse)?;
    let mut seen = BTreeSet::new();
    let destinations = publication
        .into_iter()
        .map(|(given, bytes)| {
            let path = absolute_file(given).map_err(|error| output_error(given, error))?;
            if !seen.insert(path.clone()) {
                return Err(output_error(given, "output is listed twice"));
            }
            Ok((path, (given, bytes)))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let transaction = Transaction {
        stage: publication_path(&primary, ".exact-publication"),
    };
    let id = transaction.id();
    seen.insert(primary);
    // Include interrupted outputs even when this invocation no longer writes them.
    // Recovery rereads the journal with the locks held before changing anything.
    if let Some((_, journal)) = transaction.read_journal().map_err(refuse)? {
        seen.extend(journal.into_iter().map(|artifact| artifact.path));
    }
    let _locks = seen
        .iter()
        .map(|path| lock_output(path))
        .collect::<Result<Vec<_>, _>>()?;
    transaction.recover(&seen).map_err(refuse)?;
    let artifacts = destinations
        .into_iter()
        .enumerate()
        .map(|(index, (path, (given, bytes)))| {
            let refuse = |error| output_error(given, error);
            let had_file = match fs::symlink_metadata(&path) {
                Ok(meta) if meta.is_file() => true,
                Ok(_) => return Err(output_error(given, "output must be a regular file")),
                Err(error) if error.kind() == io::ErrorKind::NotFound => false,
                Err(error) => return Err(refuse(error)),
            };
            // An output on another volume needs its staging files on that
            // volume for hard links and atomic renames.
            let slot = (path.parent() != transaction.stage.parent())
                .then(|| format!("{SLOT_PREFIX}{id}-{index}"));
            Ok((
                Artifact {
                    path,
                    had_file,
                    replace: bytes.is_some(),
                    slot,
                },
                (given, bytes),
            ))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let (journal, destinations): (Vec<_>, Vec<_>) = artifacts.into_iter().unzip();
    if journal.is_empty() {
        return Ok(());
    }
    fs::create_dir(&transaction.stage).map_err(refuse)?;
    if let Err(mut error) = transaction.install(output, &journal, &destinations) {
        if let Err(recovery) = transaction.recover(&seen) {
            error.message.push_str(&format!(
                "; recovery failed in {}: {recovery}",
                transaction.stage.display()
            ));
        }
        return Err(error);
    }
    // The publication is already committed. A later writer can finish a
    // cleanup interrupted here without rolling it back.
    let _ = transaction.clean_committed(&journal);
    Ok(())
}

fn publication_path(path: &Path, suffix: &str) -> PathBuf {
    let mut name = OsString::from(".");
    name.push(path.file_name().expect("publication output names a file"));
    name.push(suffix);
    path.with_file_name(name)
}

fn lock_output(path: &Path) -> Result<File, CompileError> {
    let refuse = |error| output_error(path, error);
    // Closing a persistent lock inode releases the lock, including on exit.
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NOFOLLOW);
    let lock = options
        .open(publication_path(path, ".exact-publication.lock"))
        .map_err(refuse)?;
    lock.try_lock().map_err(|error| match error {
        fs::TryLockError::WouldBlock => output_error(
            path,
            "another writer holds the publication lock; retry after it finishes",
        ),
        fs::TryLockError::Error(error) => refuse(error),
    })?;
    Ok(lock)
}

fn absolute_file(path: &Path) -> io::Result<PathBuf> {
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::other("output must name a file"))?;
    let parent = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    Ok(parent.canonicalize()?.join(name))
}

fn output_error(path: &Path, cause: impl std::fmt::Display) -> CompileError {
    CompileError {
        pass: "cli",
        id: "contract-output-write".into(),
        message: cause.to_string(),
        span: Default::default(),
        file: Some(path.into()),
        related: Box::new([]),
    }
}

#[derive(Serialize, Deserialize)]
struct Artifact {
    path: PathBuf,
    had_file: bool,
    replace: bool,
    /// The name of this transaction's slot beside an output outside the
    /// stage's directory. No other transaction uses it, so an interrupted
    /// one never blocks a retry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    slot: Option<String>,
}

struct Transaction {
    stage: PathBuf,
}

impl Transaction {
    /// A name no earlier transaction on this stage recorded.
    fn id(&self) -> String {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let random = std::hash::RandomState::new().hash_one(&self.stage);
        let seed = format!(
            "{}:{}:{now}:{random}",
            self.stage.display(),
            std::process::id()
        );
        crate::plan_digest(seed.as_bytes())[..32].to_owned()
    }

    fn slot(&self, index: usize, artifact: &Artifact) -> PathBuf {
        match &artifact.slot {
            None => self.stage.join(index.to_string()),
            Some(name) => artifact.path.with_file_name(name),
        }
    }

    fn install(
        &self,
        output: &Path,
        journal: &[Artifact],
        destinations: &[(&Path, Option<&[u8]>)],
    ) -> Result<(), CompileError> {
        let refuse = |error| output_error(output, error);
        File::create_new(self.stage.join(OWNER)).map_err(refuse)?;
        let mut description = JOURNAL_HEADER.to_vec();
        serde_json::to_writer(&mut description, journal)
            .map_err(|error| output_error(output, error))?;
        fs::write(self.stage.join(JOURNAL_PENDING), description).map_err(refuse)?;
        fs::rename(self.stage.join(JOURNAL_PENDING), self.stage.join("journal")).map_err(refuse)?;
        for (index, (artifact, (given, bytes))) in journal.iter().zip(destinations).enumerate() {
            let refuse = |error| output_error(given, error);
            let slot = self.slot(index, artifact);
            fs::create_dir(&slot).map_err(|error| match error.kind() {
                io::ErrorKind::AlreadyExists => output_error(
                    given,
                    format!(
                        "{} already exists; remove it if no publication is running",
                        slot.display()
                    ),
                ),
                _ => refuse(error),
            })?;
            // A slot beside another output is this transaction's only once it
            // has created it. Recovery cleans no slot it does not own.
            if artifact.slot.is_some() {
                if let Err(error) = File::create(self.stage.join(owned(index))) {
                    let _ = fs::remove_dir(&slot);
                    return Err(refuse(error));
                }
            }
            if artifact.had_file {
                fs::hard_link(&artifact.path, slot.join("old")).map_err(refuse)?;
            }
            if let Some(bytes) = bytes {
                let new = slot.join("new");
                fs::write(&new, bytes).map_err(refuse)?;
                fs::hard_link(&new, slot.join("install")).map_err(refuse)?;
            }
        }
        // A ready transaction has every backup and may have installed any
        // prefix of its outputs. Remove the marker only at the commit point.
        File::create(self.stage.join("ready")).map_err(refuse)?;
        for (index, (artifact, (given, _))) in journal.iter().zip(destinations).enumerate() {
            let refuse = |error| output_error(given, error);
            if artifact.replace {
                fs::rename(self.slot(index, artifact).join("install"), &artifact.path)
                    .map_err(refuse)?;
            } else if artifact.had_file {
                fs::remove_file(&artifact.path).map_err(refuse)?;
            }
        }
        fs::remove_file(self.stage.join("ready")).map_err(refuse)
    }

    fn read_journal(&self) -> io::Result<Option<(Slot, Vec<Artifact>)>> {
        let Some(stage) = Slot::open(&self.stage)? else {
            return Ok(None);
        };
        // Read-only is 0 on every platform the directory supports.
        let journal = match stage.directory.file("journal", 0) {
            Ok(mut file) => {
                // Only a file that begins with the header is read further.
                let mut header = Vec::new();
                (&mut file)
                    .take(JOURNAL_HEADER.len() as u64)
                    .read_to_end(&mut header)?;
                if header != JOURNAL_HEADER {
                    return Err(io::Error::other(format!(
                        "{} holds `journal`, which no publication wrote; \
                         move the directory aside if no publication is running",
                        self.stage.display()
                    )));
                }
                serde_json::from_reader::<_, Vec<Artifact>>(io::BufReader::new(file))?
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(error),
        };
        for artifact in &journal {
            if absolute_file(&artifact.path)? != artifact.path {
                return Err(io::Error::other(
                    "publication journal must name canonical outputs",
                ));
            }
            if let Some(name) = &artifact.slot {
                let rest = name.strip_prefix(SLOT_PREFIX).unwrap_or_default();
                if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                {
                    return Err(io::Error::other(format!(
                        "publication journal names slot `{name}`, which no publication writes"
                    )));
                }
            }
        }
        Ok(Some((stage, journal)))
    }

    /// The stage holds only what this writer creates, so recovery can remove
    /// it. Anything else (a backup another writer kept) is left as found.
    fn owned_stage(&self, stage: &Slot, journal: &[Artifact]) -> io::Result<()> {
        let names = stage.directory.names()?;
        // Read without following a link; any error is no proof of ownership.
        let owner = names.iter().any(|name| name == OWNER)
            && stage
                .directory
                .kind(OWNER)
                .is_ok_and(|kind| kind.regular && !kind.directory && kind.len == 0);
        let known = |name: &str| {
            if name == OWNER {
                return owner;
            }
            if journal.is_empty() {
                // A pending journal is this writer's only beside its marker;
                // its name and contents are no proof of whose it is.
                return name == JOURNAL_PENDING && owner;
            }
            let at = |prefix: &str, external: bool| {
                name.strip_prefix(prefix)
                    .and_then(|index| index.parse::<usize>().ok())
                    .filter(|index| name == format!("{prefix}{index}"))
                    .and_then(|index| journal.get(index))
                    .is_some_and(|artifact| artifact.slot.is_some() == external)
            };
            matches!(name, "journal" | "ready") || at("owned-", true) || at("", false)
        };
        match names.iter().find(|name| !known(name)) {
            None => Ok(()),
            Some(name) => Err(io::Error::other(format!(
                "{} holds `{name}`, which no publication wrote; \
                 move the directory aside if no publication is running",
                self.stage.display()
            ))),
        }
    }

    fn recover(&self, locked: &BTreeSet<PathBuf>) -> io::Result<()> {
        let Some((stage, journal)) = self.read_journal()? else {
            return Ok(());
        };
        if journal
            .iter()
            .any(|artifact| !locked.contains(&artifact.path))
        {
            return Err(io::Error::other(
                "publication journal changed while locking outputs; retry",
            ));
        }
        // Nothing is unlinked unless every entry is this writer's.
        self.owned_stage(&stage, &journal)?;
        let slots = self.open_slots(&stage, &journal)?;
        if identity(&stage.directory, "ready")?.is_some() {
            if journal.is_empty() {
                return Err(io::Error::other(
                    "publication recovery is missing its journal",
                ));
            }
            let restores = journal.iter().zip(&slots).map(|(artifact, slot)| {
                let slot = slot.as_ref().ok_or_else(|| io::Error::other("publication recovery is missing a slot"))?;
                let (parent, name) = parent_and_name(&artifact.path)?;
                let required = |name| identity(&slot.directory, name)?.ok_or_else(|| {
                    io::Error::other(format!("publication recovery is missing `{name}` in {}", slot.path.display()))
                });
                let before = artifact.had_file.then(|| required("old")).transpose()?;
                let after = artifact.replace.then(|| required("new")).transpose()?;
                let current = identity(&parent, name)?;
                if current != before && current != after {
                    return Err(io::Error::other(format!(
                        "{} changed after publication started; restore the recorded output before retrying",
                        artifact.path.display(),
                    )));
                }
                Ok((artifact, slot, parent, name, current != before))
            }).collect::<io::Result<Vec<_>>>()?;
            for (artifact, slot, parent, name, _) in restores
                .into_iter()
                .rev()
                .filter(|(_, _, _, _, restore)| *restore)
            {
                if artifact.had_file {
                    // Keep the original backup until all files are restored,
                    // so another interruption can repeat the rollback.
                    slot.restore(&parent, name, &artifact.path)?;
                } else if artifact.replace {
                    missing_ok(parent.unlink(name))?;
                }
            }
            stage.directory.unlink("ready")?;
        }
        self.clean(stage, &journal, slots)
    }

    fn open_slots(&self, stage: &Slot, journal: &[Artifact]) -> io::Result<Vec<Option<Slot>>> {
        journal
            .iter()
            .enumerate()
            .map(|(index, artifact)| {
                if artifact.slot.is_some() && identity(&stage.directory, &owned(index))?.is_none() {
                    return Ok(None);
                }
                Slot::open(&self.slot(index, artifact))
            })
            .collect()
    }

    fn clean_committed(&self, journal: &[Artifact]) -> io::Result<()> {
        let Some(stage) = Slot::open(&self.stage)? else {
            return Ok(());
        };
        self.owned_stage(&stage, journal)?;
        let slots = self.open_slots(&stage, journal)?;
        self.clean(stage, journal, slots)
    }

    fn clean(&self, stage: Slot, journal: &[Artifact], slots: Vec<Option<Slot>>) -> io::Result<()> {
        for (index, (artifact, slot)) in journal.iter().zip(slots).enumerate() {
            match slot {
                Some(slot) => {
                    for name in ["old", "new", "install", "undo"] {
                        missing_ok(slot.directory.unlink(name))?;
                    }
                    slot.remove()?;
                }
                // An interruption between creating this transaction's slot and
                // recording it leaves the slot empty. Removing an empty
                // directory loses nothing; one with entries is left as found.
                None if artifact.slot.is_some() => {
                    let _ = parent_and_name(&self.slot(index, artifact))
                        .and_then(|(parent, name)| parent.remove_dir(name));
                }
                None => {}
            }
        }
        for index in 0..journal.len() {
            missing_ok(stage.directory.unlink(&owned(index)))?;
        }
        // The marker goes last, so an interrupted cleanup still owns the rest.
        for name in [JOURNAL_PENDING, "journal", OWNER] {
            missing_ok(stage.directory.unlink(name))?;
        }
        stage.remove()
    }
}

/// The stage's record that this transaction created the slot at `index`.
fn owned(index: usize) -> String {
    format!("owned-{index}")
}

fn parent_and_name(path: &Path) -> io::Result<(Directory, &str)> {
    let parent = path
        .parent()
        .and_then(Path::to_str)
        .ok_or_else(|| io::Error::other("publication output needs a UTF-8 parent"))?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| io::Error::other("publication output needs a UTF-8 file name"))?;
    Ok((Directory::root(parent, false)?, name))
}

struct Slot {
    path: PathBuf,
    parent: Directory,
    directory: Directory,
}

impl Slot {
    fn open(path: &Path) -> io::Result<Option<Self>> {
        let result = (|| {
            let (parent, name) = parent_and_name(path)?;
            let directory = parent.child(name, false)?;
            Ok(Self {
                path: path.into(),
                parent,
                directory,
            })
        })();
        optional(result)
    }

    fn remove(self) -> io::Result<()> {
        let Self {
            path,
            parent,
            directory,
        } = self;
        drop(directory);
        #[cfg(unix)]
        return missing_ok(parent.remove_dir(path.file_name().unwrap().to_str().unwrap()));
        #[cfg(not(unix))]
        {
            drop(parent);
            missing_ok(fs::remove_dir(path))
        }
    }

    fn restore(&self, parent: &Directory, name: &str, path: &Path) -> io::Result<()> {
        missing_ok(self.directory.unlink("undo"))?;
        #[cfg(unix)]
        {
            let _ = path;
            self.directory.link("old", "undo")?;
            self.directory.rename("undo", parent, name)?;
        }
        #[cfg(not(unix))]
        {
            let _ = (parent, name);
            fs::hard_link(self.path.join("old"), self.path.join("undo"))?;
            fs::rename(self.path.join("undo"), path)?;
        }
        missing_ok(self.directory.unlink("undo"))
    }
}

fn identity(dir: &Directory, name: &str) -> io::Result<Option<(u64, u64)>> {
    optional(dir.kind(name).and_then(|kind| {
        if kind.regular {
            Ok(kind.identity)
        } else {
            Err(io::Error::other(format!("`{name}` must be a regular file")))
        }
    }))
}

fn optional<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        result => result.map(Some),
    }
}

fn missing_ok(result: io::Result<()>) -> io::Result<()> {
    optional(result).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The marker exists before the pending journal is written: a write that
    /// fails leaves a stage recovery can prove is this writer's.
    #[test]
    fn install_marks_the_stage_before_writing_its_pending_journal() {
        let stage = std::env::temp_dir().join(format!(
            "exact-publication-order-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
        ));
        fs::create_dir(&stage).unwrap();
        fs::create_dir(stage.join(JOURNAL_PENDING)).unwrap();
        let transaction = Transaction {
            stage: stage.clone(),
        };
        let result = transaction.install(&stage.join("app.plan"), &[], &[]);
        let marker = fs::symlink_metadata(stage.join(OWNER));
        fs::remove_dir_all(&stage).unwrap();
        assert!(result.is_err(), "the pending journal is a directory");
        let marker = marker.expect("the marker precedes the pending journal");
        assert!(marker.is_file() && marker.len() == 0, "{marker:?}");
    }
}
