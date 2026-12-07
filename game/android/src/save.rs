//! Atomic monotonic `(mount_id, save_seq)` save writer implementing
//! `exact_game_mount::FrameHost::envelope` (`LLP 1183.014` N8, LLP 1183.026 A5).

use exact_game_host::Refusal;
use std::fs;
use std::io::{self, ErrorKind, Read};
use std::path::{Path, PathBuf};

/// Monotonic save sequence identifier preventing stale mounts/writers from
/// overwriting a newer save envelope.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct SaveSeq {
    pub mount_id: u64,
    pub seq: u64,
}

/// The envelope begins with this magic, then the mount and sequence numbers
/// as little-endian `u64`s; the save's bytes follow.
const MAGIC: [u8; 8] = *b"\x89EXSAVE\n";
const HEADER_LEN: usize = MAGIC.len() + 16;

/// Reads at most the header from the start of a published envelope.
fn read_header(reader: impl Read) -> io::Result<Vec<u8>> {
    let mut header = Vec::with_capacity(HEADER_LEN);
    reader.take(HEADER_LEN as u64).read_to_end(&mut header)?;
    Ok(header)
}

fn parse_header(bytes: &[u8]) -> Option<SaveSeq> {
    let header = bytes.get(..HEADER_LEN)?.strip_prefix(&MAGIC)?;
    let number = |at: usize| Some(u64::from_le_bytes(header.get(at..at + 8)?.try_into().ok()?));
    Some(SaveSeq {
        mount_id: number(0)?,
        seq: number(8)?,
    })
}

fn missing<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        other => other.map(Some),
    }
}

/// What a mount opens with: the published save's bytes, and the number its
/// envelopes carry, which no other mount of the game was given.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mounted {
    pub kept: Option<Vec<u8>>,
    pub mount_id: u64,
}

/// Writes numbered save envelopes atomically via temp-file + rename and sets
/// refused/corrupt envelopes aside without clobbering good data. The envelope
/// `<game>.envelope` holds number and bytes, so one rename publishes both.
/// Every writer of one game, in this process or another, holds the game's
/// lock file while it reads the persisted number and publishes, so a stale
/// writer never replaces a newer save. Under that lock a legacy pair (opaque
/// bytes in `<game>.save`, the number in `<game>.seq`) newer than the
/// envelope is published as one, and the pair is then removed.
#[derive(Clone, Debug)]
pub struct AtomicSaveWriter {
    dir: PathBuf,
    game_name: String,
    last_written: SaveSeq,
}

impl AtomicSaveWriter {
    pub fn open(dir: impl AsRef<Path>, game_name: impl Into<String>) -> Result<Self, Refusal> {
        let dir = dir.as_ref().to_path_buf();
        fs::create_dir_all(&dir)
            .map_err(|e| Refusal(format!("create Android save dir failed: {e}")))?;
        let mut writer = Self {
            dir,
            game_name: game_name.into(),
            last_written: SaveSeq::default(),
        };
        let _lock = writer.lock()?;
        writer.last_written = writer.persisted(read_header)?;
        Ok(writer)
    }

    /// Opens the game's saves for a new mount. Under one hold of the game's
    /// lock it reads the published envelope and reserves the mount's number:
    /// one past every number reserved or published before, recorded in
    /// `<game>.mounts`. Two Activities opening one game together therefore
    /// write under different numbers, and the later one's saves stay newer.
    pub fn open_mount(
        dir: impl AsRef<Path>,
        game_name: impl Into<String>,
    ) -> Result<(Self, Mounted), Refusal> {
        let mut writer = Self::open(dir, game_name)?;
        let _lock = writer.lock()?;
        writer.last_written = writer.persisted(read_header)?;
        let kept = writer.read_latest();
        let path = writer.path("mounts");
        let text = missing(fs::read_to_string(&path)).map_err(|e| writer.refused("mounts", e))?;
        let reserved = match text {
            None => 0,
            Some(text) => text
                .strip_suffix('\n')
                .and_then(|line| line.parse::<u64>().ok())
                .ok_or_else(|| {
                    Refusal(format!(
                        "{} is not a number line; remove it and reopen the game",
                        path.display()
                    ))
                })?,
        };
        let mount_id = reserved
            .max(writer.last_written.mount_id)
            .checked_add(1)
            .ok_or_else(|| Refusal("mount numbers exhausted; clear the game's saves".into()))?;
        let tmp = writer.path("mounts.tmp");
        fs::write(&tmp, format!("{mount_id}\n"))
            .map_err(|e| Refusal(format!("write the mount reservation failed: {e}")))?;
        fs::rename(&tmp, &path)
            .map_err(|e| Refusal(format!("rename the mount reservation failed: {e}")))?;
        Ok((writer, Mounted { kept, mount_id }))
    }

    pub fn last_written(&self) -> SaveSeq {
        self.last_written
    }

    fn path(&self, suffix: &str) -> PathBuf {
        self.dir.join(format!("{}.{suffix}", self.game_name))
    }

    fn aside_path(&self, seq: SaveSeq) -> PathBuf {
        self.path(&format!("aside-{}-{}.save", seq.mount_id, seq.seq))
    }

    fn refused(&self, suffix: &str, e: impl std::fmt::Display) -> Refusal {
        Refusal(format!("read {} failed: {e}", self.path(suffix).display()))
    }

    /// The number of the published envelope, read by `read`.
    fn published(
        &self,
        read: impl FnOnce(fs::File) -> io::Result<Vec<u8>>,
    ) -> Result<Option<SaveSeq>, Refusal> {
        let Some(file) = missing(fs::File::open(self.path("envelope")))
            .map_err(|e| self.refused("envelope", e))?
        else {
            return Ok(None);
        };
        let header = read(file).map_err(|e| self.refused("envelope", e))?;
        parse_header(&header).map(Some).ok_or_else(|| {
            Refusal(format!(
                "{} does not begin with its save header; set it aside and reopen the game",
                self.path("envelope").display()
            ))
        })
    }

