#[cfg(test)]
use crate::fault::{observe, Call};
use exact_store_api::Refusal;
use exact_store_files::{FileInventory, FileLayer, FileNumber, FileRequests, Refusal as FileError};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io,
    os::fd::{AsFd, BorrowedFd},
    os::unix::fs::FileExt,
    path::{Path, PathBuf},
    rc::Rc,
};

struct Numbered {
    file: File,
    len: u64,
}

struct Volume {
    dir: PathBuf,
    parent_syncs: usize,
    new_writer_name: bool,
    numbers: BTreeMap<FileNumber, Numbered>,
    held: u64,
    /// Format 1's stop record: a refused file request or slice after a commit took effect.
    stopped: Option<Refusal>,
    #[cfg(any(test, feature = "observe"))]
    io: crate::Io,
    #[cfg(test)]
    fault: Option<crate::fault::Fault>,
    // Drop the numbered files before releasing the lease.
    lease: Lease,
}

#[derive(Clone)]
pub(crate) struct Legacy(Rc<RefCell<Volume>>);

impl Legacy {
    /// Opens format 1's files in `dir`, after format 2's guard; `names` false seeds a
    /// guard that reads headers alone.
    fn open(dir: &Path, names: bool, checked: bool) -> Result<Self, Refusal> {
        let (fd, parent, parent_syncs) = match File::open(dir) {
            Ok(fd) => (fd, None, 0),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let parent = if Lease::parent(dir).exists() {
                    Some(Lease::namespace(dir, true)?)
                } else {
                    None
                };
                crate::native::kind::before_numbered(dir, names)?;
                let absolute = std::path::absolute(dir).map_err(host_error)?;
                let mut parent_syncs = 0;
                for parent in absolute.ancestors().skip(1) {
                    parent_syncs += 1;
                    if parent.try_exists().map_err(host_error)? {
                        break;
                    }
                }
                fs::create_dir_all(dir).map_err(host_error)?;
                (File::open(dir).map_err(host_error)?, parent, parent_syncs)
            }
            Err(error) => return Err(host_error(error)),
        };
        // Both formats exclude creation on this inode before either creates its own files.
        let creation = Lease::claim(fd);
        // A directory this call made is checked again: another kind's creation can
        // rename its staged directory over an empty one.
        if matches!(&creation, Ok(_) | Err(Refusal::Busy)) {
            crate::native::kind::before_numbered(dir, names)?;
        }
        let creation = creation?;
        drop(parent);
        let path = dir.join(".writer");
        let mut options = OpenOptions::new();
        options.read(true).write(true);
        let (lease, new_writer_name) = match options.open(&path) {
            Ok(file) => (Lease::claim(file)?, false),
            Err(error) if error.kind() == io::ErrorKind::NotFound && checked => {
                // With no writer file, the directory lock alone excludes every opener.
                (creation, false)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                // Keep the lease inode across destroy so every process locks the same object.
                let file = options.create_new(true).open(path).map_err(host_error)?;
                (Lease::claim(file)?, true)
            }
            Err(error) => return Err(host_error(error)),
        };
        let mut numbers = BTreeMap::new();
        let mut held = 0;
        for entry in fs::read_dir(dir).map_err(host_error)? {
            let entry = entry.map_err(host_error)?;
            let name = entry.file_name();
            let Some(number) = name
                .to_str()
                .and_then(|name| name.parse::<FileNumber>().ok())
            else {
                continue;
            };
            if name != number.to_string().as_str()
                || !entry.file_type().map_err(host_error)?.is_file()
            {
                return Err(Refusal::HostFailure(
                    "numbered store files must be regular files with canonical names".into(),
                ));
            }
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .open(entry.path())
                .map_err(host_error)?;
            let len = file.metadata().map_err(host_error)?.len();
            held += len;
            numbers.insert(number, Numbered { file, len });
        }
        Ok(Self(Rc::new(RefCell::new(Volume {
            dir: dir.to_path_buf(),
            parent_syncs,
            new_writer_name,
            lease,
            numbers,
            held,
            stopped: None,
            #[cfg(any(test, feature = "observe"))]
            io: crate::Io::default(),
            #[cfg(test)]
            fault: None,
        }))))
    }

    pub fn create(&self, number: FileNumber) -> Result<bool, Refusal> {
        let mut volume = self.0.borrow_mut();
        if volume.numbers.contains_key(&number) {
            return Ok(false);
        }
        #[cfg(test)]
        observe(Call::Create);
        let file = OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .open(volume.dir.join(number.to_string()))
            .map_err(host_error)?;
        #[cfg(test)]
        if let Some(fault) = &volume.fault {
            fault.create(number);
        }
        volume.numbers.insert(number, Numbered { file, len: 0 });
        Ok(true)
    }

    pub fn remove(&self, number: FileNumber) -> Result<(), Refusal> {
        let mut volume = self.0.borrow_mut();
        if let Some(numbered) = volume.numbers.get(&number) {
            fs::remove_file(volume.dir.join(number.to_string())).map_err(host_error)?;
            #[cfg(test)]
            if let Some(fault) = &volume.fault {
                fault.remove(number);
            }
            volume.held -= numbered.len;
            volume.numbers.remove(&number);
        }
        Ok(())
    }

    fn has(&self, n: FileNumber) -> bool {
        self.0.borrow().numbers.contains_key(&n)
    }
    fn found_empty(&self, n: FileNumber) -> bool {
        self.0.borrow().numbers.get(&n).is_some_and(|n| n.len == 0)
    }
    pub fn held(&self) -> u64 {
        self.0.borrow().held
    }

    pub fn available(&self) -> io::Result<u64> {
        #[cfg(test)]
        observe(Call::Allowance);
        let volume = self.0.borrow();
        let stat = rustix::fs::fstatvfs(&volume.lease)?;
        Ok(stat.f_bavail.saturating_mul(stat.f_frsize))
    }

    #[cfg(any(test, feature = "observe"))]
    pub fn take_io(&self) -> crate::Io {
        std::mem::take(&mut self.0.borrow_mut().io)
    }

    #[cfg(test)]
    pub fn fault(&self, fault: crate::fault::Fault) {
        self.0.borrow_mut().fault = Some(fault);
    }
}

