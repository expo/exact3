use super::*;
use core_builtin::arg;
use exact_js_builtins_core::{Group, Operation as Op};
use heap::type_error;
use vm::Control;

pub(super) const DISCARD: u32 = u32::MAX;
pub(super) const NATIVE_LIMIT: u32 = 32;

impl Realm {
    pub(super) fn store_call(&mut self, dest: u32, result: Option<V>) -> Run<Control> {
        if let Some(value) = result {
            if dest != DISCARD {
                let base = self.frames.last().unwrap().base();
                self.regs[base + dest as usize] = value;
            }
        }
        Ok(Control::Next)
    }

    /// Counts a call by the kind of callee it reaches; development only.
    #[inline(always)]
    pub(super) fn count_call(&self, _kind: usize) {
        #[cfg(debug_assertions)]
        counts::bump(&self.state.counts.calls[_kind], 1);
    }

    pub(super) fn dispatch_call(
        &mut self,
        mut target: V,
        mut receiver: V,
        mut args: Vec<V>,
        mut construct: bool,
        dest: u32,
        host: &mut dyn Host,
    ) -> Run<Option<V>> {
        loop {
            if self.kind_matches(target, K::BoundFn) {
                self.count_call(counts::BOUND);
                self.spend(1)?;
                args = self.bound_arguments(target, &args)?;
                if !construct {
                    receiver = self.word(target, K::BoundFn, 1)?;
                }
                target = self.bound_target(target)?;
                if construct && self.kind_matches(target, K::Class) {
                    target = self.constructor(target)?;
                    if target == V::UNDEFINED {
                        return Ok(Some(receiver));
                    }
                    construct = false;
                }
                continue;
            }
            let identity = self.builtin_identity(target)?.unwrap_or(target);
            if let Some(method) = identity.core_operation() {
                self.count_call(counts::NATIVE);
                #[cfg(debug_assertions)]
                self.executed
                    .insert(((method.0 as u32) << 16) | method.1 as u32);
                match method {
                    (Group::Function, Op::Call | Op::Apply) => {
                        if construct || !self.is_callable(receiver) {
                            return Err(type_error());
                        }
                        self.spend(args.len() as u64)?;
                        target = receiver;
                        receiver = arg(&args, 0);
                        if method.1 == Op::Apply {
                            args = self.apply_arguments(arg(&args, 1), host)?;
                        } else if !args.is_empty() {
                            args.remove(0);
                        }
                        continue;
                    }
                    (Group::Global, Op::CallArray) if !construct => {
                        self.spend(args.len() as u64)?;
                        target = arg(&args, 0);
                        receiver = arg(&args, 1);
                        args = self.materialize(arg(&args, 2))?;
                        continue;
                    }
                    _ => {
                        return self
                            .dispatch_builtin(method, receiver, &args, construct, dest, host);
                    }
                }
            }
            if self.kind_matches(target, K::Closure) {
                self.count_call(counts::ORDINARY);
                args.insert(0, receiver);
                self.frame(self.function(target)?, target, &args, dest)?;
                return Ok(None);
            }
            if target.handle_id(K::Proxy).is_some() && !construct && self.is_callable(target) {
                // [[Call]] of a proxy (ECMA-262 §10.5.12) continues as a VM call
                // of its target, or of its `apply` trap with (target, this, list).
                let (inner, handler, trap) = self.trap_method(target, proxy::Trap::Apply, host)?;
                if matches!(trap, V::NULL | V::UNDEFINED) {
                    target = inner;
                    continue;
                }
                self.count_call(counts::TRAP);
                self.spend(args.len() as u64)?;
                self.root_all(&[inner, handler, trap, receiver])?;
                self.root_all(&args)?;
                let list = self.record(K::Array, &args, None)?;
                self.root(list)?;
                args = vec![inner, receiver, list];
                receiver = handler;
                target = trap;
                continue;
            }
            if !self.kind_matches(target, K::Proxy) {
                self.count_call(counts::NATIVE);
            }
            if target.handle_id(K::Proxy).is_some() && construct {
                // A construct reaching a proxy is its [[Construct]], with the
                // proxy as the new target.
                return self.proxy_construct(target, target, &args, host).map(Some);
            }
            if target.handle_id(K::Proxy).is_some() {
                return self.proxy_call(target, receiver, &args, host).map(Some);
            }
            if self.kind_matches(target, K::NativeFn) {
                return self.call_resolver(target, &args, host).map(Some);
            }
            if self.kind_matches(target, K::Class) {
                let ctor = self.word(target, K::Class, 0)?;
                let method = ctor
                    .core_operation()
                    .filter(|(group, _)| *group == Group::Errors)
                    .ok_or_else(type_error)?;
                let object = self.instance(self.word(target, K::Class, 2)?)?;
                self.root(object)?;
                return self.core_call(method, object, &args, host).map(Some);
            }
            if let Some(id) = identity.typed_id() {
                let typed = self.typed()?;
                if typed.is_constructor(id) == construct {
                    return typed.call(self, id, receiver, &args, host).map(Some);
                }
            }
            if let Some(id) = identity.intl_id() {
                return self
                    .call_intl(id, receiver, &args, construct, host)
                    .map(Some);
            }
            return Err(type_error());
        }
    }

