#![forbid(unsafe_code)]
//! Session-owned register VM (LLP 1189).
mod bytecode;
mod classes;
mod descriptors;
mod dispatch;
mod door;
mod enumeration;
mod errors;
mod functions;
mod gc;
mod generators;
mod ic;
mod literals;
mod shape;
pub use ic::IcStats;
mod arrays;
mod asynchronous;
mod conversions;
mod core_builtin;
mod heap;
mod heap_image;
mod object;
mod reduction;
mod seam;
mod snapshot;
mod string;
mod typed;
mod value;
mod views;
pub use arrays::ElementKind;
pub use views::SeamStats;
mod collections;
mod intrinsics;
mod iter;
mod json;
mod promises;
mod properties;
mod strings;
mod suspension;
pub use typed::{BufferView, BuiltinResult, TypedArrayProvider, TypedMember};
mod verify;
mod vm;
mod wire;

use HandleKind as K;
use JsValue as V;
use exact_js_value::Shape;
use exact_js_vm_api::*;
use heap::{Heap, Payload, Run, oom};
pub use snapshot::Snapshot;
use std::{
    cell::Cell,
    collections::{BTreeMap, VecDeque},
    rc::Rc,
};
pub use value::{HandleKind, JsValue};
pub use verify::{VerifiedBytecode, verify_bytecode, verify_with_units};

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
    shapes: shape::Shapes,
    layouts: Vec<shape::ShapeId>,
    object_proto: V,
    function_proto: V,
    function_ctor: V,
    intrinsics: BTreeMap<u32, V>,
    private: BTreeMap<u32, V>,
    attributes: BTreeMap<u32, properties::Attributes>,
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
}
struct Construction {
    depth: usize,
    target: V,
    receiver: V,
}
pub struct Realm {
    feedback: ic::Feedback,
    resolved_view: Cell<Option<typed::ResolvedView>>,
    seam_stats: SeamStats,
    callback_depth: u32,
    state: State,
    generation: Generation,
    generations: Rc<Cell<u64>>,
    retired: bool,
    remaining: u64,
    #[cfg(test)]
    block_debits: usize,
    #[cfg(test)]
    enumeration_work: [usize; 3],
    #[cfg(test)]
    suspension_words: [usize; 2],
    #[cfg(test)]
    spread_words: [usize; 3],
    frames: Vec<Frame>,
    constructors: Vec<Construction>,
    resumptions: Vec<(usize, suspension::Resume)>,
    pause: Option<(V, suspension::Pause)>,
    regs: Vec<V>,
    roots: Vec<V>,
    incoming: V,
    thrown: Option<V>,
    kept: Vec<V>,
    jobs: VecDeque<Job>,
    posted: Vec<RequestId>,
    mark_stack: Vec<u32>,
    active: bool,
    launch_evaluation: bool,
}
impl State {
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
        let reserve = (state.limits.heap_bytes / 64 / 4).min(16384);
        Ok(Self {
            feedback: ic::Feedback::for_shapes(generation),
            resolved_view: Cell::new(None),
            seam_stats: Default::default(),
            callback_depth: 0,
            remaining: state.limits.call_fuel,
            #[cfg(test)]
            block_debits: 0,
            #[cfg(test)]
            enumeration_work: [0; 3],
            #[cfg(test)]
            suspension_words: [0; 2],
            #[cfg(test)]
            spread_words: [0; 3],
            state,
            generations,
            generation: Generation(generation),
            retired: false,
            frames: vec![],
            constructors: vec![],
            resumptions: vec![],
            pause: None,
            regs: vec![],
            roots: vec![],
            incoming: V::UNDEFINED,
            thrown: None,
            kept: vec![],
            jobs: VecDeque::new(),
            posted: vec![],
            mark_stack: Vec::with_capacity(reserve),
            active: false,
            launch_evaluation: false,
        })
    }
    fn charged(&self) -> usize {
        self.state.charge().saturating_add(
            8 * (self.regs.len() + self.roots.len() + self.kept.len() + self.posted.len())
                + 48 * self.frames.len()
                + 24 * self.constructors.len()
                + 16 * self.resumptions.len()
                + 32 * self.jobs.len(),
        )
    }
    fn spend(&mut self, amount: u64) -> Run<()> {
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
        let wanted = |r: &Self| r.charged().checked_add(additional(r));
        if wanted(self)
            .is_none_or(|v| v > self.state.limits.heap_bytes || v as u64 > self.state.threshold)
        {
            self.collect_roots(extra, old)?;
            if wanted(self).is_none_or(|v| v > self.state.limits.heap_bytes) {
                return Err(oom());
            }
        }
        Ok(())
    }
    fn reserve(&mut self, n: usize) -> Run<()> {
        self.ensure(|_| n)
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
        self.kind(v, k)?;
        self.state
            .heap
            .words(v)?
            .nth(i)
            .ok_or_else(heap::type_error)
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
        self.incoming = v;
        let result = self.reserve(8);
        self.incoming = V::UNDEFINED;
        result?;
        self.roots.push(v);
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
        self.frames = Vec::new();
        self.constructors = Vec::new();
        self.resumptions = Vec::new();
        self.pause = None;
        self.regs = Vec::new();
        self.roots = Vec::new();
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
mod hardening_tests;
#[cfg(test)]
mod literal_tests;
#[cfg(test)]
mod suspension_tests;
