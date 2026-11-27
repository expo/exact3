//! Explicit creation and lookup of a format 2 partition.
use super::*;
use crate::disk::{claim, file_error};
use exact_store_files::{FileLayer, Refusal as FileError};
use exact_store_web::native::runs::Layout;
use exact_store_web::native::{
    change_header, header_version, identity, layout_slot_bytes, manifest_files, manifest_logs,
    read_layout, read_root, read_selector, read_slot, run_headers, selector_bytes, slot_bytes,
    Group, Selector, Slot, SLOT_FILES, UNIT,
};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io,
    os::unix::fs::FileExt,
    path::PathBuf,
    rc::Rc,
};
mod log;
mod names;
mod volume;
use names::Names;
pub(crate) use volume::Volume;

fn damage(s: &str) -> Refusal {
    Refusal::CannotRecover(s.into())
}
fn missing(e: io::Error) -> Refusal {
    if e.kind() == io::ErrorKind::NotFound {
        damage("required native partition file is missing")
    } else {
        host_error(e)
    }
}
fn data_error(e: Refusal) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, e)
}
fn active_path(path: &Path, s: Selector) -> PathBuf {
    path.join(format!("{:032x}", s.incarnation))
}
/// The first header that holds among format 1's two slots and format 2's four.
fn legacy_version(dir: &Path, names: &mut Names) -> Result<Option<u32>, Refusal> {
    for (n, slots) in [("0", 4), ("1", 1)] {
        names.read(&dir.join(n)).map_err(host_error)?;
        let file = match File::open(dir.join(n)) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(host_error(e)),
        };
        for at in (0..slots).map(|i| i * UNIT as u64) {
            let mut b = [0; 16];
            let read = file.read_at(&mut b, at).map_err(host_error)?;
            if let Some(v) = header_version(&b[..read]) {
                return Ok(Some(v.into()));
            }
        }
    }
    Ok(None)
}
fn incarnation_name(s: &str) -> bool {
    s.len() == 32
        && s.bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}
pub(super) fn legacy_guard(dir: &Path) -> Result<(), Refusal> {
    if let Some(parent) = dir
        .parent()
        .filter(|_| dir.file_name().is_some_and(|n| n.len() == 32))
    {
        match fs::read(parent.join("selector")) {
            Ok(bytes) if read_selector(&bytes).is_ok_and(|s| active_path(parent, s) == dir) => {
                return Err(Refusal::UnsupportedFormat { version: 2 });
            }
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(host_error(e)),
            _ => {}
        }
    }
    let version = legacy_version(dir, &mut Names::default())?;
    if version == Some(2) {
        return Err(Refusal::UnsupportedFormat { version: 2 });
    }
    for entry in fs::read_dir(dir).map_err(host_error)? {
        let entry = entry.map_err(host_error)?;
        let name = entry.file_name();
        let name = name.to_str().unwrap_or_default();
        if name.starts_with("selector") || volume::own_name(name) {
            return Err(Refusal::UnsupportedFormat { version: 2 });
        }
        // An interrupted creation or lost selector can leave just its incarnation directory.
        if version.is_none()
            && incarnation_name(name)
            && entry.file_type().map_err(host_error)?.is_dir()
        {
            return Err(damage("incarnation directory has no partition selector"));
        }
    }
    Ok(())
}
/// Only the selector names an incarnation; without one, an incarnation that holds no record
/// is a creation that did not finish.
fn abandoned(dir: &Path, names: &mut Names) -> Result<bool, Refusal> {
    if !dir.is_dir() {
        return Ok(false);
    }
    names.read(dir).map_err(host_error)?;
    for e in fs::read_dir(dir).map_err(host_error)? {
        let e = e.map_err(host_error)?;
        let name = e.file_name();
        let name = name.to_str().unwrap_or_default();
        let len = e.metadata().map_err(host_error)?.len();
        let record = name.starts_with('r') || (name.starts_with('l') && len > UNIT as u64);
        if record || !(name == "0" || volume::own_name(name)) {
            return Ok(false);
        }
    }
    Ok(true)
}
pub struct NativeDirectory {
    partition: u128,
    options: Options,
    parts: exact_store_web::native::runs::Config,
    #[cfg(test)]
    fault: names::Fault,
    #[cfg(test)]
    by_name: std::rc::Rc<std::cell::Cell<usize>>,
    #[cfg(test)]
    events: std::rc::Rc<std::cell::RefCell<Vec<exact_store_faults::NativeOp>>>,
    #[cfg(test)]
    medium: std::rc::Rc<std::cell::RefCell<explore_tests::Medium>>,
}

