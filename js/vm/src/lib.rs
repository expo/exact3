#![deny(unsafe_code)]
//! Session-owned register VM (LLP 1189).
mod arena;
mod atoms;
mod bytecode;
mod call;
mod classes;
mod descriptors;
mod dispatch;
mod door;
pub use door::Providers;

/// Default allocation schedule (Schedule 10 — unchanged fuel, charge, and images).
pub const VARIANT_NONE: u8 = 0;
/// Opt-in variant V1 (next free schedule): single-shot final-shape `new` for leaf field-init constructors.
pub const VARIANT_FINAL_NEW: u8 = 1 << 0;
/// Opt-in variant V2 (next free schedule): single-allocation template/tail array literals.
pub const VARIANT_TEMPLATE_ARRAY: u8 = 1 << 1;
/// Opt-in variant V3 (next free schedule): in-place reuse of generator `K::Suspended` frame records.
pub const VARIANT_REUSE_SUSPENDED: u8 = 1 << 2;
/// Opt-in variant H1-arena (LLP 1189 §12.3 H1): flat bump arenas, 8B/word + 8B/handle charge, copying threshold & fuel, v22 images.
pub const VARIANT_H1_ARENA: u8 = 1 << 3;
/// Opt-in variant H1-batch (on top of `VARIANT_H1_ARENA`): chunk-window batched charge/limit check (one pointer compare).
pub const VARIANT_H1_BATCH_CHARGE: u8 = 1 << 4;
/// Opt-in variant G1 (LLP 1189 §12.3 G1): generator frames kept in place across suspension.
pub const VARIANT_G1_IN_PLACE: u8 = 1 << 5;
/// Prior-pass allocation variants combined (beside Schedule 10).
pub const VARIANT_SCHEDULE_11: u8 =
    VARIANT_FINAL_NEW | VARIANT_TEMPLATE_ARRAY | VARIANT_REUSE_SUSPENDED;
/// Every opt-in variant combined (next free schedule).
pub const VARIANT_ALL_OPT_IN: u8 = VARIANT_FINAL_NEW
    | VARIANT_TEMPLATE_ARRAY
    | VARIANT_REUSE_SUSPENDED
    | VARIANT_H1_ARENA
    | VARIANT_H1_BATCH_CHARGE
    | VARIANT_G1_IN_PLACE;
mod enumeration;
mod errors;
mod functions;
mod gc;
mod generators;
mod heap_arena;
mod host_shapes;
mod ic;
mod instance_checks;
mod keyed;
mod literals;
mod shape;
#[cfg(all(test, debug_assertions))]
mod span_tests;
pub use ic::IcStats;
mod array_generic;
mod arrays;
mod asynchronous;
mod conversions;
mod core_builtin;
mod heap;
mod heap_image;
mod heap_types;
mod liveness;
mod normalize;
mod object;
mod reduction;
mod regexp;
mod seam;
mod snapshot;
mod string;
mod typed;
mod typed_array_methods;
mod typed_statics;
mod typed_views;
mod value;
mod views;
pub use arrays::ElementKind;
pub use views::SeamStats;
mod collections;
mod counts;
pub use counts::Seed;
pub use counts::CALLS;
#[cfg(debug_assertions)]
pub use counts::{Breakdown, Counts};
#[cfg(debug_assertions)]
pub use shape::LongNameWork;
mod intl;
mod intrinsics;
mod iter;
mod iterator_helpers;
mod iterator_zip;
mod json;
mod legacy_strings;
mod promises;
mod properties;
mod strings;
mod suspension;
pub use exact_js_builtins_core::Operation as RegExpOperation;
pub use intl::{IntlClass, IntlContext, IntlMember, IntlPrimitive, IntlProvider, IntlState};
pub use normalize::{NormalizeForm, NormalizeMeter, NormalizeProvider};
pub use regexp::RegExpProvider;
pub use typed::{
    bigint_element_kind, BufferBounds, BufferView, BuiltinResult, TypedArrayProvider, TypedMember,
    SHARED_BUFFER_ID,
};
pub use typed_array_methods::TypedArrayMethod;
mod array_iteration;
mod array_mutation;
mod bigint;
mod bigint_provider;
mod date;
mod internal_methods;
mod module_namespace;
mod promise_any;
mod promise_keyed;
mod proxy;
mod raw;
pub use raw::Core;
mod set_operations;
mod verify;
mod vm;
mod wire;
mod work;
pub use bigint_provider::{BigIntMeter, BigIntOp, BigIntProvider};
use work::meter;

