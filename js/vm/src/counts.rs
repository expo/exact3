//! Counts of the interpreter's own work, kept in development builds only so a
//! reading can divide release time over them. Each count is incremented where
//! the work happens, so a path that bypasses a fast route is counted too.
#[cfg(debug_assertions)]
use super::{HandleKind as K, Realm};
#[cfg(debug_assertions)]
use core::cell::Cell;

/// The call kinds `calls` counts: the first five by the kind of callee
/// reached, the last two by the route a call took (also counted by callee).
pub const CALLS: [&str; 7] = [
    "ordinary",
    "native",
    "bound",
    "generator resume",
    "proxy trap",
    "through a getter",
    "from native code",
];
pub(crate) const ORDINARY: usize = 0;
pub(crate) const NATIVE: usize = 1;
pub(crate) const BOUND: usize = 2;
pub(crate) const RESUME: usize = 3;
pub(crate) const TRAP: usize = 4;
pub(crate) const GETTER: usize = 5;
pub(crate) const CALLBACK: usize = 6;
#[cfg(debug_assertions)]
const KINDS: usize = 64;

#[cfg(debug_assertions)]
#[derive(Clone)]
pub struct Counts {
    /// Instructions executed, by opcode byte; a fused reduction is one entry
    /// of `reductions`.
    pub ops: Vec<Cell<u64>>,
    pub reductions: Cell<u64>,
    /// Instructions a fused word completed after its first: the dispatches
    /// that fusing saved.
    pub fused: Cell<u64>,
    /// Named reads answered by the dispatcher's inline path.
    pub inline_reads: Cell<u64>,
    /// Instructions a run of paid blocks completed, and of those the calls,
    /// the returns, the named reads and the stores.
    pub paid: Cell<u64>,
    pub paid_calls: Cell<u64>,
    pub paid_returns: Cell<u64>,
    pub paid_reads: Cell<u64>,
    pub paid_stores: Cell<u64>,
    /// Instructions a run of paid blocks sent down the general path from
    /// its own frame.
    pub paid_general: Cell<u64>,
    /// Words a run of paid blocks left to the loop, by opcode.
    pub paid_left: Vec<Cell<u64>>,
    /// Instructions the loop unpacked, by opcode: those the general path
    /// executes, and the calls and returns the loop completes itself.
    pub general: Vec<Cell<u64>>,
    pub calls: [Cell<u64>; 7],
    pub frames: Cell<u64>,
    /// Argument vectors allocated by ordinary calls and compiler helpers looked up by name.
    pub argument_vectors: Cell<u64>,
    /// Register words copied into a callee's window or past it, its kept
    /// arguments.
    pub copied_registers: Cell<u64>,
    pub helper_searches: Cell<u64>,
    /// Shared program handles cloned by the interpreter.
    pub program_clones: Cell<u64>,
    /// Records allocated and their payload bytes, by handle kind.
    pub allocations: Vec<Cell<u64>>,
    pub allocated_bytes: Vec<Cell<u64>>,
    /// Steps from an object to its prototype during a named lookup miss.
    pub prototype_steps: Cell<u64>,
    /// Probes of the per-object attribute table (own storage, prototype,
    /// cells), read from the table when the counts are taken.
    pub attribute_probes: Cell<u64>,
    /// Probes of the string table, one for each string whose bytes and
    /// UTF-16 index are looked up.
    pub string_probes: Cell<u64>,
    /// Probes of the per-function feedback table and the shared miss cache.
    pub feedback_probes: Cell<u64>,
    /// Fuel debits made (each is one check against the remaining fuel).
    pub fuel_checks: Cell<u64>,
    /// Register words copied into and out of suspended frames.
    pub suspended_words: [Cell<u64>; 2],
    pub collections: Cell<u64>,
    /// Handle-table and page-table lookups.
    pub handle_lookups: Cell<u64>,
    pub page_lookups: Cell<u64>,
    /// Handle slots and page-table rows the collector's mark reset and
    /// sweep visit.
    pub collector_slots: Cell<u64>,
    /// Instance storage/prototype reads and the handle lookups inside them.
    pub instance_reads: Cell<u64>,
    pub instance_lookups: Cell<u64>,
    /// Public fields installed by the ordinary-add and descriptor paths.
    pub ordinary_fields: Cell<u64>,
    pub descriptor_fields: Cell<u64>,
    /// Fuel the collector debits.
    pub collector_fuel: Cell<u64>,
    /// Collections that began above four times the charge the previous
    /// collection left, plus 256 KiB.
    pub collections_over_bound: Cell<u64>,
    /// Entries of the per-turn constant and name caches made invalid.
    pub cache_entries_cleared: Cell<u64>,
    /// Entries the feedback table allocates: one for each function row and
    /// each site it makes.
    pub feedback_entries: Cell<u64>,
    /// Shaped objects an added property sends to dictionary mode.
    pub dictionary_transitions: Cell<u64>,
    /// Shape-table nodes the collector examines for the symbols they name.
    pub shape_nodes: Cell<u64>,
    /// Prototype steps taken to decide whether a read site may remember an
    /// absence, beyond the lookup that found it.
    pub admission_steps: Cell<u64>,
    /// Shape lookups answered by a remembered walk.
    pub remembered_walks: Cell<u64>,
    /// Stores the span left that a site's remembered own slot answered.
    pub store_hits: Cell<u64>,
    /// `instanceof` handlers taken from a remembered check.
    pub instance_checks: Cell<u64>,
    /// Computed reads answered by what the realm remembers.
    pub keyed_hits: Cell<u64>,
    /// Entries of a dictionary a lookup read to find a key.
    pub dictionary_entries: Cell<u64>,
}

