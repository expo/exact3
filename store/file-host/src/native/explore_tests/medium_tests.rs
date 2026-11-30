//! The instruments' medium: every sync the host issues is answered here without reaching
//! the disk and counted, and the free space, once set, falls as files grow and rises as
//! they are removed. A production build has none of it: `Names` issues the sync directly.
use super::*;

/// A defect seeded in the stop record, each refused by a law of the error explorer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Defect {
    #[default]
    None,
    /// An open opens every run file the root names.
    OpensEveryRunFile,
    /// A failed read stops the writer before the call's first visible write.
    ReadStops,
    /// Reads are served after the writer stopped.
    ReadsAfterStop,
    /// A failed write to a run file does not stop the writer, which answers `Full`.
    RunWriteAbsorbed,
    /// Admission spends the two units kept for the next floor.
    SpendsKeptUnits,
    /// A head names each log's written end, past what a barrier covered.
    HeadAtChainEnd,
    /// A root is written over the anchor's slot.
    RootOverAnchor,
    /// A commit writes the floor it owes before its group.
    FloorFirst,
    /// An open of a clean store writes a later head.
    OpenWritesHead,
    /// A recovery that keeps no record writes a floor after the header.
    EmptyFloor,
    /// An open after an uncertified recovery root recovers the log again.
    RecoverAgain,
    /// A certification writes its root and head without a barrier.
    UnsyncedCertification,
    /// A certification names the frozen log to the newer valid head's end for that file,
    /// though that head was written while the file was live.
    FrozenAtHeadEnd,
    /// A recovery unlinks the replaced log before it publishes its root.
    RetireEarly,
    /// A recovery allocates its log before it removes what no root names.
    AllocateBeforeRemove,
    /// The session's first maintenance slice lists nothing and removes nothing.
    NoSweep,
    /// A later head is written over the anchor's first head.
    HeadOverFirst,
    /// A recovery writes the kept records over the log it read, in place.
    RewriteInPlace,
    /// A root is written to the slot holding neither of the two newest valid roots.
    NeitherNewest,
    /// An open whose newest head is its root's first rests on it unsynced.
    RestsOnFirstHead,
    /// The clean test takes a head under any root as under the selected one.
    AnyRootsHead,
    /// Creation publishes the selector before it renames the staged incarnation.
    SelectorFirst,
    /// An open that finds `selected` unset syncs the partition directory instead of
    /// publishing the selector again.
    SelectorSyncOnly,
    /// Creation that finds the partition directory present only syncs its parent.
    ParentSyncOnly,
    /// An open reads slots of another header version as its own.
    VersionUnchecked,
    /// An open reads a manifest file at the root's generation, as version 2's did.
    OpenReadsManifest,
    /// An open takes the next file number from the directory listing, not the root.
    NextFromListing,
    /// The open takes the next file number one below the selected root's.
    NextBelowRoot,
    /// The volume counts no retired file whose unlink is outstanding as held.
    HeldWithoutUnlinked,
    /// Creation's resumption removes the leftovers it judged before it judges the rest.
    RemovesBeforeJudging,
    /// A publication that first appends to a staged file does not sync it.
    FirstUseUnsynced,
    /// A staging makes its files and skips its directory sync.
    StagingUnsynced,
    /// A staging keeps each staged file's descriptor open.
    StagedHeld,
    /// A sweep keeps the run files of the oldest valid root slot, not the selected root's.
    SweepBehind,
    /// No sweep removes anything, so a number is made again while a name a cut returned
    /// holds it.
    SweepNothing,
    /// A sweep removes logs and staged spares and leaves every written run file no root
    /// names: a retired one a cut returned.
    SweepKeepsRuns,
    /// A freeze syncs: its flush of the frozen log makes a barrier and its manifest a root
    /// and its first head, as a freeze into a new file did.
    FreezeSyncs,
    /// A replacement's slot root names the frozen segment's end past the old file's synced
    /// end: no barrier on the old file first.
    FrozenEndUncovered,
    /// A live file is replaced past 16 MiB, not 8.
    ReplaceAtSixteen,
    /// A commit never waits for the replacement: the live file passes 12 MiB.
    NoExtentWait,
    /// A commit waits at admission and owes only the ordinary replacement.
    ExtentWithoutReplacement,
    /// Idle leaves a log's dead prefix in place.
    IdleKeepsLog,
    /// A holder appends its slice before reserving space.
    UnreservedRunSlice,
    /// A commit's head is written over the newest synced head, a close's.
    HeadOverSynced,
}