    pub(super) fn dispatch_builtin(
        &mut self,
        method: (Group, Op),
        receiver: V,
        args: &[V],
        construct: bool,
        dest: u32,
        host: &mut dyn Host,
    ) -> Run<Option<V>> {
        if !construct {
            match method {
                (Group::Global, Op::DelegateNext) => {
                    self.spend(args.len() as u64)?;
                    return self.delegate_next(
                        arg(args, 0),
                        arg(args, 1),
                        arg(args, 2),
                        Some(dest),
                        host,
                    );
                }
                (Group::AsyncGenerator, _) => {
                    self.spend(args.len() as u64)?;
                    return self.dispatch_async_generator(
                        method.1,
                        receiver,
                        arg(args, 0),
                        dest,
                        host,
                    );
                }
                (Group::Generator, _) => {
                    self.spend(args.len() as u64)?;
                    return self.dispatch_generator(method.1, receiver, arg(args, 0), dest);
                }
                (Group::Global, Op::PrivateGet | Op::PrivateSet | Op::PrivateHas) => {
                    self.spend(args.len() as u64)?;
                    return self.private_access(
                        method.1,
                        arg(args, 0),
                        arg(args, 1),
                        arg(args, 2),
                        dest,
                        host,
                    );
                }
                (Group::Global, Op::InitializeInstance) => {
                    self.spend(args.len() as u64)?;
                    return self.dispatch_initializer(arg(args, 0), arg(args, 1), dest);
                }
                (Group::Global, Op::Construct | Op::ConstructArray) => {
                    self.spend(args.len() as u64)?;
                    let target = arg(args, 0);
                    let new_target = arg(args, 1);
                    if method.1 == Op::ConstructArray {
                        let values = self.materialize(arg(args, 2))?;
                        return self
                            .dispatch_constructor_slice(target, new_target, &values, dest, host);
                    }
                    let values = args.get(2..).unwrap_or_default();
                    return self.dispatch_constructor_slice(target, new_target, values, dest, host);
                }
                _ => {}
            }
        }
        self.call_core(method, receiver, args, construct, host)
            .map(Some)
    }

