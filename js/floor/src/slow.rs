//! Everything the step leaves: cache misses, calls that are not a windowed
//! call of a closure, conversions, allocation past the limit, and throws.
use crate::heap::*;
use crate::load::*;
use crate::native;
use crate::value::*;
use exact_js_vm_api::bytecode::Op;

type Run<T> = Result<T, V>;

/// A finite number's text: its shortest digits that read back the same,
/// in positional form from 1e-6 up to 1e21 and exponent form beyond.
fn number_text(f: f64) -> String {
    if f == 0.0 {
        return "0".into();
    }
    let shortest = format!("{:e}", f.abs());
    let (mantissa, exponent) = shortest.split_once('e').unwrap();
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let (k, n) = (digits.len() as i32, exponent.parse::<i32>().unwrap() + 1);
    let body = if k <= n && n <= 21 {
        format!("{digits}{}", "0".repeat((n - k) as usize))
    } else if 0 < n && n <= 21 {
        format!("{}.{}", &digits[..n as usize], &digits[n as usize..])
    } else if -6 < n && n <= 0 {
        format!("0.{}{digits}", "0".repeat(-n as usize))
    } else {
        let sign = if n > 0 { '+' } else { '-' };
        let (first, rest) = digits.split_at(1);
        let point = if rest.is_empty() { "" } else { "." };
        format!("{first}{point}{rest}e{sign}{}", (n - 1).abs())
    };
    if f < 0.0 {
        format!("-{body}")
    } else {
        body
    }
}

/// Runs the instruction at `pc` in full and answers where to continue, or
/// null when the run stops; `status` says why.
#[inline(never)]
pub unsafe fn slow(vm: *mut Vm, pc: *mut u64) -> *mut u64 {
    let vm = &mut *vm;
    vm.pc = pc;
    let mut out = exec(vm, pc);
    if vm.unpaid != 0 && out.is_ok() {
        // Allocation no reservation paid for: charged as the instruction
        // ends.
        let words = std::mem::take(&mut vm.unpaid) as u64;
        if let Err(e) = vm.visit(words) {
            out = Err(e);
        }
    }
    vm.reserved = 0;
    if out.is_ok() && vm.status == Status::Fuel {
        // A charge settled where no error could be raised stopped the run.
        out = Err(HOLE);
    }
    if vm.step_owed && out.is_ok() {
        vm.step_owed = false;
        vm.step_from = true;
    }
    match out {
        Ok(next) if vm.refused => {
            let _ = next;
            vm.status = Status::Heap;
            std::ptr::null_mut()
        }
        Ok(next) if vm.step_from => {
            vm.step_from = false;
            vm.pc = next;
            vm.status = Status::Step;
            std::ptr::null_mut()
        }
        Ok(next) => next,
        Err(v) => {
            let next = vm.unwind(v, pc);
            if vm.step_from && !next.is_null() {
                vm.step_from = false;
                vm.pc = next;
                vm.status = Status::Step;
                return std::ptr::null_mut();
            }
            next
        }
    }
}

fn decode(op: u16) -> Option<Op> {
    Op::decode(op as u8).filter(|_| op < 200)
}