#[cfg(debug_assertions)]
impl Default for Counts {
    fn default() -> Self {
        Self {
            ops: vec![Cell::new(0); 256],
            reductions: Cell::new(0),
            fused: Cell::new(0),
            inline_reads: Cell::new(0),
            paid: Cell::new(0),
            paid_calls: Cell::new(0),
            paid_returns: Cell::new(0),
            paid_reads: Cell::new(0),
            paid_stores: Cell::new(0),
            paid_general: Cell::new(0),
            paid_left: vec![Cell::new(0); 256],
            general: vec![Cell::new(0); 256],
            calls: Default::default(),
            frames: Cell::new(0),
            argument_vectors: Cell::new(0),
            copied_registers: Cell::new(0),
            helper_searches: Cell::new(0),
            program_clones: Cell::new(0),
            allocations: vec![Cell::new(0); KINDS],
            allocated_bytes: vec![Cell::new(0); KINDS],
            prototype_steps: Cell::new(0),
            attribute_probes: Cell::new(0),
            string_probes: Cell::new(0),
            feedback_probes: Cell::new(0),
            fuel_checks: Cell::new(0),
            suspended_words: Default::default(),
            collections: Cell::new(0),
            handle_lookups: Cell::new(0),
            page_lookups: Cell::new(0),
            collector_slots: Cell::new(0),
            instance_reads: Cell::new(0),
            instance_lookups: Cell::new(0),
            ordinary_fields: Cell::new(0),
            descriptor_fields: Cell::new(0),
            collector_fuel: Cell::new(0),
            collections_over_bound: Cell::new(0),
            cache_entries_cleared: Cell::new(0),
            feedback_entries: Cell::new(0),
            dictionary_transitions: Cell::new(0),
            shape_nodes: Cell::new(0),
            admission_steps: Cell::new(0),
            remembered_walks: Cell::new(0),
            store_hits: Cell::new(0),
            instance_checks: Cell::new(0),
            keyed_hits: Cell::new(0),
            dictionary_entries: Cell::new(0),
        }
    }
}

#[cfg(debug_assertions)]
pub(crate) fn bump(cell: &Cell<u64>, n: u64) {
    cell.set(cell.get() + n)
}

#[cfg(debug_assertions)]
pub(crate) struct InstanceRead<'a> {
    lookups: &'a Cell<u64>,
    total: &'a Cell<u64>,
    before: u64,
}

#[cfg(debug_assertions)]
impl Drop for InstanceRead<'_> {
    fn drop(&mut self) {
        bump(self.total, self.lookups.get() - self.before);
    }
}

#[cfg(debug_assertions)]
/// What the realm holds at the largest charge it reached, read just before
/// the collection that charge started, or at the end if that was larger.
#[derive(Clone, Debug, Default)]
pub struct Breakdown {
    pub charge: usize,
    /// Live records and their payload bytes, by handle kind name.
    pub live: Vec<(String, usize, usize)>,
    /// Addressable handle slots and how many of them are vacant.
    pub handles: (usize, usize),
    /// Committed 16 KiB pages and large or shared blocks.
    pub pages: usize,
    pub large_bytes: usize,
    /// Bytes of the source strings closures hold.
    pub closure_source_bytes: usize,
    /// Register words held by suspended frames.
    pub suspended_words: usize,
    pub threshold: u64,
    pub collections: u64,
}

