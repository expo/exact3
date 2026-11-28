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
    /// Named reads answered by the dispatcher's inline path.
    pub inline_reads: Cell<u64>,
    pub calls: [Cell<u64>; 7],
    pub frames: Cell<u64>,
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
    /// Inline-cache misses by reason and by site.
    pub misses: core::cell::RefCell<MissCensus>,
}

#[cfg(debug_assertions)]
impl Default for Counts {
    fn default() -> Self {
        Self {
            ops: vec![Cell::new(0); 256],
            reductions: Cell::new(0),
            inline_reads: Cell::new(0),
            calls: Default::default(),
            frames: Cell::new(0),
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
            misses: Default::default(),
        }
    }
}

#[cfg(debug_assertions)]
pub(crate) fn bump(cell: &Cell<u64>, n: u64) {
    cell.set(cell.get() + n)
}

/// Why a named read missed the inline cache: what the site held, then what
/// the walk found. The first group is the state of the site; the second, the
/// outcome of the lookup that followed.
pub const MISS_REASONS: [&str; 10] = [
    "first sight at the site",
    "megamorphic site, not in the shared cache",
    "cached slot from an older shape generation",
    "prototype slot used by an own-only read",
    "prototype slot, different prototype",
    "prototype slot, prototype epoch changed",
    "site holds 1 other shape",
    "site holds 2 other shapes",
    "site holds 3 other shapes",
    "site holds 4 other shapes",
];
#[cfg(debug_assertions)]
pub(crate) const MISS_FIRST: u8 = 0;
#[cfg(debug_assertions)]
pub(crate) const MISS_MEGA: u8 = 1;
#[cfg(debug_assertions)]
pub(crate) const MISS_GENERATION: u8 = 2;
#[cfg(debug_assertions)]
pub(crate) const MISS_PROTOTYPE_OWN_READ: u8 = 3;
#[cfg(debug_assertions)]
pub(crate) const MISS_PROTOTYPE_DIFFERS: u8 = 4;
#[cfg(debug_assertions)]
pub(crate) const MISS_PROTOTYPE_EPOCH: u8 = 5;
#[cfg(debug_assertions)]
pub(crate) const MISS_OTHER_SHAPES: u8 = 6;
pub const MISS_OUTCOMES: [&str; 7] = [
    "holder is not an ordinary object",
    "absent",
    "found on the object, now cached",
    "found on a prototype, now cached",
    "object in dictionary mode, not cacheable",
    "a prototype in dictionary mode, not cacheable",
    "found on a prototype without an epoch, not cacheable",
];
#[cfg(debug_assertions)]
pub(crate) const FOUND_NOT_OBJECT: u8 = 0;
#[cfg(debug_assertions)]
pub(crate) const FOUND_ABSENT: u8 = 1;
#[cfg(debug_assertions)]
pub(crate) const FOUND_CACHED_OWN: u8 = 2;
#[cfg(debug_assertions)]
pub(crate) const FOUND_CACHED_PROTOTYPE: u8 = 3;
#[cfg(debug_assertions)]
pub(crate) const FOUND_OWN_DICTIONARY: u8 = 4;
#[cfg(debug_assertions)]
pub(crate) const FOUND_PROTOTYPE_DICTIONARY: u8 = 5;
#[cfg(debug_assertions)]
pub(crate) const FOUND_NO_EPOCH: u8 = 6;

/// Why a named read the cache answered left the dispatcher's inline path.
pub const COLD_HITS: [&str; 4] = [
    "megamorphic site",
    "slot beyond the object's inline storage",
    "slot on a prototype",
    "other: a getter, a receiver that is not an ordinary object, or a stale generation",
];
#[cfg(debug_assertions)]
pub(crate) const COLD_MEGA: usize = 0;
#[cfg(debug_assertions)]
pub(crate) const COLD_OVERFLOW: usize = 1;
#[cfg(debug_assertions)]
pub(crate) const COLD_PROTOTYPE: usize = 2;
#[cfg(debug_assertions)]
pub(crate) const COLD_OTHER: usize = 3;

