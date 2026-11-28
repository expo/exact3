//! The run-file descriptors a handle holds (LLP 1172.026.004.002.001 §1, item 5, and §5):
//! at most `CAP` at once, the least recently used closed first. A closed file is opened
//! again by its name at its next use, and is the same file: the device and inode its
//! descriptor had are kept when it is closed and compared, by `fstat`, at the reopen.
//! The logs, the slots and the lease are apart from the cap.
use super::volume::{Contents, Volume};
use super::*;
use std::os::unix::fs::MetadataExt;

/// Run-file descriptors a handle holds at once. A gather or range at 24,000 mixed rows
/// and at 512,000 control rows touches fewer run files than this, so it reopens none
/// inside the call.
pub(super) const CAP: usize = 32;

/// A file's descriptor: opened at the file's first use in the session, closed when the
/// cap needs its place, and opened again by name at its next use.
#[derive(Default)]
pub(super) struct Descriptor {
    file: std::cell::OnceCell<File>,
    /// Whether the cap closed it, and the device and inode of the file it had then.
    closed: bool,
    identity: Option<(u64, u64)>,
    /// The handle's count of uses at this file's last one; zero before its first.
    used: u64,
}
impl From<File> for Descriptor {
    fn from(file: File) -> Self {
        Self {
            file: file.into(),
            ..Self::default()
        }
    }
}
impl Descriptor {
    pub(super) fn is_open(&self) -> bool {
        self.file.get().is_some()
    }
    /// Whether the cap closed it, to be opened again at its next use.
    #[cfg(test)]
    pub(super) fn is_closed(&self) -> bool {
        !self.is_open() && self.closed
    }
}

/// A file's descriptor, opened for reading and writing at its first use, or opened again
/// after the cap closed it. A reopen that finds the name missing or another file there is
/// refused as missing: the file this session checked is no longer at its name.
pub(super) fn opened<'a>(d: &'a Descriptor, path: &Path) -> io::Result<&'a File> {
    if let Some(f) = d.file.get() {
        return Ok(f);
    }
    let f = OpenOptions::new().read(true).write(true).open(path)?;
    names::tally(path, names::Op::Open);
    if let Some(kept) = d.identity {
        let m = f.metadata()?;
        if (m.dev(), m.ino()) != kept {
            let leaf = path.file_name().unwrap_or_default().to_string_lossy();
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("{leaf} names another file than the one this session opened"),
            ));
        }
    }
    Ok(d.file.get_or_init(|| f))
}

/// The run files whose descriptors are open, by last use.
#[derive(Default)]
pub(super) struct Handles {
    /// At most this many run-file descriptors: `CAP`, or another count a check sets.
    pub(super) cap: usize,
    uses: u64,
    /// The count of uses before the call under way began: a file used since is the call's.
    call: u64,
    open: BTreeMap<u64, u32>,
    /// Run files the call under way has used.
    #[cfg(any(test, feature = "observe"))]
    in_call: u64,
    #[cfg(any(test, feature = "observe"))]
    pub(super) seed: Seed,
}
/// The seeded mutations the descriptor checks refuse.
#[cfg(any(test, feature = "observe"))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Seed {
    #[default]
    None,
    /// No descriptor is closed, by the cap or at the process's limit.
    NoEviction,
    /// A reopen trusts the name: no identity is kept at the close.
    TrustsNames,
    /// A file made, a directory synced or the generator read is not tried again at the
    /// process's limit.
    NoCreateRetry,
}
impl Handles {
    pub(super) fn new() -> Self {
        Self {
            cap: CAP,
            ..Self::default()
        }
    }
    /// A call begins: the files it uses are closed only after every file it has not.
    pub(super) fn begin(&mut self) {
        self.call = self.uses;
        #[cfg(any(test, feature = "observe"))]
        {
            self.in_call = 0;
        }
    }
}

/// Whether the open failed for the process's or the system's descriptor limit.
pub(super) fn exhausted(e: &io::Error) -> bool {
    let limits = [rustix::io::Errno::MFILE, rustix::io::Errno::NFILE];
    limits
        .iter()
        .any(|l| e.raw_os_error() == Some(l.raw_os_error()))
}

