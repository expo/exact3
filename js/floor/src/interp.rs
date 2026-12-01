//! The instruction step and its two dispatch forms: a loop over one `match`,
//! and a function an instruction that ends by calling the next through a
//! table. Both run the same step, so they differ in dispatch alone.
//!
//! A configuration is a set of bits fixed at compile time: which fuel rule
//! is charged, whether allocation and the stack are held to a limit, whether
//! a call clears its whole window, and whether instructions are counted.
use crate::heap::*;
use crate::load::*;
use crate::value::*;
use exact_js_vm_api::bytecode::Op;

/// The largest literal record an instruction makes within its own unit;
/// a larger one is made, and its words charged, on the slow path.
pub const INLINE_RECORD: usize = 16;

/// Fuel: none, a unit an instruction, a block at a time, or a unit at each
/// `CheckFuel` (a call's entry and a loop's back edge).
pub const FUEL: u32 = 3;
pub const FUEL_EACH: u32 = 1;
pub const FUEL_BLOCK: u32 = 2;
pub const FUEL_CHECKS: u32 = 3;
/// Allocation and the stack are compared with a limit.
pub const MEM: u32 = 4;
/// A call fills its whole window, so every register of a live frame holds a
/// value a collection may read.
pub const CLEAR: u32 = 8;
pub const COUNT: u32 = 16;
/// Fuel by the cost table, for the tail of a block whose charge failed.
pub const STEP: u32 = 32;

macro_rules! op {
    ($name:ident) => {
        Op::$name as u16
    };
}

pub const STOP: u8 = 0;
pub const GO: u8 = 1;
pub const SLOW: u8 = 2;
/// The step changed nothing and needs a call that returns to it: the table
/// form runs the instruction again in a handler kept out of line.
pub const COLD: u8 = 3;

/// Two texts, both interned, under different bits: different texts.
#[inline(always)]
unsafe fn interned_apart(x: V, y: V) -> bool {
    const TEXT: u64 = 0xff << 32 | F_INTERNED << 40;
    const INTERNED: u64 = (K_STR as u64) << 32 | F_INTERNED << 40;
    *ptr(x) & TEXT == INTERNED && *ptr(y) & TEXT == INTERNED
}
#[inline(never)]
unsafe fn truthy_slow(vm: *mut Vm, v: V) -> bool {
    (*vm).truthy(v)
}
#[inline(never)]
unsafe fn strict_eq_slow(vm: *mut Vm, x: V, y: V) -> bool {
    (*vm).strict_eq(x, y)
}