impl Volume {
    fn file(&self, number: FileNumber) -> Result<&File, FileError> {
        self.numbers
            .get(&number)
            .map(|number| &number.file)
            .ok_or(FileError::NotFound)
    }

    fn length(&mut self, number: FileNumber, len: u64) {
        let file = self
            .numbers
            .get_mut(&number)
            .expect("length of an open file");
        self.held = self.held - file.len + len;
        file.len = len;
    }
}

impl FileInventory for Legacy {
    fn present(&self) -> Vec<FileNumber> {
        #[cfg(test)]
        observe(Call::Inventory);
        self.0.borrow().numbers.keys().copied().collect()
    }
}

impl FileLayer for Legacy {
    fn len(&mut self, file: FileNumber) -> Result<u64, FileError> {
        #[cfg(test)]
        observe(Call::Len);
        let volume = self.0.borrow();
        #[cfg(test)]
        if let Some(fault) = &volume.fault {
            fault.step(crate::fault::Call::Len, |files| files.len(file).map(drop));
        }
        Ok(volume.file(file)?.metadata().map_err(file_error)?.len())
    }

    fn read(&mut self, file: FileNumber, at: u64, out: &mut [u8]) -> Result<(), FileError> {
        #[cfg(test)]
        observe(Call::Read);
        let volume = self.0.borrow_mut();
        #[cfg(any(test, feature = "observe"))]
        let mut volume = volume;
        #[cfg(test)]
        if let Some(fault) = &volume.fault {
            if let Some(error) =
                fault.step(crate::fault::Call::Read, |files| files.read(file, at, out))
            {
                let prefix = out.len() / 2;
                let _ = volume
                    .file(file)?
                    .read_at(&mut out[..prefix], at)
                    .map_err(file_error)?;
                return Err(error);
            }
        }
        let mut read = 0;
        while read < out.len() {
            let result = volume
                .file(file)?
                .read_at(&mut out[read..], at + read as u64);
            #[cfg(any(test, feature = "observe"))]
            {
                volume.io.read_calls += 1;
                volume.io.read_bytes += result.as_ref().copied().unwrap_or(0) as u64;
            }
            match result {
                Ok(0) => return Err(FileError::ShortRead),
                Ok(bytes) => read += bytes,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(file_error(error)),
            }
        }
        Ok(())
    }

