//! The collector, and the copy that makes a fork.
//!
//! A collection copies what is live from one half of the arena to the
//! other, breadth first, from the roots in a fixed order. It may start only
//! where a slow path asks for room before it has read a value into a local:
//! at an allocating instruction whose bump passed the limit, and at the
//! helpers that allocate. So the registers are the only place a collection
//! must find a frame's values, either all of them (every call having
//! cleared its window) or those the loader's liveness maps name.
use crate::heap::*;
use crate::value::*;

/// The words past a half's budget that an instruction may allocate before
/// the limit is next compared.
pub const SLACK: usize = 2 << 20;

unsafe fn size_of(p: *mut u64) -> usize {
    match kind_of(p) {
        K_FUN => FUN_UPVALUES + (*p >> 48) as usize,
        K_SLOTS => 2 + *p.add(1) as usize,
        K_STR | K_BIG => 2 + (*p.add(1) as usize).div_ceil(8),
        K_SYM | K_CELL => 2,
        k => 2 + FIXED[k as usize] + (*p >> 48) as usize,
    }
}
/// The words of a record that may hold values.
unsafe fn values(p: *mut u64) -> std::ops::Range<usize> {
    match kind_of(p) {
        K_STR | K_BIG => 0..0,
        K_SLOTS => 2..2 + *p.add(1) as usize,
        _ => 1..size_of(p),
    }
}

/// A record's words, for a reader of the heap outside the collector.
pub(crate) unsafe fn record_words(p: *mut u64) -> usize {
    size_of(p)
}
/// The words of a record that may hold values.
pub(crate) unsafe fn record_values(p: *mut u64) -> std::ops::Range<usize> {
    values(p)
}

struct Copier {
    from: *mut u64,
    from_end: *mut u64,
    top: *mut u64,
    copied: u64,
}
impl Copier {
    unsafe fn copy(&mut self, v: V) -> V {
        if !is_heap(v) {
            return v;
        }
        let p = ptr(v);
        if p < self.from || p >= self.from_end {
            return v;
        }
        if kind_of(p) == K_FWD {
            return (v & (0xffff << 48)) | *p.add(1);
        }
        let n = size_of(p);
        let to = self.top;
        std::ptr::copy_nonoverlapping(p, to, n);
        self.top = to.add(n);
        *p = header(0, K_FWD, 0, 0);
        *p.add(1) = to as u64;
        self.copied += 1;
        (v & (0xffff << 48)) | to as u64
    }
    unsafe fn slot(&mut self, s: *mut V) {
        *s = self.copy(*s);
    }
}

/// The registers of each live frame, innermost first, as (base, body,
/// instruction, whether the instruction has yet to run).
unsafe fn frames(vm: &Vm) -> Vec<(*mut V, *const Body, *mut u64, bool, usize)> {
    let mut out = vec![];
    let (mut fp, mut regs, mut pc, mut first) = (vm.fp, vm.regs, vm.pc, true);
    let mut nested = vm.nested.len();
    while fp > vm.frames {
        let f = *fp;
        if is_kind(f.closure, K_FUN) {
            let body = *ptr(f.closure).add(FUN_BODY) as *const Body;
            out.push((regs, body, pc, first, f.argc as usize));
        }
        first = false;
        regs = f.regs;
        let mut ret = f.ret_pc;
        if ret == vm.ctor_fix || ret == vm.gen_fix {
            // The caller record of a constructor or a generator holds
            // the return.
            fp = fp.sub(1);
            regs = (*fp).regs;
            ret = (*fp).ret_pc;
        }
        if ret == vm.halt {
            // A built-in began this run: the frame below is at the
            // instruction that called the built-in.
            if nested == 0 {
                break;
            }
            nested -= 1;
            pc = vm.nested[nested];
            first = true;
        } else {
            pc = ret.sub(1);
        }
        fp = fp.sub(1);
    }
    out
}