/// With `HOT` the step makes no call that returns to it, where the
/// configuration lets an instruction be run again from its start: it gives
/// `COLD` before it has changed anything, so a handler made of it saves and
/// restores no register.
#[inline(always)]
pub unsafe fn step<const C: u32, const HOT: bool>(
    op: u16,
    pc: &mut *mut u64,
    regs: &mut *mut V,
    fp: &mut *mut Frame,
    vm: *mut Vm,
    fuel: &mut i64,
) -> u8 {
    let w = **pc;
    macro_rules! a {
        () => {
            ((w >> 16) & 0xffff) as usize
        };
    }
    macro_rules! b {
        () => {
            ((w >> 32) & 0xffff) as usize
        };
    }
    macro_rules! c {
        () => {
            (w >> 48) as usize
        };
    }
    macro_rules! imm {
        () => {
            (w >> 32) as u32
        };
    }
    macro_rules! r {
        ($i:expr) => {
            *(*regs).add($i)
        };
    }
    macro_rules! next {
        ($n:expr) => {{
            *pc = (*pc).add($n);
            return GO;
        }};
    }
    macro_rules! slow {
        () => {{
            return SLOW;
        }};
    }
    // A block's charge, taken where control enters it. One the fuel left
    // does not cover is given back and the run continues by steps.
    macro_rules! charge {
        ($k:expr) => {
            if C & FUEL == FUEL_BLOCK && C & STEP == 0 {
                let k = $k as i64;
                *fuel -= k;
                if *fuel < 0 {
                    *fuel += k;
                    (*vm).regs = *regs;
                    (*vm).fp = *fp;
                    (*vm).fuel = *fuel;
                    (*vm).pc = *pc;
                    (*vm).status = Status::Step;
                    return STOP;
                }
            }
        };
    }
    macro_rules! bump {
        ($n:expr) => {{
            let p = (*vm).top;
            let e = p.add($n);
            if C & MEM != 0 && e > (*vm).limit {
                slow!()
            }
            if C & COUNT != 0 {
                (*vm).allocations += 1;
            }
            (*vm).top = e;
            p
        }};
    }
    if C & COUNT != 0 {
        if !matches!(op, X_HALT | X_CTOR_FIX | X_GEN_FIX | X_FUEL) {
            (*vm).count += 1;
        }
        *(*vm).ops.as_mut_ptr().add(op as usize) += 1;
    }
    if C & STEP != 0 {
        let at = (*pc).offset_from((*vm).code.as_ptr()) as usize;
        *fuel -= *(*vm).cost.as_ptr().add(at) as i64;
        if *fuel < 0 {
            (*vm).pc = *pc;
            (*vm).status = Status::Fuel;
            return STOP;
        }
    } else if C & FUEL == FUEL_EACH {
        // The stubs a frame returns into are no instruction of the
        // program: they give their unit back, and never stop a run.
        *fuel -= 1;
        if *fuel < 0 && !matches!(op, X_HALT | X_CTOR_FIX | X_GEN_FIX | X_FUEL) {
            (*vm).pc = *pc;
            (*vm).status = Status::Fuel;
            return STOP;
        }
    }
    macro_rules! arith {
        ($checked:ident, $f:tt) => {{
            let (x, y) = (r!(b!()), r!(c!()));
            if both_int(x, y) {
                r!(a!()) = match as_int(x).$checked(as_int(y)) {
                    Some(s) => int(s),
                    None => dbl(as_int(x) as f64 $f as_int(y) as f64),
                };
                next!(1)
            }
            if is_num(x) && is_num(y) {
                r!(a!()) = dbl(to_f64(x) $f to_f64(y));
                next!(1)
            }
            slow!()
        }};
    }
    macro_rules! compare {
        ($f:tt) => {{
            let (x, y) = (r!(b!()), r!(c!()));
            if both_int(x, y) {
                r!(a!()) = boolean(as_int(x) $f as_int(y));
                next!(1)
            }
            if is_num(x) && is_num(y) {
                r!(a!()) = boolean(to_f64(x) $f to_f64(y));
                next!(1)
            }
            slow!()
        }};
    }
    macro_rules! bits {
        ($x:ident, $y:ident, $e:expr) => {{
            let ($x, $y) = (r!(b!()), r!(c!()));
            if both_int($x, $y) {
                let ($x, $y) = (as_int($x), as_int($y));
                r!(a!()) = $e;
                next!(1)
            }
            slow!()
        }};
    }
    macro_rules! truthy {
        ($v:expr) => {{
            let v = $v;
            if v >> 48 == T_BOOL >> 48 {
                v & 1 != 0
            } else if is_int(v) {
                as_int(v) != 0
            } else if is_obj(v) {
                true
            } else if v == UNDEF || v == NULL {
                false
            } else if is_str(v) && kind_of(ptr(v)) == K_STR {
                // A text is true unless it is empty.
                *ptr(v).add(1) != 0
            } else if HOT && C & (COUNT | STEP) == 0 && C & FUEL != FUEL_EACH {
                return COLD;
            } else {
                truthy_slow(vm, v)
            }
        }};
    }
    macro_rules! jump {
        () => {{
            *pc = (*pc).offset((w as i64 >> 32) as isize);
        }};
    }
    const O_LOAD_CONST: u16 = op!(LoadConst);
    const O_LOAD_INT: u16 = op!(LoadInt);
    const O_LOAD_UNDEF: u16 = op!(LoadUndef);
    const O_LOAD_NULL: u16 = op!(LoadNull);
    const O_LOAD_BOOL: u16 = op!(LoadBool);
    const O_MOVE: u16 = op!(Move);
    const O_ADD: u16 = op!(Add);
    const O_SUB: u16 = op!(Sub);
    const O_MUL: u16 = op!(Mul);
    const O_DIV: u16 = op!(Div);
    const O_MOD: u16 = op!(Mod);
    const O_BIT_AND: u16 = op!(BitAnd);
    const O_BIT_OR: u16 = op!(BitOr);
    const O_BIT_XOR: u16 = op!(BitXor);
    const O_SHL: u16 = op!(Shl);
    const O_SHR: u16 = op!(Shr);
    const O_NOT: u16 = op!(Not);
    const O_NEG: u16 = op!(Neg);
    const O_BIT_NOT: u16 = op!(BitNot);
    const O_USHR: u16 = op!(UShr);
    const O_EQ: u16 = op!(Eq);
    const O_STRICT_EQ: u16 = op!(StrictEq);
    const O_LT: u16 = op!(Lt);
    const O_LE: u16 = op!(Le);
    const O_GT: u16 = op!(Gt);
    const O_GE: u16 = op!(Ge);
    const O_TYPE_OF: u16 = op!(TypeOf);
    const O_JUMP: u16 = op!(Jump);
    const O_JUMP_IF_FALSE: u16 = op!(JumpIfFalse);
    const O_JUMP_IF_TRUE: u16 = op!(JumpIfTrue);
    const O_RETURN: u16 = op!(Return);
    const O_NEW_CELL: u16 = op!(NewCell);
    const O_LOAD_CELL: u16 = op!(LoadCell);
    const O_STORE_CELL: u16 = op!(StoreCell);
    const O_LOAD_UPVALUE: u16 = op!(LoadUpvalue);
    const O_LOAD_GLOBAL: u16 = op!(LoadGlobal);
    const O_STORE_GLOBAL: u16 = op!(StoreGlobal);
    const O_NEW_OBJECT: u16 = op!(NewObject);
    const O_GET_ELEM: u16 = op!(GetElem);
    const O_SET_ELEM: u16 = op!(SetElem);
    const O_NEW_ARRAY: u16 = op!(NewArray);
    const O_ARRAY_PUSH: u16 = op!(ArrayPush);
    const O_ARRAY_LEN: u16 = op!(ArrayLen);
    const O_CALL_METHOD: u16 = op!(CallMethod);
    const O_CONSTRUCT: u16 = op!(Construct);
    const O_HAS_PROPERTY: u16 = op!(HasProperty);
    const O_INSTANCE_OF: u16 = op!(InstanceOf);
    const O_ENSURE_ARRAY: u16 = op!(EnsureArray);
    const O_LAZY_ARRAY_LEN: u16 = op!(LazyArrayLen);
    const O_ARGUMENT_COUNT: u16 = op!(ArgumentCount);
    const O_NEW_CLOSURE: u16 = op!(NewClosure);
    const O_NEW_FUNCTION: u16 = op!(NewFunction);
    const O_CHECK_FUEL: u16 = op!(CheckFuel);
    const O_PUSH_TRY: u16 = op!(PushTry);
    const O_POP_TRY: u16 = op!(PopTry);
    const O_LOAD_CLOSURE: u16 = op!(LoadClosure);
    const O_CHECK_BINDING: u16 = op!(CheckBinding);
    const O_IS_OBJECT: u16 = op!(IsObject);
    const O_CORE_GLOBAL: u16 = op!(CoreGlobal);
    const O_INCREMENT: u16 = op!(Increment);
    const O_DECREMENT: u16 = op!(Decrement);
    const O_TO_NUMERIC: u16 = op!(ToNumeric);
    match op {
        O_LOAD_CONST => {
            r!(a!()) = *(*pc).add(1);
            next!(2)
        }
        O_LOAD_INT => {
            r!(a!()) = int(imm!() as i32);
            next!(1)
        }
        O_LOAD_UNDEF => {
            r!(a!()) = UNDEF;
            next!(1)
        }
        O_LOAD_NULL => {
            r!(a!()) = NULL;
            next!(1)
        }
        O_LOAD_BOOL => {
            r!(a!()) = T_BOOL | (imm!() != 0) as u64;
            next!(1)
        }
        O_MOVE => {
            r!(a!()) = r!(b!());
            next!(1)
        }
        O_ADD | O_INCREMENT => arith!(checked_add, +),
        O_SUB | O_DECREMENT => arith!(checked_sub, -),
        O_MUL => {
            let (x, y) = (r!(b!()), r!(c!()));
            if both_int(x, y) {
                let (i, j) = (as_int(x), as_int(y));
                r!(a!()) = match i.checked_mul(j) {
                    Some(s) if s != 0 || (i >= 0 && j >= 0) => int(s),
                    _ => dbl(i as f64 * j as f64),
                };
                next!(1)
            }
            if is_num(x) && is_num(y) {
                r!(a!()) = dbl(to_f64(x) * to_f64(y));
                next!(1)
            }
            slow!()
        }
        O_DIV => {
            let (x, y) = (r!(b!()), r!(c!()));
            if is_num(x) && is_num(y) {
                r!(a!()) = dbl(to_f64(x) / to_f64(y));
                next!(1)
            }
            slow!()
        }
        O_MOD => {
            let (x, y) = (r!(b!()), r!(c!()));
            if both_int(x, y) && as_int(x) >= 0 && as_int(y) > 0 {
                r!(a!()) = int(as_int(x) % as_int(y));
                next!(1)
            }
            if is_num(x) && is_num(y) {
                r!(a!()) = dbl(to_f64(x) % to_f64(y));
                next!(1)
            }
            slow!()
        }
        O_BIT_AND => bits!(x, y, int(x & y)),
        O_BIT_OR => bits!(x, y, int(x | y)),
        O_BIT_XOR => bits!(x, y, int(x ^ y)),
        O_SHL => bits!(x, y, int(x.wrapping_shl(y as u32 & 31))),
        O_SHR => bits!(x, y, int(x >> (y as u32 & 31))),
        O_LT => compare!(<),
        O_LE => compare!(<=),
        O_GT => compare!(>),
        O_GE => compare!(>=),
        O_USHR => {
            let (x, y) = (r!(b!()), r!(c!()));
            if both_int(x, y) {
                let s = (as_int(x) as u32) >> (as_int(y) as u32 & 31);
                r!(a!()) = if s <= i32::MAX as u32 {
                    int(s as i32)
                } else {
                    dbl(s as f64)
                };
                next!(1)
            }
            slow!()
        }
        O_BIT_NOT => {
            let x = r!(b!());
            if is_int(x) {
                r!(a!()) = int(!as_int(x));
                next!(1)
            }
            slow!()
        }
        O_NEG => {
            // An integer stays one where its negation is one: zero's is
            // minus zero and the least integer's is past the largest.
            let x = r!(b!());
            if is_int(x) && as_int(x) != 0 && as_int(x) != i32::MIN {
                r!(a!()) = int(-as_int(x));
                next!(1)
            }
            if is_num(x) {
                r!(a!()) = dbl(-to_f64(x));
                next!(1)
            }
            slow!()
        }
        O_EQ => {
            // Two numbers, anything against undefined or null, and a record
            // against itself need no conversion.
            let (x, y) = (r!(b!()), r!(c!()));
            let (nx, ny) = (x == UNDEF || x == NULL, y == UNDEF || y == NULL);
            if both_int(x, y) {
                r!(a!()) = boolean(x == y);
                next!(1)
            }
            if nx || ny {
                r!(a!()) = boolean(nx && ny);
                next!(1)
            }
            if is_num(x) && is_num(y) {
                r!(a!()) = boolean(to_f64(x) == to_f64(y));
                next!(1)
            }
            if x == y && is_heap(x) {
                // A record, a text or a symbol against itself.
                r!(a!()) = TRUE;
                next!(1)
            }
            if is_str(x) && is_str(y) && interned_apart(x, y) {
                r!(a!()) = FALSE;
                next!(1)
            }
            slow!()
        }
        O_NOT => {
            r!(a!()) = boolean(!truthy!(r!(b!())));
            next!(1)
        }
        O_STRICT_EQ => {
            let (x, y) = (r!(b!()), r!(c!()));
            r!(a!()) = if x == y {
                // The same bits are the same value, a NaN apart.
                boolean(!is_dbl(x) || f64::from_bits(x) == f64::from_bits(x))
            } else if is_num(x) && is_num(y) {
                boolean(to_f64(x) == to_f64(y))
            } else if !(is_str(x) && is_str(y)) || interned_apart(x, y) {
                // Only two numbers or two texts are equal under other bits,
                // and two interned texts are one text only under the same.
                FALSE
            } else if HOT && C & (COUNT | STEP) == 0 && C & FUEL != FUEL_EACH {
                return COLD;
            } else {
                boolean(strict_eq_slow(vm, x, y))
            };
            next!(1)
        }
        O_TYPE_OF => {
            let v = r!(b!());
            let i = if is_num(v) {
                2
            } else if is_obj(v) {
                6 + (kind_of(ptr(v)).wrapping_sub(K_FUN) > 2) as usize
            } else if is_str(v) {
                let k = kind_of(ptr(v));
                3 + (k != K_STR) as usize + (k == K_BIG) as usize
            } else if v == UNDEF {
                0
            } else if v == NULL {
                7
            } else {
                1
            };
            r!(a!()) = (*vm).typeof_names[i];
            next!(1)
        }
        O_TO_NUMERIC => {
            let v = r!(b!());
            if is_num(v) {
                r!(a!()) = v;
                next!(1)
            }
            slow!()
        }
        O_JUMP => {
            jump!();
            charge!((w >> 16) & 0xffff);
            GO
        }
        O_JUMP_IF_FALSE | O_JUMP_IF_TRUE => {
            let t = truthy!(r!(a!()));
            let k = *(*pc).add(1);
            if t == (op == O_JUMP_IF_TRUE) {
                jump!();
                charge!(k as u32);
            } else {
                *pc = (*pc).add(2);
                charge!(k >> 32);
            }
            GO
        }
        O_CHECK_FUEL => {
            if C & FUEL == FUEL_CHECKS {
                *fuel -= 1;
                if *fuel < 0 {
                    (*vm).pc = *pc;
                    (*vm).status = Status::Fuel;
                    return STOP;
                }
            }
            next!(1)
        }
        O_PUSH_TRY | O_POP_TRY | X_NOP => next!(1),
        X_FUEL => {
            if C & FUEL == FUEL_EACH && C & STEP == 0 {
                *fuel += 1;
            }
            *pc = (*pc).add(1);
            charge!(w >> 32);
            GO
        }
        O_LOAD_GLOBAL => {
            r!(a!()) = *(*vm).globals.add(imm!() as usize);
            next!(1)
        }
        O_STORE_GLOBAL => {
            *(*vm).globals.add(imm!() as usize) = r!(a!());
            next!(1)
        }
        O_CHECK_BINDING => {
            if r!(a!()) == *(*vm).globals.add(imm!() as usize) {
                slow!()
            }
            next!(2)
        }
        O_CORE_GLOBAL => {
            r!(a!()) = *(*pc).add(1);
            next!(2)
        }
        O_LOAD_UPVALUE => {
            r!(a!()) = *ptr((**fp).closure).add(FUN_UPVALUES + imm!() as usize);
            next!(1)
        }
        O_LOAD_CLOSURE => {
            r!(a!()) = (**fp).closure;
            next!(1)
        }
        O_IS_OBJECT => {
            r!(a!()) = boolean(is_obj(r!(b!())));
            next!(1)
        }
        O_NEW_CELL => {
            let p = bump!(2);
            *p = header(0, K_CELL, 0, 0);
            *p.add(1) = r!(b!());
            r!(a!()) = obj(p);
            next!(1)
        }
        O_LOAD_CELL => {
            r!(a!()) = *ptr(r!(b!())).add(1);
            next!(1)
        }
        O_STORE_CELL => {
            *ptr(r!(a!())).add(1) = r!(b!());
            next!(1)
        }
        O_NEW_OBJECT => {
            // The second word is the record's header; its capacity gives
            // the record's size, and is zero until the shape is made.
            let h = *(*pc).add(1);
            if h >> 48 == 0 {
                slow!()
            }
            if h >> 48 > INLINE_RECORD as u64 {
                slow!()
            }
            let n = 2 + (h >> 48) as usize;
            let p = bump!(n);
            *p = h;
            for i in 1..n {
                *p.add(i) = UNDEF;
            }
            r!(a!()) = obj(p);
            next!(2)
        }
        O_NEW_ARRAY => {
            let p = bump!(4);
            *p = header((*vm).array_shape, K_ARR, 0, 0);
            *p.add(1) = UNDEF;
            *p.add(2) = UNDEF;
            *p.add(3) = 0;
            r!(a!()) = obj(p);
            next!(1)
        }
        O_ARRAY_PUSH => {
            let arr = r!(a!());
            let p = ptr(arr);
            let e = *p.add(2);
            let len = *p.add(3) as usize;
            if e != UNDEF && len < *ptr(e).add(1) as usize {
                *ptr(e).add(2 + len) = r!(b!());
                *p.add(3) = (len + 1) as u64;
                next!(1)
            }
            // The push that makes an array's slots or doubles a short
            // array's: the room is charged and checked as the slow path
            // charges and checks it.
            const SHORT: usize = 32;
            let cap = if e == UNDEF {
                0
            } else {
                *ptr(e).add(1) as usize
            };
            let room = 8 + 2 * len;
            let total = (*vm).work_carry + room as u64;
            let units = (total / PER_UNIT) as i64;
            if is_obj(arr)
                && kind_of(p) == K_ARR
                && len == cap
                && len <= SHORT
                && *fuel >= units
                && (C & MEM == 0 || (*vm).top.add(room) <= (*vm).limit)
            {
                (*vm).work_carry = total % PER_UNIT;
                *fuel -= units;
                let wide = (cap * 2).max(4);
                let n = (*vm).top;
                (*vm).top = n.add(2 + wide);
                if C & COUNT != 0 {
                    (*vm).allocations += 1;
                }
                *n = header(0, K_SLOTS, 0, 0);
                *n.add(1) = wide as u64;
                let mut i = 0;
                while i < len {
                    *n.add(2 + i) = *ptr(e).add(2 + i);
                    i += 1;
                }
                *n.add(2 + len) = r!(b!());
                i = len + 1;
                while i < wide {
                    *n.add(2 + i) = UNDEF;
                    i += 1;
                }
                *p.add(2) = obj(n);
                *p.add(3) = (len + 1) as u64;
                next!(1)
            }
            slow!()
        }
        O_ARRAY_LEN => {
            r!(a!()) = int(*ptr(r!(b!())).add(3) as i32);
            next!(1)
        }
        O_HAS_PROPERTY => {
            // `key in record` where a computed read has noted the key's
            // data slot for the record's shape, its own or a prototype's.
            let w1 = *(*pc).add(1);
            let (k, o) = (r!(w1 as u32 as usize), r!((w1 >> 32) as usize));
            if is_obj(o) && is_str(k) {
                let (named, h) = (*ptr(k) as u32, *ptr(o));
                if named != 0 && (h >> 32) as u16 & (0xff | (F_CLASS as u16) << 8) == K_OBJ as u16 {
                    let (shape, key) = (h as u32, (named - 1) | KEYED);
                    let e = *(*vm).probes.as_ptr().add(probe(shape, key));
                    let f = *(*vm).far.as_ptr().add(far(shape, key));
                    if (e[0] == shape && e[1] == key)
                        || (f[0] == shape as u64 | (key as u64) << 32 && f[2] == (*vm).epoch as u64)
                    {
                        r!(a!()) = TRUE;
                        next!(3)
                    }
                }
            }
            slow!()
        }
        O_INSTANCE_OF => {
            // A function noted to answer by the realm's own walk: the walk
            // to its `prototype`, charged a prototype at a time as the slow
            // path charges it.
            let w1 = *(*pc).add(1);
            let (v, class) = (r!(w1 as u32 as usize), r!((w1 >> 32) as usize));
            if is_obj(class) {
                let cp = ptr(class);
                let ch = *cp;
                let m = *(*vm).instances.as_ptr().add(ch as u32 as usize % INSTANCES);
                if m[0] == ch as u32 && m[1] == (*vm).epoch && (ch >> 32) as u8 == K_FUN {
                    if !is_obj(v) {
                        r!(a!()) = FALSE;
                        next!(3)
                    }
                    let vh = *ptr(v);
                    if (vh >> 32) as u16 & (0xff | (F_CLASS as u16) << 8)
                        != (K_OBJ as u16 | (F_CLASS as u16) << 8)
                    {
                        let code = m[2] as i32;
                        let proto = if code >= 0 {
                            *cp.add(code as usize)
                        } else {
                            *ptr(*cp.add(1)).add(2 + !code as usize)
                        };
                        let shapes = (*vm).shapes.as_ptr();
                        let mut o = (*shapes.add(vh as u32 as usize)).proto;
                        let (mut depth, mut found) = (0u64, false);
                        while is_obj(o) && depth < WALK_FREE as u64 {
                            depth += 1;
                            if o == proto {
                                found = true;
                                break;
                            }
                            o = (*shapes.add(*ptr(o) as u32 as usize)).proto;
                        }
                        let total = (*vm).work_carry + depth;
                        let units = (total / PER_UNIT) as i64;
                        if (found || !is_obj(o)) && *fuel >= units {
                            (*vm).work_carry = total % PER_UNIT;
                            *fuel -= units;
                            r!(a!()) = boolean(found);
                            next!(3)
                        }
                    }
                }
            }
            slow!()
        }
        O_ARGUMENT_COUNT => {
            r!(a!()) = int(((**fp).argc as i32 - 1).max(0));
            next!(1)
        }
        O_LAZY_ARRAY_LEN => {
            let v = r!(b!());
            if v == UNDEF {
                r!(a!()) = int(0);
                next!(1)
            }
            if is_obj(v) && kind_of(ptr(v)) == K_ARR {
                r!(a!()) = int(*ptr(v).add(3) as i32);
                next!(1)
            }
            slow!()
        }
        O_ENSURE_ARRAY => {
            // An array not yet made is made here, after the unit and the
            // room the slow path charges and checks for it.
            const ROOM: usize = 16;
            if r!(a!()) != UNDEF {
                next!(1)
            }
            if *fuel >= 1 && (C & MEM == 0 || (*vm).top.add(ROOM) <= (*vm).limit) {
                *fuel -= 1;
                let p = (*vm).top;
                (*vm).top = p.add(4);
                if C & COUNT != 0 {
                    (*vm).allocations += 1;
                }
                *p = header((*vm).array_shape, K_ARR, 0, 0);
                *p.add(1) = UNDEF;
                *p.add(2) = UNDEF;
                *p.add(3) = 0;
                r!(a!()) = obj(p);
                next!(1)
            }
            slow!()
        }
        O_GET_ELEM => {
            let (o, k) = (r!(b!()), r!(c!()));
            if is_obj(o) && is_int(k) {
                let p = ptr(o);
                if kind_of(p) == K_ARR && (k as u32 as u64) < *p.add(3) {
                    let v = *ptr(*p.add(2)).add(2 + k as u32 as usize);
                    if v != HOLE {
                        r!(a!()) = v;
                        next!(1)
                    }
                }
            }
            if is_obj(o) && is_str(k) {
                // A plain record read by a key that names its atom: the
                // slot the slow path found for this shape and key.
                let (p, named) = (ptr(o), *ptr(k) as u32);
                let h = *p;
                if named != 0 && (h >> 32) as u16 & (0xff | (F_CLASS as u16) << 8) == K_OBJ as u16 {
                    let (shape, key) = (h as u32, (named - 1) | KEYED);
                    let e = *(*vm).probes.as_ptr().add(probe(shape, key));
                    if e[0] == shape && e[1] == key {
                        let off = e[2] as i32;
                        r!(a!()) = if off >= 0 {
                            *p.add(off as usize)
                        } else {
                            *ptr(*p.add(1)).add(2 + !off as usize)
                        };
                        next!(1)
                    }
                    // Or the prototype's slot noted for them, while no
                    // prototype has changed and nothing has moved.
                    let f = *(*vm).far.as_ptr().add(far(shape, key));
                    if f[0] == shape as u64 | (key as u64) << 32 && f[2] == (*vm).epoch as u64 {
                        r!(a!()) = *(f[1] as *const V);
                        next!(1)
                    }
                }
            }
            slow!()
        }
        O_SET_ELEM => {
            let (o, k) = (r!(a!()), r!(b!()));
            if is_obj(o) && is_int(k) {
                let p = ptr(o);
                if kind_of(p) == K_ARR && (k as u32 as u64) < *p.add(3) {
                    *ptr(*p.add(2)).add(2 + k as u32 as usize) = r!(c!());
                    next!(1)
                }
            }
            if is_obj(o) && is_str(k) {
                // A plain record stored to by a key that names its atom: the
                // own writable slot the slow path found for this shape and
                // key, or the inline slot and next shape of the property it
                // added, charged the prototypes it walked.
                let (p, named) = (ptr(o), *ptr(k) as u32);
                let h = *p;
                if named != 0 && (h >> 32) as u16 & (0xff | (F_CLASS as u16) << 8) == K_OBJ as u16 {
                    let (shape, atom) = (h as u32, named - 1);
                    let key = atom | KEYED | STORES;
                    let e = *(*vm).probes.as_ptr().add(probe(shape, key));
                    if e[0] == shape && e[1] == key {
                        let off = e[2] as i32;
                        if off >= 0 {
                            *p.add(off as usize) = r!(c!());
                        } else {
                            *ptr(*p.add(1)).add(2 + !off as usize) = r!(c!());
                        }
                        next!(1)
                    }
                    let n = *(*vm).adds.as_ptr().add(far(shape, atom));
                    let total = (*vm).work_carry + n[5] as u64;
                    let units = (total / PER_UNIT) as i64;
                    if n[0] == shape
                        && n[1] == atom
                        && n[3] == (*vm).epoch
                        && (h >> 32) as u16 == K_OBJ as u16
                        && *fuel >= units
                    {
                        (*vm).work_carry = total % PER_UNIT;
                        *fuel -= units;
                        *p.add(n[4] as usize) = r!(c!());
                        *p = (h & !0xffff_ffff) | n[2] as u64;
                        next!(1)
                    }
                }
            }
            slow!()
        }
        X_GET_OWN => {
            let o = r!(b!());
            if is_obj(o) {
                let p = ptr(o);
                if *p as u32 == (*(*pc).add(1) >> 32) as u32 {
                    let off = *(*pc).add(2) as i32;
                    r!(a!()) = if off >= 0 {
                        *p.add(off as usize)
                    } else {
                        *ptr(*p.add(1)).add(2 + !off as usize)
                    };
                    if C & COUNT != 0 {
                        (*vm).read_hits += 1;
                    }
                    next!(4)
                }
            }
            slow!()
        }
        X_GET_TWO => {
            let o = r!(b!());
            if is_obj(o) {
                let p = ptr(o);
                let shape = *p as u32;
                let (w1, w2, w3) = (*(*pc).add(1), *(*pc).add(2), *(*pc).add(3));
                let off = if shape == (w1 >> 32) as u32 {
                    w2 as i32
                } else if shape == (w2 >> 32) as u32 {
                    w3 as i32
                } else {
                    slow!()
                };
                r!(a!()) = if off > 0 {
                    *p.add(off as usize)
                } else if off < 0 {
                    *ptr(*p.add(1)).add(2 + !off as usize)
                } else if (w3 >> 32) as u32 == (*vm).epoch {
                    UNDEF
                } else {
                    slow!()
                };
                if C & COUNT != 0 {
                    (*vm).read_hits += 1;
                }
                next!(4)
            }
            slow!()
        }
        X_GET_MANY => {
            let o = r!(b!());
            if is_obj(o) {
                let p = ptr(o);
                let shape = *p as u32;
                let atom = *(*pc).add(1) as u32;
                let e = *(*vm).probes.as_ptr().add(probe(shape, atom));
                if e[0] == shape && e[1] == atom {
                    let off = e[2] as i32;
                    r!(a!()) = if off > 0 {
                        *p.add(off as usize)
                    } else if off < 0 {
                        *ptr(*p.add(1)).add(2 + !off as usize)
                    } else if e[3] == (*vm).epoch {
                        UNDEF
                    } else {
                        slow!()
                    };
                    if C & COUNT != 0 {
                        (*vm).read_hits += 1;
                    }
                    next!(4)
                }
            }
            slow!()
        }
        X_SET_MANY => {
            let o = r!(a!());
            if is_obj(o) {
                let p = ptr(o);
                let shape = *p as u32;
                let atom = *(*pc).add(1) as u32 | STORES;
                let e = *(*vm).probes.as_ptr().add(probe(shape, atom));
                if e[0] == shape && e[1] == atom {
                    let off = e[2] as i32;
                    if off >= 0 {
                        *p.add(off as usize) = r!(b!());
                    } else {
                        *ptr(*p.add(1)).add(2 + !off as usize) = r!(b!());
                    }
                    next!(4)
                }
            }
            slow!()
        }
        X_GET_PROTO => {
            let o = r!(b!());
            if is_obj(o)
                && *ptr(o) as u32 == (*(*pc).add(1) >> 32) as u32
                && (*(*pc).add(2) >> 32) as u32 == (*vm).epoch
            {
                r!(a!()) = *(*(*pc).add(3) as *const V);
                if C & COUNT != 0 {
                    (*vm).read_hits += 1;
                }
                next!(4)
            }
            slow!()
        }
        X_GET_LEN => {
            let o = r!(b!());
            if is_obj(o) && kind_of(ptr(o)) == K_ARR {
                r!(a!()) = int(*ptr(o).add(3) as i32);
                if C & COUNT != 0 {
                    (*vm).read_hits += 1;
                }
                next!(4)
            }
            // A text of ASCII bytes has as many code units as bytes.
            if is_str(o) && kind_of(ptr(o)) == K_STR && ascii(o) {
                r!(a!()) = int(*ptr(o).add(1) as i32);
                if C & COUNT != 0 {
                    (*vm).read_hits += 1;
                }
                next!(4)
            }
            slow!()
        }
        X_SET_OWN => {
            let o = r!(a!());
            if is_obj(o) {
                let p = ptr(o);
                if *p as u32 == (*(*pc).add(1) >> 32) as u32 {
                    let off = *(*pc).add(2) as i32;
                    if off >= 0 {
                        *p.add(off as usize) = r!(b!());
                    } else {
                        *ptr(*p.add(1)).add(2 + !off as usize) = r!(b!());
                    }
                    next!(4)
                }
            }
            slow!()
        }
        X_SET_ADD => {
            // A new property in an inline slot: the cached shape, with no
            // setter above it since the epoch, becomes the next shape.
            let o = r!(a!());
            if is_obj(o) {
                let p = ptr(o);
                let h = *p;
                let w2 = *(*pc).add(2);
                if h as u32 == (*(*pc).add(1) >> 32) as u32
                    && (w2 >> 32) as u32 == (*vm).epoch
                    && h & ((F_PROTO | F_NOEXT) << 40) == 0
                {
                    *p.add(w2 as u32 as usize) = r!(b!());
                    *p = (h & !0xffff_ffff) | *(*pc).add(3);
                    next!(4)
                }
            }
            slow!()
        }
        O_CALL_METHOD => {
            let f = r!(b!());
            let w1 = *(*pc).add(1);
            // A function, not a class constructor (whose call throws on
            // the slow path): kind and flag in one compare.
            if is_obj(f)
                && w1 & (1 << 31) == 0
                && (*ptr(f) >> 32) as u16 & (0xff | (F_CLASS as u16) << 8) == K_FUN as u16
            {
                // A closure called with a receiver and arguments that are no
                // window (the callee's register lies between them, as in
                // every `o.m()`): they are copied above the caller's
                // registers and the frame the slow path's call would push is
                // pushed here, after the same checks.
                let body = *ptr(f).add(FUN_BODY) as *const Body;
                let own = *ptr((**fp).closure).add(FUN_BODY) as *const Body;
                let count = ((w1 >> 16) & 0x7fff) as usize;
                let n = (*body).nregs as usize;
                let base = (*regs).add((*own).nregs as usize);
                if !(*body).keep_args
                    && !(*own).keep_args
                    && (C & MEM == 0 || base.add(n + count + 1) <= (*vm).stack_limit)
                    && *fp < (*vm).frames_limit
                {
                    let from = (*regs).add(w1 as u16 as usize);
                    *base = r!(c!());
                    let mut i = 0;
                    while i < count {
                        *base.add(1 + i) = *from.add(i);
                        i += 1;
                    }
                    let fill = if C & CLEAR != 0 {
                        n
                    } else {
                        (*body).fill as usize
                    };
                    let mut i = count + 1;
                    while i < fill {
                        *base.add(i) = UNDEF;
                        i += 1;
                    }
                    let frame = (*fp).add(1);
                    *frame = Frame {
                        ret_pc: (*pc).add(2),
                        regs: *regs,
                        dst: (*regs).add(a!()),
                        closure: f,
                        argc: (count + 1) as u64,
                    };
                    *fp = frame;
                    *regs = base;
                    *pc = (*body).code;
                    charge!((*body).entry_cost);
                    return GO;
                }
            } else if is_obj(f) {
                let p = ptr(f);
                if (*p >> 32) as u16 & (0xff | (F_CLASS as u16) << 8) == K_FUN as u16 {
                    let body = *p.add(FUN_BODY) as *const Body;
                    let argc = 1 + ((w1 >> 16) & 0x7fff) as usize;
                    let window = (*regs).add(c!());
                    let n = (*body).nregs as usize;
                    let fill = if C & CLEAR != 0 {
                        n
                    } else {
                        (*body).fill as usize
                    };
                    if !(*body).keep_args
                        && (C & MEM == 0
                            || (window.add(n) <= (*vm).stack_limit && *fp < (*vm).frames_limit))
                    {
                        let mut i = argc;
                        while i < fill {
                            *window.add(i) = UNDEF;
                            i += 1;
                        }
                        let frame = (*fp).add(1);
                        *frame = Frame {
                            ret_pc: (*pc).add(2),
                            regs: *regs,
                            dst: (*regs).add(a!()),
                            closure: f,
                            argc: argc as u64,
                        };
                        *fp = frame;
                        *regs = window;
                        *pc = (*body).code;
                        charge!((*body).entry_cost);
                        return GO;
                    }
                }
            }
            slow!()
        }
        O_CONSTRUCT => {
            // `new f(...)` where the function is its own new target, has
            // constructed before (its own properties and its instances'
            // shape are made) and holds no field initializer: the instance
            // and the two frames the slow path's construction pushes, after
            // its checks and its charge for the room it reserves.
            const ROOM: usize = 64;
            const FLAGS: u16 = 0xff | ((F_CTOR | F_OWN | F_DERIVED) as u16) << 8;
            const PLAIN: u16 = K_FUN as u16 | ((F_CTOR | F_OWN) as u16) << 8;
            let t = r!(b!());
            if t == r!(c!()) && is_obj(t) {
                let p = ptr(t);
                let h = *p;
                let made = *p.add(FUN_INSTANCES);
                if (h >> 32) as u16 & FLAGS == PLAIN
                    && made != UNDEF
                    && (*(*vm).shapes.as_ptr().add(h as u32 as usize)).fieldless
                {
                    let w1 = *(*pc).add(1);
                    let body = *p.add(FUN_BODY) as *const Body;
                    let own = *ptr((**fp).closure).add(FUN_BODY) as *const Body;
                    let shape = as_int(made) as u32;
                    let cap = (*(*vm).shapes.as_ptr().add(shape as usize)).cap as usize;
                    let units = (ROOM as u64 / PER_UNIT) as i64;
                    if !(*body).keep_args
                        && !(*own).keep_args
                        && (*fp).add(2) <= (*vm).frames_limit
                        && *fuel >= units
                        && (C & MEM == 0 || (*vm).top.add(ROOM) <= (*vm).limit)
                    {
                        *fuel -= units;
                        let o = (*vm).top;
                        (*vm).top = o.add(2 + cap);
                        if C & COUNT != 0 {
                            (*vm).allocations += 1;
                        }
                        *o = header(shape, K_OBJ, 0, cap);
                        let mut i = 1;
                        while i < 2 + cap {
                            *o.add(i) = UNDEF;
                            i += 1;
                        }
                        let this = obj(o);
                        if body == (*vm).empty_body {
                            // No constructor to run: the instance is the answer.
                            r!(a!()) = this;
                            *pc = (*pc).add(2);
                            charge!(w1 >> 32);
                            return GO;
                        }
                        let count = ((w1 >> 16) & 0x7fff) as usize;
                        let from = (*regs).add(w1 as u16 as usize);
                        let base = (*regs).add((*own).nregs as usize);
                        *base = this;
                        let mut i = 0;
                        while i < count {
                            *base.add(1 + i) = *from.add(i);
                            i += 1;
                        }
                        let fill = if C & CLEAR != 0 {
                            (*body).nregs as usize
                        } else {
                            (*body).fill as usize
                        };
                        let mut i = count + 1;
                        while i < fill {
                            *base.add(i) = UNDEF;
                            i += 1;
                        }
                        // The caller's record holds the instance for the
                        // constructor's return, which lands in its last word.
                        let record = (*fp).add(1);
                        *record = Frame {
                            ret_pc: (*pc).add(2),
                            regs: *regs,
                            dst: (*regs).add(a!()),
                            closure: this,
                            argc: UNDEF,
                        };
                        let frame = record.add(1);
                        *frame = Frame {
                            ret_pc: (*vm).ctor_fix,
                            regs: *regs,
                            dst: std::ptr::addr_of_mut!((*record).argc),
                            closure: t,
                            argc: (count + 1) as u64,
                        };
                        *fp = frame;
                        *regs = base;
                        *pc = (*body).code;
                        charge!((*body).entry_cost);
                        return GO;
                    }
                }
            }
            slow!()
        }
        O_NEW_CLOSURE | O_NEW_FUNCTION => {
            // A closure over the window's values (and, for a function made
            // with its name and source, those two after them), once the
            // slow path has made the first: its room is charged and
            // checked as the slow path charges and checks it.
            let named = op == O_NEW_FUNCTION;
            let n = c!();
            let captured = if named { n - 2 } else { n };
            let shape = (*vm).function_shape;
            let total = (*vm).work_carry + (8 + n) as u64;
            let units = (total / PER_UNIT) as i64;
            if shape != u32::MAX
                && *fuel >= units
                && (C & MEM == 0 || (*vm).top.add(8 + n) <= (*vm).limit)
            {
                (*vm).work_carry = total % PER_UNIT;
                *fuel -= units;
                let body = *(*pc).add(1) as *mut Body;
                let info = if named { *(*pc).add(2) } else { 0 };
                let p = (*vm).top;
                (*vm).top = p.add(FUN_UPVALUES + captured);
                if C & COUNT != 0 {
                    (*vm).allocations += 1;
                }
                let flags = if info & 1 != 0 { F_CTOR } else { 0 };
                *p = header(shape, K_FUN, flags, captured);
                *p.add(1) = UNDEF;
                *p.add(FUN_BODY) = body as u64;
                *p.add(FUN_NAME) = UNDEF;
                *p.add(FUN_INFO) = int(info as i32);
                *p.add(FUN_INSTANCES) = UNDEF;
                let from = (*regs).add(b!());
                let mut i = 0;
                while i < captured {
                    *p.add(FUN_UPVALUES + i) = *from.add(i);
                    i += 1;
                }
                if named {
                    *p.add(FUN_NAME) = *from.add(captured);
                    // SAFETY: the body is the realm's own and nothing else
                    // holds a reference into it while the instruction runs.
                    (*body).source = *from.add(captured + 1);
                }
                r!(a!()) = obj(p);
                next!(if named { 3 } else { 2 })
            }
            slow!()
        }
        O_RETURN => {
            let v = r!(a!());
            let f = **fp;
            *f.dst = v;
            *pc = f.ret_pc;
            *regs = f.regs;
            *fp = (*fp).sub(1);
            charge!(*f.ret_pc.sub(1) >> 32);
            GO
        }
        X_GEN_FIX => {
            if C & FUEL == FUEL_EACH && C & STEP == 0 {
                *fuel += 1;
            }
            slow!()
        }
        X_CTOR_FIX => {
            // A constructor has returned into its caller's record: an
            // object answer stands, any other gives the new instance.
            if C & FUEL == FUEL_EACH && C & STEP == 0 {
                *fuel += 1;
            }
            let f = **fp;
            let v = f.argc;
            *f.dst = if is_obj(v) { v } else { f.closure };
            *pc = f.ret_pc;
            *regs = f.regs;
            *fp = (*fp).sub(1);
            charge!(*f.ret_pc.sub(1) >> 32);
            GO
        }
        X_HALT => {
            if C & FUEL == FUEL_EACH && C & STEP == 0 {
                *fuel += 1;
            }
            (*vm).regs = *regs;
            (*vm).fp = *fp;
            (*vm).fuel = *fuel;
            (*vm).status = Status::Done;
            STOP
        }
        _ => slow!(),
    }
}

