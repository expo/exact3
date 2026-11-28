use exact_store_api::Refusal;
use exact_store_files::{FileInventory, FileLayer, FileNumber, FileRequests, Refusal as FileError};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io,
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
    lease: File,
    numbers: BTreeMap<FileNumber, Numbered>,
    held: u64,
    /// Format 1's stop record: a refused file request or slice after a commit took effect.
    stopped: Option<Refusal>,
    #[cfg(any(test, feature = "observe"))]
    io: crate::Io,
    #[cfg(test)]
    fault: Option<crate::fault::Fault>,
}

#[derive(Clone)]
pub(crate) struct Legacy(Rc<RefCell<Volume>>);

impl Legacy {
    /// Opens format 1's files in `dir`, after format 2's guard; `names` false seeds a
    /// guard that reads headers alone.
    pub fn open(dir: &Path, names: bool) -> Result<Self, Refusal> {
        crate::native::legacy_guard(dir, names)?;
        fs::create_dir_all(dir).map_err(host_error)?;
        // Both formats exclude creation on this inode before either creates its own files.
        let creation = File::open(dir).map_err(host_error)?;
        claim(&creation)?;
        crate::native::legacy_guard(dir, names)?;
        // Keep the lease inode across destroy so all processes lock the same object.
        let lease = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join(".writer"))
            .map_err(host_error)?;
        claim(&lease)?;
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

    pub fn create(&self, number: FileNumber) -> Result<(), Refusal> {
        let mut volume = self.0.borrow_mut();
        if volume.numbers.contains_key(&number) {
            return Ok(());
        }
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
        Ok(())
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
    pub fn held(&self) -> u64 {
        self.0.borrow().held
    }

    pub fn available(&self) -> io::Result<u64> {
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
        self.0.borrow().numbers.keys().copied().collect()
    }
}

impl FileLayer for Legacy {
    fn len(&mut self, file: FileNumber) -> Result<u64, FileError> {
        let volume = self.0.borrow();
        #[cfg(test)]
        if let Some(fault) = &volume.fault {
            fault.step(crate::fault::Call::Len, |files| files.len(file).map(drop));
        }
        Ok(volume.file(file)?.metadata().map_err(file_error)?.len())
    }

    fn read(&mut self, file: FileNumber, at: u64, out: &mut [u8]) -> Result<(), FileError> {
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

#[cfg(target_os = "android")]
pub(super) fn claim(lease: &File) -> Result<(), Refusal> {
    use rustix::{
        fs::{flock, FlockOperation},
        io::Errno,
    };

    // The standard library's File::try_lock rejects Android.
    match flock(lease, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(()),
        Err(Errno::WOULDBLOCK) => Err(Refusal::Busy),
        Err(error) => Err(host_error(error.into())),
    }
}

#[cfg(not(target_os = "android"))]
pub(super) fn claim(lease: &File) -> Result<(), Refusal> {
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
        _ => FileError::Host(error.to_string()),
    }
}

pub(crate) fn host_error(error: io::Error) -> Refusal {
    match error.kind() {
        io::ErrorKind::StorageFull => Refusal::Full,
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
        Legacy::open(dir, names).map(Self::One)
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
    pub fn create(&self, n: u32) -> Result<(), Refusal> {
        match self {
            Self::One(d) => d.create(n),
            Self::Two(v) => v.borrow_mut().create(n),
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
        match self {
            Self::One(_) => Err(Refusal::UnsupportedFormat { version: 1 }),
            Self::Two(v) => v.borrow_mut().complete(active).map_err(host_error),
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
    pub fn seal(&self) -> Result<(), Refusal> {
        if let Self::Two(v) = self {
            v.borrow_mut().seal().map_err(host_error)?;
        }
        Ok(())
    }
}
