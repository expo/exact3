#![forbid(unsafe_code)]
//! Session-owned register VM (LLP 1189).
mod bytecode;
mod door;
mod gc;
mod heap;
mod heap_image;
mod object;
mod seam;
mod snapshot;
mod string;
mod value;
mod verify;
mod vm;
mod wire;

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
    limits: Limits,
    inputs: SessionInputs,
    random: [u8; 32],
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
pub struct Realm {
    state: State,
    generation: Generation,
    generations: Rc<Cell<u64>>,
    retired: bool,
    remaining: u64,
    frames: Vec<Frame>,
    regs: Vec<V>,
    roots: Vec<V>,
    incoming: V,
    kept: Vec<V>,
    jobs: VecDeque<Job>,
    posted: Vec<RequestId>,
    mark_stack: Vec<u32>,
    active: bool,
}
impl State {
    fn charge(&self) -> usize {
        self.heap
            .charge()
            .saturating_add(self.index_bytes)
            .saturating_add(8 * (self.globals.len() + self.shared.len()))
            .saturating_add(32 * self.weak.len() + 64 * self.pending.len() + 96 * self.calls.len())
            .saturating_add(self.call_shapes)
            .saturating_add(self.inputs.locale.len() + self.inputs.time_zone.len())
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
            remaining: state.limits.call_fuel,
            state,
            generations,
            generation: Generation(generation),
            retired: false,
            frames: vec![],
            regs: vec![],
            roots: vec![],
            incoming: V::UNDEFINED,
            kept: vec![],
            jobs: VecDeque::new(),
            posted: vec![],
            mark_stack: Vec::with_capacity(reserve),
            active: false,
        })
    }
    fn charged(&self) -> usize {
        self.state.charge().saturating_add(
            8 * (self.regs.len() + self.roots.len() + self.kept.len() + self.posted.len())
                + 48 * self.frames.len()
                + 32 * self.jobs.len(),
        )
    }
    fn spend(&mut self, amount: u64) -> Run<()> {
        debit(&mut self.remaining, &mut self.state.fuel, amount)
    }
    fn ensure(&mut self, additional: impl Fn(&Self) -> usize) -> Run<()> {
        let wanted = |r: &Self| r.charged().saturating_add(additional(r));
        if wanted(self) > self.state.limits.heap_bytes || wanted(self) as u64 > self.state.threshold
        {
            self.collect()?;
            if wanted(self) > self.state.limits.heap_bytes {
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
        self.ensure(|r| r.state.heap.additional(words.len() * 8, false, old))?;
        self.state.heap.put(kind, Payload::Words(words), old)
    }
    fn record_roots(&mut self, kind: K, start: usize) -> Run<V> {
        let len = (self.roots.len() - start) * 8;
        self.ensure(|r| r.state.heap.additional(len, false, None))?;
        self.state
            .heap
            .put(kind, Payload::Words(&self.roots[start..]), None)
    }
    fn buffer(&mut self, bytes: HostBuffer, host_backing: bool) -> Run<V> {
        self.ensure(|r| r.state.heap.additional(bytes.len(), true, None))?;
        let v = self
            .state
            .heap
            .put(K::ArrayBuffer, Payload::Buffer(bytes), None)?;
        let id = v.reference().unwrap().1;
        self.state.heap.entries[id as usize]
            .as_mut()
            .unwrap()
            .host_backing = host_backing;
        Ok(v)
    }
    fn text(&mut self, bytes: &[u8]) -> Run<V> {
        self.spend(bytes.len() as u64)?;
        self.ensure(|r| r.state.heap.additional(bytes.len(), false, None))?;
        let count = string::Index::measure(bytes)?;
        let charge = 64 + 4 * count;
        self.ensure(|r| r.state.heap.additional(bytes.len(), false, None) + charge)?;
        let idx = string::Index::build(bytes, count)?;
        let v = self
            .state
            .heap
            .put(K::String, Payload::Bytes(bytes), None)?;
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
    fn kind(&self, v: V, k: K) -> Run<()> {
        if self.state.heap.get(v)?.kind == k {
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
        self.regs = Vec::new();
        self.roots = Vec::new();
        self.kept = Vec::new();
        self.jobs = VecDeque::new();
        self.active = false;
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
