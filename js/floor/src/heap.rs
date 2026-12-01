//! The heap: one arena filled by a bump pointer, records of 64-bit words,
//! shapes in a table beside it, and property access with its slow paths.
use crate::value::*;
use std::hash::{BuildHasher, Hasher};

/// The realm's tables hash their keys eight bytes at a time through one
/// multiplication folded in half, from a seed drawn as each table is made:
/// their keys are names, shapes and atoms, read many times a call.
pub type HashMap<K, V> = std::collections::HashMap<K, V, Seeded>;
#[derive(Clone)]
pub struct Seeded(u64);
impl Default for Seeded {
    fn default() -> Self {
        Seeded(std::collections::hash_map::RandomState::new().hash_one(0u8))
    }
}
impl BuildHasher for Seeded {
    type Hasher = Folded;
    #[inline]
    fn build_hasher(&self) -> Folded {
        Folded(self.0)
    }
}
pub struct Folded(u64);
#[inline(always)]
fn fold(x: u64) -> u64 {
    let m = (x as u128).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    (m as u64) ^ (m >> 64) as u64
}
impl Hasher for Folded {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        let mut h = self.0;
        let mut rest = bytes;
        while rest.len() >= 8 {
            h = fold(h ^ u64::from_le_bytes(rest[..8].try_into().unwrap()));
            rest = &rest[8..];
        }
        if !rest.is_empty() {
            let mut last = [0u8; 8];
            last[..rest.len()].copy_from_slice(rest);
            h = fold(h ^ u64::from_le_bytes(last));
        }
        self.0 = h;
    }
    #[inline]
    fn write_u8(&mut self, v: u8) {
        self.0 = fold(self.0 ^ v as u64);
    }
    #[inline]
    fn write_u16(&mut self, v: u16) {
        self.0 = fold(self.0 ^ v as u64);
    }
    #[inline]
    fn write_u32(&mut self, v: u32) {
        self.0 = fold(self.0 ^ v as u64);
    }
    #[inline]
    fn write_u64(&mut self, v: u64) {
        self.0 = fold(self.0 ^ v);
    }
    #[inline]
    fn write_usize(&mut self, v: usize) {
        self.0 = fold(self.0 ^ v as u64);
    }
    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }
}

pub const K_OBJ: u8 = 0;
pub const K_ARR: u8 = 1;
pub const K_FUN: u8 = 2;
pub const K_BOUND: u8 = 3;
pub const K_NATIVE: u8 = 4;
pub const K_GEN: u8 = 5;
/// A record the interpreter carries but cannot operate on.
pub const K_OPAQUE: u8 = 6;
pub const K_MAP: u8 = 7;
pub const K_SLOTS: u8 = 8;
pub const K_STR: u8 = 9;
pub const K_SYM: u8 = 10;
pub const K_CELL: u8 = 11;
/// A BigInt: its value tagged as text, its bytes the provider's encoding.
pub const K_BIG: u8 = 12;
pub const K_FWD: u8 = 15;
/// A string's header bit (in the capacity field, which text does not use):
/// its bytes are ASCII, so a code unit is a byte.
pub const S_ASCII: u64 = 1 << 48;
#[inline(always)]
pub unsafe fn ascii(v: V) -> bool {
    *ptr(v) & S_ASCII != 0
}

/// Words between the two header words and the inline slots, by kind.
pub const FIXED: [usize; 8] = [0, 2, 4, 3, 2, 6, 0, 2];
pub const F_PROTO: u64 = 1;
pub const F_NOEXT: u64 = 2;
pub const F_CLASS: u64 = 4;
pub const F_CTOR: u64 = 8;
pub const F_OWN: u64 = 16;
pub const F_INTERNED: u64 = 32;
pub const F_DERIVED: u64 = 64;
/// A generator that an async function's frame became.
pub const F_ASYNC: u64 = 128;
/// A plain record that is one of the realm's class prototypes.
pub const F_REALM: u64 = F_INTERNED;
/// A plain record that is a module namespace.
pub const F_NAMESPACE: u64 = F_DERIVED;

pub const A_ACCESSOR: u8 = 1;
pub const A_READONLY: u8 = 2;
pub const A_HIDDEN: u8 = 4;
pub const A_FIXED: u8 = 8;

/// Word offsets within a function record.
pub const FUN_BODY: usize = 2;
pub const FUN_NAME: usize = 3;
pub const FUN_INFO: usize = 4;
pub const FUN_INSTANCES: usize = 5;
pub const FUN_UPVALUES: usize = 6;

#[inline(always)]
pub unsafe fn ptr(v: V) -> *mut u64 {
    (v & ((1 << 48) - 1)) as *mut u64
}
#[inline(always)]
pub fn obj(p: *mut u64) -> V {
    T_OBJ | p as u64
}
#[inline(always)]
pub fn strv(p: *mut u64) -> V {
    T_STR | p as u64
}
#[inline(always)]
pub fn header(shape: u32, kind: u8, flags: u64, cap: usize) -> u64 {
    shape as u64 | (kind as u64) << 32 | flags << 40 | (cap as u64) << 48
}
#[inline(always)]
pub unsafe fn kind_of(p: *mut u64) -> u8 {
    (*p >> 32) as u8
}
#[inline(always)]
pub unsafe fn is_kind(v: V, kind: u8) -> bool {
    is_obj(v) && kind_of(ptr(v)) == kind
}
#[inline(always)]
pub unsafe fn inline_cap(p: *mut u64) -> usize {
    if kind_of(p) == K_FUN {
        0
    } else {
        (*p >> 48) as usize
    }
}

