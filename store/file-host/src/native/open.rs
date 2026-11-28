//! What an open writes (LLP 1172.026.004.002.001 §3): nothing on a clean store; a
//! certification where no head is under the selected root, the epoch is raised or the
//! selector is unrecorded; otherwise a recovery into a fresh log, published and certified
//! before the log it replaces is retired.
use super::log::Log;
use super::volume::{opened, own_name, Contents, Volume};
use super::*;
use exact_store_files::NativeNames;

/// What the open did after the engine read the store.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Opened {
    /// The engine's reading stands.
    Read,
    /// A fresh log replaced the live one: the engine reads the store again.
    Recovered,
}

impl Volume {
    /// Whether the instruments seeded `d`.
    #[inline(always)]
    pub(super) fn seeded(&self, _d: &str) -> bool {
        #[cfg(test)]
        return format!("{:?}", self.names.medium.borrow().defect) == _d;
        #[cfg(not(test))]
        false
    }
    /// The newer valid head.
    pub(super) fn newer(&self) -> Option<Slot> {
        self.heads
            .iter()
            .flatten()
            .max_by_key(|h| h.generation)
            .copied()
    }
    /// Whether the newer valid head is its root's first: no other valid head is under that
    /// root, so the open cannot tell that its sync completed.
    fn first_newest(&self) -> bool {
        let Some(h) = self.newer() else {
            return false;
        };
        self.heads
            .iter()
            .flatten()
            .filter(|o| o.root == h.root)
            .count()
            == 1
    }
    fn log(&self, n: u32) -> Option<&Log> {
        match &self.files.get(&n)?.contents {
            Contents::Log(l) => Some(l),
            _ => None,
        }
    }
    /// The ends a certifying head names (§3, step 2): the frozen log's chain's end, which
    /// its freeze synced before any root named it frozen; for the live log, the newer valid
    /// head's end for the same file, clamped to the chain's end; for a live log this root
    /// introduced that no head names, the end of its first floor's copy or of its header;
    /// else the header's end.
    fn certified_ends(&self) -> [u64; 2] {
        let (root, newer) = (self.root, self.newer());
        let mut ends = [0; 2];
        for i in (0..2).filter(|&i| root.logs[i] != 0) {
            let (n, id) = (root.logs[i], root.ids[i]);
            let names = |s: &Slot| (0..2).find(|&j| s.logs[j] == n && s.ids[j] == id);
            let Some(l) = self.log(n) else { continue };
            let chain = l.repair.as_ref().map_or(l.physical, |r| r.end as u64);
            let older = self.roots.iter().flatten();
            let introduced = !older
                .filter(|r| r.generation != root.generation)
                .any(|r| names(r).is_some());
            // A head written while this file was live names an end its freeze passed.
            let frozen = i == 0 && !self.seeded("FrozenAtHeadEnd");
            ends[i] = match newer.and_then(|h| names(&h).map(|j| h.ends[j])) {
                _ if frozen => chain,
                Some(end) => end.min(chain),
                None if introduced => {
                    l.repair.as_ref().and_then(|r| r.floor).unwrap_or(UNIT) as u64
                }
                None => UNIT as u64,
            };
        }
        ends
    }
    /// Step 2: the selected root written again at the next generation and the open's
    /// epoch to the older scratch slot and synced, then its first head, synced.
    fn certify(&mut self) -> io::Result<()> {
        self.certify_then(true)
    }
    /// As `certify`; creation's last step leaves the first head unsynced (§5, step 6).
    pub(super) fn certify_then(&mut self, sync_head: bool) -> io::Result<()> {
        let ends = self.certified_ends();
        for (i, n) in self.root.logs.into_iter().enumerate() {
            if let Some(Contents::Log(l)) = self.files.get_mut(&n).map(|e| &mut e.contents) {
                l.synced = ends[i];
            }
        }
        let r = self.root;
        let root = Slot {
            generation: r
                .generation
                .checked_add(1)
                .ok_or(io::ErrorKind::StorageFull)?,
            epoch: r.epoch.max(self.epoch),
            flags: r.flags | SELECTED,
            ..r
        };
        let layout = self.layout.clone();
        #[cfg(any(test, feature = "observe"))]
        if self.seeded("UnsyncedCertification") {
            return self.write_root_unsynced(root, &layout);
        }
        self.write_root_then(root, &layout, sync_head)
    }
    /// The clean test (§2): the live log's chain ends where a session may begin, every unit
    /// past it to the allocated end reads zero, the engine kept every record, and the
    /// newer valid head, under the selected root, names this file synced to that end.
    fn clean(&self) -> bool {
        let (root, live) = (self.root, self.root.logs[1]);
        let Some(l) = self.log(live) else {
            return false;
        };
        let Some(r) = &l.repair else {
            return false;
        };
        self.newer().is_some_and(|h| {
            (h.root == root.generation || self.seeded("AnyRootsHead"))
                && (h.logs[1], h.ids[1]) == (live, root.ids[1])
                && h.ends[1] == r.end as u64
        }) && r.fresh
            && r.zero
            && !l.cut
    }
    /// After the engine read the store: what the open writes, in the design's order.
    /// `rested` says this process synced the newest head, so a first head is not redone.
    pub fn settle_open(&mut self, rested: bool) -> io::Result<Opened> {
        // Creation's engine wrote the store itself.
        if !std::mem::take(&mut self.opening) {
            return Ok(Opened::Read);
        }
        let under = self.newer().is_some_and(|h| h.root == self.root.generation)
            || (self.seeded("AnyRootsHead") && self.newer().is_some());
        let unrecorded = self.root.flags & SELECTED == 0;
        if unrecorded {
            // The selector's rename may rest on a directory sync that failed: publish it
            // again before any root records it (§5).
            let partition = self.dir.parent().ok_or(io::ErrorKind::InvalidInput)?;
            let bytes = selector_bytes(self.selector);
            match self.seeded("SelectorSyncOnly") {
                true => self.sync_directory(partition.to_owned())?,
                false => self.publish_selector(&partition.to_owned(), &bytes)?,
            }
        }
        let mut certified = false;
        if !under {
            self.certify()?;
            certified = true;
        }
        if self.clean() && !self.seeded("RecoverAgain") {
            let raised = self.root.epoch < self.epoch;
            if !certified && (raised || unrecorded) {
                self.certify()?;
            } else if (!certified
                && !rested
                && self.first_newest()
                && !self.seeded("RestsOnFirstHead"))
                || self.seeded("OpenWritesHead")
            {
                // A later head with the same ends, synced, before the open rests on it.
                let slot = 1 - self.first_head.unwrap_or_else(|| 1 - self.older_head());
                self.write_head(slot)?;
                self.names.barrier(&self.slots)?;
            }
            let live = self.root.logs[1];
            if let Some(Contents::Log(l)) = self.files.get_mut(&live).map(|e| &mut e.contents) {
                l.resume();
            }
            return Ok(Opened::Read);
        }
        if rested && !self.seeded("RecoverAgain") {
            return Err(io::Error::other("a recovered log did not open clean"));
        }
        self.recover()?;
        Ok(Opened::Recovered)
    }
    /// Removes every file of the incarnation the selected root does not name and this
    /// session did not make, and an empty directory at such a name, listing the directory
    /// once; syncs it where it removed one.
    pub(super) fn sweep(&mut self) -> io::Result<usize> {
        if self.seeded("SweepNothing") {
            return Ok(0);
        }
        let root = self.root;
        let mut keep: Vec<PathBuf> = self.files.values().map(|e| e.path.clone()).collect();
        keep.push(self.dir.join(format!("m{}", root.manifest)));
        #[cfg(test)]
        if self.seeded("SweepBehind") {
            self.sweep_behind(&mut keep)?;
        }
        self.names.read(&self.dir)?;
        super::names::tally(&self.dir, super::names::Op::Listing);
        let mut removed = 0;
        for e in self.listing(self.dir.clone())? {
            let e = e?;
            let name = e.file_name();
            let Some(name) = name.to_str() else { continue };
            if !own_name(name) || keep.contains(&e.path()) {
                continue;
            }
            // A directory at a file's name, as damage leaves one, goes as the file would;
            // one that holds anything refuses the open.
            match e.file_type()? {
                t if t.is_file() => {
                    exact_store_files::NativeNames::unlink(&mut self.names, &e.path())?
                }
                t if t.is_dir() => self.names.rmdir(&e.path())?,
                _ => continue,
            }
            removed += 1;
        }
        if removed != 0 {
            self.sync_directory(self.dir.clone())?;
            #[cfg(feature = "observe")]
            {
                self.retirements += 1;
            }
        }
        Ok(removed)
    }
    /// The unclean open's steps 3 to 7 (§3): remove what no root names, write the kept
    /// records to `l<k>` at the next file number with a floor, and its manifest; publish a
    /// root naming them; its first head; then retire the replaced log and manifest.
    fn recover(&mut self) -> io::Result<()> {
        let early = self.seeded("AllocateBeforeRemove");
        if !early {
            self.sweep()?;
        }
        let (root, live) = (self.root, self.root.logs[1]);
        let named = root
            .logs
            .into_iter()
            .chain(self.layout.files.iter().map(|f| f.number));
        let k = named
            .chain(self.files.keys().copied())
            .max()
            .unwrap_or(0)
            .max(self.manifest_next.saturating_sub(1))
            .checked_add(1)
            .ok_or(io::ErrorKind::StorageFull)?;
        let old = self.files.remove(&live).ok_or(io::ErrorKind::NotFound)?;
        let Contents::Log(replaced) = &old.contents else {
            return Err(io::ErrorKind::InvalidData.into());
        };
        let mut log = replaced.aside();
        log.ids.session = self.session;
        self.make(k, &format!("l{k}"))?;
        let id = self.files[&k].id;
        let bytes = log.rewrite(id, self.seeded("EmptyFloor"))?;
        // The fresh log's allocation: whole steps for its contents and two units for the
        // floor the next close writes, made before anything is written.
        log.allocated = (bytes.len() as u64 + 2 * UNIT as u64).next_multiple_of(STEP);
        let made = &self.files[&k];
        let mut file = opened(&made.file, &made.path)?.try_clone()?;
        if self.seeded("RewriteInPlace") {
            file = opened(&old.file, &old.path)?.try_clone()?;
        }
        self.names.resize(&file, log.allocated)?;
        if early {
            self.sweep()?;
        }
        if self.seeded("RetireEarly") {
            self.names.unlink(&old.path)?;
        }
        self.names.put(&file, 0, &bytes)?;
        self.names.barrier(&file)?;
        log.settled();
        log.synced = log.physical;
        let mut manifest = self
            .manifests
            .iter()
            .find(|m| !m.is_empty())
            .ok_or(io::ErrorKind::InvalidData)?
            .clone();
        change_header(&mut manifest, 1, 2).map_err(|e| io::Error::other(e.to_string()))?;
        let logs = [root.logs[0], k];
        let next = k.checked_add(1).ok_or(io::ErrorKind::StorageFull)?;
        let manifest = manifest_with(&manifest, logs, 1, self.epoch.max(root.epoch), next)
            .ok_or(io::ErrorKind::InvalidData)?;
        let manifest_id = self.write_manifest(&manifest)?;
        self.sync_directory(self.dir.clone())?;
        if let Some(e) = self.files.get_mut(&k) {
            (e.named, e.synced, e.length) = (true, true, Some(bytes.len() as u64));
            e.contents = Contents::Log(log);
        }
        let number = self.manifest_number()?;
        let new = Slot {
            generation: root
                .generation
                .checked_add(1)
                .ok_or(io::ErrorKind::StorageFull)?,
            epoch: root.epoch.max(self.epoch),
            manifest: number,
            manifest_id,
            flags: root.flags | SELECTED,
            logs,
            ids: [root.ids[0], id],
            ..root
        };
        let layout = self.layout.clone();
        if self.seeded("RewriteInPlace") {
            // The seed names the old file by its number and leaves it in place.
            let new = Slot {
                logs: [root.logs[0], live],
                ..new
            };
            let mut e = self.files.remove(&k).ok_or(io::ErrorKind::NotFound)?;
            let file = opened(&old.file, &old.path)?.try_clone()?;
            (e.file, e.path) = (file.into(), old.path.clone());
            self.files.insert(live, e);
            self.write_root(new, &layout)?;
            self.names.unlink(&self.dir.join(format!("l{k}")))?;
            let replaced = self.dir.join(format!("m{}", root.manifest));
            self.names.unlink(&replaced)?;
            return self.sync_directory(self.dir.clone());
        }
        self.write_root(new, &layout)?;
        if !self.seeded("RetireEarly") {
            self.names.unlink(&old.path)?;
        }
        let replaced = self.dir.join(format!("m{}", root.manifest));
        self.names.unlink(&replaced)?;
        self.sync_directory(self.dir.clone())
    }
    /// A close (§3): an open group covered, a floor after any group since the last one,
    /// then a head naming the synced ends, synced; where nothing changed and the newer head
    /// is its root's first, a later head with the same ends, synced; otherwise nothing.
    pub fn close(&mut self) -> io::Result<()> {
        self.names.check()?;
        let live = self.root.logs[1];
        if let Some(e) = self.files.get_mut(&live) {
            if let Contents::Log(l) = &mut e.contents {
                l.close(opened(&e.file, &e.path)?, &mut self.names)?;
            }
        }
        let ends = self.ends()?;
        let newer = self.newer();
        let same = newer.is_some_and(|h| h.root == self.root.generation && h.ends == ends);
        if same && !self.first_newest() {
            return Ok(());
        }
        let slot = match self.first_head {
            Some(f) if self.seeded("HeadOverFirst") => f,
            Some(f) => 1 - f,
            None => self.older_head(),
        };
        self.names.arm();
        self.write_head(slot)?;
        self.names.barrier(&self.slots)
    }
    /// Seeded: the run files kept are those of the oldest valid root slot.
    #[cfg(test)]
    fn sweep_behind(&self, keep: &mut Vec<PathBuf>) -> io::Result<()> {
        let mut bytes = vec![0; SLOTS * UNIT];
        self.slots.read_exact_at(&mut bytes, 0)?;
        let unit = |i: usize| &bytes[i * UNIT..(i + 1) * UNIT];
        let oldest = (0..3)
            .filter_map(|i| Some((exact_store_web::native::read_root(unit(i))?.generation, i)))
            .min()
            .ok_or(io::ErrorKind::InvalidData)?;
        let layout = exact_store_web::native::read_layout(unit(oldest.1))
            .ok_or(io::ErrorKind::InvalidData)?;
        let named = |p: &PathBuf| {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or_default();
            let number = name.strip_prefix('r').and_then(|n| n.parse::<u32>().ok());
            number.is_none_or(|n| layout.files.iter().any(|f| f.number == n))
        };
        keep.retain(named);
        Ok(())
    }
}