    pub(super) fn is_forwarding_thunk(&self, target: V) -> Run<bool> {
        // If only the wrapper fits, the inner call must raise with that wrapper
        // on the observable error stack.
        if self.frames.len() + self.delegating.len() + 1 >= vm::FRAME_LIMIT
            && !self.seeded(counts::Seed::WrapperSkippedAtLimit)
        {
            return Ok(false);
        }
        let Some(id) = target.handle_id(K::Closure) else {
            return Ok(false);
        };
        let Some(entry) = self.state.heap.entry_for(id, K::Closure) else {
            return Ok(false);
        };
        let bytes = self.state.heap.entry_bytes(entry)?;
        let func = heap::word_at(bytes, 0)?
            .as_number()
            .ok_or_else(type_error)? as u32;
        Ok(self.forward_call_pc(func)?.is_some())
    }

    /// Where `func` is proven to call its first argument and return what
    /// the call returns.
    fn forward_call_pc(&self, func: u32) -> Run<Option<u32>> {
        let body = &self.program_ref()?.functions[func as usize];
        if self.seeded(counts::Seed::ForwardUnproven) && body.registers >= 2 {
            return Ok(Some(0));
        }
        Ok(body.forward_call_pc)
    }

    pub(super) fn call_stack_closure(
        &mut self,
        target: V,
        thunk_func: u32,
        upval_base: usize,
        dest: u32,
    ) -> Run<()> {
        let target_func = self.function(target)?;
        let Some(call_pc) = self.forward_call_pc(target_func)? else {
            return Err(type_error());
        };
        let count = self.program_ref()?.functions[thunk_func as usize].registers as usize;
        if self.frames.len() + self.delegating.len() + 1 >= vm::FRAME_LIMIT {
            return Err(Failure::Thrown("RangeError: call stack depth".into()));
        }
        #[cfg(debug_assertions)]
        counts::bump(&self.state.counts.frames, 2);
        self.count_call(counts::ORDINARY);
        self.count_call(counts::ORDINARY);
        self.spend(1 + (count / 4096) as u64)?;
        self.ensure_roots(&[], Some(target), |_| count * 8 + 96)?;
        let base = self.regs.len();
        self.regs.resize(base + count, V::UNDEFINED);
        let mut wrapper = Frame::new(target_func, target, base, base, 0, dest)?;
        wrapper.pc = call_pc + 1;
        wrapper.top |= FORWARD_RETURN;
        let upval_tag = V::number(f64::from(
            u32::try_from(upval_base).map_err(|_| heap::oom())?,
        ));
        let inner = Frame::new(thunk_func, upval_tag, base, base, 1, 0)?;
        self.frames.push(wrapper);
        self.frames.push(inner);
        Ok(())
    }
}

/// A native call's arguments, copied out of the registers: up to eight to
/// the stack, more to a vector.
pub(super) struct Window {
    few: [V; 8],
    many: Vec<V>,
    len: usize,
}
impl Window {
    pub(super) fn of(regs: &[V]) -> Self {
        let mut window = Window {
            few: [V::UNDEFINED; 8],
            many: Vec::new(),
            len: regs.len(),
        };
        match window.few.get_mut(..regs.len()) {
            Some(few) => few.copy_from_slice(regs),
            None => window.many.extend_from_slice(regs),
        }
        window
    }
    pub(super) fn args(&self) -> &[V] {
        self.few.get(..self.len).unwrap_or(&self.many)
    }
}

