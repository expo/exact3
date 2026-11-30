//! Counted work (LLP 1177.010 W10; LLP 1183.001 A17), and the seeded faults the
//! acceptance checks refuse.
//!
//! Counting exists in development builds only. A release build has no counters: the
//! handle and the readings are zero-sized and every call is empty.

#[cfg(debug_assertions)]
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

macro_rules! counts {
    ($($(#[$doc:meta])* $name:ident = $variant:ident;)*) => {
        /// One kind of counted work.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Count {
            $($variant),*
        }

        #[cfg(debug_assertions)]
        const KINDS: usize = [$(Count::$variant),*].len();

        /// Work counted since the last reset. Every reading is zero in a release
        /// build, where [`Counters::COUNTED`] is false.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub struct Counters {
            #[cfg(debug_assertions)]
            values: [u64; KINDS],
        }

        // Written out: an array longer than 32 has no derived default.
        impl Default for Counters {
            fn default() -> Self {
                Counters {
                    #[cfg(debug_assertions)]
                    values: [0; KINDS],
                }
            }
        }

        impl Counters {
            /// Whether this build counts.
            pub const COUNTED: bool = cfg!(debug_assertions);

            $(
                $(#[$doc])*
                pub fn $name(&self) -> u64 {
                    self.get(Count::$variant)
                }
            )*
        }
    };
}

counts! {
    /// Allocator presence probes made by `alive` and `at`.
    allocator_probes = AllocatorProbes;
    /// Single-row presence probes made by column and page readers.
    presence_probes = PresenceProbes;
    /// Row addresses resolved through the runtime component layout.
    row_layout_reads = RowLayoutReads;
    /// Column holds acquired by queries and single-row or page readers.
    holds_taken = HoldsTaken;
    /// Bytes of derived row values written by the marked-column pass.
    derived_bytes_written = DerivedBytesWritten;
    /// Presence words written while deriving a column's marked rows.
    derived_presence_writes = DerivedPresenceWrites;
    /// Persistent directory nodes released after a restore.
    paged_retired = PagedRetired;
    /// Paged resource leaves rehashed.
    paged_hashes = PagedHashes;
    /// Persistent directory entries visited by a paged write or hash.
    paged_spine = PagedSpine;
    /// Scratch values cleared on first use in a tick.
    scratch_clears = ScratchClears;
    /// Rows a write reached: a first mutable dereference, an insert or a remove.
    rows_written = RowsWritten;
    /// Rows given a mark.
    rows_marked = RowsMarked;
    /// Pages made ready for writing: owned, and their cached hash cleared.
    pages_prepared = PagesPrepared;
    /// Presence words a query read.
    words_inspected = WordsInspected;
    /// Rows a query considered one by one.
    rows_inspected = RowsInspected;
    /// Page stamps inspected while discovering marked rows.
    mark_pages_probed = MarkPagesProbed;
    /// Row stamps inspected in marked pages.
    row_marks_probed = RowMarksProbed;
    /// Rows of `Transform` copied to `WorldPose` after a tick.
    rows_propagated = RowsPropagated;
    /// Pages copied because a capture shared them.
    pages_copied = PagesCopied;
    /// Bytes of those pages.
    bytes_copied = BytesCopied;
    /// Pages taken from the allocator, not from the pool.
    pages_allocated = PagesAllocated;
    /// Bytes of canonical encoding hashed.
    bytes_hashed = BytesHashed;
    /// Scopes of `present` that ran because something they read changed.
    scopes_rerun = ScopesRerun;
    /// Scopes of `present` that run every time.
    scopes_always = ScopesAlways;
    /// Look rows a scope declared.
    look_rows_written = LookRowsWritten;
    /// Look rows inserted, updated (including ownership) or removed during publication.
    look_rows_published = LookRowsPublished;
    /// Messages emitted.
    messages = Messages;
    /// Cues emitted.
    cues = Cues;
    /// Earlier cues and count slots a cue's number was found from.
    cue_steps = CueSteps;
    /// Changes a watch recorded.
    changes_recorded = ChangesRecorded;
    /// Rows encoded for a watch.
    rows_encoded = RowsEncoded;
    /// Watch mask tests, instrumented only in the store unit-test build.
    watch_mask_tests = WatchMaskTests;
    /// Searches of the sorted watched rows.
    watch_membership_tests = WatchMembershipTests;
    /// Comparisons in the permuted walk's sort.
    sort_comparisons = SortComparisons;
    /// Guards made over a row: a query's mutable term, `get` and `get_mut`.
    guards_made = GuardsMade;
    /// Pages whose every row was marked at once, by a floor.
    floors_set = FloorsSet;
    /// Passes that set the marks of a page's rows a dense traversal wrote.
    mark_passes = MarkPasses;
    /// Directory cells a staging made or walked.
    staged_cells = StagedCells;
    /// Page entries a query attempted, including pages absent from a required column.
    query_pages_probed = QueryPagesProbed;
}

impl Counters {
    #[inline]
    fn get(&self, _count: Count) -> u64 {
        #[cfg(debug_assertions)]
        return self.values[_count as usize];
        #[cfg(not(debug_assertions))]
        0
    }
}

/// A behaviour broken on purpose, for a check to refuse (LLP 1177.010 W1). A fault
/// can be injected in a development build only.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// A reader treats every changed page as wholly changed.
    PageSpanWhole,
    /// A reader probes every row mark of a marked page, not the rows its recent
    /// bits name.
    ProbeEveryMark,
    /// A cue is numbered by counting every earlier cue.
    CountEveryCue,
    /// A cue at a new tick searches the retained cues for its tick's first.
    SearchCueHistory,
    /// A roll at a stated tick is made at the world's tick.
    RollAtWorldTick,
    /// A page reader omits the first initialized row of each run.
    PageRunsSkipFirst,
    /// Typed guards resolve every read through the runtime row layout.
    DynamicRowLayout,
    /// Derivation rewrites presence even when all selected rows already exist.
    RewriteDerivedPresence,
    /// A lending reader copies the row its writer can hold mutably.
    ReadCurrentRow,
    /// Scratch discards its capacity before each tick.
    FreshScratch,
    /// Scratch clears on every use instead of once per tick.
    RepeatedScratchClear,
    /// Entity marks omit deaths.
    SkipEntityDeaths,
    /// Discovery inspects each page stamp twice.
    ExcessMarkScan,
    /// A mutable query term marks its row when it is yielded.
    MarkOnBorrow,
    /// A capture copies every page.
    CopyOnCapture,
    /// A step computes the world's hash.
    HashInStep,
    /// `present` reruns every scope.
    RerunEveryScope,
    /// Messages and cues of unconfirmed ticks are delivered.
    DeliverUnconfirmed,
    /// A save holds no queued input.
    SaveDropsInput,
    /// A fork delivers what it emits.
    ForkDelivers,
    /// A fork's delivery takes what it emitted and returns nothing.
    ForkTakes,
    /// A load keeps a queued change of arguments as the save encoded it.
    KeepQueuedArguments,
    /// The world's hash covers what was emitted and not yet handed over.
    HashCoversOutbox,
    /// A page's hash covers the page's number.
    HashPageNumber,
    /// A saved column's runs of rows end where a page ends.
    SaveRunsByPage,
    /// Every write prepares its page, not the first to the page alone.
    PrepareEveryWrite,
    /// A hash leaves the page being written prepared, so the next write to it
    /// does not clear the hash just cached.
    HashKeepsPrepared,
    /// A query considers every row of a page, not the rows its presence words name.
    InspectEveryRow,
    /// A present logs a look declared again with an equal value as changed.
    LogKeptLooks,
    /// The step after a tick copies every `Transform`, not the ones the tick wrote.
    PropagateEveryPose,
    /// A view's camera keeps no value before.
    CameraForgetsBefore,
    /// `advance_with` calls its reader after the last present alone.
    ReadAfterLastPresent,
    /// A single-row access, or a read of a whole column, does not look for a
    /// conflicting hold, but one a slice is lent under.
    NoHoldCheck,
    /// A query that is refused keeps the holds it took before the refusal, so it
    /// iterates under them when it is asked again.
    KeepPartialHolds,
    /// Freeing a row keeps its generation.
    KeepGeneration,
    /// A row's hash folds each word in with one multiply and a shift, so a
    /// difference in one word's top bit can cancel in the next.
    FoldRowWords,
    /// A store and a simulation that are poisoned refuse nothing, and drop what
    /// they hold.
    ForgetPoison,
    /// A query takes no hold on the columns of its `with` and `without` filters.
    NoFilterHold,
    /// A resource that is replaced is dropped before it is marked.
    DropResourceFirst,
    /// A simulation's restore releases the pages it replaced, and drops the
    /// changes of arguments that were queued, before it installs its own state.
    ReleaseBeforeState,
    /// An argument event whose bytes do not decode is accepted, and dropped.
    AcceptAnyArguments,
    /// A present that follows one a panic interrupted keeps the look store.
    PresentKeepsLooks,
    /// Presentation's dirty set leaves out the marks of derived columns.
    PresentSkipsDerived,
    /// A query given a filter after it was iterated keeps the holds it had, and
    /// so takes none on the filter's column.
    RefineKeepsHolds,
    /// `set_args` queues the value it was given, not the one its bytes decode to.
    KeepGivenArguments,
    /// A view whose last application a panic interrupted keeps its overlay.
    ViewKeepsLooks,
    /// A step of a component's code that returns after a call it made back into
    /// its store was refused leaves the store whole, not poisoned.
    ReturnClearsPoison,
    /// A reduction keeps the first row it walked among those that share a key.
    TieByOrder,
    /// A watch records every row written in its column.
    WatchEveryRow,
    /// A restore keeps warning streaks and omits watch entries.
    WatchForgetsRestore,
    /// `why_awake` reports no marked row.
    AwakeSkipsMarks,
    /// `why_awake` hashes the world.
    AwakeWalksWorld,
    /// Repeats comparisons before sorting a permuted walk.
    SortExtraWork,
    /// Repeats each watch membership lookup.
    WatchExtraWork,
    /// A watched guard reads its row after poisoning.
    WatchReadsPoison,
    /// Nearest accepts a non-finite coordinate.
    NearestUnchecked,
    /// A watch accepts a token from another history.
    WatchOtherHistory,
    /// The order comparison skips emitted state.
    OrderSkipsEmitted,
    /// Looks discard their declared deadline.
    LookSkipsUntil,
    /// Marks use the tick boundary instead of the present boundary.
    AwakeBeforePresent,
    /// A dense traversal holds its written columns for its shape's rows alone.
    DenseShapeHold,
    /// A dense traversal takes its revision before its first call.
    DenseRevisionFirst,
    /// A dense traversal leaves the last row of a page's runs unmarked.
    DenseSkipLastRow,
    /// A dense traversal clears a page's cached hash after the page's calls.
    DenseHashAfter,
    /// A dense traversal lends a page a capture shares, without copying it.
    DenseLendShared,
    /// A dense traversal marks each row at its own revision, with no floor.
    DenseMarkEachRow,
    /// A dense traversal keeps entity order under the order test.
    DenseKeepsOrder,
    /// A dense traversal reports no change to a watched row.
    DenseUnwatched,
    /// A dense traversal lends each run one row short.
    DenseShortRun,
    /// A query's matcher leaves out the last row of each presence word.
    MatchDropsRow,
    /// A derivation copies a whole page without asking whether it may.
    DerivePageUnchecked,
    /// A whole page's derivation makes its rows present before it writes them.
    DerivePresenceFirst,
    /// The next handles are read as fresh indexes, the free ones skipped.
    UpcomingSkipsFree,
    /// A staged row is kept at its entity's index, not its ordinal.
    StagedByIndex,
    /// A commit panics after its first row lands.
    CommitPanics,
    /// A query enters every page before the first allocated required page.
    QueryScanFromZero,
    /// A query does not look for a conflicting hold, but one a slice is lent
    /// under, and a traversal that lends slices for writing looks for every one.
    NoQueryHoldCheck,
}

