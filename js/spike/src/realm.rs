//! The realm: one arena of words under 32-bit handles, shapes, frames,
//! registers, fuel and the budget, a copying collector, and the image.

use crate::asm::Program;
use crate::value::Value;
use std::rc::Rc;

// Record kinds (header bits 0..8).
pub const K_OBJ: u64 = 1;
pub const K_ARR: u64 = 2;
pub const K_CLOSURE: u64 = 3;
pub const K_NATIVE: u64 = 4;
pub const K_ENV: u64 = 5;
pub const K_GEN: u64 = 6;
pub const K_ARRITER: u64 = 7;
pub const K_ELEMS: u64 = 8;
const K_FWD: u64 = 0xff;
/// A free record (mark-sweep): its size stays, so the arena stays walkable.
pub const K_FREE: u64 = 0xfe;

/// A record header: kind (8 bits), inline slot capacity (8), size in words
/// including the header (24), shape (24).
#[inline(always)]
pub fn hdr(kind: u64, cap: usize, size: usize, shape: u32) -> Value {
    Value::raw(kind | (cap as u64) << 8 | (size as u64) << 16 | (shape as u64) << 40)
}
#[inline(always)]
pub fn h_kind(h: u64) -> u64 {
    h & 0xff
}
#[inline(always)]
pub fn h_cap(h: u64) -> usize {
    (h >> 8 & 0xff) as usize
}
#[inline(always)]
pub fn h_size(h: u64) -> usize {
    (h >> 16 & 0xff_ffff) as usize
}
#[inline(always)]
pub fn h_shape(h: u64) -> u32 {
    (h >> 40) as u32
}

// Fixed word offsets.
/// Every property-bearing record: `[hdr, overflow, slots(cap)..., internal...]`.
pub const OVF: usize = 1;
pub const SLOT0: usize = 2;
/// Closure: `[hdr, ovf, func, env, prototype object, instance shape]`. Ids
/// and program counters are raw integer words (tiny doubles to the collector).
pub const CL_FUNC: usize = 2;
pub const CL_ENV: usize = 3;
pub const CL_PROTO: usize = 4;
pub const CL_ISHAPE: usize = 5;
pub const CL_SIZE: usize = 6;
/// Native: `[hdr, ovf, id]`.
pub const NAT_ID: usize = 2;
/// Array: `[hdr, ovf, length, elements]`; elements `[hdr, values...]`.
pub const ARR_LEN: usize = 2;
pub const ARR_ELEMS: usize = 3;
/// Environment: `[hdr, parent, slots...]`.
pub const ENV_SLOT0: usize = 2;
/// Generator: `[hdr, ovf, state, func, closure, pc, yield register, regs...]`.
pub const G_STATE: usize = 2;
pub const G_FUNC: usize = 3;
pub const G_CLO: usize = 4;
pub const G_PC: usize = 5;
pub const G_DST: usize = 6;
pub const G_REGS: usize = 7;
pub const GEN_START: f64 = 0.;
pub const GEN_SUSPENDED: f64 = 1.;
pub const GEN_RUNNING: f64 = 2.;
pub const GEN_DONE: f64 = 3.;
/// Array iterator: `[hdr, ovf, array, index]`.
pub const AI_ARR: usize = 2;
pub const AI_IDX: usize = 3;

/// The value of a hole in an elements record.
pub fn hole() -> Value {
    Value::raw(0xfffb_0000_0000_0004)
}

pub const ACCESSOR: u8 = 1;

#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    pub proto: Value,
    pub cap: u8,
    pub keys: Vec<(u32, u8)>,
    pub trans: Vec<(u32, u8, u32)>,
}