/// What `execute` completes outside its own frame. Every level of nested
/// native callback keeps one frame of `execute` on the stack, and in an
/// unoptimized build each `?` and each argument window of an arm is a slot of
/// that frame whichever arm runs, so the arms below are functions that are
/// never inlined into it (LLP 1189 E1).
impl Realm {
    /// Enters a bound closure whose receiver, bound arguments and call
    /// arguments fit nine registers; `false` leaves the call to the general
    /// bound path.
    #[inline(never)]
    pub(super) fn bound_frame(
        &mut self,
        target: V,
        arg_start: usize,
        len: usize,
        dest: u32,
    ) -> Run<bool> {
        let bytes = self.state.heap.bytes(target)?;
        let words = bytes.as_chunks::<8>().0;
        let Some((&[inner_w, recv_w, _], bound)) = words.split_first_chunk::<3>() else {
            return Ok(false);
        };
        let inner = V::word(u64::from_le_bytes(inner_w));
        let total = 1 + bound.len() + len;
        if inner.handle_id(K::Closure).is_none() || total > 9 {
            return Ok(false);
        }
        let mut stack = [V::UNDEFINED; 9];
        stack[0] = V::word(u64::from_le_bytes(recv_w));
        for (dst, src) in stack[1..1 + bound.len()].iter_mut().zip(bound) {
            *dst = V::word(u64::from_le_bytes(*src));
        }
        stack[1 + bound.len()..total].copy_from_slice(&self.regs[arg_start..arg_start + len]);
        let bound_len = bound.len();
        let arg_count = bound_len + len;
        self.count_call(counts::BOUND);
        self.spend(1)?;
        self.spend(bound_len as u64)?;
        self.reserve(arg_count.checked_mul(8).ok_or_else(heap::oom)?)?;
        self.count_call(counts::ORDINARY);
        self.frame(self.function(inner)?, inner, &stack[..total], dest)?;
        Ok(true)
    }

    /// A typed-array operation on the `args.1` registers from `args.0`.
    #[inline(never)]
    pub(super) fn typed_window(
        &mut self,
        id: u16,
        receiver: V,
        args: (usize, usize),
        host: &mut dyn Host,
    ) -> Run<V> {
        let window = Window::of(&self.regs[args.0..args.0 + args.1]);
        self.typed()?.call(self, id, receiver, window.args(), host)
    }

    /// An internationalization operation on the `args.1` registers from `args.0`.
    #[inline(never)]
    pub(super) fn intl_window(
        &mut self,
        id: u16,
        receiver: V,
        args: (usize, usize),
        construct: bool,
        host: &mut dyn Host,
    ) -> Run<V> {
        let window = Window::of(&self.regs[args.0..args.0 + args.1]);
        self.call_intl(id, receiver, window.args(), construct, host)
    }

    /// A generator's `next`, `return` or `throw` on its one argument.
    #[inline(never)]
    pub(super) fn generator_call(
        &mut self,
        name: Op,
        receiver: V,
        args: (usize, usize),
        dest: u32,
    ) -> Run<Control> {
        self.spend(args.1 as u64)?;
        let value = if args.1 > 0 {
            self.regs[args.0]
        } else {
            V::UNDEFINED
        };
        let outcome = self.dispatch_generator(name, receiver, value, dest)?;
        self.store_call(dest, outcome)
    }