/// The loop form: one `match` in a loop, the state in locals.
pub unsafe fn run_loop<const C: u32>(vm: *mut Vm, start: *mut u64) {
    let mut pc = start;
    let mut regs = (*vm).regs;
    let mut fp = (*vm).fp;
    let mut fuel = (*vm).fuel;
    loop {
        let op = *pc as u16;
        match step::<C, false>(op, &mut pc, &mut regs, &mut fp, vm, &mut fuel) {
            GO => {}
            SLOW => {
                (*vm).regs = regs;
                (*vm).fp = fp;
                (*vm).fuel = fuel;
                pc = again::<C>(vm, pc, crate::slow::slow(vm, pc));
                regs = (*vm).regs;
                fp = (*vm).fp;
                fuel = (*vm).fuel;
                if pc.is_null() {
                    return;
                }
            }
            _ => break,
        }
    }
    if C & FUEL != 0 && (*vm).status == Status::Fuel {
        (*vm).regs = regs;
        (*vm).fp = fp;
        (*vm).fuel = fuel;
    }
}

/// An instruction the slow path asks to be run again, having made room or
/// a shape for it, is charged once: the unit it paid is given back.
#[inline(always)]
unsafe fn again<const C: u32>(vm: *mut Vm, was: *mut u64, now: *mut u64) -> *mut u64 {
    if now == was {
        if C & COUNT != 0 {
            (*vm).count -= 1;
        }
        if C & STEP != 0 {
            let at = was.offset_from((*vm).code.as_ptr()) as usize;
            (*vm).fuel += *(*vm).cost.as_ptr().add(at) as i64;
        } else if C & FUEL == FUEL_EACH {
            (*vm).fuel += 1;
        }
    }
    now
}

