//! Ahead-of-time compiled safe-Rust execution support (LLP 1189 exploration).
use super::*;
use crate::vm::Control;
use exact_js_builtins_core::{Group, Operation as Builtin};
use heap::type_error;
use seam::Key;
use suspension::{Delivery, Pause, Segment};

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
    pub functions: &'static [CompiledFunction],
}

#[derive(Clone, Copy)]
pub(super) struct AotSlot {
    pub(super) shape_word: V,
    pub(super) shapes_generation: u64,
    pub(super) attrs_epoch: u64,
    pub(super) offset: usize,
    pub(super) prototype: Option<(V, V, u64)>,
    pub(super) fuel: u64,
    /// For SetProp shape transitions: target shape word (0 = none).
    pub(super) next_shape: u32,
}

impl Default for AotSlot {
    fn default() -> Self {
        Self {
            shape_word: V::UNDEFINED,
            shapes_generation: 0,
            attrs_epoch: 0,
            offset: 0,
            prototype: None,
            fuel: 0,
            next_shape: 0,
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
struct BoundFn {
    entry: AotFn,
    resume: Option<AotResumeFn>,
    reg_count: u32,
    preserve_args: bool,
}

#[derive(Default)]
pub(crate) struct AotState {
    bound: Vec<Option<BoundFn>>,
    pub(super) sites: Vec<AotSite>,
    pub(crate) native_depth: u32,
    pub(crate) bound_count: usize,
}

impl AotState {
    pub(crate) fn clear(&mut self) {
        self.bound.clear();
        self.sites.clear();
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
    fn bound_fn(&self, func: u32) -> Option<BoundFn> {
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
            let regs_copy = self.regs[base..].to_vec();
            self.aot.native_depth += 1;
            let res = resume(self, closure, pc, &regs_copy, argc, host);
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
    // Calls: direct AOT-to-AOT, specialized CoreGlobal helpers, builtins, fallback
    // -----------------------------------------------------------------------

    /// Direct static call to a known translated function (called when the caller
    /// already verified `aot_is_closure_func(closure, func)` and `aot_can_recurse()`).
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
                let val = self.constructor_result(val);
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
        if self
            .constructors
            .last()
            .is_some_and(|entry| entry.depth == depth)
        {
            self.constructors.pop();
        }
        if self.resumptions.last().is_some_and(|(d, _)| *d == depth) {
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
            Ok((_, None)) => {
                // `return_segment` pushed a continuation frame (e.g., derived constructor/fields).
                Ok(self.run_current(boundary, host)?)
            }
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

    /// Fast `CallMethod` from AOT code: `args_with_recv` has `[receiver, a0, a1, ...]`.
    #[inline]
    pub fn aot_call_method(
        &mut self,
        target: V,
        receiver: V,
        args: &[V],
        host: &mut dyn Host,
    ) -> AotResult {
        // Fast path 1: ordinary JS closure bound to AOT!
        if target.handle_id(K::Closure).is_some() {
            let func = self.function(target)?;
            if self.aot.native_depth < MAX_NATIVE_DEPTH {
                if let Some(bf) = self.aot.bound_fn(func) {
                    if args.len() < 15 {
                        let mut full = [V::UNDEFINED; 16];
                        full[0] = receiver;
                        full[1..1 + args.len()].copy_from_slice(args);
                        return self.aot_call_direct(
                            func,
                            bf.reg_count,
                            bf.preserve_args,
                            bf.entry,
                            target,
                            &full[..1 + args.len()],
                            host,
                        );
                    }
                    let mut full = Vec::with_capacity(1 + args.len());
                    full.push(receiver);
                    full.extend_from_slice(args);
                    return self.aot_call_direct(
                        func,
                        bf.reg_count,
                        bf.preserve_args,
                        bf.entry,
                        target,
                        &full,
                        host,
                    );
                }
            }
            // Fallback to interpreter for untranslated / updated closure or deep recursion.
            return self.aot_call_interp_closure(func, target, receiver, args, host);
        }
        // Fast path 2: core builtin without allocating a Vec!
        if let Some(method) = target.core_operation() {
            return self.aot_call_core_slice(target, method, receiver, args, false, host);
        }
        self.aot_call_slow(target, receiver, args, false, host)
    }

    /// Fast `Call` (no receiver prepended — `args` passed directly as `r0..`).
    #[inline]
    pub fn aot_call(&mut self, target: V, args: &[V], host: &mut dyn Host) -> AotResult {
        if target.handle_id(K::Closure).is_some() {
            let func = self.function(target)?;
            if self.aot.native_depth < MAX_NATIVE_DEPTH {
                if let Some(bf) = self.aot.bound_fn(func) {
                    return self.aot_call_direct(
                        func,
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
        if let Some(cid) = _identity.core_id() {
            *self
                .state
                .counts
                .builtin_calls
                .borrow_mut()
                .entry(cid)
                .or_default() += 1;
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
                    (Group::Global, Builtin::DelegateNext) => {
                        self.spend(args.len() as u64)?;
                        let boundary = self.frames.len();
                        let out = self.delegate_next(
                            args.first().copied().unwrap_or(V::UNDEFINED),
                            args.get(1).copied().unwrap_or(V::UNDEFINED),
                            args.get(2).copied().unwrap_or(V::UNDEFINED),
                            Some(0),
                            host,
                        )?;
                        return match out {
                            Some(v) => Ok(v),
                            None => self.run_interp_boundary(boundary, host),
                        };
                    }
                    (Group::Generator, _) => {
                        self.spend(args.len() as u64)?;
                        let boundary = self.frames.len();
                        let out = self.dispatch_generator(
                            method.1,
                            receiver,
                            args.first().copied().unwrap_or(V::UNDEFINED),
                            0,
                        )?;
                        return match out {
                            Some(v) => Ok(v),
                            None => self.run_interp_boundary(boundary, host),
                        };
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
        // Matches core_call(args.len() = 0) + ArgumentCount's spend(1).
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

    #[inline]
    pub fn aot_public_field(&mut self, obj: V, key: V, value: V, host: &mut dyn Host) -> AotResult {
        #[cfg(debug_assertions)]
        if let Some(cid) = V::builtin("global", b"\0publicField").and_then(V::core_id) {
            *self
                .state
                .counts
                .builtin_calls
                .borrow_mut()
                .entry(cid)
                .or_default() += 1;
        }
        self.spend(3)?;
        let scratch = self.roots.len();
        let res = self.class_operation(Builtin::PublicField, &[obj, key, value], host);
        self.roots.truncate(scratch);
        Ok(res?)
    }

    #[inline]
    pub fn aot_init_function(&mut self, args: &[V]) -> AotResult {
        #[cfg(debug_assertions)]
        if let Some(cid) = V::builtin("global", b"\0function").and_then(V::core_id) {
            *self
                .state
                .counts
                .builtin_calls
                .borrow_mut()
                .entry(cid)
                .or_default() += 1;
        }
        self.spend(args.len() as u64)?;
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
        let mut words = Vec::with_capacity(4 + terms);
        words.push(closure);
        words.push(V::number(pc.into()));
        words.push(V::number(argc as f64));
        words.push(resume_dest);
        self.spend(terms as u64)?;
        self.reserve(terms * 8)?;
        words.extend_from_slice(regs);
        self.record(K::Suspended, &words, None)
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