impl Fault {
    /// Whether the fault lets safe calls break memory safety.
    #[cfg(debug_assertions)]
    fn unsound(self) -> bool {
        matches!(
            self,
            Fault::ReadCurrentRow
                | Fault::NoHoldCheck
                | Fault::NoQueryHoldCheck
                | Fault::KeepPartialHolds
                | Fault::ForgetPoison
                | Fault::NoFilterHold
                | Fault::RefineKeepsHolds
                | Fault::DenseShapeHold
                | Fault::DenseLendShared
                | Fault::DerivePresenceFirst
        )
    }
}

#[cfg(debug_assertions)]
struct Inner {
    values: [Cell<u64>; KINDS],
    faults: Cell<u128>,
    seed: Cell<Option<u64>>,
    ties: RefCell<Vec<Tie>>,
}

#[cfg(debug_assertions)]
impl Default for Inner {
    fn default() -> Self {
        Inner {
            values: std::array::from_fn(|_| Cell::new(0)),
            faults: Cell::new(0),
            seed: Cell::new(None),
            ties: RefCell::new(Vec::new()),
        }
    }
}

/// A reduction's tied key and the source location that observed it.
#[cfg(debug_assertions)]
pub type Tie = (crate::At, crate::Entity, crate::Entity, String);

/// The handle through which one world counts its work.
#[derive(Clone, Default)]
pub struct Work {
    #[cfg(debug_assertions)]
    inner: Rc<Inner>,
}

