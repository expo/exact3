//! The floor's own image: a realm at a turn boundary as words, its heap in
//! relative words (an arena reference is its offset from the live half's
//! start, a permanent one its offset from the permanent area's start plus
//! `PERM`), followed by the tables beside the heap. A restore reads it into
//! a fresh realm with the artifact's code loaded afresh, as a fork copies a
//! live realm; the two are the same realm, word for word.
use crate::heap::*;
use crate::value::*;

const MAGIC: u64 = 0x666c_6f6f_7231;
/// Permanent references are offsets from here.
const PERM: u64 = 1 << 40;

struct Writer {
    out: Vec<u64>,
    lo: u64,
    hi: u64,
    perm: (u64, u64),
}
impl Writer {
    fn word(&mut self, w: u64) {
        self.out.push(w);
    }
    fn value(&mut self, v: V) {
        let e = self.encode(v);
        self.out.push(e);
    }
    fn encode(&self, v: V) -> V {
        if !is_heap(v) {
            return v;
        }
        let p = v & ((1 << 48) - 1);
        let tag = v & (0xffff << 48);
        if p >= self.lo && p < self.hi {
            tag | (p - self.lo)
        } else if p >= self.perm.0 && p < self.perm.1 {
            tag | (PERM + p - self.perm.0)
        } else {
            panic!("a value outside the realm in its image")
        }
    }
    fn bytes(&mut self, b: &[u8]) {
        self.out.push(b.len() as u64);
        for c in b.chunks(8) {
            let mut w = [0u8; 8];
            w[..c.len()].copy_from_slice(c);
            self.out.push(u64::from_le_bytes(w));
        }
    }
}

struct Reader<'a> {
    words: &'a [u64],
    at: usize,
    arena: u64,
    perm: u64,
}
impl Reader<'_> {
    fn word(&mut self) -> u64 {
        let w = self.words[self.at];
        self.at += 1;
        w
    }
    fn value(&mut self) -> V {
        let v = self.word();
        self.decode(v)
    }
    fn decode(&self, v: V) -> V {
        if !is_heap(v) {
            return v;
        }
        let p = v & ((1 << 48) - 1);
        let tag = v & (0xffff << 48);
        if p >= PERM {
            tag | (self.perm + p - PERM)
        } else {
            tag | (self.arena + p)
        }
    }
    fn bytes(&mut self) -> Vec<u8> {
        let n = self.word() as usize;
        let mut out = Vec::with_capacity(n);
        for _ in 0..n.div_ceil(8) {
            out.extend_from_slice(&self.word().to_le_bytes());
        }
        out.truncate(n);
        out
    }
}

/// The words of `[from, to)` with each value encoded, and a function's
/// code named by the index of its translation.
unsafe fn heap_words(w: &mut Writer, from: *mut u64, to: *mut u64, bodies: &[Box<Body>]) {
    let start = w.out.len();
    let n = to.offset_from(from) as usize;
    w.out.extend_from_slice(std::slice::from_raw_parts(from, n));
    let mut at = 0;
    while at < n {
        let p = w.out.as_mut_ptr().add(start + at);
        let size = crate::gc::record_words(p);
        for i in crate::gc::record_values(p) {
            *p.add(i) = w.encode(*p.add(i));
        }
        if kind_of(p) == K_FUN {
            let body = *p.add(FUN_BODY) as *const Body;
            let index = bodies
                .iter()
                .position(|b| std::ptr::eq(&**b, body))
                .expect("a function's code is the realm's");
            *p.add(FUN_BODY) = index as u64;
        }
        at += size;
    }
}
/// Reads the words `heap_words` wrote back into `[to, to + n)`.
unsafe fn read_heap(r: &mut Reader, to: *mut u64, n: usize, vm: &Vm) {
    std::ptr::copy_nonoverlapping(r.words.as_ptr().add(r.at), to, n);
    r.at += n;
    let mut at = 0;
    while at < n {
        let p = to.add(at);
        let size = crate::gc::record_words(p);
        for i in crate::gc::record_values(p) {
            *p.add(i) = r.decode(*p.add(i));
        }
        if kind_of(p) == K_FUN {
            let index = *p.add(FUN_BODY) as usize;
            *p.add(FUN_BODY) = &*vm.bodies[index] as *const Body as u64;
        }
        at += size;
    }
}