    fn write(&mut self, file: FileNumber, at: u64, bytes: &[u8]) -> Result<(), FileError> {
        #[cfg(test)]
        observe(Call::Write);
        let mut volume = self.0.borrow_mut();
        #[cfg(test)]
        let (bytes, refusal) = volume
            .fault
            .as_ref()
            .map_or((bytes, None), |fault| fault.write(file, at, bytes));
        let mut written = 0;
        while written < bytes.len() {
            let result = volume
                .file(file)?
                .write_at(&bytes[written..], at + written as u64);
            #[cfg(any(test, feature = "observe"))]
            {
                volume.io.write_calls += 1;
                volume.io.write_bytes += result.as_ref().copied().unwrap_or(0) as u64;
            }
            match result {
                Ok(0) => return Err(file_error(io::ErrorKind::WriteZero.into())),
                Ok(count) => {
                    written += count;
                    let len = volume.numbers[&file].len.max(at + written as u64);
                    volume.length(file, len);
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(file_error(error)),
            }
        }
        #[cfg(test)]
        if let Some(error) = refusal {
            return Err(error);
        }
        Ok(())
    }

    fn truncate(&mut self, file: FileNumber, len: u64) -> Result<(), FileError> {
        #[cfg(test)]
        observe(Call::Truncate);
        let mut volume = self.0.borrow_mut();
        #[cfg(test)]
        if let Some(error) = volume.fault.as_ref().and_then(|fault| {
            fault.step(crate::fault::Call::Truncate, |files| {
                files.truncate(file, len)
            })
        }) {
            return Err(error);
        }
        volume.file(file)?.set_len(len).map_err(file_error)?;
        volume.length(file, len);
        Ok(())
    }

    fn flush(&mut self, file: FileNumber) -> Result<(), FileError> {
        #[cfg(test)]
        observe(Call::Flush);
        let volume = self.0.borrow_mut();
        #[cfg(any(test, feature = "observe"))]
        let mut volume = volume;
        #[cfg(test)]
        if let Some(error) = volume
            .fault
            .as_ref()
            .and_then(|fault| fault.step(crate::fault::Call::Flush, |files| files.flush(file)))
        {
            return Err(error);
        }
        #[cfg(any(test, feature = "observe"))]
        {
            volume.io.sync_calls += 1;
        }
        volume.file(file)?.sync_all().map_err(file_error)
    }
}

pub(super) struct Lease(File);

#[cfg(test)]
thread_local! {
    static LEASE_COPIES: RefCell<Option<Vec<File>>> = const { RefCell::new(None) };
}

#[cfg(test)]
pub(crate) fn with_lease_copy<T>(open: impl FnOnce() -> T) -> (T, File) {
    LEASE_COPIES.with_borrow_mut(|copies| assert!(copies.replace(Vec::new()).is_none()));
    let result = open();
    // The numbered store claims its creation lock before its writer lease.
    let copy = LEASE_COPIES.with_borrow_mut(|copies| copies.take().unwrap().pop().unwrap());
    (result, copy)
}

impl Lease {
    pub(super) fn claim(file: File) -> Result<Self, Refusal> {
        Self::take(file, false)
    }

