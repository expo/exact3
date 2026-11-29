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
    /// Instructions the dispatcher sent down the general path, by opcode.
    pub general: Vec<Cell<u64>>,
    pub calls: [Cell<u64>; 7],
    pub frames: Cell<u64>,
    /// Argument vectors allocated by ordinary calls and compiler helpers looked up by name.
    pub argument_vectors: Cell<u64>,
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
}

#[cfg(debug_assertions)]
impl Default for Counts {
    fn default() -> Self {
        Self {
            ops: vec![Cell::new(0); 256],
            reductions: Cell::new(0),
            inline_reads: Cell::new(0),
            general: vec![Cell::new(0); 256],
            calls: Default::default(),
            frames: Cell::new(0),
            argument_vectors: Cell::new(0),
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
#[derive(Clone, Default)]
pub struct Profile {
    pub func_insns: Vec<u64>,
    pub func_general: Vec<u64>,
    pub func_calls: Vec<u64>,
    pub helpers: std::collections::BTreeMap<u32, u64>,
    pub pairs: std::collections::BTreeMap<(u8, u8), u64>,
    pub general_sites: std::collections::BTreeMap<(u32, u32, u8), u64>,
    pub prev_op: Option<u8>,
}

#[cfg(debug_assertions)]
impl Realm {
    pub fn enable_profile(&mut self) {
        let n = self
            .state
            .program
            .as_ref()
            .map_or(0, |p| p.0.functions.len());
        self.profile = Some(Profile {
            func_insns: vec![0; n],
            func_general: vec![0; n],
            func_calls: vec![0; n],
            ..Profile::default()
        });
    }

    pub fn dump_profile(&self) -> String {
        use exact_js_vm_api::bytecode::Op;
        use std::fmt::Write;
        let Some(prof) = &self.profile else {
            return String::new();
        };
        let Some(program) = self.state.program.as_ref() else {
            return String::new();
        };
        let p = &program.0;
        let mut out = String::new();
        let mut funcs: Vec<(u64, usize)> = prof
            .func_insns
            .iter()
            .enumerate()
            .filter(|(_, &n)| n > 0)
            .map(|(i, &n)| (n, i))
            .collect();
        funcs.sort_by(|a, b| b.0.cmp(&a.0));
        let _ = writeln!(out, "=== TOP 35 FUNCTIONS BY INSTRUCTIONS ===");
        for &(insns, fi) in funcs.iter().take(35) {
            let body = &p.functions[fi];
            let mut strs = Vec::new();
            for word in &body.code {
                let inst = body.unpack(*word);
                for (oi, &kind) in inst.op.operands().iter().enumerate() {
                    if matches!(
                        kind,
                        exact_js_vm_api::bytecode::Operand::Key
                            | exact_js_vm_api::bytecode::Operand::Const
                    ) {
                        if let Some(crate::verify::Literal::String(b)) =
                            p.constants.get(inst.args[oi] as usize)
                        {
                            let s = String::from_utf8_lossy(b);
                            let s = s.replace('\0', "\\0").replace('\n', " ");
                            let short: String = s.chars().take(28).collect();
                            if !strs.contains(&short) && strs.len() < 8 {
                                strs.push(short);
                            }
                        }
                    }
                }
            }
            let _ = writeln!(
                out,
                "f{fi:4} insns={insns:9} gen={:8} calls={:7} len={:4} regs={:3} cap={:2} handlers={} strs={:?}",
                prof.func_general[fi],
                prof.func_calls[fi],
                body.code.len(),
                body.registers,
                body.captures,
                body.handlers.len(),
                strs
            );
        }
        let mut helpers: Vec<(u64, u32)> = prof.helpers.iter().map(|(&k, &v)| (v, k)).collect();
        helpers.sort_by(|a, b| b.0.cmp(&a.0));
        let _ = writeln!(out, "\n=== TOP 30 CORE HELPERS ===");
        for &(n, k) in helpers.iter().take(30) {
            let name = match p.constants.get(k as usize) {
                Some(crate::verify::Literal::String(b)) => {
                    String::from_utf8_lossy(b).replace('\0', "\\0")
                }
                _ => format!("#{k}"),
            };
            let _ = writeln!(out, "{n:9}  {name}");
        }
        let mut pairs: Vec<(u64, (u8, u8))> = prof.pairs.iter().map(|(&k, &v)| (v, k)).collect();
        pairs.sort_by(|a, b| b.0.cmp(&a.0));
        let _ = writeln!(out, "\n=== TOP 35 INSTRUCTION PAIRS ===");
        for &(n, (a, b)) in pairs.iter().take(35) {
            let na = Op::decode(a).map_or(format!("op{a}"), |o| format!("{o:?}"));
            let nb = Op::decode(b).map_or(format!("op{b}"), |o| format!("{o:?}"));
            let _ = writeln!(out, "{n:9}  {na} -> {nb}");
        }
        let mut sites: Vec<(u64, (u32, u32, u8))> =
            prof.general_sites.iter().map(|(&k, &v)| (v, k)).collect();
        sites.sort_by(|a, b| b.0.cmp(&a.0));
        let _ = writeln!(out, "\n=== TOP 40 GENERAL-PATH SITES ===");
        for &(n, (fi, pc, op)) in sites.iter().take(40) {
            let name = Op::decode(op).map_or(format!("op{op}"), |o| format!("{o:?}"));
            let body = &p.functions[fi as usize];
            let inst = body.unpack(body.code[pc as usize]);
            let extra = match inst.op {
                Op::GetProp => match p.constants.get(inst.args[2] as usize) {
                    Some(crate::verify::Literal::String(b)) => {
                        format!(" key={:?}", String::from_utf8_lossy(b))
                    }
                    _ => String::new(),
                },
                Op::SetProp => match p.constants.get(inst.args[1] as usize) {
                    Some(crate::verify::Literal::String(b)) => {
                        format!(" key={:?}", String::from_utf8_lossy(b))
                    }
                    _ => String::new(),
                },
                Op::NewClosure => format!(" fn=f{} cap={}", inst.args[1], inst.args[3]),
                Op::NewObject => {
                    let keys: Vec<_> = p.shapes[inst.args[1] as usize]
                        .iter()
                        .filter_map(|&k| match p.constants.get(k as usize) {
                            Some(crate::verify::Literal::String(b)) => {
                                Some(String::from_utf8_lossy(b).into_owned())
                            }
                            _ => None,
                        })
                        .collect();
                    format!(" shape={} keys={:?}", inst.args[1], keys)
                }
                _ => format!(" args={:?}", &inst.args[..inst.op.operands().len()]),
            };
            let _ = writeln!(out, "{n:9}  f{fi:4}@{pc:4} {name}{extra}");
        }
        out
    }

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
}

impl super::Realm {
    /// Development only: sends `site` down its general path.
    #[cfg(debug_assertions)]
    pub fn seed(&mut self, site: Seed) {
        self.seeds |= 1 << site as u64
    }

    #[inline(always)]
    pub(crate) fn seeded(&self, site: Seed) -> bool {
        #[cfg(debug_assertions)]
        return self.seeds & (1 << site as u64) != 0;
        #[cfg(not(debug_assertions))]
        {
            let _ = site;
            false
        }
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