pub unsafe fn collect(vm: &mut Vm) {
    let half = vm.arena_words / 2;
    let from = vm.arena.add(vm.space);
    vm.space = half - vm.space;
    let to = vm.arena.add(vm.space);
    let mut c = Copier {
        from,
        from_end: from.add(half),
        top: to,
        copied: 0,
    };
    // Roots, in a fixed order: the realm's tables, then the frames, then
    // the registers.
    for i in 0..vm.global_list.len() {
        c.slot(vm.globals.add(i));
    }
    for s in [
        &mut vm.object_proto as *mut V,
        &mut vm.function_proto,
        &mut vm.array_proto,
        &mut vm.string_proto,
        &mut vm.generator_proto,
        vm.result,
        &mut vm.thrown,
    ] {
        c.slot(s);
    }
    for i in 0..vm.error_protos.len() {
        c.slot(&mut vm.error_protos[i].1);
    }
    // The permanent records: a built-in keeps the members a program read
    // of it, and a program may store over them.
    let mut at = vm.perm_base;
    while at < vm.perm_top {
        let n = size_of(at);
        for i in values(at) {
            c.slot(at.add(i));
        }
        at = at.add(n);
    }
    for i in 0..vm.jobs.len() {
        c.slot(&mut vm.jobs[i]);
    }
    for i in 0..vm.pending.len() {
        c.slot(&mut vm.pending[i].1);
    }
    for i in 0..4 {
        c.slot(&mut vm.prim_protos[i]);
    }
    for i in 0..vm.shapes.len() {
        vm.shapes[i].proto = c.copy(vm.shapes[i].proto);
    }
    for i in 0..vm.atom_values.len() {
        vm.atom_values[i] = c.copy(vm.atom_values[i]);
    }
    for list in [&mut vm.export_fns, &mut vm.scratch, &mut vm.generators] {
        for v in list.iter_mut() {
            *v = c.copy(*v);
        }
    }
    let mut fp = vm.frames;
    while fp <= vm.fp {
        c.slot(&mut (*fp).closure);
        if fp < vm.fp && matches!((*fp.add(1)).ret_pc, p if p == vm.ctor_fix || p == vm.gen_fix) {
            c.slot(&mut (*fp).argc);
        }
        fp = fp.add(1);
    }
    if vm.gc_mode == 2 {
        for (base, body, pc, first, argc) in frames(vm) {
            let body = &*body;
            let at = pc.offset_from(body.code);
            if at < 0 || at as usize >= body.inst_of.len() {
                continue;
            }
            let i = body.inst_of[at as usize] as usize;
            let w = body.live_words;
            let set = if first { &body.live } else { &body.after };
            for r in 0..body.nregs as usize {
                if set[i * w + r / 64] >> (r % 64) & 1 != 0 {
                    c.slot(base.add(r));
                }
            }
            if body.keep_args {
                for k in 0..argc {
                    c.slot(base.add(body.nregs as usize + k));
                }
            }
        }
    } else {
        let end = vm.frame_top();
        let mut s = vm.stack;
        while s < end {
            c.slot(s);
            s = s.add(1);
        }
    }
    let mut scan = to;
    while scan < c.top {
        let n = size_of(scan);
        for i in values(scan) {
            c.slot(scan.add(i));
        }
        scan = scan.add(n);
    }
    vm.top = c.top;
    vm.live_words = c.top.offset_from(to) as usize;
    vm.copied += c.copied;
    vm.collections += 1;
    vm.counted(vm.live_words as u64 + tables(vm) as u64);
    vm.epoch += 1;
    vm.rebuild_roots();
    set_limit(vm);
}

/// The words a collection reads besides the records it copies: the
/// realm's tables, the permanent area and the registers in use.
pub unsafe fn tables(vm: &Vm) -> usize {
    vm.global_list.len()
        + vm.shapes.len()
        + vm.atom_values.len()
        + vm.error_protos.len()
        + vm.jobs.len()
        + vm.pending.len()
        + vm.export_fns.len()
        + vm.scratch.len()
        + vm.generators.len()
        + vm.perm_top.offset_from(vm.perm_base) as usize
        + vm.frame_top().offset_from(vm.stack).max(0) as usize
}

/// The collection schedule: the next collection comes when the bump passes
/// twice what the last one kept, or that and 256 KiB. The schedule is a
/// function of allocation alone, so the words in use at every point of a
/// run are the same under every limit; the limit is where the run stops.
pub unsafe fn set_limit(vm: &mut Vm) {
    let base = vm.arena.add(vm.space);
    if vm.gc_mode == 0 {
        vm.gc_at = base.add(vm.arena_words / 2);
        vm.limit = base.add(vm.budget_words);
        return;
    }
    let threshold = if vm.stress_words != 0 {
        vm.live_words + vm.stress_words
    } else {
        (2 * vm.live_words).max(vm.live_words + (256 << 10) / 8)
    };
    vm.gc_at = base.add(threshold.min(vm.arena_words / 2 - SLACK));
    vm.limit = vm.gc_at.min(base.add(vm.budget_words));
}

