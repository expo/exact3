//! Builtin, constructor, generator, suspension, and exception helpers for AOT Rust.
use super::*;
use aot::{AotConstructEntry, AotFail, AotResult, MAX_NATIVE_DEPTH};
use exact_js_builtins_core::{Group, Operation as Builtin};
use heap::type_error;
use seam::Key;
use suspension::{Pause, Resume};

impl Realm {
    #[inline]
    pub(super) fn aot_call_core_slice(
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
                (Group::Iterator, Builtin::Next) => {
                    if let Some(res) = self.aot_iterator_next_fast(receiver, args.len() as u64) {
                        return res;
                    }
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

    /// Fast `{ value, done }` iterator result allocation using `aot_record_fast`.
    #[inline(always)]
    fn aot_iterator_result(&mut self, value: V, done: bool) -> Run<V> {
        if let Some(shape) = self.iterator_result_shape {
            if self.fuel_version() >= 6
                && !self.seeded(counts::Seed::IteratorResult)
                && !self.state.shapes.full()
            {
                self.spend(2)?;
                if let Some(r) = self.aot_record_fast(
                    K::Object,
                    &[V::number(shape.0 as f64), value, V::bool(done)],
                ) {
                    return Ok(r);
                }
                let scratch = self.roots.len();
                let r = (|| -> Run<V> {
                    self.root(value)?;
                    self.pack_object(
                        shape,
                        &[V::UNDEFINED, value, V::UNDEFINED, V::bool(done)],
                        None,
                    )
                })();
                self.roots.truncate(scratch);
                return r;
            }
        }
        self.iterator_result(value, done)
    }

    /// Fast path for packed-array `ArrayIterator.prototype.next()` (70k calls in J4).
    #[inline(always)]
    fn aot_iterator_next_fast(&mut self, iter: V, argc: u64) -> Option<AotResult> {
        let shape = self.iterator_result_shape?;
        if self.fuel_version() < 6 || self.seeded(counts::Seed::IteratorResult) {
            return None;
        }
        let ib = self.state.heap.record_bytes(iter, K::Iterator).ok()?;
        let object = heap::word_at(ib, 0).ok()?;
        let mode = heap::word_at(ib, 1).ok()?;
        if mode != V::int(arrays::ITER_VALUES) {
            return None;
        }
        if object == V::UNDEFINED {
            if let Err(e) = self.spend(argc + 2) {
                return Some(Err(e.into()));
            }
            let obj = self.aot_record_fast(
                K::Object,
                &[V::number(shape.0 as f64), V::UNDEFINED, V::bool(true)],
            );
            return match obj {
                Some(r) => Some(Ok(r)),
                None => {
                    let scratch = self.roots.len();
                    let r = self.pack_object(
                        shape,
                        &[V::UNDEFINED, V::UNDEFINED, V::UNDEFINED, V::bool(true)],
                        None,
                    );
                    self.roots.truncate(scratch);
                    Some(r.map_err(Into::into))
                }
            };
        }
        let aid = object.handle_id(K::Array)?;
        let ae = self.state.heap.entry_for(aid, K::Array)?;
        if ae.elements == ElementKind::Dictionary {
            return None;
        }
        let cursor = heap::word_at(ib, 2).ok()?.as_number()? as usize;
        let ab = self.state.heap.entry_bytes(ae).ok()?;
        let len = ab.len() / 8;
        let (val, done) = if cursor >= len {
            if let Err(e) = self.state.heap.set_word(iter, 0, V::UNDEFINED) {
                return Some(Err(e.into()));
            }
            (V::UNDEFINED, true)
        } else {
            let elem = heap::word_at(ab, cursor).ok()?;
            if elem == V::HOLE {
                return None;
            }
            if let Err(e) = self
                .state
                .heap
                .set_word(iter, 2, V::number((cursor + 1) as f64))
            {
                return Some(Err(e.into()));
            }
            (elem, false)
        };
        if let Err(e) = self.spend(argc + 2) {
            return Some(Err(e.into()));
        }
        if let Some(r) =
            self.aot_record_fast(K::Object, &[V::number(shape.0 as f64), val, V::bool(done)])
        {
            return Some(Ok(r));
        }
        let scratch = self.roots.len();
        let r = (|| -> Run<V> {
            self.root(val)?;
            self.pack_object(
                shape,
                &[V::UNDEFINED, val, V::UNDEFINED, V::bool(done)],
                None,
            )
        })();
        self.roots.truncate(scratch);
        Some(r.map_err(Into::into))
    }

    #[cold]
    pub(super) fn aot_call_slow(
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

    /// Direct AOT generator resume using a stack buffer without `dispatch()` round-trip.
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
                                    Ok(self.aot_iterator_result(val, false)?)
                                }
                            } else {
                                self.complete_generator(generator)?;
                                Ok(self.aot_iterator_result(val, true)?)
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
    // Specialized CoreGlobal helpers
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
                    #[cfg(debug_assertions)]
                    let force_gc = self.gc_stress;
                    #[cfg(not(debug_assertions))]
                    let force_gc = false;
                    let bytes = total * 8;
                    let add = self.state.heap.additional(bytes, false, Some(f));
                    let wanted = self.charged().saturating_add(add);
                    if !force_gc
                        && wanted <= self.state.limits.heap_bytes
                        && wanted as u64 <= self.state.threshold
                    {
                        self.state.heap.put(
                            K::Closure,
                            heap::Payload::Words(&stack[..total]),
                            Some(f),
                        )?;
                    } else {
                        self.record(K::Closure, &stack[..total], Some(f))?;
                    }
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