unsafe fn exec(vm: &mut Vm, pc: *mut u64) -> Run<*mut u64> {
    let w = *pc;
    let op = w as u16;
    let (a, b, c) = (
        ((w >> 16) & 0xffff) as usize,
        ((w >> 32) & 0xffff) as usize,
        (w >> 48) as usize,
    );
    let regs = vm.regs;
    macro_rules! r {
        ($i:expr) => {
            *regs.add($i)
        };
    }
    if op == X_GEN_FIX {
        return crate::generator::finish(vm);
    }
    if op == X_GET_MANY {
        let v = vm.get_many(r!(b), *pc.add(1) as u32)?;
        *vm.regs.add(a) = v;
        return Ok(pc.add(4));
    }
    if matches!(op, X_GET_OWN | X_GET_PROTO | X_GET_LEN | X_GET_TWO) {
        *pc = (w & !0xffff) | Op::GetProp as u64;
        vm.was = op;
        return exec(vm, pc);
    }
    if op == X_SET_MANY {
        let (o, atom, v) = (r!(a), *pc.add(1) as u32, r!(b));
        if is_obj(o) {
            if let Some((slot, 0, index)) = vm.own(o, atom) {
                let (shape, code) = (*ptr(o) as u32, vm.slot_code(ptr(o), index));
                vm.probes[probe(shape, atom | STORES)] = [shape, atom | STORES, code as u32, 0];
                *slot = v;
                vm.misses += 1;
                return Ok(pc.add(4));
            }
        }
        vm.set_site(std::ptr::null_mut(), o, atom, v)?;
        return Ok(pc.add(4));
    }
    if matches!(op, X_SET_OWN | X_SET_ADD) {
        *pc = (w & !0xffff) | Op::SetProp as u64;
        vm.was = op;
        return exec(vm, pc);
    }
    let Some(op) = decode(op) else {
        return Err(vm.type_error("unknown instruction"));
    };
    use Op::*;
    // The general form's operands.
    let (y, z) = (*pc.add(1) as u32 as usize, (*pc.add(1) >> 32) as usize);
    let d = *pc.add(2) as u32 as usize;
    Ok(match op {
        Add => {
            // A record adds as its primitive; text is copied out before
            // the other operand's own conversion can move it.
            let x = vm.to_primitive(r!(b), HINT_DEFAULT)?;
            let left = if is_str(x) && !crate::bigints::is_big(x) {
                Some(vm.to_text(x)?)
            } else {
                None
            };
            let y = vm.to_primitive(r!(c), HINT_DEFAULT)?;
            let text = |v: V| is_str(v) && kind_of(ptr(v)) == K_STR;
            if left.is_none()
                && !text(y)
                && (crate::bigints::is_big(x) || crate::bigints::is_big(y))
            {
                let v = vm.big_binary(Add, x, y)?;
                *vm.regs.add(a) = v;
                return Ok(pc.add(1));
            }
            r!(a) = if left.is_some() || text(y) {
                let mut s = match left {
                    Some(s) => s,
                    None => vm.to_text(x)?,
                };
                s.extend(vm.to_text(y)?);
                vm.make_room(4 + s.len() / 8)?;
                vm.new_string(&s)
            } else {
                dbl(vm.to_number(x)? + vm.to_number(y)?)
            };
            pc.add(1)
        }
        Increment | Decrement if is_obj(r!(b)) => {
            // `x++` of a record: its numeric value, then the step.
            let px = vm.to_primitive(r!(b), HINT_NUMBER)?;
            let v = if crate::bigints::is_big(px) {
                vm.scratch.push(px);
                let step = vm.big_from_number(to_f64(r!(c)));
                let px = vm.scratch.pop().unwrap();
                vm.big_binary(op, px, step?)?
            } else {
                let x = vm.to_number(px)?;
                let y = to_f64(r!(c));
                dbl(if op == Increment { x + y } else { x - y })
            };
            *vm.regs.add(a) = v;
            pc.add(1)
        }
        Sub | Mul | Div | Mod | BitAnd | BitOr | BitXor | Shl | Shr | UShr
            if is_obj(r!(b)) || is_obj(r!(c)) =>
        {
            // ToNumeric of each operand, the left first; then the operation
            // on the primitives, a BigInt's if either is one.
            // ToNumeric: a BigInt as it is, anything else its number (a
            // symbol throws here, before the right operand converts).
            let numeric = |vm: &mut Vm, v: V| -> Run<V> {
                let p = vm.to_primitive(v, HINT_NUMBER)?;
                if crate::bigints::is_big(p) {
                    Ok(p)
                } else {
                    Ok(num(vm.to_number(p)?))
                }
            };
            let px = numeric(vm, r!(b))?;
            vm.scratch.push(px);
            let py = numeric(vm, r!(c));
            let px = vm.scratch.pop().unwrap();
            let py = py?;
            let v = if crate::bigints::is_big(px) || crate::bigints::is_big(py) {
                vm.big_binary(op, px, py)?
            } else if matches!(op, Sub | Mul | Div | Mod) {
                let (x, y) = (vm.to_number(px)?, vm.to_number(py)?);
                dbl(match op {
                    Sub => x - y,
                    Mul => x * y,
                    Div => x / y,
                    _ => x % y,
                })
            } else {
                let (x, y) = (vm.to_int32(px)?, vm.to_int32(py)?);
                match op {
                    BitAnd => int(x & y),
                    BitOr => int(x | y),
                    BitXor => int(x ^ y),
                    Shl => int(x.wrapping_shl(y as u32 & 31)),
                    Shr => int(x >> (y as u32 & 31)),
                    _ => num(((x as u32) >> (y as u32 & 31)) as f64),
                }
            };
            *vm.regs.add(a) = v;
            pc.add(1)
        }
        Sub | Mul | Div | Mod | Increment | Decrement
            if crate::bigints::is_big(r!(b)) || crate::bigints::is_big(r!(c)) =>
        {
            let (x, mut y) = (r!(b), r!(c));
            if matches!(op, Increment | Decrement) && !crate::bigints::is_big(y) {
                y = vm.big_from_number(to_f64(y))?;
            }
            let v = vm.big_binary(op, x, y)?;
            *vm.regs.add(a) = v;
            pc.add(1)
        }
        Sub | Mul | Div | Mod | Increment | Decrement => {
            let (x, y) = (vm.to_number(r!(b))?, vm.to_number(r!(c))?);
            r!(a) = dbl(match op {
                Sub | Decrement => x - y,
                Mul => x * y,
                Div => x / y,
                Mod => x % y,
                _ => x + y,
            });
            pc.add(1)
        }
        Neg | BitNot | ToNumeric if is_obj(r!(b)) => {
            // ToNumeric of the record, then the operation on its primitive.
            let px = vm.to_primitive(r!(b), HINT_NUMBER)?;
            let v = if crate::bigints::is_big(px) {
                if op == ToNumeric {
                    px
                } else {
                    vm.scratch.push(px);
                    let zero = vm.big_from_number(0.0);
                    let px = vm.scratch.pop().unwrap();
                    let mut v = vm.big_binary(Sub, zero?, px)?;
                    if op == BitNot {
                        vm.scratch.push(v);
                        let one = vm.big_from_number(1.0);
                        v = vm.scratch.pop().unwrap();
                        v = vm.big_binary(Sub, v, one?)?;
                    }
                    v
                }
            } else {
                match op {
                    Neg => dbl(-vm.to_number(px)?),
                    BitNot => int(!vm.to_int32(px)?),
                    _ => num(vm.to_number(px)?),
                }
            };
            *vm.regs.add(a) = v;
            pc.add(1)
        }
        Neg | BitNot if crate::bigints::is_big(r!(b)) => {
            let zero = vm.big_from_number(0.0)?;
            let x = *vm.regs.add(b);
            let mut v = vm.big_binary(Sub, zero, x)?;
            if op == BitNot {
                let one = vm.big_from_number(1.0)?;
                v = vm.big_binary(Sub, v, one)?;
            }
            *vm.regs.add(a) = v;
            pc.add(1)
        }
        ToNumeric if crate::bigints::is_big(r!(b)) => {
            r!(a) = r!(b);
            pc.add(1)
        }
        Neg => {
            r!(a) = dbl(-vm.to_number(r!(b))?);
            pc.add(1)
        }
        ToNumeric | ToNumber => {
            r!(a) = num(vm.to_number(r!(b))?);
            pc.add(1)
        }
        BitAnd | BitOr | BitXor | Shl | Shr
            if crate::bigints::is_big(r!(b)) || crate::bigints::is_big(r!(c)) =>
        {
            let v = vm.big_binary(op, r!(b), r!(c))?;
            *vm.regs.add(a) = v;
            pc.add(1)
        }
        BitAnd | BitOr | BitXor | Shl | Shr | UShr => {
            let (x, y) = (vm.to_int32(r!(b))?, vm.to_int32(r!(c))?);
            r!(a) = match op {
                BitAnd => int(x & y),
                BitOr => int(x | y),
                BitXor => int(x ^ y),
                Shl => int(x.wrapping_shl(y as u32 & 31)),
                Shr => int(x >> (y as u32 & 31)),
                _ => num(((x as u32) >> (y as u32 & 31)) as f64),
            };
            pc.add(1)
        }
        BitNot => {
            r!(a) = int(!vm.to_int32(r!(b))?);
            pc.add(1)
        }
        Lt | Le | Gt | Ge => {
            let (x, y) = (r!(b), r!(c));
            let ord = vm.compare(x, y)?;
            use std::cmp::Ordering::*;
            r!(a) = boolean(match op {
                Lt => ord == Some(Less),
                Le => matches!(ord, Some(Less | Equal)),
                Gt => ord == Some(Greater),
                _ => matches!(ord, Some(Greater | Equal)),
            });
            pc.add(1)
        }
        Eq => {
            r!(a) = boolean(vm.loose_eq(r!(b), r!(c))?);
            pc.add(1)
        }
        Throw => return Err(r!(a)),
        CheckBinding => return Err(vm.type_error("ReferenceError: binding is uninitialized")),
        NewCell | NewArray => {
            vm.make_room(8)?;
            pc
        }
        NewObject => {
            let index = *pc.add(1) as usize;
            if *pc.add(1) >> 48 == 0 {
                let keys = vm.lit_shapes[index].clone();
                let cap = if keys.is_empty() { 4 } else { keys.len() };
                let mut shape = vm.root_shape(vm.object_proto, K_OBJ, cap);
                for k in keys {
                    shape = vm.transition(shape, k, 0);
                }
                *pc.add(1) = header(shape, K_OBJ, 0, cap);
            } else if *pc.add(1) >> 48 > crate::interp::INLINE_RECORD as u64 {
                // A large literal record is made here, its words charged.
                let h = *pc.add(1);
                let n = 2 + (h >> 48) as usize;
                vm.make_room(n)?;
                let p = vm.alloc(n);
                *p = h;
                for i in 1..n {
                    *p.add(i) = UNDEF;
                }
                *vm.regs.add(a) = obj(p);
                return Ok(pc.add(2));
            } else {
                vm.make_room(2 + (*pc.add(1) >> 48) as usize)?;
            }
            pc
        }
        ArrayPush => {
            let arr = r!(a);
            if !is_kind(arr, K_ARR) {
                return Err(vm.type_error("push on a value that is not an array"));
            }
            vm.make_room(8 + 2 * vm.array_len(arr))?;
            vm.array_push(r!(a), r!(b));
            pc.add(1)
        }
        ArrayLen => return Err(vm.type_error("length of a value that is not an array")),
        GetProp => {
            let atom = *pc.add(1) as u32;
            let v = vm.get_site(pc, r!(b), atom)?;
            *vm.regs.add(a) = v;
            pc.add(4)
        }
        SetProp => {
            let atom = *pc.add(1) as u32;
            vm.set_site(pc, r!(a), atom, r!(b))?;
            pc.add(4)
        }
        GetElem => {
            let v = vm.get_elem(r!(b), r!(c))?;
            *vm.regs.add(a) = v;
            pc.add(1)
        }
        SetElem => {
            vm.set_elem(r!(a), r!(b), r!(c))?;
            pc.add(1)
        }
        HasProperty => {
            let (key, o) = (r!(y), r!(z));
            if !is_obj(o) {
                return Err(vm.type_error("in on a value that is not an object"));
            }
            r!(a) = boolean(vm.has(o, key)?);
            pc.add(3)
        }
        InstanceOf => {
            let v = vm.instance_of(r!(y), r!(z))?;
            *vm.regs.add(a) = boolean(v);
            pc.add(3)
        }
        NewClosure => {
            // The window becomes the closure's captured values.
            let body = *pc.add(1) as *const Body;
            vm.make_room(8 + c)?;
            let f = vm.new_function(body, c, 0);
            for i in 0..c {
                *ptr(f).add(FUN_UPVALUES + i) = *vm.regs.add(b + i);
            }
            *vm.regs.add(a) = f;
            pc.add(2)
        }
        NewFunction => {
            // The captures, then the name and the source text.
            let body = *pc.add(1) as *const Body;
            let info = *pc.add(2);
            vm.make_room(8 + c)?;
            let f = vm.new_function(body, c - 2, info);
            for i in 0..c - 2 {
                *ptr(f).add(FUN_UPVALUES + i) = *vm.regs.add(b + i);
            }
            *ptr(f).add(FUN_NAME) = *vm.regs.add(b + c - 2);
            // SAFETY: the body is the realm's own and nothing else holds
            // a reference into it while the instruction runs.
            (*(body as *mut Body)).source = *vm.regs.add(b + c - 1);
            *vm.regs.add(a) = f;
            pc.add(3)
        }
        Call => {
            let count = *pc.add(1) as u32 as usize;
            return vm.call_value(
                regs.add(a),
                r!(b),
                UNDEF,
                regs.add(c),
                count,
                false,
                pc.add(2),
            );
        }
        CallMethod => {
            let w1 = *pc.add(1);
            let (span, count) = (w1 as u16 as usize, ((w1 >> 16) & 0x7fff) as usize);
            return vm.call_value(
                regs.add(a),
                r!(b),
                r!(c),
                regs.add(span),
                count,
                true,
                pc.add(2),
            );
        }
        CallExport => {
            // Forwards the frame's original arguments after `undefined`.
            let f = &*vm.fp;
            let body = *ptr(f.closure).add(FUN_BODY) as *const Body;
            let (saved, n) = (regs.add((*body).nregs as usize), f.argc as usize);
            return vm.call_value(regs.add(a), r!(b), UNDEF, saved, n, true, pc.add(2));
        }
        RestArgs => {
            let f = &*vm.fp;
            let body = *ptr(f.closure).add(FUN_BODY) as *const Body;
            let (saved, n) = (regs.add((*body).nregs as usize), f.argc as usize);
            let from = y.min(n);
            vm.make_room(8 + n)?;
            let items = std::slice::from_raw_parts(saved.add(from), n - from).to_vec();
            let v = vm.array_from(&items);
            *vm.regs.add(a) = v;
            pc.add(3)
        }
        DefineFields => {
            // `y` names the shape, `z` the first register, `d` the count.
            let keys = vm.lit_shapes[y].clone();
            for (i, k) in keys.iter().enumerate().take(d) {
                vm.define(*vm.regs.add(a), *k, 0, *vm.regs.add(z + i));
            }
            pc.add(3)
        }
        Construct | Suspend | ArgumentCount | LazyArrayLen | EnsureArray | IsForwardingThunk
        | StrConcat | DefineField | PrivateField | PrivateGet | PrivateSet | PrivateHas
        | ObjectFromSpread | MaterializeIterator | TypedGlobal | RegExpGlobal
        | NewModuleNamespace | ArrayHole | RegExpLiteral | DeleteProp | DeleteElem
        | BigIntLiteral => return crate::forms::exec(vm, op, pc, a, b, c, y, z, d),
        _ => return native::rare(vm, op, pc, a, y, z, d),
    })
}