impl Volume {
    /// Opens run file `n`'s descriptor for a use, closing the least recently used first
    /// where the cap is reached. A log's, a file's whose first write is to come (`make`
    /// placed it), and a number the volume does not hold, pass.
    pub(super) fn hold(&mut self, n: u32) -> io::Result<()> {
        let Some(e) = self.files.get(&n) else {
            return Ok(());
        };
        if matches!(e.contents, Contents::Log(_) | Contents::Empty) {
            return Ok(());
        }
        let (open, used) = (e.file.is_open(), e.file.used);
        self.handles.uses += 1;
        let uses = self.handles.uses;
        if used <= self.handles.call {
            self.first_in_call();
        }
        self.handles.open.remove(&used);
        if !open {
            self.room_for_one();
            if let Err(e) = self.reopen(n) {
                if !exhausted(&e) {
                    return Err(e);
                }
                let closed = self.relieve();
                self.reopen(n).map_err(|e| match exhausted(&e) {
                    true => io::Error::new(
                        e.kind(),
                        format!(
                            "the process's descriptor limit refused run file {n} after the \
                             store closed {closed} of its own ({e}); raise the limit or close \
                             descriptors the app holds"
                        ),
                    ),
                    false => e,
                })?;
            }
        }
        self.place(n, uses);
        Ok(())
    }
    /// The process's limit refused an open: every run-file descriptor the call has not used
    /// closes, or where there is none, every one it has. Answers how many closed.
    fn relieve(&mut self) -> usize {
        match self.room(0, false) {
            0 => self.room(0, true),
            closed => closed,
        }
    }
    /// Runs `op`, one file operation that opens a descriptor apart from the run files' (a
    /// file made, a directory opened to sync it, the kernel's generator), or a staged file's
    /// whole publication, which is whole again when run twice. Where the process's limit
    /// refuses its open, run-file descriptors close as at a run file's open and `op` runs
    /// once more; a second refusal fails the call as any failed operation does, stopping the
    /// writer after the call's first visible write.
    pub(super) fn opening<T>(
        &mut self,
        what: &str,
        mut op: impl FnMut(&mut Names) -> io::Result<T>,
    ) -> io::Result<T> {
        #[cfg(any(test, feature = "observe"))]
        if self.handles.seed == Seed::NoCreateRetry {
            return op(&mut self.names);
        }
        self.names.at_limit = true;
        let first = op(&mut self.names);
        let again = match first {
            Err(e) if exhausted(&e) => {
                let closed = self.relieve();
                (closed, op(&mut self.names))
            }
            done => (0, done),
        };
        self.names.at_limit = false;
        let (closed, result) = again;
        result.map_err(|e| match exhausted(&e) {
            true => {
                let e = io::Error::new(
                    e.kind(),
                    format!(
                        "the process's descriptor limit refused {what} after the store closed \
                         {closed} of its own ({e}); raise the limit or close descriptors the \
                         app holds"
                    ),
                );
                self.names.fail(&e);
                e
            }
            false => e,
        })
    }
    /// Lists directory `dir`, at the limit as `opening` does.
    pub(super) fn listing(&mut self, dir: PathBuf) -> io::Result<fs::ReadDir> {
        self.opening("a directory to list", |_| fs::read_dir(&dir))
    }
    /// Opens directory `dir` to sync it, at the limit as `opening` does.
    pub(super) fn sync_directory(&mut self, dir: PathBuf) -> io::Result<()> {
        self.opening("a directory to sync", |n| n.directory(&dir))
    }
    /// Publishes the selector's `bytes` in `partition`: staged, synced, renamed and its
    /// directory synced, at the limit as `opening` does.
    pub(super) fn publish_selector(&mut self, partition: &Path, bytes: &[u8]) -> io::Result<()> {
        let to = partition.join("selector");
        self.opening("the selector", |n| n.bytes(&to, bytes))
    }
    /// Unlinks `name` and syncs its directory; only the sync opens a descriptor.
    pub(super) fn retire(&mut self, name: &Path) -> io::Result<()> {
        exact_store_files::NativeNames::unlink(&mut self.names, &name.to_owned())?;
        self.sync_directory(name.parent().ok_or(io::ErrorKind::InvalidInput)?.to_owned())?;
        #[cfg(feature = "observe")]
        {
            self.retirements += 1;
        }
        Ok(())
    }
    /// Places run file `n`, whose descriptor is open, last in the order of use.
    fn place(&mut self, n: u32, uses: u64) {
        if let Some(e) = self.files.get_mut(&n) {
            e.file.used = uses;
        }
        self.handles.open.insert(uses, n);
        self.counted();
    }
    /// A run file `make` just made, its descriptor open: placed as a use.
    pub(super) fn made_run(&mut self, n: u32) {
        self.first_in_call();
        self.handles.uses += 1;
        self.place(n, self.handles.uses);
    }
    /// Counts a run file the call under way uses for the first time.
    #[inline(always)]
    fn first_in_call(&mut self) {
        #[cfg(any(test, feature = "observe"))]
        {
            self.handles.in_call += 1;
            let most = &mut self.names.io.most_call_files;
            *most = (*most).max(self.handles.in_call);
        }
    }
    fn reopen(&mut self, n: u32) -> io::Result<()> {
        let e = self.files.get(&n).ok_or(io::ErrorKind::NotFound)?;
        #[cfg(any(test, feature = "observe"))]
        let again = e.file.closed;
        opened(&e.file, &e.path)?;
        #[cfg(any(test, feature = "observe"))]
        {
            self.names.io.run_opens += 1;
            self.names.io.reopens += u64::from(again);
        }
        Ok(())
    }
    /// Makes room for one more run-file descriptor under the cap.
    pub(super) fn room_for_one(&mut self) {
        self.room(self.handles.cap.saturating_sub(1), true);
    }
    /// Closes the least recently used run-file descriptors until at most `keep` are open:
    /// first those the call under way has not used, then, where `in_call`, those it has.
    /// One with writes not yet synced stays open, as a file is synced through the
    /// descriptor that wrote it; so does one whose identity `fstat` cannot read, since a
    /// reopen could not be checked. Answers how many it closed.
    pub(super) fn room(&mut self, keep: usize, in_call: bool) -> usize {
        let mut closed = 0;
        #[cfg(any(test, feature = "observe"))]
        if self.handles.seed == Seed::NoEviction {
            return 0;
        }
        for call in [false, true].into_iter().take(1 + usize::from(in_call)) {
            if self.handles.open.len() <= keep {
                break;
            }
            let order: Vec<(u64, u32)> = self.handles.open.iter().map(|(&u, &n)| (u, n)).collect();
            for (used, n) in order {
                if self.handles.open.len() <= keep {
                    break;
                }
                if (used > self.handles.call) != call {
                    continue;
                }
                let Some(e) = self.files.get_mut(&n) else {
                    self.handles.open.remove(&used);
                    continue;
                };
                if !e.synced {
                    continue;
                }
                let Some(Ok(m)) = e.file.file.get().map(File::metadata) else {
                    continue;
                };
                self.handles.open.remove(&used);
                e.file.file.take();
                (e.file.closed, e.file.identity) = (true, Some((m.dev(), m.ino())));
                #[cfg(any(test, feature = "observe"))]
                if self.handles.seed == Seed::TrustsNames {
                    e.file.identity = None;
                }
                closed += 1;
                #[cfg(any(test, feature = "observe"))]
                {
                    self.names.io.closes += 1;
                    self.names.io.call_closes += u64::from(call);
                }
            }
        }
        closed
    }
    /// Staged run file `n`, nothing written to it, closes its descriptor: its first use
    /// opens it again by name, and the device and inode kept here check it is the same.
    pub(super) fn close_staged(&mut self, n: u32) -> io::Result<()> {
        let Some(e) = self.files.get_mut(&n) else {
            return Ok(());
        };
        let Some(f) = e.file.file.get() else {
            return Ok(());
        };
        let m = f.metadata()?;
        self.handles.open.remove(&e.file.used);
        e.file.file.take();
        (e.file.closed, e.file.identity) = (true, Some((m.dev(), m.ino())));
        Ok(())
    }
    /// Run file `n` is leaving the volume: its place in the order goes with it.
    pub(super) fn forget(&mut self, n: u32) {
        if let Some(e) = self.files.get(&n) {
            self.handles.open.remove(&e.file.used);
        }
    }
    /// Records the descriptors the handle holds now, where more than any count before.
    #[inline(always)]
    pub(super) fn counted(&mut self) {
        #[cfg(any(test, feature = "observe"))]
        {
            let now = self.descriptors();
            self.names.io.most_descriptors = self.names.io.most_descriptors.max(now);
        }
    }
    /// The descriptors the handle holds: the lease, the slots and every file's open one.
    #[cfg(any(test, feature = "observe"))]
    pub(super) fn descriptors(&self) -> u64 {
        let files = self.files.values().filter(|e| e.file.is_open()).count();
        2 + files as u64
    }
}
