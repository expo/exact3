use super::*;
use exact_js_builtins_core::Group;
use exact_js_vm_api::bytecode::Op;
use heap::type_error;
use verify::Literal;
pub(crate) enum Control {
    Next,
    Return(V),
    Throw(V),
}
impl Realm {
    pub(super) fn thrown_value(&mut self, message: &str) -> Run<V> {
        if let Some(v) = self.thrown.take() {
            return Ok(v);
        }
        let name = message.split(':').next().unwrap_or(message);
        if matches!(
            name,
            "TypeError" | "RangeError" | "SyntaxError" | "EvalError"
        ) {
            if let Some(global) = self
                .state
                .globals
                .get(2)
                .copied()
                .filter(|v| self.kind_matches(*v, K::Object))
            {
                if let Some((_, cls)) = self.property(global, seam::Key::Name(name.as_bytes()))? {
                    let proto = self.word(cls, K::Class, 2)?;
                    let obj = self.instance(proto)?;
                    self.root(obj)?;
                    let msg = self.text(
                        message
                            .split_once(':')
                            .map_or("", |(_, s)| s.trim())
                            .as_bytes(),
                    )?;
                    self.named(obj, b"message", msg)?;
                    let stack = self.stack_text(message.as_bytes())?;
                    self.named(obj, b"stack", stack)?;
                    return Ok(obj);
                }
            }
        }
        if matches!(name, "TypeError" | "RangeError" | "SyntaxError")
            && self
                .state
                .globals
                .get(2)
                .is_some_and(|v| self.kind_matches(*v, K::Object))
        {
            let obj = self.empty_object()?;
            self.root(obj)?;
            let label = self.text(name.as_bytes())?;
            self.named(obj, b"name", label)?;
            let msg = self.text(
                message
                    .split_once(':')
                    .map_or("", |(_, s)| s.trim())
                    .as_bytes(),
            )?;
            self.named(obj, b"message", msg)?;
            let stack = self.stack_text(message.as_bytes())?;
            self.named(obj, b"stack", stack)?;
            return Ok(obj);
        }
        self.text(message.as_bytes())
    }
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
        let frame = self.frames.pop().unwrap();
        self.regs.truncate(frame.base);
        frame
    }
    pub(crate) fn run(&mut self, func: u32, closure: V, args: &[V], host: &mut dyn Host) -> Run<V> {
        let p = self.program()?;
        let boundary = self.frames.len();
        self.frame(func, closure, args, 0)?;
        loop {
            if self.remaining == 0 {
                return Err(Failure::Limit(LimitKind::Fuel));
            }
            let f = self.frames.last().unwrap();
            let body = &p.functions[f.func as usize];
            let start = f.pc as usize;
            let first = body.code[start];
            if let Some(index) = first.reduction_index() {
                if self.reduce_bytes(&body.reductions[index], f.base).is_some() {
                    continue;
                }
            }
            let span = first.span().min(self.remaining) as usize;
            let f = self.frames.last_mut().unwrap();
            let regs = &mut self.regs[f.base..];
            let mut cold = None;
            let mut used = span;
            for (offset, &word) in body.code[start..start + span].iter().enumerate() {
                f.pc += 1;
                if !word.step(regs, &self.state.globals, &p.constants, &mut f.pc) {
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
            self.spend(used as u64)?;
            let Some(word) = cold else { continue };
            let inst = body.unpack(word);
            if inst.op == Op::GetProp {
                let [a, b, key, site, _] = inst.args;
                let base = self.frames.last().unwrap().base;
                if let Some((value, hops)) =
                    self.cached_inline_value(self.regs[base + b as usize], key, site)
                {
                    if hops != 0 {
                        self.spend(u64::from(hops))?;
                    }
                    self.regs[base + a as usize] = value;
                    continue;
                }
            }
            if inst.op == Op::GetElem {
                let [a, b, c, _, _] = inst.args;
                let base = self.frames.last().unwrap().base;
                let obj = self.regs[base + b as usize];
                let key = self.regs[base + c as usize];
                if obj.handle_id(K::Array).is_some() {
                    if let Some(index) = Self::index(key) {
                        if let Some(value) = self.element(obj, index)? {
                            self.regs[base + a as usize] = value;
                            continue;
                        }
                    }
                }
            }
            let scratch = self.roots.len();
            let step = self.execute(inst, host);
            self.roots.truncate(scratch);
            let thrown = match step {
                Ok(Control::Next) => continue,
                Ok(Control::Return(value)) => {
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
            loop {
                let f = self.frames.last_mut().unwrap();
                let pc = f.pc - 1;
                debit(
                    &mut self.remaining,
                    &mut self.state.fuel,
                    1 + p.functions[f.func as usize].handlers.len() as u64,
                )?;
                if let Some(h) = p.functions[f.func as usize]
                    .handlers
                    .iter()
                    .filter(|h| h.start <= pc && pc < h.end)
                    .min_by_key(|h| h.end - h.start)
                {
                    f.pc = h.handler_pc;
                    self.regs[f.base + h.catch_reg as usize] = thrown;
                    break;
                }
                let message = if self.frames.len() == boundary + 1 {
                    Some(self.describe(thrown))
                } else {
                    None
                };
                self.pop();
                if let Some(message) = message {
                    if boundary != 0 || self.callback_depth > 0 {
                        self.thrown = Some(thrown)
                    }
                    return Err(Failure::Thrown(message));
                }
            }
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
                    self.regs[base + a as usize] = self.typed()?.call(self, id, receiver, &args)?;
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
            ToNumber => V::number(self.numeric(reg(b))),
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
            Neg => V::number(-self.numeric(reg(b))),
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
            Eq | StrictEq => {
                let (x, y) = (reg(b), reg(c));
                let nullish = |v| v == V::NULL || v == V::UNDEFINED;
                let same = self.equal(x, y);
                let eq = if same || op == StrictEq {
                    same
                } else if nullish(x) || nullish(y) {
                    nullish(x) && nullish(y)
                } else if self.kind_matches(x, K::String) && self.kind_matches(y, K::String) {
                    false
                } else {
                    self.numeric(x) == self.numeric(y)
                };
                V::bool(eq)
            }
            Add if self.kind_matches(reg(b), K::String) || self.kind_matches(reg(c), K::String) => {
                let x = reg(b);
                let y = reg(c);
                self.concat(x, y)?
            }
            Lt | Le | Gt | Ge
                if self.kind_matches(reg(b), K::String) && self.kind_matches(reg(c), K::String) =>
            {
                let (x, y) = (reg(b), reg(c));
                let cost = self.str_parts(x)?.1.len.min(self.str_parts(y)?.1.len);
                self.spend(cost as u64)?;
                let (xs, xi) = self.str_parts(x)?;
                let (ys, yi) = self.str_parts(y)?;
                let order = xi.units(xs, 0).cmp(yi.units(ys, 0));
                V::bool(match op {
                    Lt => order.is_lt(),
                    Le => order.is_le(),
                    Gt => order.is_gt(),
                    _ => order.is_ge(),
                })
            }
            Add | Sub | Mul | Div | Mod | Lt | Le | Gt | Ge => {
                let (x, y) = (self.numeric(reg(b)), self.numeric(reg(c)));
                dispatch::number_binary(op, x, y)
            }
            BitAnd | BitOr | BitXor | Shl | Shr | UShr => {
                let to_int = |v| (self.numeric(v).trunc() % 4294967296.) as i64 as i32;
                let (i, j) = (to_int(reg(b)), to_int(reg(c)));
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