impl Work {
    #[inline(always)]
    pub fn add(&self, _count: Count, _n: u64) {
        #[cfg(debug_assertions)]
        {
            let cell = &self.inner.values[_count as usize];
            cell.set(cell.get() + _n);
        }
    }

    pub fn counters(&self) -> Counters {
        Counters {
            #[cfg(debug_assertions)]
            values: std::array::from_fn(|i| self.inner.values[i].get()),
        }
    }

    pub fn reset(&self) {
        #[cfg(debug_assertions)]
        self.inner.values.iter().for_each(|cell| cell.set(0));
    }

    #[doc(hidden)]
    #[inline(always)]
    pub fn fault(&self, _fault: Fault) -> bool {
        #[cfg(debug_assertions)]
        return self.inner.faults.get() & (1u128 << _fault as u32) != 0;
        #[cfg(not(debug_assertions))]
        false
    }

    /// Notes a tie for the simulation to count and explain.
    #[cfg(debug_assertions)]
    pub fn note_tie(&self, tie: Tie) {
        self.inner.ties.borrow_mut().push(tie);
    }

    /// Takes the ties since the last call.
    #[cfg(debug_assertions)]
    pub fn ties(&self) -> Vec<Tie> {
        std::mem::take(&mut self.inner.ties.borrow_mut())
    }