impl NativeDirectory {
    pub fn new(partition: u128, options: Options) -> Self {
        Self {
            partition,
            options,
            parts: Default::default(),
            #[cfg(test)]
            fault: Default::default(),
            #[cfg(test)]
            by_name: Default::default(),
            #[cfg(test)]
            events: Default::default(),
            #[cfg(test)]
            medium: Default::default(),
        }
    }
    /// The first key of each key family the store's parts keep apart (LLP
    /// 1172.026.004.002.000 §2.1), ascending. A store told none has one family.
    pub fn with_families(mut self, starts: Vec<Vec<u8>>) -> Self {
        self.parts.families = exact_store_web::native::parts::Families::new(starts);
        self
    }

    /// Runs the layout with a seeded mutation its checks refuse.
    #[cfg(any(test, feature = "observe"))]
    pub fn with_seed(mut self, seed: exact_store_web::native::runs::Seed) -> Self {
        self.parts.seed = seed;
        self
    }

    /// Seals run files at `bytes`, for a check's short history.
    #[cfg(any(test, feature = "observe"))]
    pub fn with_seal(mut self, bytes: u64) -> Self {
        self.parts.seal = bytes;
        self
    }

    /// Cuts parts at `limits` and stops a merge's slice once it has appended `slice`
    /// bytes, for a check's short history.
    #[cfg(any(test, feature = "observe"))]
    pub fn with_parts(
        mut self,
        limits: exact_store_web::native::parts::Limits,
        slice: u64,
    ) -> Self {
        (self.parts.limits, self.parts.slice) = (limits, slice);
        self
    }
    fn names(&self) -> Names {
        #[allow(unused_mut)]
        let mut names = Names::default();
        #[cfg(test)]
        {
            names.fail = self.fault.clone();
            names.by_name = self.by_name.clone();
            names.events = self.events.clone();
            names.medium = self.medium.clone();
        }
        names
    }
    fn selected(&self, path: &Path) -> Result<Selector, Refusal> {
        let mut names = self.names();
        if let Some(version) = legacy_version(path, &mut names)? {
            return Err(Refusal::UnsupportedFormat { version });
        }
        names.read(&path.join("selector")).map_err(host_error)?;
        let bytes = fs::read(path.join("selector")).map_err(missing)?;
        let s = read_selector(&bytes)?;
        if s.partition != self.partition {
            return Err(damage("selector names a different partition"));
        }
        Ok(s)
    }
    pub fn active(&self, path: &Path) -> Result<PathBuf, Refusal> {
        Ok(active_path(path, self.selected(path)?))
    }
    fn lock(&self, path: &Path) -> Result<File, Refusal> {
        // The partition directory inode stays in place across every incarnation.
        let fd = File::open(path).map_err(missing)?;
        self.names().claim(&fd, path)?;
        Ok(fd)
    }
    pub fn create(&self, path: &Path, incarnation: u128, epoch: Epoch) -> Result<Handle, Refusal> {
        exact_store_web::native::validate_options::<Locked>(&self.options)?;
        let mut names = self.names();
        if let Some(version) = legacy_version(path, &mut names)? {
            return Err(Refusal::UnsupportedFormat { version });
        }
        // The caller supplies an existing parent. Sync it even when retrying a mkdir.
        if !names.exists(path).map_err(host_error)? {
            names.mkdir(path).map_err(host_error)?;
        }
        let lease = self.lock(path)?;
        if let Some(parent) = path.parent() {
            names.directory(parent).map_err(host_error)?;
        }
        names.read(path).map_err(host_error)?;
        for e in fs::read_dir(path).map_err(host_error)? {
            let name = e.map_err(host_error)?.file_name();
            let name = name.to_str().unwrap_or_default();
            if name != "selector.stage"
                && !(incarnation_name(name) && abandoned(&path.join(name), &mut names)?)
            {
                return Err(damage(
                    "explicit creation requires an empty partition directory",
                ));
            }
        }
        // A creation cut before its selector left only an incarnation without a record.
        names.read(path).map_err(host_error)?;
        for e in fs::read_dir(path).map_err(host_error)? {
            let e = e.map_err(host_error)?.path();
            if e.is_dir() {
                names.read(&e).map_err(host_error)?;
                for f in fs::read_dir(&e).map_err(host_error)? {
                    names
                        .retire(&f.map_err(host_error)?.path())
                        .map_err(host_error)?;
                }
                names.rmdir(&e).map_err(host_error)?;
            } else {
                names.retire(&e).map_err(host_error)?;
            }
            names.directory(path).map_err(host_error)?;
        }
        let s = Selector {
            partition: self.partition,
            incarnation,
            epoch,
        };
        self.initialize(path, s, lease)
    }
    fn initialize(&self, path: &Path, s: Selector, lease: File) -> Result<Handle, Refusal> {
        let active = active_path(path, s);
        let mut names = self.names();
        names.mkdir(&active).map_err(host_error)?;
        names.directory(path).map_err(host_error)?;
        // A root of generation 0 names nothing and identifies the format before any root does.
        let mut slots = slot_bytes(
            Slot {
                incarnation: s.incarnation,
                ..Slot::default()
            },
            false,
        );
        slots.resize(4 * UNIT, 0);
        names.bytes(&active.join("0"), &slots).map_err(host_error)?;
        let volume = Volume::blank(active, s, lease, self.names())?;
        let handle = self.attach(volume, s.epoch)?;
        names
            .bytes(&path.join("selector"), &selector_bytes(s))
            .map_err(host_error)?;
        Ok(handle)
    }
    fn attach(&self, v: Volume, epoch: Epoch) -> Result<Handle, Refusal> {
        let active = v.dir.clone();
        let disk = Disk::Two(Rc::new(RefCell::new(v)));
        let mut directory = Directory::with_options(self.options);
        directory.parts = self.parts.clone();
        let h = directory.open_disk(disk, &active, epoch)?;
        // A failure the engine absorbed refuses the open before its head is written.
        h.disk.settle(false, Ok(()))?;
        let head = h.disk.head();
        h.disk.settle(false, head)?;
        Ok(h)
    }
}