#[cfg(debug_assertions)]
impl Realm {
    pub(crate) fn count_instance_read(&self, object: super::V) -> Option<InstanceRead<'_>> {
        object.handle_id(K::Instance)?;
        bump(&self.state.counts.instance_reads, 1);
        let lookups = &self.state.heap.lookups[0];
        Some(InstanceRead {
            lookups,
            before: lookups.get(),
            total: &self.state.counts.instance_lookups,
        })
    }

    /// The development counts since the realm opened or the last reset.
    pub fn counts(&self) -> Counts {
        let counts = self.state.counts.clone();
        counts
            .attribute_probes
            .set(self.state.attributes.probes.get());
        for (kind, &(n, bytes)) in self.state.heap.allocations.iter().enumerate() {
            counts.allocations[kind].set(n);
            counts.allocated_bytes[kind].set(bytes);
        }
        counts.handle_lookups.set(self.state.heap.lookups[0].get());
        counts.page_lookups.set(self.state.heap.lookups[1].get());
        counts
    }

    pub fn reset_counts(&mut self) {
        self.state.counts = Counts::default();
        self.state.attributes.probes.set(0);
        self.state.heap.allocations.fill((0, 0));
        for n in &self.state.heap.lookups {
            n.set(0);
        }
    }

    /// The breakdown at the largest charge reached since the realm opened.
    pub fn peak_breakdown(&mut self) -> Breakdown {
        self.note_peak();
        self.peak.clone().unwrap_or_default()
    }

    /// Reads the breakdown if the charge is above the largest seen.
    pub(crate) fn note_peak(&mut self) {
        let charge = self.charged();
        if self.peak.as_ref().is_some_and(|p| p.charge >= charge) {
            return;
        }
        // The breakdown's own reads are not the program's work.
        let lookups = self.state.heap.lookups.each_ref().map(Cell::get);
        let probes = self.state.attributes.probes.get();
        let strings = self.state.counts.string_probes.get();
        self.read_peak(charge);
        for (count, n) in self.state.heap.lookups.iter().zip(lookups) {
            count.set(n);
        }
        self.state.attributes.probes.set(probes);
        self.state.counts.string_probes.set(strings);
    }

    fn read_peak(&mut self, charge: usize) {
        let heap = &self.state.heap;
        let mut live = vec![(0usize, 0usize); KINDS];
        let mut large_bytes = 0;
        let mut source = 0;
        let mut suspended = 0;
        for (id, entry) in heap.entries.iter().enumerate() {
            let Some(entry) = entry else { continue };
            let bytes = match &entry.loc {
                super::heap::Location::Small { len, .. } => *len as usize,
                super::heap::Location::Large(b) | super::heap::Location::Spare(b) => {
                    large_bytes += b.len();
                    b.len()
                }
                super::heap::Location::PlanText(s) => s.len(),
            };
            live[entry.kind as usize].0 += 1;
            live[entry.kind as usize].1 += bytes;
            if entry.kind == K::Suspended {
                suspended += bytes / 8 - 4;
            }
            if entry.kind == K::Closure {
                let closure = super::JsValue::handle(K::Closure, id as u32);
                if let Ok(Some(fields)) = self.function_fields(closure) {
                    source += self.state.heap.bytes(fields[3]).map_or(0, |b| b.len());
                }
            }
        }
        let names =
            (0..KINDS as u8).filter_map(|n| K::decode(n).map(|k| (n as usize, format!("{k:?}"))));
        self.peak = Some(Breakdown {
            charge,
            live: names
                .filter(|(n, _)| live[*n].0 > 0)
                .map(|(n, name)| (name, live[n].0, live[n].1))
                .collect(),
            handles: (
                heap.entries.len(),
                heap.entries.iter().filter(|e| e.is_none()).count(),
            ),
            pages: heap.pages.iter().flatten().count(),
            large_bytes,
            closure_source_bytes: source,
            suspended_words: suspended,
            threshold: self.state.threshold,
            collections: self.state.counts.collections.get(),
        });
    }
}

