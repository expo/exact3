//! Ahead-of-time compiled safe-Rust execution support (LLP 1189 exploration).
use super::*;
use crate::vm::Control;
use exact_js_builtins_core::{Group, Operation as Builtin};
use heap::type_error;
use seam::Key;
use suspension::{Delivery, Pause, Resume, Segment};

/// Maximum native Rust recursion depth before seamlessly falling back to the
/// VM's heap-allocated frame stack (prevents OS / wasm32 stack overflow while
/// keeping exact 10,000-frame JS recursion semantics).
#[cfg(debug_assertions)]
pub(crate) const MAX_NATIVE_DEPTH: u32 = 48;
#[cfg(not(debug_assertions))]
pub(crate) const MAX_NATIVE_DEPTH: u32 = 128;

/// Failure returned by a translated Rust function.
pub enum AotFail {
    Throw(V),
    Failure(Failure),
}

impl From<Failure> for AotFail {
    #[inline]
    fn from(f: Failure) -> Self {
        Self::Failure(f)
    }
}

pub type AotResult = Result<V, AotFail>;

/// Entry point of a translated JS function called from pc 0.
pub type AotFn = fn(&mut Realm, V, &[V], &mut dyn Host) -> AotResult;

/// Resume entry point of a translated generator / async function at `start_pc`.
pub type AotResumeFn = fn(&mut Realm, V, u32, &[V], usize, &mut dyn Host) -> AotResult;

/// One AOT-compiled function bound by function index and SHA-256 of its wire body.
#[derive(Clone, Copy)]
pub struct CompiledFunction {
    pub func: u32,
    pub body_hash: [u8; 32],
    pub reg_count: u32,
    pub preserve_args: bool,
    pub entry: AotFn,
    pub resume: Option<AotResumeFn>,
}

/// A baked module's compiled Rust functions.
pub struct CompiledModule {
    pub bytecode_digest: [u8; 32],
    pub header_digest: [u8; 32],
    pub func_count: u32,
    pub call_sites: usize,
    pub elem_sites: usize,
    pub field_sites: usize,
    pub construct_sites: usize,
    pub functions: &'static [CompiledFunction],
}

#[derive(Clone, Copy)]
pub(super) struct AotSlot {
    pub(super) shape_word: V,
    pub(super) shapes_generation: u64,
    pub(super) offset: usize,
    pub(super) prototype: Option<(V, V, u64)>,
    pub(super) fuel: u64,
}