/// Inline-cache misses by reason and by site; development only.
#[cfg(debug_assertions)]
#[derive(Clone, Default)]
pub struct MissCensus {
    /// Misses by (site state, outcome).
    pub reasons: std::collections::BTreeMap<(u8, u8), u64>,
    /// Hits answered off the inline path, by `COLD_HITS` reason.
    pub cold_hits: [u64; 4],
    /// Misses by (function, site, key constant), with the reasons there.
    pub sites:
        std::collections::BTreeMap<(u32, u32, u32), std::collections::BTreeMap<(u8, u8), u64>>,
}

#[cfg(debug_assertions)]
impl Counts {
    pub(crate) fn note_cold_hit(&self, reason: usize) {
        self.misses.borrow_mut().cold_hits[reason] += 1;
    }
    pub(crate) fn note_miss(&self, func: u32, site: u32, key: u32, pre: u8, outcome: u8) {
        let mut census = self.misses.borrow_mut();
        *census.reasons.entry((pre, outcome)).or_default() += 1;
        *census
            .sites
            .entry((func, site, key))
            .or_default()
            .entry((pre, outcome))
            .or_default() += 1;
    }
}

/// Handle-table and page-table lookups by the opcode of the instruction that
/// made them, and how many of them repeat a lookup that instruction already
/// made. Lookups between instructions (a frame's setup, a return) belong to
/// the instruction before them; a native callback's instructions are their
/// own. A page lookup is keyed by the record's slot when it reads a record's
/// bytes and by the page alone otherwise.
#[cfg(debug_assertions)]
#[derive(Clone)]
pub struct LookupCensus {
    handles: core::cell::RefCell<Vec<u32>>,
    pages: core::cell::RefCell<Vec<u64>>,
    opcode: Cell<u8>,
    /// By opcode byte: handle lookups, repeats among them, page lookups,
    /// repeats among them.
    rows: core::cell::RefCell<Vec<[u64; 4]>>,
}

#[cfg(debug_assertions)]
impl Default for LookupCensus {
    fn default() -> Self {
        Self {
            handles: Default::default(),
            pages: Default::default(),
            opcode: Cell::new(0),
            rows: core::cell::RefCell::new(vec![[0; 4]; 256]),
        }
    }
}

#[cfg(debug_assertions)]
impl LookupCensus {
    /// An instruction with this opcode byte begins.
    pub(crate) fn begin(&self, opcode: u8) {
        self.opcode.set(opcode);
        self.handles.borrow_mut().clear();
        self.pages.borrow_mut().clear();
    }
    pub(crate) fn handle(&self, id: u32) {
        let repeat = Self::seen(&mut self.handles.borrow_mut(), id);
        let mut rows = self.rows.borrow_mut();
        let row = &mut rows[self.opcode.get() as usize];
        row[0] += 1;
        row[1] += u64::from(repeat);
    }
    pub(crate) fn page(&self, key: u64) {
        let repeat = Self::seen(&mut self.pages.borrow_mut(), key);
        let mut rows = self.rows.borrow_mut();
        let row = &mut rows[self.opcode.get() as usize];
        row[2] += 1;
        row[3] += u64::from(repeat);
    }
    fn seen<T: PartialEq>(list: &mut Vec<T>, key: T) -> bool {
        if list.contains(&key) {
            return true;
        }
        list.push(key);
        false
    }
    /// The opcode bytes that made a lookup, each with its four counts.
    pub fn rows(&self) -> Vec<(u8, [u64; 4])> {
        let rows = self.rows.borrow();
        (0..=255u8)
            .map(|op| (op, rows[op as usize]))
            .filter(|(_, row)| row[0] + row[2] > 0)
            .collect()
    }
    pub(crate) fn reset(&self) {
        self.rows.borrow_mut().fill([0; 4]);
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
        self.state.attributes.sites.borrow_mut().clear();
        self.state.heap.allocations.fill((0, 0));
        for n in &self.state.heap.lookups {
            n.set(0);
        }
        self.state.heap.census.reset();
    }