/// A production site a development seed sends down its general path, so a
/// counted law can be seen to refuse the work the direct path skips.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Seed {
    /// All ordinary calls copy nonempty arguments into a vector.
    ArgumentVector,
    /// A method call copies its arguments into a fresh window from fuel
    /// schedule 8 too.
    FrameCopy,
    /// Unsound, for the family that must refuse it: a window begun at the
    /// receiver does not keep its original arguments past it.
    WindowDropsArguments,
    /// Unsound, for the scene that must refuse it: a window begun inside the
    /// caller's leaves its values there when it returns.
    WindowKeepsValues,
    /// Clone the program separately for each of a frame's metadata reads.
    FrameProgram,
    /// Resolve the compiler helper by name when its instruction executes.
    HelperSearch,
    /// Validate the record kind separately before reading a word.
    RecordWord,
    /// Find the owner and slot afresh before reading an inline field.
    InlineSlot,
    /// Validate the receiver by kind before reading its shape on a lookup.
    PropertyKind,
    /// An ordinary call checks its closure's kind before reading it.
    ClosureRead,
    /// An ordinary object's own storage and default prototype are found
    /// through the attribute table.
    OrdinaryStorage,
    /// The matcher copies a long ASCII string instead of sharing it.
    MatcherText,
    /// An instance's prototype and storage are read with a lookup each.
    InstanceRead,
    /// A string key's kind is checked before its bytes are read.
    KeyBytes,
    /// A string constant is made at each evaluation.
    ConstantStrings,
    /// A name the engine makes for itself is made at each use.
    EngineNames,
    /// Each new string generation empties every constant's entry.
    ConstantSweep,
    /// A shaped object's keys are made as strings when it grows.
    ShapedKeys,
    /// The collector's threshold doubles or halves, as under schedule 5.
    Threshold,
    /// The collector does not pay for the handle slots it scans.
    CollectorRange,
    /// A captured variable's cell is rewritten as a new record.
    CellRewrite,
    /// A field that fits its object's slot is added by rewriting it.
    ShapedAddRewrite,
    /// Adding a field reserves a larger record before trying its slot.
    ReserveBeforeFit,
    /// The feedback table holds a row for every function before one with
    /// sites.
    FeedbackRows,
    /// A class field is defined through the general define path.
    FieldDefine,
    /// An iterator result is built field by field.
    IteratorResult,
    /// An arguments object gets a `values` function of its own.
    ArgumentsIterator,
    /// The span loop's cases and wide immediates take the general path.
    GeneralDispatch,
    /// An object's first symbol-keyed property makes it a dictionary.
    SymbolDictionary,
    /// `instanceof` calls the realm's ordinary `@@hasInstance` function.
    InstanceOfCall,
    /// A read site never remembers a property's absence.
    AbsentWalk,
    /// Remembering an absence walks the prototype chain again to decide
    /// whether it may, by the edges and kinds it checked before the lookup
    /// decided.
    AdmissionWalk,
    /// The collector examines every shape-table node for a symbol.
    ShapeTableScan,
    /// A class field found new is looked up again before it is added.
    FieldLookup,
    /// Unsound, for the family that must refuse it: a run of class fields
    /// assigns each field where it must define it.
    FieldsAssign,
    /// A `for`-`of` over an array calls its iteration method, and one over
    /// an engine iterator calls `next` each turn.
    IterationProtocol,
    /// Unsound, for the family that must refuse it: an engine iterator is
    /// stepped, and an array's made without its method called, whatever
    /// `next` it holds.
    IteratorNextUnread,
    /// A spread copies each property as the `\0copyDataProperties` helper
    /// does.
    SpreadHelper,
    /// Unsound, for the family that must refuse it: a spread copies a
    /// shaped source's slots whatever they hold, an accessor as it stands.
    SpreadAccessors,
    /// Unsound, for the family that must refuse it: a spread copies the
    /// slots of a shaped source whatever attribute row it has: hidden,
    /// read-only and accessor properties as they stand.
    SpreadAttributeRows,
    /// Unsound, for the law that must refuse it: an instruction the size
    /// law reads does its work without paying for it.
    WorkUnpaid,
    /// A shape walk compares names' bytes rather than their atoms.
    NameBytes,
    /// A shape walk pays nothing for a name of the same length (wrong).
    NameUnpaid,
    /// A name is looked up in a shape by walking the shape at every use.
    ShapeWalk,
    /// A remembered shape walk answers without spending its fuel (wrong).
    WalkUnpaid,
    /// The span answers a read site only from an inline slot: an overflow
    /// slot and a remembered absence take the general path.
    SpanReads,
    /// The span answers a remembered absence without checking the
    /// prototype epoch (wrong).
    SpanAbsenceUnguarded,
    /// A read site's inherited or absent entry answers only for the
    /// prototype it recorded.
    PrototypeIdentity,
    /// An entry answers for a prototype of the recorded one's shape whatever
    /// that prototype's own prototype (wrong).
    SiblingParent,
    /// A dictionary prototype ends what a read site remembers.
    DictionaryPrototypes,
    /// The span reads a remembered dictionary holder's slot as a shaped
    /// object's (wrong).
    DictionarySlotShaped,
    /// A store takes the general path at every hit.
    GeneralStores,
    /// A store the span left writes a remembered slot of an object with an
    /// attribute row, frozen or read-only (wrong).
    StoreUnchecked,
    /// `instanceof` looks up `@@hasInstance` and `prototype` at every check.
    InstanceLookups,
    /// A remembered `instanceof` check holds whatever became of the
    /// prototypes its lookup visited (wrong).
    InstanceChainUnchecked,
    /// A remembered `prototype` read of a constructor by `new` holds whatever
    /// became of the constructor's own storage (wrong).
    PrototypeReadUnchecked,
    /// A computed key is looked up by walking at every read, and `in` and a
    /// computed store on an ordinary object take the general property path.
    KeyedWalk,
    /// A remembered computed read through a prototype ignores the epoch
    /// (wrong).
    KeyedUnguarded,
    /// A transition by a long name copies it into a key to probe the
    /// edges, as the property path first did (unpaid work).
    LongEdgeKey,
    /// A read site's remembered entry and the span's remembered reads miss,
    /// so every named read and store takes the general path's walk.
    SiteMiss,
    /// Unsound, as each below is, for the allocation-form test that must
    /// refuse it: any function of two registers or more is taken as proven
    /// to only call its first argument.
    ForwardUnproven,
    /// A native or bound call reads one argument of its window.
    NativeWindowCut,
    /// A pop in place leaves the array's length.
    PopKeepsLength,
    /// A constructor's single argument is dropped from the delivery.
    DeliveryArgumentDropped,
    /// A field appended to retained overflow slots is written undefined.
    SlotAppendedUndefined,
    /// An implicit empty array is made again at every use.
    ArrayRemade,
    /// A packed object's inline slots are written undefined.
    PackedSlotUndefined,
    /// A literal's value that overwrites a spread key is dropped.
    SpreadValueDropped,
    /// A literal's names after a spread of no field are found by their
    /// bytes, and paid for, where the definitions take the layout's shape.
    SpreadNameBytes,
    /// A loop's iterator is made at index zero when it closes.
    CloseAtZero,
    /// A forwarding call skips its wrapper at the depth limit.
    WrapperSkippedAtLimit,
    /// Sound: a completing delegation finds the generator that delegated,
    /// and an error its delegating generators, by walking the chain from
    /// its outermost generator.
    DelegatorWalked,
    /// A computed read or `in` the span could answer from a remembered walk
    /// leaves it, and the general path answers from the realm's table.
    KeyedWords,
    /// A property read of an array, map, set or built-in function is
    /// walked at every read.
    KindReads,
    /// A computed store that adds a field takes the general path at every
    /// store.
    KeyedAdds,
}