use exact_js_value::Shape;
use exact_js_vm_api::*;
use heap::{oom, Heap, Payload, Run};
pub use snapshot::Snapshot;
use std::{
    cell::Cell,
    collections::{BTreeMap, VecDeque},
    rc::Rc,
};
pub use value::{HandleKind, JsValue};
pub use verify::{verify_bytecode, verify_with_units, VerifiedBytecode};
use HandleKind as K;
use JsValue as V;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WeakKind {
    Map,
    Set,
    Ref,
    Registration,
    Cleanup,
}
#[derive(Clone, Copy)]
struct WeakRow {
    batch: u64,
    kind: WeakKind,
    owner: V,
    key: V,
    value: V,
}
#[derive(Clone, Copy)]
struct Job {
    callback: V,
    arg: V,
    target: V,
    reject: bool,
}
#[derive(Clone)]
struct State {
    typed: Option<&'static dyn TypedArrayProvider>,
    regexp: Option<&'static dyn RegExpProvider>,
    bigint: Option<&'static dyn BigIntProvider>,
    normalizer: Option<&'static dyn NormalizeProvider>,
    intl: Option<&'static dyn IntlProvider>,
    shapes: shape::Shapes,
    layouts: Vec<shape::ShapeId>,
    object_proto: V,
    function_proto: V,
    function_ctor: V,
    intrinsics: BTreeMap<u32, V>,
    private: BTreeMap<u32, V>,
    attributes: properties::AttributeTable,
    #[cfg(debug_assertions)]
    counts: counts::Counts,
    attr_bytes: usize,
    views: BTreeMap<u32, views::View>,
    view_bytes: usize,
    limits: Limits,
    inputs: SessionInputs,
    random: [u8; 32],
    random_position: u64,
    program: Option<VerifiedBytecode>,
    heap: Heap,
    globals: Vec<V>,
    shared: Vec<V>,
    strings: BTreeMap<u32, string::Index>,
    index_bytes: usize,
    weak: Vec<WeakRow>,
    pending: BTreeMap<RequestId, V>,
    calls: BTreeMap<CallId, (V, Shape)>,
    call_shapes: usize,
    next_request: u64,
    next_call: u64,
    threshold: u64,
    fuel: u64,
    /// Running exact sum of all non-heap `State::charge()` terms.
    tables_charge: usize,
}
/// A call's record, 32 bytes. Its registers are either the window `base..base +
/// registers` of the realm's register file, or (when `IN_PLACE_FRAME` is set)
/// the register tail (`words[4..]`) of `K::Suspended` handle `base` in place.
#[derive(Clone, Copy)]
struct Frame {
    closure: V,
    func: u32,
    pc: u32,
    base: u32,
    top: u32,
    /// The arguments passed, the receiver included, and in the top two bits
    /// whether the return delivers an iterator result (`ITERATOR_RESULT`) and
    /// whether the frame executes in place inside `K::Suspended` (`IN_PLACE_FRAME`).
    argc_flags: u32,
    dest: u32,
}
const ITERATOR_RESULT: u32 = 1 << 31;
const IN_PLACE_FRAME: u32 = 1 << 30;
const FRAME_FLAGS_MASK: u32 = ITERATOR_RESULT | IN_PLACE_FRAME;
impl Frame {
    pub(crate) const MAX_INDEX: usize = IN_PLACE_FRAME as usize;
    #[inline(always)]
    pub(crate) fn new_fast(
        func: u32,
        closure: V,
        base: u32,
        top: u32,
        argc: u32,
        dest: u32,
    ) -> Self {
        debug_assert!(base < IN_PLACE_FRAME && top < IN_PLACE_FRAME && argc < IN_PLACE_FRAME);
        Self {
            closure,
            func,
            pc: 0,
            base,
            top,
            argc_flags: argc,
            dest,
        }
    }
    #[inline(always)]
    pub(crate) fn new_in_place(
        func: u32,
        closure: V,
        capsule_id: u32,
        top: u32,
        argc: u32,
        dest: u32,
    ) -> Self {
        debug_assert!(capsule_id < IN_PLACE_FRAME && top < IN_PLACE_FRAME && argc < IN_PLACE_FRAME);
        Self {
            closure,
            func,
            pc: 0,
            base: capsule_id,
            top,
            argc_flags: argc | IN_PLACE_FRAME,
            dest,
        }
    }
    fn new(func: u32, closure: V, base: usize, top: usize, argc: usize, dest: u32) -> Run<Self> {
        let narrow = |n: usize| u32::try_from(n).ok().filter(|&n| n < IN_PLACE_FRAME);
        let (Some(base), Some(top), Some(argc)) = (narrow(base), narrow(top), narrow(argc)) else {
            return Err(heap::oom());
        };
        Ok(Self {
            closure,
            func,
            pc: 0,
            base,
            top,
            argc_flags: argc,
            dest,
        })
    }
    #[inline(always)]
    fn base(&self) -> usize {
        self.base as usize
    }
    #[inline(always)]
    fn in_place(&self) -> bool {
        self.argc_flags & IN_PLACE_FRAME != 0
    }
    #[inline(always)]
    fn capsule_id(&self) -> u32 {
        debug_assert!(self.in_place());
        self.base
    }
    #[inline(always)]
    fn argc(&self) -> usize {
        (self.argc_flags & !FRAME_FLAGS_MASK) as usize
    }
    #[inline(always)]
    fn iterator_result(&self) -> bool {
        self.argc_flags & ITERATOR_RESULT != 0
    }
    #[inline(always)]
    fn set_iterator_result(&mut self, on: bool) {
        self.argc_flags =
            (self.argc_flags & !ITERATOR_RESULT) | if on { ITERATOR_RESULT } else { 0 };
    }
}
/// A live frame's position and registers captured when a turn hits a fuel or
/// heap limit, for differential verification between cores.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CutFrame {
    pub func: u32,
    pub pc: u32,
    pub argc: usize,
    pub dest: u32,
    pub regs: Vec<u64>,
}

