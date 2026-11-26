use super::*;
use exact_js_vm_api::bytecode::{Constant, Op};
use heap::type_error;
pub(crate) enum Control {
    Next,
    Return(V),
    Throw(V),
}
impl Realm {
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
        self.frame(func, closure, args, 0)?;
        loop {
            self.spend(1)?;
            let f = self.frames.last_mut().unwrap();
            let inst = p.functions[f.func as usize].code[f.pc as usize];
            f.pc += 1;
            let scratch = self.roots.len();
            let step = self.execute(inst, host);
            self.roots.truncate(scratch);
            let thrown = match step {
                Ok(Control::Next) => continue,
                Ok(Control::Return(value)) => {
                    let frame = self.pop();
                    if let Some(caller) = self.frames.last() {
                        self.regs[caller.base + frame.dest as usize] = value;
                        continue;
                    }
                    return Ok(value);
                }
                Ok(Control::Throw(value)) => value,
                Err(Failure::Thrown(message)) => self.text(message.as_bytes())?,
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
                let message = if self.frames.len() == 1 {
                    Some(self.describe(thrown))
                } else {
                    None
                };
                self.pop();
                if let Some(message) = message {
                    return Err(Failure::Thrown(message));
                }
            }
        }
    }
    pub(crate) fn describe(&self, v: V) -> String {
        if self.kind(v, K::String).is_ok() {
            String::from_utf8_lossy(self.state.heap.bytes(v).unwrap()).into_owned()
        } else if let Some(n) = v.as_number() {
            n.to_string()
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
    fn truthy(&self, v: V) -> bool {
        if let Some(n) = v.as_number() {
            n != 0. && !n.is_nan()
        } else if self.kind(v, K::String).is_ok() {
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
        if s.trim().is_empty() {
            0.
        } else {
            s.trim().parse().unwrap_or(f64::NAN)
        }
    }
    fn equal(&self, x: V, y: V) -> bool {
        if let (Some(a), Some(b)) = (x.as_number(), y.as_number()) {
            a == b
        } else if self.kind(x, K::String).is_ok() && self.kind(y, K::String).is_ok() {
            self.state.heap.bytes(x).unwrap() == self.state.heap.bytes(y).unwrap()
        } else {
            x == y
        }
    }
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
                Constant::Number(n) => V::number(*n),
                Constant::String(s) => self.text(s)?,
            },
            Return => return Ok(Control::Return(reg(a))),
            Throw => return Ok(Control::Throw(reg(a))),
            Jump | JumpIfFalse | JumpIfTrue => {
                if op == Jump {
                    self.frames.last_mut().unwrap().pc = a
                } else if self.truthy(reg(a)) == (op == JumpIfTrue) {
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
            Call | CallMethod => {
                let target = reg(b);
                let (start, len) = if op == Call { (c, d) } else { (d, e) };
                if let Some(method) = target.native() {
                    let receiver = if op == CallMethod {
                        reg(c)
                    } else {
                        V::UNDEFINED
                    };
                    let val = match method {
                        value::Native::ArrayPush => {
                            self.kind(receiver, K::Array)?;
                            for i in start..start + len {
                                self.push(receiver, self.regs[base + i as usize])?;
                            }
                            V::number((self.state.heap.bytes(receiver)?.len() / 8) as f64)
                        }
                        value::Native::StringCharCodeAt => {
                            let n = if len == 0 {
                                0.
                            } else {
                                self.numeric(reg(start))
                            };
                            self.char_code_at(
                                receiver,
                                V::number(if n.is_nan() { 0. } else { n.trunc() }),
                            )?
                        }
                    };
                    self.regs[base + a as usize] = val;
                    return Ok(Control::Next);
                }
                let func = self.function(target)?;
                let mut args = Vec::new();
                if op == CallMethod {
                    args.push(reg(c))
                }
                args.extend_from_slice(
                    &self.regs[base + start as usize..base + (start + len) as usize],
                );
                self.frame(func, target, &args, a)?;
                return Ok(Control::Next);
            }
            HostCall | CallBuiltin => {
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
            Not => V::bool(!self.truthy(reg(b))),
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
                let name = if v.native().is_some() {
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
                        Some((K::Closure | K::Class, _)) => "function",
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
                } else if self.kind(x, K::String).is_ok() && self.kind(y, K::String).is_ok() {
                    false
                } else {
                    self.numeric(x) == self.numeric(y)
                };
                V::bool(eq)
            }
            Add if self.kind(reg(b), K::String).is_ok() || self.kind(reg(c), K::String).is_ok() => {
                let x = reg(b);
                let y = reg(c);
                self.concat(x, y)?
            }
            Lt | Le | Gt | Ge
                if self.kind(reg(b), K::String).is_ok() && self.kind(reg(c), K::String).is_ok() =>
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
            Add | Sub | Mul | Div | Mod | BitAnd | BitOr | BitXor | Shl | Shr | UShr | Lt | Le
            | Gt | Ge => {
                let (x, y) = (self.numeric(reg(b)), self.numeric(reg(c)));
                let (i, j) = (
                    (x.trunc() % 4294967296.) as i64 as i32,
                    (y.trunc() % 4294967296.) as i64 as i32,
                );
                match op {
                    Add => V::number(x + y),
                    Sub => V::number(x - y),
                    Mul => V::number(x * y),
                    Div => V::number(x / y),
                    Mod => V::number(x % y),
                    BitAnd => V::int(i & j),
                    BitOr => V::int(i | j),
                    BitXor => V::int(i ^ j),
                    Shl => V::int(i << (j & 31)),
                    Shr => V::int(i >> (j & 31)),
                    UShr => V::number(((i as u32) >> (j & 31)) as f64),
                    Lt => V::bool(x < y),
                    Le => V::bool(x <= y),
                    Gt => V::bool(x > y),
                    Ge => V::bool(x >= y),
                    _ => unreachable!(),
                }
            }
            _ => return self.data_instruction(inst, base),
        };
        self.regs[base + a as usize] = value;
        Ok(Control::Next)
    }
}
