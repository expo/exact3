//! Retirement (LLP 1172.026.004.002.003 §10). A retired file is unlinked with no directory
//! sync of its own: the next directory sync of the incarnation, made for any reason (a
//! staging's, a freeze's, a recovery's), carries it. The worker syncs the directory itself
//! before an unlink that would leave more than 4 files or 16 MiB of unlinked lengths
//! outstanding, at once after an unlink of a file over 16 MiB, and at idle and close when
//! anything is outstanding.
//!
//! The outstanding set lives here, in memory only. A cut before the sync that carries an
//! unlink may bring its name back: the file is whole and no selectable root names it, and
//! its number is below the next file number every later root carries, so nothing is made
//! at it; the next session's sweep removes it (LLP 1172.026.004.002.001 §3, §5).
use super::volume::{Contents, Volume};
use super::*;

/// Unlinked files outstanding after any call, at most.
pub(super) const FILES: usize = 4;
/// Unlinked lengths outstanding after any call, at most; a file over it is synced at once.
pub(super) const BYTES: u64 = 16 << 20;

/// The names unlinked that no directory sync has carried yet.
#[derive(Default)]
pub(crate) struct Unlinked {
    /// Each one's name and length.
    names: Vec<(PathBuf, u64)>,
    #[cfg(any(test, feature = "observe"))]
    counts: crate::Retired,
}

impl Volume {
    /// Unlinks retired file `n`, at `path`. A directory sync comes first where this unlink
    /// would pass the cap, and after it where the file is over 16 MiB; otherwise none.
    pub(super) fn retire(&mut self, n: u32, path: &Path) -> io::Result<()> {
        let length = self.retired_length(n, path)?;
        let files = self.unlinked.names.len() + 1;
        let bytes = self.unlinked.names.iter().map(|u| u.1).sum::<u64>() + length;
        let cap = match self.seeded_with("FifthUnlinked") {
            true => (FILES + 1, u64::MAX),
            false => (FILES, BYTES),
        };
        if (files > cap.0 || bytes > cap.1) && !self.unlinked.names.is_empty() {
            self.carry_unlinked()?;
        }
        exact_store_files::NativeNames::unlink(&mut self.names, &path.to_owned())?;
        self.unlinked.names.push((path.to_owned(), length));
        #[cfg(any(test, feature = "observe"))]
        {
            self.unlinked.counts.unlinked += 1;
        }
        if length > BYTES || self.seeded_with("UnlinkSynced") {
            self.carry_unlinked()?;
        }
        Ok(())
    }

    /// The length a retired file holds on the medium: a log's allocation, a run file's
    /// length as this session knows it, or asked by its name where it never asked.
    fn retired_length(&self, n: u32, path: &Path) -> io::Result<u64> {
        let e = self.files.get(&n).ok_or(io::ErrorKind::NotFound)?;
        match (&e.contents, e.length) {
            (Contents::Log(l), _) => Ok(l.allocated.max(l.physical)),
            (_, Some(length)) => Ok(length),
            (_, None) => {
                names::tally(path, names::Op::Length);
                Ok(fs::metadata(path)?.len())
            }
        }
    }

    /// Retirement's own directory sync, where an unlink is outstanding. Its failure stops
    /// the writer, as any failed directory sync after a visible write does (LLP
    /// 1172.026.004.002.001 §4). A staging's sync that carries unlinks keeps its own rule:
    /// its failure refuses the staging and stops nothing, and the unlinks stay outstanding.
    pub(super) fn carry_unlinked(&mut self) -> io::Result<()> {
        if self.unlinked.names.is_empty() {
            return Ok(());
        }
        self.names.arm();
        let dir = self.dir.clone();
        self.opening("a directory to sync", |n| n.directory(&dir))?;
        self.carried(&dir, true);
        Ok(())
    }

    /// A directory sync of `dir` completed: it carries every unlink outstanding in it.
    /// `own` where retirement made it.
    pub(super) fn carried(&mut self, dir: &Path, own: bool) {
        if dir != self.dir {
            return;
        }
        let _carried = std::mem::take(&mut self.unlinked.names).len() as u64;
        #[cfg(any(test, feature = "observe"))]
        {
            let c = &mut self.unlinked.counts;
            match own {
                true => (c.synced, c.syncs) = (c.synced + _carried, c.syncs + 1),
                false => c.carried += _carried,
            }
        }
        let _ = own;
    }

    /// The worker reached idle: an outstanding unlink is carried now, unless seeded.
    pub(super) fn idle_unlinked(&mut self) -> io::Result<()> {
        #[cfg(any(test, feature = "observe"))]
        {
            self.unlinked.counts.idles += 1;
        }
        self.rest_unlinked()
    }

    /// Idle or close: an outstanding unlink is carried now, unless seeded.
    pub(super) fn rest_unlinked(&mut self) -> io::Result<()> {
        match self.seeded_with("IdleKeepsUnlinked") {
            true => Ok(()),
            false => self.carry_unlinked(),
        }
    }

    /// The lengths of the retired files whose unlinks no directory sync has carried: held
    /// until one does, since a cut can return them (seeded: none).
    pub(super) fn unlinked_bytes(&self) -> u64 {
        if self.seeded("HeldWithoutUnlinked") {
            return 0;
        }
        self.unlinked.names.iter().map(|u| u.1).sum()
    }

    /// Counts a directory sync retirement made to carry a sweep's unlinks.
    #[inline(always)]
    pub(super) fn swept_sync(&mut self) {
        #[cfg(any(test, feature = "observe"))]
        {
            self.unlinked.counts.syncs += 1;
        }
    }

    /// What retirement did, and the names outstanding with their lengths.
    #[cfg(any(test, feature = "observe"))]
    pub(super) fn retired(&self) -> (crate::Retired, Vec<(String, u64)>) {
        let leaf = |p: &PathBuf| p.file_name().unwrap_or_default().to_string_lossy().into();
        let names = self.unlinked.names.iter().map(|(p, l)| (leaf(p), *l));
        (self.unlinked.counts, names.collect())
    }
}