    fn take(file: File, wait: bool) -> Result<Self, Refusal> {
        claim(&file, wait)?;
        #[cfg(test)]
        LEASE_COPIES.with_borrow_mut(|copies| {
            if let Some(copies) = copies {
                copies.push(file.try_clone().unwrap());
            }
        });
        Ok(Self(file))
    }

    pub(super) fn parent(path: &Path) -> &Path {
        path.parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
    }

    /// Serializes partition creation while a name may be temporarily staged.
    pub(super) fn namespace(path: &Path, wait: bool) -> Result<Self, Refusal> {
        let parent = Self::parent(path);
        let fd = File::open(parent).map_err(host_error)?;
        // The parent may already be a leased partition, or a symlink may name it.
        let wait = wait
            && !parent.join("selector").exists()
            && !path.symlink_metadata().is_ok_and(|meta| meta.is_symlink());
        Self::take(fd, wait)
    }

    pub(super) fn namespace_if_present(path: &Path) -> Result<Option<Self>, Refusal> {
        match File::open(Self::parent(path)) {
            Ok(fd) => Self::claim(fd).map(Some),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(host_error(error)),
        }
    }
}

impl AsFd for Lease {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        // A child can still hold a copy of the description before exec.
        #[cfg(target_os = "android")]
        let _ = rustix::fs::flock(&self.0, rustix::fs::FlockOperation::Unlock);
        #[cfg(not(target_os = "android"))]
        let _ = self.0.unlock();
        #[cfg(test)]
        observe(Call::LeaseReleased);
    }
}

#[cfg(target_os = "android")]
fn claim(lease: &File, wait: bool) -> Result<(), Refusal> {
    use rustix::{
        fs::{flock, FlockOperation},
        io::Errno,
    };

    // The standard library's File::try_lock rejects Android.
    let operation = if wait {
        FlockOperation::LockExclusive
    } else {
        FlockOperation::NonBlockingLockExclusive
    };
    match flock(lease, operation) {
        Ok(()) => Ok(()),
        Err(Errno::WOULDBLOCK) => Err(Refusal::Busy),
        Err(error) => Err(host_error(error.into())),
    }
}

#[cfg(not(target_os = "android"))]
fn claim(lease: &File, wait: bool) -> Result<(), Refusal> {
    if wait {
        return lease.lock().map_err(host_error);
    }
    match lease.try_lock() {
        Ok(()) => Ok(()),
        Err(fs::TryLockError::WouldBlock) => Err(Refusal::Busy),
        Err(fs::TryLockError::Error(error)) => Err(host_error(error)),
    }
}

pub(super) fn file_error(error: io::Error) -> FileError {
    match error.kind() {
        io::ErrorKind::NotFound => FileError::NotFound,
        io::ErrorKind::UnexpectedEof => FileError::ShortRead,
        io::ErrorKind::StorageFull => FileError::NoSpace,
        io::ErrorKind::PermissionDenied => FileError::AccessDenied(error.to_string()),
        _ => FileError::Host(error.to_string()),
    }
}

pub(crate) fn host_error(error: io::Error) -> Refusal {
    match error.kind() {
        io::ErrorKind::StorageFull => Refusal::Full,
        io::ErrorKind::PermissionDenied => Refusal::AccessDenied(error.to_string()),
        _ => Refusal::HostFailure(error.to_string()),
    }
}

use crate::native::Volume as Native;
#[derive(Clone)]
pub(crate) enum Disk {
    One(Legacy),
    Two(Rc<RefCell<Native>>),
}
impl Disk {
    pub fn open(dir: &Path) -> Result<Self, Refusal> {
        Self::open_by(dir, true)
    }
    /// As `open`; `names` false seeds format 2's guard to read headers alone.
    pub fn open_by(dir: &Path, names: bool) -> Result<Self, Refusal> {
        Legacy::open(dir, names, false).map(Self::One)
    }
    pub fn open_admission(dir: &Path, names: bool) -> Result<Self, Refusal> {
        Legacy::open(dir, names, true).map(Self::One)
    }
    /// Whether numbered file `number` was present and empty when the disk opened, as a
    /// call that made it and ended before syncing its name leaves it.
    pub fn found_empty(&self, number: FileNumber) -> bool {
        matches!(self, Self::One(legacy) if legacy.found_empty(number))
    }

