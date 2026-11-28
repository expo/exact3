pub(super) use super::handles::{opened, Descriptor};
use super::log::Log;
use super::*;

pub(super) enum Contents {
    Empty,
    /// A run file, with format 1's header a read of its first bytes answers where format 1
    /// wrote it. The engine checks a run file the root's list names at its first use (§5).
    Run(Option<[u8; 16]>),
    Log(Log),
}
pub(super) struct Entry {
    /// The descriptor, opened at the file's first use in this session: an open opens no
    /// run file (LLP 1172.026.004.002.001 §1, item 5). A run file's is closed where the
    /// handle's cap needs its place, and opened again by name (`handles`).
    pub(super) file: Descriptor,
    pub(super) path: PathBuf,
    /// The file's identity, drawn when it was made.
    pub(super) id: u64,
    /// Whether its name is durable: its directory was synced since it was made. A root
    /// names only such a file.
    pub(super) named: bool,
    /// Its length, raised by this session's writes; a run file's is asked by its name at
    /// its first use, not at open (LLP 1172.026.004.002.001 §5).
    pub(super) length: Option<u64>,
    pub(super) synced: bool,
    pub(super) contents: Contents,
}
impl Entry {
    fn len(&self) -> u64 {
        match &self.contents {
            Contents::Log(l) => l.logical,
            _ => self.length.unwrap_or(0),
        }
    }
}