/// Native functions, by id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Native {
    MathAbs = 0,
    GenNext = 1,
    ArrayValues = 2,
    ArrayIterNext = 3,
}
impl Native {
    pub fn from(n: u32) -> Option<Native> {
        Some(match n {
            0 => Native::MathAbs,
            1 => Native::GenNext,
            2 => Native::ArrayValues,
            3 => Native::ArrayIterNext,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum FrameKind {
    Entry = 0,
    Normal = 1,
    Construct = 2,
    Gen = 3,
}

/// A frame: the function, its resume point, its window's base, where its
/// answer goes in the caller, and the closure (and generator) it runs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub fid: u32,
    pub pc: u32,
    pub base: u32,
    pub ret: u8,
    pub kind: FrameKind,
    pub clo: Value,
    pub gen: Value,
}

/// One inline cache entry. `kind`: 0 own data, 1 prototype data, 2 own
/// getter, 3 prototype getter. A site's entries live in a side table outside
/// the image.
#[derive(Clone, Copy, Debug)]
pub struct Entry {
    pub shape: u32,
    pub kind: u8,
    pub off: u32,
    pub holder: Value,
    pub hshape: u32,
}
pub const EMPTY: Entry = Entry { shape: u32::MAX, kind: 0, off: 0, holder: Value::UNDEFINED, hshape: 0 };
#[cfg(not(feature = "mono-ic"))]
pub const WAYS: usize = 4;
#[cfg(feature = "mono-ic")]
pub const WAYS: usize = 1;
#[derive(Clone, Copy, Debug)]
pub struct Cache {
    pub e: [Entry; WAYS],
    pub next: u8,
}
pub const EMPTY_CACHE: Cache = Cache { e: [EMPTY; WAYS], next: 0 };

#[derive(Clone, Debug, PartialEq)]
pub enum Error {
    Type(&'static str),
    Range(&'static str),
    /// The memory budget: the allocation that would pass it fails.
    Heap,
    /// Outside what the spike implements; never a wrong answer.
    Unsupported(&'static str),
    Image(&'static str),
}

#[derive(Debug, PartialEq)]
pub enum Outcome {
    Done(Value),
    /// Fuel ran out before an instruction (or block); `resume` continues.
    Fuel,
    Error(Error),
}

/// Counts of slow paths and collector work, always on (they sit off the
/// fast paths).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stats {
    pub get_slow: u64,
    pub set_slow: u64,
    pub idx_slow: u64,
    pub call_slow: u64,
    pub num_slow: u64,
    pub gcs: u64,
    pub copied_words: u64,
}

pub trait Host {
    fn call(&mut self, op: u8, args: &[Value], fuel_spent: u64) -> Value;
}
pub struct NoHost;
impl Host for NoHost {
    fn call(&mut self, _: u8, _: &[Value], _: u64) -> Value {
        Value::UNDEFINED
    }
}

/// The smallest gap between collections, in words (256 KiB).
pub const MIN_WINDOW: usize = 32 * 1024;
pub const MAX_FRAMES: usize = 10_000;
/// Every frame's window is 256 registers past its base.
pub const WINDOW: usize = 256;

pub struct Heap {
    pub words: Vec<Value>,
    pub spare: Vec<Value>,
    /// Collect when the arena would pass this many words.
    pub next_gc: usize,
    /// The budget in words: an allocation past it fails after a collection.
    pub limit: usize,
    /// Collect at every allocation (a test of the collector).
    pub stress: bool,
    /// Mark-sweep: words allocated since the last collection, the window
    /// that triggers the next, and free records by size (derived state).
    pub since: usize,
    pub window: usize,
    pub free: Vec<Vec<u32>>,
}

pub struct Vm {
    pub prog: Rc<Program>,
    pub h: Heap,
    pub shapes: Vec<Shape>,
    /// Realm roots: the module environment, intrinsics, kernel extras.
    pub roots: Vec<Value>,
    pub lit_shapes: Vec<u32>,
    pub regs: Vec<Value>,
    pub frames: Vec<Frame>,
    pub fuel_left: i64,
    pub fuel_given: i64,
    pub caches: Vec<Cache>,
    pub stats: Stats,
}

// Root indices every realm has.
pub const R_MODULE: usize = 0;
pub const R_OBJECT_PROTO: usize = 1;
pub const R_FUNCTION_PROTO: usize = 2;
pub const R_GEN_PROTO: usize = 3;
pub const R_ARRAY_PROTO: usize = 4;
pub const R_ARRITER_PROTO: usize = 5;
pub const R_FIRST_FREE: usize = 6;
/// `main`'s closure, kept by every kernel realm (the collector moves it).
pub const R_MAIN: usize = 6;
// Shapes every realm has.
pub const S_ITER_RESULT: usize = 0;
pub const S_FUNCTION: usize = 1;
pub const S_ARRAY: usize = 2;
pub const S_GEN: usize = 3;
pub const S_ARRITER: usize = 4;

impl Vm {
    /// A fresh realm for `prog` with a budget of `limit_bytes`.
    pub fn new(prog: Rc<Program>, limit_bytes: usize) -> Vm {
        let nsites = prog.sites.len();
        let mut vm = Vm {
            prog,
            h: Heap { words: vec![Value::raw(0)], spare: vec![], next_gc: 0, limit: limit_bytes / 8, stress: false, since: 0, window: MIN_WINDOW, free: vec![] },
            shapes: vec![],
            roots: vec![Value::UNDEFINED; R_FIRST_FREE],
            lit_shapes: vec![],
            regs: vec![Value::UNDEFINED; WINDOW * 4],
            frames: vec![],
            fuel_left: 0,
            fuel_given: 0,
            caches: vec![EMPTY_CACHE; nsites],
            stats: Stats::default(),
        };
        // Fixed shapes first, so their ids are constants.
        for _ in 0..5 {
            vm.shapes.push(Shape { proto: Value::NULL, cap: 0, keys: vec![], trans: vec![] });
        }
        let object_proto = vm.setup_object(None, &[]);
        vm.roots[R_OBJECT_PROTO] = object_proto;
        for (s, p) in [(S_FUNCTION, R_FUNCTION_PROTO), (S_ARRAY, R_ARRAY_PROTO), (S_GEN, R_GEN_PROTO), (S_ARRITER, R_ARRITER_PROTO)] {
            // Room for the methods defined below, inline.
            let shape = vm.root_shape(object_proto, 4);
            let proto = Value::obj(vm.bump(&[hdr(K_OBJ, 4, SLOT0 + 4, shape), Value::UNDEFINED, Value::UNDEFINED, Value::UNDEFINED, Value::UNDEFINED, Value::UNDEFINED]));
            vm.roots[p] = proto;
            vm.shapes[s].proto = proto;
        }
        vm.shapes[S_ITER_RESULT].proto = object_proto;
        vm.shapes[S_ITER_RESULT].cap = 2;
        let value = vm.atom("value");
        let done = vm.atom("done");
        vm.shapes[S_ITER_RESULT].keys = vec![(value, 0), (done, 0)];
        let next = vm.native(Native::GenNext);
        vm.define(vm.roots[R_GEN_PROTO], "next", next, 0);
        let next = vm.native(Native::ArrayIterNext);
        vm.define(vm.roots[R_ARRITER_PROTO], "next", next, 0);
        let values = vm.native(Native::ArrayValues);
        vm.define(vm.roots[R_ARRAY_PROTO], "values", values, 0);
        let lits = vm.prog.lits.clone();
        for keys in lits {
            let mut s = vm.root_shape(object_proto, keys.len());
            for k in keys {
                s = vm.transition(s, k, 0);
            }
            vm.lit_shapes.push(s);
        }
        vm
    }

    pub fn atom(&self, s: &str) -> u32 {
        self.prog.atoms.iter().position(|a| *a == s).expect("atom not in program") as u32
    }

    // ---- Setup: allocation without collection, before any run. ----

    fn bump(&mut self, words: &[Value]) -> u32 {
        let at = self.h.words.len();
        self.h.words.extend_from_slice(words);
        self.h.next_gc = self.h.next_gc.max(self.h.words.len() + MIN_WINDOW).min(self.h.limit);
        at as u32
    }

    pub fn root_shape(&mut self, proto: Value, cap: usize) -> u32 {
        if let Some(i) = self.shapes.iter().skip(5).position(|s| s.proto == proto && s.cap as usize == cap && s.keys.is_empty()) {
            return (i + 5) as u32;
        }
        self.shapes.push(Shape { proto, cap: cap as u8, keys: vec![], trans: vec![] });
        (self.shapes.len() - 1) as u32
    }

    pub fn transition(&mut self, s: u32, atom: u32, flags: u8) -> u32 {
        transition(&mut self.shapes, s, atom, flags)
    }

    /// An ordinary object with prototype `proto` (Object.prototype when
    /// `None`) and the given data properties, in order.
    pub fn setup_object(&mut self, proto: Option<Value>, props: &[(&str, Value)]) -> Value {
        let props: Vec<(&str, Value, u8)> = props.iter().map(|p| (p.0, p.1, 0)).collect();
        self.setup_object_with(proto, &props)
    }

    /// The same, with each property's flags (`ACCESSOR` for a getter).
    pub fn setup_object_with(&mut self, proto: Option<Value>, props: &[(&str, Value, u8)]) -> Value {
        let proto = proto.unwrap_or(self.roots[R_OBJECT_PROTO]);
        let proto = if proto == Value::UNDEFINED { Value::NULL } else { proto };
        let mut s = self.root_shape(proto, props.len());
        for (k, _, f) in props {
            let a = self.atom(k);
            s = self.transition(s, a, *f);
        }
        let mut w = vec![hdr(K_OBJ, props.len(), SLOT0 + props.len(), s), Value::UNDEFINED];
        w.extend(props.iter().map(|p| p.1));
        Value::obj(self.bump(&w))
    }

    /// Adds a property (data, or a getter with `ACCESSOR`) to an object.
    pub fn define(&mut self, o: Value, key: &str, v: Value, flags: u8) {
        let a = self.atom(key);
        let h = o.as_obj().unwrap() as usize;
        let s = h_shape(self.h.words[h].as_raw());
        let ns = self.transition(s, a, flags);
        let slot = self.shapes[ns as usize].keys.len() - 1;
        set_slot_grow(&mut self.h, &self.shapes, h, ns, slot, v);
    }

    pub fn native(&mut self, n: Native) -> Value {
        Value::obj(self.bump(&[hdr(K_NATIVE, 0, 3, S_FUNCTION as u32), Value::UNDEFINED, Value::raw(n as u8 as u64)]))
    }

    pub fn closure(&mut self, fid: usize, env: Value) -> Value {
        Value::obj(self.bump(&[
            hdr(K_CLOSURE, 0, CL_SIZE, S_FUNCTION as u32),
            Value::UNDEFINED,
            Value::raw(fid as u64),
            env,
            Value::UNDEFINED,
            Value::raw(0),
        ]))
    }

    /// A class: its constructor closure and its prototype object, whose
    /// instances start with `fields` inline slots.
    pub fn class(&mut self, ctor: usize, env: Value, methods: &[(&str, Value)], fields: usize) -> Value {
        let proto = self.setup_object(None, methods);
        let ishape = self.root_shape(proto, fields);
        let c = self.closure(ctor, env);
        let h = c.as_obj().unwrap() as usize;
        self.h.words[h + CL_PROTO] = proto;
        self.h.words[h + CL_ISHAPE] = Value::raw(ishape as u64);
        c
    }

    pub fn array(&mut self, vals: &[Value]) -> Value {
        let e = self.bump(&[hdr(K_ELEMS, 0, 1 + vals.len(), 0)]);
        for v in vals {
            self.h.words.push(*v);
        }
        Value::obj(self.bump(&[hdr(K_ARR, 0, 4, S_ARRAY as u32), Value::UNDEFINED, Value::num(vals.len() as f64), Value::obj(e)]))
    }

    pub fn env(&mut self, parent: Value, slots: &[Value]) -> Value {
        let mut w = vec![hdr(K_ENV, 0, ENV_SLOT0 + slots.len(), 0), parent];
        w.extend_from_slice(slots);
        Value::obj(self.bump(&w))
    }

    /// Calls a generator function's closure from setup: the generator object.
    pub fn generator(&mut self, clo: Value) -> Value {
        let fid = self.h.words[clo.as_obj().unwrap() as usize + CL_FUNC].as_raw() as usize;
        let n = self.prog.funcs[fid].nregs as usize;
        let mut w = vec![
            hdr(K_GEN, 0, G_REGS + n, S_GEN as u32),
            Value::UNDEFINED,
            Value::num(GEN_START),
            Value::raw(fid as u64),
            clo,
            Value::raw(0),
            Value::raw(0),
        ];
        w.extend(std::iter::repeat(Value::UNDEFINED).take(n));
        Value::obj(self.bump(&w))
    }

    pub fn array_values(&mut self, arr: Value) -> Value {
        Value::obj(self.bump(&[hdr(K_ARRITER, 0, 4, S_ARRITER as u32), Value::UNDEFINED, arr, Value::num(0.)]))
    }

    /// Reads a named property from setup or a test (no cache, no getter).
    pub fn get(&self, o: Value, key: &str) -> Option<Value> {
        let a = self.atom(key);
        let (holder, slot, _) = lookup(&self.h.words, &self.shapes, o.as_obj()? as usize, a)?;
        Some(read_slot(&self.h.words, holder, slot))
    }

    pub fn elements(&self, arr: Value) -> Vec<Value> {
        let h = arr.as_obj().unwrap() as usize;
        let len = self.h.words[h + ARR_LEN].num_unchecked() as usize;
        let e = self.h.words[h + ARR_ELEMS].as_obj().unwrap() as usize;
        self.h.words[e + 1..e + 1 + len].to_vec()
    }

    pub fn charged_bytes(&self) -> u64 {
        self.h.words.len() as u64 * 8
    }

    pub fn fuel_spent(&self) -> u64 {
        (self.fuel_given - self.fuel_left) as u64
    }

    /// Starts `main` (a closure) with `fuel` units; `resume` continues it.
    pub fn start(&mut self, clo: Value, fuel: i64) -> Outcome {
        let fid = self.h.words[clo.as_obj().unwrap() as usize + CL_FUNC].as_raw() as u32;
        let n = self.prog.funcs[fid as usize].nregs as usize;
        for r in &mut self.regs[..n] {
            *r = Value::UNDEFINED;
        }
        self.h.next_gc = self.h.next_gc.max(self.h.words.len() + MIN_WINDOW).min(self.h.limit);
        self.frames.clear();
        self.frames.push(Frame { fid, pc: 0, base: 0, ret: 0, kind: FrameKind::Entry, clo, gen: Value::UNDEFINED });
        self.fuel_given += fuel;
        self.fuel_left += fuel;
        self.run(&mut NoHost)
    }

    pub fn resume(&mut self, more_fuel: i64, host: &mut dyn Host) -> Outcome {
        self.fuel_given += more_fuel;
        self.fuel_left += more_fuel;
        self.run(host)
    }

    pub fn start_with(&mut self, clo: Value, fuel: i64, host: &mut dyn Host) -> Outcome {
        let fid = self.h.words[clo.as_obj().unwrap() as usize + CL_FUNC].as_raw() as u32;
        self.frames.clear();
        self.frames.push(Frame { fid, pc: 0, base: 0, ret: 0, kind: FrameKind::Entry, clo, gen: Value::UNDEFINED });
        self.fuel_given += fuel;
        self.fuel_left += fuel;
        self.run(host)
    }
}

pub fn transition(shapes: &mut Vec<Shape>, s: u32, atom: u32, flags: u8) -> u32 {
    if let Some(t) = shapes[s as usize].trans.iter().find(|t| t.0 == atom && t.1 == flags) {
        return t.2;
    }
    let mut n = shapes[s as usize].clone();
    n.keys.push((atom, flags));
    n.trans.clear();
    shapes.push(n);
    let id = (shapes.len() - 1) as u32;
    shapes[s as usize].trans.push((atom, flags, id));
    id
}

/// The own property `atom` of record `h` or of its prototypes: (holder,
/// slot, flags).
pub fn lookup(words: &[Value], shapes: &[Shape], mut h: usize, atom: u32) -> Option<(usize, usize, u8)> {
    for _ in 0..1000 {
        let sh = &shapes[h_shape(words[h].as_raw()) as usize];
        if let Some(i) = sh.keys.iter().position(|k| k.0 == atom) {
            return Some((h, i, sh.keys[i].1));
        }
        h = sh.proto.as_obj()? as usize;
    }
    None
}

pub fn read_slot(words: &[Value], h: usize, slot: usize) -> Value {
    let cap = h_cap(words[h].as_raw());
    if slot < cap {
        words[h + SLOT0 + slot]
    } else {
        let o = words[h + OVF].as_obj().unwrap() as usize;
        words[o + 1 + slot - cap]
    }
}

/// Writes `slot` of record `h`, now of shape `ns`, growing its overflow
/// record without collecting (setup only).
fn set_slot_grow(h: &mut Heap, shapes: &[Shape], at: usize, ns: u32, slot: usize, v: Value) {
    let old = h.words[at].as_raw();
    h.words[at] = Value::raw(old & !(0xff_ffffu64 << 40) | (ns as u64) << 40);
    let cap = h_cap(old);
    if slot < cap {
        h.words[at + SLOT0 + slot] = v;
        return;
    }
    let need = shapes[ns as usize].keys.len() - cap;
    let mut vals: Vec<Value> = match h.words[at + OVF].as_obj() {
        Some(o) => h.words[o as usize + 1..o as usize + h_size(h.words[o as usize].as_raw())].to_vec(),
        None => vec![],
    };
    vals.resize(need.max(vals.len()), Value::UNDEFINED);
    vals[slot - cap] = v;
    let o = h.words.len();
    h.words.push(hdr(K_ELEMS, 0, 1 + vals.len(), 0));
    h.words.extend_from_slice(&vals);
    h.words[at + OVF] = Value::obj(o as u32);
}

// ---- The collector: copying, Cheney order, run only by allocation. ----

struct Copy<'a> {
    from: &'a mut Vec<Value>,
    to: &'a mut Vec<Value>,
}

impl Copy<'_> {
    #[inline]
    fn fwd(&mut self, v: Value) -> Value {
        let Some(h) = v.as_obj() else { return v };
        let h = h as usize;
        let w = self.from[h].as_raw();
        if h_kind(w) == K_FWD {
            return Value::obj((w >> 32) as u32);
        }
        let n = h_size(w);
        let at = self.to.len();
        self.to.extend_from_slice(&self.from[h..h + n]);
        self.from[h] = Value::raw(K_FWD | (at as u64) << 32);
        Value::obj(at as u32)
    }
}

/// Collects, then answers whether `need` more words fit the budget. Roots,
/// in a fixed order: realm roots, shapes' prototypes, frames, the live
/// registers, cache holders.
pub fn collect(
    h: &mut Heap,
    shapes: &mut [Shape],
    roots: &mut [Value],
    regs: &mut [Value],
    frames: &mut [Frame],
    caches: &mut [Cache],
    stats: &mut Stats,
    prog: &Program,
    need: usize,
) -> Result<(), Error> {
    let extent = frames
        .iter()
        .map(|f| f.base as usize + prog.funcs[f.fid as usize].nregs as usize)
        .max()
        .unwrap_or(0);
    let mut to = std::mem::take(&mut h.spare);
    to.clear();
    to.push(Value::raw(0));
    let mut c = Copy { from: &mut h.words, to: &mut to };
    for r in roots.iter_mut() {
        *r = c.fwd(*r);
    }
    for s in shapes.iter_mut() {
        s.proto = c.fwd(s.proto);
    }
    for f in frames.iter_mut() {
        f.clo = c.fwd(f.clo);
        f.gen = c.fwd(f.gen);
    }
    for r in regs[..extent].iter_mut() {
        *r = c.fwd(*r);
    }
    for cache in caches.iter_mut() {
        for e in cache.e.iter_mut() {
            e.holder = c.fwd(e.holder);
        }
    }
    let mut i = 1;
    while i < c.to.len() {
        let n = h_size(c.to[i].as_raw());
        for j in i + 1..i + n {
            let v = c.to[j];
            c.to[j] = c.fwd(v);
        }
        i += n;
    }
    stats.gcs += 1;
    stats.copied_words += to.len() as u64;
    h.spare = std::mem::replace(&mut h.words, to);
    let live = h.words.len();
    if live + need > h.limit {
        return Err(Error::Heap);
    }
    h.next_gc = (live * 2).max(live + MIN_WINDOW).min(h.limit).max(live + need);
    if h.stress {
        h.next_gc = live + need;
    }
    Ok(())
}