    /// Carries the initial file names before the first claimed epoch is published.
    pub fn sync_new_names(&self, new_numbered_name: bool) -> Result<(), Refusal> {
        let Self::One(legacy) = self else {
            return Ok(());
        };
        let volume = legacy.0.borrow_mut();
        #[cfg(any(test, feature = "observe"))]
        let mut volume = volume;
        if !new_numbered_name && !volume.new_writer_name && volume.parent_syncs == 0 {
            return Ok(());
        }
        let dir = std::path::absolute(&volume.dir).map_err(host_error)?;
        for ancestor in dir.ancestors().take(1 + volume.parent_syncs) {
            #[cfg(test)]
            observe(Call::DirectorySync);
            match File::open(ancestor).and_then(|file| file.sync_all()) {
                Ok(()) => {
                    #[cfg(any(test, feature = "observe"))]
                    {
                        volume.io.directory_syncs += 1;
                    }
                }
                Err(error)
                    if ancestor != dir && error.kind() == io::ErrorKind::PermissionDenied =>
                {
                    break;
                }
                Err(error) => return Err(host_error(error)),
            }
        }
        Ok(())
    }

    pub fn serve(&self, requests: &impl FileRequests) -> Result<bool, Refusal> {
        let (remove, create) = self.pending(requests);
        if let Some(number) = remove {
            self.remove(number)?;
        } else if let Some(number) = create {
            self.create(number)?;
        }
        let (remove, create) = self.pending(requests);
        Ok(remove.is_some() || create.is_some())
    }

    fn pending(&self, requests: &impl FileRequests) -> (Option<FileNumber>, Option<FileNumber>) {
        let has = |number: &FileNumber| self.has(*number);
        (
            requests.finished().iter().copied().find(has),
            requests
                .needed()
                .iter()
                .copied()
                .find(|number| !has(number)),
        )
    }

