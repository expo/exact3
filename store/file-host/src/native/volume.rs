pub(super) use super::handles::{opened, read_vectored_at, Descriptor};
use super::log::{Log, Seg};
use super::*;
use std::os::unix::fs::MetadataExt;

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
    /// Allocation held past the run's written end by an append slice.
    pub(super) reserved: u64,
    pub(super) synced: bool,
    pub(super) contents: Contents,
}
impl Entry {
    fn len(&self) -> u64 {
        match &self.contents {
            Contents::Log(l) => l.physical,
            _ => self.length.unwrap_or(0),
        }
    }
}

pub(crate) struct Volume {
    pub(super) dir: PathBuf,
    pub(super) slots: File,
    pub(super) selector: Selector,
    /// The epoch the open was granted, which every root it writes carries.
    pub(super) epoch: u64,
    /// This open's session, which every frame it writes carries.
    pub(super) session: u64,
    pub(super) root: Slot,
    #[cfg(test)]
    pub(super) opened_commit: u64,
    /// The part layout the root names.
    pub(crate) layout: Layout,
    /// What each slot holds as this writer last wrote or read it.
    pub(super) roots: [Option<Slot>; 3],
    pub(super) heads: [Option<Slot>; SLOTS - HEADS],
    /// The root slot of the anchor, and the head slot holding its first head.
    pub(super) anchor: Option<usize>,
    pub(super) first_head: Option<usize>,
    pub(super) head_generation: u64,
    pub(super) durable_head: Option<usize>,
    pub(super) head_resolution: Option<super::heads::Resolution>,
    /// The engine's two manifest slots, kept in memory: no manifest file exists, and an
    /// open shows the engine its manifest from the root (LLP 1172.026.004.002.003 §4).
    pub(super) manifests: [Vec<u8>; 2],
    /// The next file number the next root carries: the root's, raised past every number
    /// this session makes, so no number a root covered is made again after a cut.
    pub(super) next: u32,
    pub(super) files: BTreeMap<u32, Entry>,
    /// The engine's logs, each a segment of a log file in `files`, by log number: the
    /// newest is live (LLP 1172.026.004.002.003 §4).
    pub(super) segs: BTreeMap<u32, Seg>,
    /// Inside a maintenance slice: a flush of the live log is a freeze's, which makes no
    /// barrier.
    pub(super) slicing: bool,
    /// This slice owes a replacement for a waiting record, even below 8 MiB.
    pub(super) replace_for_record: bool,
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
    /// Retired names unlinked that no directory sync has carried yet, in memory only.
    pub(super) unlinked: super::retire::Unlinked,
    /// While the engine opens: a flush of the live log is the open's to settle.
    pub(super) opening: bool,
    /// Files no root names are removed by the session's first maintenance slice.
    pub(super) swept: bool,
    /// A sweep removed names from the incarnation's directory, or from the partition, that
    /// no sync of it has carried since: a sweep syncs it before it ends, though it finds
    /// nothing more to remove.
    pub(super) owed_dir_sync: bool,
    pub(super) owed_partition_sync: bool,
    /// While creation's engine writes its first log under the staging name: the files are
    /// synced, and named and published by creation's own steps (§5).
    pub(super) creating: bool,
    /// The witness an uncopied strict group owes, and the work served since its reply.
    pub(super) witness: super::witness::Witness,
    /// The run files whose descriptors are open, at most a cap of them.
    pub(super) handles: super::handles::Handles,
    /// The live log's written room ahead of its end.
    pub(super) fill: super::fill::Fill,
    /// Admissions a check refuses as full before they look at the log, while above zero.
    #[cfg(any(test, feature = "observe"))]
    pub(super) exhausted: std::sync::Arc<std::sync::atomic::AtomicU32>,
    // Drop the store files before releasing the lease.
    lease: Lease,
}
/// A failure once the selector names the store: a reopen may find it, so running out of
/// space is no definite answer, and the outcome is unknown.
fn unknown_outcome(error: io::Error) -> io::Error {
    match error.kind() {
        io::ErrorKind::StorageFull => io::Error::other(format!(
            "the store's selector is published and the store may be found on reopen: {error}"
        )),
        _ => error,
    }
}
/// The host's names inside an incarnation besides `0`, matched exactly: `l` or `r`
/// followed by a decimal number without leading zeros. No other name is the host's: the
/// sweep leaves it in place.
pub(super) fn own_name(name: &str) -> bool {
    let decimal = |n: &str| n.parse::<u32>().is_ok_and(|id| id.to_string() == n);
    name.strip_prefix(['l', 'r']).is_some_and(decimal)
}
impl Volume {
    /// Creation's step 2 (§5): the slots file made in the staged incarnation, at its
    /// length; the engine then writes the first log, and `complete` the rest.
    pub(super) fn creating(
        dir: PathBuf,
        selector: Selector,
        lease: Lease,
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
        lease: Lease,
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
            #[cfg(test)]
            opened_commit: 0,
            layout: Layout {
                store: selector.store,
                ..Layout::default()
            },
            roots: [None; 3],
            heads: [None; SLOTS - HEADS],
            anchor: None,
            first_head: None,
            head_generation: 0,
            durable_head: None,
            head_resolution: None,
            manifests: Default::default(),
            next: 0,
            files: BTreeMap::new(),
            segs: BTreeMap::new(),
            slicing: false,
            replace_for_record: false,
            pending: Default::default(),
            uncovered: Default::default(),
            unheaded: BTreeMap::new(),
            names,
            unlinked: Default::default(),
            opening: false,
            swept: false,
            owed_dir_sync: false,
            owed_partition_sync: false,
            creating: false,
            witness: Default::default(),
            handles: super::handles::Handles::new(),
            fill: Default::default(),
            #[cfg(any(test, feature = "observe"))]
            exhausted: Default::default(),
        })
    }
    /// Reads the store the selector names, refusing an epoch below the root's before
    /// anything is written.
    pub(super) fn load(
        dir: PathBuf,
        selector: Selector,
        lease: Lease,
        names: Names,
        requested: impl Into<Option<Epoch>>,
    ) -> Result<Self, Refusal> {
        let slots = OpenOptions::new()
            .read(true)
            .write(true)
            .open(dir.join("0"))
            .map_err(missing)?;
        names::tally(&dir.join("0"), names::Op::Open);
        names::tally(&dir.join("0"), names::Op::Length);
        let length = slots.metadata().map_err(host_error)?.len();
        let mut v = Self::blank(dir, selector, lease, names, 0, slots)?;
        v.opening = true;
        // The units a slots file of any version holds are read first: one of another
        // version is refused as such before its length is judged.
        let mut bytes = vec![0; (length.min((SLOTS * UNIT) as u64)) as usize];
        v.names.read(&v.dir.join("0")).map_err(host_error)?;
        v.slots.read_exact_at(&mut bytes, 0).map_err(missing)?;
        names::tally(&v.dir.join("0"), names::Op::Read(bytes.len()));
        if !v.seeded("VersionUnchecked") {
            exact_store_web::native::slots_version(&bytes)?;
        }
        exact_store_web::native::slots_length(length)?;
        let slots = read_slots(&bytes, selector.store)?;
        let root = slots.root;
        v.epoch = match requested.into() {
            Some(epoch) if epoch < root.epoch => {
                return Err(Refusal::Superseded {
                    requested: epoch,
                    recorded: root.epoch,
                });
            }
            Some(epoch) => epoch,
            None => {
                let epoch = root.epoch.saturating_add(1);
                validate_epoch(epoch)?;
                epoch
            }
        };
        (v.root, v.layout, v.roots, v.heads) = (root, slots.layout, slots.roots, slots.heads);
        v.layout = list_past_slot(&mut v.names, &v.dir, v.layout)?;
        v.anchor = Some(slots.anchor);
        // The anchor's first head is the oldest head under it: a later one never overwrites it.
        let anchor = slots.roots[slots.anchor].map(|r| r.generation);
        v.first_head = (0..v.heads.len())
            .filter(|&i| v.heads[i].is_some_and(|h| Some(h.root) == anchor))
            .min_by_key(|&i| v.heads[i].map(|h| h.generation));
        v.head_generation = v.newer().map_or(0, |h| h.generation);
        v.durable_head = slots.view.durable;
        if let Some((newest, oldest)) = slots.view.class {
            let at = (HEADS + newest) * UNIT;
            let layout = exact_store_web::native::head_layout(&bytes[at..at + UNIT])
                .ok_or_else(|| damage("invalid restatement layout"))?;
            let layout = if layout.list.root.is_some()
                && layout.list.root == v.layout.list.root
                && layout.list.count == v.layout.list.count
            {
                let mut layout = layout;
                layout.list = v.layout.list.clone();
                layout.files.extend(layout.list.files());
                layout.files.sort_unstable_by_key(|f| f.number);
                if layout.files.windows(2).any(|w| w[0].number == w[1].number) {
                    return Err(damage("the run-file list names a file twice"));
                }
                layout
            } else {
                list_past_slot(&mut v.names, &v.dir, layout)?
            };
            v.head_resolution = Some(super::heads::Resolution {
                newest,
                oldest,
                layout,
            });
        }
        // The engine is shown its manifest from the root: the root's generation, the epoch
        // the open is granted, which the open records in a root before it returns, the next
        // file number and the logs; no run of format 1, and first commit 1, since the root's
        // commit field is the last commit the runs hold (LLP 1172.026.004.002.000 §2.6).
        #[cfg(test)]
        if v.seeded("OpenReadsManifest") {
            let _ = names::read_whole(&v.dir.join(format!("m{}", root.generation)));
        }
        v.next = root.next;
        #[cfg(test)]
        if v.seeded("NextFromListing") {
            let listed = fs::read_dir(&v.dir).map_err(host_error)?.filter_map(|e| {
                let name = e.ok()?.file_name().into_string().ok()?;
                own_name(&name).then(|| name[1..].parse::<u32>().ok())?
            });
            v.next = listed.max().unwrap_or(2) + 1;
        }
        #[cfg(test)]
        if v.seeded("NextBelowRoot") {
            v.next = root.next.saturating_sub(1);
        }
        let parted = v.layout.files.iter().map(|f| f.number);
        for n in parted.collect::<Vec<_>>() {
            let path = v.dir.join(format!("r{n}"));
            let named = v.layout.files.iter().find(|f| f.number == n);
            // A run file's length and descriptor wait for its first use (§5).
            v.files.insert(
                n,
                Entry {
                    length: None,
                    reserved: 0,
                    synced: true,
                    file: Descriptor::default(),
                    path,
                    id: named.map_or(0, |f| f.id),
                    named: true,
                    contents: Contents::Run(None),
                },
            );
            // Seeded: the open opens every run file, as many as the cap holds at once.
            if v.seeded("OpensEveryRunFile") {
                v.hold(n).map_err(missing)?;
            }
        }
        v.load_logs()?;
        v.show_manifest()?;
        Ok(v)
    }
    pub(super) fn reload(self, epoch: Epoch) -> Result<Self, Refusal> {
        Self::load(self.dir, self.selector, self.lease, self.names, epoch)
    }

    /// The engine sees the selected layout's logical segments. Their numbers need not
    /// be those of the files that hold them.
    pub(super) fn show_manifest(&mut self) -> Result<(), Refusal> {
        let logs = self.engine_logs();
        let past = self.live_number().saturating_add(1);
        self.next = self.next.max(past);
        let generation = self.root.generation;
        let shown = manifest_shown(generation, self.epoch, self.next, logs)
            .ok_or_else(|| damage("the root names no log the engine reads"))?;
        self.manifests = Default::default();
        self.manifests[((generation - 1) % 2) as usize] = shown;
        Ok(())
    }
    /// The numbers the engine sees: its manifest slots, run files, its logs (segments) and
    /// the numbers it made. A log file is the host's, not the engine's.
    pub fn present(&self) -> Vec<u32> {
        let runs = self
            .files
            .iter()
            .filter(|(_, e)| !matches!(e.contents, Contents::Log(_)));
        let mut out: Vec<u32> = [0, 1]
            .into_iter()
            .chain(runs.map(|(&n, _)| n))
            .chain(self.segs.keys().copied())
            .chain(self.pending.iter().copied())
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }
    /// Whether `n` is a run file: at open, exactly the files the root's layout names.
    pub fn kept(&self, n: u32) -> bool {
        let run = |e: &Entry| matches!(e.contents, Contents::Run(_));
        self.files.get(&n).is_some_and(run)
    }
    pub fn has(&self, n: u32) -> bool {
        let run = self
            .files
            .get(&n)
            .is_some_and(|e| !matches!(e.contents, Contents::Log(_)));
        n < 2 || run || self.segs.contains_key(&n) || self.pending.contains(&n)
    }
    /// The bytes the files hold, a run file whose length is not yet asked at its published
    /// end, and the retired files whose unlinks no directory sync has carried, which a cut
    /// can return; without the run files and the retired where `besides_runs`. Free space
    /// on the volume already excludes replaced and pinned files.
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
        held + if besides_runs {
            0
        } else {
            ends.sum::<u64>() + self.unlinked_bytes()
        }
    }
    fn needed_extent(&self, record: u64, kept: u64) -> Option<u64> {
        let segment = self.live_seg()?;
        let log = self.log(segment.file)?;
        let prefix = 2 * UNIT as u64 * u64::from(!segment.framed);
        let delta = log
            .stream
            .reservation(segment.logical, log.physical, prefix, record as usize);
        Some((log.physical.next_multiple_of(UNIT as u64) + delta).saturating_add(kept))
    }

    /// The worker can pay a replacement before offering a record that waits for it.
    pub(crate) fn replacement_blocks(&self, record: u64) -> bool {
        self.needed_extent(record, super::log::FLOOR_RESERVE)
            .is_some_and(|need| need > super::log::WAIT)
    }

    /// Admits a commit: its group, its copy and two units kept for the next floor fit the
    /// live log's allocation, which grows by whole steps before the first visible write. A
    /// commit that would take the live file past 11 MiB waits for its replacement (LLP
    /// 1172.026.004.002.003 §4).
    pub fn admit(&mut self, record: u64) -> Result<(), Refusal> {
        #[cfg(any(test, feature = "observe"))]
        const ORDER: std::sync::atomic::Ordering = std::sync::atomic::Ordering::Relaxed;
        #[cfg(any(test, feature = "observe"))]
        if (self.exhausted)
            .try_update(ORDER, ORDER, |left| left.checked_sub(1))
            .is_ok()
        {
            return Err(Refusal::Full);
        }
        let live = self.live_file();
        // Two units stay free for the next floor and its copy, owed or a close's.
        let kept = super::log::FLOOR_RESERVE;
        #[cfg(test)]
        let kept = match self.names.medium.borrow().defect {
            super::explore_tests::Defect::SpendsKeptUnits => 0,
            _ => kept,
        };
        let need = self
            .needed_extent(record, kept)
            .ok_or_else(|| damage("root has no live log"))?;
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
        #[cfg(test)]
        let wait = match self.names.medium.borrow().defect {
            super::explore_tests::Defect::NoExtentWait => u64::MAX,
            _ => super::log::WAIT,
        };
        #[cfg(not(test))]
        let wait = super::log::WAIT;
        if need > wait {
            return Err(Refusal::Busy);
        }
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
        self.slicing = false;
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
        self.slicing = false;
        self.replace_for_record = false;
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
            let kind = if matches!(e, Refusal::AccessDenied(_)) {
                io::ErrorKind::PermissionDenied
            } else {
                io::ErrorKind::Other
            };
            self.names.fail(&io::Error::new(kind, e.to_string()));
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
        // A retired file's unlinked length counts until a directory sync carries it; the
        // free space the volume reports already holds it, so the allowance is unchanged.
        let listed = disk;
        let disk = disk.saturating_add(self.unlinked_bytes());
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
            allowance: Some(listed.saturating_add(self.available().map_err(host_error)?)),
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
        self.next = self.next.max(n.saturating_add(1));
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
                reserved: 0,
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
        if self.segs.contains_key(&n) {
            return self.drop_segment(n).map_err(host_error);
        }
        // A log file is retired with its last segment, never by its number.
        if matches!(
            self.files.get(&n).map(|e| &e.contents),
            Some(Contents::Log(_))
        ) {
            return Ok(());
        }
        self.pending.remove(&n);
        self.uncovered.remove(&n);
        self.unheaded.remove(&n);
        if let Some(e) = self.files.get(&n) {
            self.retire(n, &e.path.clone()).map_err(host_error)?;
            self.forget(n);
            self.files.remove(&n);
        }
        Ok(())
    }
    /// A root naming `logs` and the layout's commit, at the next generation, the open's
    /// epoch and the next file number: the engine's `next` or past every file made since.
    pub(super) fn next_root(&self, next: u32, logs: [u32; 2], commit: u64) -> io::Result<Slot> {
        let root = Slot {
            store: self.selector.store,
            generation: (self.root.generation.checked_add(1)).ok_or(io::ErrorKind::StorageFull)?,
            epoch: self.root.epoch.max(self.epoch),
            next: next.max(self.next),
            flags: self.root.flags & SELECTED,
            commit,
            ..Slot::default()
        };
        self.naming(root, logs)
    }
    /// Writes `root` to the older of the two root slots not holding the anchor and syncs,
    /// then its first head to the head slot not holding the anchor's first head and syncs:
    /// the root is then the anchor (LLP 1172.026.004.002.001 §1).
    /// A seeded certification: root and head written, neither synced.
    #[cfg(any(test, feature = "observe"))]
    pub(super) fn write_root_unsynced(&mut self, root: Slot, layout: &Layout) -> io::Result<()> {
        self.require_resolved_heads()?;
        let slot = (0..3)
            .filter(|&i| Some(i) != self.anchor)
            .min_by_key(|&i| self.roots[i].map(|r| r.generation))
            .ok_or(io::ErrorKind::InvalidData)?;
        self.names.arm();
        let bytes = layout_slot_bytes(root, false, layout);
        self.names.put(&self.slots, (slot * UNIT) as u64, &bytes)?;
        self.roots[slot] = Some(root);
        (self.root, self.layout) = (root, layout.clone());
        let head = self.head_slot();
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
        self.require_resolved_heads()?;
        self.cover_named(&root)?;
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
        let head = self.head_slot();
        if sync_head {
            self.sync_head(head)?;
        } else {
            self.write_head(head)?;
        }
        (self.anchor, self.first_head) = (Some(slot), Some(head));
        Ok(())
    }
    /// Creation's steps 3 and 4 (§5), once the engine has written and synced the first log:
    /// a root without `selected` with its first head in the slots file, synced, then the
    /// staged incarnation's directory; the incarnation renamed to `active` and the
    /// partition directory synced. No selector names it yet.
    pub fn stage(&mut self, active: PathBuf) -> io::Result<()> {
        self.creating = false;
        let stated = |m: &Vec<u8>| manifest_files(m).ok();
        let (_, runs, logs, _, next) = (self.manifests.iter())
            .filter_map(stated)
            .max_by_key(|f| f.0)
            .ok_or(io::ErrorKind::InvalidData)?;
        if !runs.is_empty() || logs[1] == 0 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        // Their directory is synced below, before the incarnation has the name a selector gives.
        self.files.values_mut().for_each(|e| e.named = true);
        let root = self.next_root(next, logs, self.root.commit)?;
        let bytes = layout_slot_bytes(root, false, &self.layout);
        self.names.put(&self.slots, 0, &bytes)?;
        (self.root, self.roots[0]) = (root, Some(root));
        (self.anchor, self.first_head) = (Some(0), Some(0));
        self.sync_head(0)?;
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
        Ok(())
    }
    /// Creation's steps 5 and 6: the selector; then the root recording it, synced, and its
    /// first head.
    pub fn select(&mut self) -> io::Result<()> {
        let partition = self.dir.parent().ok_or(io::ErrorKind::InvalidInput)?;
        let (partition, selector) = (partition.to_owned(), selector_bytes(self.selector));
        if !self.seeded("SelectorFirst") {
            if let Err(error) = self.publish_selector(&partition, &selector) {
                // Once `selector` names this store, a reopen may find it; a selector absent
                // or naming another, as destroy finds the old one, leaves the answer definite.
                return Err(match fs::read(partition.join("selector")) {
                    Ok(named) if named != selector => error,
                    Err(e) if e.kind() == io::ErrorKind::NotFound => error,
                    _ => unknown_outcome(error),
                });
            }
        }
        self.certify_then(false).map_err(unknown_outcome)
    }
    /// A manifest's publication. A freeze's writes no root: its segment frame, or the
    /// replacement its first write made, is all it writes (LLP 1172.026.004.002.003 §4). An
    /// open's, at a higher epoch, writes a root naming the segments the open read.
    fn publish(&mut self, manifest: &[u8]) -> io::Result<()> {
        self.require_resolved_heads()?;
        let (_, runs, logs, _, next) = manifest_files(manifest).map_err(data_error)?;
        if !runs.is_empty() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        self.next = self.next.max(next);
        if !self.opening && !self.seeded("FreezeSyncs") {
            return Ok(());
        }
        self.name_files()?;
        let root = self.next_root(next, logs, self.root.commit)?;
        let layout = self.layout.clone();
        self.write_root(root, &layout)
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
        let manifest = &self.manifests[slot as usize & 1];
        let (_, runs, logs, _, next) = manifest_files(manifest).map_err(data_error)?;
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
        let root = self.next_root(next, logs, layout.commit)?;
        self.write_root(root, layout)?;
        // The flush has published the frozen segment's rows. It may free the
        // segment now even if the engine's file requests still have run files to retire.
        if let Some((&frozen, _)) = self.segs.first_key_value() {
            if !logs.contains(&frozen) {
                self.drop_segment(frozen)?;
            }
        }
        Ok(())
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

    /// Holds the bytes of this slice in every file it appends to. No run header,
    /// append or witness is written until the whole slice has its allocation.
    pub(crate) fn reserve_runs(&mut self, ends: &[(u32, u64)]) -> Result<(), FileError> {
        if self.seeded("UnreservedRunSlice") {
            return Ok(());
        }
        let mut ranges = Vec::with_capacity(ends.len());
        for &(number, end) in ends {
            let written = self.len(number).map_err(|error| match error {
                FileError::AccessDenied(_) => error,
                _ => FileError::Host(format!("{error:?}")),
            })?;
            let entry = self.files.get(&number).ok_or(FileError::NotFound)?;
            if !matches!(entry.contents, Contents::Run(_)) {
                return Err(file_error(io::ErrorKind::InvalidData.into()));
            }
            let from = written.next_multiple_of(UNIT as u64).max(entry.reserved);
            let end = end.next_multiple_of(UNIT as u64);
            if end > from {
                ranges.push((number, from, end));
            }
        }
        let needed: u64 = ranges.iter().map(|(_, from, end)| end - from).sum();
        if needed != 0 && needed > self.available().map_err(file_error)? {
            #[cfg(test)]
            {
                self.names.medium.borrow_mut().refused = true;
            }
            return Err(FileError::NoSpace);
        }
        for (number, from, end) in ranges {
            self.hold(number).map_err(file_error)?;
            let entry = self.files.get_mut(&number).ok_or(FileError::NotFound)?;
            let file = opened(&entry.file, &entry.path).map_err(file_error)?;
            self.names
                .reserve_run(file, from, end)
                .map_err(file_error)?;
            entry.reserved = end;
        }
        Ok(())
    }
    /// A head under the root naming each log's synced end, written where it changed: to
    /// the slot not holding the anchor's first head.
    pub fn head(&mut self) -> io::Result<()> {
        self.require_resolved_heads()?;
        let slot = match self.first_head {
            Some(f) if self.seeded("HeadOverFirst") => f,
            _ => self.head_slot(),
        };
        let ends = self.ends()?;
        let newer = self.heads.iter().flatten().max_by_key(|h| h.generation);
        if newer.is_some_and(|h| h.root == self.root.generation && h.ends == ends) {
            return Ok(());
        }
        self.write_head(slot)
    }
    /// The synced end of the file holding each segment the root names.
    pub(super) fn ends(&self) -> io::Result<[u64; 2]> {
        let mut ends = [0; 2];
        for (i, n) in self
            .root
            .files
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
    /// A maintenance slice begins: the session's first removes the files no root names
    /// (LLP 1172.026.004.002.001 §3). It writes no floor (LLP 1172.026.004.002.003 §8).
    pub fn seal(&mut self, record: Option<u64>) -> io::Result<(bool, bool)> {
        self.names.check()?;
        self.slicing = true;
        self.sweep_once()?;
        self.slicing()?;
        self.replace_for_record = record.is_some_and(|bytes| self.replacement_blocks(bytes))
            && !self.seeded("ExtentWithoutReplacement");
        Ok((self.replace_for_record, self.owes_ordinary_replacement()))
    }
    /// The session's first slice, or its first fill, removes the files no root names.
    pub(crate) fn sweep_once(&mut self) -> io::Result<()> {
        if !self.swept && !self.seeded("NoSweep") {
            self.sweep()?;
            self.sweep_partition()?;
            self.swept = true;
        }
        Ok(())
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
        for e in fs::read_dir(&partition)? {
            let e = e?;
            let name = e.file_name();
            let name = name.to_str().unwrap_or_default();
            if e.path() == self.dir || name == "selector" || !super::partition_name(name) {
                continue;
            }
            self.owed_partition_sync = true;
            match e.file_type()?.is_dir() {
                true => super::remove_all(&e.path(), &mut self.names)?,
                false => exact_store_files::NativeNames::unlink(&mut self.names, &e.path())?,
            }
        }
        if self.owed_partition_sync {
            self.sync_directory(partition.clone())?;
            self.owed_partition_sync = false;
            self.swept_sync();
        }
        Ok(())
    }
    fn flush_file(&mut self, n: u32) -> io::Result<()> {
        if n < 2 && self.creating {
            return Ok(());
        }
        // A freeze's publication: its first file operation is the root's write, so a
        // refusal of it is the stop and the engine's slot in memory is never read again.
        if n < 2 {
            return self.publish(&self.manifests[n as usize].clone());
        }
        if self.pending.contains(&n) {
            return Ok(());
        }
        if self.segs.contains_key(&n) {
            return self.flush_segment(n);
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
        if matches!(e.contents, Contents::Log(_)) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        self.names.barrier(opened(&e.file, &e.path)?)?;
        e.synced = true;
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
impl Volume {
    pub(crate) fn run_extent(&mut self, n: u32) -> Result<(u64, u64), FileError> {
        let e = self.files.get_mut(&n).ok_or(FileError::NotFound)?;
        names::tally(&e.path, names::Op::Length);
        let metadata = fs::metadata(&e.path).map_err(file_error)?;
        let length = metadata.len();
        e.length = Some(length);
        Ok((
            length,
            e.reserved.max(metadata.blocks().saturating_mul(512)),
        ))
    }

    pub(crate) fn check_run(&mut self, n: u32) -> Result<(), FileError> {
        self.hold(n).map_err(file_error)?;
        match self.files.get(&n) {
            Some(e) if matches!(e.contents, Contents::Run(_)) => Ok(()),
            _ => Err(FileError::NotFound),
        }
    }

    /// Advises each extent of a run file, a file, an offset and a length, before the reads
    /// of it that follow.
    pub(crate) fn advise(&mut self, extents: &[(u32, u64, u64)]) {
        #[cfg(any(test, feature = "observe"))]
        if let Some(trace) = &mut self.names.calls {
            trace
                .advice
                .push((extents.len(), extents.iter().map(|e| e.2).sum()));
        }
        for &(n, at, len) in extents {
            if self.hold(n).is_err() {
                continue;
            }
            let Some(e) = self.files.get(&n) else {
                continue;
            };
            if !matches!(e.contents, Contents::Run(_)) {
                continue;
            }
            let Ok(file) = opened(&e.file, &e.path) else {
                continue;
            };
            #[cfg(any(test, feature = "observe"))]
            {
                self.names.io.advised += 1;
                if let Some(calls) = &mut self.names.calls {
                    calls.extents.push((true, n, at, len));
                }
            }
            let _ = self.names.advise_run(file, at, len);
        }
    }

    /// Reads run file `n`'s bytes from `at` into each of `outs` in turn, as one positioned
    /// read of their total length would, with one vectored read where they fit in one.
    pub(crate) fn read_into(
        &mut self,
        n: u32,
        at: u64,
        outs: &mut [&mut [u8]],
    ) -> Result<(), FileError> {
        let total = outs.iter().map(|out| out.len() as u64).sum::<u64>();
        #[cfg(any(test, feature = "observe"))]
        {
            self.names.io.read_calls += 1;
            self.names.io.read_bytes += total;
            if let Some(calls) = &mut self.names.calls {
                calls.extents.push((false, n, at, total));
            }
        }
        self.hold(n).map_err(file_error)?;
        let e = self.files.get(&n).ok_or(FileError::NotFound)?;
        if let Contents::Log(_) = e.contents {
            return Err(FileError::NotFound);
        }
        self.names.read(&e.path).map_err(recorded)?;
        let file = opened(&e.file, &e.path).map_err(file_error)?;
        read_vectored_at(file, outs, at).map_err(file_error)?;
        names::tally(&e.path, names::Op::Read(total as usize));
        Ok(())
    }

    /// Begins recording the run files' reads and advice, or ends it and answers them.
    #[cfg(any(test, feature = "observe"))]
    pub(crate) fn record_reads(&mut self, on: bool) -> crate::ReadTrace {
        let calls = self.names.calls.take().unwrap_or_default();
        self.names.calls = on.then(crate::ReadTrace::default);
        calls
    }
}

/// A failure the file layer recorded for an operation is the host's, or a denial under its
/// own name: a recorded end of file is not a file shorter than its published end.
fn recorded(error: io::Error) -> FileError {
    match error.kind() {
        io::ErrorKind::PermissionDenied => file_error(error),
        _ => FileError::Host(error.to_string()),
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
        if let Some(s) = self.segs.get(&n) {
            return Ok(s.logical);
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
            if let Some(calls) = &mut self.names.calls {
                calls.extents.push((false, n, at as u64, out.len() as u64));
            }
        }
        let bytes = if n < 2 {
            &self.manifests[n as usize][..]
        } else if let Some(s) = self.segs.get(&n) {
            s.view()
        } else {
            self.hold(n).map_err(file_error)?;
            let e = self.files.get(&n).ok_or(FileError::NotFound)?;
            match &e.contents {
                Contents::Log(_) => return Err(FileError::NotFound),
                _ => {
                    self.names.read(&e.path).map_err(recorded)?;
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
            self.manifests[n as usize] = first_one(b);
            return Ok(());
        }
        #[cfg(test)]
        if self.names.medium.borrow().defect == super::explore_tests::Defect::FloorFirst {
            self.idle().map_err(|error| match error.kind() {
                io::ErrorKind::PermissionDenied => file_error(error),
                _ => FileError::Host(error.to_string()),
            })?;
        }
        self.maintaining(n, b).map_err(file_error)?;
        if self.segs.contains_key(&n) {
            return self.append_segment(n, at, b).map_err(file_error);
        }
        // A file's first write gives its kind: a log's begins a segment, a run's makes `r<n>`.
        if self.pending.contains(&n) {
            let mut bytes = b.get(..16).ok_or(FileError::ShortRead)?.to_vec();
            let kind = change_header(&mut bytes, 1, 2).map_err(|e| FileError::Host(e.to_string()));
            if kind? == 2 {
                if at != 0 || b.len() != UNIT {
                    return Err(FileError::Host("a log begins with its first unit".into()));
                }
                self.pending.remove(&n);
                return self.begin_segment(n, b).map_err(file_error);
            }
            self.make(n, &format!("r{n}")).map_err(file_error)?;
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
                3 => e.contents = Contents::Run(b[..16].try_into().ok()),
                _ => return Err(FileError::Host("expected a run header".into())),
            }
            arm_run(&mut self.names);
            self.names.put(file, 0, &bytes)
        } else if let Contents::Log(_) = &e.contents {
            Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "a write to a log file by number",
            ))
        } else {
            arm_run(&mut self.names);
            self.names.put(file, at, b)
        }
        .map_err(file_error)?;
        if let Some(length) = &mut e.length {
            *length = (*length).max(at + b.len() as u64);
        }
        Ok(())
    }
    fn truncate(&mut self, n: u32, len: u64) -> Result<(), FileError> {
        if let Some(s) = self.segs.get_mut(&n) {
            let Some((records, _)) = &mut s.repair else {
                return Err(FileError::Host("cannot truncate a published log".into()));
            };
            // A cut drops the records past it; a later extension adds only zeros.
            let end = usize::try_from(len).map_err(|_| FileError::NoSpace)?;
            let kept = records.len();
            records.retain(|&(at, n)| at + n <= end);
            let cut = records.len() != kept || end < s.image.len();
            s.image.reserve_exact(end.saturating_sub(s.image.len()));
            s.image.resize(end, 0);
            s.logical = len;
            if let Some(Contents::Log(l)) = self.files.get_mut(&s.file).map(|e| &mut e.contents) {
                l.cut |= cut;
            }
            return Ok(());
        }
        self.hold(n).map_err(file_error)?;
        let e = self.files.get_mut(&n).ok_or(FileError::NotFound)?;
        if let Contents::Log(_) = &e.contents {
            return Err(FileError::Host(
                "cannot truncate a log file by number".into(),
            ));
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
    let view = manifest_files(b)
        .ok()
        .and_then(|(_, runs, logs, first, _)| {
            (runs.is_empty() && first > 1).then(|| manifest_logs(b, logs, 1))?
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