impl StoreDirectory for NativeDirectory {
    type Handle = Handle;
    fn open(&self, path: &Path, epoch: Epoch) -> Result<Handle, Refusal> {
        let lease = self.lock(path)?;
        let mut s = self.selected(path)?;
        if epoch < s.epoch {
            return Err(Refusal::Superseded {
                requested: epoch,
                recorded: s.epoch,
            });
        }
        let v = Volume::load(active_path(path, s), s, lease, self.names())?;
        let handle = self.attach(v, epoch)?;
        if s.epoch != epoch {
            s.epoch = epoch;
            self.names()
                .bytes(&path.join("selector"), &selector_bytes(s))
                .map_err(host_error)?;
        }
        Ok(handle)
    }
    /// A stopped writer's close answers the stop, writes nothing and releases the lease.
    fn close(&self, h: Handle) -> Result<(), Refusal> {
        h.disk.begin(false)?;
        let sealed = h.disk.seal();
        h.disk.settle(false, sealed)
    }
    fn destroy(&self, path: &Path) -> Result<(), Refusal> {
        let lease = self.lock(path)?;
        let old = self.selected(path)?;
        let active = active_path(path, old);
        let verified = Volume::load(
            active.clone(),
            old,
            lease.try_clone().map_err(host_error)?,
            self.names(),
        )?;
        drop(verified);
        let mut incarnation = old.incarnation.checked_add(1).ok_or(Refusal::Full)?;
        let mut names = self.names();
        while names
            .exists(&active_path(path, Selector { incarnation, ..old }))
            .map_err(host_error)?
        {
            incarnation = incarnation.checked_add(1).ok_or(Refusal::Full)?;
        }
        let h = self.initialize(
            path,
            Selector {
                incarnation,
                epoch: 0,
                ..old
            },
            lease,
        )?;
        names.read(&active).map_err(host_error)?;
        for e in fs::read_dir(&active).map_err(host_error)? {
            names
                .retire(&e.map_err(host_error)?.path())
                .map_err(host_error)?;
        }
        names.rmdir(&active).map_err(host_error)?;
        names.directory(path).map_err(host_error)?;
        drop(h);
        Ok(())
    }
}

#[cfg(test)]
mod cuts_tests;
#[cfg(test)]
mod explore_tests;
#[cfg(test)]
mod fence_tests;
#[cfg(test)]
mod names_tests;