pub(crate) struct Volume {
    pub(super) dir: PathBuf,
    pub(super) lease: File,
    pub(super) slots: File,
    pub(super) selector: Selector,
    /// The epoch the open was granted, which every root it writes carries.
    pub(super) epoch: u64,
    /// This open's session, which every frame it writes carries.
    pub(super) session: u64,
    pub(super) root: Slot,
    /// The part layout the root names.
    pub(crate) layout: Layout,
    /// What each slot holds as this writer last wrote or read it.
    pub(super) roots: [Option<Slot>; 3],
    pub(super) heads: [Option<Slot>; 2],
    /// The root slot of the anchor, and the head slot holding its first head.
    pub(super) anchor: Option<usize>,
    pub(super) first_head: Option<usize>,
    head_generation: u64,
    pub(super) manifests: [Vec<u8>; 2],
    /// The manifest file the root names, as read, and the next file number it states.
    pub(super) manifest_next: u32,
    pub(super) files: BTreeMap<u32, Entry>,
    /// Numbers the engine made that no write has given a kind yet: a file is made at its
    /// final name, `l<n>` or `r<n>`, by its first write.
    pub(super) pending: std::collections::BTreeSet<u32>,
    /// Run files a staging made whose names its directory sync has not yet covered: only
    /// the staging's own completed sync clears them, and no root may name one.
    uncovered: std::collections::BTreeSet<u32>,
    /// Staged run files nothing has been written to, with their kind (values or parts):
    /// each one's header is written at its first write.
    unheaded: BTreeMap<u32, bool>,
    pub(super) names: Names,
    /// Manifests a publication replaced, unlinked once the root naming its successor has
    /// its first head synced.
    retired: Vec<PathBuf>,
    #[cfg(feature = "observe")]
    pub(super) retirements: u64,
    /// While the engine opens: a flush of the live log is the open's to settle.
    pub(super) opening: bool,
    /// Files no root names are removed by the session's first maintenance slice.
    pub(super) swept: bool,
    /// While creation's engine writes its first log under the staging name: the files are
    /// synced, and named and published by creation's own steps (§5).
    creating: bool,
    /// Each manifest slot as it was before a write the next flush publishes: a publication
    /// refused before its first visible write leaves the slot as it was (§4).
    replaced: [Option<Vec<u8>>; 2],
    /// The witness an uncopied strict group owes, and the work served since its reply.
    pub(super) witness: super::witness::Witness,
    /// The run files whose descriptors are open, at most a cap of them.
    pub(super) handles: super::handles::Handles,
}
/// The host's names inside an incarnation besides `0`, matched exactly: `l`, `r` or `m`
/// followed by a decimal number without leading zeros.
pub(super) fn own_name(name: &str) -> bool {
    let decimal = |n: &str| n.parse::<u32>().is_ok_and(|id| id.to_string() == n);
    name.strip_prefix(['l', 'r', 'm']).is_some_and(decimal)
}
impl Volume {
    /// Creation's step 2 (§5): the slots file made in the staged incarnation, at its
    /// length; the engine then writes the first log, and `complete` the rest.
    pub(super) fn creating(
        dir: PathBuf,
        selector: Selector,
        lease: File,
        mut names: Names,
        epoch: u64,
    ) -> Result<Self, Refusal> {
        let slots = names.fresh(&dir.join("0")).map_err(host_error)?;
        names
            .resize(&slots, (SLOTS * UNIT) as u64)
            .map_err(host_error)?;
        let mut v = Self::blank(dir, selector, lease, names, epoch, slots)?;
        v.creating = true;
        Ok(v)
    }
    fn blank(
        dir: PathBuf,
        selector: Selector,
        lease: File,
        mut names: Names,
        epoch: u64,
        slots: File,
    ) -> Result<Self, Refusal> {
        let session = names.draw64().map_err(host_error)?;
        Ok(Self {
            dir,
            lease,
            slots,
            selector,
            epoch,
            session,
            root: Slot::default(),
            layout: Layout {
                store: selector.store,
                ..Layout::default()
            },
            roots: [None; 3],
            heads: [None; 2],
            anchor: None,
            first_head: None,
            head_generation: 0,
            manifests: Default::default(),
            manifest_next: 0,
            files: BTreeMap::new(),
            pending: Default::default(),
            uncovered: Default::default(),
            unheaded: BTreeMap::new(),
            names,
            retired: Vec::new(),
            #[cfg(feature = "observe")]
            retirements: 0,
            opening: false,
            swept: false,
            creating: false,
            replaced: Default::default(),
            witness: Default::default(),
            handles: super::handles::Handles::new(),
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
        let slots = OpenOptions::new()
            .read(true)
            .write(true)
            .open(dir.join("0"))
            .map_err(missing)?;
        names::tally(&dir.join("0"), names::Op::Open);
        names::tally(&dir.join("0"), names::Op::Length);
        if slots.metadata().map_err(host_error)?.len() != (SLOTS * UNIT) as u64 {
            return Err(damage("invalid slots file length"));
        }
        let mut v = Self::blank(dir, selector, lease, names, epoch, slots)?;
        v.opening = true;
        let mut bytes = vec![0; SLOTS * UNIT];
        v.names.read(&v.dir.join("0")).map_err(host_error)?;
        v.slots.read_exact_at(&mut bytes, 0).map_err(missing)?;
        names::tally(&v.dir.join("0"), names::Op::Read(bytes.len()));
        let slots = read_slots(&bytes, selector.store)?;
        let root = slots.root;
        // A counter that cannot advance is damage, since no store reaches its maximum
        // otherwise (§6, Counters); the root generation's is read with the slots.
        let stuck = [
            (root.epoch == u64::MAX, "epoch"),
            (root.commit == u64::MAX, "last commit"),
            (
                u32::try_from(root.generation + 1).is_err(),
                "manifest number",
            ),
        ];
        if let Some((_, counter)) = stuck.iter().find(|s| s.0 && !v.seeded("CountersUnchecked")) {
            return Err(damage(&format!("the {counter} cannot advance")));
        }
        if epoch < root.epoch {
            return Err(Refusal::Superseded {
                requested: epoch,
                recorded: root.epoch,
            });
        }
        (v.root, v.layout, v.roots, v.heads) = (root, slots.layout, slots.roots, slots.heads);
        v.layout = list_past_slot(&mut v.names, &v.dir, v.layout)?;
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
        let file = names::read_whole(&name).map_err(missing)?;
        let mut manifest = manifest_slot(&file, selector.store, root.manifest_id)?;
        let (generation, runs, _, _) = manifest_files(&manifest)?;
        v.manifest_next = u32::from_le_bytes(manifest[32..36].try_into().unwrap());
        if v.manifest_next == u32::MAX && !v.seeded("CountersUnchecked") {
            return Err(damage("the next file number cannot advance"));
        }
        // A publication of runs writes the root alone: its logs stand, and the root's commit
        // field is the last commit the runs hold. Format 1's view of a manifest listing no
        // run of format 1 states first commit 1, and the epoch the open is granted, which
        // the open records in a root before it returns.
        if runs.is_empty() {
            let shown = manifest_with(&manifest, root.logs, 1, epoch, v.manifest_next);
            manifest = shown.ok_or_else(|| damage("root disagrees with its manifest"))?;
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
            let ids = |file| Ids {
                store: selector.store,
                file,
                session: v.session,
            };
            // A run file is read first where it is used, not at open (§5).
            let named = v.layout.files.iter().find(|f| f.number == n);
            let file = Descriptor::default();
            let (contents, length) = match (id, named) {
                // A run file's length and descriptor wait for its first use.
                (None, Some(_)) => (Contents::Run(None), None),
                (Some(id), _) => {
                    let log = opened(&file, &path).map_err(missing)?;
                    names::tally(&path, names::Op::Length);
                    let length = log.metadata().map_err(missing)?.len();
                    let mut bytes =
                        vec![0; usize::try_from(length).map_err(|_| damage("log too long"))?];
                    v.names.read(&path).map_err(host_error)?;
                    log.read_exact_at(&mut bytes, 0).map_err(missing)?;
                    names::tally(&path, names::Op::Read(bytes.len()));
                    let mut hdr: [u8; 16] = bytes
                        .get(..16)
                        .ok_or_else(|| damage("short log header"))?
                        .try_into()
                        .unwrap();
                    if change_header(&mut hdr, 2, 1)? != 2 {
                        return Err(damage("manifest names a file of the wrong kind"));
                    }
                    (Contents::Log(Log::load(&bytes, ids(id))?), Some(length))
                }
                _ => return Err(damage("manifest names a file of the wrong kind")),
            };
            let id = id.or(named.map(|f| f.id));
            v.files.insert(
                n,
                Entry {
                    length,
                    synced: true,
                    file,
                    path,
                    id: id.unwrap_or(0),
                    named: true,
                    contents,
                },
            );
            // Seeded: the open opens every run file, as many as the cap holds at once.
            if v.seeded("OpensEveryRunFile") {
                v.hold(n).map_err(missing)?;
            }
        }
        Ok(v)
    }
    pub fn present(&self) -> Vec<u32> {
        let mut out: Vec<u32> = [0, 1]
            .into_iter()
            .chain(self.files.keys().copied())
            .chain(self.pending.iter().copied())
            .collect();
        out.sort_unstable();
        out
    }
    /// Whether `n` is a run file: at open, exactly the files the root's layout names.
    pub fn kept(&self, n: u32) -> bool {
        let run = |e: &Entry| matches!(e.contents, Contents::Run(_));
        self.files.get(&n).is_some_and(run)
    }
    pub fn has(&self, n: u32) -> bool {
        n < 2 || self.files.contains_key(&n) || self.pending.contains(&n)
    }
    /// The bytes the files hold, a run file whose length is not yet asked at its published
    /// end; without the run files where `besides_runs`. Free space on the volume already
    /// excludes replaced and pinned files.
    pub fn held(&self, besides_runs: bool) -> u64 {
        let run = |e: &Entry| matches!(e.contents, Contents::Run(_));
        let known = |e: &&Entry| !run(e) || (!besides_runs && e.length.is_some());
        let held: u64 = self.files.values().filter(known).map(Entry::len).sum();
        let unknown = |f: &&exact_store_web::native::runs::RunFile| {
            self.files
                .get(&f.number)
                .is_some_and(|e| e.length.is_none())
        };
        let ends = self.layout.files.iter().filter(unknown).map(|f| f.end);
        held + if besides_runs { 0 } else { ends.sum() }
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
            path,
            ..
        }) = self.files.get_mut(&live)
        else {
            return Err(damage("root has no live log"));
        };
        let file = opened(file, path).map_err(host_error)?;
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
        self.handles.begin();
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
            let files = &self.files;
            self.uncovered.retain(|n| files.contains_key(n));
        }
        result
    }
    pub fn space(&mut self, retired: &[u32]) -> Result<Space, Refusal> {
        let mut disk = 64u64;
        self.names.read(&self.dir).map_err(host_error)?;
        names::tally(&self.dir, names::Op::Listing);
        for entry in self.listing(self.dir.clone()).map_err(host_error)? {
            let entry = entry.map_err(host_error)?;
            names::tally(&entry.path(), names::Op::Length);
            let length = entry.metadata().map_err(host_error)?.len();
            disk = disk.checked_add(length).ok_or(Refusal::Full)?;
        }
        let mut reclaimable = 0u64;
        for &n in retired {
            self.hold(n).map_err(host_error)?;
            let Some(e) = self.files.get(&n) else {
                continue;
            };
            let len = opened(&e.file, &e.path).map_err(host_error)?.metadata();
            let len = len.map_err(host_error)?.len();
            reclaimable = reclaimable.checked_add(len).ok_or(Refusal::Full)?;
        }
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
        let io = std::mem::take(&mut self.names.io);
        self.names.io.most_descriptors = self.descriptors();
        io
    }
    /// Records file `n`, which its first write makes at its final name.
    pub fn create(&mut self, n: u32) -> Result<(), Refusal> {
        if !self.has(n) {
            self.pending.insert(n);
        }
        Ok(())
    }
    /// Makes `name` for file `n`, which no root names: a leftover at that name, which no
    /// root names either, is removed first (LLP 1172.026.004.002.001 §5).
    pub(super) fn make(&mut self, n: u32, name: &str) -> io::Result<()> {
        let path = self.dir.join(name);
        if self.names.exists(&path)? {
            exact_store_files::NativeNames::unlink(&mut self.names, &path)?;
        }
        let id = self.opening("the kernel's generator", Names::draw64)?;
        let run = name.starts_with('r');
        if run {
            self.room_for_one();
        }
        let file = self.opening(&format!("making {name}"), |n| n.fresh(&path))?;
        self.pending.remove(&n);
        self.files.insert(
            n,
            Entry {
                file: file.into(),
                path,
                id,
                named: false,
                synced: false,
                length: Some(0),
                contents: Contents::Empty,
            },
        );
        match run {
            true => self.made_run(n),
            false => self.counted(),
        }
        Ok(())
    }
    pub fn remove(&mut self, n: u32) -> Result<(), Refusal> {
        self.pending.remove(&n);
        self.uncovered.remove(&n);
        self.unheaded.remove(&n);
        if let Some(e) = self.files.get(&n) {
            self.retire(&e.path.clone()).map_err(host_error)?;
            self.forget(n);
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
            if !e.named || !matches!(e.contents, Contents::Log(_)) {
                return Err(io::ErrorKind::InvalidData.into());
            }
            root.ids[i] = e.id;
        }
        Ok(root)
    }
    /// Writes `root` to the older of the two root slots not holding the anchor and syncs,
    /// then its first head to the head slot not holding the anchor's first head and syncs:
    /// the root is then the anchor (LLP 1172.026.004.002.001 §1).
    /// A seeded certification: root and head written, neither synced.
    #[cfg(any(test, feature = "observe"))]
    pub(super) fn write_root_unsynced(&mut self, root: Slot, layout: &Layout) -> io::Result<()> {
        let slot = (0..3)
            .filter(|&i| Some(i) != self.anchor)
            .min_by_key(|&i| self.roots[i].map(|r| r.generation))
            .ok_or(io::ErrorKind::InvalidData)?;
        self.names.arm();
        let bytes = layout_slot_bytes(root, false, layout);
        self.names.put(&self.slots, (slot * UNIT) as u64, &bytes)?;
        self.roots[slot] = Some(root);
        (self.root, self.layout) = (root, layout.clone());
        let head = self.first_head.map_or_else(|| self.older_head(), |f| 1 - f);
        self.write_head(head)?;
        (self.anchor, self.first_head) = (Some(slot), Some(head));
        Ok(())
    }
    pub(super) fn write_root(&mut self, root: Slot, layout: &Layout) -> io::Result<()> {
        self.write_root_then(root, layout, true)
    }
    /// As `write_root`; the head is left unsynced unless `sync_head`.
    pub(super) fn write_root_then(
        &mut self,
        root: Slot,
        layout: &Layout,
        sync_head: bool,
    ) -> io::Result<()> {
        let slot = (0..3)
            .filter(|&i| Some(i) != self.anchor)
            .min_by_key(|&i| self.roots[i].map(|r| r.generation))
            .ok_or(io::ErrorKind::InvalidData)?;
        #[cfg(test)]
        let slot = match self.names.medium.borrow().defect {
            super::explore_tests::Defect::RootOverAnchor => self.anchor.unwrap_or(slot),
            super::explore_tests::Defect::NeitherNewest => {
                let mut by_age = [0, 1, 2];
                by_age.sort_by_key(|&i| self.roots[i].map(|r| r.generation));
                by_age[0]
            }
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
        if sync_head {
            self.names.barrier(&self.slots)?;
        }
        (self.anchor, self.first_head) = (Some(slot), Some(head));
        Ok(())
    }
    /// Creation's steps 3 to 6 (§5), once the engine has written and synced the first log:
    /// the manifest, and a root without `selected` with its first head in the slots file,
    /// each synced, then the staged incarnation's directory; the incarnation renamed to
    /// `active` and the partition directory synced; the selector; then the root recording
    /// it, synced, and its first head.
    pub fn complete(&mut self, active: PathBuf) -> io::Result<()> {
        self.creating = false;
        let generation = |m: &Vec<u8>| {
            let mut two = m.clone();
            change_header(&mut two, 1, 2).ok()?;
            manifest_files(&two).ok().map(|f| f.0)
        };
        let mut manifest = (self.manifests.iter())
            .filter(|m| !m.is_empty())
            .max_by_key(|m| generation(m))
            .ok_or(io::ErrorKind::InvalidData)?
            .clone();
        change_header(&mut manifest, 1, 2).map_err(data_error)?;
        let (_, runs, logs, _) = manifest_files(&manifest).map_err(data_error)?;
        if !runs.is_empty() || logs[1] == 0 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let id = self.write_manifest(&manifest)?;
        // Their directory is synced below, before the incarnation has the name a selector gives.
        self.files.values_mut().for_each(|e| e.named = true);
        let root = self.next_root((self.manifest_number()?, id), logs, self.root.commit)?;
        let bytes = layout_slot_bytes(root, false, &self.layout);
        self.names.put(&self.slots, 0, &bytes)?;
        (self.root, self.roots[0]) = (root, Some(root));
        self.write_head(0)?;
        self.names.barrier(&self.slots)?;
        (self.anchor, self.first_head) = (Some(0), Some(0));
        self.sync_directory(self.dir.clone())?;
        let partition = active
            .parent()
            .ok_or(io::ErrorKind::InvalidInput)?
            .to_owned();
        let selector = selector_bytes(self.selector);
        if self.seeded("SelectorFirst") {
            self.publish_selector(&partition, &selector)?;
        }
        if self.dir != active {
            exact_store_files::NativeNames::rename(&mut self.names, &self.dir, &active)?;
            self.sync_directory(partition.clone())?;
        }
        for e in self.files.values_mut() {
            e.path = active.join(e.path.file_name().ok_or(io::ErrorKind::InvalidInput)?);
        }
        self.dir = active;
        if !self.seeded("SelectorFirst") {
            self.publish_selector(&partition, &selector)?;
        }
        self.certify_then(false)
    }
    /// The head slot not holding the newer valid head.
    pub(super) fn older_head(&self) -> usize {
        let generation = |i: usize| self.heads[i].map(|h| h.generation);
        usize::from(generation(1) < generation(0))
    }
    fn publish(&mut self, mut manifest: Vec<u8>) -> io::Result<()> {
        change_header(&mut manifest, 1, 2).map_err(data_error)?;
        let (_, runs, logs, first) = manifest_files(&manifest).map_err(data_error)?;
        let runs_named = !runs.is_empty();
        for n in &runs {
            if !self.files.get(n).ok_or(io::ErrorKind::NotFound)?.synced {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
        self.name_files()?;
        let id = self.write_manifest(&manifest)?;
        self.sync_directory(self.dir.clone())?;
        let commit = if runs_named {
            first.saturating_sub(1)
        } else {
            self.root.commit
        };
        let number = self.manifest_number()?;
        let root = self.next_root((number, id), logs, commit)?;
        if self.root.manifest != 0 {
            self.retired
                .push(self.dir.join(format!("m{}", self.root.manifest)));
        }
        let layout = self.layout.clone();
        self.write_root(root, &layout)?;
        self.cleanup()
    }
    /// A manifest takes the number of the root that first names it.
    pub(super) fn manifest_number(&self) -> io::Result<u32> {
        (self.root.generation + 1)
            .try_into()
            .map_err(|_| io::ErrorKind::StorageFull.into())
    }
    /// Makes the manifest file of the next root at its final name, written and synced;
    /// the caller syncs the directory. Answers its identity.
    pub(super) fn write_manifest(&mut self, manifest: &[u8]) -> io::Result<u64> {
        let number = self.manifest_number()?;
        let id = self.opening("the kernel's generator", Names::draw64)?;
        let file = manifest_file(manifest, self.selector.store, id);
        let path = self.dir.join(format!("m{number}"));
        if self.names.exists(&path)? {
            exact_store_files::NativeNames::unlink(&mut self.names, &path)?;
        }
        let what = format!("making m{number}");
        let handle = self.opening(&what, |n| n.fresh(&path))?;
        self.names.put(&handle, 0, &file)?;
        self.names.barrier(&handle)?;
        Ok(id)
    }
    /// Syncs the directory once where a file this session made is not yet named.
    fn name_files(&mut self) -> io::Result<()> {
        if self.files.values().any(|e| !e.named) {
            self.sync_directory(self.dir.clone())?;
            self.files.values_mut().for_each(|e| e.named = true);
        }
        Ok(())
    }
    /// A publication of runs (LLP 1172.026.004.002.000 §2.6): every run file the layout
    /// names is synced, then a root is written and synced naming the layout and the logs of
    /// the manifest last written to `slot`. No file is created or named.
    pub fn publish_layout(&mut self, layout: &Layout, slot: u32) -> io::Result<()> {
        let mut manifest = self.manifests[slot as usize & 1].clone();
        change_header(&mut manifest, 1, 2).map_err(data_error)?;
        let (_, runs, logs, _) = manifest_files(&manifest).map_err(data_error)?;
        if !runs.is_empty() || logs[1] == 0 || !exact_store_web::native::fits(layout) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        for f in &layout.files {
            if self.uncovered.contains(&f.number) {
                let named = format!("r{}", f.number);
                let why = format!("{named} is named by no directory sync; no root names it");
                return Err(io::Error::new(io::ErrorKind::InvalidData, why));
            }
            if self.unheaded.contains_key(&f.number) {
                let why = format!("r{} is staged and unwritten; no root names it", f.number);
                return Err(io::Error::new(io::ErrorKind::InvalidData, why));
            }
            let e = self.files.get(&f.number).ok_or(io::ErrorKind::NotFound)?;
            if !e.synced || !e.named || !matches!(e.contents, Contents::Run(_)) || e.id != f.id {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
        let r = self.root;
        let root = self.next_root((r.manifest, r.manifest_id), logs, layout.commit)?;
        self.write_root(root, layout)?;
        self.cleanup()
    }
    /// Stages run files (LLP 1172.026.004.002.003 §10): each made empty at its final name
    /// and its descriptor closed, then one directory sync names them all. A staged file's
    /// header, with the store's identity and its own, is written at its first write, so
    /// it holds no descriptor and no unsynced byte until its first use opens it again by
    /// name, its identity checked. No root names a staged file until a publication that
    /// appended to it syncs it, covering the header. Nothing a root names is written, so a
    /// failure here stops nothing: the call's refusal unlinks the files it made, and
    /// nothing names them. Answers their identities.
    pub fn stage_runs(&mut self, runs: &[(u32, bool)]) -> io::Result<Vec<u64>> {
        let mut ids = Vec::with_capacity(runs.len());
        for &(n, values) in runs {
            if self.files.contains_key(&n) {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            self.make(n, &format!("r{n}"))?;
            self.uncovered.insert(n);
            self.unheaded.insert(n, values);
            let e = self.files.get_mut(&n).ok_or(io::ErrorKind::NotFound)?;
            // Nothing is written to it, so nothing waits on its descriptor.
            (e.contents, e.length, e.synced) = (Contents::Run(None), Some(0), true);
            ids.push(e.id);
            if !self.seeded("StagedHeld") {
                self.close_staged(n)?;
            }
        }
        // The one place a staged name is covered: this staging's own directory sync.
        if !self.seeded("StagingUnsynced") {
            self.sync_directory(self.dir.clone())?;
            for &(n, _) in runs {
                self.uncovered.remove(&n);
                if let Some(e) = self.files.get_mut(&n) {
                    e.named = true;
                }
            }
        }
        Ok(ids)
    }
    /// Unlinks the manifests the last publication replaced, once its root has its first
    /// head synced.
    fn cleanup(&mut self) -> io::Result<()> {
        while let Some(p) = self.retired.last().cloned() {
            if self.names.exists(&p)? {
                self.retire(&p)?;
            }
            self.retired.pop();
        }
        Ok(())
    }
    /// A head under the root naming each log's synced end, written where it changed: to
    /// the slot not holding the anchor's first head.
    pub fn head(&mut self) -> io::Result<()> {
        let slot = match self.first_head {
            Some(f) if self.seeded("HeadOverFirst") => f,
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
    pub(super) fn ends(&self) -> io::Result<[u64; 2]> {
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
    pub(super) fn write_head(&mut self, slot: usize) -> io::Result<()> {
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
    /// A maintenance slice begins: the session's first removes the files no root names
    /// (LLP 1172.026.004.002.001 §3). It writes no floor (LLP 1172.026.004.002.003 §8).
    pub fn seal(&mut self) -> io::Result<()> {
        self.names.check()?;
        if !self.swept && !self.seeded("NoSweep") {
            self.sweep()?;
            self.sweep_partition()?;
            self.swept = true;
        }
        self.slicing()
    }
    /// Once the root records that the selector naming this incarnation is durable, every
    /// other incarnation in the partition, staged or not, and a staged selector are what
    /// an unfinished creation or destroy left: removed whole, with no test of contents (§5).
    fn sweep_partition(&mut self) -> io::Result<()> {
        let partition = self.dir.parent().ok_or(io::ErrorKind::InvalidInput)?;
        if self.root.flags & SELECTED == 0 {
            return Ok(());
        }
        let partition = partition.to_owned();
        self.names.read(&partition)?;
        let mut removed = false;
        for e in fs::read_dir(&partition)? {
            let e = e?;
            let name = e.file_name();
            let name = name.to_str().unwrap_or_default();
            if e.path() == self.dir || name == "selector" || !super::partition_name(name) {
                continue;
            }
            match e.file_type()?.is_dir() {
                true => super::remove_all(&e.path(), &mut self.names)?,
                false => exact_store_files::NativeNames::unlink(&mut self.names, &e.path())?,
            }
            removed = true;
        }
        if removed {
            self.sync_directory(partition.clone())?;
            #[cfg(feature = "observe")]
            {
                self.retirements += 1;
            }
        }
        Ok(())
    }
    fn flush_file(&mut self, n: u32) -> io::Result<()> {
        if n < 2 && self.creating {
            return Ok(());
        }
        if n < 2 {
            let published = self.publish(self.manifests[n as usize].clone());
            let before = self.replaced[n as usize].take();
            let refused = published.is_err() && !self.names.armed();
            if let (true, Some(before)) = (refused && !self.seeded("ManifestViewKept"), before) {
                self.manifests[n as usize] = before;
            }
            return published;
        }
        if self.pending.contains(&n) {
            return Ok(());
        }
        // Seeded: a staged file's first use is published without its sync.
        let unsynced =
            self.seeded("FirstUseUnsynced") && !self.layout.files.iter().any(|f| f.number == n);
        self.hold(n)?;
        let e = self.files.get_mut(&n).ok_or(io::ErrorKind::NotFound)?;
        if unsynced && matches!(e.contents, Contents::Run(_)) {
            e.synced = true;
            return Ok(());
        }
        if let Contents::Log(l) = &mut e.contents {
            // The engine's open certifies its live log; the open decides what that writes.
            if l.repair.is_some() {
                return match self.opening {
                    true => Ok(()),
                    false => Err(io::ErrorKind::InvalidData.into()),
                };
            }
            if e.named {
                self.names.arm();
            }
            l.cover(opened(&e.file, &e.path)?, &mut self.names)?;
        }
        self.names.barrier(opened(&e.file, &e.path)?)?;
        e.synced = true;
        if let Contents::Log(l) = &mut e.contents {
            l.settled();
        }
        // A file this session made is named, its directory synced, before a root names it.
        if !e.named && !self.creating {
            self.sync_directory(self.dir.clone())?;
            if let Some(e) = self.files.get_mut(&n) {
                e.named = true;
            }
        }
        Ok(())
    }
}
impl FileLayer for Volume {
    fn len(&mut self, n: u32) -> Result<u64, FileError> {
        if n < 2 {
            return Ok(self.manifests[n as usize].len() as u64);
        }
        if self.pending.contains(&n) {
            return Ok(0);
        }
        let e = self.files.get_mut(&n).ok_or(FileError::NotFound)?;
        if let (Contents::Run(_), None) = (&e.contents, e.length) {
            names::tally(&e.path, names::Op::Length);
            e.length = Some(fs::metadata(&e.path).map_err(file_error)?.len());
        }
        Ok(e.len())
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
            self.hold(n).map_err(file_error)?;
            let e = self.files.get(&n).ok_or(FileError::NotFound)?;
            match &e.contents {
                Contents::Log(l) => l.view(),
                _ => {
                    self.names.read(&e.path).map_err(file_error)?;
                    let file = opened(&e.file, &e.path).map_err(file_error)?;
                    file.read_exact_at(out, at as u64).map_err(file_error)?;
                    names::tally(&e.path, names::Op::Read(out.len()));
                    if let Contents::Run(Some(header)) = &e.contents {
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
            let before = std::mem::replace(&mut self.manifests[n as usize], first_one(b));
            self.replaced[n as usize].get_or_insert(before);
            return Ok(());
        }
        #[cfg(test)]
        if self.names.medium.borrow().defect == super::explore_tests::Defect::FloorFirst {
            self.idle().map_err(|e| FileError::Host(e.to_string()))?;
        }
        let fresh = self.maintaining(n, b).map_err(file_error)?;
        // A file's first write gives its kind, and so its name.
        if self.pending.contains(&n) {
            let mut bytes = b.get(..16).ok_or(FileError::ShortRead)?.to_vec();
            let kind = change_header(&mut bytes, 1, 2).map_err(|e| FileError::Host(e.to_string()));
            let name = match kind? {
                2 => format!("l{n}"),
                _ => format!("r{n}"),
            };
            self.make(n, &name).map_err(file_error)?;
        }
        self.hold(n).map_err(file_error)?;
        let e = self.files.get_mut(&n).ok_or(FileError::NotFound)?;
        e.synced = false;
        let file = opened(&e.file, &e.path).map_err(file_error)?;
        // A staged file's first write puts its header first.
        if let Some(&values) = self.unheaded.get(&n) {
            arm_run(&mut self.names);
            let header = run_header(self.selector.store, e.id, values);
            self.names.put(file, 0, &header).map_err(file_error)?;
            self.unheaded.remove(&n);
            if let Some(length) = &mut e.length {
                *length = (*length).max(header.len() as u64);
            }
        }
        if at == 0 && matches!(e.contents, Contents::Empty) {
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
                    self.names.resize(file, STEP).map_err(file_error)?;
                    l.allocated = STEP;
                    e.contents = Contents::Log(l);
                }
                3 => e.contents = Contents::Run(b[..16].try_into().ok()),
                _ => return Err(FileError::Host("expected a log or run header".into())),
            }
            if matches!(e.contents, Contents::Run(_)) {
                arm_run(&mut self.names);
            }
            self.names.put(file, 0, &bytes)
        } else if let Contents::Log(l) = &mut e.contents {
            if e.named {
                self.names.arm();
            }
            l.append(file, &mut self.names, at, b)
        } else {
            arm_run(&mut self.names);
            self.names.put(file, at, b)
        }
        .map_err(file_error)?;
        if let Some(length) = &mut e.length {
            *length = (*length).max(at + b.len() as u64);
        }
        self.frozen(fresh).map_err(file_error)
    }
    fn truncate(&mut self, n: u32, len: u64) -> Result<(), FileError> {
        self.hold(n).map_err(file_error)?;
        let e = self.files.get_mut(&n).ok_or(FileError::NotFound)?;
        if let Contents::Log(l) = &mut e.contents {
            let Some(r) = &mut l.repair else {
                return Err(FileError::Host("cannot truncate a published log".into()));
            };
            // A cut drops the records past it; a later extension adds only zeros.
            let end = usize::try_from(len).map_err(|_| FileError::NoSpace)?;
            let kept = r.records.len();
            r.records.retain(|&(at, n)| at + n <= end);
            l.cut |= r.records.len() != kept || end < r.logical.len();
            r.logical.resize(end, 0);
            l.logical = len;
        } else if !e.named {
            self.names
                .resize(opened(&e.file, &e.path).map_err(file_error)?, len)
                .map_err(file_error)?;
            e.length = Some(len);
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

/// A write to a run file, staged or appended, is visible: its failure stops the writer
/// (LLP 1172.026.004.002.001 §4).
fn arm_run(names: &mut Names) {
    #[cfg(test)]
    if names.medium.borrow().defect == super::explore_tests::Defect::RunWriteAbsorbed {
        return;
    }
    names.arm();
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

/// The layout with the run files its root lists past the slot, read from their pages.
fn list_past_slot(names: &mut Names, dir: &Path, mut l: Layout) -> Result<Layout, Refusal> {
    let Some(root) = l.list.root else {
        return Ok(l);
    };
    let mut read = |at: exact_store_web::native::parts::table::Ref| {
        let path = dir.join(format!("r{}", at.file));
        names.read(&path).map_err(host_error)?;
        let mut page = vec![0; exact_store_web::native::runs::list::PAGE];
        let file = File::open(&path).map_err(missing)?;
        file.read_exact_at(&mut page, at.offset).map_err(missing)?;
        names::tally(&path, names::Op::Open);
        names::tally(&path, names::Op::Read(page.len()));
        Ok(page)
    };
    let trust = exact_store_web::native::runs::list::Trust::default();
    l.list =
        exact_store_web::native::runs::list::read(root, l.list.count, l.store, trust, &mut read)?;
    l.files.extend(l.list.files());
    l.files.sort_unstable_by_key(|f| f.number);
    if l.files.windows(2).any(|w| w[0].number == w[1].number) {
        return Err(damage("the run-file list names a file twice"));
    }
    Ok(l)
}