pub type Handler = unsafe fn(*mut u64, *mut V, *mut Frame, *mut Vm, i64);

/// The table form: each instruction is a function that runs its step and
/// ends by calling the next instruction's function, which the compiler
/// makes a jump when the call is in tail position with the same signature.
/// The slow path is such a call too, so a handler saves no register.
pub unsafe fn threaded<const C: u32, const O: u16>(
    pc: *mut u64,
    regs: *mut V,
    fp: *mut Frame,
    vm: *mut Vm,
    fuel: i64,
) {
    let (mut pc, mut regs, mut fp, mut fuel) = (pc, regs, fp, fuel);
    match step::<C, true>(O, &mut pc, &mut regs, &mut fp, vm, &mut fuel) {
        GO => {
            let next = *Table::<C>::TABLE.as_ptr().add(*pc as u16 as usize);
            next(pc, regs, fp, vm, fuel)
        }
        SLOW => leave::<C>(pc, regs, fp, vm, fuel),
        COLD => {
            if Calls::<O>::SOME {
                cold::<C, O>(pc, regs, fp, vm, fuel)
            }
        }
        _ => {
            if C & FUEL != 0 && (*vm).status == Status::Fuel {
                (*vm).regs = regs;
                (*vm).fp = fp;
                (*vm).fuel = fuel;
            }
        }
    }
}