impl super::Realm {
    /// Development only: sends `site` down its general path.
    #[cfg(debug_assertions)]
    pub fn seed(&mut self, site: Seed) {
        self.seeds |= 1 << site as u32
    }

    #[inline(always)]
    pub(crate) fn seeded(&self, site: Seed) -> bool {
        #[cfg(debug_assertions)]
        return self.seeds & (1 << site as u32) != 0;
        #[cfg(not(debug_assertions))]
        {
            let _ = site;
            false
        }
    }

    /// Development only: from here on every reservation collects first and
    /// no reclaimed handle is issued again, so a read through one is counted
    /// (`reclaimed_reads`) whatever is allocated after it.
    #[cfg(debug_assertions)]
    pub fn collect_at_every_reservation(&mut self) {
        self.gc_stress = true;
        self.state.heap.quarantine = true;
    }

    /// From here on the collector runs before every reservation, which is
    /// every allocation that could have triggered it, in any build. What a
    /// program answers, throws and posts is the same with it; the charge
    /// and the fuel a collection takes are those of a heap collected
    /// sooner.
    pub fn collect_at_every_allocation(&mut self) {
        self.collect_at_allocations(1);
    }

    /// From here on the collector runs before every `period`-th
    /// reservation, and the realm takes every path it takes when each one
    /// collects. A collection costs the live heap, so a program's cost
    /// under `collect_at_every_allocation` is its allocations times its
    /// live heap; a period bounds that for a program no run affords at one.
    pub fn collect_at_allocations(&mut self, period: u64) {
        self.gc_stress = true;
        self.stress_period = period.max(1);
    }