    pub fn has(&self, n: u32) -> bool {
        match self {
            Self::One(d) => d.has(n),
            Self::Two(v) => v.borrow_mut().has(n),
        }
    }
    pub fn held(&self) -> u64 {
        match self {
            Self::One(d) => d.held(),
            Self::Two(v) => v.borrow_mut().held(false),
        }
    }
    /// What the allowance holds beside the free space: format 1's held bytes; on the
    /// native host every file but the run files, which format 1's charge does not count.
    pub fn allowance_held(&self) -> u64 {
        match self {
            Self::One(d) => d.held(),
            Self::Two(v) => v.borrow_mut().held(true),
        }
    }
    pub fn available(&self) -> io::Result<u64> {
        match self {
            Self::One(d) => d.available(),
            Self::Two(v) => v.borrow_mut().available(),
        }
    }
    pub fn create(&self, n: u32) -> Result<bool, Refusal> {
        match self {
            Self::One(d) => d.create(n),
            Self::Two(v) => v.borrow_mut().create(n).map(|()| false),
        }
    }
    pub fn remove(&self, n: u32) -> Result<(), Refusal> {
        match self {
            Self::One(d) => d.remove(n),
            Self::Two(v) => v.borrow_mut().remove(n),
        }
    }
    #[cfg(any(test, feature = "observe"))]
    pub fn take_io(&self) -> crate::Io {
        match self {
            Self::One(d) => d.take_io(),
            Self::Two(v) => v.borrow_mut().take_io(),
        }
    }
    #[cfg(test)]
    pub fn fault(&self, f: crate::fault::Fault) {
        let Self::One(d) = self else { unreachable!() };
        d.fault(f)
    }
}
impl FileInventory for Disk {
    fn present(&self) -> Vec<u32> {
        match self {
            Self::One(d) => d.present(),
            Self::Two(v) => v.borrow().present(),
        }
    }
    fn kept(&self, n: u32) -> bool {
        match self {
            Self::One(_) => false,
            Self::Two(v) => v.borrow().kept(n),
        }
    }
}
impl FileLayer for Disk {
    fn len(&mut self, n: u32) -> Result<u64, FileError> {
        match self {
            Self::One(d) => d.len(n),
            Self::Two(v) => v.borrow_mut().len(n),
        }
    }
    fn read(&mut self, n: u32, at: u64, out: &mut [u8]) -> Result<(), FileError> {
        match self {
            Self::One(d) => d.read(n, at, out),
            Self::Two(v) => v.borrow_mut().read(n, at, out),
        }
    }
    fn write(&mut self, n: u32, at: u64, b: &[u8]) -> Result<(), FileError> {
        match self {
            Self::One(d) => d.write(n, at, b),
            // A commit writes no owed floor first: maintenance, a freeze or a close does.
            Self::Two(v) => v.borrow_mut().write(n, at, b),
        }
    }
    fn truncate(&mut self, n: u32, len: u64) -> Result<(), FileError> {
        match self {
            Self::One(d) => d.truncate(n, len),
            Self::Two(v) => v.borrow_mut().truncate(n, len),
        }
    }
    fn flush(&mut self, n: u32) -> Result<(), FileError> {
        match self {
            Self::One(d) => d.flush(n),
            Self::Two(v) => v.borrow_mut().flush(n),
        }
    }
}

impl exact_store_web::native::runs::RunFiles for Disk {
    fn layout(&self) -> Option<exact_store_web::native::runs::Layout> {
        match self {
            Self::One(_) => None,
            Self::Two(v) => Some(v.borrow().layout.clone()),
        }
    }
    fn publish_layout(
        &mut self,
        layout: &exact_store_web::native::runs::Layout,
        slot: FileNumber,
    ) -> Result<(), FileError> {
        match self {
            Self::One(_) => Err(FileError::Host("format 1 lists no parts".into())),
            Self::Two(v) => v
                .borrow_mut()
                .publish_layout(layout, slot)
                .map_err(file_error),
        }
    }
    fn stage_runs(&mut self, files: &[(FileNumber, bool)]) -> Result<Vec<u64>, FileError> {
        match self {
            Self::One(_) => Err(FileError::Host("format 1 lists no parts".into())),
            Self::Two(v) => v.borrow_mut().stage_runs(files).map_err(file_error),
        }
    }
    fn reserve_runs(&mut self, ends: &[(FileNumber, u64)]) -> Result<(), FileError> {
        match self {
            Self::One(_) => Err(FileError::Host("format 1 lists no parts".into())),
            Self::Two(v) => v.borrow_mut().reserve_runs(ends),
        }
    }
    fn run_extent(&mut self, file: FileNumber) -> Result<(u64, u64), FileError> {
        match self {
            Self::One(_) => Err(FileError::NotFound),
            Self::Two(v) => v.borrow_mut().run_extent(file),
        }
    }
    fn check_run(&mut self, file: FileNumber) -> Result<(), FileError> {
        match self {
            Self::One(_) => Err(FileError::NotFound),
            Self::Two(v) => v.borrow_mut().check_run(file),
        }
    }
    fn read_into(
        &mut self,
        file: FileNumber,
        at: u64,
        outs: &mut [&mut [u8]],
    ) -> Result<(), FileError> {
        match self {
            Self::One(_) => Err(FileError::Host("format 1 lists no parts".into())),
            Self::Two(v) => v.borrow_mut().read_into(file, at, outs),
        }
    }
    fn advise(&mut self, extents: &[(FileNumber, u64, u64)]) -> Result<(), FileError> {
        if let Self::Two(v) = self {
            v.borrow_mut().advise(extents);
        }
        Ok(())
    }
}