struct Construction {
    depth: usize,
    target: V,
    receiver: V,
}
pub struct Realm {
    _holder: Option<heap::Holder>,
    feedback: ic::Feedback,
    walks: atoms::Walks,
    instance_checks: instance_checks::Checks,
    keyed: keyed::Keyed,
    /// Reservations made so far, so a remembered answer can tell that the
    /// lookups it stands for made none.
    reservations: u64,
    /// The string each string constant of the program last evaluated to,
    /// by constant index, with the string generation it was made in. An
    /// entry of an earlier generation is empty: the generation advances at
    /// each collection, so no entry names a record the collector would
    /// free, and at each turn, so a realm continues as its fork or restored
    /// image of the boundary before does. Emptying it costs nothing per
    /// entry. The program's charge covers two words a constant.
    constant_strings: Vec<(V, u64)>,
    constant_strings_stale: bool,
    string_generation: u64,
    /// The strings `name_string` made in this string generation, by a
    /// fixed hash of their bytes; a hit is compared with the string's own
    /// bytes, so no key is copied. It holds at most `strings::NAMES`
    /// entries and uses at most 16 bytes per occupied handle.
    names: strings::Names,
    /// The shape of `{value, done}`, once a result has been made with it;
    /// a realm's shapes only grow.
    iterator_result_shape: Option<shape::ShapeId>,
    resolved_view: Cell<Option<typed::ResolvedView>>,
    seam_stats: SeamStats,
    host_parameter: usize,
    callback_depth: u32,
    /// Receivers of the `join` calls in progress; a nested one yields "".
    joining: Vec<u64>,
    #[cfg(debug_assertions)]
    dispatch_depth: u32,
    #[cfg(debug_assertions)]
    peak_dispatch_depth: u32,
    scratch: usize,
    state: State,
    generation: Generation,
    generations: Rc<Cell<u64>>,
    retired: bool,
    remaining: u64,
    task_budget: bool,
    limit_message: Option<String>,
    #[cfg(test)]
    block_debits: usize,
    /// A seeded implementation's debits: 1 charges as written, 0 removes every
    /// debit, so a cost check can be seen to refuse uncharged work.
    #[cfg(test)]
    debit_scale: u64,
    /// Leaves out Annex B's admitted built-ins, to measure what they cost
    /// an empty realm.
    #[cfg(test)]
    without_annex_b: bool,
    #[cfg(test)]
    enumeration_work: [usize; 3],
    #[cfg(debug_assertions)]
    peak: Option<counts::Breakdown>,
    /// Production sites sent down their general paths; development only.
    #[cfg(debug_assertions)]
    seeds: u128,
    /// Seeded defect state for `Seed::ShapeReusedAcrossClasses`; development only.
    #[cfg(debug_assertions)]
    seeded_class_shape: Option<shape::ShapeId>,
    /// The largest charge a collection has left; development only.
    #[cfg(debug_assertions)]
    surviving: usize,
    /// The charge the last collection left; development only.
    #[cfg(debug_assertions)]
    left: usize,
    #[cfg(test)]
    spread_words: [usize; 3],
    frames: Vec<Frame>,
    constructors: Vec<Construction>,
    resumptions: Vec<(usize, suspension::Resume)>,
    deliveries: Vec<(usize, suspension::Delivery)>,
    derived_fields: Vec<classes::DerivedFields>,
    pause: Option<(V, suspension::Pause)>,
    regs: Vec<V>,
    roots: Vec<V>,
    #[cfg(debug_assertions)]
    gc_stress: bool,
    #[cfg(debug_assertions)]
    work_reading: Cell<Option<work::Reading>>,
    #[cfg(debug_assertions)]
    intl_work: usize,
    /// Loop steps the unit counted since its last charge, and the most between two charges.
    #[cfg(debug_assertions)]
    intl_steps: (usize, usize),
    /// The core identities this realm has run, for coverage credit that
    /// comes from execution; development builds only.
    #[cfg(debug_assertions)]
    executed: std::collections::BTreeSet<u32>,
    thrown: Option<V>,
    throw_sites: Option<VecDeque<(V, u32, u32)>>,
    thrown_values: BTreeMap<u64, (ThrownHandle, V)>,
    kept: Vec<V>,
    jobs: VecDeque<Job>,
    posted: Vec<RequestId>,
    mark_stack: Vec<u32>,
    active: bool,
    launch_evaluation: bool,
    core: raw::Core,
    dispatch_loop: fn(&mut Realm, usize, &mut dyn Host) -> Run<V>,
    call_cache: Option<Box<[(V, u64, u32); 64]>>,
    ctor_cache: [classes::CtorEntry; 8],
    typeof_cache: [(V, u64); 8],
    /// Single-entry cache for `K::Generator` `"next"` prototype lookup:
    /// `(gen_proto, gen_proto_id, next_fn, walk_fuel)`. Cleared by `invalidate_prototypes()`.
    gen_next_cache: Option<(V, u32, V, u64)>,
    cut_trace: Option<Vec<CutFrame>>,
    /// Running exact sum of `Realm`'s auxiliary (non-stack, non-heap) charge terms.
    aux_charge: usize,
    /// Opt-in allocation schedule variant bitmask beside Schedule 10 (`0` = Schedule 10).
    alloc_variant: u8,
}
impl State {
    /// What a clone of this state holds besides its pages and large blocks.
    fn table_bytes(&self) -> usize {
        self.charge().saturating_sub(self.heap.committed)
    }
    fn compute_tables_charge(&self) -> usize {
        self.program
            .as_ref()
            .map_or(0, |p| p.0.feedback_charge())
            .saturating_add(usize::from(self.function_proto != V::NULL) * 16)
            .saturating_add(self.intrinsics.len() * 24)
            .saturating_add(self.attr_bytes)
            .saturating_add(self.view_bytes)
            .saturating_add(self.shapes.charge)
            .saturating_add(self.layouts.len().saturating_mul(4))
            .saturating_add(self.index_bytes)
            .saturating_add(
                self.globals
                    .len()
                    .saturating_add(self.shared.len())
                    .saturating_mul(8),
            )
            .saturating_add(self.weak.len().saturating_mul(40))
            .saturating_add(self.pending.len().saturating_mul(64))
            .saturating_add(self.calls.len().saturating_mul(96))
            .saturating_add(self.call_shapes)
            .saturating_add(
                self.inputs
                    .locale
                    .len()
                    .saturating_add(self.inputs.time_zone.len()),
            )
    }
    #[inline]
    pub(crate) fn sync_tables_charge(&mut self) {
        self.tables_charge = self.compute_tables_charge();
    }
    #[inline(always)]
    fn charge(&self) -> usize {
        debug_assert_eq!(self.tables_charge, self.compute_tables_charge());
        self.heap.charge().saturating_add(self.tables_charge)
    }
}
impl Realm {
    fn open(mut state: State, generations: Rc<Cell<u64>>) -> Result<Self, Refusal> {
        for c in 0..state.heap.live.len() {
            state.heap.reserve_sweep(c)
        }
        let generation = generations
            .get()
            .checked_add(1)
            .ok_or_else(|| Refusal::new("Generation", "generation exhausted"))?;
        generations.set(generation);
        let open_variant = if state.heap.arena_mode {
            VARIANT_H1_ARENA
                | if state.heap.batch_charge {
                    VARIANT_H1_BATCH_CHARGE
                } else {
                    0
                }
        } else {
            VARIANT_NONE
        };
        let reserve = gc::mark_reserve(state.limits.heap_bytes);
        Ok(Self {
            _holder: None,
            feedback: ic::Feedback::for_shapes(generation),
            walks: Default::default(),
            instance_checks: Default::default(),
            keyed: Default::default(),
            reservations: 0,
            constant_strings: state
                .program
                .as_ref()
                .map_or_else(Vec::new, |p| p.0.empty_string_cache()),
            constant_strings_stale: false,
            string_generation: 1,
            names: Default::default(),
            iterator_result_shape: None,
            resolved_view: Cell::new(None),
            seam_stats: Default::default(),
            host_parameter: 0,
            callback_depth: 0,
            joining: Vec::new(),
            #[cfg(debug_assertions)]
            dispatch_depth: 0,
            #[cfg(debug_assertions)]
            peak_dispatch_depth: 0,
            scratch: 0,
            remaining: state.limits.call_fuel,
            task_budget: false,
            limit_message: None,
            #[cfg(test)]
            block_debits: 0,
            #[cfg(test)]
            debit_scale: 1,
            #[cfg(test)]
            without_annex_b: false,
            #[cfg(test)]
            enumeration_work: [0; 3],
            #[cfg(debug_assertions)]
            peak: None,
            #[cfg(debug_assertions)]
            seeds: 0,
            #[cfg(debug_assertions)]
            seeded_class_shape: None,
            #[cfg(debug_assertions)]
            surviving: 0,
            #[cfg(debug_assertions)]
            left: 0,
            #[cfg(test)]
            spread_words: [0; 3],
            state,
            generations,
            generation: Generation(generation),
            retired: false,
            frames: vec![],
            constructors: vec![],
            resumptions: vec![],
            deliveries: vec![],
            derived_fields: vec![],
            pause: None,
            regs: vec![],
            roots: vec![],
            #[cfg(debug_assertions)]
            gc_stress: std::env::var_os("EXACT_JS_GC_STRESS").is_some(),
            #[cfg(debug_assertions)]
            work_reading: Cell::new(None),
            #[cfg(debug_assertions)]
            intl_work: 0,
            #[cfg(debug_assertions)]
            intl_steps: (0, 0),
            #[cfg(debug_assertions)]
            executed: Default::default(),
            thrown: None,
            throw_sites: None,
            thrown_values: BTreeMap::new(),
            kept: vec![],
            jobs: VecDeque::new(),
            posted: vec![],
            mark_stack: Vec::with_capacity(reserve),
            active: false,
            launch_evaluation: false,
            core: raw::Core::All,
            dispatch_loop: raw::dispatch_all,
            call_cache: None,
            ctor_cache: [classes::CtorEntry::EMPTY; 8],
            typeof_cache: [(V::HOLE, 0); 8],
            gen_next_cache: None,
            cut_trace: None,
            aux_charge: 0,
            alloc_variant: open_variant,
        })
    }
    #[inline(always)]
    pub(crate) fn frame_regs(&self, f: &Frame) -> &[V] {
        if f.in_place() {
            self.state.heap.suspended_regs(f.capsule_id())
        } else {
            &self.regs[f.base()..]
        }
    }
    #[inline(always)]
    pub(crate) fn frame_regs_mut(&mut self, f: &Frame) -> &mut [V] {
        if f.in_place() {
            self.state.heap.suspended_regs_mut(f.capsule_id())
        } else {
            &mut self.regs[f.base()..]
        }
    }
    #[inline(always)]
    pub(crate) fn active_regs(&self) -> &[V] {
        let f = *self.frames.last().unwrap();
        self.frame_regs(&f)
    }
    #[inline(always)]
    pub(crate) fn active_regs_mut(&mut self) -> &mut [V] {
        let f = *self.frames.last().unwrap();
        self.frame_regs_mut(&f)
    }
    #[inline(always)]
    pub(crate) fn top_reg(&self, idx: usize) -> V {
        self.active_regs()[idx]
    }
    #[inline(always)]
    pub(crate) fn set_top_reg(&mut self, idx: usize, value: V) {
        self.active_regs_mut()[idx] = value;
    }
    #[inline(always)]
    pub(crate) fn frame_reg_set(&mut self, f: &Frame, idx: usize, value: V) {
        self.frame_regs_mut(f)[idx] = value;
    }
    pub fn alloc_variant(&self) -> u8 {
        self.alloc_variant
    }
    pub fn set_alloc_variant(&mut self, variant: u8) {
        self.alloc_variant = variant;
        self.ctor_cache = [classes::CtorEntry::EMPTY; 8];
        self.state.heap.set_arena_mode(
            variant & VARIANT_H1_ARENA != 0,
            variant & VARIANT_H1_BATCH_CHARGE != 0,
        );
    }
    pub fn with_alloc_variant(mut self, variant: u8) -> Self {
        self.set_alloc_variant(variant);
        self
    }
    pub fn alloc_variant_from_name(name: &str) -> Option<u8> {
        let mut mask = 0u8;
        for part in name.split(',') {
            let bit = match part.trim() {
                "none" | "10" => VARIANT_NONE,
                "v1" | "new" => VARIANT_FINAL_NEW,
                "v2" | "array" => VARIANT_TEMPLATE_ARRAY,
                "v3" | "gen-reuse" => VARIANT_REUSE_SUSPENDED,
                "gen" => VARIANT_REUSE_SUSPENDED,
                "arena" | "h1-arena" => VARIANT_H1_ARENA,
                "batch" | "h1-batch" => VARIANT_H1_ARENA | VARIANT_H1_BATCH_CHARGE,
                "g1" | "gen-inplace" => VARIANT_G1_IN_PLACE,
                "all" | "11" => VARIANT_SCHEDULE_11,
                "all-opt" | "next" => VARIANT_ALL_OPT_IN,
                _ => return None,
            };
            mask |= bit;
        }
        Some(mask)
    }
    pub fn enable_cut_trace(&mut self) {
        self.cut_trace = Some(Vec::new());
    }
    pub fn cut_frames(&self) -> &[CutFrame] {
        self.cut_trace.as_deref().unwrap_or(&[])
    }
    #[cfg(debug_assertions)]
    pub fn set_gc_stress(&mut self, on: bool) {
        self.gc_stress = on;
    }
    pub fn core(&self) -> raw::Core {
        self.core
    }
    pub fn set_core(&mut self, core: raw::Core) {
        self.core = core;
        self.dispatch_loop = raw::dispatch_for(core);
    }
    pub fn with_core(mut self, core: raw::Core) -> Self {
        self.set_core(core);
        self
    }
    fn compute_aux_charge(&self) -> usize {
        8 * (self.kept.len() + self.posted.len())
            + 24 * self.constructors.len()
            + 16 * self.resumptions.len()
            + suspension::Delivery::BYTES * self.deliveries.len()
            + classes::DerivedFields::BYTES * self.derived_fields.len()
            + self.scratch
            + 48 * self.thrown_values.len()
            + 32 * self.jobs.len()
    }
    #[inline]
    pub(crate) fn sync_aux_charge(&mut self) {
        self.aux_charge = self.compute_aux_charge();
    }
    /// Maximum bytes available for `8 * regs.len() + 48 * frames.len()` before
    /// reaching `min(limits.heap_bytes, threshold)` (0 under GC stress or when
    /// already at/above the cap, sending callers to `ensure_roots`).
    #[inline(always)]
    pub(crate) fn frame_mem_budget(&self) -> usize {
        #[cfg(debug_assertions)]
        if self.gc_stress {
            return 0;
        }
        debug_assert_eq!(self.aux_charge, self.compute_aux_charge());
        let base = self
            .state
            .charge()
            .saturating_add((self.roots.len() << 3).saturating_add(self.aux_charge));
        let cap = self.charge_cap();
        cap.saturating_sub(base).min(usize::MAX - 1)
    }
    #[inline(always)]
    fn charged(&self) -> usize {
        debug_assert_eq!(self.aux_charge, self.compute_aux_charge());
        let stack = ((self.regs.len() + self.roots.len()) << 3) + 48 * self.frames.len();
        self.state
            .charge()
            .saturating_add(stack.saturating_add(self.aux_charge))
    }
    fn spend(&mut self, amount: u64) -> Run<()> {
        #[cfg(debug_assertions)]
        counts::bump(&self.state.counts.fuel_checks, 1);
        #[cfg(test)]
        let amount = amount * self.debit_scale;
        debit(&mut self.remaining, &mut self.state.fuel, amount)
    }
    fn ensure(&mut self, additional: impl Fn(&Self) -> usize) -> Run<()> {
        self.ensure_roots(&[], None, additional)
    }
    #[inline(always)]
    fn charge_cap(&self) -> usize {
        self.state
            .limits
            .heap_bytes
            .min(usize::try_from(self.state.threshold).unwrap_or(usize::MAX))
    }
    #[cold]
    #[inline(never)]
    fn ensure_collect_dyn(
        &mut self,
        extra: &[V],
        old: Option<V>,
        additional: &dyn Fn(&Self) -> usize,
    ) -> Run<()> {
        self.collect_roots(extra, old)?;
        let add = additional(self);
        #[cfg(debug_assertions)]
        let add = if self.seeded(counts::Seed::ChargeOneWordShort) {
            add.saturating_sub(8)
        } else {
            add
        };
        if self
            .charged()
            .checked_add(add)
            .is_none_or(|v| v > self.state.limits.heap_bytes)
        {
            return Err(oom());
        }
        Ok(())
    }
    #[inline(always)]
    fn ensure_fixed(&mut self, extra: &[V], bytes: usize) -> Run<()> {
        self.reservations = self.reservations.wrapping_add(1);
        #[cfg(debug_assertions)]
        if self.gc_stress {
            self.stress_collect(extra, None)?;
        }
        #[cfg(debug_assertions)]
        let add = if self.seeded(counts::Seed::ChargeOneWordShort) {
            bytes.saturating_sub(8)
        } else {
            bytes
        };
        #[cfg(not(debug_assertions))]
        let add = bytes;
        if self
            .charged()
            .checked_add(add)
            .is_none_or(|v| v > self.charge_cap())
        {
            return self.ensure_collect_dyn(extra, None, &|_| bytes);
        }
        Ok(())
    }
    #[inline(always)]
    fn ensure_record(&mut self, extra: &[V], old: Option<V>, bytes: usize) -> Run<()> {
        self.reservations = self.reservations.wrapping_add(1);
        #[cfg(debug_assertions)]
        if self.gc_stress {
            self.stress_collect(extra, old)?;
        }
        let add = self.state.heap.additional(bytes, false, old);
        #[cfg(debug_assertions)]
        let add = if self.seeded(counts::Seed::ChargeOneWordShort) {
            add.saturating_sub(8)
        } else {
            add
        };
        if self
            .charged()
            .checked_add(add)
            .is_none_or(|v| v > self.charge_cap())
        {
            return self
                .ensure_collect_dyn(extra, old, &|r| r.state.heap.additional(bytes, false, old));
        }
        Ok(())
    }
    #[inline(always)]
    fn ensure_fresh_class(&mut self, extra: &[V], c: usize) -> Run<()> {
        self.reservations = self.reservations.wrapping_add(1);
        #[cfg(debug_assertions)]
        if self.gc_stress {
            self.stress_collect(extra, None)?;
        }
        let add = self.state.heap.additional_fresh_class(c);
        #[cfg(debug_assertions)]
        let add = if self.seeded(counts::Seed::ChargeOneWordShort) {
            add.saturating_sub(8)
        } else {
            add
        };
        if self
            .charged()
            .checked_add(add)
            .is_none_or(|v| v > self.charge_cap())
        {
            return self
                .ensure_collect_dyn(extra, None, &|r| r.state.heap.additional_fresh_class(c));
        }
        Ok(())
    }
    fn ensure_roots(
        &mut self,
        extra: &[V],
        old: Option<V>,
        additional: impl Fn(&Self) -> usize,
    ) -> Run<()> {
        self.reservations = self.reservations.wrapping_add(1);
        #[cfg(debug_assertions)]
        if self.gc_stress {
            self.stress_collect(extra, old)?;
        }
        let add = additional(self);
        #[cfg(debug_assertions)]
        let add = if self.seeded(counts::Seed::ChargeOneWordShort) {
            add.saturating_sub(8)
        } else {
            add
        };
        if self
            .charged()
            .checked_add(add)
            .is_none_or(|v| v > self.charge_cap())
        {
            return self.ensure_collect_dyn(extra, old, &additional);
        }
        Ok(())
    }
    fn reserve(&mut self, n: usize) -> Run<()> {
        self.ensure_fixed(&[], n)
    }
    /// Charges `bytes` of native storage that stays live across script until
    /// `f` answers; nested scopes add to the outer charge.
    fn scratch_scope<T>(&mut self, bytes: usize, f: impl FnOnce(&mut Self) -> Run<T>) -> Run<T> {
        self.reserve(bytes)?;
        let base = self.scratch;
        self.scratch = base.checked_add(bytes).ok_or_else(oom)?;
        self.aux_charge = self.aux_charge.saturating_add(bytes);
        let result = f(self);
        self.aux_charge = self.aux_charge.saturating_sub(self.scratch - base);
        self.scratch = base;
        result
    }
    /// Raises the scratch charge of a growing buffer to `bytes` if it is
    /// below; `held` is what the buffer has already charged.
    fn scratch_grow(&mut self, held: &mut usize, bytes: usize) -> Run<()> {
        if let Some(growth) = bytes.checked_sub(*held).filter(|&n| n != 0) {
            self.reserve(growth)?;
            self.scratch = self.scratch.checked_add(growth).ok_or_else(oom)?;
            self.aux_charge = self.aux_charge.saturating_add(growth);
            *held = bytes;
        }
        Ok(())
    }
    #[inline(always)]
    fn ensure_arena_fresh(&mut self, extra: &[V], alloc_bytes: usize) -> Run<()> {
        self.reservations = self.reservations.wrapping_add(1);
        #[cfg(debug_assertions)]
        if self.gc_stress {
            self.stress_collect(extra, None)?;
        }
        let add = alloc_bytes.saturating_add(8);
        #[cfg(debug_assertions)]
        let add = if self.seeded(counts::Seed::ChargeOneWordShort) {
            add.saturating_sub(8)
        } else {
            add
        };
        if self
            .charged()
            .checked_add(add)
            .is_none_or(|v| v > self.charge_cap())
        {
            return self.ensure_collect_dyn(extra, None, &|_| alloc_bytes.saturating_add(8));
        }
        Ok(())
    }
    #[cold]
    #[inline(never)]
    fn record_arena_batch_slow(
        &mut self,
        kind: K,
        words: &[V],
        alloc_bytes: usize,
        c: usize,
        grow: bool,
    ) -> Run<V> {
        let add = alloc_bytes.saturating_add(8);
        if self
            .charged()
            .checked_add(add)
            .is_none_or(|v| v > self.charge_cap())
        {
            self.ensure_collect_dyn(words, None, &|_| add)?;
        }
        let rem_after = self
            .charge_cap()
            .saturating_sub(self.charged().saturating_add(add));
        let ptr = self
            .state
            .heap
            .word_arena
            .alloc_and_arm(alloc_bytes, rem_after / 2);
        self.state
            .heap
            .finish_arena_fresh_words(ptr, kind, words, c, grow)
    }
    #[inline]
    fn record_arena_fresh(&mut self, kind: K, words: &[V], c: usize) -> Run<V> {
        let grow = heap::is_growable_kind(kind);
        let alloc_bytes = if grow {
            heap::CLASSES[c]
        } else {
            words.len() * 8
        };
        if self.state.heap.batch_charge && alloc_bytes > 0 {
            #[cfg(debug_assertions)]
            let can_fast = !self.gc_stress
                && !self.seeded(counts::Seed::ChargeOneWordShort)
                && !self.seeded(counts::Seed::FieldBeforeCharge);
            #[cfg(not(debug_assertions))]
            let can_fast = true;
            if can_fast {
                self.reservations = self.reservations.wrapping_add(1);
                if let Some(ptr) = self.state.heap.word_arena.try_alloc_fast(alloc_bytes) {
                    return self
                        .state
                        .heap
                        .finish_arena_fresh_words(ptr, kind, words, c, grow);
                }
                return self.record_arena_batch_slow(kind, words, alloc_bytes, c, grow);
            }
        }
        self.ensure_arena_fresh(words, alloc_bytes)?;
        let ptr = self.state.heap.word_arena.alloc(alloc_bytes);
        self.state
            .heap
            .finish_arena_fresh_words(ptr, kind, words, c, grow)
    }
    #[cold]
    #[inline(never)]
    pub(crate) fn pack_object_undefined_arena_batch_slow(
        &mut self,
        shape: u32,
        nwords: usize,
        alloc_bytes: usize,
        c: usize,
    ) -> Run<V> {
        let add = alloc_bytes.saturating_add(8);
        if self
            .charged()
            .checked_add(add)
            .is_none_or(|v| v > self.charge_cap())
        {
            self.ensure_collect_dyn(&[], None, &|_| add)?;
        }
        let rem_after = self
            .charge_cap()
            .saturating_sub(self.charged().saturating_add(add));
        let ptr = self
            .state
            .heap
            .word_arena
            .alloc_and_arm(alloc_bytes, rem_after / 2);
        self.state
            .heap
            .finish_arena_fresh_object_undefined(ptr, shape, nwords, c)
    }
    #[inline]
    fn record(&mut self, kind: K, words: &[V], old: Option<V>) -> Run<V> {
        if old.is_none() && words.len() <= 512 {
            let c = heap::small_word_class(words.len());
            if self.state.heap.arena_mode {
                return self.record_arena_fresh(kind, words, c);
            }
            #[cfg(debug_assertions)]
            if matches!(kind, K::Object | K::Slots) && self.seeded(counts::Seed::FieldBeforeCharge)
            {
                let out = self.state.heap.put_fresh_words(kind, words, c)?;
                let keep = self.roots.len();
                self.roots.push(out);
                let res = self.ensure_fresh_class(words, c);
                self.roots.truncate(keep);
                res?;
                return Ok(out);
            }
            self.ensure_fresh_class(words, c)?;
            return self.state.heap.put_fresh_words(kind, words, c);
        }
        self.record_slow(kind, words, old)
    }
    #[cold]
    #[inline(never)]
    fn record_slow(&mut self, kind: K, words: &[V], old: Option<V>) -> Run<V> {
        if words.len() >= 4096 {
            self.spend((words.len() / 4096) as u64)?;
        }
        let bytes = words.len().checked_mul(8).ok_or_else(oom)?;
        let reserve_bytes =
            if self.state.heap.arena_mode && bytes <= 4096 && heap::is_growable_kind(kind) {
                heap::CLASSES[heap::class_of(bytes).unwrap()]
            } else {
                bytes
            };
        #[cfg(debug_assertions)]
        if matches!(kind, K::Object | K::Slots) && self.seeded(counts::Seed::FieldBeforeCharge) {
            let out = self.state.heap.put(kind, Payload::Words(words), old)?;
            let keep = self.roots.len();
            self.roots.push(out);
            let res = self.ensure_record(words, old, reserve_bytes);
            self.roots.truncate(keep);
            res?;
            return Ok(out);
        }
        self.ensure_record(words, old, reserve_bytes)?;
        self.state.heap.put(kind, Payload::Words(words), old)
    }
    fn record_roots(&mut self, kind: K, start: usize, old: Option<V>) -> Run<V> {
        let len = (self.roots.len() - start) * 8;
        let reserve_bytes =
            if self.state.heap.arena_mode && len <= 4096 && heap::is_growable_kind(kind) {
                heap::CLASSES[heap::class_of(len).unwrap()]
            } else {
                len
            };
        self.ensure_record(&[], old, reserve_bytes)?;
        self.state
            .heap
            .put(kind, Payload::Words(&self.roots[start..]), old)
    }
    fn append_words(&mut self, v: V, holes: usize, tail: &[V]) -> Run<()> {
        let (old, capacity) = self.state.heap.len_and_capacity(v)?;
        let added = holes.checked_add(tail.len()).ok_or_else(oom)?;
        let len = added
            .checked_mul(8)
            .and_then(|n| n.checked_add(old))
            .filter(|&len| u32::try_from(len).is_ok())
            .ok_or_else(oom)?;
        self.pay_work(added)?;
        if len <= capacity {
            return self.state.heap.extend_words(v, holes, tail);
        }
        let room = if len > heap::CLASSES[heap::CLASSES.len() - 1] {
            len.checked_next_power_of_two().ok_or_else(oom)?
        } else {
            len
        };
        let physical = if room > len {
            room.checked_add(heap::SPARE_HEADER)
                .filter(|&bytes| u32::try_from(bytes).is_ok())
                .ok_or_else(oom)?
        } else {
            room
        };
        let reserve_physical = if self.state.heap.arena_mode && physical <= 4096 {
            heap::CLASSES[heap::class_of(physical).unwrap()]
        } else {
            physical
        };
        self.ensure_roots(tail, Some(v), |r| {
            let scratch = if room > len {
                len.saturating_add(physical)
            } else {
                len
            };
            scratch.saturating_add(r.state.heap.additional(reserve_physical, false, Some(v)))
        })?;
        self.pay_work(old / 8)?;
        self.pay_work(physical / 8)?;
        if room > len {
            self.pay_work(physical / 8)?;
        }
        let total_words = len / 8;
        let old_words = old / 8;
        let kind = self.state.heap.get(v)?.kind;
        if total_words <= 64 && room == len {
            let mut words = [V::HOLE; 64];
            {
                let bytes = self.state.heap.bytes(v)?;
                for (dst, chunk) in words[..old_words].iter_mut().zip(bytes.chunks_exact(8)) {
                    *dst = V::word(u64::from_le_bytes(chunk.try_into().unwrap()));
                }
            }
            words[old_words + holes..total_words].copy_from_slice(tail);
            self.state
                .heap
                .put(kind, Payload::Words(&words[..total_words]), Some(v))?;
            return Ok(());
        }
        let mut words = Vec::with_capacity(total_words);
        words.extend(self.state.heap.words(v)?);
        words.resize(old_words + holes, V::HOLE);
        words.extend_from_slice(tail);
        let payload = if room > len {
            Payload::SpareWords(&words, room)
        } else {
            Payload::Words(&words)
        };
        self.state.heap.put(kind, payload, Some(v))?;
        Ok(())
    }
    fn buffer(&mut self, bytes: HostBuffer, host_backing: bool) -> Run<V> {
        self.ensure(|r| r.state.heap.additional(bytes.len(), true, None))?;
        let v = self
            .state
            .heap
            .put(K::ArrayBuffer, Payload::Buffer(bytes), None)?;
        self.state.heap.entry_mut(v)?.set_host_backing(host_backing);
        Ok(v)
    }
    fn plan_text(&mut self, v: &exact_plan::Value) -> Run<V> {
        self.make_text(v.text().as_bytes(), Some(v))
    }
    fn text(&mut self, bytes: &[u8]) -> Run<V> {
        self.make_text(bytes, None)
    }
    fn text_ascii(&mut self, bytes: &[u8]) -> Run<V> {
        debug_assert!(bytes.is_ascii());
        self.spend(bytes.len() as u64)?;
        self.ensure_record(&[], None, bytes.len())?;
        if bytes.len() >= (1 << 31) {
            return Err(wire::invalid("string too long").into());
        }
        let charge = 64usize;
        self.ensure(|r| {
            r.state
                .heap
                .additional(bytes.len(), false, None)
                .saturating_add(charge)
        })?;
        let idx = string::Index {
            len: bytes.len() as u32,
            offsets: Vec::new(),
        };
        let v = self
            .state
            .heap
            .put(K::String, Payload::Bytes(bytes), None)?;
        self.state.strings.insert(v.reference().unwrap().1, idx);
        self.state.index_bytes += charge;
        self.state.tables_charge += charge;
        Ok(v)
    }
    fn make_text(&mut self, bytes: &[u8], plan: Option<&exact_plan::Value>) -> Run<V> {
        self.spend(bytes.len() as u64)?;
        self.ensure(|r| r.state.heap.additional(bytes.len(), plan.is_some(), None))?;
        let count = string::Index::measure(bytes)?;
        let charge = count
            .checked_mul(4)
            .and_then(|n| n.checked_add(64))
            .ok_or_else(oom)?;
        self.ensure(|r| {
            r.state
                .heap
                .additional(bytes.len(), plan.is_some(), None)
                .saturating_add(charge)
        })?;
        let idx = string::Index::build(bytes, count)?;
        let v = self.state.heap.put(
            K::String,
            plan.map_or(Payload::Bytes(bytes), |v| {
                Payload::PlanText(v.to_shared_str().unwrap())
            }),
            None,
        )?;
        self.state.strings.insert(v.reference().unwrap().1, idx);
        self.state.index_bytes += charge;
        self.state.tables_charge += charge;
        Ok(v)
    }
    fn word(&self, v: V, k: K, i: usize) -> Run<V> {
        #[cfg(debug_assertions)]
        if self.seeded(counts::Seed::RecordWord) {
            self.kind(v, k)?;
            return self
                .state
                .heap
                .words(v)?
                .nth(i)
                .ok_or_else(heap::type_error);
        }
        self.state.heap.word_at_kind(v, k, i)
    }
    fn kind_matches(&self, v: V, k: K) -> bool {
        v.handle_id(k)
            .is_some_and(|id| self.state.heap.entry_for(id, k).is_some())
    }
    fn kind(&self, v: V, k: K) -> Run<()> {
        if self.kind_matches(v, k) {
            Ok(())
        } else {
            Err(heap::type_error())
        }
    }
    fn root(&mut self, v: V) -> Run<()> {
        self.ensure_fixed(&[v], 8)?;
        self.roots.push(v);
        Ok(())
    }
    fn root_all(&mut self, values: &[V]) -> Run<()> {
        let bytes = values.len().checked_mul(8).ok_or_else(oom)?;
        self.ensure_fixed(values, bytes)?;
        self.roots.extend_from_slice(values);
        Ok(())
    }
    fn available(&self) -> Run<()> {
        if self.retired {
            Err(Refusal::new("Retired", "start a fresh realm").into())
        } else {
            Ok(())
        }
    }
    #[cold]
    #[inline(never)]
    fn capture_cut_trace<T>(&mut self, result: &Run<T>) {
        let Some(trace) = &mut self.cut_trace else {
            return;
        };
        trace.clear();
        if !matches!(result, Err(Failure::Limit(_))) {
            return;
        }
        let program = self.state.program.as_ref().map(|p| &p.0);
        for &f in &self.frames {
            let slice = if f.in_place() {
                self.state.heap.suspended_regs(f.capsule_id())
            } else {
                &self.regs[f.base()..]
            };
            let count = program.map_or(slice.len(), |p| {
                let body = &p.functions[f.func as usize];
                let saved = if body.preserve_args { f.argc() } else { 0 };
                (body.registers as usize + saved).min(slice.len())
            });
            let regs = slice[..count].iter().map(|v| v.bits()).collect();
            trace.push(CutFrame {
                func: f.func,
                pc: f.pc,
                argc: f.argc(),
                dest: f.dest,
                regs,
            });
        }
    }
    fn finish<T>(&mut self, result: Run<T>) -> Run<T> {
        if self.cut_trace.is_some() {
            self.capture_cut_trace(&result);
        }
        if let Err(Failure::Limit(kind)) = &result {
            self.limit_message = Some(self.describe_limit(*kind));
            self.retired = true;
            let id = self.generations.get().saturating_add(1);
            self.generations.set(id);
            self.generation = Generation(id);
            self.state.pending.clear();
            self.state.calls.clear();
            self.state.call_shapes = 0;
            self.state.sync_tables_charge();
        }
        if self.retired {
            self.thrown_values.clear();
        }
        self.frames = Vec::new();
        self.constructors = Vec::new();
        self.resumptions = Vec::new();
        self.deliveries = Vec::new();
        self.derived_fields = Vec::new();
        self.pause = None;
        self.regs = Vec::new();
        self.roots = Vec::new();
        self.kept = Vec::new();
        self.jobs = VecDeque::new();
        self.sync_aux_charge();
        self.active = false;
        self.thrown = None;
        result
    }
}

fn debit(remaining: &mut u64, spent: &mut u64, amount: u64) -> Run<()> {
    let used = amount.min(*remaining);
    *remaining -= used;
    *spent = spent.saturating_add(used);
    if used == amount {
        Ok(())
    } else {
        Err(Failure::Limit(LimitKind::Fuel))
    }
}

#[cfg(test)]
mod admission_tests;
#[cfg(test)]
mod annex_b_tests;
#[cfg(test)]
mod cap_tests;
#[cfg(test)]
mod frame_tests;
#[cfg(test)]
mod hardening_tests;
#[cfg(test)]
mod holder_tests;
#[cfg(test)]
mod literal_tests;
#[cfg(test)]
mod relocation_tests;
#[cfg(test)]
mod scratch_tests;
#[cfg(all(test, debug_assertions))]
mod suspension_tests;
#[cfg(test)]
mod thrown_tests;
