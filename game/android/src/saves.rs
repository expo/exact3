//! Atomic numbered save envelope storage in Android private files (LLP 1183.014 N8, A14).
//!
//! Envelopes are written to a sibling temporary file and atomically renamed into
//! `<files_dir>/saves/<game>/save-<mount:016x>-<seq:016x>.ew01`. A writer refuses to
//! replace a later `(mount, seq)` pair, and a refused envelope is moved/written aside
//! under `aside/` without overwriting any previously set-aside bytes.

use exact_game_host::Refusal;
use std::fs;
use std::path::{Path, PathBuf};

/// Monotonic save sequence identifier `(mount, save)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct SaveNumber {
    pub mount: u64,
    pub save: u64,
}

/// Per-game private-directory envelope store enforcing N8 monotonic rename and A14 set-aside.
pub struct SaveStore {
    game_dir: PathBuf,
    aside_dir: PathBuf,
    mount_number: u64,
    next_save: u64,
}

impl SaveStore {
    /// Open or initialize the save directory for `game_name` under `files_dir`.
    pub fn open(files_dir: &Path, game_name: &str) -> Result<Self, Refusal> {
        let safe_name: String = game_name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let game_dir = files_dir.join("saves").join(safe_name);
        let aside_dir = game_dir.join("aside");
        fs::create_dir_all(&game_dir)
            .map_err(|e| Refusal(format!("create save directory: {e}")))?;
        fs::create_dir_all(&aside_dir)
            .map_err(|e| Refusal(format!("create aside directory: {e}")))?;
        let highest = Self::scan_highest(&game_dir)?;
        let mount_number = highest.map_or(1, |(n, _)| n.mount.saturating_add(1));
        Ok(Self {
            game_dir,
            aside_dir,
            mount_number,
            next_save: 1,
        })
    }

    pub fn mount_number(&self) -> u64 {
        self.mount_number
    }

    /// Read the highest-numbered valid save envelope currently on disk, if any.
    pub fn load_latest(&self) -> Result<Option<Vec<u8>>, Refusal> {
        let Some((_, path)) = Self::scan_highest(&self.game_dir)? else {
            return Ok(None);
        };
        fs::read(&path)
            .map(Some)
            .map_err(|e| Refusal(format!("read latest save envelope: {e}")))
    }

    /// Atomically write the next numbered save envelope, refusing to replace a later
    /// `(mount, save)` number already on disk (N8).
    pub fn write_save(&mut self, bytes: &[u8]) -> Result<SaveNumber, Refusal> {
        let number = SaveNumber {
            mount: self.mount_number,
            save: self.next_save,
        };
        if let Some((existing, _)) = Self::scan_highest(&self.game_dir)? {
            if existing >= number {
                return Err(Refusal(format!(
                    "refused stale save ({},{}) behind existing ({},{})",
                    number.mount, number.save, existing.mount, existing.save
                )));
            }
        }
        let final_name = format!("save-{:016x}-{:016x}.ew01", number.mount, number.save);
        let tmp_name = format!(".tmp-{:016x}-{:016x}.ew01", number.mount, number.save);
        let tmp_path = self.game_dir.join(tmp_name);
        let final_path = self.game_dir.join(final_name);
        fs::write(&tmp_path, bytes).map_err(|e| Refusal(format!("write temp save: {e}")))?;
        fs::rename(&tmp_path, &final_path)
            .map_err(|e| Refusal(format!("atomic rename save: {e}")))?;
        self.next_save = self.next_save.saturating_add(1);
        Ok(number)
    }

    /// Write a refused envelope aside under `aside/` without ever overwriting an existing
    /// set-aside file (N8, A14).
    pub fn set_aside(&mut self, bytes: &[u8], reason: &Refusal) -> Result<PathBuf, Refusal> {
        let mut seq = 1u64;
        loop {
            let candidate = self
                .aside_dir
                .join(format!("aside-{:016x}-{:06}.ew01", self.mount_number, seq));
            if !candidate.exists() {
                let tmp = self
                    .aside_dir
                    .join(format!(".tmp-aside-{:016x}-{:06}", self.mount_number, seq));
                fs::write(&tmp, bytes)
                    .map_err(|e| Refusal(format!("write set-aside bytes: {e}")))?;
                fs::rename(&tmp, &candidate)
                    .map_err(|e| Refusal(format!("rename set-aside bytes: {e}")))?;
                let note = candidate.with_extension("reason.txt");
                let _ = fs::write(note, &reason.0);
                return Ok(candidate);
            }
            seq = seq.saturating_add(1);
        }
    }

    /// Handle `FrameHost::envelope`: store normal save or set aside refused bytes.
    pub fn handle_envelope(
        &mut self,
        bytes: &[u8],
        aside: Option<&Refusal>,
    ) -> Result<(), Refusal> {
        if let Some(why) = aside {
            self.set_aside(bytes, why)?;
            Ok(())
        } else {
            self.write_save(bytes)?;
            Ok(())
        }
    }

    fn scan_highest(dir: &Path) -> Result<Option<(SaveNumber, PathBuf)>, Refusal> {
        let mut best: Option<(SaveNumber, PathBuf)> = None;
        let entries =
            fs::read_dir(dir).map_err(|e| Refusal(format!("scan save directory: {e}")))?;
        for entry in entries {
            let Ok(entry) = entry else { continue };
            let name = entry.file_name();
            let Some(s) = name.to_str() else { continue };
            if let Some(num) = parse_save_filename(s) {
                if best.as_ref().is_none_or(|(b, _)| num > *b) {
                    best = Some((num, entry.path()));
                }
            }
        }
        Ok(best)
    }
}

fn parse_save_filename(name: &str) -> Option<SaveNumber> {
    let rest = name.strip_prefix("save-")?.strip_suffix(".ew01")?;
    let (m, s) = rest.split_once('-')?;
    let mount = u64::from_str_radix(m, 16).ok()?;
    let save = u64::from_str_radix(s, 16).ok()?;
    Some(SaveNumber { mount, save })
}