pub struct Medium {
    pub defect: Defect,
    /// Answers syncs without issuing them. A check whose subject is the medium clears it.
    pub counted: bool,
    /// Syncs answered without reaching the disk.
    pub syncs: u64,
    /// Free bytes, or the volume's own when unset.
    pub free: Option<u64>,
    /// Whether a file's growth was refused for space.
    pub refused: bool,
    /// The injected operation was the fill's own speculative zero write.
    pub optional_zero_failure: bool,
    /// Bytes charged to each file, by inode, in whole units.
    held: BTreeMap<u64, u64>,
    /// Inodes a reader in another process holds: unlinked, they stay charged.
    pub pinned: Vec<u64>,
}
impl Default for Medium {
    fn default() -> Self {
        Self {
            defect: Defect::None,
            counted: true,
            syncs: 0,
            free: None,
            refused: false,
            optional_zero_failure: false,
            held: BTreeMap::new(),
            pinned: Vec::new(),
        }
    }
}
impl Medium {
    /// Whether a sync is answered here; the host issues it otherwise.
    pub fn sync(&mut self) -> bool {
        self.syncs += u64::from(self.counted);
        self.counted
    }
    fn charged(&mut self, ino: u64, len: u64) -> &mut u64 {
        self.held
            .entry(ino)
            .or_insert_with(|| len.next_multiple_of(UNIT as u64))
    }
    /// Charges a file grown to `end` bytes; refuses for space before anything lands.
    pub fn grow(&mut self, file: &File, end: u64) -> io::Result<()> {
        let Some(free) = self.free else {
            return Ok(());
        };
        let meta = file.metadata()?;
        let held = self.charged(meta.ino(), meta.len());
        let need = end.next_multiple_of(UNIT as u64).saturating_sub(*held);
        if need > free {
            self.refused = true;
            return Err(io::Error::new(
                io::ErrorKind::StorageFull,
                "no space left on the instruments' medium",
            ));
        }
        *held += need;
        self.free = Some(free - need);
        Ok(())
    }
    /// Returns what a name about to be unlinked or replaced holds.
    pub fn release(&mut self, path: &Path) {
        if self.free.is_none() {
            return;
        }
        let Ok(meta) = fs::metadata(path) else {
            return;
        };
        if meta.is_file() && !self.pinned.contains(&meta.ino()) {
            let held = *self.charged(meta.ino(), meta.len());
            self.held.remove(&meta.ino());
            self.free = self.free.map(|f| f + held);
        }
    }
}

/// The real leg: the same history with syncs issued and with syncs counted returns the
/// same rows, and the counted leg answers as many syncs as the real one issues.
#[test]
fn counted_syncs_answer_what_the_real_leg_issues() {
    let run = |counted: bool| {
        let root = tempfile::tempdir().unwrap();
        let host = NativeDirectory::new(PARTITION, Default::default());
        host.medium.borrow_mut().counted = counted;
        let mut h = host.create(root.path(), 11, 1).unwrap();
        h.commit(&put(&[1], 20), Durability::Strict).unwrap();
        host.close(h).unwrap();
        let h = host.open(root.path(), 2).unwrap();
        let rows = all_rows(&h).unwrap();
        drop(h);
        let syncs = host
            .events
            .borrow()
            .iter()
            .filter(|op| matches!(op, NativeOp::Sync(_) | NativeOp::Directory(_)))
            .count() as u64;
        let answered = host.medium.borrow().syncs;
        (rows, syncs, answered)
    };
    let (real, issued, none) = run(false);
    let (rows, noted, answered) = run(true);
    assert_eq!((none, &rows), (0, &real));
    assert!(issued > 0);
    assert_eq!((noted, answered), (issued, issued));
}