pub struct Shape {
    pub parent: u32,
    pub key: u32,
    pub attrs: u8,
    pub kind: u8,
    pub cap: u16,
    pub count: u32,
    pub proto: V,
    pub trans: Vec<(u32, u8, u32)>,
    pub table: Option<Box<HashMap<u32, (u32, u8)>>>,
    /// The shape's keys, nearest first, and after them each key's slot and
    /// attributes; made at the shape's first lookup.
    pub keys: Option<Box<[u32]>>,
    /// A function of this shape was found to hold no field initializer,
    /// which every record of the shape then lacks.
    pub fieldless: bool,
}

/// A shape of at most this many keys is probed in the list of them.
const LISTED: u32 = 32;

/// The index of the first of `keys` equal to `atom`. The list's length is a
/// multiple of four.
#[cfg(target_arch = "x86_64")]
#[inline]
fn find(keys: &[u32], atom: u32) -> Option<usize> {
    use core::arch::x86_64::*;
    assert!(keys.len() % 4 == 0);
    // SAFETY: SSE2 is part of every x86-64 processor, and each load reads
    // four keys that lie inside the slice, whose length is a multiple of
    // four.
    unsafe {
        let needle = _mm_set1_epi32(atom as i32);
        let mut at = 0;
        while at < keys.len() {
            let four = _mm_loadu_si128(keys.as_ptr().add(at) as *const __m128i);
            let hit = _mm_movemask_ps(_mm_castsi128_ps(_mm_cmpeq_epi32(four, needle)));
            if hit != 0 {
                return Some(at + hit.trailing_zeros() as usize);
            }
            at += 4;
        }
        None
    }
}
#[cfg(not(target_arch = "x86_64"))]
#[inline]
fn find(keys: &[u32], atom: u32) -> Option<usize> {
    find_each(keys, atom)
}
/// The same answer a key at a time: what a machine without the vector
/// compare runs, and what the vector form is held to.
#[cfg_attr(target_arch = "x86_64", allow(dead_code))]
pub fn find_each(keys: &[u32], atom: u32) -> Option<usize> {
    keys.iter().position(|&k| k == atom)
}
/// The vector form's answer, for the test that holds it to `find_each`.
pub fn find_listed(keys: &[u32], atom: u32) -> Option<usize> {
    find(keys, atom)
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Frame {
    pub ret_pc: *mut u64,
    pub regs: *mut V,
    pub dst: *mut V,
    pub closure: V,
    pub argc: u64,
}

/// A function's translated code and what a call needs to know of it.
#[repr(C)]
pub struct Body {
    /// The function's source text, as its last creation gave it (a
    /// permanent string), or undefined.
    pub source: V,
    pub code: *mut u64,
    pub nregs: u32,
    /// Registers below this are read before they are written on some path,
    /// so a call fills those its arguments do not reach.
    pub fill: u32,
    pub entry_cost: u32,
    pub keep_args: bool,
    pub index: u32,
    pub words: u32,
    /// Start, end and handler as word offsets, the register that takes the
    /// thrown value, and the handler block's fuel.
    pub handlers: Vec<[u32; 5]>,
    /// For each word of code, its instruction's index, and for each
    /// instruction the registers live after it.
    pub inst_of: Vec<u32>,
    pub live: Vec<u64>,
    pub after: Vec<u64>,
    pub live_words: usize,
    /// For each instruction of the artifact, whether no word was emitted.
    pub elided: Vec<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Running,
    Done,
    Thrown,
    Fuel,
    Heap,
    /// A block's charge passed the fuel left: the run continues an
    /// instruction at a time.
    Step,
    /// The program used something this interpreter leaves out.
    LeftOut,
}

pub type Native = unsafe fn(&mut Vm, V, *mut V, usize) -> Result<V, V>;

pub struct Vm {
    pub regs: *mut V,
    pub fp: *mut Frame,
    pub top: *mut u64,
    pub limit: *mut u64,
    pub globals: *mut V,
    pub fuel: i64,
    pub epoch: u32,
    pub stack_limit: *mut V,
    pub count: u64,
    pub allocations: u64,
    pub read_hits: u64,
    pub counting: bool,
    pub pc: *mut u64,
    pub status: Status,
    /// Where a run leaves its answer: a slot of its own, written while
    /// the realm is borrowed.
    pub result: *mut V,
    pub thrown: V,
    /// What a nested run does: the dispatcher of the configuration in use.
    pub runner: unsafe fn(*mut Vm, *mut u64),
    /// The same configuration charging fuel by the cost table.
    pub stepper: unsafe fn(*mut Vm, *mut u64),
    pub fast: unsafe fn(*mut Vm, *mut u64),
    pub halt: *mut u64,
    pub ctor_fix: *mut u64,
    pub gen_fix: *mut u64,
    pub shapes: Vec<Shape>,
    pub roots: HashMap<(V, u8, u16), u32>,
    pub atoms: HashMap<Vec<u8>, u32>,
    /// For names lately asked for, the address the bytes were read from
    /// and the atom found: an address is compared, never read through.
    pub recent: Box<[(usize, u32); 256]>,
    pub atom_values: Vec<V>,
    pub natives: Vec<(Native, &'static str)>,
    /// For each built-in, what is checked as it is called (none for most):
    /// `CHECK_PROXY`, it reads a record's own properties, prototype or
    /// extensibility, and the floor's proxies trap only reads, stores and
    /// `in`, so it refuses a proxy; `CHECK_OBJECT`, its first argument must
    /// be an object (`Reflect`'s targets); `CHECK_COERCIBLE`, its receiver
    /// must not be undefined or null (string methods).
    pub checks: Vec<u8>,
    pub native_values: Vec<V>,
    pub object_proto: V,
    pub function_proto: V,
    pub array_proto: V,
    pub string_proto: V,
    pub generator_proto: V,
    pub array_shape: u32,
    /// The shape a closure is made with, once one has been made; `u32::MAX`
    /// before.
    pub function_shape: u32,
    /// The shape of `{ value, done }`, once one has been made; `u32::MAX`
    /// before.
    pub result_shape: u32,
    pub typeof_names: [V; 8],
    pub length_atom: u32,
    pub prototype_atom: u32,
    pub constructor_atom: u32,
    pub name_atom: u32,
    pub value_atom: u32,
    pub done_atom: u32,
    pub next_atom: u32,
    pub iterator_atom: u32,
    pub has_instance_atom: u32,
    /// The hidden key under which a class holds the function that sets
    /// its fields.
    pub init_atom: u32,
    pub global_list: Vec<V>,
    pub bodies: Vec<Box<Body>>,
    pub code: Vec<u64>,
    pub cost: Vec<u8>,
    pub suffix: Vec<u16>,
    pub lit_shapes: Vec<Vec<u32>>,
    pub arena: *mut u64,
    pub arena_words: usize,
    pub space: usize,
    pub half: *mut u64,
    pub perm_top: *mut u64,
    pub perm_end: *mut u64,
    pub stack: *mut V,
    pub stack_words: usize,
    pub frames: *mut Frame,
    /// The last frame a call may take: past it, a call is a RangeError.
    pub frames_limit: *mut Frame,
    pub mem_checked: bool,
    pub refused: bool,
    /// What a run stopped for want of.
    pub left_out: String,
    /// The errors this interpreter raised itself, a program's own throws
    /// apart.
    pub raised: u64,
    pub budget_words: usize,
    pub gc_mode: u8,
    pub collections: u64,
    pub copied: u64,
    pub misses: u64,
    /// The quickened form a read's miss came from.
    pub was: u16,
    /// Recent lookups a shape's own keys answer: shape, key, slot code and
    /// the epoch, for the sites of many shapes.
    pub probes: Box<[[u32; 4]; PROBES]>,
    /// Reads by a computed key that a prototype's data slot answered: the
    /// shape and the marked key in one word, the slot, and the epoch.
    pub far: Box<[[u64; 3]; FAR]>,
    /// Stores by a computed key that added a property in an inline slot of
    /// a plain record: the shape, the key's atom, the shape it became, the
    /// epoch, the slot, and the prototypes the slow path walks and charges.
    pub adds: Box<[[u32; 6]; FAR]>,
    /// Functions found to answer `instanceof` by the realm's own walk to
    /// their own `prototype` slot: the shape, the epoch, and the slot.
    pub instances: Box<[[u32; 3]; INSTANCES]>,
    /// Instructions run, by their first word's number, when counting.
    pub ops: Box<[u64; 256]>,
    pub exports: Vec<(String, u32)>,
    pub export_fns: Vec<V>,
    /// Values a built-in holds across an allocation.
    pub scratch: Vec<V>,
    /// Built-in members found by name, or found absent.
    pub members: HashMap<(u32, u32), Option<V>>,
    /// Each error class's prototype, by its name's atom.
    pub error_protos: Vec<(u32, V)>,
    /// The microtask queue: jobs not yet run.
    pub jobs: Vec<V>,
    /// Each regexp's flags and program, and the index of each source and
    /// flags compiled.
    pub regexps: Vec<(u8, Vec<u8>)>,
    pub regexp_index: HashMap<(Vec<u8>, Vec<u8>), usize>,
    pub symbol_registry: Vec<(Vec<u8>, V)>,
    pub block_fuel: bool,
    pub block_fuel_configured: bool,
    pub step_from: bool,
    pub empty_body: *const Body,
    /// The generators running, innermost last.
    pub generators: Vec<V>,
    pub resume_kind: i32,
    pub threshold_words: usize,
    pub live_words: usize,
    /// The instruction each built-in that began a nested run was called at.
    pub nested: Vec<*mut u64>,
    pub perm_base: *mut u64,
    /// When not zero, the words allocated between collections: a test's
    /// way to collect often.
    pub stress_words: usize,
    /// The session's random stream: its seed, and the draws taken.
    pub random_seed: [u8; 32],
    pub random_position: u64,
    /// Work items below a unit's worth, carried to the next charge.
    pub work_carry: u64,
    /// Words a reservation paid for that no allocation has used yet.
    pub reserved: usize,
    /// Words allocated past their reservation: charged when the
    /// instruction ends.
    pub unpaid: usize,
    /// The rest of a block given back to a charge: the run continues by
    /// steps when the instruction ends.
    pub step_owed: bool,
    /// Where the collection schedule next collects: allocation alone
    /// fixes it, never the limit.
    pub gc_at: *mut u64,
    /// The work done, counted where it is done (words allocated and
    /// collected, elements and code units read, matcher steps), for the
    /// check that fuel bounds it; and the most words in use.
    pub work: std::cell::Cell<u64>,
    pub peak_words: usize,
    pub walked: usize,
    /// The built-ins an array's plain iteration is: `values` and the
    /// array iterator's `next`, by their numbers; and the atom the array
    /// iterator prototype is kept under.
    pub iteration_ids: (usize, usize),
    pub iterator_proto_atom: u32,
    /// The prototypes of numbers, booleans, BigInts and symbols, made when
    /// a program first names one.
    pub prim_protos: [V; 4],
    /// The host of the run in progress, given by its caller.
    pub host: Option<*mut (dyn exact_js_vm_api::Host + 'static)>,
    /// Requests posted and not yet delivered, with the promise each
    /// settles; the next request's number.
    pub pending: Vec<(u64, V)>,
    pub next_request: u64,
    /// `js/vm`'s built-in members by `group.name`, read when the floor
    /// first lacks one.
    pub vm_names: Option<std::collections::HashSet<Vec<u8>>>,
}

/// Work items a unit of fuel pays for, beyond its instruction.
pub const PER_UNIT: u64 = 16;
/// The records of a prototype chain a read walks within its instruction's
/// unit.
pub const WALK_FREE: usize = 8;

impl Drop for Vm {
    fn drop(&mut self) {
        let free = |p: *mut u64, words: usize| {
            let layout = std::alloc::Layout::from_size_align(words * 8, 16).unwrap();
            // SAFETY: each area was allocated by `alloc_words` at this size.
            unsafe { std::alloc::dealloc(p as *mut u8, layout) }
        };
        free(self.arena, self.arena_words);
        free(self.perm_base, 4 << 20);
        free(self.stack, self.stack_words);
        free(self.frames as *mut u64, 5 << 16);
        // SAFETY: the slot was boxed when the realm was made.
        drop(unsafe { Box::from_raw(self.result) });
    }
}

pub const PROBES: usize = 4096;
/// Marks a table key as a lookup for a store: an own writable slot.
pub const STORES: u32 = 1 << 31;
/// Marks a table key as a read by a computed key: a plain record's own
/// data slot under a text or a symbol that is no index.
pub const KEYED: u32 = 1 << 30;
pub const FAR: usize = 256;
pub const INSTANCES: usize = 64;
#[inline(always)]
pub fn far(shape: u32, key: u32) -> usize {
    probe(shape, key) & (FAR - 1)
}
#[inline(always)]
pub fn probe(shape: u32, atom: u32) -> usize {
    (shape.wrapping_mul(0x9e37_79b1) ^ atom.wrapping_mul(0x85eb_ca6b)) as usize >> 20 & (PROBES - 1)
}

pub fn alloc_words(words: usize) -> *mut u64 {
    let layout = std::alloc::Layout::from_size_align(words * 8, 16).unwrap();
    // SAFETY: the layout has nonzero size.
    let p = unsafe { std::alloc::alloc_zeroed(layout) } as *mut u64;
    assert!(!p.is_null());
    p
}

impl Vm {
    pub fn lookup(&mut self, shape: u32, atom: u32) -> Option<(u32, u8)> {
        let s = &self.shapes[shape as usize];
        if s.count == 0 {
            return None;
        }
        if s.count <= LISTED {
            if s.keys.is_none() {
                // The chain's keys from this shape up, then the list padded
                // to four with its first key, which changes no first match.
                let n = (s.count as usize).next_multiple_of(4);
                let mut list = vec![s.key; 2 * n];
                let (mut at, mut i) = (shape, 0);
                while self.shapes[at as usize].count > 0 {
                    let k = &self.shapes[at as usize];
                    list[i] = k.key;
                    list[n + i] = (k.count - 1) | (k.attrs as u32) << 24;
                    at = k.parent;
                    i += 1;
                }
                self.shapes[shape as usize].keys = Some(list.into_boxed_slice());
            }
            let list = self.shapes[shape as usize].keys.as_deref().unwrap();
            let n = list.len() / 2;
            let v = list[n + find(&list[..n], atom)?];
            return Some((v & 0xff_ffff, (v >> 24) as u8));
        }
        if s.count > 8 {
            if s.table.is_none() {
                let (parent, key, count, attrs) = (s.parent, s.key, s.count, s.attrs);
                let t = if self.shapes[parent as usize].table.is_some() {
                    // A record growing key by key: the shape takes its
                    // parent's table and adds its own key, so a record of n
                    // keys builds its tables in O(n), not O(n²). The parent
                    // builds its own again if a record of it reads.
                    let mut t = self.shapes[parent as usize].table.take().unwrap();
                    t.insert(key, (count - 1, attrs));
                    t
                } else {
                    let mut t = HashMap::default();
                    let mut at = shape;
                    while self.shapes[at as usize].count > 0 {
                        let n = &self.shapes[at as usize];
                        t.entry(n.key).or_insert((n.count - 1, n.attrs));
                        at = n.parent;
                    }
                    Box::new(t)
                };
                self.shapes[shape as usize].table = Some(t);
            }
            return self.shapes[shape as usize]
                .table
                .as_ref()
                .unwrap()
                .get(&atom)
                .copied();
        }
        let mut at = shape;
        loop {
            let n = &self.shapes[at as usize];
            if n.count == 0 {
                return None;
            }
            if n.key == atom {
                return Some((n.count - 1, n.attrs));
            }
            at = n.parent;
        }
    }
    pub fn root_shape(&mut self, proto: V, kind: u8, cap: usize) -> u32 {
        if let Some(&s) = self.roots.get(&(proto, kind, cap as u16)) {
            return s;
        }
        let id = self.shapes.len() as u32;
        self.shapes.push(Shape {
            parent: id,
            key: u32::MAX,
            attrs: 0,
            kind,
            cap: cap as u16,
            count: 0,
            proto,
            trans: vec![],
            table: None,
            keys: None,
            fieldless: false,
        });
        self.roots.insert((proto, kind, cap as u16), id);
        if is_obj(proto) {
            // SAFETY: an object value names a live record.
            unsafe { *ptr(proto) |= F_PROTO << 40 };
        }
        id
    }
    pub fn transition(&mut self, shape: u32, atom: u32, attrs: u8) -> u32 {
        let s = &self.shapes[shape as usize];
        if let Some(&(_, _, to)) = s.trans.iter().find(|t| t.0 == atom && t.1 == attrs) {
            return to;
        }
        let id = self.shapes.len() as u32;
        let (kind, cap, count, proto) = (s.kind, s.cap, s.count, s.proto);
        self.shapes.push(Shape {
            parent: shape,
            key: atom,
            attrs,
            kind,
            cap,
            count: count + 1,
            proto,
            trans: vec![],
            table: None,
            keys: None,
            fieldless: false,
        });
        self.shapes[shape as usize].trans.push((atom, attrs, id));
        id
    }
    /// The keys of a shape, oldest first, the walk charged first.
    pub unsafe fn charged_keys(&mut self, shape: u32) -> Result<Vec<(u32, u8)>, V> {
        let n = self.shapes[shape as usize].count as u64;
        self.visit(n)?;
        self.counted(n);
        Ok(self.keys(shape))
    }
    /// The keys of a shape, oldest first.
    pub fn keys(&self, shape: u32) -> Vec<(u32, u8)> {
        let mut out = vec![];
        let mut at = shape;
        while self.shapes[at as usize].count > 0 {
            let n = &self.shapes[at as usize];
            out.push((n.key, n.attrs));
            at = n.parent;
        }
        out.reverse();
        out
    }
    /// Forgets the root table's keys, which a collection has moved.
    pub fn rebuild_roots(&mut self) {
        self.roots.clear();
        for (i, s) in self.shapes.iter().enumerate() {
            if s.count == 0 {
                self.roots
                    .entry((s.proto, s.kind, s.cap))
                    .or_insert(i as u32);
            }
        }
    }

    pub fn atom(&mut self, name: &[u8]) -> u32 {
        // A name is asked for again and again from the same place (a
        // built-in's own literal): the atom last found for bytes at this
        // address is the answer where its name is these bytes.
        let at = name.as_ptr() as usize;
        let slot = at.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> (usize::BITS - 8);
        let (was, a) = self.recent[slot];
        if was == at {
            // SAFETY: `a` was found for a name, so its value is that name's
            // permanent string, which is never moved or changed.
            let known = unsafe { self.bytes(self.atom_values[a as usize]) };
            if known.len() == name.len() && known.iter().zip(name).all(|(x, y)| x == y) {
                return a;
            }
        }
        let a = match self.atoms.get(name) {
            Some(&a) => a,
            None => {
                let a = self.atom_values.len() as u32;
                // SAFETY: the permanent area holds every interned name.
                let s = unsafe { self.perm_string(name, a) };
                self.atoms.insert(name.to_vec(), a);
                self.atom_values.push(s);
                a
            }
        };
        self.recent[slot] = (at, a);
        a
    }
    unsafe fn perm_string(&mut self, bytes: &[u8], atom: u32) -> V {
        let words = 2 + bytes.len().div_ceil(8);
        let p = self.perm_top;
        assert!(p.add(words) <= self.perm_end, "permanent area full");
        self.perm_top = p.add(words);
        self.perm_pressure();
        *p = header(atom + 1, K_STR, F_INTERNED, 0) | if bytes.is_ascii() { S_ASCII } else { 0 };
        *p.add(1) = bytes.len() as u64;
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p.add(2) as *mut u8, bytes.len());
        strv(p)
    }
    /// Past seven eighths of the permanent area (the names a program has
    /// made, the built-ins it has read), the run stops at the heap limit at
    /// its next allocation; the last eighth is the margin until then.
    pub unsafe fn perm_pressure(&mut self) {
        let size = self.perm_end.offset_from(self.perm_base) as usize;
        if self.perm_top > self.perm_end.sub(size / 8) {
            self.refused = true;
            self.limit = self.top;
        }
    }
    pub fn intern(&mut self, name: &[u8]) -> V {
        let a = self.atom(name);
        self.atom_values[a as usize]
    }
    pub unsafe fn bytes<'a>(&self, s: V) -> &'a [u8] {
        let p = ptr(s);
        std::slice::from_raw_parts(p.add(2) as *const u8, *p.add(1) as usize)
    }
    /// The atom a string or symbol names as a property key.
    pub unsafe fn atom_of(&mut self, key: V) -> u32 {
        let p = ptr(key);
        let a = *p as u32;
        if a != 0 {
            return a - 1;
        }
        let name = self.bytes(key).to_vec();
        self.atom(&name)
    }

    #[inline(always)]
    pub unsafe fn alloc(&mut self, words: usize) -> *mut u64 {
        if self.counting {
            self.allocations += 1;
        }
        let p = self.top;
        let end = p.add(words);
        if self.mem_checked && end > self.arena.add(self.space + self.budget_words) {
            self.refused = true;
        }
        self.top = end;
        self.counted(words as u64);
        #[cfg(feature = "work")]
        {
            let used = end.offset_from(self.arena.add(self.space)) as usize;
            if used > self.peak_words {
                self.peak_words = used;
            }
        }
        if words > self.reserved {
            self.unpaid += words - self.reserved;
            self.reserved = 0;
        } else {
            self.reserved -= words;
        }
        p
    }
    pub unsafe fn new_object(&mut self, shape: u32) -> V {
        let s = &self.shapes[shape as usize];
        let (kind, cap) = (s.kind, s.cap as usize);
        let words = 2 + FIXED[kind as usize] + cap;
        let p = self.alloc(words);
        *p = header(shape, kind, 0, cap);
        for i in 1..words {
            *p.add(i) = UNDEF;
        }
        obj(p)
    }
    pub unsafe fn plain(&mut self) -> V {
        let shape = self.root_shape(self.object_proto, K_OBJ, 4);
        self.new_object(shape)
    }
    pub unsafe fn new_array(&mut self, cap: usize) -> V {
        let p = self.alloc(4);
        *p = header(self.array_shape, K_ARR, 0, 0);
        *p.add(1) = UNDEF;
        *p.add(2) = UNDEF;
        *p.add(3) = 0;
        let a = obj(p);
        if cap > 0 {
            let e = self.new_slots(cap);
            *p.add(2) = e;
        }
        a
    }
    pub unsafe fn new_slots(&mut self, cap: usize) -> V {
        let p = self.alloc(2 + cap);
        *p = header(0, K_SLOTS, 0, 0);
        *p.add(1) = cap as u64;
        for i in 0..cap {
            *p.add(2 + i) = UNDEF;
        }
        obj(p)
    }
    pub unsafe fn new_string(&mut self, bytes: &[u8]) -> V {
        if !bytes.is_ascii() {
            // A surrogate pair a concatenation put side by side is written
            // as its code point; the result is shorter, so the room holds.
            if let Some(c) = crate::wtf8::canonical(bytes) {
                return self.new_string(&c);
            }
        }
        let words = 2 + bytes.len().div_ceil(8);
        let p = self.alloc(words);
        *p = header(0, K_STR, 0, 0) | if bytes.is_ascii() { S_ASCII } else { 0 };
        *p.add(1) = bytes.len() as u64;
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p.add(2) as *mut u8, bytes.len());
        strv(p)
    }
    pub unsafe fn new_cell(&mut self, v: V) -> V {
        let p = self.alloc(2);
        *p = header(0, K_CELL, 0, 0);
        *p.add(1) = v;
        obj(p)
    }
    pub unsafe fn array_len(&self, a: V) -> usize {
        *ptr(a).add(3) as usize
    }
    /// Counts `n` items of work done, for the check that fuel bounds it.
    #[inline(always)]
    pub fn counted(&self, n: u64) {
        #[cfg(feature = "work")]
        self.work.set(self.work.get() + n);
        let _ = n;
    }
    pub unsafe fn array_get(&self, a: V, i: usize) -> V {
        self.counted(1);
        *ptr(*ptr(a).add(2)).add(2 + i)
    }
    pub unsafe fn array_push(&mut self, a: V, v: V) {
        let p = ptr(a);
        let len = *p.add(3) as usize;
        let e = *p.add(2);
        let cap = if e == UNDEF {
            0
        } else {
            *ptr(e).add(1) as usize
        };
        if len == cap {
            let n = self.new_slots((cap * 2).max(4));
            let p = ptr(a);
            if cap > 0 {
                std::ptr::copy_nonoverlapping(ptr(e).add(2), ptr(n).add(2), len);
            }
            *p.add(2) = n;
        }
        let p = ptr(a);
        *ptr(*p.add(2)).add(2 + len) = v;
        *p.add(3) = (len + 1) as u64;
    }
    pub unsafe fn array_from(&mut self, items: &[V]) -> V {
        let a = self.new_array(items.len());
        let p = ptr(a);
        if !items.is_empty() {
            std::ptr::copy_nonoverlapping(items.as_ptr(), ptr(*p.add(2)).add(2), items.len());
        }
        *p.add(3) = items.len() as u64;
        a
    }

    pub unsafe fn slot(&self, p: *mut u64, index: u32) -> *mut V {
        let cap = inline_cap(p);
        if (index as usize) < cap {
            p.add(2 + FIXED[kind_of(p) as usize] + index as usize)
        } else {
            ptr(*p.add(1)).add(2 + index as usize - cap)
        }
    }
    /// A slot as a cache holds it: a word offset in the record, or the
    /// complement of an index in the overflow record.
    pub unsafe fn slot_code(&self, p: *mut u64, index: u32) -> i32 {
        let cap = inline_cap(p);
        if (index as usize) < cap {
            (2 + FIXED[kind_of(p) as usize] + index as usize) as i32
        } else {
            !((index as usize - cap) as i32)
        }
    }
    pub unsafe fn proto_of(&self, v: V) -> V {
        if is_obj(v) {
            self.shapes[*ptr(v) as u32 as usize].proto
        } else if is_str(v) && kind_of(ptr(v)) == K_STR {
            self.string_proto
        } else {
            // A number's, boolean's, BigInt's or symbol's prototype, once
            // the program has named it.
            let i = if is_num(v) {
                0
            } else if v >> 48 == T_BOOL >> 48 {
                1
            } else if is_str(v) && kind_of(ptr(v)) == K_BIG {
                2
            } else if is_str(v) {
                3
            } else {
                return self.object_proto;
            };
            match self.prim_protos[i] {
                UNDEF => self.object_proto,
                p => p,
            }
        }
    }
    /// Makes a function's lazy own properties, so a shape read after this
    /// is the one its lookups answer from.
    #[inline]
    pub unsafe fn settle_own(&mut self, o: V) {
        if is_obj(o) {
            let p = ptr(o);
            if matches!(kind_of(p), K_FUN | K_NATIVE) && *p & (F_OWN << 40) == 0 {
                if kind_of(p) == K_FUN {
                    self.function_own(o);
                } else {
                    self.native_own(o);
                }
            }
        }
    }
    /// An own property's slot and attributes.
    pub unsafe fn own(&mut self, o: V, atom: u32) -> Option<(*mut V, u8, u32)> {
        let p = ptr(o);
        if matches!(kind_of(p), K_FUN | K_NATIVE) && *p & (F_OWN << 40) == 0 {
            if kind_of(p) == K_FUN {
                self.function_own(o);
            } else {
                self.native_own(o);
            }
        }
        let (index, attrs) = self.lookup(*p as u32, atom)?;
        Some((self.slot(ptr(o), index), attrs, index))
    }
    /// Gives a function its own `length` and `name`, and the `prototype`
    /// object a constructor has, when it is first looked into.
    unsafe fn function_own(&mut self, f: V) {
        *ptr(f) |= F_OWN << 40;
        self.function_name_length(f);
        if *ptr(f) & (F_CTOR << 40) != 0 {
            let proto = self.plain();
            self.add(proto, self.constructor_atom, A_HIDDEN, f);
            self.add(f, self.prototype_atom, A_HIDDEN, proto);
        }
    }
    /// A built-in function's `name`, and its `length` where the core's
    /// tables give it, as own properties.
    unsafe fn native_own(&mut self, f: V) {
        *ptr(f) |= F_OWN << 40;
        if let Some(n) = crate::objects::native_length(self, f) {
            self.add(f, self.length_atom, A_HIDDEN | A_READONLY, int(n));
        }
        let full = self.bytes(*ptr(f).add(3)).to_vec();
        let last = match full.split(|&c| c == b'.').nth(1) {
            Some(_) => full.splitn(2, |&c| c == b'.').nth(1).unwrap().to_vec(),
            None => full,
        };
        let name = self.intern(&last);
        self.add(f, self.name_atom, A_HIDDEN | A_READONLY, name);
    }
    /// A function's `length` and `name` as own properties, read-only and
    /// configurable.
    pub unsafe fn function_name_length(&mut self, f: V) {
        let p = ptr(f);
        let length = int(as_int(*p.add(FUN_INFO)) >> 1);
        let n = *p.add(FUN_NAME);
        let name = if is_str(n) { n } else { self.intern(b"") };
        self.add(f, self.length_atom, A_HIDDEN | A_READONLY, length);
        self.add(f, self.name_atom, A_HIDDEN | A_READONLY, name);
    }
    /// Adds a property the record does not have.
    pub unsafe fn add(&mut self, o: V, atom: u32, attrs: u8, v: V) {
        let p = ptr(o);
        let shape = *p as u32;
        let next = self.transition(shape, atom, attrs);
        let index = self.shapes[shape as usize].count as usize;
        let cap = inline_cap(p);
        if index >= cap {
            let over = *p.add(1);
            let have = if over == UNDEF {
                0
            } else {
                *ptr(over).add(1) as usize
            };
            if index - cap >= have {
                let n = self.new_slots((have * 2).max(4));
                let p = ptr(o);
                if have > 0 {
                    std::ptr::copy_nonoverlapping(ptr(over).add(2), ptr(n).add(2), have);
                }
                *p.add(1) = n;
            }
        }
        let p = ptr(o);
        *p = (*p & !0xffff_ffff) | next as u64;
        *self.slot(p, index as u32) = v;
        if *p & (F_PROTO << 40) != 0 {
            self.epoch += 1;
        }
    }
    /// Defines or redefines an own property.
    pub unsafe fn define(&mut self, o: V, atom: u32, attrs: u8, v: V) {
        match self.own(o, atom) {
            Some((slot, old, _)) if old == attrs => *slot = v,
            Some(_) => {
                // The shape is rebuilt with the new attributes in place.
                let p = ptr(o);
                let keys = self.keys(*p as u32);
                let s = &self.shapes[*p as u32 as usize];
                let mut shape = self.root_shape(s.proto, s.kind, s.cap as usize);
                for (k, a) in keys {
                    shape = self.transition(shape, k, if k == atom { attrs } else { a });
                }
                let p = ptr(o);
                *p = (*p & !0xffff_ffff) | shape as u64;
                let (index, _) = self.lookup(shape, atom).unwrap();
                *self.slot(p, index) = v;
                self.epoch += 1;
            }
            None => self.add(o, atom, attrs, v),
        }
    }
    pub unsafe fn set_proto(&mut self, o: V, proto: V) {
        let p = ptr(o);
        let keys = self.keys(*p as u32);
        let s = &self.shapes[*p as u32 as usize];
        let mut shape = self.root_shape(proto, s.kind, s.cap as usize);
        for (k, a) in keys {
            shape = self.transition(shape, k, a);
        }
        let p = ptr(o);
        *p = (*p & !0xffff_ffff) | shape as u64;
        self.epoch += 1;
    }
    /// Finds a property along the prototype chain.
    pub unsafe fn find(&mut self, recv: V, atom: u32) -> Option<(V, *mut V, u8, u32)> {
        let mut o = if is_obj(recv) {
            recv
        } else {
            self.proto_of(recv)
        };
        while is_obj(o) {
            if let Some((slot, attrs, index)) = self.own(o, atom) {
                return Some((o, slot, attrs, index));
            }
            o = self.shapes[*ptr(o) as u32 as usize].proto;
        }
        None
    }
    /// `find`, each record of the chain past the first `WALK_FREE` read
    /// charged; `walked` says how deep the find went. A read site caches
    /// no deeper read, so the charge is the same whether a site is cold or
    /// warm.
    pub unsafe fn find_charged(
        &mut self,
        recv: V,
        atom: u32,
    ) -> Result<Option<(V, *mut V, u8, u32)>, V> {
        let mut o = if is_obj(recv) {
            recv
        } else {
            self.proto_of(recv)
        };
        self.walked = 0;
        while is_obj(o) {
            self.walked += 1;
            self.counted(1);
            if self.walked > WALK_FREE {
                self.visit(1)?;
            }
            if let Some((slot, attrs, index)) = self.own(o, atom) {
                return Ok(Some((o, slot, attrs, index)));
            }
            o = self.shapes[*ptr(o) as u32 as usize].proto;
        }
        Ok(None)
    }
    /// A refusal for what this interpreter leaves out: not an error of
    /// the program's, so no handler sees it.
    pub fn leaves_out(&mut self, what: &str) -> V {
        self.left_out = what.to_string();
        self.status = Status::LeftOut;
        HOLE
    }
    /// An error record; a message that begins with an error class's name
    /// is of that class, any other a `TypeError`.
    pub unsafe fn type_error(&mut self, text: &str) -> V {
        self.raised += 1;
        let (class, message) = match text.split_once(": ") {
            Some((c, m)) if crate::objects::ERRORS.contains(&c) => (c, m),
            _ => ("TypeError", text),
        };
        self.error_object(class.as_bytes(), message.as_bytes())
    }
    pub unsafe fn truthy(&self, v: V) -> bool {
        if v >> 48 == T_BOOL >> 48 {
            v & 1 != 0
        } else if is_int(v) {
            as_int(v) != 0
        } else if is_dbl(v) {
            let f = f64::from_bits(v);
            f != 0. && !f.is_nan()
        } else if is_str(v) {
            match kind_of(ptr(v)) {
                K_STR => *ptr(v).add(1) != 0,
                K_BIG => !self.big_zero(v),
                _ => true,
            }
        } else {
            is_obj(v)
        }
    }
    pub unsafe fn strict_eq(&self, a: V, b: V) -> bool {
        if a == b {
            return !(is_dbl(a) && f64::from_bits(a).is_nan());
        }
        if is_num(a) && is_num(b) {
            return to_f64(a) == to_f64(b);
        }
        if is_str(a) && is_str(b) {
            let (p, q) = (ptr(a), ptr(b));
            if kind_of(p) == K_BIG && kind_of(q) == K_BIG {
                return self.bytes(a) == self.bytes(b);
            }
            if kind_of(p) != K_STR || kind_of(q) != K_STR {
                return false;
            }
            if *p & *q & (F_INTERNED << 40) != 0 {
                return false;
            }
            return self.bytes(a) == self.bytes(b);
        }
        false
    }
    pub unsafe fn describe(&self, v: V) -> String {
        if is_num(v) {
            format!("{}", to_f64(v))
        } else if v == UNDEF {
            "undefined".into()
        } else if v == NULL {
            "null".into()
        } else if v >> 48 == T_BOOL >> 48 {
            format!("{}", v & 1 != 0)
        } else if is_str(v) && kind_of(ptr(v)) == K_STR {
            String::from_utf8_lossy(self.bytes(v)).into_owned()
        } else if is_str(v) {
            "symbol".into()
        } else if is_obj(v) {
            format!("[record kind {}]", kind_of(ptr(v)))
        } else {
            "hole".into()
        }
    }
}