    /// Selects the order test's seed, or ordinary entity order.
    #[cfg(debug_assertions)]
    pub fn permute(&self, seed: Option<u64>) {
        self.inner.seed.set(seed);
    }

    #[cfg(debug_assertions)]
    #[inline(always)]
    pub(crate) fn permuted(&self) -> Option<u64> {
        self.inner.seed.get()
    }

    /// Copies development test settings into a fresh simulation's work handle.
    #[cfg(debug_assertions)]
    pub fn copy_mode(&self, other: &Self) {
        other.inner.seed.set(self.inner.seed.get());
        other.inner.faults.set(self.inner.faults.get());
    }

    /// Breaks a behaviour on purpose. A fault that can break memory safety is
    /// refused here ([`Work::inject_unsound`]).
    #[doc(hidden)]
    #[cfg(debug_assertions)]
    pub fn inject(&self, fault: Fault) {
        assert!(
            !fault.unsound(),
            "{fault:?} can break memory safety: inject it with `inject_unsound`"
        );
        // SAFETY: the fault is not one that can break memory safety.
        unsafe { self.inject_unsound(fault) }
    }

    /// Breaks a behaviour on purpose, including one the store's soundness rests on.
    ///
    /// # Safety
    /// `Fault::NoHoldCheck` turns off the check that refuses a second guard on a
    /// row that is held for writing, `Fault::NoQueryHoldCheck` the one that
    /// refuses a query's holds, and `Fault::KeepPartialHolds` lets a refused
    /// query iterate. While one is injected, the caller dereferences no guard
    /// that the store would have refused while another reference to its row
    /// lives, and keeps no row a query yielded across a write the store would
    /// have refused. Neither of the first two turns off the check of a hold a
    /// dense traversal lends a slice under: a slice is the store's own
    /// reference for the whole of its call, which no caller can keep apart from
    /// a second one. `Fault::NoFilterHold` and
    /// `Fault::RefineKeepsHolds` let a page of a query's filter be released under
    /// the query; the caller releases none while one is iterated.
    /// `Fault::DenseShapeHold` lets a row a dense traversal lends be reached
    /// through the store, and `Fault::DenseLendShared` lends a page a capture
    /// shares; the caller reaches no such row and reads no such capture while the
    /// slice lives. `Fault::DerivePresenceFirst` makes a page's rows present
    /// before a derivation writes them; the caller reads no row of one unwound.
    /// `Fault::ForgetPoison` lets a store be used after a component's `Clone` or
    /// `Drop` panicked in it or called back into it; the caller makes no call
    /// that leaves such a store with a row dropped twice or a page retired twice.
    #[doc(hidden)]
    #[cfg(debug_assertions)]
    pub unsafe fn inject_unsound(&self, fault: Fault) {
        self.inner
            .faults
            .set(self.inner.faults.get() | (1u128 << fault as u32));
    }
}