    /// Inline-cache misses since the last reset, by (site state, outcome),
    /// and by site as (function, site, key text, reasons), most misses first.
    #[allow(clippy::type_complexity)]
    pub fn cold_hits(&self) -> [u64; 4] {
        self.state.counts.misses.borrow().cold_hits
    }

    pub fn miss_census(
        &self,
    ) -> (
        Vec<((u8, u8), u64)>,
        Vec<(u32, u32, String, Vec<((u8, u8), u64)>)>,
    ) {
        let census = self.state.counts.misses.borrow();
        let constants = self.program_ref().ok().map(|p| &p.constants);
        let mut sites: Vec<_> = census
            .sites
            .iter()
            .map(|(&(func, site, key), reasons)| {
                let text = match constants.and_then(|c| c.get(key as usize)) {
                    Some(super::verify::Literal::String(s)) => String::from_utf8_lossy(s).into(),
                    _ => format!("#{key}"),
                };
                (
                    func,
                    site,
                    text,
                    reasons.iter().map(|(&k, &n)| (k, n)).collect::<Vec<_>>(),
                )
            })
            .collect();
        sites.sort_by_key(|(.., reasons)| {
            std::cmp::Reverse(reasons.iter().map(|(_, n)| n).sum::<u64>())
        });
        (
            census.reasons.iter().map(|(&k, &n)| (k, n)).collect(),
            sites,
        )
    }

    /// Attribute-table probes since the last reset by the source line that
    /// made them, most first.
    pub fn attribute_probe_sites(&self) -> Vec<(String, u64)> {
        let mut sites: Vec<_> = self
            .state
            .attributes
            .sites
            .borrow()
            .iter()
            .map(|(&(file, line), &n)| (format!("{file}:{line}"), n))
            .collect();
        sites.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
        sites
    }

    /// Lookups by opcode since the realm opened or the last reset.
    pub fn lookup_census(&self) -> Vec<(u8, [u64; 4])> {
        self.state.heap.census.rows()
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

impl super::Realm {
    /// Development only: sends ordinary objects' storage and prototype
    /// lookups and the matcher's string reads down their general paths, so a
    /// count law can be seen to refuse the work the direct paths skip.
    #[cfg(debug_assertions)]
    pub fn seed_slow_paths(&mut self) {
        self.seeded_slow_paths = true
    }

    /// Development only: makes every string a turn needs anew, as fuel
    /// schedule 5 does.
    #[cfg(debug_assertions)]
    pub fn seed_fresh_strings(&mut self) {
        self.seeded_fresh_strings = true
    }

    /// The charge the last collection left.
    #[cfg(debug_assertions)]
    pub fn charge_after_collection(&self) -> usize {
        self.surviving
    }

    /// Development only: sets the collector's threshold by doubling or
    /// halving it, as fuel schedule 5 does.
    #[cfg(debug_assertions)]
    pub fn seed_limit_threshold(&mut self) {
        self.seeded_limit_threshold = true
    }

    #[inline(always)]
    pub(crate) fn limit_threshold(&self) -> bool {
        #[cfg(debug_assertions)]
        return self.seeded_limit_threshold;
        #[cfg(not(debug_assertions))]
        false
    }

    /// Development only: rewrites a cell or a growing object as a new
    /// record, as fuel schedule 5 does.
    #[cfg(debug_assertions)]
    pub fn seed_rewrites(&mut self) {
        self.seeded_rewrites = true
    }

    #[inline(always)]
    pub(crate) fn rewrites(&self) -> bool {
        #[cfg(debug_assertions)]
        return self.seeded_rewrites;
        #[cfg(not(debug_assertions))]
        false
    }

    #[inline(always)]
    pub(crate) fn fresh_strings(&self) -> bool {
        #[cfg(debug_assertions)]
        return self.seeded_fresh_strings;
        #[cfg(not(debug_assertions))]
        false
    }

    #[inline(always)]
    pub(crate) fn slow_paths(&self) -> bool {
        #[cfg(debug_assertions)]
        return self.seeded_slow_paths;
        #[cfg(not(debug_assertions))]
        false
    }
}
