#![cfg_attr(not(feature = "unsafe-fast"), forbid(unsafe_code))]
//! Session-owned register VM (LLP 1189).
mod bytecode;
mod call;
mod classes;
mod descriptors;
mod dispatch;
mod door;
mod enumeration;
mod errors;
mod fast_map;
mod functions;
mod gc;
mod generators;
mod ic;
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
}
struct Frame {
    argc: usize,
    func: u32,
    pc: u32,
    base: usize,
    closure: V,
    dest: u32,
    iterator_result: bool,
}
struct Construction {
    depth: usize,
    target: V,
    receiver: V,
}
pub struct Realm {
    _holder: Option<heap::Holder>,
    feedback: ic::Feedback,
    caches: fast_map::PropertyCaches,
    /// The string each string constant of the program last evaluated to,
    /// by constant index, with the string generation it was made in. An
    /// entry of an earlier generation is empty: the generation advances at
    /// each collection, so no entry names a record the collector would
    /// free, and at each turn, so a realm continues as its fork or restored
    /// image of the boundary before does. Emptying it costs nothing per
    /// entry. The program's charge covers two words a constant.
    constant_strings: Vec<(V, u64)>,
    typeof_strings: [(V, u64); 8],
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
    seeds: u64,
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
    next_thrown: u64,
    kept: Vec<V>,
    jobs: VecDeque<Job>,
    posted: Vec<RequestId>,
    mark_stack: Vec<u32>,
    active: bool,
    launch_evaluation: bool,
    #[cfg(feature = "unsafe-fast")]
    charge_slack: usize,
    #[cfg(feature = "unsafe-fast")]
    charge_slack_limit: usize,
}
impl State {
    /// What a clone of this state holds besides its pages and large blocks.
    fn table_bytes(&self) -> usize {
        self.charge().saturating_sub(self.heap.committed)
    }
    #[inline]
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
        let mut caches = fast_map::PropertyCaches::default();
        if let Some(p) = state.program.as_ref() {
            caches.populate_constants(&p.0.constants);
        }
        Ok(Self {
            _holder: None,
            feedback: ic::Feedback::for_shapes(generation),
            caches,
            constant_strings: state
                .program
                .as_ref()
                .map_or_else(Vec::new, |p| p.0.empty_string_cache()),
            typeof_strings: [(V::UNDEFINED, 0); 8],
            constant_strings_stale: false,
            string_generation: 1,
            names: Default::default(),
            iterator_result_shape: None,
            resolved_view: Cell::new(None),
            seam_stats: Default::default(),
            callback_depth: 0,
            joining: Vec::new(),
            #[cfg(debug_assertions)]
            dispatch_depth: 0,
            #[cfg(debug_assertions)]
            peak_dispatch_depth: 0,
            scratch: 0,
            remaining: state.limits.call_fuel,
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
            next_thrown: 0,
            kept: vec![],
            jobs: VecDeque::new(),
            posted: vec![],
            mark_stack: Vec::with_capacity(reserve),
            active: false,
            launch_evaluation: false,
            #[cfg(feature = "unsafe-fast")]
            charge_slack: 0,
            #[cfg(feature = "unsafe-fast")]
            charge_slack_limit: 0,
        })
    }
    fn charged(&self) -> usize {
        self.state.charge().saturating_add(
            8 * (self.regs.len() + self.roots.len() + self.kept.len() + self.posted.len())
                + 48 * self.frames.len()
                + 24 * self.constructors.len()
                + 16 * self.resumptions.len()
                + suspension::Delivery::BYTES * self.deliveries.len()
                + classes::DerivedFields::BYTES * self.derived_fields.len()
                + self.scratch
                + 48 * self.thrown_values.len()
                + 32 * self.jobs.len(),
        )
    }
    #[inline(always)]
    fn spend(&mut self, amount: u64) -> Run<()> {
        #[cfg(feature = "no-fuel")]
        {
            let _ = amount;
            return Ok(());
        }
        #[cfg(not(feature = "no-fuel"))]
        {
            #[cfg(debug_assertions)]
            counts::bump(&self.state.counts.fuel_checks, 1);
            #[cfg(test)]
            let amount = amount * self.debit_scale;
            debit(&mut self.remaining, &mut self.state.fuel, amount)
        }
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
        #[cfg(debug_assertions)]
        if self.gc_stress {
            self.stress_collect(extra, old)?;
        }
        #[cfg(feature = "unsafe-fast")]
        {
            let need = additional(self);
            if self.charge_slack_limit == self.state.limits.heap_bytes
                && self.charge_slack >= need.saturating_add(heap::PAGE + 512)
            {
                self.charge_slack -= need.max(64);
                return Ok(());
            }
        }
        let wanted = |r: &Self| r.charged().checked_add(additional(r));
        let cur_wanted = wanted(self);
        if cur_wanted
            .is_none_or(|v| v > self.state.limits.heap_bytes || v as u64 > self.state.threshold)
        {
            #[cfg(feature = "unsafe-fast")]
            {
                self.charge_slack = 0;
            }
            self.collect_roots(extra, old)?;
            let after = wanted(self);
            if after.is_none_or(|v| v > self.state.limits.heap_bytes) {
                return Err(oom());
            }
            #[cfg(feature = "unsafe-fast")]
            {
                let cap = (self.state.limits.heap_bytes as u64).min(self.state.threshold) as usize;
                self.charge_slack_limit = self.state.limits.heap_bytes;
                self.charge_slack = cap.saturating_sub(after.unwrap_or(cap)).min(131_072);
            }
            return Ok(());
        }
        #[cfg(feature = "unsafe-fast")]
        {
            let cap = (self.state.limits.heap_bytes as u64).min(self.state.threshold) as usize;
            self.charge_slack_limit = self.state.limits.heap_bytes;
            self.charge_slack = cap.saturating_sub(cur_wanted.unwrap_or(cap)).min(131_072);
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
        #[cfg(feature = "unsafe-fast")]
        {
            let before_committed = self.state.heap.committed;
            let fast_cost = bytes.saturating_add(heap::SLOT);
            if bytes <= 4096
                && self.charge_slack_limit == self.state.limits.heap_bytes
                && self.charge_slack >= fast_cost + heap::PAGE + 512
            {
                self.charge_slack -= fast_cost;
                let res = self.state.heap.put(kind, Payload::Words(words), old)?;
                let delta = self.state.heap.committed.saturating_sub(before_committed);
                self.charge_slack = self.charge_slack.saturating_sub(delta);
                return Ok(res);
            }
        }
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
        if matches!(result, Err(Failure::Limit(_))) {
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
        self.derived_fields = Vec::new();
        self.pause = None;
        self.regs = Vec::new();
        self.roots = Vec::new();
        self.kept = Vec::new();
        self.jobs = VecDeque::new();
        self.active = false;
        self.thrown = None;
        #[cfg(feature = "unsafe-fast")]
        {
            self.charge_slack = 0;
        }
        result
    }
}

#[inline(always)]
fn debit(remaining: &mut u64, spent: &mut u64, amount: u64) -> Run<()> {
    #[cfg(feature = "no-fuel")]
    {
        let _ = (remaining, spent, amount);
        return Ok(());
    }
    #[cfg(not(feature = "no-fuel"))]
    {
        let used = amount.min(*remaining);
        *remaining -= used;
        *spent = spent.saturating_add(used);
        if used == amount {
            Ok(())
        } else {
            Err(Failure::Limit(LimitKind::Fuel))
        }
    }
}

#[cfg(test)]
mod admission_tests;
#[cfg(test)]
mod annex_b_tests;
#[cfg(test)]
mod cap_tests;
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