/// ToPrimitive's hints.
pub const HINT_DEFAULT: u8 = 0;
pub const HINT_NUMBER: u8 = 1;
pub const HINT_STRING: u8 = 2;

impl Vm {
    pub unsafe fn to_number(&mut self, v: V) -> Run<f64> {
        Ok(if is_num(v) {
            to_f64(v)
        } else if v == UNDEF {
            f64::NAN
        } else if v == NULL || v == FALSE {
            0.
        } else if v == TRUE {
            1.
        } else if is_str(v) && kind_of(ptr(v)) == K_STR {
            exact_js_builtins_core::string_number(&String::from_utf8_lossy(self.bytes(v)))
        } else if is_obj(v) {
            let p = self.primitive(v, false)?;
            return self.to_number(p);
        } else if crate::bigints::is_big(v) {
            return Err(self.type_error("a BigInt cannot become a number"));
        } else {
            return Err(self.type_error("a symbol has no number"));
        })
    }
    pub unsafe fn to_int32(&mut self, v: V) -> Run<i32> {
        if is_int(v) {
            return Ok(as_int(v));
        }
        let f = self.to_number(v)?;
        Ok(if f.is_finite() {
            (f.trunc() % 4294967296.) as i64 as i32
        } else {
            0
        })
    }
    /// A record's primitive: what its `toString` or its `valueOf` answers,
    /// asked in that order when text is wanted.
    pub unsafe fn primitive(&mut self, v: V, text: bool) -> Run<V> {
        self.to_primitive(v, if text { HINT_STRING } else { HINT_NUMBER })
    }
    /// ToPrimitive with its hint: a `Symbol.toPrimitive` the program gave
    /// the value first; then `valueOf` and `toString`, in the hint's
    /// order, a date's default hint being text.
    pub unsafe fn to_primitive(&mut self, v: V, hint: u8) -> Run<V> {
        if !is_obj(v) {
            return Ok(v);
        }
        let tp = self.atom(b"\0Symbol.toPrimitive");
        if let Some((_, slot, attrs, _)) = self.find(v, tp) {
            if attrs & A_ACCESSOR != 0 {
                return Err(self.leaves_out("a Symbol.toPrimitive getter is left out"));
            }
            let method = *slot;
            if method != UNDEF && method != NULL {
                if !(is_obj(method) && matches!(kind_of(ptr(method)), K_FUN | K_NATIVE | K_BOUND)) {
                    return Err(self.type_error("a Symbol.toPrimitive that is not a function"));
                }
                let name: &[u8] = match hint {
                    HINT_STRING => b"string",
                    HINT_NUMBER => b"number",
                    _ => b"default",
                };
                let at = self.scratch.len();
                self.scratch.extend_from_slice(&[v, method]);
                let room = self.make_room(8);
                let out = room.and_then(|_| {
                    let h = self.intern(name);
                    self.call(self.scratch[at + 1], self.scratch[at], &[h])
                });
                self.scratch.truncate(at);
                let r = out?;
                if is_obj(r) {
                    return Err(self.type_error("a Symbol.toPrimitive that answered a record"));
                }
                return Ok(r);
            }
        }
        let text = hint == HINT_STRING || (hint == HINT_DEFAULT && self.is_date(v));
        let at = self.scratch.len();
        self.scratch.push(v);
        let names: [&[u8]; 2] = if text {
            [b"toString", b"valueOf"]
        } else {
            [b"valueOf", b"toString"]
        };
        let mut out = Ok(HOLE);
        for name in names {
            let atom = self.atom(name);
            out = self.get(self.scratch[at], atom);
            let Ok(method) = out else { break };
            out = Ok(HOLE);
            if is_obj(method) && matches!(kind_of(ptr(method)), K_FUN | K_NATIVE | K_BOUND) {
                out = self.call(method, self.scratch[at], &[]);
                if !matches!(out, Ok(r) if is_obj(r)) {
                    break;
                }
                out = Ok(HOLE);
            }
        }
        self.scratch.truncate(at);
        match out {
            Ok(HOLE) => Err(self.type_error("a record with no primitive value")),
            out => out,
        }
    }
    pub unsafe fn to_text(&mut self, v: V) -> Run<Vec<u8>> {
        let v = self.primitive(v, true)?;
        Ok(if is_str(v) && kind_of(ptr(v)) == K_STR {
            self.visit(*ptr(v).add(1))?;
            self.counted(*ptr(v).add(1));
            self.bytes(v).to_vec()
        } else if is_int(v) {
            as_int(v).to_string().into_bytes()
        } else if is_dbl(v) {
            let f = f64::from_bits(v);
            if f.is_nan() {
                b"NaN".to_vec()
            } else if f.is_infinite() {
                (if f > 0. { "Infinity" } else { "-Infinity" }).into()
            } else {
                number_text(f).into_bytes()
            }
        } else if v == UNDEF {
            b"undefined".to_vec()
        } else if v == NULL {
            b"null".to_vec()
        } else if v == TRUE {
            b"true".to_vec()
        } else if v == FALSE {
            b"false".to_vec()
        } else if crate::bigints::is_big(v) {
            self.big_text(v, 10)?
        } else {
            return Err(self.type_error("a symbol has no text"));
        })
    }
    /// IsLessThan's order of two values: each converted by the number
    /// hint, the left first; two strings by their code units.
    pub unsafe fn compare(&mut self, x: V, y: V) -> Run<Option<std::cmp::Ordering>> {
        let at = self.scratch.len();
        self.scratch.push(y);
        let px = self.to_primitive(x, HINT_NUMBER);
        let px = px.inspect_err(|_| self.scratch.truncate(at))?;
        self.scratch.push(px);
        let py = self.to_primitive(self.scratch[at], HINT_NUMBER);
        let px = self.scratch[at + 1];
        self.scratch.truncate(at);
        let py = py?;
        let text = |v: V| is_str(v) && kind_of(ptr(v)) == K_STR;
        if text(px) && text(py) {
            return Ok(Some(if ascii(px) && ascii(py) {
                self.bytes(px).cmp(self.bytes(py))
            } else {
                crate::wtf8::units(self.bytes(px)).cmp(&crate::wtf8::units(self.bytes(py)))
            }));
        }
        if crate::bigints::is_big(px) || crate::bigints::is_big(py) {
            return self.big_order(px, py);
        }
        let nx = self.to_number(px)?;
        Ok(nx.partial_cmp(&self.to_number(py)?))
    }
    pub unsafe fn loose_eq(&mut self, x: V, y: V) -> Run<bool> {
        let nullish = |v: V| v == NULL || v == UNDEF;
        if !nullish(x) && !nullish(y) && is_obj(x) != is_obj(y) {
            // A record against a primitive: the record's primitive, by the
            // default hint; the primitive is held while it runs.
            let (o, p) = if is_obj(x) { (x, y) } else { (y, x) };
            self.scratch.push(p);
            let q = self.to_primitive(o, HINT_DEFAULT);
            let p = self.scratch.pop().unwrap();
            let q = q?;
            return if is_obj(x) {
                self.loose_eq(q, p)
            } else {
                self.loose_eq(p, q)
            };
        }
        if crate::bigints::is_big(x) || crate::bigints::is_big(y) {
            if crate::bigints::is_big(x) && crate::bigints::is_big(y) {
                return Ok(self.strict_eq(x, y));
            }
            let other = if crate::bigints::is_big(x) { y } else { x };
            if other == NULL || other == UNDEF || is_obj(other) {
                return Ok(false);
            }
            return Ok(self.big_order(x, y)? == Some(std::cmp::Ordering::Equal));
        }
        let nullish = |v: V| v == NULL || v == UNDEF;
        if nullish(x) || nullish(y) {
            return Ok(nullish(x) && nullish(y));
        }
        if (is_num(x) || x >> 48 == T_BOOL >> 48) && is_str(y)
            || (is_num(y) || y >> 48 == T_BOOL >> 48) && is_str(x)
            || (is_num(x) && y >> 48 == T_BOOL >> 48)
            || (is_num(y) && x >> 48 == T_BOOL >> 48)
        {
            return Ok(self.to_number(x)? == self.to_number(y)?);
        }
        Ok(self.strict_eq(x, y))
    }
    /// Collects, or refuses, when `words` more would pass the limit.
    /// Charges `units` of fuel before the work they pay for. Under block
    /// fuel the instruction's block was charged whole as it began; where
    /// the fuel left does not cover the charge but would have under a unit
    /// an instruction, the rest of the block comes back and the run goes
    /// on by steps, so a budget stops where a unit an instruction stops.
    #[inline]
    pub unsafe fn charge(&mut self, units: u64) -> Run<()> {
        let k = units as i64;
        if self.fuel >= k {
            self.fuel -= k;
            return Ok(());
        }
        if self.block_fuel && !self.step_owed {
            let at = self.pc.offset_from(self.code.as_ptr());
            if at >= 0 && (at as usize) < self.suffix.len() {
                let rest = self.suffix[at as usize] as i64;
                if self.fuel + rest >= k {
                    self.fuel += rest - k;
                    self.step_owed = true;
                    return Ok(());
                }
            }
        }
        self.fuel -= k;
        self.status = Status::Fuel;
        Err(HOLE)
    }
    /// Charges for `n` work items (words allocated, elements or code
    /// units visited), a unit for each `PER_UNIT`, the remainder carried.
    #[inline]
    pub unsafe fn visit(&mut self, n: u64) -> Run<()> {
        let total = self.work_carry + n;
        self.work_carry = total % PER_UNIT;
        if total >= PER_UNIT {
            return self.charge(total / PER_UNIT);
        }
        Ok(())
    }
    pub unsafe fn make_room(&mut self, words: usize) -> Run<()> {
        if self.refused {
            // The permanent area passed its margin, or a request the limit.
            self.status = Status::Heap;
            return Err(HOLE);
        }
        self.visit(words as u64)?;
        if words > self.arena_words / 2 {
            // More than a half could hold: the limit, before a pointer
            // past the arena is formed.
            self.status = Status::Heap;
            return Err(HOLE);
        }
        self.reserved += words;
        if self.mem_checked && self.top.add(words) > self.limit {
            crate::gc::pressure(self, words)?;
            if self.refused {
                self.status = Status::Heap;
                return Err(HOLE);
            }
        }
        Ok(())
    }
    pub unsafe fn new_function(&mut self, body: *const Body, upvalues: usize, info: u64) -> V {
        let p = self.alloc(FUN_UPVALUES + upvalues);
        let shape = self.root_shape(self.function_proto, K_FUN, 0);
        let flags = if info & 1 != 0 { F_CTOR } else { 0 };
        *p = header(shape, K_FUN, flags, upvalues);
        *p.add(1) = UNDEF;
        *p.add(FUN_BODY) = body as u64;
        *p.add(FUN_NAME) = UNDEF;
        *p.add(FUN_INFO) = int(info as i32);
        *p.add(FUN_INSTANCES) = UNDEF;
        obj(p)
    }
    /// Where a window that overlaps nothing live may begin.
    pub unsafe fn frame_top(&self) -> *mut V {
        let f = &*self.fp;
        let body = *ptr(f.closure).add(FUN_BODY) as *const Body;
        let kept = if (*body).keep_args {
            f.argc as usize
        } else {
            0
        };
        self.regs.add((*body).nregs as usize + kept)
    }
    /// Begins a call of any callable: a closure gets a frame and the answer
    /// is its first instruction; a built-in runs and the answer is `ret`.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn call_value(
        &mut self,
        dst: *mut V,
        f: V,
        this: V,
        args: *mut V,
        argc: usize,
        with_this: bool,
        ret: *mut u64,
    ) -> Run<*mut u64> {
        if !is_obj(f) {
            let what = self.describe(f);
            return Err(self.type_error(&format!("{what} is not a function")));
        }
        let p = ptr(f);
        match kind_of(p) {
            K_FUN if *p & (F_CLASS << 40) != 0 => {
                Err(self.type_error("a class constructor called without new"))
            }
            K_FUN => {
                let body = *p.add(FUN_BODY) as *const Body;
                let base = self.frame_top();
                let n = argc + with_this as usize;
                if self.mem_checked && base.add((*body).nregs as usize + n) > self.stack_limit {
                    return Err(self.type_error("RangeError: call stack depth"));
                }
                if with_this {
                    *base = this;
                }
                std::ptr::copy(args, base.add(with_this as usize), argc);
                self.enter(body, base, n, f, dst, ret)
            }
            K_NATIVE => {
                let id = as_int(*p.add(2)) as usize;
                if id == native::N_UNSUPPORTED {
                    // Not an error of the program's: no handler sees it.
                    let name = String::from_utf8_lossy(self.bytes(*p.add(3))).into_owned();
                    return Err(self.leaves_out(&format!("the built-in {name} is left out")));
                }
                let checks = self.checks[id];
                if checks != 0 {
                    let name = |vm: &Vm| String::from_utf8_lossy(vm.bytes(*p.add(3))).into_owned();
                    if checks & native::CHECK_OBJECT != 0 && (argc == 0 || !is_obj(*args)) {
                        let name = name(self);
                        return Err(
                            self.type_error(&format!("{name} of a value that is not an object"))
                        );
                    }
                    if checks & native::CHECK_COERCIBLE != 0 && (this == UNDEF || this == NULL) {
                        let name = name(self);
                        return Err(self.type_error(&format!("{name} of undefined or null")));
                    }
                    if checks & native::CHECK_PROXY != 0
                        && (self.is_proxy(this) || (0..argc).any(|i| self.is_proxy(*args.add(i))))
                    {
                        let name = name(self);
                        return Err(self.leaves_out(&format!("{name} of a proxy is left out")));
                    }
                }
                // A built-in that answers without a frame continues into
                // the block after the call, whose charge the call holds.
                let after = (*ret.sub(1) >> 32) as u32;
                if id == native::N_ERROR {
                    // An error class called is the class constructed.
                    let mut all = vec![f, f];
                    all.extend_from_slice(std::slice::from_raw_parts(args, argc));
                    *dst = self.construct_nested(&all)?;
                    self.block_charge(after);
                    return Ok(ret);
                }
                if id == native::N_MATH {
                    *dst = crate::members::math(self, *p.add(3), args, argc)?;
                    self.block_charge(after);
                    return Ok(ret);
                }
                if let Some(next) = native::frames(self, id, dst, this, args, argc, ret)? {
                    if next == ret {
                        self.block_charge(after);
                    }
                    return Ok(next);
                }
                let v = (self.natives[id].0)(self, this, args, argc)?;
                *dst = v;
                self.block_charge(after);
                Ok(ret)
            }
            K_BOUND => {
                let (target, bound_this, extra) = (*p.add(2), *p.add(3), *p.add(4));
                let mut all = vec![];
                if extra != UNDEF {
                    for i in 0..self.array_len(extra) {
                        all.push(self.array_get(extra, i));
                    }
                }
                all.extend_from_slice(std::slice::from_raw_parts(args, argc));
                let at = self.scratch.len();
                self.scratch.extend_from_slice(&all);
                let from = self.scratch.as_mut_ptr().add(at);
                let out = self.call_value(dst, target, bound_this, from, all.len(), true, ret);
                self.scratch.truncate(at);
                out
            }
            _ => Err(self.type_error("the record is not a function")),
        }
    }
    /// Pushes a closure's frame over a window whose first `n` registers
    /// hold its receiver and arguments.
    pub unsafe fn enter(
        &mut self,
        body: *const Body,
        base: *mut V,
        n: usize,
        f: V,
        dst: *mut V,
        ret: *mut u64,
    ) -> Run<*mut u64> {
        let regs = (*body).nregs as usize;
        let fill = if self.gc_mode == 1 {
            regs
        } else {
            (*body).fill as usize
        };
        if (*body).keep_args {
            std::ptr::copy(base, base.add(regs), n);
        }
        for i in n..fill.max(n).min(regs) {
            *base.add(i) = UNDEF;
        }
        if self.fp >= self.frames_limit {
            return Err(self.type_error("RangeError: call stack depth"));
        }
        let frame = self.fp.add(1);
        *frame = Frame {
            ret_pc: ret,
            regs: self.regs,
            dst,
            closure: f,
            argc: n as u64,
        };
        self.fp = frame;
        self.regs = base;
        self.block_charge((*body).entry_cost);
        Ok((*body).code)
    }
    /// A block's charge taken outside the step; one the fuel left does not
    /// cover leaves the run to continue by steps.
    pub unsafe fn block_charge(&mut self, k: u32) {
        // Words allocated past their reservation are the call's own work:
        // charged before the block after it.
        if self.unpaid != 0 {
            let words = std::mem::take(&mut self.unpaid) as u64;
            if self.visit(words).is_err() {
                return;
            }
        }
        if k != 0 && self.block_fuel {
            if self.fuel >= k as i64 {
                self.fuel -= k as i64;
            } else {
                self.step_from = true;
            }
        }
    }
    /// Constructs from a built-in, `(target, newTarget, ...arguments)`, and
    /// runs the construction to its end.
    pub unsafe fn construct_nested(&mut self, args: &[V]) -> Run<V> {
        let at = self.scratch.len();
        // The construction reads its arguments through a pointer into the
        // scratch roots: room is reserved so the pushes a construction
        // makes do not move them.
        self.scratch.reserve(args.len() + 1024);
        self.scratch.extend_from_slice(args);
        let from = self.scratch.as_mut_ptr().add(at);
        let saved = (self.pc, *self.result);
        let result = self.result;
        let out = native::construct(self, result, from, args.len(), self.halt);
        self.scratch.truncate(at);
        let next = out?;
        if next != self.halt {
            self.nested.push(saved.0);
            self.drive(next);
            self.nested.pop();
            match self.status {
                Status::Done => self.status = Status::Running,
                Status::Thrown => {
                    self.status = Status::Running;
                    self.pc = saved.0;
                    return Err(self.thrown);
                }
                _ => return Err(HOLE),
            }
        }
        let v = *self.result;
        self.pc = saved.0;
        *self.result = saved.1;
        Ok(v)
    }
    /// Calls a function from a built-in and runs it to its return.
    pub unsafe fn call(&mut self, f: V, this: V, args: &[V]) -> Run<V> {
        let at = self.scratch.len();
        self.scratch.extend_from_slice(args);
        let from = self.scratch.as_mut_ptr().add(at);
        let saved = (self.pc, *self.result);
        let result = self.result;
        let out = self.call_value(result, f, this, from, args.len(), true, self.halt);
        self.scratch.truncate(at);
        let next = out?;
        if next != self.halt {
            self.nested.push(saved.0);
            self.drive(next);
            self.nested.pop();
            match self.status {
                Status::Done => self.status = Status::Running,
                Status::Thrown => {
                    self.status = Status::Running;
                    self.pc = saved.0;
                    return Err(self.thrown);
                }
                _ => return Err(HOLE),
            }
        }
        let v = *self.result;
        self.pc = saved.0;
        *self.result = saved.1;
        Ok(v)
    }
    /// Finds the handler of a throw at `pc`, unwinding frames that have
    /// none. A limit runs no handler.
    pub unsafe fn unwind(&mut self, v: V, pc: *mut u64) -> *mut u64 {
        if matches!(self.status, Status::Fuel | Status::Heap | Status::LeftOut) {
            return std::ptr::null_mut();
        }
        // The instruction that raised leaves the rest of its block unrun:
        // the units the block's charge took for it come back.
        if self.block_fuel {
            let at = pc.offset_from(self.code.as_ptr());
            if at >= 0 && (at as usize) < self.suffix.len() {
                self.fuel += self.suffix[at as usize] as i64;
            }
        }
        let mut pc = pc;
        loop {
            let f = *self.fp;
            if is_kind(f.closure, K_FUN) {
                let body = &*(*ptr(f.closure).add(FUN_BODY) as *const Body);
                let at = pc.offset_from(body.code);
                if at >= 0 && (at as u32) < body.words {
                    let at = at as u32;
                    if let Some(h) = body
                        .handlers
                        .iter()
                        .filter(|h| h[0] <= at && at < h[1])
                        .min_by_key(|h| h[1] - h[0])
                    {
                        *self.regs.add(h[3] as usize) = v;
                        self.block_charge(h[4]);
                        return body.code.add(h[2] as usize);
                    }
                }
            }
            self.regs = f.regs;
            self.fp = self.fp.sub(1);
            if f.ret_pc == self.halt {
                self.status = Status::Thrown;
                self.thrown = v;
                return std::ptr::null_mut();
            }
            if f.ret_pc == self.ctor_fix || f.ret_pc == self.gen_fix {
                // The caller record of a constructor or a generator goes
                // with its frame, and a generator that threw is done.
                let outer = *self.fp;
                if f.ret_pc == self.gen_fix {
                    *ptr(outer.closure).add(crate::generator::GEN_STATE) = int(2);
                    if self.is_async_gen(outer.closure) {
                        // An async generator's throw rejects its oldest
                        // request; later ones are answered done.
                        let g = outer.closure;
                        self.scratch.push(g);
                        let settled = self
                            .settle_request(g, v, true, true)
                            .and_then(|_| self.finish_requests(*self.scratch.last().unwrap()));
                        self.scratch.pop();
                        self.regs = outer.regs;
                        self.fp = self.fp.sub(1);
                        if settled.is_err() {
                            return std::ptr::null_mut();
                        }
                        *outer.dst = UNDEF;
                        self.block_charge((*outer.ret_pc.sub(1) >> 32) as u32);
                        return outer.ret_pc;
                    }
                    if let Some(p) = self.async_promise(outer.closure) {
                        // An async function's throw rejects its promise;
                        // whoever resumed it is answered the promise.
                        self.scratch.push(p);
                        let settled = self.settle(p, 2, v);
                        let p = self.scratch.pop().unwrap();
                        self.regs = outer.regs;
                        self.fp = self.fp.sub(1);
                        if settled.is_err() {
                            return std::ptr::null_mut();
                        }
                        *outer.dst = p;
                        self.block_charge((*outer.ret_pc.sub(1) >> 32) as u32);
                        return outer.ret_pc;
                    }
                }
                self.regs = outer.regs;
                self.fp = self.fp.sub(1);
                if outer.ret_pc == self.halt {
                    self.status = Status::Thrown;
                    self.thrown = v;
                    return std::ptr::null_mut();
                }
                pc = outer.ret_pc.sub(1);
            } else {
                pc = f.ret_pc.sub(1);
            }
        }
    }

    /// A named read that fills its site's cache.
    pub unsafe fn get_site(&mut self, pc: *mut u64, recv: V, atom: u32) -> Run<V> {
        self.misses += 1;
        self.settle_own(recv);
        let was = std::mem::take(&mut self.was);
        if is_obj(recv) {
            let p = ptr(recv);
            if self.is_proxy(recv) {
                return self.proxy_get(recv, atom);
            }
            if kind_of(p) == K_ARR && atom == self.length_atom {
                *pc = (*pc & !0xffff) | X_GET_LEN as u64;
                return Ok(int(*p.add(3) as i32));
            }
            if kind_of(p) == K_MAP && atom == self.atom(b"size") {
                return Ok(int(as_int(*p.add(3)) / 2));
            }
            return match self.find_charged(recv, atom)? {
                Some((holder, slot, attrs, index)) => {
                    if attrs & A_ACCESSOR != 0 {
                        let getter = *ptr(*slot).add(2);
                        if getter == UNDEF {
                            return Ok(UNDEF);
                        }
                        return self.call(getter, recv, &[]);
                    }
                    let v = *slot;
                    let shape = (*ptr(recv) as u32 as u64) << 32;
                    if holder == recv {
                        let code = self.slot_code(ptr(recv), index);
                        self.cache_own(pc, was, atom, *ptr(recv) as u32, code);
                    } else if self.walked <= WALK_FREE {
                        *pc = (*pc & !0xffff) | X_GET_PROTO as u64;
                        *pc.add(1) = atom as u64 | shape;
                        *pc.add(2) = (self.epoch as u64) << 32;
                        *pc.add(3) = slot as u64;
                    }
                    Ok(v)
                }
                None => {
                    if let Some(v) = self.builtin_member(recv, atom)? {
                        return Ok(v);
                    }
                    self.cache_own(pc, was, atom, *ptr(recv) as u32, 0);
                    Ok(UNDEF)
                }
            };
        }
        self.get(recv, atom)
    }
    /// Caches a read the receiver's own shape answers: one shape, or with
    /// the site's last shape beside it. A code of zero is an absent
    /// property, which the epoch at caching guards.
    unsafe fn cache_own(&mut self, pc: *mut u64, was: u16, atom: u32, shape: u32, code: i32) {
        let (w1, w2, w3) = (*pc.add(1), *pc.add(2), *pc.add(3));
        let last = match was {
            X_GET_OWN => Some(((w1 >> 32) as u32, w2 as i32)),
            // An absent entry cached under an older epoch is dropped.
            X_GET_TWO if w3 as i32 != 0 || (w3 >> 32) as u32 == self.epoch => {
                Some(((w2 >> 32) as u32, w3 as i32))
            }
            _ => None,
        };
        if was == X_GET_TWO {
            // A third shape: the site reads through the table from here.
            *pc.add(1) = atom as u64;
            *pc = (*pc & !0xffff) | X_GET_MANY as u64;
            self.probes[probe(shape, atom)] = [shape, atom, code as u32, self.epoch];
            return;
        }
        let op = match last {
            None if code != 0 => {
                *pc.add(1) = atom as u64 | (shape as u64) << 32;
                *pc.add(2) = code as u32 as u64;
                X_GET_OWN
            }
            _ => {
                let (s1, c1) = last.unwrap_or((u32::MAX, 0));
                *pc.add(1) = atom as u64 | (s1 as u64) << 32;
                *pc.add(2) = c1 as u32 as u64 | (shape as u64) << 32;
                *pc.add(3) = code as u32 as u64 | (self.epoch as u64) << 32;
                X_GET_TWO
            }
        };
        *pc = (*pc & !0xffff) | op as u64;
    }
    /// A read at a site of many shapes that the table did not answer.
    pub unsafe fn get_many(&mut self, recv: V, atom: u32) -> Run<V> {
        self.misses += 1;
        self.settle_own(recv);
        if is_obj(recv) && !(kind_of(ptr(recv)) == K_ARR && atom == self.length_atom) {
            let shape = *ptr(recv) as u32;
            match self.find_charged(recv, atom)? {
                Some((holder, slot, attrs, index)) if holder == recv && attrs & A_ACCESSOR == 0 => {
                    let code = self.slot_code(ptr(recv), index);
                    self.probes[probe(shape, atom)] = [shape, atom, code as u32, self.epoch];
                    return Ok(*slot);
                }
                None => {
                    self.probes[probe(shape, atom)] = [shape, atom, 0, self.epoch];
                    return Ok(UNDEF);
                }
                _ => {}
            }
        }
        self.get(recv, atom)
    }
    /// A named read with no site.
    pub unsafe fn get(&mut self, recv: V, atom: u32) -> Run<V> {
        if self.is_proxy(recv) {
            return self.proxy_get(recv, atom);
        }
        if recv == UNDEF || recv == NULL {
            let name = self.describe(self.atom_values[atom as usize]);
            return Err(self.type_error(&format!("reading {name} of {}", self.describe(recv))));
        }
        if is_kind(recv, K_ARR) && atom == self.length_atom {
            return Ok(int(self.array_len(recv) as i32));
        }
        // A map's or a set's count is read as a property of its own.
        if is_kind(recv, K_MAP) && atom == self.atom(b"size") {
            return Ok(int(as_int(*ptr(recv).add(3)) / 2));
        }
        if is_str(recv) && kind_of(ptr(recv)) == K_STR && atom == self.length_atom {
            if ascii(recv) {
                return Ok(int(*ptr(recv).add(1) as i32));
            }
            self.visit(*ptr(recv).add(1))?;
            self.counted(*ptr(recv).add(1));
            let units = crate::wtf8::unit_count(self.bytes(recv));
            return Ok(int(units as i32));
        }
        match self.find_charged(recv, atom)? {
            Some((_, slot, attrs, _)) if attrs & A_ACCESSOR != 0 => {
                let getter = *ptr(*slot).add(2);
                if getter == UNDEF {
                    Ok(UNDEF)
                } else {
                    self.call(getter, recv, &[])
                }
            }
            Some((_, slot, _, _)) => Ok(*slot),
            None => Ok(self.builtin_member(recv, atom)?.unwrap_or(UNDEF)),
        }
    }
    /// A named store that fills its site's cache.
    pub unsafe fn set_site(&mut self, pc: *mut u64, recv: V, atom: u32, v: V) -> Run<()> {
        self.settle_own(recv);
        self.misses += 1;
        let was = std::mem::take(&mut self.was);
        if !is_obj(recv) {
            if recv == UNDEF || recv == NULL {
                return Err(self.type_error("storing a property of undefined or null"));
            }
            return Ok(());
        }
        if self.is_proxy(recv) {
            return self.proxy_set(recv, atom, v);
        }
        if kind_of(ptr(recv)) == K_ARR && atom == self.length_atom {
            return self.set_array_length(recv, v);
        }
        if kind_of(ptr(recv)) == K_FUN && atom == self.prototype_atom {
            *ptr(recv).add(FUN_INSTANCES) = UNDEF;
        }
        let (recv, v) = if self.own(recv, atom).is_none() && self.is_builtin_record(recv) {
            // A built-in's member not yet made is made first, so the store
            // meets its attributes (a constant is not writable).
            let at = self.scratch.len();
            self.scratch.extend_from_slice(&[recv, v]);
            let made = self.lazy_own(recv, atom);
            let (recv, v) = (self.scratch[at], self.scratch[at + 1]);
            self.scratch.truncate(at);
            made?;
            (recv, v)
        } else {
            (recv, v)
        };
        if let Some((slot, attrs, index)) = self.own(recv, atom) {
            if attrs & A_ACCESSOR != 0 {
                // Strict code's store: an accessor with no setter throws.
                let setter = *ptr(*slot).add(3);
                if setter == UNDEF {
                    return Err(self.type_error("storing a property that has no setter"));
                }
                self.call(setter, recv, &[v])?;
            } else if attrs & A_READONLY != 0 {
                return Err(self.type_error("storing a property that is not writable"));
            } else {
                *slot = v;
                if !pc.is_null() && was == X_SET_OWN && attrs == 0 {
                    // A second shape: the site stores through the table.
                    *pc = (*pc & !0xffff) | X_SET_MANY as u64;
                    *pc.add(1) = atom as u64;
                } else if !pc.is_null() {
                    let code = self.slot_code(ptr(recv), index) as u32 as u64;
                    *pc = (*pc & !0xffff) | X_SET_OWN as u64;
                    *pc.add(1) = atom as u64 | (*ptr(recv) as u32 as u64) << 32;
                    *pc.add(2) = code;
                }
            }
            return Ok(());
        }
        let mut o = self.proto_of(recv);
        while is_obj(o) {
            self.visit(1)?;
            if let Some((slot, attrs, _)) = self.own(o, atom) {
                if attrs & A_ACCESSOR != 0 {
                    let setter = *ptr(*slot).add(3);
                    if setter == UNDEF {
                        return Err(self.type_error("storing a property that has no setter"));
                    }
                    self.call(setter, recv, &[v])?;
                    return Ok(());
                }
                if attrs & A_READONLY != 0 {
                    return Err(self.type_error("storing a property that is not writable"));
                }
                break;
            }
            o = self.proto_of(o);
        }
        if *ptr(recv) & (F_NOEXT << 40) != 0 {
            return Err(self.type_error("adding a property to a record that takes none"));
        }
        let before = *ptr(recv);
        self.add(recv, atom, 0, v);
        let index = self.shapes[before as u32 as usize].count;
        let code = self.slot_code(ptr(recv), index);
        if !pc.is_null() && code >= 0 && before & (F_PROTO << 40) == 0 {
            *pc = (*pc & !0xffff) | X_SET_ADD as u64;
            *pc.add(1) = atom as u64 | (before as u32 as u64) << 32;
            *pc.add(2) = code as u64 | (self.epoch as u64) << 32;
            *pc.add(3) = *ptr(recv) as u32 as u64;
        }
        Ok(())
    }
    /// An array's length set: shorter drops elements, longer adds holes.
    pub unsafe fn set_array_length(&mut self, a: V, v: V) -> Run<()> {
        self.scratch.push(a);
        let n = self.to_number(v);
        let a = self.scratch.pop().unwrap();
        let n = n?;
        if n.is_nan() || n < 0.0 || n != n.trunc() || n > 4294967295.0 {
            return Err(self.type_error("RangeError: an invalid array length"));
        }
        let n = n as usize;
        let len = self.array_len(a);
        if n <= len {
            *ptr(a).add(3) = n as u64;
            return Ok(());
        }
        if n > 1 << 24 {
            return Err(self.leaves_out("an array of more than 2^24 holes is left out"));
        }
        self.visit((n - len) as u64)?;
        self.scratch.push(a);
        let room = self.make_room(16 + 2 * n);
        let a = self.scratch.pop().unwrap();
        room?;
        for _ in len..n {
            self.array_push(a, HOLE);
        }
        Ok(())
    }
    /// A computed key as an array index or an atom.
    pub unsafe fn key(&mut self, k: V) -> Run<Result<usize, u32>> {
        if is_int(k) && as_int(k) >= 0 {
            return Ok(Ok(as_int(k) as usize));
        }
        if is_dbl(k) {
            let f = f64::from_bits(k);
            if f >= 0. && f == f.trunc() && f < 4294967295. {
                return Ok(Ok(f as usize));
            }
        }
        if is_str(k) && kind_of(ptr(k)) != K_BIG {
            if kind_of(ptr(k)) == K_STR {
                let b = self.bytes(k);
                if !b.is_empty()
                    && b.len() < 10
                    && b.iter().all(u8::is_ascii_digit)
                    && (b[0] != b'0' || b.len() == 1)
                {
                    return Ok(Ok(std::str::from_utf8(b).unwrap().parse().unwrap()));
                }
            }
            return Ok(Err(self.atom_of(k)));
        }
        let text = self.to_text(k)?;
        Ok(Err(self.atom(&text)))
    }
    pub unsafe fn get_elem(&mut self, o: V, k: V) -> Run<V> {
        match self.key(k)? {
            Ok(i) => {
                if is_kind(o, K_ARR) {
                    if i < self.array_len(o) {
                        let v = self.array_get(o, i);
                        return Ok(if v == HOLE { UNDEF } else { v });
                    }
                    return Ok(UNDEF);
                }
                if is_str(o) && kind_of(ptr(o)) == K_STR {
                    if ascii(o) {
                        let b = self.bytes(o);
                        return Ok(if i < b.len() {
                            let one = [b[i]];
                            self.new_string(&one)
                        } else {
                            UNDEF
                        });
                    }
                    // Indices count UTF-16 code units.
                    let units = self.code_units(o)?;
                    return match units.get(i) {
                        Some(&u) => Ok(self.new_string(&crate::wtf8::from_units(&[u]))),
                        None => Ok(UNDEF),
                    };
                }
                if let Some(v) = self.view(o) {
                    return Ok(self.view_get(v, i));
                }
                let atom = self.atom(i.to_string().as_bytes());
                self.get(o, atom)
            }
            Err(atom) => self.get(o, atom),
        }
    }
    pub unsafe fn set_elem(&mut self, o: V, k: V, v: V) -> Run<()> {
        match self.key(k)? {
            Ok(i) if is_kind(o, K_ARR) => {
                let len = self.array_len(o);
                if i < len {
                    *ptr(*ptr(o).add(2)).add(2 + i) = v;
                } else {
                    if i - len > 1 << 20 {
                        // Holes the floor would store one by one.
                        return Err(
                            self.leaves_out("an element far past an array's length is left out")
                        );
                    }
                    self.scratch.push(o);
                    self.scratch.push(v);
                    // The array's slots double as they fill: room for all
                    // of them first.
                    let room = self.make_room(2 * (i + 1) + 16);
                    if let Err(e) = room {
                        self.scratch.truncate(self.scratch.len() - 2);
                        return Err(e);
                    }
                    for _ in len..i {
                        self.visit(1)?;
                        let o = self.scratch[self.scratch.len() - 2];
                        self.array_push(o, HOLE);
                    }
                    let (v, o) = (self.scratch.pop().unwrap(), self.scratch.pop().unwrap());
                    self.array_push(o, v);
                }
                Ok(())
            }
            Ok(i) => {
                if let Some(view) = self.view(o) {
                    return self.view_set(view, i, v);
                }
                if o == self.array_proto || o == self.object_proto {
                    // An array's hole reads no element of its prototypes.
                    return Err(self.leaves_out(
                        "an element on Array.prototype or Object.prototype is left out",
                    ));
                }
                let atom = self.atom(i.to_string().as_bytes());
                self.set_site(std::ptr::null_mut(), o, atom, v)
            }
            Err(atom) => self.set_site(std::ptr::null_mut(), o, atom, v),
        }
    }
    pub unsafe fn has(&mut self, o: V, k: V) -> Run<bool> {
        if self.is_proxy(o) {
            return self.proxy_has(o, k);
        }
        Ok(match self.key(k)? {
            Ok(i) if is_kind(o, K_ARR) => i < self.array_len(o) && self.array_get(o, i) != HOLE,
            Ok(i) => {
                let atom = self.atom(i.to_string().as_bytes());
                self.find(o, atom).is_some()
            }
            Err(atom) => self.find(o, atom).is_some() || self.builtin_member(o, atom)?.is_some(),
        })
    }
    pub unsafe fn instance_of(&mut self, v: V, class: V) -> Run<bool> {
        if !is_obj(class) {
            return Err(self.type_error("instanceof a value that is not callable"));
        }
        if self.is_proxy(v) {
            // A proxy's prototype is its trap's or its target's.
            return Err(self.leaves_out("instanceof of a proxy is left out"));
        }
        if kind_of(ptr(class)) == K_BOUND {
            return self.instance_of(v, *ptr(class).add(2));
        }
        if let Some((holder, slot, _, _)) = self.find(class, self.has_instance_atom) {
            // The realm's own handler, on the function prototype, is the
            // ordinary walk; any other is called.
            if holder != self.function_proto {
                let out = self.call(*slot, class, &[v])?;
                return Ok(self.truthy(out));
            }
        }
        let proto = self.get(class, self.prototype_atom)?;
        if !is_obj(v) {
            return Ok(false);
        }
        let mut o = self.proto_of(v);
        while is_obj(o) {
            self.visit(1)?;
            if o == proto {
                return Ok(true);
            }
            o = self.proto_of(o);
        }
        Ok(false)
    }
}