/// The instructions whose step can need a call that returns to it: the
/// truth of a value that is no boolean, and the equality of two values
/// their bits do not settle.
struct Calls<const O: u16>;
impl<const O: u16> Calls<O> {
    const SOME: bool =
        O == op!(Not) || O == op!(StrictEq) || O == op!(JumpIfFalse) || O == op!(JumpIfTrue);
}

/// An instruction the hot handler gave up before changing anything, run
/// from its start with the calls it needs. Only this handler keeps a frame.
#[inline(never)]
unsafe fn cold<const C: u32, const O: u16>(
    pc: *mut u64,
    regs: *mut V,
    fp: *mut Frame,
    vm: *mut Vm,
    fuel: i64,
) {
    let (mut pc, mut regs, mut fp, mut fuel) = (pc, regs, fp, fuel);
    match step::<C, false>(O, &mut pc, &mut regs, &mut fp, vm, &mut fuel) {
        GO => {
            let next = *Table::<C>::TABLE.as_ptr().add(*pc as u16 as usize);
            next(pc, regs, fp, vm, fuel)
        }
        SLOW => leave::<C>(pc, regs, fp, vm, fuel),
        _ => {
            if C & FUEL != 0 && (*vm).status == Status::Fuel {
                (*vm).regs = regs;
                (*vm).fp = fp;
                (*vm).fuel = fuel;
            }
        }
    }
}

