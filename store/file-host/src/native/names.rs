use super::*;
#[cfg(any(test, feature = "powercut-native"))]
use exact_store_faults::NativeOp;
use exact_store_files::NativeNames;
#[cfg(any(test, feature = "powercut-native"))]
use std::os::unix::fs::MetadataExt;
use std::os::unix::fs::OpenOptionsExt;

pub(super) fn sync(file: &File) -> io::Result<()> {
    #[cfg(target_vendor = "apple")]
    {
        rustix::fs::fcntl_fullfsync(file).map_err(Into::into)
    }
    #[cfg(not(target_vendor = "apple"))]
    {
        file.sync_data()
    }
}

/// The file operations the host makes that read, by the file they name: opens, positioned
/// reads and their bytes, length calls and directory listings; and the names it makes and
/// unlinks. Counted in development builds only (LLP 1177.010 W10).
#[cfg(any(test, feature = "observe"))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Count {
    pub opens: u64,
    pub reads: u64,
    pub read_bytes: u64,
    pub lengths: u64,
    pub listings: u64,
    pub creates: u64,
    pub unlinks: u64,
}
/// The counts by kind of file: the partition directory and format 1's names in it, the
/// selector, the slots, a manifest's name (`m` and a number, which no store of this
/// version makes), a log, a run file, the incarnation directory, and the kernel's
/// generator.
#[cfg(any(test, feature = "observe"))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Work {
    pub by: [Count; 8],
}
#[cfg(any(test, feature = "observe"))]
thread_local! {
    static WORK: std::cell::Cell<Work> = std::cell::Cell::new(Work::default());
}
/// A reading file operation, for the count.
#[derive(Clone, Copy)]
pub(super) enum Op {
    Open,
    Read(usize),
    Length,
    Listing,
    Create,
    Unlink,
}
/// Counts `op` on `path` in a development build; a production build counts nothing.
#[inline(always)]
pub(super) fn tally(_path: &Path, _op: Op) {
    #[cfg(any(test, feature = "observe"))]
    WORK.with(|w| {
        let mut x = w.get();
        let leaf = _path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        let own = super::volume::own_name(leaf);
        let kind = match leaf {
            "urandom" => 7,
            "selector" => 1,
            "0" if _path
                .parent()
                .and_then(|p| p.file_name())
                .is_some_and(|p| p.to_str().is_some_and(super::incarnation_name)) =>
            {
                2
            }
            _ if leaf
                .strip_prefix('m')
                .is_some_and(|n| n.parse::<u32>().is_ok()) =>
            {
                3
            }
            _ if own && leaf.starts_with('l') => 4,
            _ if own && leaf.starts_with('r') => 5,
            _ if super::incarnation_name(leaf) => 6,
            _ => 0,
        };
        let c = &mut x.by[kind];
        match _op {
            Op::Open => c.opens += 1,
            Op::Read(n) => (c.reads, c.read_bytes) = (c.reads + 1, c.read_bytes + n as u64),
            Op::Length => c.lengths += 1,
            Op::Listing => c.listings += 1,
            Op::Create => c.creates += 1,
            Op::Unlink => c.unlinks += 1,
        }
        w.set(x);
    });
}
/// The file operations counted on this thread since the last call.
#[cfg(any(test, feature = "observe"))]
pub fn take_work() -> Work {
    WORK.take()
}
/// A whole file read by name: an open, a length and a read, counted.
pub(super) fn read_whole(path: &Path) -> io::Result<Vec<u8>> {
    let b = fs::read(path);
    tally(path, Op::Open);
    tally(path, Op::Length);
    tally(path, Op::Read(b.as_ref().map_or(0, Vec::len)));
    b
}

/// A test fails the first operation this answers with an error kind, in every `Names` it shares.
#[cfg(test)]
pub(super) type Fault =
    std::rc::Rc<std::cell::RefCell<Option<Box<dyn FnMut(&NativeOp) -> Option<io::ErrorKind>>>>>;

#[cfg(feature = "powercut-native")]
pub(super) type Trace = std::sync::Arc<std::sync::Mutex<Vec<NativeOp>>>;