    /// The legacy pair's number, zero when only its bytes were written.
    fn legacy(&self) -> Result<Option<SaveSeq>, Refusal> {
        let text =
            missing(fs::read_to_string(self.path("seq"))).map_err(|e| self.refused("seq", e))?;
        let Some(text) = text else {
            let bytes =
                missing(fs::metadata(self.path("save"))).map_err(|e| self.refused("save", e))?;
            return Ok(bytes.map(|_| SaveSeq::default()));
        };
        let parsed = text
            .strip_suffix('\n')
            .and_then(|line| line.split_once(':'))
            .and_then(|(mount, seq)| Some((mount.parse().ok()?, seq.parse().ok()?)));
        let (mount_id, seq) = parsed.ok_or_else(|| {
            Refusal(format!(
                "{} is not a `mount:seq` line; set the legacy save aside and reopen the game",
                self.path("seq").display()
            ))
        })?;
        Ok(Some(SaveSeq { mount_id, seq }))
    }

    /// The persisted number, after publishing a newer legacy pair. Called
    /// only under the game's lock.
    fn persisted(
        &self,
        read: impl FnOnce(fs::File) -> io::Result<Vec<u8>>,
    ) -> Result<SaveSeq, Refusal> {
        let published = self.published(read)?;
        let Some(legacy) = self.legacy()? else {
            return Ok(published.unwrap_or_default());
        };
        if published.is_none_or(|published| legacy > published) {
            let bytes = fs::read(self.path("save")).map_err(|e| self.refused("save", e))?;
            self.publish(legacy, &bytes)?;
        }
        // The sidecar marks the pair, so it goes first.
        for suffix in ["seq", "save"] {
            missing(fs::remove_file(self.path(suffix)))
                .map_err(|e| Refusal(format!("remove the migrated legacy save failed: {e}")))?;
        }
        Ok(published.map_or(legacy, |published| published.max(legacy)))
    }

    fn publish(&self, seq: SaveSeq, bytes: &[u8]) -> Result<(), Refusal> {
        let mut envelope = Vec::with_capacity(HEADER_LEN + bytes.len());
        envelope.extend_from_slice(&MAGIC);
        envelope.extend_from_slice(&seq.mount_id.to_le_bytes());
        envelope.extend_from_slice(&seq.seq.to_le_bytes());
        envelope.extend_from_slice(bytes);
        let tmp = self.path("envelope.tmp");
        fs::write(&tmp, envelope).map_err(|e| Refusal(format!("write temp save failed: {e}")))?;
        fs::rename(&tmp, self.path("envelope"))
            .map_err(|e| Refusal(format!("rename save failed: {e}")))
    }

    /// Holds the game's exclusive lock until the returned file is dropped.
    fn lock(&self) -> Result<fs::File, Refusal> {
        let file = fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.path("lock"))
            .map_err(|e| Refusal(format!("open Android save lock failed: {e}")))?;
        lock_exclusive(&file).map_err(|e| Refusal(format!("lock Android save failed: {e}")))?;
        Ok(file)
    }

    /// Writes `bytes` at `seq` atomically, refusing any `seq` at or below the
    /// newest persisted sequence. When `aside` is `Some(_)`, preserves the
    /// refused original bytes in a sidecar `.aside-*` file before returning.
    pub fn write_envelope(
        &mut self,
        seq: SaveSeq,
        bytes: &[u8],
        aside: Option<&Refusal>,
    ) -> Result<(), Refusal> {
        self.write_reading(seq, bytes, aside, read_header)
    }

    /// `read` reads the published envelope's header before publication.
    fn write_reading(
        &mut self,
        seq: SaveSeq,
        bytes: &[u8],
        aside: Option<&Refusal>,
        read: impl FnOnce(fs::File) -> io::Result<Vec<u8>>,
    ) -> Result<(), Refusal> {
        let _lock = self.lock()?;
        if let Some(_reason) = aside {
            let tmp = self.path("aside.tmp");
            fs::write(&tmp, bytes)
                .map_err(|e| Refusal(format!("write aside temp save failed: {e}")))?;
            fs::rename(&tmp, self.aside_path(seq))
                .map_err(|e| Refusal(format!("rename aside save failed: {e}")))?;
            return Ok(());
        }
        let newest = self.persisted(read)?.max(self.last_written);
        if seq <= newest {
            return Err(Refusal(format!(
                "refused stale save sequence {seq:?} (newest written is {newest:?})"
            )));
        }
        self.publish(seq, bytes)?;
        self.last_written = seq;
        Ok(())
    }

    pub fn read_latest(&self) -> Option<Vec<u8>> {
        let mut envelope = fs::read(self.path("envelope")).ok()?;
        parse_header(&envelope)?;
        Some(envelope.split_off(HEADER_LEN))
    }
}

#[cfg(any(target_os = "android", target_os = "linux"))]
fn lock_exclusive(file: &fs::File) -> io::Result<()> {
    loop {
        match rustix::fs::flock(file, rustix::fs::FlockOperation::LockExclusive) {
            Ok(()) => return Ok(()),
            Err(rustix::io::Errno::INTR) => continue,
            Err(err) => return Err(io::Error::from(err)),
        }
    }
}

#[cfg(not(any(target_os = "android", target_os = "linux")))]
fn lock_exclusive(file: &fs::File) -> io::Result<()> {
    file.lock()
}

#[cfg(test)]
#[path = "save_tests.rs"]
mod tests;