impl Default for AotSlot {
    fn default() -> Self {
        Self {
            shape_word: V::UNDEFINED,
            shapes_generation: 0,
            offset: 0,
            prototype: None,
            fuel: 0,
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct AotSite {
    pub(super) entries: [AotSlot; 4],
    pub(super) len: u8,
    pub(super) mega: bool,
}

#[derive(Clone, Copy)]
pub(super) enum AotCallTarget {
    Empty,
    Aot {
        func: u32,
        reg_count: u32,
        preserve_args: bool,
        entry: AotFn,
    },
    Core {
        identity: V,
        method: (Group, Builtin),
    },
}

impl Default for AotCallTarget {
    fn default() -> Self {
        Self::Empty
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct AotCallEntry {
    pub(super) target: u64,
    pub(super) gen: u64,
    pub(super) resolved: AotCallTarget,
}

#[derive(Clone, Copy, Default)]
pub(super) struct AotCallSite {
    pub(super) entries: [AotCallEntry; 2],
    pub(super) next: u8,
}

#[derive(Clone, Copy)]
pub(super) struct AotElemSlot {
    pub(super) shape_word: V,
    pub(super) key_bits: u64,
    pub(super) str_gen: u64,
    pub(super) shapes_gen: u64,
    pub(super) offset: usize,
    pub(super) fuel: u64,
}

impl Default for AotElemSlot {
    fn default() -> Self {
        Self {
            shape_word: V::UNDEFINED,
            key_bits: 0,
            str_gen: 0,
            shapes_gen: 0,
            offset: 0,
            fuel: 0,
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct AotElemSite {
    pub(super) entries: [AotElemSlot; 4],
    pub(super) next: u8,
}

#[derive(Clone, Copy)]
pub(super) struct AotFieldEntry {
    pub(super) parent_shape: V,
    pub(super) key_bits: u64,
    pub(super) str_gen: u64,
    pub(super) shapes_gen: u64,
    pub(super) next_shape: V,
    pub(super) field_count: u16,
    pub(super) fuel: u64,
}

impl Default for AotFieldEntry {
    fn default() -> Self {
        Self {
            parent_shape: V::UNDEFINED,
            key_bits: 0,
            str_gen: 0,
            shapes_gen: 0,
            next_shape: V::UNDEFINED,
            field_count: 0,
            fuel: 0,
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct AotFieldSite {
    pub(super) entries: [AotFieldEntry; 2],
    pub(super) next: u8,
}

#[derive(Clone, Copy)]
pub(super) struct AotConstructEntry {
    pub(super) target_bits: u64,
    pub(super) str_gen: u64,
    pub(super) shapes_gen: u64,
    pub(super) proto_epoch: u32,
    pub(super) proto: V,
    pub(super) proto_fuel: u64,
    pub(super) init: V,
    pub(super) init_bf: Option<BoundFn>,
    pub(super) ctor: V,
    pub(super) ctor_bf: Option<BoundFn>,
}

impl Default for AotConstructEntry {
    fn default() -> Self {
        Self {
            target_bits: 0,
            str_gen: 0,
            shapes_gen: 0,
            proto_epoch: 0,
            proto: V::UNDEFINED,
            proto_fuel: 0,
            init: V::UNDEFINED,
            init_bf: None,
            ctor: V::UNDEFINED,
            ctor_bf: None,
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct AotConstructSite {
    pub(super) entries: [AotConstructEntry; 2],
    pub(super) next: u8,
}

#[derive(Clone, Copy)]
pub(super) struct BoundFn {
    pub(super) func: u32,
    pub(super) entry: AotFn,
    pub(super) resume: Option<AotResumeFn>,
    pub(super) reg_count: u32,
    pub(super) preserve_args: bool,
}

pub(crate) struct AotState {
    bound: Vec<Option<BoundFn>>,
    pub(super) sites: Vec<AotSite>,
    pub(super) call_sites: Vec<AotCallSite>,
    pub(super) elem_sites: Vec<AotElemSite>,
    pub(super) field_sites: Vec<AotFieldSite>,
    pub(super) construct_sites: Vec<AotConstructSite>,
    pub(super) typeof_strings: [V; 8],
    pub(super) typeof_gen: u64,
    pub(crate) native_depth: u32,
    pub(crate) bound_count: usize,
}

impl Default for AotState {
    fn default() -> Self {
        Self {
            bound: Vec::new(),
            sites: Vec::new(),
            call_sites: Vec::new(),
            elem_sites: Vec::new(),
            field_sites: Vec::new(),
            construct_sites: Vec::new(),
            typeof_strings: [V::UNDEFINED; 8],
            typeof_gen: 0,
            native_depth: 0,
            bound_count: 0,
        }
    }
}

impl AotState {
    pub(crate) fn clear(&mut self) {
        self.bound.clear();
        self.sites.clear();
        self.call_sites.clear();
        self.elem_sites.clear();
        self.field_sites.clear();
        self.construct_sites.clear();
        self.typeof_strings = [V::UNDEFINED; 8];
        self.typeof_gen = 0;
        self.native_depth = 0;
        self.bound_count = 0;
    }

    pub(crate) fn bind(
        &mut self,
        modules: &'static [&'static CompiledModule],
        program: &verify::Program,
    ) {
        self.clear();
        let nfuncs = program.functions.len();
        if modules.is_empty() || nfuncs == 0 {
            return;
        }
        // Match by exact module digest first, or header digest for partial
        // function-level updates (only unchanged functions bind).
        let matched = modules
            .iter()
            .copied()
            .find(|m| m.bytecode_digest == program.module_digest)
            .or_else(|| {
                modules
                    .iter()
                    .copied()
                    .find(|m| m.header_digest == program.header_digest)
            });
        let Some(module) = matched else {
            return;
        };
        if module.func_count as usize != nfuncs {
            return;
        }
        self.bound.resize(nfuncs, None);
        for cf in module.functions {
            let idx = cf.func as usize;
            if idx < nfuncs && program.body_hashes.get(idx) == Some(&cf.body_hash) {
                self.bound[idx] = Some(BoundFn {
                    func: cf.func,
                    entry: cf.entry,
                    resume: cf.resume,
                    reg_count: cf.reg_count,
                    preserve_args: cf.preserve_args,
                });
                self.bound_count += 1;
            }
        }
        if self.bound_count > 0 {
            self.sites
                .resize(program.feedback_sites, AotSite::default());
            self.call_sites
                .resize(module.call_sites, AotCallSite::default());
            self.elem_sites
                .resize(module.elem_sites, AotElemSite::default());
            self.field_sites
                .resize(module.field_sites, AotFieldSite::default());
            self.construct_sites
                .resize(module.construct_sites, AotConstructSite::default());
        }
    }

    #[inline(always)]
    pub(crate) fn is_bound(&self, func: u32) -> bool {
        self.bound.get(func as usize).is_some_and(Option::is_some)
    }

    #[inline(always)]
    pub(crate) fn entry(&self, func: u32) -> Option<AotFn> {
        self.bound.get(func as usize)?.as_ref().map(|b| b.entry)
    }

    #[inline(always)]
    pub(crate) fn resume(&self, func: u32) -> Option<AotResumeFn> {
        self.bound
            .get(func as usize)?
            .as_ref()
            .and_then(|b| b.resume)
    }

    #[inline(always)]
    pub(super) fn bound_fn(&self, func: u32) -> Option<BoundFn> {
        self.bound.get(func as usize).copied().flatten()
    }
}

impl Realm {
    /// Registers baked AOT-compiled modules on this realm (no process-wide
    /// mutable state; preserved across forks).
    pub fn with_compiled(mut self, modules: &'static [&'static CompiledModule]) -> Self {
        self.state.compiled = modules;
        self.bind_compiled();
        self
    }

    /// Number of functions currently bound to AOT-compiled Rust code.
    pub fn compiled_function_count(&self) -> usize {
        self.aot.bound_count
    }

    pub(crate) fn bind_compiled(&mut self) {
        if let Some(p) = self.state.program.as_ref() {
            self.aot.bind(self.state.compiled, &p.0);
        } else {
            self.aot.clear();
        }
    }

    /// Executes an already-pushed top frame through its AOT entry or resume
    /// function. Called from `Realm::dispatch`.
    pub(crate) fn run_aot_frame(
        &mut self,
        func: u32,
        base: usize,
        closure: V,
        pc: u32,
        argc: usize,
        host: &mut dyn Host,
    ) -> Option<Run<Control>> {
        if self.aot.native_depth >= MAX_NATIVE_DEPTH {
            return None;
        }
        let result = if pc == 0 {
            let entry = self.aot.entry(func)?;
            let mut stack = [V::UNDEFINED; 16];
            let mut heap_args = Vec::new();
            let args: &[V] = if argc <= stack.len() {
                let avail = self.regs.len().saturating_sub(base).min(argc);
                stack[..avail].copy_from_slice(&self.regs[base..base + avail]);
                &stack[..argc]
            } else {
                let avail = self.regs.len().saturating_sub(base).min(argc);
                heap_args.resize(argc, V::UNDEFINED);
                heap_args[..avail].copy_from_slice(&self.regs[base..base + avail]);
                &heap_args[..]
            };
            self.aot.native_depth += 1;
            let res = entry(self, closure, args, host);
            self.aot.native_depth -= 1;
            res
        } else {
            let resume = self.aot.resume(func)?;
            let slice_len = self.regs.len().saturating_sub(base);
            let mut stack = [V::UNDEFINED; 96];
            let mut heap_regs = Vec::new();
            let saved: &[V] = if slice_len <= stack.len() {
                stack[..slice_len].copy_from_slice(&self.regs[base..]);
                &stack[..slice_len]
            } else {
                heap_regs.extend_from_slice(&self.regs[base..]);
                &heap_regs[..]
            };
            self.aot.native_depth += 1;
            let res = resume(self, closure, pc, saved, argc, host);
            self.aot.native_depth -= 1;
            res
        };
        Some(match result {
            Ok(v) => Ok(Control::Return(v)),
            Err(AotFail::Throw(v)) => Ok(Control::Throw(v)),
            Err(AotFail::Failure(f)) => Err(f),
        })
    }

    // -----------------------------------------------------------------------
    // Calls: direct AOT-to-AOT, call-site cached, specialized helpers, fallback
    // -----------------------------------------------------------------------

    /// Cached guard for static direct calls to immutable module-global closures:
    /// avoids handle+page lookup on repeated calls within the same GC generation.
    #[inline(always)]
    pub fn aot_is_closure_cached(&mut self, call_site: usize, v: V, expected_func: u32) -> bool {
        let gen = self.string_generation;
        if let Some(site) = self.aot.call_sites.get(call_site) {
            let e = &site.entries[0];
            if e.target == v.bits() && e.gen == gen {
                if let AotCallTarget::Aot { func, .. } = e.resolved {
                    return func == expected_func;
                }
            }
        }
        if self.aot_is_closure_func(v, expected_func) {
            if let Some(bf) = self.aot.bound_fn(expected_func) {
                if let Some(site) = self.aot.call_sites.get_mut(call_site) {
                    site.entries[0] = AotCallEntry {
                        target: v.bits(),
                        gen,
                        resolved: AotCallTarget::Aot {
                            func: bf.func,
                            reg_count: bf.reg_count,
                            preserve_args: bf.preserve_args,
                            entry: bf.entry,
                        },
                    };
                }
            }
            return true;
        }
        false
    }

    /// Direct static call to a known translated function.
    #[inline(always)]
    pub fn aot_call_direct(
        &mut self,
        func: u32,
        reg_count: u32,
        preserve_args: bool,
        entry: AotFn,
        closure: V,
        args: &[V],
        host: &mut dyn Host,
    ) -> AotResult {
        self.check_frame_limit()?;
        self.count_call(counts::ORDINARY);
        #[cfg(debug_assertions)]
        {
            counts::bump(&self.state.counts.frames, 1);
            self.state
                .counts
                .func_ops
                .borrow_mut()
                .entry(func)
                .or_default()
                .1 += 1;
        }
        if reg_count >= 4096 {
            self.spend((reg_count / 4096) as u64)?;
        }
        let saved = if preserve_args { args.len() } else { 0 };
        let reg_bytes = (reg_count as usize + saved) * 8;
        let frame_total = reg_bytes + 48;
        #[cfg(debug_assertions)]
        let force_gc = self.gc_stress;
        #[cfg(not(debug_assertions))]
        let force_gc = false;
        let wanted = self.charged().saturating_add(frame_total);
        if force_gc || wanted > self.state.limits.heap_bytes || wanted as u64 > self.state.threshold
        {
            self.ensure_roots(args, Some(closure), |_| frame_total)?;
        }
        self.aot_frame_bytes += reg_bytes;
        self.frames.push(Frame {
            func,
            closure,
            base: self.regs.len(),
            argc: args.len(),
            pc: 0,
            dest: 0,
            iterator_result: false,
        });
        self.aot.native_depth += 1;
        let res = entry(self, closure, args, host);
        self.aot.native_depth -= 1;
        self.aot_frame_bytes -= reg_bytes;
        self.finish_direct_call(res, host)
    }

    #[inline(always)]
    fn finish_direct_call(&mut self, res: AotResult, host: &mut dyn Host) -> AotResult {
        match res {
            Ok(val) if !self.special_return() => {
                let val = if self.constructors.is_empty() {
                    val
                } else {
                    self.constructor_result(val)
                };
                self.pop_aot_frame();
                Ok(val)
            }
            Ok(val) => self.finish_special_direct_return(val, host),
            Err(err) => self.finish_direct_throw(err, host),
        }
    }

    #[inline(always)]
    fn pop_aot_frame(&mut self) {
        if !self.derived_fields.is_empty() {
            self.take_derived_fields();
        }
        let depth = self.frames.len();
        if !self.constructors.is_empty()
            && self
                .constructors
                .last()
                .is_some_and(|entry| entry.depth == depth)
        {
            self.constructors.pop();
        }
        if !self.resumptions.is_empty() && self.resumptions.last().is_some_and(|(d, _)| *d == depth)
        {
            self.resumptions.pop();
        }
        self.frames.pop();
    }

    #[cold]
    fn finish_special_direct_return(&mut self, value: V, host: &mut dyn Host) -> AotResult {
        let segment = match self.pause.take() {
            Some((frame, kind)) => Segment::Paused { frame, value, kind },
            None => Segment::Returned(value),
        };
        let boundary = self.frames.len() - 1;
        match self.return_segment(segment, host) {
            Ok((_, Some(v))) => Ok(v),
            Ok((_, None)) => Ok(self.run_current(boundary, host)?),
            Err(Failure::Thrown(msg)) => Err(AotFail::Throw(self.thrown_value(&msg)?)),
            Err(f) => Err(AotFail::Failure(f)),
        }
    }

    #[cold]
    fn finish_direct_throw(&mut self, err: AotFail, host: &mut dyn Host) -> AotResult {
        let thrown = match err {
            AotFail::Throw(v) => v,
            AotFail::Failure(Failure::Thrown(msg)) => self.thrown_value(&msg)?,
            AotFail::Failure(f) => {
                self.pop_aot_frame();
                return Err(AotFail::Failure(f));
            }
        };
        match self.take_delivery() {
            Some(Delivery::Generator(generator)) => {
                self.complete_generator(generator)?;
                self.pop_aot_frame();
                Err(AotFail::Throw(thrown))
            }
            Some(Delivery::Async(promise)) => {
                let scratch = self.roots.len();
                self.ensure_roots(&[promise, thrown], None, |_| 16)?;
                self.roots.extend([promise, thrown]);
                self.pop_aot_frame();
                let res = self.settle_js(promise, thrown, true, host);
                self.roots.truncate(scratch);
                res?;
                Ok(promise)
            }
            Some(Delivery::AsyncGenerator { generator, answer }) => {
                let scratch = self.roots.len();
                let live = [generator, answer, thrown];
                self.ensure_roots(&live, None, |_| 24)?;
                self.roots.extend(live);
                let boundary = self.frames.len() - 1;
                let frame_iter = self.frames.last().unwrap().iterator_result;
                self.pop_aot_frame();
                let res = self.reject_async_generator(generator, answer, 0, thrown, host);
                self.roots.truncate(scratch);
                match res? {
                    Some(v) => Ok(v),
                    None => {
                        self.frames.last_mut().unwrap().iterator_result = frame_iter;
                        Ok(self.run_current(boundary, host)?)
                    }
                }
            }
            Some(Delivery::Keep(_) | Delivery::Constructor { .. }) | None => {
                self.pop_aot_frame();
                Err(AotFail::Throw(thrown))
            }
        }
    }

    #[inline(always)]
    fn cache_call_site(&mut self, call_site: usize, target: V, resolved: AotCallTarget) {
        let gen = self.string_generation;
        if let Some(site) = self.aot.call_sites.get_mut(call_site) {
            for e in &mut site.entries {
                if e.target == target.bits() && e.gen == gen {
                    e.resolved = resolved;
                    return;
                }
            }
            let slot = (site.next & 1) as usize;
            site.entries[slot] = AotCallEntry {
                target: target.bits(),
                gen,
                resolved,
            };
            site.next = site.next.wrapping_add(1);
        }
    }

    #[inline(always)]
    fn lookup_call_site(&self, call_site: usize, target: V) -> AotCallTarget {
        let bits = target.bits();
        let gen = self.string_generation;
        if let Some(site) = self.aot.call_sites.get(call_site) {
            let e0 = &site.entries[0];
            if e0.target == bits && e0.gen == gen {
                return e0.resolved;
            }
            let e1 = &site.entries[1];
            if e1.target == bits && e1.gen == gen {
                return e1.resolved;
            }
        }
        AotCallTarget::Empty
    }

    #[inline(always)]
    fn call_method_aot_direct(
        &mut self,
        func: u32,
        reg_count: u32,
        preserve_args: bool,
        entry: AotFn,
        target: V,
        receiver: V,
        args: &[V],
        host: &mut dyn Host,
    ) -> AotResult {
        if args.len() < 15 {
            let mut full = [V::UNDEFINED; 16];
            full[0] = receiver;
            full[1..1 + args.len()].copy_from_slice(args);
            self.aot_call_direct(
                func,
                reg_count,
                preserve_args,
                entry,
                target,
                &full[..1 + args.len()],
                host,
            )
        } else {
            let mut full = Vec::with_capacity(1 + args.len());
            full.push(receiver);
            full.extend_from_slice(args);
            self.aot_call_direct(func, reg_count, preserve_args, entry, target, &full, host)
        }
    }

    /// Call-site cached `CallMethod`: skips handle+page lookup on repeated calls
    /// to either AOT closures or `K::BuiltinFn` builtins.
    #[inline]
    pub fn aot_call_method_site(
        &mut self,
        call_site: usize,
        target: V,
        receiver: V,
        args: &[V],
        host: &mut dyn Host,
    ) -> AotResult {
        match self.lookup_call_site(call_site, target) {
            AotCallTarget::Aot {
                func,
                reg_count,
                preserve_args,
                entry,
            } if self.aot.native_depth < MAX_NATIVE_DEPTH => {
                return self.call_method_aot_direct(
                    func,
                    reg_count,
                    preserve_args,
                    entry,
                    target,
                    receiver,
                    args,
                    host,
                );
            }
            AotCallTarget::Core { identity, method } => {
                return self.aot_call_core_slice(identity, method, receiver, args, false, host);
            }
            _ => {}
        }
        self.aot_call_method_miss(call_site, target, receiver, args, host)
    }

    #[cold]
    fn aot_call_method_miss(
        &mut self,
        call_site: usize,
        target: V,
        receiver: V,
        args: &[V],
        host: &mut dyn Host,
    ) -> AotResult {
        if target.handle_id(K::Closure).is_some() {
            let func = self.function(target)?;
            if let Some(bf) = self.aot.bound_fn(func) {
                self.cache_call_site(
                    call_site,
                    target,
                    AotCallTarget::Aot {
                        func: bf.func,
                        reg_count: bf.reg_count,
                        preserve_args: bf.preserve_args,
                        entry: bf.entry,
                    },
                );
                if self.aot.native_depth < MAX_NATIVE_DEPTH {
                    return self.call_method_aot_direct(
                        bf.func,
                        bf.reg_count,
                        bf.preserve_args,
                        bf.entry,
                        target,
                        receiver,
                        args,
                        host,
                    );
                }
            }
            return self.aot_call_interp_closure(func, target, receiver, args, host);
        }
        if target.handle_id(K::BuiltinFn).is_some() {
            let identity = self.word(target, K::BuiltinFn, 0)?;
            if let Some(method) = identity.core_operation() {
                self.cache_call_site(call_site, target, AotCallTarget::Core { identity, method });
                return self.aot_call_core_slice(identity, method, receiver, args, false, host);
            }
        }
        if let Some(method) = target.core_operation() {
            return self.aot_call_core_slice(target, method, receiver, args, false, host);
        }
        self.aot_call_slow(target, receiver, args, false, host)
    }

    /// Uncached `CallMethod` (for internal callers like `delegate_next` / getters).
    #[inline]
    pub fn aot_call_method(
        &mut self,
        target: V,
        receiver: V,
        args: &[V],
        host: &mut dyn Host,
    ) -> AotResult {
        if target.handle_id(K::Closure).is_some() {
            let func = self.function(target)?;
            if self.aot.native_depth < MAX_NATIVE_DEPTH {
                if let Some(bf) = self.aot.bound_fn(func) {
                    return self.call_method_aot_direct(
                        bf.func,
                        bf.reg_count,
                        bf.preserve_args,
                        bf.entry,
                        target,
                        receiver,
                        args,
                        host,
                    );
                }
            }
            return self.aot_call_interp_closure(func, target, receiver, args, host);
        }
        if target.handle_id(K::BuiltinFn).is_some() {
            let identity = self.word(target, K::BuiltinFn, 0)?;
            if let Some(method) = identity.core_operation() {
                return self.aot_call_core_slice(identity, method, receiver, args, false, host);
            }
        }
        if let Some(method) = target.core_operation() {
            return self.aot_call_core_slice(target, method, receiver, args, false, host);
        }
        self.aot_call_slow(target, receiver, args, false, host)
    }

    /// Call-site cached `Call` (no receiver prepended — `args` passed as `r0..`).
    #[inline]
    pub fn aot_call_site(
        &mut self,
        call_site: usize,
        target: V,
        args: &[V],
        host: &mut dyn Host,
    ) -> AotResult {
        match self.lookup_call_site(call_site, target) {
            AotCallTarget::Aot {
                func,
                reg_count,
                preserve_args,
                entry,
            } if self.aot.native_depth < MAX_NATIVE_DEPTH => {
                return self.aot_call_direct(
                    func,
                    reg_count,
                    preserve_args,
                    entry,
                    target,
                    args,
                    host,
                );
            }
            AotCallTarget::Core { identity, method } => {
                return self.aot_call_core_slice(identity, method, V::UNDEFINED, args, false, host);
            }
            _ => {}
        }
        self.aot_call_miss(call_site, target, args, host)
    }

    #[cold]
    fn aot_call_miss(
        &mut self,
        call_site: usize,
        target: V,
        args: &[V],
        host: &mut dyn Host,
    ) -> AotResult {
        if target.handle_id(K::Closure).is_some() {
            let func = self.function(target)?;
            if let Some(bf) = self.aot.bound_fn(func) {
                self.cache_call_site(
                    call_site,
                    target,
                    AotCallTarget::Aot {
                        func: bf.func,
                        reg_count: bf.reg_count,
                        preserve_args: bf.preserve_args,
                        entry: bf.entry,
                    },
                );
                if self.aot.native_depth < MAX_NATIVE_DEPTH {
                    return self.aot_call_direct(
                        bf.func,
                        bf.reg_count,
                        bf.preserve_args,
                        bf.entry,
                        target,
                        args,
                        host,
                    );
                }
            }
            let boundary = self.frames.len();
            self.count_call(counts::ORDINARY);
            self.frame(func, target, args, 0)?;
            return self.run_interp_boundary(boundary, host);
        }
        if target.handle_id(K::BuiltinFn).is_some() {
            let identity = self.word(target, K::BuiltinFn, 0)?;
            if let Some(method) = identity.core_operation() {
                self.cache_call_site(call_site, target, AotCallTarget::Core { identity, method });
                return self.aot_call_core_slice(identity, method, V::UNDEFINED, args, false, host);
            }
        }
        if let Some(method) = target.core_operation() {
            return self.aot_call_core_slice(target, method, V::UNDEFINED, args, false, host);
        }
        self.aot_call_slow(target, V::UNDEFINED, args, false, host)
    }

    /// Fast `CallConstructor` from AOT code.
    #[inline]
    pub fn aot_call_constructor(
        &mut self,
        target: V,
        receiver: V,
        args: &[V],
        host: &mut dyn Host,
    ) -> AotResult {
        self.aot_call_slow(target, receiver, args, true, host)
    }

    fn aot_call_interp_closure(
        &mut self,
        func: u32,
        target: V,
        receiver: V,
        args: &[V],
        host: &mut dyn Host,
    ) -> AotResult {
        let boundary = self.frames.len();
        self.count_call(counts::ORDINARY);
        if args.len() < 15 {
            let mut full = [V::UNDEFINED; 16];
            full[0] = receiver;
            full[1..1 + args.len()].copy_from_slice(args);
            self.frame(func, target, &full[..1 + args.len()], 0)?;
        } else {
            let mut full = Vec::with_capacity(1 + args.len());
            full.push(receiver);
            full.extend_from_slice(args);
            self.frame(func, target, &full, 0)?;
        }
        self.run_interp_boundary(boundary, host)
    }

    fn run_interp_boundary(&mut self, boundary: usize, host: &mut dyn Host) -> AotResult {
        match self.run_current(boundary, host) {
            Ok(v) => Ok(v),
            Err(Failure::Thrown(msg)) => {
                let v = match self.thrown.take() {
                    Some(v) => v,
                    None => self.thrown_value(&msg)?,
                };
                Err(AotFail::Throw(v))
            }
            Err(f) => Err(AotFail::Failure(f)),
        }
    }

    #[inline]
    fn aot_call_core_slice(
        &mut self,
        _identity: V,
        method: (Group, Builtin),
        receiver: V,
        args: &[V],
        construct: bool,
        host: &mut dyn Host,
    ) -> AotResult {
        #[cfg(debug_assertions)]
        {
            if let Some(cid) = _identity.core_id() {
                *self
                    .state
                    .counts
                    .builtin_calls
                    .borrow_mut()
                    .entry(cid)
                    .or_default() += 1;
            }
            self.executed
                .insert(((method.0 as u32) << 16) | method.1 as u32);
        }
        if !construct {
            match method {
                (Group::Array, Builtin::IsArray) => {
                    let x = args.first().copied().unwrap_or(V::UNDEFINED);
                    if x.handle_id(K::Proxy).is_none() {
                        self.spend(args.len() as u64)?;
                        return Ok(V::bool(x.handle_id(K::Array).is_some()));
                    }
                }
                (Group::Number, Builtin::IsNaN) => {
                    let x = args.first().copied().unwrap_or(V::UNDEFINED);
                    self.spend(args.len() as u64)?;
                    return Ok(V::bool(x.as_number().is_some_and(f64::is_nan)));
                }
                (Group::Number, Builtin::IsFinite) => {
                    let x = args.first().copied().unwrap_or(V::UNDEFINED);
                    self.spend(args.len() as u64)?;
                    return Ok(V::bool(x.as_number().is_some_and(f64::is_finite)));
                }
                (Group::Generator, _) => {
                    self.spend(args.len() as u64)?;
                    return self.aot_generator_step(
                        method.1,
                        receiver,
                        args.first().copied().unwrap_or(V::UNDEFINED),
                        host,
                    );
                }
                (Group::Global, Builtin::DelegateNext) => {
                    self.spend(args.len() as u64)?;
                    return self.aot_delegate_next(
                        args.first().copied().unwrap_or(V::UNDEFINED),
                        args.get(1).copied().unwrap_or(V::UNDEFINED),
                        args.get(2).copied().unwrap_or(V::UNDEFINED),
                        host,
                    );
                }
                _ => {}
            }
        }
        let scratch = self.roots.len();
        let res = (|| -> AotResult {
            if !construct {
                match method {
                    (Group::Function, Builtin::Call | Builtin::Apply) => {
                        if !self.is_callable(receiver) {
                            return Err(type_error().into());
                        }
                        self.spend(args.len() as u64)?;
                        let target = receiver;
                        let new_recv = args.first().copied().unwrap_or(V::UNDEFINED);
                        if method.1 == Builtin::Apply {
                            let apply_args = self.apply_arguments(
                                args.get(1).copied().unwrap_or(V::UNDEFINED),
                                host,
                            )?;
                            return self.aot_call_method(target, new_recv, &apply_args, host);
                        }
                        let rest = if args.len() > 1 { &args[1..] } else { &[] };
                        return self.aot_call_method(target, new_recv, rest, host);
                    }
                    (Group::Global, Builtin::CallArray) => {
                        self.spend(args.len() as u64)?;
                        let target = args.first().copied().unwrap_or(V::UNDEFINED);
                        let new_recv = args.get(1).copied().unwrap_or(V::UNDEFINED);
                        let arr_args =
                            self.materialize(args.get(2).copied().unwrap_or(V::UNDEFINED))?;
                        return self.aot_call_method(target, new_recv, &arr_args, host);
                    }
                    (Group::AsyncGenerator, _) => {
                        self.spend(args.len() as u64)?;
                        let boundary = self.frames.len();
                        let out = self.dispatch_async_generator(
                            method.1,
                            receiver,
                            args.first().copied().unwrap_or(V::UNDEFINED),
                            0,
                            host,
                        )?;
                        return match out {
                            Some(v) => Ok(v),
                            None => self.run_interp_boundary(boundary, host),
                        };
                    }
                    (
                        Group::Global,
                        Builtin::PrivateGet | Builtin::PrivateSet | Builtin::PrivateHas,
                    ) => {
                        self.spend(args.len() as u64)?;
                        let boundary = self.frames.len();
                        let out = self.private_access(
                            method.1,
                            args.first().copied().unwrap_or(V::UNDEFINED),
                            args.get(1).copied().unwrap_or(V::UNDEFINED),
                            args.get(2).copied().unwrap_or(V::UNDEFINED),
                            0,
                            host,
                        )?;
                        return match out {
                            Some(v) => Ok(v),
                            None => self.run_interp_boundary(boundary, host),
                        };
                    }
                    (Group::Global, Builtin::InitializeInstance) => {
                        self.spend(args.len() as u64)?;
                        let boundary = self.frames.len();
                        let out = self.dispatch_initializer(
                            args.first().copied().unwrap_or(V::UNDEFINED),
                            args.get(1).copied().unwrap_or(V::UNDEFINED),
                            0,
                        )?;
                        return match out {
                            Some(v) => Ok(v),
                            None => self.run_interp_boundary(boundary, host),
                        };
                    }
                    (Group::Global, Builtin::Construct | Builtin::ConstructArray) => {
                        self.spend(args.len() as u64)?;
                        let target = args.first().copied().unwrap_or(V::UNDEFINED);
                        let new_target = args.get(1).copied().unwrap_or(V::UNDEFINED);
                        let values = if method.1 == Builtin::ConstructArray {
                            self.materialize(args.get(2).copied().unwrap_or(V::UNDEFINED))?
                        } else {
                            args.get(2..).unwrap_or_default().to_vec()
                        };
                        let boundary = self.frames.len();
                        let out = self.dispatch_constructor(target, new_target, values, 0, host)?;
                        return match out {
                            Some(v) => Ok(v),
                            None => self.run_interp_boundary(boundary, host),
                        };
                    }
                    _ => {}
                }
            }
            Ok(self.call_core(method, receiver, args, construct, host)?)
        })();
        self.roots.truncate(scratch);
        res
    }

    #[cold]
    fn aot_call_slow(
        &mut self,
        mut target: V,
        receiver: V,
        args: &[V],
        construct: bool,
        host: &mut dyn Host,
    ) -> AotResult {
        let scratch = self.roots.len();
        let res = (|| -> AotResult {
            if self.kind_matches(target, K::BoundFn) || target.handle_id(K::Proxy).is_some() {
                let boundary = self.frames.len();
                let outcome =
                    self.dispatch_call(target, receiver, args.to_vec(), construct, 0, host)?;
                return match outcome {
                    Some(v) => Ok(v),
                    None => self.run_interp_boundary(boundary, host),
                };
            }
            let mut allocated = None;
            if self.kind_matches(target, K::Class) {
                let ctor = self.word(target, K::Class, 0)?;
                if !matches!(ctor.core_operation(), Some((Group::Errors, _))) {
                    return Err(type_error().into());
                }
                let obj = self.instance(self.word(target, K::Class, 2)?)?;
                self.root(obj)?;
                allocated = Some(obj);
                target = ctor;
            }
            if self.kind_matches(target, K::NativeFn) {
                return Ok(self.call_resolver(target, args, host)?);
            }
            let identity = self.builtin_identity(target)?.unwrap_or(target);
            if let Some(id) = identity.typed_id() {
                if construct != self.typed()?.is_constructor(id) {
                    return Err(type_error().into());
                }
                let recv = allocated.unwrap_or(receiver);
                return Ok(self.typed()?.call(self, id, recv, args, host)?);
            }
            if let Some(method) = identity.core_operation() {
                let recv = allocated.unwrap_or(receiver);
                return self.aot_call_core_slice(identity, method, recv, args, construct, host);
            }
            if let Some(id) = identity.intl_id() {
                return Ok(self.call_intl(id, receiver, args, construct, host)?);
            }
            let func = self.function(target)?;
            self.aot_call_interp_closure(func, target, receiver, args, host)
        })();
        self.roots.truncate(scratch);
        res
    }

    // -----------------------------------------------------------------------
    // Direct AOT construction (`\0construct`), generator step & delegateNext
    // -----------------------------------------------------------------------

    /// Direct AOT `\0construct(target, new_target, ...args)` with 2-entry class cache.
    #[inline]
    pub fn aot_construct_site(
        &mut self,
        construct_site: usize,
        target: V,
        new_target: V,
        args: &[V],
        host: &mut dyn Host,
    ) -> AotResult {
        #[cfg(debug_assertions)]
        {
            if let Some(cid) = V::builtin("global", b"\0construct").and_then(V::core_id) {
                *self
                    .state
                    .counts
                    .builtin_calls
                    .borrow_mut()
                    .entry(cid)
                    .or_default() += 1;
            }
            self.executed
                .insert(((Group::Global as u32) << 16) | Builtin::Construct as u32);
        }
        if target == new_target && self.aot.native_depth < MAX_NATIVE_DEPTH {
            let bits = target.bits();
            let str_gen = self.string_generation;
            let shapes_gen = self.feedback.shapes_generation;
            let proto_epoch = self.feedback.epoch;
            let cached = self.aot.construct_sites.get(construct_site).and_then(|s| {
                for e in &s.entries {
                    if e.target_bits == bits
                        && e.str_gen == str_gen
                        && e.shapes_gen == shapes_gen
                        && e.proto_epoch == proto_epoch
                    {
                        return Some(*e);
                    }
                }
                None
            });
            if let Some(ce) = cached {
                return self.aot_construct_cached(ce, target, args, host);
            }
        }
        self.aot_construct_slow(construct_site, target, new_target, args, host)
    }

    #[inline(always)]
    fn aot_construct_cached(
        &mut self,
        ce: AotConstructEntry,
        target: V,
        args: &[V],
        host: &mut dyn Host,
    ) -> AotResult {
        self.spend((2 + args.len()) as u64 + ce.proto_fuel)?;
        self.check_frame_limit()?;
        let own = match self.aot_record_fast(K::Object, &[V::number(0.0)]) {
            Some(o) => o,
            None => self.empty_object()?,
        };
        let receiver = match self.aot_record_fast(K::Instance, &[own, ce.proto]) {
            Some(r) => r,
            None => {
                let scratch = self.roots.len();
                self.root(own)?;
                let r = self.record(K::Instance, &[own, ce.proto], None);
                self.roots.truncate(scratch);
                r?
            }
        };
        if let Some(ibf) = ce.init_bf {
            let rm = self.aot_roots.len();
            self.aot_roots.push(receiver);
            let res = self.aot_call_direct(
                ibf.func,
                ibf.reg_count,
                ibf.preserve_args,
                ibf.entry,
                ce.init,
                &[receiver],
                host,
            );
            self.aot_roots.truncate(rm);
            res?;
        }
        let Some(cbf) = ce.ctor_bf else {
            return Ok(receiver);
        };
        let cdepth = self.frames.len() + 1;
        #[cfg(debug_assertions)]
        let force_gc = self.gc_stress;
        #[cfg(not(debug_assertions))]
        let force_gc = false;
        let wanted = self.charged().saturating_add(24);
        if force_gc || wanted > self.state.limits.heap_bytes || wanted as u64 > self.state.threshold
        {
            let rm = self.aot_roots.len();
            self.aot_roots.push(receiver);
            let r = self.ensure_roots(args, Some(target), |_| 24);
            self.aot_roots.truncate(rm);
            r?;
        }
        self.constructors.push(Construction {
            depth: cdepth,
            target,
            receiver,
        });
        let res = self.call_method_aot_direct(
            cbf.func,
            cbf.reg_count,
            cbf.preserve_args,
            cbf.entry,
            ce.ctor,
            receiver,
            args,
            host,
        );
        if self.constructors.last().is_some_and(|c| c.depth == cdepth) {
            self.constructors.pop();
        }
        res
    }

    #[cold]
    fn aot_construct_slow(
        &mut self,
        construct_site: usize,
        target: V,
        new_target: V,
        args: &[V],
        host: &mut dyn Host,
    ) -> AotResult {
        // Check if this is a plain non-derived JS class with bound AOT init/ctor
        // that we can cache for direct AOT construction.
        if target == new_target
            && self.aot.native_depth < MAX_NATIVE_DEPTH
            && target.handle_id(K::Class).is_some()
        {
            if let Ok(bytes) = self.state.heap.record_bytes(target, K::Class) {
                let nwords = bytes.len() / 8;
                if nwords == 5 || nwords == 3 {
                    let ctor = heap::word_at(bytes, 0).unwrap_or(V::UNDEFINED);
                    let parent = heap::word_at(bytes, 1).unwrap_or(V::UNDEFINED);
                    let init = if nwords == 5 {
                        heap::word_at(bytes, 3).unwrap_or(V::UNDEFINED)
                    } else {
                        V::UNDEFINED
                    };
                    let template = if nwords == 5 {
                        heap::word_at(bytes, 4).unwrap_or(V::UNDEFINED)
                    } else {
                        V::UNDEFINED
                    };
                    let non_derived = nwords == 3 || parent == V::UNDEFINED;
                    let init_bf = if init == V::UNDEFINED {
                        Some(None)
                    } else if init.handle_id(K::Closure).is_some() {
                        self.function(init)
                            .ok()
                            .and_then(|f| self.aot.bound_fn(f))
                            .map(Some)
                    } else {
                        None
                    };
                    let ctor_bf = if ctor == V::UNDEFINED {
                        Some(None)
                    } else if ctor.handle_id(K::Closure).is_some() {
                        self.function(ctor)
                            .ok()
                            .and_then(|f| self.aot.bound_fn(f))
                            .map(Some)
                    } else {
                        None
                    };
                    if non_derived && template == V::UNDEFINED {
                        if let (Some(init_bf), Some(ctor_bf)) = (init_bf, ctor_bf) {
                            let gen_before = self.string_generation;
                            let fuel_before = self.state.fuel;
                            let proto = self.get_value(target, Key::Name(b"prototype"), host)?;
                            let proto_fuel = self.state.fuel - fuel_before;
                            let proto = if proto.is_object() {
                                proto
                            } else {
                                self.standard_prototype()?
                            };
                            self.mark_proto(proto)?;
                            let ce = AotConstructEntry {
                                target_bits: target.bits(),
                                str_gen: self.string_generation,
                                shapes_gen: self.feedback.shapes_generation,
                                proto_epoch: self.feedback.epoch,
                                proto,
                                proto_fuel,
                                init,
                                init_bf,
                                ctor,
                                ctor_bf,
                            };
                            if self.string_generation == gen_before {
                                if let Some(site) = self.aot.construct_sites.get_mut(construct_site)
                                {
                                    let slot = (site.next & 1) as usize;
                                    site.entries[slot] = ce;
                                    site.next = site.next.wrapping_add(1);
                                }
                            }
                            // Proto fuel was already spent above; only spend arg fuel now.
                            let mut ce_now = ce;
                            ce_now.proto_fuel = 0;
                            return self.aot_construct_cached(ce_now, target, args, host);
                        }
                    }
                }
            }
        }
        self.spend((2 + args.len()) as u64)?;
        let scratch = self.roots.len();
        let boundary = self.frames.len();
        let out = self.dispatch_constructor(target, new_target, args.to_vec(), 0, host);
        self.roots.truncate(scratch);
        match out? {
            Some(v) => Ok(v),
            None => self.run_interp_boundary(boundary, host),
        }
    }

    /// Direct AOT generator resume without `self.regs.extend`, `.to_vec()`,
    /// `Delivery::Generator`, or `dispatch()` round-trip.
    #[inline]
    fn aot_generator_step(
        &mut self,
        op: Builtin,
        generator: V,
        value: V,
        host: &mut dyn Host,
    ) -> AotResult {
        let mode = match op {
            Builtin::Next => Resume::Next,
            Builtin::GeneratorReturn => Resume::Return,
            Builtin::GeneratorThrow => Resume::Throw,
            _ => return Err(type_error().into()),
        };
        let (status, frame) = {
            let gb = self.state.heap.record_bytes(generator, K::Generator)?;
            (heap::word_at(gb, 0)?, heap::word_at(gb, 1)?)
        };
        if status == V::int(1) {
            return Err(type_error().into());
        }
        if status == V::int(0) && self.aot.native_depth < MAX_NATIVE_DEPTH {
            let mut stack = [V::UNDEFINED; 96];
            let fast_info = (|| -> Option<(V, u32, usize, Option<usize>, usize)> {
                let sb = self.state.heap.record_bytes(frame, K::Suspended).ok()?;
                let nwords = sb.len() / 8;
                if nwords < 4 {
                    return None;
                }
                let terms = nwords - 4;
                if terms > stack.len() {
                    return None;
                }
                let closure = heap::word_at(sb, 0).ok()?;
                let pc = Self::index(heap::word_at(sb, 1).ok()?)? as u32;
                let argc = Self::index(heap::word_at(sb, 2).ok()?)?;
                let dest_v = heap::word_at(sb, 3).ok()?;
                if dest_v == V::UNDEFINED && mode != Resume::Next {
                    return None;
                }
                let dest = Self::index(dest_v);
                for (i, slot) in stack[..terms].iter_mut().enumerate() {
                    *slot = heap::word_at(sb, 4 + i).ok()?;
                }
                Some((closure, pc, argc, dest, terms))
            })();
            if let Some((closure, pc, argc, dest, terms)) = fast_info {
                let func = self.function(closure)?;
                if let Some(resume_fn) = self.aot.resume(func) {
                    self.check_frame_limit()?;
                    self.count_call(counts::RESUME);
                    #[cfg(debug_assertions)]
                    {
                        counts::bump(&self.state.counts.frames, 1);
                        counts::bump(&self.state.counts.suspended_words[1], terms as u64);
                    }
                    self.spend(terms as u64)?;
                    let reg_bytes = terms * 8;
                    let frame_total = reg_bytes + 64;
                    #[cfg(debug_assertions)]
                    let force_gc = self.gc_stress;
                    #[cfg(not(debug_assertions))]
                    let force_gc = false;
                    let wanted = self.charged().saturating_add(frame_total);
                    if force_gc
                        || wanted > self.state.limits.heap_bytes
                        || wanted as u64 > self.state.threshold
                    {
                        self.ensure_roots(&[generator, frame, value], None, |_| frame_total)?;
                    }
                    if let Some(d) = dest {
                        if d < terms {
                            stack[d] = value;
                        }
                    }
                    self.state.heap.set_word(generator, 0, V::int(1))?;
                    let depth = self.frames.len() + 1;
                    self.aot_frame_bytes += reg_bytes;
                    self.frames.push(Frame {
                        argc,
                        func,
                        pc,
                        base: self.regs.len(),
                        closure,
                        dest: 0,
                        iterator_result: false,
                    });
                    self.resumptions.push((depth, mode));
                    let rm = self.aot_roots.len();
                    self.aot_roots.push(generator);
                    self.aot.native_depth += 1;
                    let res = resume_fn(self, closure, pc, &stack[..terms], argc, host);
                    self.aot.native_depth -= 1;
                    self.aot_roots.truncate(rm);
                    self.aot_frame_bytes -= reg_bytes;
                    self.pop_aot_frame();
                    let scratch = self.roots.len();
                    let out = match res {
                        Ok(val) => {
                            if let Some((new_frame, Pause::Yield(forward))) = self.pause.take() {
                                self.state.heap.set_word(generator, 1, new_frame)?;
                                self.state.heap.set_word(generator, 0, V::int(0))?;
                                if forward {
                                    Ok(val)
                                } else {
                                    Ok(self.iterator_result(val, false)?)
                                }
                            } else {
                                self.complete_generator(generator)?;
                                Ok(self.iterator_result(val, true)?)
                            }
                        }
                        Err(err) => {
                            self.complete_generator(generator)?;
                            Err(err)
                        }
                    };
                    self.roots.truncate(scratch);
                    return out;
                }
            }
        }
        let scratch = self.roots.len();
        let boundary = self.frames.len();
        let out = self.dispatch_generator(op, generator, value, 0);
        self.roots.truncate(scratch);
        match out? {
            Some(v) => Ok(v),
            None => self.run_interp_boundary(boundary, host),
        }
    }

    /// Direct AOT `\0delegateNext(record, mode, value)` avoiding `vec![value]`
    /// and interpreter `dispatch()` round-trip.
    #[inline]
    fn aot_delegate_next(
        &mut self,
        record: V,
        mode: V,
        value: V,
        host: &mut dyn Host,
    ) -> AotResult {
        if mode == V::int(0) {
            let fast = (|| -> Option<(V, V)> {
                let bytes = self
                    .state
                    .heap
                    .record_bytes(record, K::IteratorRecord)
                    .ok()?;
                let cursor = heap::word_at(bytes, 2).ok()?;
                if cursor != V::UNDEFINED {
                    return None;
                }
                let iterator = heap::word_at(bytes, 0).ok()?;
                let method = heap::word_at(bytes, 1).ok()?;
                if matches!(method, V::NULL | V::UNDEFINED) {
                    return None;
                }
                Some((iterator, method))
            })();
            if let Some((iterator, method)) = fast {
                let result = self.aot_call_method(method, iterator, &[value], host)?;
                if !result.is_object() {
                    return Err(type_error().into());
                }
                return Ok(result);
            }
        }
        let scratch = self.roots.len();
        let boundary = self.frames.len();
        let out = self.delegate_next(record, mode, value, Some(0), host);
        self.roots.truncate(scratch);
        match out? {
            Some(v) => Ok(v),
            None => self.run_interp_boundary(boundary, host),
        }
    }

    // -----------------------------------------------------------------------
    // Specialized CoreGlobal helpers (zero Vec allocation!)
    // -----------------------------------------------------------------------

    #[inline]
    pub fn aot_core_helper(
        &mut self,
        helper_const: usize,
        args: &[V],
        host: &mut dyn Host,
    ) -> AotResult {
        let identity =
            self.state.program.as_ref().unwrap().0.helpers[helper_const].ok_or_else(type_error)?;
        let method = identity.core_operation().ok_or_else(type_error)?;
        self.aot_call_core_slice(identity, method, V::UNDEFINED, args, false, host)
    }

    #[inline(always)]
    pub fn aot_argument_count(&mut self, argc: usize) -> AotResult {
        self.spend(1)?;
        Ok(V::number(argc.saturating_sub(1) as f64))
    }

    #[inline(always)]
    pub fn aot_property_key(&mut self, v: V, host: &mut dyn Host) -> AotResult {
        self.spend(1)?;
        if matches!(v.reference(), Some((K::String | K::Symbol, _))) {
            return Ok(v);
        }
        Ok(self.to_property_key(v, host)?)
    }

    /// Zero-`Vec`, single-lookup `\0function(f, name, length, source, constructable)`.
    #[inline]
    pub fn aot_init_function(&mut self, args: &[V]) -> AotResult {
        #[cfg(debug_assertions)]
        {
            if let Some(cid) = V::builtin("global", b"\0function").and_then(V::core_id) {
                *self
                    .state
                    .counts
                    .builtin_calls
                    .borrow_mut()
                    .entry(cid)
                    .or_default() += 1;
            }
            self.executed
                .insert(((Group::Global as u32) << 16) | Builtin::InitializeFunction as u32);
        }
        self.spend(args.len() as u64)?;
        if args.len() >= 5 {
            let f = args[0];
            let name = args[1];
            let length = args[2];
            let source = args[3];
            let constructable = args[4];
            if f.handle_id(K::Closure).is_some()
                && name.handle_id(K::String).is_some()
                && source.handle_id(K::String).is_some()
                && Self::index(length).is_some()
                && constructable.as_bool().is_some()
            {
                let mut stack = [V::UNDEFINED; 24];
                let copy_len = (|| -> Option<usize> {
                    let bytes = self.state.heap.record_bytes(f, K::Closure).ok()?;
                    let nwords = bytes.len() / 8;
                    if nwords == 0 || nwords + 5 > stack.len() {
                        return None;
                    }
                    let func_id = Self::index(heap::word_at(bytes, 0).ok()?)?;
                    let captures = self
                        .state
                        .program
                        .as_ref()?
                        .0
                        .functions
                        .get(func_id)?
                        .captures as usize;
                    if nwords != 1 + captures {
                        return None;
                    }
                    for (i, slot) in stack[..nwords].iter_mut().enumerate() {
                        *slot = heap::word_at(bytes, i).ok()?;
                    }
                    stack[nwords] = V::UNDEFINED;
                    stack[nwords + 1] = name;
                    stack[nwords + 2] = length;
                    stack[nwords + 3] = source;
                    stack[nwords + 4] = constructable;
                    Some(nwords + 5)
                })();
                if let Some(total) = copy_len {
                    self.record(K::Closure, &stack[..total], Some(f))?;
                    return Ok(f);
                }
            }
        }
        let scratch = self.roots.len();
        let res = self.initialize_function(args);
        self.roots.truncate(scratch);
        Ok(res?)
    }

    // -----------------------------------------------------------------------
    // Generator / Async suspension helpers (identical K::Suspended image!)
    // -----------------------------------------------------------------------

    pub fn aot_generator_start(
        &mut self,
        asynchronous: bool,
        resume_pc: u32,
        regs: &[V],
        argc: usize,
        host: &mut dyn Host,
    ) -> AotResult {
        let scratch = self.roots.len();
        let res = (|| -> AotResult {
            let closure = self.frames.last().ok_or_else(type_error)?.closure;
            let prototype = self.get_value(closure, Key::Name(b"prototype"), host)?;
            let prototype = if prototype.is_object() {
                prototype
            } else {
                self.generator_prototypes_aot(asynchronous)?.1
            };
            self.root(prototype)?;
            let frame = self.aot_suspend_regs(resume_pc, argc, V::UNDEFINED, regs)?;
            let g = if asynchronous {
                self.record(
                    K::AsyncGenerator,
                    &[V::int(0), frame, prototype, V::UNDEFINED, V::UNDEFINED],
                    None,
                )?
            } else {
                self.record(K::Generator, &[V::int(0), frame, prototype], None)?
            };
            Ok(g)
        })();
        self.roots.truncate(scratch);
        res
    }

    pub fn aot_async_start(&mut self) -> AotResult {
        self.async_start()?;
        Ok(V::UNDEFINED)
    }

    pub fn aot_yield(
        &mut self,
        value: V,
        forward: V,
        resume_pc: u32,
        resume_dest: u32,
        regs: &[V],
        argc: usize,
    ) -> AotResult {
        self.resumption()?;
        let frame = self.aot_suspend_regs(resume_pc, argc, V::number(resume_dest.into()), regs)?;
        self.pause = Some((frame, Pause::Yield(forward == V::bool(true))));
        Ok(value)
    }

    pub fn aot_await(
        &mut self,
        value: V,
        resume_pc: u32,
        resume_dest: u32,
        regs: &[V],
        argc: usize,
        host: &mut dyn Host,
    ) -> AotResult {
        self.resumption()?;
        let scratch = self.roots.len();
        let res = (|| -> AotResult {
            let value = self.await_resolved(value, host)?;
            self.root(value)?;
            let frame =
                self.aot_suspend_regs(resume_pc, argc, V::number(resume_dest.into()), regs)?;
            self.pause = Some((frame, Pause::Await));
            Ok(value)
        })();
        self.roots.truncate(scratch);
        res
    }

    #[inline(always)]
    pub fn aot_resume_kind(&mut self) -> AotResult {
        Ok(V::number(self.resumption()? as u8 as f64))
    }

    fn aot_suspend_regs(&mut self, pc: u32, argc: usize, resume_dest: V, regs: &[V]) -> Run<V> {
        let frame = self.frames.last().ok_or_else(type_error)?;
        let closure = if frame.closure == V::UNDEFINED {
            let func = V::number(f64::from(frame.func));
            let closure = self.record(K::Closure, &[func], None)?;
            self.root(closure)?;
            closure
        } else {
            self.kind(frame.closure, K::Closure)?;
            frame.closure
        };
        let terms = regs.len();
        #[cfg(debug_assertions)]
        counts::bump(&self.state.counts.suspended_words[0], terms as u64);
        self.spend(terms as u64)?;
        let total = 4 + terms;
        if total <= 96 {
            let mut words = [V::UNDEFINED; 96];
            words[0] = closure;
            words[1] = V::number(pc.into());
            words[2] = V::number(argc as f64);
            words[3] = resume_dest;
            words[4..total].copy_from_slice(regs);
            self.reserve(terms * 8)?;
            self.record(K::Suspended, &words[..total], None)
        } else {
            let mut words = Vec::with_capacity(total);
            words.push(closure);
            words.push(V::number(pc.into()));
            words.push(V::number(argc as f64));
            words.push(resume_dest);
            self.reserve(terms * 8)?;
            words.extend_from_slice(regs);
            self.record(K::Suspended, &words, None)
        }
    }

    // -----------------------------------------------------------------------
    // Exception catching in AOT frames
    // -----------------------------------------------------------------------

    #[cold]
    pub fn aot_catch(
        &mut self,
        err: AotFail,
        func: u32,
        pc: u32,
        handlers_len: usize,
    ) -> Result<V, AotFail> {
        let thrown = match err {
            AotFail::Throw(v) => v,
            AotFail::Failure(Failure::Thrown(msg)) => self.thrown_value(&msg)?,
            AotFail::Failure(f) => return Err(AotFail::Failure(f)),
        };
        self.record_throw_site(thrown, func, pc);
        self.spend(1 + handlers_len as u64)?;
        Ok(thrown)
    }

    #[cold]
    pub fn aot_throw_site(&mut self, val: V, func: u32, pc: u32, handlers_len: usize) -> AotFail {
        self.record_throw_site(val, func, pc);
        if let Err(f) = self.spend(1 + handlers_len as u64) {
            return AotFail::Failure(f);
        }
        AotFail::Throw(val)
    }
}