    /// `Call`, `CallMethod` and `CallConstructor`.
    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn call_instruction(
        &mut self,
        inst: verify::Instruction,
        host: &mut dyn Host,
    ) -> Run<Control> {
        use exact_js_vm_api::bytecode::Op::{Call, CallConstructor, CallMethod};
        let [a, b, c, d, e] = inst.args;
        let base = self.frames.last().unwrap().base();
        let op = inst.op;
        let mut target = self.regs[base + b as usize];
        let (start, len) = if op == Call { (c, d) } else { (d, e) };
        if op != CallConstructor
            && self.kind_matches(target, K::BoundFn)
            && self.bound_frame(target, base + start as usize, len as usize, a)?
        {
            return Ok(Control::Next);
        }
        if self.kind_matches(target, K::BoundFn) || target.handle_id(K::Proxy).is_some() {
            let receiver = if op != Call {
                self.regs[base + c as usize]
            } else {
                V::UNDEFINED
            };
            let args = self.regs[base + start as usize..base + (start + len) as usize].to_vec();
            let outcome =
                self.dispatch_call(target, receiver, args, op == CallConstructor, a, host)?;
            return self.store_call(a, outcome);
        }
        let mut allocated = None;
        if self.kind_matches(target, K::Class) {
            let ctor = self.word(target, K::Class, 0)?;
            if !matches!(ctor.core_operation(), Some((Group::Errors, _))) {
                return Err(type_error());
            }
            let obj = self.instance(self.word(target, K::Class, 2)?)?;
            self.root(obj)?;
            allocated = Some(obj);
            target = ctor;
        }
        if self.kind_matches(target, K::NativeFn) {
            let mut args = [V::UNDEFINED; 2];
            let count = (len as usize).min(args.len());
            let start = base + start as usize;
            args[..count].copy_from_slice(&self.regs[start..start + count]);
            self.regs[base + a as usize] = self.call_resolver(target, &args[..count], host)?;
            return Ok(Control::Next);
        }
        let identity = self.builtin_identity(target)?.unwrap_or(target);
        if let Some(id) = identity.typed_id() {
            if (op == CallConstructor) != self.typed()?.is_constructor(id) {
                return Err(type_error());
            }
            let receiver = allocated.unwrap_or_else(|| {
                if op != Call {
                    self.regs[base + c as usize]
                } else {
                    V::UNDEFINED
                }
            });
            let args = (base + start as usize, len as usize);
            self.regs[base + a as usize] = self.typed_window(id, receiver, args, host)?;
            return Ok(Control::Next);
        }
        if let Some(method) = identity.core_operation() {
            let arg_start = base + start as usize;
            let arg_len = len as usize;
            // A generator's `next`, `return` and `throw` take one
            // argument and no argument vector.
            if method.0 == Group::Generator && op != CallConstructor {
                let receiver = allocated.unwrap_or_else(|| {
                    if op != Call {
                        self.regs[base + c as usize]
                    } else {
                        V::UNDEFINED
                    }
                });
                return self.generator_call(method.1, receiver, (arg_start, arg_len), a);
            }
            if method.0 == Group::Global {
                match method.1 {
                    Op::GeneratorStart => {
                        return Ok(Control::Return(self.generator_start(false, host)?));
                    }
                    Op::AsyncGeneratorStart => {
                        return Ok(Control::Return(self.generator_start(true, host)?));
                    }
                    Op::AsyncStart => {
                        self.async_start()?;
                        return Ok(Control::Next);
                    }
                    Op::Yield | Op::Await => {
                        self.resumption()?;
                        let mut value = if arg_len > 0 {
                            self.regs[arg_start]
                        } else {
                            V::UNDEFINED
                        };
                        let pause = if method.1 == Op::Await {
                            value = self.await_resolved(value, host)?;
                            self.root(value)?;
                            suspension::Pause::Await
                        } else {
                            let delegate = if arg_len > 1 {
                                self.regs[arg_start + 1]
                            } else {
                                V::UNDEFINED
                            };
                            suspension::Pause::Yield(delegate == V::bool(true))
                        };
                        let frame = self.suspend(V::number(a.into()))?;
                        self.pause = Some((frame, pause));
                        return Ok(Control::Return(value));
                    }
                    _ => {}
                }
            }
            let construct = op == CallConstructor;
            let receiver = allocated.unwrap_or_else(|| {
                if op != Call {
                    self.regs[base + c as usize]
                } else {
                    V::UNDEFINED
                }
            });
            let outcome = if matches!(
                method,
                (Group::Function, Op::Call | Op::Apply) | (Group::Global, Op::CallArray)
            ) {
                let args = self.regs[arg_start..arg_start + arg_len].to_vec();
                self.dispatch_call(identity, receiver, args, construct, a, host)?
            } else {
                let window = Window::of(&self.regs[arg_start..arg_start + arg_len]);
                let args = window.args();
                let args = if self.seeded(counts::Seed::NativeWindowCut) {
                    &args[..args.len().min(1)]
                } else {
                    args
                };
                self.dispatch_builtin(method, receiver, args, construct, a, host)?
            };
            return self.store_call(a, outcome);
        }
        if let Some(id) = identity.intl_id() {
            let receiver = if op == Call {
                V::UNDEFINED
            } else {
                self.regs[base + c as usize]
            };
            let args = (base + start as usize, len as usize);
            self.regs[base + a as usize] =
                self.intl_window(id, receiver, args, op == CallConstructor, host)?;
            return Ok(Control::Next);
        }
        let func = self.function(target)?;
        let receiver = usize::from(op != Call);
        let argc = receiver + len as usize;
        // From fuel schedule 8 a method call whose receiver register
        // is just below its arguments starts the callee's window at
        // the receiver, nothing copied, in a function the verifier
        // proved safe for it (`liveness`).
        let window = op == CallMethod && c + 1 == start && self.windows()?;
        if window && !self.seeded(counts::Seed::FrameCopy) {
            self.count_call(counts::ORDINARY);
            self.frame_in_place(func, target, base + c as usize, argc, a)?;
            return Ok(Control::Next);
        }
        let mut stack = [V::UNDEFINED; 9];
        let mut heap = Vec::new();
        let args = if argc <= stack.len() && !self.seeded(counts::Seed::ArgumentVector) {
            &mut stack[..argc]
        } else {
            #[cfg(debug_assertions)]
            counts::bump(&self.state.counts.argument_vectors, u64::from(argc != 0));
            heap.resize(argc, V::UNDEFINED);
            &mut heap[..]
        };
        if op != Call {
            args[0] = self.regs[base + c as usize];
        }
        let from = base + start as usize;
        args[receiver..].copy_from_slice(&self.regs[from..from + len as usize]);
        if window {
            // As a window would, the copying route leaves the dead
            // registers from the receiver up cleared.
            self.regs[base + c as usize..].fill(V::UNDEFINED);
        }
        self.count_call(counts::ORDINARY);
        self.frame(func, target, args, a)?;
        return Ok(Control::Next);
    }

