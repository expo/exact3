#![deny(unsafe_code)]
//! Session-owned register VM (LLP 1189).

/// What a realm charges, with `$state` its state and `$regs` registers in
/// use: `Realm::charged`, and the run loop's, which holds the registers
/// and the state's fields while it asks.
macro_rules! charged {
    ($realm:ident, $state:expr, $regs:expr) => {
        $state.charge().saturating_add(
            8 * ($regs + $realm.roots.len() + $realm.kept.len() + $realm.posted.len())
                + 48 * $realm.frames.len()
                + 24 * $realm.constructors.len()
                + 16 * $realm.resumptions.len()
                + suspension::Delivery::BYTES * $realm.deliveries.len()
                + 8 * $realm.delegating.len()
                + classes::DerivedFields::BYTES * $realm.derived_fields.len()
                + $realm.scratch
                + 48 * $realm.thrown_values.len()
                + 32 * $realm.jobs.len(),
        )
    };
}

mod atoms;
mod bytecode;
mod call;
mod classes;
mod descriptors;
mod dispatch;
mod door;
pub use door::Providers;
mod enumeration;
mod errors;
mod functions;
mod gc;
mod generators;
mod host_shapes;
mod ic;
mod image_graphs;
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
mod liveness;
mod normalize;
mod object;
mod reduction;
mod regexp;
mod seam;
mod snapshot;
mod string;
mod structured_clone;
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
pub use structured_clone::{CloneBuffer, CloneContext, CloneKind, CloneMark, CloneProvider};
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
mod set_operations;
mod verify;
mod vm;
mod window;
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
    cloner: Option<&'static dyn CloneProvider>,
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
}
/// A call's record, 32 bytes. Its registers are the window `base..base +
/// registers` of the realm's one register file; its return truncates the
/// file to `top`, the file's length before the call.
struct Frame {
    closure: V,
    func: u32,
    pc: u32,
    base: u32,
    /// Register stack length to restore on return, with the high bit set on
    /// a forwarding frame which returns its inner call directly.
    top: u32,
    /// Argument count including the receiver; the high bit requests an iterator result.
    argc_flags: u32,
    dest: u32,
}
const ITERATOR_RESULT: u32 = 1 << 31;
const FORWARD_RETURN: u32 = 1 << 31;
impl Frame {
    fn new(func: u32, closure: V, base: usize, top: usize, argc: usize, dest: u32) -> Run<Self> {
        let narrow = |n: usize| u32::try_from(n).ok().filter(|&n| n < FORWARD_RETURN);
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
    fn base(&self) -> usize {
        self.base as usize
    }
    fn upval_base(&self) -> Option<usize> {
        self.closure.as_number().map(|n| n as usize)
    }
    fn argc(&self) -> usize {
        (self.argc_flags & !ITERATOR_RESULT) as usize
    }
    fn iterator_result(&self) -> bool {
        self.argc_flags & ITERATOR_RESULT != 0
    }
    fn set_iterator_result(&mut self, on: bool) {
        self.argc_flags =
            (self.argc_flags & !ITERATOR_RESULT) | if on { ITERATOR_RESULT } else { 0 };
    }
    fn forward_return(&self) -> bool {
        self.top & FORWARD_RETURN != 0
    }
    fn top(&self) -> usize {
        (self.top & !FORWARD_RETURN) as usize
    }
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
    prototype_reads: instance_checks::PrototypeReads,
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
    /// Dispatches every fused word as its first instruction alone, so a
    /// test can hold the fused run to the instructions' own.
    #[cfg(test)]
    unfused: bool,
    /// A seeded dispatcher's fused words take fuel for their first
    /// instruction alone, so the check can be seen to refuse it.
    #[cfg(test)]
    fused_unpaid: bool,
    /// A seeded dispatcher's fused copy stopped by the fuel makes its
    /// second copy anyway, so the check can be seen to refuse it.
    #[cfg(test)]
    fused_late_copy: bool,
    /// Leaves every string comparison and `typeof` to the general path, the
    /// run loop's string steps' reference.
    #[cfg(test)]
    string_steps_off: bool,
    /// Seeds a string step: 1 takes no fuel, 2 inverts an equality, 3
    /// names no type, 4 compares before checking its surcharge.
    #[cfg(test)]
    string_seed: u8,
    /// The general path of the run loop, the differential's reference:
    /// every run completes one instruction, no fused word, string step or
    /// remembered read completes in the loop.
    #[cfg(test)]
    general_loop: bool,
    /// At a limit, each frame's function and index and the registers, as
    /// they stood before `finish` cleared them.
    #[cfg(test)]
    cut: Option<(Vec<(u32, u32)>, Vec<u64>)>,
    /// The charge each reservation asked for, and again after the
    /// collection it made.
    #[cfg(test)]
    asked: Vec<usize>,
    /// The collections run, and whether any filled its mark stack, which
    /// the mark reserve the heap limit sets bounds.
    #[cfg(test)]
    collections: std::cell::Cell<(u32, bool)>,
    /// Seeds the run loop's side of its differential: 1 calls a proxy's
    /// `has` trap twice when a computed `in` misses past the receiver, 2
    /// drops the key's root from a remembered add of a symbol, 3 marks with
    /// the mark reserve of a heap limit 256 bytes lower, 4 counts one
    /// argument more, 5 reads each capture of a callback run from its
    /// caller's registers from the register after its own, 6 prices a
    /// remembered `prototype` read by the lifetime counter's difference.
    #[cfg(test)]
    loop_seed: u8,
    /// A seeded defect of the paid blocks (`dispatch::Paid`): 1 runs a block
    /// the fuel left cannot pay for and charges it where it ends, 2 lands a
    /// jump one word past its target, 3 gives back only its own unit where
    /// a word inside a block leaves, 4 keeps the units of a caller's block
    /// after a call, 5 charges nothing for the block a return lands in, 6
    /// and 7 take no surcharge for a read and for a store, 8 asks a call's
    /// charge as the sum stood before its frame.
    #[cfg(test)]
    word_seed: u8,
    /// A seeded defect of the register window or the value word: 1 clears a
    /// lent window one register short (the callee's first local keeps the
    /// caller's value), 2 has a callee write the register
    /// below its window, 3 leaves a returned value out of its caller's
    /// register, 4 reads an integer's tag as a boolean's where a jump tests
    /// its register, 5 leaves a lent window's values in the caller's
    /// registers after the return.
    #[cfg(test)]
    window_seed: u8,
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
    /// Generators suspended at delegation points for running frames, the
    /// one suspended last at the end: each stands for the frame the generic
    /// `yield*` route would keep, so the frame limit counts it, and the
    /// last is the one a completing frame resumes (fuel schedule 11).
    delegating: Vec<V>,
    derived_fields: Vec<classes::DerivedFields>,
    pause: Option<(V, suspension::Pause)>,
    regs: Vec<V>,
    roots: Vec<V>,
    /// What a constructor dispatch reached through bound functions and
    /// derived classes (the class to construct, the new target and the
    /// bound arguments), held while the new target's `prototype` is read:
    /// a getter or a proxy trap there may unlink the chain they hang from.
    /// Their words are those the bound arguments reserved, so holding them
    /// is no charge.
    constructing: Vec<V>,
    /// Reservations collect first (`collect_at_every_allocation`): each,
    /// or one in every `stress_period`.
    gc_stress: bool,
    stress_period: u64,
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
}
impl State {
    /// What a clone of this state holds besides its pages and large blocks.
    fn table_bytes(&self) -> usize {
        self.charge().saturating_sub(self.heap.committed)
    }
    fn charge(&self) -> usize {
        self.heap
            .charge()
            .saturating_add(self.program.as_ref().map_or(0, |p| p.0.feedback_charge()))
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
        let reserve = gc::mark_reserve(state.limits.heap_bytes);
        Ok(Self {
            _holder: None,
            feedback: ic::Feedback::for_shapes(generation),
            walks: Default::default(),
            instance_checks: Default::default(),
            prototype_reads: Default::default(),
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
            unfused: false,
            #[cfg(test)]
            fused_unpaid: false,
            #[cfg(test)]
            fused_late_copy: false,
            #[cfg(test)]
            string_steps_off: false,
            #[cfg(test)]
            string_seed: 0,
            #[cfg(test)]
            general_loop: false,
            #[cfg(test)]
            cut: None,
            #[cfg(test)]
            asked: Vec::new(),
            #[cfg(test)]
            collections: Default::default(),
            #[cfg(test)]
            loop_seed: 0,
            #[cfg(test)]
            word_seed: 0,
            #[cfg(test)]
            window_seed: 0,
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
            delegating: vec![],
            derived_fields: vec![],
            pause: None,
            regs: vec![],
            roots: vec![],
            constructing: vec![],
            gc_stress: cfg!(debug_assertions) && std::env::var_os("EXACT_JS_GC_STRESS").is_some(),
            stress_period: 1,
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
        })
    }
    fn charged(&self) -> usize {
        charged!(self, self.state, self.regs.len())
    }
    /// Whether a realm seeded to walk every computed key, the reference of
    /// the keyed and run-loop differentials, tests and stores a key by the
    /// general property path rather than by the keyed helpers.
    #[inline(always)]
    fn reference_path(&self) -> bool {
        self.seeded(counts::Seed::KeyedWalk)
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
    fn ensure_roots(
        &mut self,
        extra: &[V],
        old: Option<V>,
        additional: impl Fn(&Self) -> usize,
    ) -> Run<()> {
        self.reservations = self.reservations.wrapping_add(1);
        if self.gc_stress && self.reservations % self.stress_period == 0 {
            self.stress_collect(extra, old)?;
        }
        let wanted = |r: &Self| r.charged().checked_add(additional(r));
        #[cfg(test)]
        {
            let asked = wanted(self).unwrap_or(usize::MAX);
            self.asked.push(asked);
        }
        if wanted(self)
            .is_none_or(|v| v > self.state.limits.heap_bytes || v as u64 > self.state.threshold)
        {
            self.collect_roots(extra, old)?;
            #[cfg(test)]
            {
                let asked = wanted(self).unwrap_or(usize::MAX);
                self.asked.push(asked);
            }
            if wanted(self).is_none_or(|v| v > self.state.limits.heap_bytes) {
                return Err(oom());
            }
        }
        Ok(())
    }
    fn reserve(&mut self, n: usize) -> Run<()> {
        self.ensure(|_| n)
    }
    /// Charges `bytes` of native storage that stays live across script until
    /// `f` answers; nested scopes add to the outer charge.
    fn scratch_scope<T>(&mut self, bytes: usize, f: impl FnOnce(&mut Self) -> Run<T>) -> Run<T> {
        self.reserve(bytes)?;
        let base = self.scratch;
        self.scratch = base.checked_add(bytes).ok_or_else(oom)?;
        let result = f(self);
        self.scratch = base;
        result
    }
    /// Raises the scratch charge of a growing buffer to `bytes` if it is
    /// below; `held` is what the buffer has already charged.
    fn scratch_grow(&mut self, held: &mut usize, bytes: usize) -> Run<()> {
        if let Some(growth) = bytes.checked_sub(*held).filter(|&n| n != 0) {
            self.reserve(growth)?;
            self.scratch = self.scratch.checked_add(growth).ok_or_else(oom)?;
            *held = bytes;
        }
        Ok(())
    }
    fn record(&mut self, kind: K, words: &[V], old: Option<V>) -> Run<V> {
        self.spend((words.len() / 4096) as u64)?;
        let bytes = words.len().checked_mul(8).ok_or_else(oom)?;
        self.ensure_roots(words, old, |r| r.state.heap.additional(bytes, false, old))?;
        self.state.heap.put(kind, Payload::Words(words), old)
    }
    fn record_roots(&mut self, kind: K, start: usize, old: Option<V>) -> Run<V> {
        let len = (self.roots.len() - start) * 8;
        self.ensure(|r| r.state.heap.additional(len, false, old))?;
        self.state
            .heap
            .put(kind, Payload::Words(&self.roots[start..]), old)
    }
    fn append_words(&mut self, v: V, holes: usize, tail: &[V]) -> Run<()> {
        let old = self.state.heap.bytes(v)?.len();
        let added = holes.checked_add(tail.len()).ok_or_else(oom)?;
        let len = added
            .checked_mul(8)
            .and_then(|n| n.checked_add(old))
            .filter(|&len| u32::try_from(len).is_ok())
            .ok_or_else(oom)?;
        let capacity = self.state.heap.capacity(v)?;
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
        self.ensure_roots(tail, Some(v), |r| {
            let scratch = if room > len {
                len.saturating_add(physical)
            } else {
                len
            };
            scratch.saturating_add(r.state.heap.additional(physical, false, Some(v)))
        })?;
        self.pay_work(old / 8)?;
        self.pay_work(physical / 8)?;
        if room > len {
            self.pay_work(physical / 8)?;
        }
        let mut words = Vec::with_capacity(len / 8);
        words.extend(self.state.heap.words(v)?);
        words.resize(old / 8 + holes, V::HOLE);
        words.extend_from_slice(tail);
        let kind = self.state.heap.get(v)?.kind;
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
        self.state.heap.entry_mut(v)?.host_backing = host_backing;
        Ok(v)
    }
    fn plan_text(&mut self, v: &exact_plan::Value) -> Run<V> {
        self.make_text(v.text().as_bytes(), Some(v))
    }
    fn text(&mut self, bytes: &[u8]) -> Run<V> {
        self.make_text(bytes, None)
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
        heap::word_at(self.state.heap.record_bytes(v, k)?, i)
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
        self.ensure_roots(&[v], None, |_| 8)?;
        self.roots.push(v);
        Ok(())
    }
    fn root_all(&mut self, values: &[V]) -> Run<()> {
        let bytes = values.len().checked_mul(8).ok_or_else(oom)?;
        self.ensure_roots(values, None, |_| bytes)?;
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
    fn finish<T>(&mut self, result: Run<T>) -> Run<T> {
        #[cfg(test)]
        if let Err(Failure::Limit(_)) = &result {
            let frames = self.frames.iter().map(|f| (f.func, f.pc)).collect();
            self.cut = Some((frames, self.regs.iter().map(|v| v.bits()).collect()));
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
        }
        if self.retired {
            self.thrown_values.clear();
        }
        self.frames = Vec::new();
        self.constructors = Vec::new();
        self.resumptions = Vec::new();
        self.deliveries = Vec::new();
        self.delegating = Vec::new();
        self.derived_fields = Vec::new();
        self.pause = None;
        self.regs = Vec::new();
        self.roots = Vec::new();
        self.constructing = Vec::new();
        self.kept = Vec::new();
        self.jobs = VecDeque::new();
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
mod bounds_tests;
#[cfg(test)]
mod cap_tests;
#[cfg(test)]
mod frame_tests;
#[cfg(test)]
mod handler_tests;
#[cfg(test)]
mod hardening_tests;
#[cfg(test)]
mod holder_tests;
#[cfg(test)]
mod image_tests;
#[cfg(test)]
mod literal_tests;
#[cfg(test)]
mod loop_differential;
#[cfg(test)]
mod relocation_tests;
#[cfg(test)]
mod scratch_tests;
#[cfg(test)]
mod string_step_tests;
#[cfg(all(test, debug_assertions))]
mod suspension_tests;
#[cfg(test)]
mod thrown_tests;
#[cfg(test)]
mod words_differential;