#[derive(Default)]
pub(super) struct Names {
    /// The stop record: the first failure at or after a call's first visible write, which
    /// every later call answers until reopen (LLP 1172.026.004.002.001 §4).
    stopped: Option<FileError>,
    /// Whether the call under way has made its first visible write.
    armed: bool,
    /// The call's first failed operation, which it answers even where the engine absorbed it.
    failed: Option<(io::ErrorKind, String)>,
    /// Files the call under way made, by their current names.
    pub made: Vec<PathBuf>,
    /// Whether an open the process's descriptor limit refuses is left to the caller, which
    /// closes run-file descriptors and tries once more, instead of failing the call.
    pub(super) at_limit: bool,
    /// The file operations of every `Names` a directory builds, in order.
    #[cfg(test)]
    pub events: std::rc::Rc<std::cell::RefCell<Vec<NativeOp>>>,
    #[cfg(feature = "powercut-native")]
    pub trace: Option<Trace>,
    #[cfg(test)]
    pub fail: Fault,
    #[cfg(test)]
    pub(super) advice_failure: Option<io::ErrorKind>,
    /// Syncs through a descriptor opened only to sync, shared like `fail`.
    #[cfg(test)]
    pub by_name: std::rc::Rc<std::cell::Cell<usize>>,
    /// The instruments' medium, shared like `fail`: syncs counted, free space charged.
    #[cfg(test)]
    pub medium: std::rc::Rc<std::cell::RefCell<super::explore_tests::Medium>>,
    #[cfg(any(test, feature = "observe"))]
    pub io: Io,
    /// While a check records them, the run files' positioned reads and advice, in order:
    /// whether advice, the file, the offset and the length.
    #[cfg(any(test, feature = "observe"))]
    pub calls: Option<crate::ReadTrace>,
    /// A check's own sequence of identities, shared like `fail`; zero draws from the kernel.
    #[cfg(any(test, feature = "observe"))]
    pub draws: std::sync::Arc<std::sync::atomic::AtomicU64>,
}
impl NativeNames for Names {
    type Name = PathBuf;
    type Error = io::Error;
    /// A descriptor opened only to sync can miss the writer's writeback error.
    fn sync_file(&mut self, _: &PathBuf) -> io::Result<()> {
        #[cfg(test)]
        self.by_name.set(self.by_name.get() + 1);
        Err(io::Error::other(
            "a staged file is synced through the descriptor that wrote it",
        ))
    }
    fn rename(&mut self, from: &PathBuf, to: &PathBuf) -> io::Result<()> {
        self.latch(|_n| {
            #[cfg(any(test, feature = "observe"))]
            {
                _n.io.renames += 1;
            }
            #[cfg(any(test, feature = "powercut-native"))]
            _n.record(|| {
                Ok(NativeOp::Rename(
                    fs::metadata(from)?.ino(),
                    from.clone(),
                    to.clone(),
                ))
            })?;
            #[cfg(test)]
            _n.medium.borrow_mut().release(to);
            fs::rename(from, to)?;
            for made in _n.made.iter_mut().filter(|p| *p == from) {
                made.clone_from(to);
            }
            Ok(())
        })
    }
    fn sync_parent(&mut self, name: &PathBuf) -> io::Result<()> {
        self.directory(name.parent().ok_or(io::ErrorKind::InvalidInput)?)
    }
    fn unlink(&mut self, name: &PathBuf) -> io::Result<()> {
        self.latch(|_n| {
            #[cfg(any(test, feature = "observe"))]
            {
                _n.io.unlinks += 1;
            }
            #[cfg(any(test, feature = "powercut-native"))]
            _n.record(|| Ok(NativeOp::Unlink(name.clone())))?;
            #[cfg(test)]
            _n.medium.borrow_mut().release(name);
            fs::remove_file(name)?;
            tally(name, Op::Unlink);
            _n.made.retain(|p| p != name);
            Ok(())
        })
    }
}
impl Names {
    #[cfg(any(test, feature = "powercut-native"))]
    fn record(&mut self, operation: impl FnOnce() -> io::Result<NativeOp>) -> io::Result<()> {
        #[cfg(feature = "powercut-native")]
        if let Some(trace) = &self.trace {
            trace.lock().unwrap().push(operation()?);
            return Ok(());
        }
        #[cfg(test)]
        self.note(operation()?)?;
        #[cfg(not(test))]
        let _ = operation;
        Ok(())
    }

    /// Every file operation answers the stop record, and its failure sets it once armed.
    fn latch<T>(&mut self, op: impl FnOnce(&mut Self) -> io::Result<T>) -> io::Result<T> {
        self.check()?;
        let result = op(self);
        match &result {
            Err(e) if self.at_limit && super::handles::exhausted(e) => {}
            Err(e) => self.fail(e),
            Ok(_) => {}
        }
        result
    }
    /// Reader-invisible work may fail without changing the call's failure or stop record.
    pub(super) fn optionally<T>(
        &mut self,
        op: impl FnOnce(&mut Self) -> io::Result<T>,
    ) -> io::Result<T> {
        self.check()?;
        op(self)
    }