    /// `Construct`: `new` on a window of argument registers.
    #[inline(never)]
    pub(super) fn construct_instruction(
        &mut self,
        inst: verify::Instruction,
        base: usize,
        host: &mut dyn Host,
    ) -> Run<Control> {
        let [a, b, c, d, e] = inst.args;
        let reg = |i: u32| self.regs[base + i as usize];
        let target = reg(b);
        let new_target = reg(c);
        let arg_start = base + d as usize;
        let arg_len = e as usize;
        let mut stack = [V::UNDEFINED; 8];
        let mut heap_args = Vec::new();
        let args: &[V] = if arg_len <= stack.len() {
            self.pay_sized(arg_len)?;
            self.doing(arg_len);
            stack[..arg_len].copy_from_slice(&self.regs[arg_start..arg_start + arg_len]);
            &stack[..arg_len]
        } else {
            for at in (0..arg_len).step_by(work::BATCH) {
                let batch = work::BATCH.min(arg_len - at);
                self.pay_sized(batch)?;
                self.doing(batch);
                heap_args.reserve(batch);
                heap_args.extend_from_slice(&self.regs[arg_start + at..arg_start + at + batch]);
                self.holding(heap_args.capacity());
            }
            &heap_args
        };
        let outcome = self.dispatch_constructor_slice(target, new_target, args, a, host)?;
        self.store_call(a, outcome)
    }