impl Disk {
    /// A call begins by answering the file layer's stop record.
    pub fn begin(&self, reading: bool) -> Result<(), Refusal> {
        match self {
            Self::One(d) => d.0.borrow().stopped.clone().map_or(Ok(()), Err),
            Self::Two(v) => v.borrow_mut().begin(reading),
        }
    }
    /// A call ends; a native call that failed at or after its first visible write stops.
    pub fn settle<T>(&self, reading: bool, result: Result<T, Refusal>) -> Result<T, Refusal> {
        match self {
            Self::One(_) => result,
            Self::Two(v) => v.borrow_mut().settle(reading, result),
        }
    }
    pub fn stop(&self, error: Refusal) {
        if let Self::One(d) = self {
            d.0.borrow_mut().stopped.get_or_insert(error);
        }
    }
    pub fn head(&self) -> Result<(), Refusal> {
        if let Self::Two(v) = self {
            v.borrow_mut().head().map_err(host_error)?;
        }
        Ok(())
    }
    /// What an open writes once the engine has read the store.
    pub fn settle_open(&self, rested: bool) -> Result<crate::native::Opened, Refusal> {
        match self {
            Self::One(_) => Ok(crate::native::Opened::Read),
            Self::Two(v) => v.borrow_mut().settle_open(rested).map_err(host_error),
        }
    }
    /// Creation's steps 3 to 6 once the engine wrote the first log, the incarnation then
    /// named `active` (LLP 1172.026.004.002.001 §5).
    pub fn complete(&self, active: std::path::PathBuf) -> Result<(), Refusal> {
        self.stage(active)?;
        self.select()
    }
    /// Creation's steps 3 and 4: the incarnation named `active`, no selector naming it.
    pub fn stage(&self, active: std::path::PathBuf) -> Result<(), Refusal> {
        match self {
            Self::One(_) => Err(Refusal::UnsupportedFormat { version: 1 }),
            Self::Two(v) => v.borrow_mut().stage(active).map_err(host_error),
        }
    }
    /// Creation's steps 5 and 6: the selector, then the root recording it.
    pub fn select(&self) -> Result<(), Refusal> {
        match self {
            Self::One(_) => Err(Refusal::UnsupportedFormat { version: 1 }),
            Self::Two(v) => v.borrow_mut().select().map_err(host_error),
        }
    }
    pub fn close(&self) -> Result<(), Refusal> {
        if let Self::Two(v) = self {
            v.borrow_mut().close().map_err(host_error)?;
        }
        Ok(())
    }
    /// A request was served: the eighth after a strict reply whose group is uncopied
    /// writes its witness (LLP 1172.026.004.002.003 §8). A refused request is not served.
    pub fn served(&self) -> Result<(), Refusal> {
        if let Self::Two(v) = self {
            v.borrow_mut().served().map_err(host_error)?;
        }
        Ok(())
    }
    /// The worker reached idle: an owed witness is written.
    pub fn idle(&self) -> Result<(), Refusal> {
        if let Self::Two(v) = self {
            v.borrow_mut().idle().map_err(host_error)?;
        }
        Ok(())
    }
    /// Seeds the witness's deadline, and answers each log's number, synced end and whether
    /// it owes a witness, with the witnesses written by cause.
    #[cfg(any(test, feature = "observe"))]
    pub fn witnesses(&self, seed: Option<crate::ServiceSeed>) -> crate::Witnesses {
        match self {
            Self::One(_) => Default::default(),
            Self::Two(v) => v.borrow_mut().witnesses(seed),
        }
    }
    pub fn seal(&self, record: Option<u64>) -> Result<(bool, bool), Refusal> {
        match self {
            Self::Two(v) => v.borrow_mut().seal(record).map_err(host_error),
            Self::One(_) => Ok((false, false)),
        }
    }
}