    /// Development only: reads through a reclaimed handle since
    /// `collect_at_every_reservation`.
    #[cfg(debug_assertions)]
    pub fn reclaimed_reads(&self) -> u64 {
        self.state.heap.reclaimed.get()
    }

    /// Development only: every lookup site's general path.
    #[cfg(debug_assertions)]
    pub fn seed_slow_paths(&mut self) {
        for site in [
            Seed::ClosureRead,
            Seed::OrdinaryStorage,
            Seed::MatcherText,
            Seed::InstanceRead,
            Seed::KeyBytes,
        ] {
            self.seed(site)
        }
    }

    /// Development only: every remembered answer of the property path
    /// misses (a read site's entry, the span's reads, a shape walk, a store,
    /// a computed key, read in the span or out of it or added, a read by a
    /// receiver's kind and an `instanceof` check), and names are compared by
    /// their bytes, so the general path answers every access.
    #[cfg(debug_assertions)]
    pub fn refuse_remembered(&mut self) {
        for site in [
            Seed::SiteMiss,
            Seed::NameBytes,
            Seed::ShapeWalk,
            Seed::GeneralStores,
            Seed::InstanceLookups,
            Seed::KeyedWalk,
            Seed::KeyedWords,
            Seed::KindReads,
            Seed::KeyedAdds,
        ] {
            self.seed(site)
        }
    }

    /// Development only: the bytes of the names hashed to find their atoms,
    /// the work a lookup does before any walk pays.
    #[cfg(debug_assertions)]
    pub fn hashed_name_bytes(&self) -> u64 {
        self.state.shapes.hashed_bytes()
    }

    /// Development only: the bytes of names longer than 256 bytes the
    /// realm's shape transitions compared and copied without fuel, and the
    /// base's own share of them.
    #[cfg(debug_assertions)]
    pub fn long_name_work(&self) -> super::LongNameWork {
        self.state.shapes.long_name_work()
    }

    /// Development only: makes every string a turn needs anew, as fuel
    /// schedule 5 does.
    #[cfg(debug_assertions)]
    pub fn seed_fresh_strings(&mut self) {
        for site in [Seed::ConstantStrings, Seed::EngineNames, Seed::ShapedKeys] {
            self.seed(site)
        }
    }

    /// The largest charge a collection has left: each collection sets the
    /// next threshold from what it leaves, so a peak is bounded by this.
    #[cfg(debug_assertions)]
    pub fn charge_after_collection(&self) -> usize {
        self.surviving
    }

    /// Development only: sets the collector's threshold by doubling or
    /// halving it, as fuel schedule 5 does.
    #[cfg(debug_assertions)]
    pub fn seed_limit_threshold(&mut self) {
        self.seed(Seed::Threshold)
    }

    /// Development only: every record schedule 6 writes in place or makes
    /// once is rewritten or made anew, as fuel schedule 5 does.
    #[cfg(debug_assertions)]
    pub fn seed_rewrites(&mut self) {
        for site in [
            Seed::CellRewrite,
            Seed::ShapedAddRewrite,
            Seed::FieldDefine,
            Seed::IteratorResult,
            Seed::ArgumentsIterator,
        ] {
            self.seed(site)
        }
    }

    /// Development only: sends the opcodes the span loop completes, and
    /// immediates past 12 bits, down the general path, as the dispatcher did
    /// before it completed them in the span.
    #[cfg(debug_assertions)]
    pub fn seed_general_dispatch(&mut self) {
        self.seed(Seed::GeneralDispatch)
    }

    #[cfg(debug_assertions)]
    pub(crate) fn general_dispatch(&self) -> bool {
        self.seeded(Seed::GeneralDispatch)
    }
}

#[cfg(all(test, debug_assertions))]
#[test]
fn counting_a_peak_excludes_only_the_observers_reads() {
    let mut realm = super::cap_tests::legacy_midrun();
    realm.reset_counts();
    let peak = realm.peak_breakdown();
    assert!(peak.closure_source_bytes > 0);
    let isolated = realm.counts();
    assert_eq!(
        (isolated.handle_lookups.get(), isolated.page_lookups.get()),
        (0, 0)
    );
    realm.read_peak(peak.charge);
    let included = realm.counts();
    eprintln!(
        "peak observer: {} handle and {} page lookups",
        included.handle_lookups.get(),
        included.page_lookups.get()
    );
    assert!(included.handle_lookups.get() > 0 && included.page_lookups.get() > 0);
}
