//! Ahead-of-time compiled safe-Rust execution support (LLP 1189 exploration).
use super::*;
use crate::vm::Control;
use exact_js_builtins_core::{Group, Operation as Builtin};
use suspension::{Delivery, Segment};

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
    pub set_elem_sites: usize,
    pub field_sites: usize,
    pub construct_sites: usize,
    pub has_sites: usize,
    pub instanceof_sites: usize,
    pub regsym_sites: usize,
    pub functions: &'static [CompiledFunction],
}

#[derive(Clone, Copy)]
pub(super) struct AotSlot {
    pub(super) shape_word: V,
    pub(super) shapes_generation: u64,
    pub(super) str_gen: u64,
    pub(super) offset: usize,
    /// For inherited/absent reads or SetProp shape transitions: `(expected_proto, feedback_epoch)`.
    pub(super) prototype: Option<(V, u32)>,
    /// For inherited reads (including DICTIONARY prototypes!): cached non-getter value.
    pub(super) cached_val: V,
    /// For SetProp new-property shape transitions: target shape word (`V::UNDEFINED` = overwrite).
    pub(super) next_shape: V,
    pub(super) field_count: u16,
    pub(super) fuel: u64,
}

impl Default for AotSlot {
    fn default() -> Self {
        Self {
            shape_word: V::UNDEFINED,
            shapes_generation: 0,
            str_gen: 0,
            offset: 0,
            prototype: None,
            cached_val: V::UNDEFINED,
            next_shape: V::UNDEFINED,
            field_count: 0,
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

#[derive(Clone, Copy, Default)]
pub(super) enum AotCallTarget {
    #[default]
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
    /// Inherited/DICTIONARY prototype hit: `(expected_proto, feedback_epoch, cached_val)`.
    pub(super) inherited: Option<(V, u32, V)>,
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
            inherited: None,
            fuel: 0,
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct AotElemSite {
    pub(super) entries: [AotElemSlot; 16],
    pub(super) len: u8,
    pub(super) next: u8,
}

#[derive(Clone, Copy)]
pub(super) struct AotSetElemSlot {
    pub(super) shape_word: V,
    pub(super) key_bits: u64,
    pub(super) str_gen: u64,
    pub(super) shapes_gen: u64,
    /// `V::UNDEFINED` = in-place overwrite at `offset`; otherwise shape transition.
    pub(super) next_shape: V,
    pub(super) expected_proto: V,
    pub(super) proto_epoch: u32,
    pub(super) offset: usize,
    pub(super) field_count: u16,
    pub(super) fuel: u64,
}

impl Default for AotSetElemSlot {
    fn default() -> Self {
        Self {
            shape_word: V::UNDEFINED,
            key_bits: 0,
            str_gen: 0,
            shapes_gen: 0,
            next_shape: V::UNDEFINED,
            expected_proto: V::UNDEFINED,
            proto_epoch: 0,
            offset: 0,
            field_count: 0,
            fuel: 0,
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct AotSetElemSite {
    pub(super) entries: [AotSetElemSlot; 16],
    pub(super) len: u8,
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
pub(super) struct AotHasSlot {
    pub(super) shape_word: V,
    pub(super) key_bits: u64,
    pub(super) str_gen: u64,
    pub(super) shapes_gen: u64,
    pub(super) expected_proto: V,
    pub(super) proto_epoch: u32,
    pub(super) found: bool,
    pub(super) fuel: u64,
}

impl Default for AotHasSlot {
    fn default() -> Self {
        Self {
            shape_word: V::UNDEFINED,
            key_bits: 0,
            str_gen: 0,
            shapes_gen: 0,
            expected_proto: V::UNDEFINED,
            proto_epoch: 0,
            found: false,
            fuel: 0,
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct AotHasSite {
    pub(super) entries: [AotHasSlot; 16],
    pub(super) len: u8,
    pub(super) next: u8,
}

#[derive(Clone, Copy)]
pub(super) struct AotInstanceOfSlot {
    pub(super) lhs_proto: V,
    pub(super) rhs_bits: u64,
    pub(super) rhs_shape: V,
    pub(super) str_gen: u64,
    pub(super) shapes_gen: u64,
    pub(super) proto_epoch: u32,
    pub(super) result: bool,
    pub(super) fuel: u64,
}

impl Default for AotInstanceOfSlot {
    fn default() -> Self {
        Self {
            lhs_proto: V::UNDEFINED,
            rhs_bits: 0,
            rhs_shape: V::UNDEFINED,
            str_gen: 0,
            shapes_gen: 0,
            proto_epoch: 0,
            result: false,
            fuel: 0,
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct AotInstanceOfSite {
    pub(super) entries: [AotInstanceOfSlot; 2],
    pub(super) next: u8,
}

#[derive(Clone, Copy)]
pub(super) struct AotRegSymSlot {
    pub(super) registry_bits: u64,
    pub(super) name_bits: u64,
    pub(super) str_gen: u64,
    pub(super) reg_len: usize,
    pub(super) symbol: V,
    pub(super) fuel: u64,
}

impl Default for AotRegSymSlot {
    fn default() -> Self {
        Self {
            registry_bits: 0,
            name_bits: 0,
            str_gen: 0,
            reg_len: 0,
            symbol: V::UNDEFINED,
            fuel: 0,
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct AotRegSymSite {
    pub(super) entries: [AotRegSymSlot; 2],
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
    pub(super) set_elem_sites: Vec<AotSetElemSite>,
    pub(super) field_sites: Vec<AotFieldSite>,
    pub(super) construct_sites: Vec<AotConstructSite>,
    pub(super) has_sites: Vec<AotHasSite>,
    pub(super) instanceof_sites: Vec<AotInstanceOfSite>,
    pub(super) regsym_sites: Vec<AotRegSymSite>,
    pub(super) watched_protos: Vec<V>,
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
            set_elem_sites: Vec::new(),
            field_sites: Vec::new(),
            construct_sites: Vec::new(),
            has_sites: Vec::new(),
            instanceof_sites: Vec::new(),
            regsym_sites: Vec::new(),
            watched_protos: Vec::new(),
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
        self.set_elem_sites.clear();
        self.field_sites.clear();
        self.construct_sites.clear();
        self.has_sites.clear();
        self.instanceof_sites.clear();
        self.regsym_sites.clear();
        self.watched_protos.clear();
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
            self.set_elem_sites
                .resize(module.set_elem_sites, AotSetElemSite::default());
            self.field_sites
                .resize(module.field_sites, AotFieldSite::default());
            self.construct_sites
                .resize(module.construct_sites, AotConstructSite::default());
            self.has_sites
                .resize(module.has_sites, AotHasSite::default());
            self.instanceof_sites
                .resize(module.instanceof_sites, AotInstanceOfSite::default());
            self.regsym_sites
                .resize(module.regsym_sites, AotRegSymSite::default());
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

    /// Cached guard for static direct calls to immutable module-global closures.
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
    pub(super) fn pop_aot_frame(&mut self) {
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
    pub(super) fn cache_call_site(&mut self, call_site: usize, target: V, resolved: AotCallTarget) {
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
    pub(super) fn lookup_call_site(&self, call_site: usize, target: V) -> AotCallTarget {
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
    pub(super) fn call_method_aot_direct(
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

    /// Call-site cached `CallMethod`.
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

    /// Call-site cached `Call` (no receiver prepended).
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

    pub(super) fn aot_call_interp_closure(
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

    pub(super) fn run_interp_boundary(
        &mut self,
        boundary: usize,
        host: &mut dyn Host,
    ) -> AotResult {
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
}