    /// A failure stops the writer once the call has made its first visible write.
    pub fn fail(&mut self, e: &io::Error) {
        let first = e.to_string();
        if self.armed && self.stopped.is_none() {
            let text = format!(
                "the native writer stopped after a failed file operation ({first}); reopen the store"
            );
            self.stopped = Some(match e.kind() {
                io::ErrorKind::PermissionDenied => FileError::AccessDenied(text),
                _ => FileError::Host(text),
            });
        }
        self.failed.get_or_insert((e.kind(), first));
    }
    /// Marks the call's first visible write, before it is made.
    pub fn arm(&mut self) {
        self.armed = true;
    }
    pub fn armed(&self) -> bool {
        self.armed
    }
    /// The call's first failure, as a refusal before its first visible write.
    pub fn failed(&self) -> Option<Refusal> {
        let (kind, text) = self.failed.clone()?;
        Some(host_error(io::Error::new(kind, text)))
    }
    pub fn stop(&self) -> Option<Refusal> {
        self.check().err().map(host_error)
    }
    /// A call begins: it answers the stop record, and nothing of it is written yet.
    pub fn begin(&mut self) -> Result<(), Refusal> {
        self.stop().map_or(Ok(()), Err)?;
        self.armed = false;
        self.failed = None;
        self.made.clear();
        Ok(())
    }
    /// Every sync, directory sync and barrier the host issues passes here. The instruments
    /// answer it without reaching the disk; a production build issues it directly.
    #[inline(always)]
    fn synced(&mut self, issue: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
        #[cfg(test)]
        if self.medium.borrow_mut().sync() {
            return Ok(());
        }
        issue()
    }
    /// A read of a file's bytes or a directory's names, which the instruments can fail.
    #[inline(always)]
    pub fn read(&mut self, _path: &Path) -> io::Result<()> {
        #[cfg(any(test, feature = "powercut-native"))]
        if let Err(e) = self.record(|| Ok(NativeOp::Read(_path.to_owned()))) {
            #[cfg(test)]
            if self.medium.borrow().defect == super::explore_tests::Defect::ReadStops {
                self.armed = true;
            }
            self.fail(&e);
            return Err(e);
        }
        Ok(())
    }
    pub fn exists(&mut self, path: &Path) -> io::Result<bool> {
        self.metadata(path).map(|metadata| metadata.is_some())
    }
    pub(super) fn metadata(&mut self, path: &Path) -> io::Result<Option<std::fs::Metadata>> {
        #[cfg(any(test, feature = "powercut-native"))]
        self.record(|| Ok(NativeOp::Exists(path.to_owned())))?;
        match path.symlink_metadata() {
            Ok(meta) => Ok(Some(meta)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }
    /// Takes the exclusive lease on `path`, opened as `lease`.
    pub fn claim(&mut self, lease: File, _path: &Path) -> Result<Lease, Refusal> {
        #[cfg(any(test, feature = "powercut-native"))]
        self.record(|| Ok(NativeOp::Claim(_path.to_owned())))
            .map_err(host_error)?;
        Lease::claim(lease)
    }
    pub fn check(&self) -> io::Result<()> {
        let Some(stop) = &self.stopped else {
            return Ok(());
        };
        Err(match stop {
            FileError::AccessDenied(text) => {
                io::Error::new(io::ErrorKind::PermissionDenied, text.clone())
            }
            FileError::Host(text) => io::Error::other(text.clone()),
            FileError::NotFound => io::ErrorKind::NotFound.into(),
            FileError::ShortRead => io::ErrorKind::UnexpectedEof.into(),
            FileError::NoSpace => io::ErrorKind::StorageFull.into(),
        })
    }
    pub fn fresh(&mut self, path: &Path) -> io::Result<File> {
        self.latch(|_n| {
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(path)?;
            tally(path, Op::Create);
            _n.made.push(path.to_owned());
            #[cfg(any(test, feature = "powercut-native"))]
            _n.record(|| Ok(NativeOp::Create(file.metadata()?.ino(), path.to_owned())))?;
            Ok(file)
        })
    }
    pub fn resize(&mut self, file: &File, len: u64) -> io::Result<()> {
        self.latch(|names| names.try_resize(file, len))
    }

    /// Used without the call's latch only for optional, reader-invisible growth.
    pub(super) fn try_resize(&mut self, file: &File, len: u64) -> io::Result<()> {
        #[cfg(test)]
        self.medium.borrow_mut().grow(file, len)?;
        #[cfg(any(test, feature = "powercut-native"))]
        self.record(|| Ok(NativeOp::Truncate(file.metadata()?.ino(), len as usize)))?;
        file.set_len(len)
    }
    pub fn reserve_run(&mut self, file: &File, from: u64, end: u64) -> io::Result<()> {
        self.latch(|_n| {
            #[cfg(any(test, feature = "observe"))]
            {
                _n.io.run_allocations += 1;
                _n.io.run_allocated_bytes += end - from;
            }
            #[cfg(test)]
            if _n.medium.borrow().free.is_some() {
                return _n.medium.borrow_mut().grow(file, end);
            }
            allocate_run(file, from, end)
        })
    }
    pub fn mkdir(&mut self, dir: &Path) -> io::Result<()> {
        self.latch(|_n| {
            #[cfg(any(test, feature = "powercut-native"))]
            _n.record(|| Ok(NativeOp::Mkdir(dir.to_owned())))?;
            fs::create_dir(dir)
        })
    }
    pub fn rmdir(&mut self, dir: &Path) -> io::Result<()> {
        self.latch(|_n| {
            #[cfg(any(test, feature = "powercut-native"))]
            _n.record(|| Ok(NativeOp::Rmdir(dir.to_owned())))?;
            fs::remove_dir(dir)
        })
    }
    pub fn directory(&mut self, dir: &Path) -> io::Result<()> {
        self.latch(|_n| {
            #[cfg(any(test, feature = "observe"))]
            {
                _n.io.directory_syncs += 1;
            }
            #[cfg(any(test, feature = "powercut-native"))]
            _n.record(|| Ok(NativeOp::Directory(dir.to_owned())))?;
            let dir = File::open(dir)?;
            _n.synced(|| dir.sync_all())
        })
    }
    pub fn barrier(&mut self, file: &File) -> io::Result<()> {
        self.latch(|names| names.try_barrier(file))
    }

    pub(super) fn try_barrier(&mut self, file: &File) -> io::Result<()> {
        #[cfg(any(test, feature = "observe"))]
        {
            self.io.sync_calls += 1;
        }
        #[cfg(any(test, feature = "powercut-native"))]
        self.record(|| Ok(NativeOp::Sync(file.metadata()?.ino())))?;
        self.synced(|| sync(file))
    }

    pub fn put(&mut self, file: &File, at: u64, b: &[u8]) -> io::Result<()> {
        self.latch(|names| names.write(file, at, b, false))
    }

    /// A speculative write of zeros beyond every appended byte.
    pub(super) fn try_fill(&mut self, file: &File, at: u64, bytes: u64) -> io::Result<()> {
        #[cfg(any(test, feature = "observe"))]
        {
            self.io.fill_log_bytes += bytes;
        }
        self.write(file, at, &vec![0; bytes as usize], true)
    }

    fn write(&mut self, file: &File, at: u64, b: &[u8], _fill: bool) -> io::Result<()> {
        #[cfg(any(test, feature = "observe"))]
        {
            self.io.write_calls += 1;
            self.io.write_bytes += b.len() as u64;
        }
        #[cfg(test)]
        self.medium.borrow_mut().grow(file, at + b.len() as u64)?;
        #[cfg(any(test, feature = "powercut-native"))]
        {
            let noted = self.record(|| {
                Ok(NativeOp::Write(
                    file.metadata()?.ino(),
                    at as usize,
                    b.to_vec(),
                ))
            });
            #[cfg(test)]
            if _fill && noted.is_err() {
                self.medium.borrow_mut().optional_zero_failure = true;
            }
            noted?;
        }
        file.write_all_at(b, at)
    }
    /// Syncs the descriptor that wrote the staged file, renames it and syncs its directory.
    pub fn publish(&mut self, file: &File, from: &Path, to: &Path) -> io::Result<()> {
        self.barrier(file)?;
        self.name_synced(from, to)
    }
    pub fn name_synced(&mut self, from: &Path, to: &Path) -> io::Result<()> {
        self.rename(&from.to_owned(), &to.to_owned())?;
        self.directory(to.parent().ok_or(io::ErrorKind::InvalidInput)?)
    }
    pub fn bytes(&mut self, to: &Path, b: &[u8]) -> io::Result<()> {
        let tmp = to.with_extension("stage");
        // Only the lease holder writes this staging name; its inode is never published twice.
        if self.exists(&tmp)? {
            self.unlink(&tmp)?;
        }
        let file = self.fresh(&tmp)?;
        self.put(&file, 0, b)?;
        self.publish(&file, &tmp, to)
    }
    /// Random bits from the kernel's generator, never zero (LLP 1172.026.004.002.001 §5).
    /// A failed read refuses before any write.
    pub fn draw(&mut self) -> io::Result<u128> {
        loop {
            #[cfg(any(test, feature = "observe"))]
            if self.draws.load(std::sync::atomic::Ordering::Relaxed) != 0 {
                let mut b = [0; 16];
                for half in b.chunks_exact_mut(8) {
                    // SplitMix64: a check's identities differ and repeat run to run.
                    let x = self
                        .draws
                        .fetch_add(0x9E37_79B9_7F4A_7C15, std::sync::atomic::Ordering::Relaxed);
                    let x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
                    let mut z = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
                    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
                    half.copy_from_slice(&(z ^ (z >> 31)).to_le_bytes());
                }
                return Ok(u128::from_le_bytes(b));
            }
            let x = random_bits()?;
            if x as u64 != 0 && x >> 64 != 0 {
                return Ok(x);
            }
        }
    }
    /// A file's or a session's 64 bits.
    pub fn draw64(&mut self) -> io::Result<u64> {
        Ok(self.draw()? as u64)
    }
}

pub(super) fn random_bits() -> io::Result<u128> {
    use std::io::Read;

    let source = Path::new("/dev/urandom");
    let mut bytes = [0; 16];
    File::open(source)?.read_exact(&mut bytes)?;
    tally(source, Op::Open);
    tally(source, Op::Read(bytes.len()));
    Ok(u128::from_le_bytes(bytes))
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn allocate_run(file: &File, from: u64, end: u64) -> io::Result<()> {
    use rustix::fs::{fallocate, FallocateFlags};
    fallocate(file, FallocateFlags::KEEP_SIZE, from, end - from).map_err(Into::into)
}

#[cfg(target_vendor = "apple")]
fn allocate_run(file: &File, from: u64, end: u64) -> io::Result<()> {
    use nix::fcntl::{fcntl, FcntlArg};
    use nix::libc::{fstore_t, F_ALLOCATEALL, F_PEOFPOSMODE};
    let mut request = fstore_t {
        fst_flags: F_ALLOCATEALL,
        fst_posmode: F_PEOFPOSMODE,
        fst_offset: 0,
        fst_length: (end - from)
            .try_into()
            .map_err(|_| io::ErrorKind::InvalidInput)?,
        fst_bytesalloc: 0,
    };
    fcntl(file, FcntlArg::F_PREALLOCATE(&mut request))
        .map(|_| ())
        .map_err(|e| io::Error::from_raw_os_error(e as i32))
}

impl Names {
    pub(super) fn advise_run(&self, file: &File, at: u64, len: u64) -> io::Result<()> {
        #[cfg(test)]
        if let Some(kind) = self.advice_failure {
            return Err(kind.into());
        }
        advise_run(file, at, len)
    }
}

/// Asks the system to read a run file's `len` bytes at `at` ahead of the reads that follow
/// (LLP 1172.026.004.002.004 §6).
#[cfg(any(target_os = "linux", target_os = "android"))]
pub(super) fn advise_run(file: &File, at: u64, len: u64) -> io::Result<()> {
    use rustix::fs::{fadvise, Advice};
    fadvise(file, at, std::num::NonZeroU64::new(len), Advice::WillNeed).map_err(Into::into)
}

/// Sends an extent to Apple’s advisory read call.
#[cfg(target_vendor = "apple")]
pub(super) fn advise_run(file: &File, at: u64, len: u64) -> io::Result<()> {
    use nix::fcntl::{fcntl, FcntlArg};
    use nix::libc::radvisory;
    let request = radvisory {
        ra_offset: at.try_into().map_err(|_| io::ErrorKind::InvalidInput)?,
        ra_count: len.try_into().map_err(|_| io::ErrorKind::InvalidInput)?,
    };
    fcntl(file, FcntlArg::F_RDADVISE(request))
        .map(|_| ())
        .map_err(|e| io::Error::from_raw_os_error(e as i32))
}

/// Elsewhere a read is asked for nothing ahead.
#[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
pub(super) fn advise_run(_file: &File, _at: u64, _len: u64) -> io::Result<()> {
    Ok(())
}

#[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
fn allocate_run(_file: &File, _from: u64, _end: u64) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "native run reservations need a supported file allocator",
    ))
}
