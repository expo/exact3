use super::log::Log;
use super::*;

pub(super) enum Contents {
    Empty,
    Run([u8; 16]),
    Log(Log),
}
pub(super) struct Entry {
    file: File,
    pub(super) path: PathBuf,
    pub(super) version: u64,
    staged: bool,
    length: u64,
    synced: bool,
    pub(super) contents: Contents,
}
impl Entry {
    fn len(&self) -> u64 {
        match &self.contents {
            Contents::Log(l) => l.logical,
            _ => self.length,
        }
    }
}

pub(crate) struct Volume {
    pub(super) dir: PathBuf,
    lease: File,
    slots: File,
    selector: Selector,
    pub(super) root: Slot,
    /// The part layout the root names.
    pub(crate) layout: Layout,
    head_generation: u64,
    serial: u64,
    manifests: [Vec<u8>; 2],
    pub(super) files: BTreeMap<u32, Entry>,
    pub(super) names: Names,
    debris: Vec<PathBuf>,
}
pub(super) fn own_name(name: &str) -> bool {
    let decimal = |n: &str| n.parse::<u64>().is_ok_and(|id| id.to_string() == n);
    if let Some(stem) = name.strip_suffix(".stage") {
        return stem == "0" || stem.strip_prefix('m').is_some_and(decimal);
    }
    if let Some(id) = name.strip_prefix(['r', 'm']) {
        return decimal(id);
    }
    name.strip_prefix(['t', 'l'])
        .and_then(|n| n.split_once('-'))
        .is_some_and(|(a, b)| decimal(a) && decimal(b))
}
impl Volume {
    pub(super) fn blank(
        dir: PathBuf,
        selector: Selector,
        lease: File,
        names: Names,
    ) -> Result<Self, Refusal> {
        let slots = OpenOptions::new()
            .read(true)
            .write(true)
            .open(dir.join("0"))
            .map_err(missing)?;
        if slots.metadata().map_err(host_error)?.len() != 4 * UNIT as u64 {
            return Err(damage("invalid slots file length"));
        }
        Ok(Self {
            dir,
            lease,
            slots,
            selector,
            root: Slot::default(),
            layout: Layout::default(),
            head_generation: 0,
            serial: 0,
            manifests: Default::default(),
            files: BTreeMap::new(),
            names,
            debris: Vec::new(),
        })
    }
    pub(super) fn load(
        dir: PathBuf,
        selector: Selector,
        lease: File,
        names: Names,
    ) -> Result<Self, Refusal> {
        let mut v = Self::blank(dir, selector, lease, names)?;
        let mut bytes = vec![0; 4 * UNIT];
        v.names.read(&v.dir.join("0")).map_err(host_error)?;
        v.slots.read_exact_at(&mut bytes, 0).map_err(missing)?;
        let mut roots = bytes[..2 * UNIT]
            .chunks_exact(UNIT)
            .zip(0..)
            .filter_map(|(b, i)| Some((read_root(b, i)?, read_layout(b)?)))
            .collect::<Vec<_>>();
        roots.sort_by_key(|s| s.0.generation);
        let (root, layout) = roots
            .pop()
            .ok_or_else(|| damage("no valid native root slot"))?;
        let roots: Vec<Slot> = roots.into_iter().map(|r| r.0).collect();
        if root.incarnation != selector.incarnation
            || roots
                .last()
                .is_some_and(|r| r.generation == root.generation)
        {
            return Err(damage("root does not identify the selected incarnation"));
        }
        v.root = root;
        v.layout = layout;
        // Head generation is used only to replace the older advertisement.
        v.head_generation = bytes[2 * UNIT..]
            .chunks_exact(UNIT)
            .filter_map(|b| read_slot(b, true))
            .map(|s| s.generation)
            .max()
            .unwrap_or(0);
        let name = v.dir.join(format!("m{}", root.manifest));
        v.names.read(&name).map_err(host_error)?;
        let mut manifest = fs::read(&name).map_err(missing)?;
        let (generation, runs, logs, first) = manifest_files(&manifest)?;
        // A publication of runs writes the root alone: its logs stand, and the root's commit
        // field is the last commit the runs hold. Format 1's view of a manifest listing no
        // run of format 1 states first commit 1.
        if runs.is_empty() && (logs != root.logs || first != 1) {
            let retargeted = manifest_logs(&manifest, root.logs, 1);
            manifest = retargeted.ok_or_else(|| damage("root disagrees with its manifest"))?;
        }
        let (generation, runs, logs, first) = match manifest_files(&manifest)? {
            (_, runs, logs, first) => (generation, runs, logs, first),
        };
        if logs != root.logs
            || (!runs.is_empty() && first.checked_sub(1) != Some(root.commit))
            || logs[1] == 0
            || generation == 0
        {
            return Err(damage("root disagrees with its manifest"));
        }
        change_header(&mut manifest, 2, 1)?;
        v.manifests[((generation - 1) % 2) as usize] = manifest;
        let mut named = vec![name, v.dir.join("0")];
        let parted: Vec<u32> = v.layout.files.iter().map(|f| f.number).collect();
        for (n, version) in runs
            .into_iter()
            .chain(parted)
            .map(|n| (n, 0))
            .chain(logs.into_iter().zip(root.versions).filter(|(n, _)| *n != 0))
        {
            let path = v.path(n, version);
            named.push(path.clone());
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .open(&path)
                .map_err(missing)?;
            let mut hdr = [0; 16];
            v.names.read(&path).map_err(host_error)?;
            file.read_exact_at(&mut hdr, 0).map_err(missing)?;
            let contents = match change_header(&mut hdr, 2, 1)? {
                3 if version == 0 => Contents::Run(hdr),
                2 if version != 0 => Contents::Log(Log::load(
                    &fs::read(&path).map_err(missing)?,
                    identity(selector.incarnation, n, version),
                )?),
                _ => return Err(damage("manifest names a file of the wrong kind")),
            };
            v.files.insert(
                n,
                Entry {
                    length: file.metadata().map_err(missing)?.len(),
                    synced: true,
                    file,
                    path,
                    version,
                    staged: false,
                    contents,
                },
            );
        }
        v.names.read(&v.dir).map_err(host_error)?;
        for e in fs::read_dir(&v.dir).map_err(missing)? {
            let e = e.map_err(missing)?;
            let name = e.file_name();
            let name = name
                .to_str()
                .ok_or_else(|| damage("noncanonical native file name"))?;
            if name == "0" {
                continue;
            }
            // A staging name's serial is spent: the next publication must not reuse it.
            let stem = name.strip_suffix(".stage").unwrap_or(name);
            if let Some(id) = stem
                .strip_prefix('m')
                .or_else(|| stem.rsplit_once('-').map(|v| v.1))
                .and_then(|n| n.parse::<u64>().ok())
            {
                v.serial = v.serial.max(id);
            }
            if !e.file_type().map_err(missing)?.is_file() || !own_name(name) {
                return Err(damage("unrecognized file in the native store directory"));
            }
            if !named.contains(&e.path()) {
                v.debris.push(e.path());
            }
        }
        Ok(v)
    }
    fn path(&self, n: u32, v: u64) -> PathBuf {
        self.dir.join(if v == 0 {
            format!("r{n}")
        } else {
            format!("l{n}-{v}")
        })
    }
    fn next(&mut self) -> io::Result<u64> {
        self.serial = self
            .serial
            .checked_add(1)
            .ok_or(io::ErrorKind::StorageFull)?;
        Ok(self.serial)
    }
    pub fn present(&self) -> Vec<u32> {
        [0, 1]
            .into_iter()
            .chain(self.files.keys().copied())
            .collect()
    }
    pub fn has(&self, n: u32) -> bool {
        n < 2 || self.files.contains_key(&n)
    }
    pub fn held(&self) -> u64 {
        // Free space on the volume already excludes replaced and pinned files.
        self.files.values().map(Entry::len).sum()
    }
    pub fn admit(&self, batch: &Batch, mode: Durability) -> Result<(), Refusal> {
        let Some(Entry {
            contents: Contents::Log(log),
            ..
        }) = self.files.get(&self.root.logs[1])
        else {
            return Err(damage("root has no live log"));
        };
        let delta =
            log.stream
                .reservation(log.logical, log.physical, batch, mode == Durability::Strict);
        // Two units stay free for the next floor and its copy, owed or a close's.
        let kept = 2 * UNIT as u64;
        #[cfg(test)]
        let kept = match self.names.medium.borrow().defect {
            super::explore_tests::Defect::SpendsKeptUnits => 0,
            _ => kept,
        };
        if delta.saturating_add(kept) > self.available().map_err(host_error)? {
            return Err(Refusal::Full);
        }
        Ok(())
    }
    /// A call begins by answering the stop record (LLP 1172.026.004.002.001 §4).
    pub fn begin(&mut self, reading: bool) -> Result<(), Refusal> {
        if self.serves_stopped(reading) {
            return Ok(());
        }
        self.names.begin()
    }
    #[inline(always)]
    fn serves_stopped(&self, _reading: bool) -> bool {
        #[cfg(test)]
        if _reading {
            let defect = self.names.medium.borrow().defect;
            return defect == super::explore_tests::Defect::ReadsAfterStop;
        }
        false
    }
    /// A call ends: a failure at or after its first visible write stops the writer and is
    /// answered as the stop; one before it unlinks the files the call made.
    pub fn settle<T>(&mut self, reading: bool, result: Result<T, Refusal>) -> Result<T, Refusal> {
        if self.serves_stopped(reading) {
            return result;
        }
        // A failure the engine absorbed is the call's answer all the same.
        let first = self.names.failed();
        let result = match (result, first) {
            (Ok(_), Some(first)) => Err(first),
            (result, _) => result,
        };
        if let (Err(e), true) = (&result, self.names.armed()) {
            self.names.fail(&io::Error::other(e.to_string()));
        }
        if let Some(stop) = self.names.stop() {
            return Err(stop);
        }
        if result.is_err() {
            for path in std::mem::take(&mut self.names.made) {
                if exact_store_files::NativeNames::unlink(&mut self.names, &path).is_ok() {
                    self.files.retain(|_, e| e.path != path);
                }
            }
        }
        result
    }
    pub fn space(&mut self, retired: &[u32]) -> Result<Space, Refusal> {
        let mut disk = 64u64;
        self.names.read(&self.dir).map_err(host_error)?;
        for entry in fs::read_dir(&self.dir).map_err(host_error)? {
            let length = entry
                .map_err(host_error)?
                .metadata()
                .map_err(host_error)?
                .len();
            disk = disk.checked_add(length).ok_or(Refusal::Full)?;
        }
        let reclaimable =
            retired
                .iter()
                .filter_map(|n| self.files.get(n))
                .try_fold(0u64, |total, e| {
                    let len = e.file.metadata().map_err(host_error)?.len();
                    total.checked_add(len).ok_or(Refusal::Full)
                })?;
        Ok(Space {
            disk,
            reclaimable,
            allowance: Some(disk.saturating_add(self.available().map_err(host_error)?)),
        })
    }
    pub fn available(&self) -> io::Result<u64> {
        #[cfg(test)]
        if let Some(free) = self.names.medium.borrow().free {
            return Ok(free);
        }
        let s = rustix::fs::fstatvfs(&self.lease)?;
        Ok(s.f_bavail.saturating_mul(s.f_frsize))
    }
    #[cfg(any(test, feature = "observe"))]
    pub fn take_io(&mut self) -> Io {
        std::mem::take(&mut self.names.io)
    }
    pub fn create(&mut self, n: u32) -> Result<(), Refusal> {
        if self.has(n) {
            return Ok(());
        }
        let version = self.next().map_err(host_error)?;
        let path = self.dir.join(format!("t{n}-{version}"));
        let file = self.names.fresh(&path).map_err(host_error)?;
        self.files.insert(
            n,
            Entry {
                file,
                path,
                version,
                staged: true,
                synced: false,
                length: 0,
                contents: Contents::Empty,
            },
        );
        Ok(())
    }
    pub fn remove(&mut self, n: u32) -> Result<(), Refusal> {
        if let Some(e) = self.files.get(&n) {
            self.names.retire(&e.path).map_err(host_error)?;
            self.files.remove(&n);
        }
        Ok(())
    }
    fn publish(&mut self, mut manifest: Vec<u8>) -> io::Result<()> {
        change_header(&mut manifest, 1, 2).map_err(data_error)?;
        let (_, runs, logs, first) = manifest_files(&manifest).map_err(data_error)?;
        let runs_named = !runs.is_empty();
        for n in runs {
            let run = self.files.get_mut(&n).ok_or(io::ErrorKind::NotFound)?;
            if !run.synced {
                return Err(io::ErrorKind::InvalidData.into());
            }
            if run.staged {
                let path = self.dir.join(format!("r{n}"));
                self.names.name_synced(&run.path, &path)?;
                run.path = path;
                run.version = 0;
                run.staged = false;
            }
        }
        let id = self.next()?;
        self.names
            .bytes(&self.dir.join(format!("m{id}")), &manifest)?;
        let mut root = Slot {
            incarnation: self.selector.incarnation,
            generation: self
                .root
                .generation
                .checked_add(1)
                .ok_or(io::ErrorKind::StorageFull)?,
            manifest: id,
            logs,
            commit: if runs_named {
                first.saturating_sub(1)
            } else {
                self.root.commit
            },
            ..Slot::default()
        };
        for (i, n) in logs.into_iter().enumerate() {
            if n != 0 {
                let e = self.files.get(&n).ok_or(io::ErrorKind::NotFound)?;
                if e.staged {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                root.versions[i] = e.version;
            }
        }
        let offset = (root.generation - 1) % 2 * UNIT as u64;
        let slot = layout_slot_bytes(root, false, &self.layout);
        self.names.arm();
        self.names.put(&self.slots, offset, &slot)?;
        self.names.barrier(&self.slots)?;
        if self.root.manifest != 0 {
            self.debris
                .push(self.dir.join(format!("m{}", self.root.manifest)));
        }
        self.root = root;
        if root.logs[1] != 0 {
            self.head()?;
        }
        self.cleanup()
    }
    /// A publication of runs (LLP 1172.026.004.002.000 §2.6): every run file the layout
    /// names is synced, then the older root slot is written and synced naming the layout
    /// and the logs of the manifest last written to `slot`. No file is created or named.
    pub fn publish_layout(&mut self, layout: &Layout, slot: u32) -> io::Result<()> {
        let mut manifest = self.manifests[slot as usize & 1].clone();
        change_header(&mut manifest, 1, 2).map_err(data_error)?;
        let (_, runs, logs, _) = manifest_files(&manifest).map_err(data_error)?;
        if !runs.is_empty() || logs[1] == 0 || layout.files.len() > SLOT_FILES {
            return Err(io::ErrorKind::InvalidData.into());
        }
        for f in &layout.files {
            let e = self.files.get(&f.number).ok_or(io::ErrorKind::NotFound)?;
            if !e.synced || e.staged || !matches!(e.contents, Contents::Run(_)) {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
        let mut root = Slot {
            generation: (self.root.generation.checked_add(1)).ok_or(io::ErrorKind::StorageFull)?,
            logs,
            commit: layout.commit,
            versions: [0; 2],
            ..self.root
        };
        for (i, n) in logs.into_iter().enumerate().filter(|(_, n)| *n != 0) {
            let e = self.files.get(&n).ok_or(io::ErrorKind::NotFound)?;
            root.versions[i] = e.version;
        }
        let offset = (root.generation - 1) % 2 * UNIT as u64;
        let bytes = layout_slot_bytes(root, false, layout);
        self.names.arm();
        self.names.put(&self.slots, offset, &bytes)?;
        self.names.barrier(&self.slots)?;
        (self.root, self.layout) = (root, layout.clone());
        self.head()?;
        self.cleanup()
    }
    /// A run file made as a log is: created under a staging name, its header written and
    /// synced, then renamed into place and its directory synced.
    pub fn create_run(&mut self, n: u32) -> io::Result<()> {
        if !self.has(n) {
            self.create(n)
                .map_err(|e| io::Error::other(e.to_string()))?;
        }
        let e = self.files.get_mut(&n).ok_or(io::ErrorKind::NotFound)?;
        if !e.staged || !matches!(e.contents, Contents::Empty) {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let (two, one) = run_headers();
        self.names.put(&e.file, 0, &two)?;
        let path = self.dir.join(format!("r{n}"));
        self.names.publish(&e.file, &e.path, &path)?;
        (e.path, e.version, e.staged, e.synced) = (path, 0, false, true);
        (e.contents, e.length) = (Contents::Run(one), two.len() as u64);
        Ok(())
    }
    fn cleanup(&mut self) -> io::Result<()> {
        while let Some(p) = self.debris.last() {
            self.names.retire(p)?;
            self.debris.pop();
        }
        Ok(())
    }
    pub fn head(&mut self) -> io::Result<()> {
        let generation = self
            .head_generation
            .checked_add(1)
            .ok_or(io::ErrorKind::StorageFull)?;
        let mut h = Slot {
            generation,
            ..self.root
        };
        for (i, n) in h.logs.into_iter().enumerate() {
            if n == 0 {
                continue;
            }
            let e = self.files.get(&n).ok_or(io::ErrorKind::NotFound)?;
            let Contents::Log(l) = &e.contents else {
                return Err(io::ErrorKind::InvalidData.into());
            };
            h.ends[i] = l.physical;
            h.commit = l.last;
        }
        self.names.arm();
        self.names.put(
            &self.slots,
            (2 + (generation - 1) % 2) * UNIT as u64,
            &layout_slot_bytes(h, true, &self.layout),
        )?;
        self.head_generation = generation;
        Ok(())
    }
    pub fn seal(&mut self) -> io::Result<()> {
        self.names.check()?;
        if let Some(e) = self.files.get_mut(&self.root.logs[1]) {
            if let Contents::Log(l) = &mut e.contents {
                l.seal(&e.file, &mut self.names)?;
            }
        }
        Ok(())
    }
    fn flush_file(&mut self, n: u32) -> io::Result<()> {
        if n < 2 {
            return self.publish(self.manifests[n as usize].clone());
        }
        let e = self.files.get_mut(&n).ok_or(io::ErrorKind::NotFound)?;
        if let Contents::Log(l) = &mut e.contents {
            if l.repair.is_some() {
                return self.recover(n);
            }
            if !e.staged {
                self.names.arm();
            }
            l.cover(&e.file, &mut self.names)?;
        }
        if e.staged && matches!(e.contents, Contents::Log(_)) {
            let path = self.dir.join(format!("l{n}-{}", e.version));
            self.names.publish(&e.file, &e.path, &path)?;
            e.staged = false;
            e.path = path;
        } else {
            self.names.barrier(&e.file)?;
        }
        e.synced = true;
        if let Contents::Log(l) = &mut e.contents {
            l.stream.settled();
        }
        Ok(())
    }
    /// Recovery writes the kept prefix to a fresh log, adopted only once a root names it.
    fn recover(&mut self, n: u32) -> io::Result<()> {
        let version = self.next()?;
        let Some(Entry {
            contents: Contents::Log(l),
            ..
        }) = self.files.get(&n)
        else {
            return Err(io::ErrorKind::InvalidData.into());
        };
        let mut log = l.aside();
        let path = self.dir.join(format!("t{n}-{version}"));
        let file = self.names.fresh(&path)?;
        let id = identity(self.selector.incarnation, n, version);
        log.rewrite(&file, &mut self.names, id)?;
        let named = self.dir.join(format!("l{n}-{version}"));
        self.names.publish(&file, &path, &named)?;
        log.stream.settled();
        let manifest = self
            .manifests
            .iter()
            .find(|m| !m.is_empty())
            .ok_or(io::ErrorKind::InvalidData)?
            .clone();
        let entry = Entry {
            file,
            path: named,
            version,
            staged: false,
            length: 0,
            synced: true,
            contents: Contents::Log(log),
        };
        let old = self.files.insert(n, entry).ok_or(io::ErrorKind::NotFound)?;
        let (retired, root) = (old.path.clone(), self.root.generation);
        self.debris.push(retired.clone());
        let published = self.publish(manifest);
        if published.is_err() && self.root.generation == root {
            self.debris.retain(|p| *p != retired);
            self.files.insert(n, old);
        }
        published
    }
}
impl FileLayer for Volume {
    fn len(&mut self, n: u32) -> Result<u64, FileError> {
        if n < 2 {
            return Ok(self.manifests[n as usize].len() as u64);
        }
        Ok(self.files.get(&n).ok_or(FileError::NotFound)?.len())
    }
    fn read(&mut self, n: u32, at: u64, out: &mut [u8]) -> Result<(), FileError> {
        let at = usize::try_from(at).map_err(|_| FileError::ShortRead)?;
        let end = at.checked_add(out.len()).ok_or(FileError::ShortRead)?;
        #[cfg(any(test, feature = "observe"))]
        {
            self.names.io.read_calls += 1;
            self.names.io.read_bytes += out.len() as u64;
        }
        let bytes = if n < 2 {
            &self.manifests[n as usize][..]
        } else {
            let e = self.files.get(&n).ok_or(FileError::NotFound)?;
            match &e.contents {
                Contents::Log(l) => l.view(),
                _ => {
                    self.names.read(&e.path).map_err(file_error)?;
                    e.file.read_exact_at(out, at as u64).map_err(file_error)?;
                    if let Contents::Run(header) = &e.contents {
                        if at < 16 {
                            let limit = end.min(16);
                            out[..limit - at].copy_from_slice(&header[at..limit]);
                        }
                    }
                    return Ok(());
                }
            }
        };
        out.copy_from_slice(bytes.get(at..end).ok_or(FileError::ShortRead)?);
        Ok(())
    }
    fn write(&mut self, n: u32, at: u64, b: &[u8]) -> Result<(), FileError> {
        if n < 2 {
            if at != 0 {
                return Err(FileError::Host("manifest needs a complete write".into()));
            }
            self.manifests[n as usize] = first_one(b);
            return Ok(());
        }
        let e = self.files.get_mut(&n).ok_or(FileError::NotFound)?;
        e.synced = false;
        if at == 0 && e.staged {
            let mut bytes = b.to_vec();
            match change_header(&mut bytes, 1, 2).map_err(|e| FileError::Host(e.to_string()))? {
                2 if b.len() == UNIT => {
                    let l = Log::new(b, identity(self.selector.incarnation, n, e.version));
                    bytes = l.first().map_err(file_error)?;
                    e.contents = Contents::Log(l);
                }
                3 => e.contents = Contents::Run(b[..16].try_into().unwrap()),
                _ => return Err(FileError::Host("expected a log or run header".into())),
            }
            self.names.put(&e.file, 0, &bytes)
        } else if let Contents::Log(l) = &mut e.contents {
            if !e.staged {
                self.names.arm();
            }
            l.append(&e.file, &mut self.names, at, b)
        } else {
            self.names.put(&e.file, at, b)
        }
        .map_err(file_error)?;
        e.length = e.length.max(at + b.len() as u64);
        Ok(())
    }
    fn truncate(&mut self, n: u32, len: u64) -> Result<(), FileError> {
        let e = self.files.get_mut(&n).ok_or(FileError::NotFound)?;
        if let Contents::Log(l) = &mut e.contents {
            let Some(r) = &mut l.repair else {
                return Err(FileError::Host("cannot truncate a published log".into()));
            };
            // A cut drops the records past it; a later extension adds only zeros.
            let end = usize::try_from(len).map_err(|_| FileError::NoSpace)?;
            r.records.retain(|&(at, n)| at + n <= end);
            r.logical.resize(end, 0);
            l.logical = len;
        } else if e.staged {
            self.names.resize(&e.file, len).map_err(file_error)?;
            e.length = len;
            e.synced = false;
        } else {
            return Err(FileError::Host("cannot truncate a published run".into()));
        }
        Ok(())
    }
    fn flush(&mut self, n: u32) -> Result<(), FileError> {
        self.flush_file(n).map_err(file_error)
    }
}

/// Format 1's view of a manifest that lists no run of format 1: its first commit is 1, and
/// the root slot states the last commit the runs hold (LLP 1172.026.004.002.000 §2.6).
fn first_one(b: &[u8]) -> Vec<u8> {
    let mut two = b.to_vec();
    let view = change_header(&mut two, 1, 2).ok().and_then(|_| {
        let (_, runs, logs, first) = manifest_files(&two).ok()?;
        let mut one = (runs.is_empty() && first > 1).then(|| manifest_logs(&two, logs, 1))??;
        change_header(&mut one, 2, 1).ok()?;
        Some(one)
    });
    view.unwrap_or_else(|| b.to_vec())
}
