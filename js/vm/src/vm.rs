use super::*;
use exact_js_builtins_core::Group;
use exact_js_builtins_core::Operation as Builtin;
use exact_js_vm_api::bytecode::Op;
use heap::type_error;
use verify::Literal;
pub(crate) enum Control {
    Next,
    Return(V),
    Throw(V),
}
impl Realm {
    pub(super) fn stack_text(&mut self, header: &[u8]) -> Run<V> {
        let mut bytes = header.to_vec();
        for f in self.frames.iter().rev().take(32) {
            bytes.extend(
                format!(
                    "\n    at function {} (pc {})",
                    f.func,
                    f.pc.saturating_sub(1)
                )
                .bytes(),
            )
        }
        self.text(&bytes)
    }
    pub(crate) fn program(&self) -> Run<Rc<verify::Program>> {
        self.state
            .program
            .as_ref()
            .map(|p| p.0.clone())
            .ok_or_else(|| Refusal::new("NoModule", "load verified bytecode").into())
    }
    pub(super) fn frame(&mut self, func: u32, closure: V, args: &[V], dest: u32) -> Run<()> {
        if self.frames.len() >= 10_000 {
            return Err(Failure::Thrown("RangeError: call stack depth".into()));
        }
        let count = self.program()?.functions[func as usize].registers as usize;
        let keep = self.program()?.functions[func as usize].preserve_args;
        let saved = if keep { args.len() } else { 0 };
        self.spend((count / 4096) as u64)?;
        self.reserve((count + saved) * 8 + 48)?;
        let base = self.regs.len();
        self.regs.resize(base + count, V::UNDEFINED);
        let n = args.len().min(count);
        self.regs[base..base + n].copy_from_slice(&args[..n]);
        if keep {
            self.regs.extend_from_slice(args)
        }
        self.frames.push(Frame {
            func,
            closure,
            base,
            argc: args.len(),
            pc: 0,
            dest,
        });
        Ok(())
    }
    pub(crate) fn function(&self, closure: V) -> Run<u32> {
        Ok(self
            .word(closure, K::Closure, 0)?
            .as_number()
            .ok_or_else(type_error)? as u32)
    }
    fn pop(&mut self) -> Frame {
        if self
            .constructors
            .last()
            .is_some_and(|entry| entry.depth == self.frames.len())
        {
            self.constructors.pop();
        }
        let frame = self.frames.pop().unwrap();
        self.regs.truncate(frame.base);
        frame
    }
    pub(crate) fn run(&mut self, func: u32, closure: V, args: &[V], host: &mut dyn Host) -> Run<V> {
        let boundary = self.frames.len();
        self.frame(func, closure, args, 0)?;
        self.run_current(boundary, host)
    }
    pub(super) fn run_current(&mut self, boundary: usize, host: &mut dyn Host) -> Run<V> {
        let p = self.program()?;
        loop {
            let f = self.frames.last().unwrap();
            let (func, base) = (f.func, f.base);
            let body = &p.functions[func as usize];
            let mut pc = f.pc;
            let inst = loop {
                if self.remaining == 0 {
                    self.frames.last_mut().unwrap().pc = pc;
                    return Err(Failure::Limit(LimitKind::Fuel));
                }
                let start = pc as usize;
                let first = body.code[start];
                if let Some(index) = first.reduction_index() {
                    if self.reduce_bytes(&body.reductions[index], base).is_some() {
                        continue;
                    }
                }
                let span = first.span().min(self.remaining) as usize;
                let regs = &mut self.regs[base..];
                let mut cold = None;
                let mut used = span;
                for (offset, &word) in body.code[start..start + span].iter().enumerate() {
                    pc += 1;
                    if !word.step(regs, &self.state.globals, &p.constants, &mut pc) {
                        cold = Some(word);
                        used = offset + 1;
                        break;
                    }
                }
                // Pure words can run against reserved fuel. Debit only the prefix
                // used, and include the next instruction before it can call out.
                #[cfg(test)]
                {
                    self.block_debits += 1;
                }
                let used = used as u64;
                self.remaining -= used;
                self.state.fuel = self.state.fuel.saturating_add(used);
                let Some(word) = cold else { continue };
                if let Some([a, b, key, site]) = word.packed_operands(Op::GetProp) {
                    if let Some((value, hops)) =
                        self.cached_inline_value(func, self.regs[base + b as usize], key, site)
                    {
                        if hops != 0 {
                            self.spend(u64::from(hops)).inspect_err(|_| {
                                self.frames.last_mut().unwrap().pc = pc;
                            })?;
                        }
                        self.regs[base + a as usize] = value;
                        continue;
                    }
                }
                if let Some([a, b, c, _]) = word.packed_operands(Op::GetElem) {
                    let obj = self.regs[base + b as usize];
                    let key = self.regs[base + c as usize];
                    if obj.handle_id(K::Array).is_some() {
                        if let Some(index) = Self::index(key) {
                            let value = self.element(obj, index).inspect_err(|_| {
                                self.frames.last_mut().unwrap().pc = pc;
                            })?;
                            if let Some(value) = value {
                                self.regs[base + a as usize] = value;
                                continue;
                            }
                        }
                    }
                }
                self.frames.last_mut().unwrap().pc = pc;
                break body.unpack(word);
            };
            let scratch = self.roots.len();
            let step = self.execute(inst, host);
            self.roots.truncate(scratch);
            let thrown = match step {
                Ok(Control::Next) => continue,
                Ok(Control::Return(value)) => {
                    let value = match self.constructors.last() {
                        Some(entry) if self.frames.len() == entry.depth && !value.is_object() => {
                            entry.receiver
                        }
                        _ => value,
                    };
                    let frame = self.pop();
                    if self.frames.len() > boundary {
                        let caller = self.frames.last().unwrap();
                        self.regs[caller.base + frame.dest as usize] = value;
                        continue;
                    }
                    return Ok(value);
                }
                Ok(Control::Throw(value)) => value,
                Err(Failure::Thrown(message)) => self.thrown_value(&message)?,
                Err(failure) => return Err(failure),
            };
            self.unwind_throw(&p, boundary, thrown)?;
        }
    }
    #[cold]
    fn unwind_throw(&mut self, program: &verify::Program, boundary: usize, thrown: V) -> Run<()> {
        loop {
            let frame = self.frames.last_mut().unwrap();
            let pc = frame.pc - 1;
            let handlers = &program.functions[frame.func as usize].handlers;
            self.spend(1 + handlers.len() as u64)?;
            if let Some(handler) = handlers
                .iter()
                .filter(|h| h.start <= pc && pc < h.end)
                .min_by_key(|h| h.end - h.start)
            {
                let frame = self.frames.last_mut().unwrap();
                frame.pc = handler.handler_pc;
                self.regs[frame.base + handler.catch_reg as usize] = thrown;
                return Ok(());
            }
            if self.frames.len() == boundary + 1 {
                let message = self.describe_thrown(thrown)?;
                self.pop();
                if boundary != 0 || self.callback_depth > 0 {
                    self.thrown = Some(thrown)
                }
                return Err(Failure::Thrown(message));
            }
            self.pop();
        }
    }
    pub(crate) fn describe(&self, v: V) -> String {
        if self.kind_matches(v, K::String) {
            String::from_utf8_lossy(self.state.heap.bytes(v).unwrap()).into_owned()
        } else if let Some(n) = v.as_number() {
            exact_js_builtins_core::number_to_string(n)
        } else if let Some(b) = v.as_bool() {
            b.to_string()
        } else if v == V::NULL {
            "null".into()
        } else if v == V::UNDEFINED {
            "undefined".into()
        } else {
            "[object Object]".into()
        }
    }
    pub fn builtin_truthy(&self, v: V) -> bool {
        if let Some(n) = v.as_number() {
            n != 0. && !n.is_nan()
        } else if self.kind_matches(v, K::String) {
            !self.state.heap.bytes(v).unwrap().is_empty()
        } else {
            v != V::NULL && v != V::UNDEFINED && v != V::bool(false)
        }
    }
    pub(super) fn numeric(&self, v: V) -> f64 {
        if let Some(n) = v.as_number() {
            return n;
        }
        if let Some(b) = v.as_bool() {
            return b as u8 as f64;
        }
        if v == V::NULL {
            return 0.;
        }
        let s = self.describe(v);
        exact_js_builtins_core::string_number(&s)
    }
    pub(super) fn equal(&self, x: V, y: V) -> bool {
        if let (Some(a), Some(b)) = (x.as_number(), y.as_number()) {
            a == b
        } else if self.kind_matches(x, K::String) && self.kind_matches(y, K::String) {
            self.state.heap.bytes(x).unwrap() == self.state.heap.bytes(y).unwrap()
        } else {
            x == y
        }
    }
    #[inline(never)]
    fn execute(&mut self, inst: verify::Instruction, host: &mut dyn Host) -> Run<Control> {
        use Op::*;
        let [a, b, c, d, e] = inst.args;
        let f = self.frames.last().unwrap();
        let base = f.base;
        let closure = f.closure;
        // Read only operands the verifier classified as registers.
        let reg = |i: u32| self.regs[base + i as usize];
        let op = inst.op;
        let value = match op {
            LoadInt => V::int(b as i32),
            LoadNull => V::NULL,
            LoadUndef => V::UNDEFINED,
            LoadBool => V::bool(b != 0),
            Move => reg(b),
            LoadConst => match &self.program()?.constants[b as usize] {
                Literal::Word(word) => *word,
                Literal::String(s) => self.text(s)?,
            },
            Return => return Ok(Control::Return(reg(a))),
            Throw => return Ok(Control::Throw(reg(a))),
            Jump | JumpIfFalse | JumpIfTrue => {
                if op == Jump {
                    self.frames.last_mut().unwrap().pc = a
                } else if self.builtin_truthy(reg(a)) == (op == JumpIfTrue) {
                    self.frames.last_mut().unwrap().pc = b
                }
                return Ok(Control::Next);
            }
            CheckFuel | PushTry | PopTry => return Ok(Control::Next),
            LoadGlobal => self.state.globals[b as usize],
            StoreGlobal => {
                self.state.globals[a as usize] = reg(b);
                return Ok(Control::Next);
            }
            NewCell => self.record(K::Cell, &[reg(b)], None)?,
            LoadCell => self.word(reg(b), K::Cell, 0)?,
            StoreCell => {
                let cell = reg(a);
                let val = reg(b);
                self.kind(cell, K::Cell)?;
                self.record(K::Cell, &[val], Some(cell))?;
                return Ok(Control::Next);
            }
            NewClosure => {
                let mut words = vec![V::int(b as i32)];
                words.extend_from_slice(&self.regs[base + c as usize..base + (c + d) as usize]);
                self.record(K::Closure, &words, None)?
            }
            LoadUpvalue => self.word(closure, K::Closure, 1 + b as usize)?,
            Call | CallMethod | CallConstructor => {
                let mut target = reg(b);
                let (start, len) = if op == Call { (c, d) } else { (d, e) };
                if self.kind_matches(target, K::BoundFn) {
                    let receiver = (op == CallConstructor).then(|| reg(c));
                    let args =
                        self.regs[base + start as usize..base + (start + len) as usize].to_vec();
                    self.regs[base + a as usize] = self.callback_with_receiver(
                        target,
                        receiver.unwrap_or_else(|| if op == Call { V::UNDEFINED } else { reg(c) }),
                        &args,
                        receiver.is_some(),
                        host,
                    )?;
                    return Ok(Control::Next);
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
                    let arg = if len > 0 {
                        self.regs[base + start as usize]
                    } else {
                        V::UNDEFINED
                    };
                    self.regs[base + a as usize] = self.call_resolver(target, arg, host)?;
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
                    let args =
                        self.regs[base + start as usize..base + (start + len) as usize].to_vec();
                    self.regs[base + a as usize] =
                        self.typed()?.call(self, id, receiver, &args, host)?;
                    return Ok(Control::Next);
                }
                if let Some(method) = identity.core_operation() {
                    let receiver = allocated.unwrap_or_else(|| {
                        if op != Call {
                            self.regs[base + c as usize]
                        } else {
                            V::UNDEFINED
                        }
                    });
                    let args =
                        self.regs[base + start as usize..base + (start + len) as usize].to_vec();
                    if method.0 == Group::Global {
                        match method.1 {
                            Builtin::GeneratorStart => {
                                return Ok(Control::Return(self.generator_start(false, host)?));
                            }
                            Builtin::AsyncGeneratorStart => {
                                return Ok(Control::Return(self.generator_start(true, host)?));
                            }
                            Builtin::AsyncStart => {
                                return Ok(Control::Return(self.async_start(host)?));
                            }
                            Builtin::Construct if self.direct_constructor(&args, a, host)? => {
                                return Ok(Control::Next);
                            }
                            Builtin::Yield | Builtin::Await => {
                                self.resumption()?;
                                let mut value = core_builtin::arg(&args, 0);
                                let pause = if method.1 == Builtin::Await {
                                    value = self.await_resolved(value, host)?;
                                    self.root(value)?;
                                    suspension::Pause::Await
                                } else {
                                    suspension::Pause::Yield(
                                        core_builtin::arg(&args, 1) == V::bool(true),
                                    )
                                };
                                let frame = self.suspend(V::number(a.into()))?;
                                self.pause = Some((frame, pause));
                                return Ok(Control::Return(value));
                            }
                            _ => {}
                        }
                    }
                    let val =
                        self.call_core(method, receiver, &args, op == CallConstructor, host)?;
                    self.regs[base + a as usize] = val;
                    return Ok(Control::Next);
                }
                let func = self.function(target)?;
                let mut args = Vec::new();
                if op != Call {
                    args.push(self.regs[base + c as usize])
                }
                args.extend_from_slice(
                    &self.regs[base + start as usize..base + (start + len) as usize],
                );
                self.frame(func, target, &args, a)?;
                return Ok(Control::Next);
            }
            HostCall | CallBuiltin => {
                self.allow_session_access()?;
                let mut args = Vec::new();
                for i in c..c + d {
                    let v = self.regs[base + i as usize];
                    let len = self.state.heap.bytes(v).map_or(1, <[u8]>::len);
                    self.spend(len as u64)?;
                    args.push(self.host_arg(v)?)
                }
                if op == CallBuiltin {
                    let result = host.call_sync(b, args).map_err(Failure::Thrown)?;
                    self.host_value(result)?
                } else {
                    let promise = self.promise()?;
                    self.root(promise)?;
                    self.reserve(72)?;
                    let id = RequestId(self.state.next_request);
                    self.state.next_request = id.0.checked_add(1).ok_or_else(heap::oom)?;
                    self.state.pending.insert(id, promise);
                    self.posted.push(id);
                    host.post(id, b, args);
                    promise
                }
            }
            Not => V::bool(!self.builtin_truthy(reg(b))),
            ToNumber => V::number(self.to_number(reg(b), host)?),
            LoadClosure => closure,
            RestArgs => {
                let saved = base + self.program()?.functions[f.func as usize].registers as usize;
                let end = saved + f.argc;
                let start = saved + (b as usize).min(f.argc);
                self.spend((end - start) as u64)?;
                self.reserve((end - start) * 8)?;
                let words = self.regs[start..end].to_vec();
                self.record(K::Array, &words, None)?
            }
            CallExport => {
                let target = reg(b);
                let func = self.function(target)?;
                let saved = base + self.program()?.functions[f.func as usize].registers as usize;
                let n = f.argc;
                self.reserve((n + 1) * 8)?;
                let mut args = vec![V::UNDEFINED];
                args.extend_from_slice(&self.regs[saved..saved + n]);
                self.frame(func, target, &args, a)?;
                return Ok(Control::Next);
            }
            Neg => V::number(-self.to_number(reg(b), host)?),
            TypeOf => {
                let v = reg(b);
                let name = if v.native().is_some() || v.typed_id().is_some() {
                    "function"
                } else if v.as_bool().is_some() {
                    "boolean"
                } else if v.as_number().is_some() {
                    "number"
                } else if v == V::UNDEFINED {
                    "undefined"
                } else {
                    match v.reference() {
                        Some((K::String, _)) => "string",
                        Some((
                            K::Closure | K::Class | K::NativeFn | K::BuiltinFn | K::BoundFn,
                            _,
                        )) => "function",
                        Some((K::Symbol, _)) => "symbol",
                        _ => "object",
                    }
                };
                self.text(name.as_bytes())?
            }
            StrictEq => V::bool(self.equal(reg(b), reg(c))),
            Eq => V::bool(self.abstract_equal(reg(b), reg(c), host)?),
            Add => self.add_values(reg(b), reg(c), host)?,
            Lt | Le | Gt | Ge => self.compare_values(op, reg(b), reg(c), host)?,
            Sub | Mul | Div | Mod => {
                let (x, y) = (reg(b), reg(c));
                let x = self.to_number(x, host)?;
                let y = self.to_number(y, host)?;
                dispatch::number_binary(op, x, y)
            }
            BitAnd | BitOr | BitXor | Shl | Shr | UShr => {
                let to_int = |v: f64| (v.trunc() % 4294967296.) as i64 as i32;
                let (x, y) = (reg(b), reg(c));
                let i = to_int(self.to_number(x, host)?);
                let j = to_int(self.to_number(y, host)?);
                match op {
                    BitAnd => V::int(i & j),
                    BitOr => V::int(i | j),
                    BitXor => V::int(i ^ j),
                    Shl => V::int(i << (j & 31)),
                    Shr => V::int(i >> (j & 31)),
                    UShr => V::number(((i as u32) >> (j & 31)) as f64),
                    _ => unreachable!(),
                }
            }
            _ => return self.data_instruction(inst, base, host),
        };
        self.regs[base + a as usize] = value;
        Ok(Control::Next)
    }
}