#[inline(never)]
unsafe fn leave<const C: u32>(pc: *mut u64, regs: *mut V, fp: *mut Frame, vm: *mut Vm, fuel: i64) {
    (*vm).regs = regs;
    (*vm).fp = fp;
    (*vm).fuel = fuel;
    let pc = again::<C>(vm, pc, crate::slow::slow(vm, pc));
    if pc.is_null() {
        return;
    }
    let next = *Table::<C>::TABLE.as_ptr().add(*pc as u16 as usize);
    next(pc, (*vm).regs, (*vm).fp, vm, (*vm).fuel)
}

pub struct Table<const C: u32>;
macro_rules! table {
    ($($n:literal)*) => {
        impl<const C: u32> Table<C> {
            pub const TABLE: [Handler; OPS] = [$(threaded::<C, $n>),*];
        }
    };
}
table!(0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29
    30 31 32 33 34 35 36 37 38 39 40 41 42 43 44 45 46 47 48 49 50 51 52 53 54 55 56 57 58 59
    60 61 62 63 64 65 66 67 68 69 70 71 72 73 74 75 76 77 78 79 80 81 82 83 84 85 86 87 88 89
    90 91 92 93 94 95 96 97 98 99 100 101 102 103 104 105 106 107 108 109 110 111 112 113 114
    115 116 117 118 119 120 121 122 123 124 125 126 127 128 129 130 131 132 133 134 135 136
    137 138 139 140 141 142 143 144 145 146 147 148 149 150 151 152 153 154 155 156 157 158
    159 160 161 162 163 164 165 166 167 168 169 170 171 172 173 174 175 176 177 178 179 180
    181 182 183 184 185 186 187 188 189 190 191 192 193 194 195 196 197 198 199 200 201 202
    203 204 205 206 207 208 209 210 211 212);

pub unsafe fn run_threaded<const C: u32>(vm: *mut Vm, start: *mut u64) {
    let first = Table::<C>::TABLE[*start as u16 as usize];
    first(start, (*vm).regs, (*vm).fp, vm, (*vm).fuel)
}
