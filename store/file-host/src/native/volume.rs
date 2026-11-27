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
    /// The file's identity, drawn when it was made.
    pub(super) id: u64,
    /// A recovery's log, named by its identity until it takes a file number of its own.
    recovered: bool,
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
    /// The epoch the open was granted, which every root it writes carries.
    epoch: u64,
    /// This open's session, which every frame it writes carries.
    session: u64,
    pub(super) root: Slot,
    /// The part layout the root names.
    pub(crate) layout: Layout,
    /// What each slot holds as this writer last wrote or read it.
    roots: [Option<Slot>; 3],
    heads: [Option<Slot>; 2],
    /// The root slot of the anchor, and the head slot holding its first head.
    anchor: Option<usize>,
    first_head: Option<usize>,
    head_generation: u64,
    manifests: [Vec<u8>; 2],
    pub(super) files: BTreeMap<u32, Entry>,
    pub(super) names: Names,
    debris: Vec<PathBuf>,
}
pub(super) fn own_name(name: &str) -> bool {
    let decimal = |n: &str| n.parse::<u32>().is_ok_and(|id| id.to_string() == n);
    let hex = |n: &str| n.len() == 16 && n.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'));
    match name.strip_suffix(".stage") {
        Some(stem) => stem == "0" || stem.strip_prefix('m').is_some_and(decimal),
        None => {
            name.strip_prefix(['r', 'm', 't']).is_some_and(decimal)
                || name
                    .strip_prefix('l')
                    .is_some_and(|n| match n.split_once('-') {
                        Some((a, b)) => decimal(a) && hex(b),
                        None => decimal(n),
                    })
        }
    }
}
impl Volume {
    pub(super) fn blank(
        dir: PathBuf,
        selector: Selector,
        lease: File,
        mut names: Names,
        epoch: u64,
    ) -> Result<Self, Refusal> {
        let slots = OpenOptions::new()
            .read(true)
            .write(true)
            .open(dir.join("0"))
            .map_err(missing)?;
        if slots.metadata().map_err(host_error)?.len() != (SLOTS * UNIT) as u64 {
            return Err(damage("invalid slots file length"));
        }
        let session = names.draw64().map_err(host_error)?;
        Ok(Self {
            dir,
            lease,
            slots,
            selector,
            epoch,
            session,
            root: Slot::default(),
            layout: Layout::default(),
            roots: [None; 3],
            heads: [None; 2],
            anchor: None,
            first_head: None,
            head_generation: 0,
            manifests: Default::default(),
            files: BTreeMap::new(),
            names,
            debris: Vec::new(),
        })
    }
    /// Reads the store the selector names, refusing an epoch below the root's before
    /// anything is written.
    pub(super) fn load(
        dir: PathBuf,
        selector: Selector,
        lease: File,
        names: Names,
        epoch: u64,
    ) -> Result<Self, Refusal> {
        let mut v = Self::blank(dir, selector, lease, names, epoch)?;
        let mut bytes = vec![0; SLOTS * UNIT];
        v.names.read(&v.dir.join("0")).map_err(host_error)?;
        v.slots.read_exact_at(&mut bytes, 0).map_err(missing)?;
        let slots = read_slots(&bytes, selector.store)?;
        let root = slots.root;
        if epoch < root.epoch {
            return Err(Refusal::Superseded {
                requested: epoch,
                recorded: root.epoch,
            });
        }
        (v.root, v.layout, v.roots, v.heads) = (root, slots.layout, slots.roots, slots.heads);
        v.anchor = Some(slots.anchor);
        // The anchor's first head is the older head under it: a later one never overwrites it.
        let anchor = slots.roots[slots.anchor].map(|r| r.generation);
        v.first_head = (0..2)
            .filter(|&i| v.heads[i].is_some_and(|h| Some(h.root) == anchor))
            .min_by_key(|&i| v.heads[i].map(|h| h.generation));
        v.head_generation = v
            .heads
            .iter()
            .flatten()
            .map(|h| h.generation)
            .max()
            .unwrap_or(0);
        let name = v.dir.join(format!("m{}", root.manifest));
        v.names.read(&name).map_err(host_error)?;
        let file = fs::read(&name).map_err(missing)?;
        let mut manifest = manifest_slot(&file, selector.store, root.manifest_id)?;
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
        let mut files: Vec<(u32, String, Option<u64>)> = runs
            .into_iter()
            .chain(parted)
            .map(|n| (n, format!("r{n}"), None))
            .collect();
        for i in (0..2).filter(|&i| logs[i] != 0) {
            files.push((logs[i], root.log_name(i), Some(root.ids[i])));
        }
        for (n, leaf, id) in files {
            let path = v.dir.join(&leaf);
            named.push(path.clone());
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .open(&path)
                .map_err(missing)?;
            let mut hdr = [0; 16];
            v.names.read(&path).map_err(host_error)?;
            file.read_exact_at(&mut hdr, 0).map_err(missing)?;
            let ids = |file| Ids {
                store: selector.store,
                file,
                session: v.session,
            };
            let contents = match (change_header(&mut hdr, 2, 1)?, id) {
                (3, None) => Contents::Run(hdr),
                (2, Some(id)) => {
                    Contents::Log(Log::load(&fs::read(&path).map_err(missing)?, ids(id))?)
                }
                _ => return Err(damage("manifest names a file of the wrong kind")),
            };
            v.files.insert(
                n,
                Entry {
                    length: file.metadata().map_err(missing)?.len(),
                    synced: true,
                    file,
                    path,
                    id: id.unwrap_or(0),
                    recovered: leaf.contains('-'),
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
            if !e.file_type().map_err(missing)?.is_file() || !own_name(name) {
                return Err(damage("unrecognized file in the native store directory"));
            }
            if !named.contains(&e.path()) {
                v.debris.push(e.path());
            }
        }
        Ok(v)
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
    /// Admits a commit: its group, its copy and two units kept for the next floor fit the
    /// live log's allocation, which grows by whole steps before the first visible write.
    pub fn admit(&mut self, batch: &Batch, mode: Durability) -> Result<(), Refusal> {
        let live = self.root.logs[1];
        // Two units stay free for the next floor and its copy, owed or a close's.
        let kept = 2 * UNIT as u64;
        #[cfg(test)]
        let kept = match self.names.medium.borrow().defect {
            super::explore_tests::Defect::SpendsKeptUnits => 0,
            _ => kept,
        };
        let available = self.available().map_err(host_error)?;
        let Some(Entry {
            contents: Contents::Log(log),
            file,
            ..
        }) = self.files.get_mut(&live)
        else {
            return Err(damage("root has no live log"));
        };
        let delta =
            log.stream
                .reservation(log.logical, log.physical, batch, mode == Durability::Strict);
        let need = (log.physical.next_multiple_of(UNIT as u64) + delta).saturating_add(kept);
        if need > log.allocated {
            let to = need.next_multiple_of(STEP);
            if to - log.allocated > available {
                return Err(Refusal::Full);
            }
            self.names.resize(file, to).map_err(host_error)?;
            log.allocated = to;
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
    /// Makes file `n` at its staging name, which no root names; a leftover there from an
    /// earlier session is removed first.
    pub fn create(&mut self, n: u32) -> Result<(), Refusal> {
        if self.has(n) {
            return Ok(());
        }
        let path = self.dir.join(format!("t{n}"));
        self.reuse(&path);
        if self.names.exists(&path).map_err(host_error)? {
            exact_store_files::NativeNames::unlink(&mut self.names, &path).map_err(host_error)?;
        }
        let id = self.names.draw64().map_err(host_error)?;
        let file = self.names.fresh(&path).map_err(host_error)?;
        self.files.insert(
            n,
            Entry {
                file,
                path,
                id,
                recovered: false,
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
    /// A root naming `logs`, the manifest `manifest` and the layout's commit, at the next
    /// generation and the open's epoch.
    fn next_root(&self, manifest: (u32, u64), logs: [u32; 2], commit: u64) -> io::Result<Slot> {
        let mut root = Slot {
            store: self.selector.store,
            generation: (self.root.generation.checked_add(1)).ok_or(io::ErrorKind::StorageFull)?,
            epoch: self.root.epoch.max(self.epoch),
            manifest: manifest.0,
            flags: self.root.flags & SELECTED,
            manifest_id: manifest.1,
            logs,
            commit,
            ..Slot::default()
        };
        for (i, n) in logs.into_iter().enumerate().filter(|(_, n)| *n != 0) {
            let e = self.files.get(&n).ok_or(io::ErrorKind::NotFound)?;
            if e.staged || !matches!(e.contents, Contents::Log(_)) {
                return Err(io::ErrorKind::InvalidData.into());
            }
            root.ids[i] = e.id;
            if e.recovered {
                root.flags |= RECOVERED[i];
            }
        }
        Ok(root)
    }
    /// Writes `root` to the older of the two root slots not holding the anchor and syncs,
    /// then its first head to the head slot not holding the anchor's first head and syncs:
    /// the root is then the anchor (LLP 1172.026.004.002.001 §1).
    fn write_root(&mut self, root: Slot, layout: &Layout) -> io::Result<()> {
        let slot = (0..3)
            .filter(|&i| Some(i) != self.anchor)
            .min_by_key(|&i| self.roots[i].map(|r| r.generation))
            .ok_or(io::ErrorKind::InvalidData)?;
        #[cfg(test)]
        let slot = match self.names.medium.borrow().defect {
            super::explore_tests::Defect::RootOverAnchor => self.anchor.unwrap_or(slot),
            _ => slot,
        };
        self.names.arm();
        let bytes = layout_slot_bytes(root, false, layout);
        self.names.put(&self.slots, (slot * UNIT) as u64, &bytes)?;
        self.names.barrier(&self.slots)?;
        self.roots[slot] = Some(root);
        (self.root, self.layout) = (root, layout.clone());
        let head = match self.first_head {
            Some(f) => 1 - f,
            None => self.older_head(),
        };
        self.write_head(head)?;
        self.names.barrier(&self.slots)?;
        (self.anchor, self.first_head) = (Some(slot), Some(head));
        Ok(())
    }
    /// The head slot not holding the newer valid head.
    fn older_head(&self) -> usize {
        let generation = |i: usize| self.heads[i].map(|h| h.generation);
        usize::from(generation(1) < generation(0))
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
                self.debris.retain(|p| *p != path);
                self.names.name_synced(&run.path, &path)?;
                run.path = path;
                run.staged = false;
            }
        }
        // A manifest takes the number of the root that first names it.
        let number = (self.root.generation + 1)
            .try_into()
            .map_err(|_| io::ErrorKind::StorageFull)?;
        let id = self.names.draw64()?;
        let file = manifest_file(&manifest, self.selector.store, id);
        let path = self.dir.join(format!("m{number}"));
        self.reuse(&path);
        self.names.bytes(&path, &file)?;
        let commit = if runs_named {
            first.saturating_sub(1)
        } else {
            self.root.commit
        };
        let root = self.next_root((number, id), logs, commit)?;
        if self.root.manifest != 0 {
            self.debris
                .push(self.dir.join(format!("m{}", self.root.manifest)));
        }
        let layout = self.layout.clone();
        self.write_root(root, &layout)?;
        self.cleanup()
    }
    /// A root at the open's epoch, naming what the selected root names, before the open
    /// returns at an epoch above the root's.
    pub fn grant(&mut self) -> io::Result<()> {
        if self.root.epoch >= self.epoch {
            return Ok(());
        }
        let r = self.root;
        let root = self.next_root((r.manifest, r.manifest_id), r.logs, r.commit)?;
        let layout = self.layout.clone();
        self.write_root(root, &layout)
    }
    /// A publication of runs (LLP 1172.026.004.002.000 §2.6): every run file the layout
    /// names is synced, then a root is written and synced naming the layout and the logs of
    /// the manifest last written to `slot`. No file is created or named.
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
        let r = self.root;
        let root = self.next_root((r.manifest, r.manifest_id), logs, layout.commit)?;
        self.write_root(root, layout)?;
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
        self.debris.retain(|p| *p != path);
        self.names.publish(&e.file, &e.path, &path)?;
        (e.path, e.staged, e.synced) = (path, false, true);
        (e.contents, e.length) = (Contents::Run(one), two.len() as u64);
        Ok(())
    }
    /// A name a file is about to be made or renamed at is no longer a leftover to remove.
    fn reuse(&mut self, path: &Path) {
        self.debris.retain(|p| p != path);
    }
    /// Removes the files no root names; a staging name a later write reused is gone.
    fn cleanup(&mut self) -> io::Result<()> {
        while let Some(p) = self.debris.last().cloned() {
            if self.names.exists(&p)? {
                self.names.retire(&p)?;
            }
            self.debris.pop();
        }
        Ok(())
    }
    /// A head under the root naming each log's synced end, written where it changed: to
    /// the slot not holding the anchor's first head.
    pub fn head(&mut self) -> io::Result<()> {
        let slot = match self.first_head {
            Some(f) => 1 - f,
            None => self.older_head(),
        };
        let ends = self.ends()?;
        let newer = self.heads.iter().flatten().max_by_key(|h| h.generation);
        if newer.is_some_and(|h| h.root == self.root.generation && h.ends == ends) {
            return Ok(());
        }
        self.write_head(slot)
    }
    fn ends(&self) -> io::Result<[u64; 2]> {
        let mut ends = [0; 2];
        for (i, n) in self
            .root
            .logs
            .into_iter()
            .enumerate()
            .filter(|(_, n)| *n != 0)
        {
            let e = self.files.get(&n).ok_or(io::ErrorKind::NotFound)?;
            let Contents::Log(l) = &e.contents else {
                return Err(io::ErrorKind::InvalidData.into());
            };
            ends[i] = l.synced;
            #[cfg(test)]
            if self.names.medium.borrow().defect == super::explore_tests::Defect::HeadAtChainEnd {
                ends[i] = l.physical;
            }
        }
        Ok(ends)
    }
    fn write_head(&mut self, slot: usize) -> io::Result<()> {
        let generation = self
            .head_generation
            .checked_add(1)
            .ok_or(io::ErrorKind::StorageFull)?;
        let h = Slot {
            generation,
            root: self.root.generation,
            ends: self.ends()?,
            ..self.root
        };
        self.names.arm();
        self.names.put(
            &self.slots,
            ((3 + slot) * UNIT) as u64,
            &layout_slot_bytes(h, true, &self.layout),
        )?;
        (self.head_generation, self.heads[slot]) = (generation, Some(h));
        Ok(())
    }
    /// The floor the live log owes, with its copy, under its own barrier.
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
            let path = self.dir.join(format!("l{n}"));
            self.debris.retain(|p| *p != path);
            self.names.publish(&e.file, &e.path, &path)?;
            e.staged = false;
            e.path = path;
        } else {
            self.names.barrier(&e.file)?;
        }
        e.synced = true;
        if let Contents::Log(l) = &mut e.contents {
            l.settled();
        }
        Ok(())
    }
    /// Recovery writes the kept prefix to a fresh log at a name its own identity makes,
    /// allocated as the replaced log was, adopted only once a root names it.
    fn recover(&mut self, n: u32) -> io::Result<()> {
        // A name taken by a file no root names is drawn again.
        let (id, path) = loop {
            let id = self.names.draw64()?;
            let path = self.dir.join(format!("l{n}-{id:016x}"));
            if !self.names.exists(&path)? {
                break (id, path);
            }
        };
        let Some(Entry {
            contents: Contents::Log(l),
            ..
        }) = self.files.get(&n)
        else {
            return Err(io::ErrorKind::InvalidData.into());
        };
        let mut log = l.aside();
        let file = self.names.fresh(&path)?;
        log.allocated = log.allocated.max(STEP).next_multiple_of(STEP);
        self.names.resize(&file, log.allocated)?;
        log.ids.session = self.session;
        log.rewrite(&file, &mut self.names, id)?;
        self.names.barrier(&file)?;
        self.names.directory(&self.dir)?;
        log.settled();
        let manifest = self
            .manifests
            .iter()
            .find(|m| !m.is_empty())
            .ok_or(io::ErrorKind::InvalidData)?
            .clone();
        let entry = Entry {
            file,
            path,
            id,
            recovered: true,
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
        #[cfg(test)]
        if self.names.medium.borrow().defect == super::explore_tests::Defect::FloorFirst {
            self.seal().map_err(|e| FileError::Host(e.to_string()))?;
        }
        let e = self.files.get_mut(&n).ok_or(FileError::NotFound)?;
        e.synced = false;
        if at == 0 && e.staged {
            let mut bytes = b.to_vec();
            match change_header(&mut bytes, 1, 2).map_err(|e| FileError::Host(e.to_string()))? {
                2 if b.len() == UNIT => {
                    let ids = Ids {
                        store: self.selector.store,
                        file: e.id,
                        session: self.session,
                    };
                    let mut l = Log::new(b, ids);
                    bytes = l.first().map_err(file_error)?;
                    // A fresh log's extent reads zero: a commit's writes land inside it.
                    self.names.resize(&e.file, STEP).map_err(file_error)?;
                    l.allocated = STEP;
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