/// An allocation of `words` passed the limit: collect if the schedule
/// says so, its reading charged first; then refuse if the words in use
/// and the request pass the budget.
pub unsafe fn pressure(vm: &mut Vm, words: usize) -> Result<(), V> {
    if vm.gc_mode != 0 && vm.top.add(words) > vm.gc_at {
        let base = vm.arena.add(vm.space);
        let reading = vm.top.offset_from(base) as usize + tables(vm);
        vm.visit(reading as u64)?;
        collect(vm);
        if vm.top.add(words) > vm.gc_at {
            // A request past the schedule's room: the next point is past it.
            vm.gc_at = vm.top.add(words);
        }
    }
    let base = vm.arena.add(vm.space);
    if vm.top.add(words) > base.add(vm.budget_words) {
        vm.refused = true;
    } else {
        vm.limit = vm.gc_at.min(base.add(vm.budget_words));
    }
    Ok(())
}

/// Adds `delta` to every value in `[from, to)`'s records that names a
/// record in `[lo, hi)`.
unsafe fn relocate(
    from: *mut u64,
    to: *mut u64,
    lo: u64,
    hi: u64,
    delta: i64,
    perm: (u64, u64, i64),
) {
    let fix = |v: V| -> V {
        if !is_heap(v) {
            return v;
        }
        let p = v & ((1 << 48) - 1);
        if p >= lo && p < hi {
            (v & (0xffff << 48)) | (p as i64 + delta) as u64
        } else if p >= perm.0 && p < perm.1 {
            (v & (0xffff << 48)) | (p as i64 + perm.2) as u64
        } else {
            v
        }
    };
    let mut scan = from;
    while scan < to {
        let n = size_of(scan);
        for i in values(scan) {
            *scan.add(i) = fix(*scan.add(i));
        }
        scan = scan.add(n);
    }
}