impl Vm {
    /// The realm's image, at a turn boundary: what the collector keeps,
    /// the permanent area, and every table a fork copies.
    pub unsafe fn write_image(&mut self) -> Vec<u64> {
        crate::gc::collect(self);
        let from = self.arena.add(self.space);
        let live = self.live_words;
        let perm_words = self.perm_top.offset_from(self.perm_base) as usize;
        let mut w = Writer {
            out: vec![],
            lo: from as u64,
            hi: from.add(live) as u64,
            perm: (self.perm_base as u64, self.perm_top as u64),
        };
        w.word(MAGIC);
        w.word(live as u64);
        w.word(perm_words as u64);
        heap_words(&mut w, from, from.add(live), &self.bodies);
        heap_words(&mut w, self.perm_base, self.perm_top, &self.bodies);
        w.word(self.shapes.len() as u64);
        for s in &self.shapes {
            w.word(s.parent as u64 | (s.key as u64) << 32);
            w.word(s.attrs as u64 | (s.kind as u64) << 8 | (s.cap as u64) << 16);
            w.word(s.count as u64);
            w.value(s.proto);
            w.word(s.trans.len() as u64);
            for &(a, b, c) in &s.trans {
                w.word(a as u64 | (b as u64) << 32);
                w.word(c as u64);
            }
        }
        w.word(self.atom_values.len() as u64);
        for &v in &self.atom_values {
            w.value(v);
        }
        w.word(self.global_list.len() as u64);
        for i in 0..self.global_list.len() {
            w.value(*self.globals.add(i));
        }
        for v in [
            self.object_proto,
            self.function_proto,
            self.array_proto,
            self.string_proto,
            self.generator_proto,
        ]
        .into_iter()
        .chain(self.prim_protos)
        .chain(self.typeof_names)
        {
            w.value(v);
        }
        for a in [
            self.array_shape,
            self.length_atom,
            self.prototype_atom,
            self.constructor_atom,
            self.name_atom,
            self.value_atom,
            self.done_atom,
            self.next_atom,
            self.iterator_atom,
            self.has_instance_atom,
            self.init_atom,
        ] {
            w.word(a as u64);
        }
        w.word(self.error_protos.len() as u64);
        for &(a, v) in &self.error_protos {
            w.word(a as u64);
            w.value(v);
        }
        let mut members: Vec<_> = self.members.iter().map(|(&k, &v)| (k, v)).collect();
        members.sort_by_key(|m| m.0);
        w.word(members.len() as u64);
        for ((g, a), v) in members {
            w.word(g as u64 | (a as u64) << 32);
            w.word(v.is_some() as u64);
            w.value(v.unwrap_or(UNDEF));
        }
        for list in [&self.export_fns, &self.jobs, &self.native_values] {
            w.word(list.len() as u64);
            for &v in list.iter() {
                w.value(v);
            }
        }
        w.word(self.pending.len() as u64);
        for &(id, v) in &self.pending {
            w.word(id);
            w.value(v);
        }
        w.word(self.next_request);
        for c in self.random_seed.chunks(8) {
            w.word(u64::from_le_bytes(c.try_into().unwrap()));
        }
        w.word(self.random_position);
        w.word(self.regexps.len() as u64);
        for (flags, program) in &self.regexps {
            w.word(*flags as u64);
            w.bytes(program);
        }
        let mut index: Vec<_> = self.regexp_index.iter().collect();
        index.sort();
        w.word(index.len() as u64);
        for ((s, f), i) in index {
            w.bytes(s);
            w.bytes(f);
            w.word(*i as u64);
        }
        // Each function's source text, once a closure of it has been made:
        // an interned string, permanent.
        let sources: Vec<(usize, V)> = self
            .bodies
            .iter()
            .enumerate()
            .filter(|(_, b)| is_str(b.source))
            .map(|(i, b)| (i, b.source))
            .collect();
        w.word(sources.len() as u64);
        for (i, v) in sources {
            w.word(i as u64);
            w.value(v);
        }
        w.out
    }
    /// A realm read from `image`, the artifact's code loaded afresh.
    pub unsafe fn read_image(
        image: &[u64],
        arena_words: usize,
        artifact: &exact_js_vm_api::bytecode::BytecodeArtifact,
        options: crate::load::Options,
    ) -> Box<Vm> {
        let mut f = Vm::new(arena_words);
        let mut r = Reader {
            words: image,
            at: 0,
            arena: f.arena as u64,
            perm: f.perm_base as u64,
        };
        assert_eq!(r.word(), MAGIC, "not a floor image");
        let live = r.word() as usize;
        let perm_words = r.word() as usize;
        // The heap's words wait until the code is loaded, which names
        // each function's translation.
        let heap_at = r.at;
        r.at += live + perm_words;
        let n = r.word() as usize;
        f.shapes.clear();
        for _ in 0..n {
            let w0 = r.word();
            let w1 = r.word();
            let count = r.word() as u32;
            let proto = r.value();
            let mut trans = vec![];
            for _ in 0..r.word() {
                let x = r.word();
                trans.push((x as u32, (x >> 32) as u8, r.word() as u32));
            }
            f.shapes.push(Shape {
                parent: w0 as u32,
                key: (w0 >> 32) as u32,
                attrs: w1 as u8,
                kind: (w1 >> 8) as u8,
                cap: (w1 >> 16) as u16,
                count,
                proto,
                trans,
                table: None,
                keys: None,
                fieldless: false,
            });
        }
        f.rebuild_roots();
        let n = r.word() as usize;
        f.atom_values = (0..n).map(|_| r.value()).collect();
        let globals: Vec<V> = (0..r.word()).map(|_| r.value()).collect();
        let fixed: Vec<V> = (0..17).map(|_| r.value()).collect();
        let atoms: Vec<u32> = (0..11).map(|_| r.word() as u32).collect();
        let errors: Vec<(u32, V)> = (0..r.word())
            .map(|_| (r.word() as u32, r.value()))
            .collect();
        let mut members = std::collections::HashMap::new();
        for _ in 0..r.word() {
            let k = r.word();
            let some = r.word() != 0;
            let v = r.value();
            members.insert((k as u32, (k >> 32) as u32), some.then_some(v));
        }
        let mut lists = vec![];
        for _ in 0..3 {
            let n = r.word() as usize;
            lists.push((0..n).map(|_| r.value()).collect::<Vec<V>>());
        }
        let pending: Vec<(u64, V)> = (0..r.word()).map(|_| (r.word(), r.value())).collect();
        let next_request = r.word();
        let mut seed = [0u8; 32];
        for c in seed.chunks_mut(8) {
            c.copy_from_slice(&r.word().to_le_bytes());
        }
        let random_position = r.word();
        let regexps: Vec<(u8, Vec<u8>)> =
            (0..r.word()).map(|_| (r.word() as u8, r.bytes())).collect();
        let mut regexp_index = std::collections::HashMap::new();
        for _ in 0..r.word() {
            let (s, fl) = (r.bytes(), r.bytes());
            regexp_index.insert((s, fl), r.word() as usize);
        }
        let sources: Vec<(usize, V)> = (0..r.word())
            .map(|_| (r.word() as usize, r.value()))
            .collect();
        // The permanent area first, as the atoms' names live there.
        let mut heap = Reader {
            words: image,
            at: heap_at + live,
            arena: r.arena,
            perm: r.perm,
        };
        read_heap(&mut heap, f.perm_base, perm_words, &f);
        f.perm_top = f.perm_base.add(perm_words);
        f.atoms.clear();
        for (i, &v) in f.atom_values.clone().iter().enumerate() {
            if is_str(v) && kind_of(ptr(v)) == K_STR && *ptr(v) as u32 == i as u32 + 1 {
                f.atoms.insert(f.bytes(v).to_vec(), i as u32);
            }
        }
        [
            f.object_proto,
            f.function_proto,
            f.array_proto,
            f.string_proto,
            f.generator_proto,
        ] = [fixed[0], fixed[1], fixed[2], fixed[3], fixed[4]];
        f.prim_protos = [fixed[5], fixed[6], fixed[7], fixed[8]];
        f.typeof_names.copy_from_slice(&fixed[9..17]);
        f.array_shape = atoms[0];
        f.length_atom = atoms[1];
        f.prototype_atom = atoms[2];
        f.constructor_atom = atoms[3];
        f.name_atom = atoms[4];
        f.value_atom = atoms[5];
        f.done_atom = atoms[6];
        f.next_atom = atoms[7];
        f.iterator_atom = atoms[8];
        f.has_instance_atom = atoms[9];
        f.init_atom = atoms[10];
        f.error_protos = errors;
        f.members = members;
        f.export_fns = lists[0].clone();
        f.jobs = lists[1].clone();
        f.native_values = lists[2].clone();
        f.pending = pending;
        f.next_request = next_request;
        f.random_seed = seed;
        f.random_position = random_position;
        f.regexps = regexps;
        f.regexp_index = regexp_index;
        (*f.fp).closure = f.export_fns[0];
        f.load(artifact, options);
        for (i, v) in sources {
            f.bodies[i].source = v;
        }
        for (i, &v) in globals.iter().enumerate() {
            *f.globals.add(i) = v;
        }
        let mut heap = Reader {
            words: image,
            at: heap_at,
            arena: r.arena,
            perm: r.perm,
        };
        read_heap(&mut heap, f.arena, live, &f);
        f.space = 0;
        f.top = f.arena.add(live);
        f.live_words = live;
        f.epoch = 1;
        crate::gc::set_limit(&mut f);
        f
    }
}