    /// The fields, private names, forwarding thunks, stack closures and lazy
    /// arrays of fuel schedule 11.
    #[inline(never)]
    pub(super) fn form_instruction(
        &mut self,
        inst: verify::Instruction,
        base: usize,
        host: &mut dyn Host,
    ) -> Run<Control> {
        use exact_js_vm_api::bytecode::Op::*;
        let [a, b, c, d, _] = inst.args;
        // Read only operands the verifier classified as registers.
        let reg = |i: u32| self.regs[base + i as usize];
        let value = match inst.op {
            DefineField => {
                self.define_public_field(reg(a), reg(b), reg(c), host)?;
                return Ok(Control::Next);
            }
            PrivateField => {
                self.define_private_field(reg(a), reg(b), reg(c), host)?;
                return Ok(Control::Next);
            }
            PrivateGet => {
                let outcome =
                    self.private_access(Op::PrivateGet, reg(b), reg(c), V::UNDEFINED, a, host)?;
                return self.store_call(a, outcome);
            }
            PrivateSet => {
                let outcome =
                    self.private_access(Op::PrivateSet, reg(a), reg(b), reg(c), DISCARD, host)?;
                return self.store_call(DISCARD, outcome);
            }
            PrivateHas => {
                let outcome =
                    self.private_access(Op::PrivateHas, reg(b), reg(c), V::UNDEFINED, a, host)?;
                return self.store_call(a, outcome);
            }
            IsForwardingThunk => V::bool(self.is_forwarding_thunk(reg(b))?),
            CallStackClosure => {
                self.call_stack_closure(reg(b), c, base + d as usize, a)?;
                return Ok(Control::Next);
            }
            LazyArrayLen => {
                let value = reg(b);
                if value == V::UNDEFINED {
                    V::int(0)
                } else {
                    V::number(self.array_length(value)? as f64)
                }
            }
            EnsureArray => {
                if reg(a) == V::UNDEFINED || self.seeded(counts::Seed::ArrayRemade) {
                    self.regs[base + a as usize] = self.record(K::Array, &[], None)?;
                }
                return Ok(Control::Next);
            }
            _ => return self.data_instruction(inst, base, host),
        };
        self.regs[base + a as usize] = value;
        Ok(Control::Next)
    }
}

impl Realm {
    /// The record of a closure over a window of capture registers:
    /// `NewClosure`, and otherwise `NewFunction`.
    #[inline(never)]
    pub(super) fn closure_instruction(&mut self, inst: verify::Instruction, base: usize) -> Run<V> {
        use exact_js_vm_api::bytecode::Op::*;
        let [_, b, c, d, e] = inst.args;
        Ok(match inst.op {
            NewClosure => {
                let mut words = vec![V::int(b as i32)];
                words.extend_from_slice(&self.regs[base + c as usize..base + (c + d) as usize]);
                self.record(K::Closure, &words, None)?
            }
            _ => {
                // The verifier proved the window holds the name and the
                // source after the function's captures.
                let (first, captures) = (base + c as usize, d as usize - 2);
                let (name, source) = (self.regs[first + captures], self.regs[first + captures + 1]);
                if !self.kind_matches(name, K::String) || !self.kind_matches(source, K::String) {
                    return Err(type_error());
                }
                let fields = [
                    V::UNDEFINED,
                    name,
                    V::int((e >> 1) as i32),
                    source,
                    V::bool(e & 1 != 0),
                ];
                // The record of a function of few captures is laid out
                // without a vector. Each batch of captures is paid for
                // before it is copied, and the vector grows only for a
                // batch paid for.
                let (mut few, mut many) = ([V::UNDEFINED; 14], Vec::new());
                let total = captures + 1 + functions::FUNCTION_FIELDS;
                if let Some(words) = few.get_mut(..total) {
                    self.pay_sized(captures)?;
                    self.doing(captures);
                    words[0] = V::int(b as i32);
                    words[1..=captures].copy_from_slice(&self.regs[first..first + captures]);
                    words[captures + 1..].copy_from_slice(&fields);
                    self.record(K::Closure, words, None)?
                } else {
                    for at in (0..captures).step_by(work::BATCH) {
                        let batch = work::BATCH.min(captures - at);
                        self.pay_sized(batch)?;
                        self.doing(batch);
                        many.reserve(batch + usize::from(at == 0));
                        if at == 0 {
                            many.push(V::int(b as i32));
                        }
                        many.extend_from_slice(&self.regs[first + at..first + at + batch]);
                        self.holding(many.capacity());
                    }
                    many.reserve_exact(fields.len());
                    many.extend_from_slice(&fields);
                    self.record(K::Closure, &many, None)?
                }
            }
        })
    }
}