impl Vm {
    /// A second realm with this one's state, at a turn boundary: the live
    /// half and the permanent area copied, and every value in them moved by
    /// the distance between the two arenas. The fork's code is loaded
    /// afresh by its caller, so its caches start empty.
    pub unsafe fn fork(
        &mut self,
        artifact: &exact_js_vm_api::bytecode::BytecodeArtifact,
        options: crate::load::Options,
    ) -> Box<Vm> {
        collect(self);
        let mut f = Vm::new(self.arena_words);
        let from = self.arena.add(self.space);
        let live = self.live_words;
        std::ptr::copy_nonoverlapping(from, f.arena, live);
        let perm_words = self.perm_top.offset_from(self.perm_base) as usize;
        std::ptr::copy_nonoverlapping(self.perm_base, f.perm_base, perm_words);
        let delta = f.arena as i64 - from as i64;
        let perm = (
            self.perm_base as u64,
            self.perm_top as u64,
            f.perm_base as i64 - self.perm_base as i64,
        );
        let (lo, hi) = (from as u64, from.add(live) as u64);
        relocate(f.arena, f.arena.add(live), lo, hi, delta, perm);
        // The permanent area holds text and built-ins' records; the
        // built-ins' names are values in it.
        relocate(
            f.perm_base,
            f.perm_base.add(perm_words),
            lo,
            hi,
            delta,
            perm,
        );
        let fix = |v: V| -> V {
            if !is_heap(v) {
                return v;
            }
            let p = v & ((1 << 48) - 1);
            if p >= lo && p < hi {
                (v & (0xffff << 48)) | (p as i64 + delta) as u64
            } else if p >= perm.0 && p < perm.1 {
                (v & (0xffff << 48)) | (p as i64 + perm.2) as u64
            } else {
                v
            }
        };
        f.space = 0;
        f.top = f.arena.add(live);
        f.live_words = live;
        f.perm_top = f.perm_base.add(perm_words);
        f.shapes.clear();
        for s in &self.shapes {
            f.shapes.push(Shape {
                parent: s.parent,
                key: s.key,
                attrs: s.attrs,
                kind: s.kind,
                cap: s.cap,
                count: s.count,
                proto: fix(s.proto),
                trans: s.trans.clone(),
                table: None,
                keys: None,
                fieldless: false,
            });
        }
        f.rebuild_roots();
        f.atoms = self.atoms.clone();
        f.atom_values = self.atom_values.iter().map(|&v| fix(v)).collect();
        f.native_values = self.native_values.iter().map(|&v| fix(v)).collect();
        f.object_proto = fix(self.object_proto);
        f.function_proto = fix(self.function_proto);
        f.array_proto = fix(self.array_proto);
        f.string_proto = fix(self.string_proto);
        f.generator_proto = fix(self.generator_proto);
        f.error_protos = self
            .error_protos
            .iter()
            .map(|&(a, v)| (a, fix(v)))
            .collect();
        f.jobs = self.jobs.iter().map(|&v| fix(v)).collect();
        f.pending = self.pending.iter().map(|&(id, v)| (id, fix(v))).collect();
        f.next_request = self.next_request;
        f.prim_protos = self.prim_protos.map(fix);
        f.regexps = self.regexps.clone();
        f.regexp_index = self.regexp_index.clone();
        f.members = self
            .members
            .iter()
            .map(|(&k, &v)| (k, v.map(fix)))
            .collect();
        f.array_shape = self.array_shape;
        // The symbols instructions know by name may be a carried realm's.
        f.iterator_atom = self.iterator_atom;
        f.has_instance_atom = self.has_instance_atom;
        f.init_atom = self.init_atom;
        f.typeof_names = self.typeof_names.map(fix);
        f.export_fns = self.export_fns.iter().map(|&v| fix(v)).collect();
        (*f.fp).closure = f.export_fns[0];
        f.load(artifact, options);
        // Each function's source text, as the closures made so far set it.
        for i in 0..self.bodies.len().min(f.bodies.len()) {
            if is_str(self.bodies[i].source) {
                f.bodies[i].source = fix(self.bodies[i].source);
            }
        }
        for (i, &v) in self.global_list.iter().enumerate() {
            *f.globals.add(i) = fix(v);
        }
        // A function's code is named by its index, so each closure takes
        // the fork's translation of the same function.
        let mut scan = f.arena;
        while scan < f.arena.add(live) {
            if kind_of(scan) == K_FUN {
                let old = &*(*scan.add(FUN_BODY) as *const Body);
                let at = match old.index {
                    u32::MAX => (old.nregs == 0) as usize,
                    i => 2 + i as usize,
                };
                *scan.add(FUN_BODY) = &*f.bodies[at] as *const Body as u64;
            }
            scan = scan.add(size_of(scan));
        }
        f.random_seed = self.random_seed;
        f.random_position = self.random_position;
        f.symbol_registry = self
            .symbol_registry
            .iter()
            .map(|(k, v)| (k.clone(), fix(*v)))
            .collect();
        f.budget_words = self.budget_words;
        f.gc_mode = self.gc_mode;
        f.mem_checked = self.mem_checked;
        f.fuel = self.fuel;
        f.epoch = 1;
        set_limit(&mut f);
        f
    }
    /// The live half as words relative to its start, for comparing two
    /// realms' bits.
    pub unsafe fn image(&mut self) -> Vec<u64> {
        collect(self);
        let from = self.arena.add(self.space);
        let mut words = std::slice::from_raw_parts(from, self.live_words).to_vec();
        let (lo, hi) = (from as u64, from.add(self.live_words) as u64);
        let perm = (
            self.perm_base as u64,
            self.perm_top as u64,
            (1i64 << 40) - self.perm_base as i64,
        );
        relocate(
            words.as_mut_ptr(),
            words.as_mut_ptr().add(words.len()),
            lo,
            hi,
            -(from as i64),
            perm,
        );
        // A function is named by its index, not by where its code is.
        let mut at = 0;
        while at < words.len() {
            let p = words.as_mut_ptr().add(at);
            if kind_of(p) == K_FUN {
                *p.add(FUN_BODY) = (*(*p.add(FUN_BODY) as *const Body)).index as u64;
            }
            at += size_of(p);
        }
        words
    }
}
