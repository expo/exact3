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
    pub(super) fn log(&self, n: u32) -> Option<&Log> {
        match &self.files.get(&n)?.contents {
            Contents::Log(l) => Some(l),
            _ => None,
        }
    }
    /// The ends a certifying head names (§3, step 2), for the file holding each segment: a
    /// frozen segment's file apart from the live one, its chain's end, which its root names
    /// as synced; for the live file, the newer valid head's end for the same file, clamped
    /// to the chain's end; for a live file this root introduced that no head names, the end
    /// of its first floor's copy or of its header; else the header's end.
    fn certified_ends(&self) -> [u64; 2] {
        let (root, newer) = (self.root, self.newer());
        let mut ends = [0; 2];
        for i in (0..2).filter(|&i| root.files[i] != 0) {
            let (n, id) = (root.files[i], root.ids[i]);
            let names = |s: &Slot| (0..2).find(|&j| s.files[j] == n && s.ids[j] == id);
            let Some(l) = self.log(n) else { continue };
            let chain = l.repair.as_ref().map_or(l.physical, |r| r.end);
            let older = self.roots.iter().flatten();
            let introduced = !older
                .filter(|r| r.generation != root.generation)
                .any(|r| names(r).is_some());
            // A frozen segment's file apart was synced to its end before a root named it.
            let apart = i == 0 && n != root.files[1] && !self.seeded("FrozenAtHeadEnd");
            ends[i] = match newer.and_then(|h| names(&h).map(|j| h.ends[j])) {
                _ if apart => chain,
                Some(end) => end.min(chain),
                None if introduced => l
                    .repair
                    .as_ref()
                    .and_then(|r| r.floor)
                    .unwrap_or(UNIT as u64),
                None => UNIT as u64,
            }
            .max(root.frames[i])
            .max(if n == root.files[1] {
                root.frames[1]
            } else {
                0
            });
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
        for (i, n) in self.root.files.into_iter().enumerate() {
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
        let (root, live) = (self.root, self.root.files[1]);
        let Some(l) = self.log(live) else {
            return false;
        };
        let Some(r) = &l.repair else {
            return false;
        };
        let cut = self
            .files
            .values()
            .any(|e| matches!(&e.contents, Contents::Log(l) if l.cut));
        self.newer().is_some_and(|h| {
            (h.root == root.generation || self.seeded("AnyRootsHead"))
                && (h.files[1], h.ids[1]) == (live, root.ids[1])
                && h.ends[1] == r.end
        }) && r.fresh
            && r.zero
            && !cut
    }
    /// After the engine read the store: what the open writes, in the design's order.
    /// `rested` says this process already recovered the log.
    pub fn settle_open(&mut self, rested: bool) -> io::Result<Opened> {
        // Creation's engine wrote the store itself.
        if !std::mem::take(&mut self.opening) {
            return Ok(Opened::Read);
        }
        let under = self.newer().is_some_and(|h| h.root == self.root.generation)
            || (self.seeded("AnyRootsHead") && self.newer().is_some());
        let unrecorded = self.root.flags & SELECTED == 0;
        if let Err(full) = self.require_head_pair() {
            if self.head_resolution.is_some()
                || !under
                || unrecorded
                || self.root.epoch < self.epoch
                || !self.clean()
            {
                return Err(full);
            }
        }
        self.resolve_heads()?;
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
            } else if self.seeded("OpenWritesHead") {
                self.sync_head(self.head_slot())?;
            }
            for e in self.files.values_mut() {
                if let Contents::Log(l) = &mut e.contents {
                    l.resume();
                }
            }
            #[cfg(test)]
            {
                self.opened_commit = self.live_seg().map_or(self.root.commit, |s| {
                    s.first - 1
                        + s.repair
                            .as_ref()
                            .map_or(0, |(records, _)| records.len() as u64)
                });
            }
            self.segs.values_mut().for_each(|s| s.repair = None);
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
        #[allow(unused_mut)]
        let mut keep: Vec<PathBuf> = self.files.values().map(|e| e.path.clone()).collect();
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
            let written = || e.metadata().is_ok_and(|m| m.len() > 0);
            if name.starts_with('r') && self.seeded("SweepKeepsRuns") && written() {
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
            self.swept_sync();
        }
        Ok(removed)
    }
    /// The unclean open's steps 3 to 7 (§3): remove what no root names, write the kept
    /// records of every segment to `l<k>` at the next file number, each after its frame,
    /// with a floor, and sync its name; publish a root naming it and carrying the number
    /// after it; its first head; then retire the replaced log files.
    fn recover(&mut self) -> io::Result<()> {
        let early = self.seeded("AllocateBeforeRemove");
        if !early {
            self.sweep()?;
        }
        let (root, live) = (self.root, self.live_file());
        let named = root
            .files
            .into_iter()
            .chain(self.layout.files.iter().map(|f| f.number));
        let k = named
            .chain(self.files.keys().copied())
            .chain(self.segs.keys().copied())
            .max()
            .unwrap_or(0)
            .max(self.next.saturating_sub(1))
            .checked_add(1)
            .ok_or(io::ErrorKind::StorageFull)?;
        let old = self.files.remove(&live).ok_or(io::ErrorKind::NotFound)?;
        let Contents::Log(replaced) = &old.contents else {
            return Err(io::ErrorKind::InvalidData.into());
        };
        let mut log = Log::new(Ids {
            session: self.session,
            ..replaced.ids
        });
        self.make(k, &format!("l{k}"))?;
        let id = self.files[&k].id;
        let mut segs = std::mem::take(&mut self.segs);
        let mut order: Vec<(u32, &mut super::log::Seg)> = segs
            .iter_mut()
            .filter(|(_, s)| s.file == live)
            .map(|(&n, s)| (n, s))
            .collect();
        let bytes = log.rewrite(id, &mut order, self.seeded("EmptyFloor"))?;
        drop(order);
        for s in segs.values_mut() {
            if s.file == live {
                s.file = k;
            }
        }
        self.segs = segs;
        // The fresh log's allocation: whole steps for its contents and two units for the
        // floor the next close writes, made before anything is written.
        log.allocated = (bytes.len() as u64 + 2 * UNIT as u64).next_multiple_of(STEP);
        if log.allocated > super::log::EXTENT {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "recovery log exceeds 12 MiB",
            ));
        }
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
        log.repair = Some(super::log::Chained {
            end: log.physical,
            zero: true,
            fresh: true,
            floor: None,
        });
        let next = k.checked_add(1).ok_or(io::ErrorKind::StorageFull)?;
        self.sync_directory(self.dir.clone())?;
        if let Some(e) = self.files.get_mut(&k) {
            (e.named, e.synced, e.length) = (true, true, Some(bytes.len() as u64));
            e.contents = Contents::Log(log);
        }
        let new = Slot {
            store: root.store,
            generation: root
                .generation
                .checked_add(1)
                .ok_or(io::ErrorKind::StorageFull)?,
            epoch: root.epoch.max(self.epoch),
            next: next.max(self.next),
            flags: root.flags | SELECTED,
            commit: root.commit,
            ..Slot::default()
        };
        let new = self.naming(new, self.engine_logs())?;
        let layout = self.layout.clone();
        if self.seeded("RewriteInPlace") {
            // The seed names the old file by its number and leaves it in place.
            let mut new = new;
            new.files = new.files.map(|f| if f == k { live } else { f });
            new.ids = new.ids.map(|i| if i == id { old.id } else { i });
            let mut e = self.files.remove(&k).ok_or(io::ErrorKind::NotFound)?;
            let file = opened(&old.file, &old.path)?.try_clone()?;
            (e.file, e.path, e.id) = (file.into(), old.path.clone(), old.id);
            if let Contents::Log(l) = &mut e.contents {
                l.ids.file = old.id;
            }
            self.files.insert(live, e);
            for s in self.segs.values_mut().filter(|s| s.file == k) {
                s.file = live;
            }
            self.write_root(new, &layout)?;
            self.names.unlink(&self.dir.join(format!("l{k}")))?;
            return self.sync_directory(self.dir.clone());
        }
        self.write_root(new, &layout)?;
        if !self.seeded("RetireEarly") {
            self.names.unlink(&old.path)?;
        }
        self.sync_directory(self.dir.clone())
    }
    /// A close (§3): an open group covered, a floor after any group since the last one,
    /// then a durable head and its witness unless the durable view already names those ends.
    pub fn close(&mut self) -> io::Result<()> {
        self.names.check()?;
        self.require_resolved_heads()?;
        let (live, logical) = (self.live_file(), self.live_logical());
        if let Err(full) = self.require_head_pair() {
            if !self.durable_covers(self.ends()?)
                || self.log(live).is_some_and(|log| log.needs_close(logical))
            {
                return Err(full);
            }
        }
        self.rest_unlinked()?;
        if let Some(e) = self.files.get_mut(&live) {
            if let Contents::Log(l) = &mut e.contents {
                l.close(opened(&e.file, &e.path)?, &mut self.names, logical)?;
            }
        }
        if self.durable_covers(self.ends()?) {
            return Ok(());
        }
        let slot = match self.first_head {
            Some(f) if self.seeded("HeadOverFirst") => f,
            _ => self.head_slot(),
        };
        self.sync_head(slot)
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
