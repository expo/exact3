#![deny(unsafe_code)]
//! Straight-line instruction stepping and metered one-word tests (`typeof`,
//! short-string `===`) for the confined raw interpreter. No `unsafe` appears
//! in this module.

use super::{
    dispatch::{as_bool, as_number, fetch_const, fetch_global, is_object, store_global, RegAccess},
    inline::inline_constant,
    ops::{self, RawValue},
};
use crate::{
    dispatch::{self, Word},
    heap::Heap,
    verify::{Body, Instruction, Literal},
    work, HandleKind as K, JsValue as V,
};
use exact_js_vm_api::bytecode::Op;

#[inline(always)]
fn read_record_word<const OBJECT: bool>(heap: &Heap, v: V, kind: K, idx: usize) -> Option<V> {
    if OBJECT {
        let id = v.handle_id(kind)?;
        let bytes = ops::entry_bytes_unchecked(heap, id);
        Some(ops::word_read_unchecked(bytes, idx))
    } else {
        dispatch::record_word(heap, v, kind, idx)
    }
}

#[inline(always)]
pub(super) fn unpack_word<const FETCH: bool>(body: &Body, word: Word) -> Instruction {
    if FETCH {
        let scalar = match word.reduction_index() {
            Some(index) => ops::table_get(&body.reductions, index).original,
            None => word,
        };
        if scalar.opcode() == dispatch::WIDE {
            return *ops::table_get(&body.wide, (scalar.0 >> 8) as usize);
        }
        scalar.unpack(&body.wide)
    } else {
        body.unpack(word)
    }
}

pub(super) enum Step {
    Next,
    Jump(u32),
    Cold,
}

// The unoptimized step has large temporaries. Keep them off the dispatcher's
// stack when a runtime call can reenter it.
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn step<const FETCH: bool, const VALUE: bool, const OBJECT: bool, R: RegAccess>(
    word: Word,
    regs: &mut R,
    globals: &mut [V],
    heap: &Heap,
    closure: V,
    constants: &[Literal],
) -> Step {
    use dispatch::*;
    let a = word.a();
    let b = word.b();
    let opcode = word.opcode();
    macro_rules! numeric {
        ($op:ident) => {{
            let (Some(x), Some(y)) = (
                as_number::<VALUE>(regs.get(b)),
                as_number::<VALUE>(regs.get(word.c())),
            ) else {
                return Step::Cold;
            };
            number_binary(Op::$op, x, y)
        }};
    }
    let v = match opcode {
        LOAD_INT => V::int(word.imm() as i32),
        LOAD_UNDEF => V::UNDEFINED,
        LOAD_NULL => V::NULL,
        LOAD_BOOL => V::bool(b != 0),
        LOAD_GLOBAL => fetch_global::<FETCH>(globals, word.imm() as usize),
        LOAD_CONST => {
            let Literal::Word(lit) = *fetch_const::<FETCH>(constants, word.imm() as usize) else {
                return Step::Cold;
            };
            lit
        }
        STORE_GLOBAL => {
            let global = word.imm() as usize;
            if (2..=4).contains(&global) {
                return Step::Cold;
            }
            store_global::<FETCH>(globals, global, regs.get(a));
            return Step::Next;
        }
        LOAD_UPVALUE => {
            let Some(v) = read_record_word::<OBJECT>(heap, closure, K::Closure, 1 + b) else {
                return Step::Cold;
            };
            v
        }
        LOAD_CELL => {
            let Some(v) = read_record_word::<OBJECT>(heap, regs.get(b), K::Cell, 0) else {
                return Step::Cold;
            };
            v
        }
        MOVE => regs.get(b),
        CHECK_BINDING => {
            return if regs.get(a) != fetch_global::<FETCH>(globals, b) {
                Step::Next
            } else {
                Step::Cold
            };
        }
        CHECK_FUEL => return Step::Next,
        JUMP => return Step::Jump(word.imm()),
        JUMP_IF_FALSE | JUMP_IF_TRUE => {
            let Some(test) = as_bool::<VALUE>(regs.get(a)) else {
                return Step::Cold;
            };
            return if test == (opcode == JUMP_IF_TRUE) {
                Step::Jump(word.imm())
            } else {
                Step::Next
            };
        }
        TO_NUMBER | TO_NUMERIC => {
            let Some(n) = as_number::<VALUE>(regs.get(b)) else {
                return Step::Cold;
            };
            V::number(n)
        }
        NOT => {
            let Some(test) = super::dispatch::truthy::<VALUE>(regs.get(b)) else {
                return Step::Cold;
            };
            V::bool(!test)
        }
        STRICT_EQ => {
            let Some(eq) =
                super::dispatch::strictly_equal::<VALUE>(regs.get(b), regs.get(word.c()))
            else {
                return Step::Cold;
            };
            V::bool(eq)
        }
        IS_OBJECT => V::bool(is_object::<VALUE>(regs.get(b))),
        ADD | INCREMENT => numeric!(Add),
        SUB | DECREMENT => numeric!(Sub),
        MUL => numeric!(Mul),
        DIV => numeric!(Div),
        MOD => numeric!(Mod),
        LT => numeric!(Lt),
        LE => numeric!(Le),
        GT => numeric!(Gt),
        GE => numeric!(Ge),
        _ => return Step::Cold,
    };
    regs.set(a, v);
    Step::Next
}

#[inline(never)]
pub(super) fn step_rare<const FETCH: bool, const VALUE: bool, R: RegAccess>(
    word: Word,
    regs: &mut R,
    closure: V,
    helpers: Option<&[Option<V>]>,
    bitwise_enabled: bool,
) -> Step {
    use dispatch::*;
    let (a, b) = (word.a(), word.b());
    let opcode = word.opcode();
    let v = match opcode {
        LOAD_CLOSURE => closure,
        NEG => {
            let Some(n) = as_number::<VALUE>(regs.get(b)) else {
                return Step::Cold;
            };
            V::number(-n)
        }
        JUMP_IF_FALSE | JUMP_IF_TRUE => {
            let Some(test) = super::dispatch::truthy::<VALUE>(regs.get(a)) else {
                return Step::Cold;
            };
            return if test == (opcode == JUMP_IF_TRUE) {
                Step::Jump(word.imm())
            } else {
                Step::Next
            };
        }
        EQ => {
            let Some(eq) = super::dispatch::loosely_equal::<VALUE>(regs.get(b), regs.get(word.c()))
            else {
                return Step::Cold;
            };
            V::bool(eq)
        }
        BIT_NOT => {
            let Some(x) = as_number::<VALUE>(regs.get(b)) else {
                return Step::Cold;
            };
            V::int(!((x.trunc() % 4294967296.) as i64 as i32))
        }
        BIT_AND | BIT_OR | BIT_XOR | SHL | SHR | USHR => {
            let (true, Some(x), Some(y)) = (
                bitwise_enabled,
                as_number::<VALUE>(regs.get(b)),
                as_number::<VALUE>(regs.get(word.c())),
            ) else {
                return Step::Cold;
            };
            dispatch::bitwise(opcode, x, y)
        }
        CORE_GLOBAL => {
            let Some(helpers) = helpers else {
                return Step::Cold;
            };
            let entry = if FETCH {
                *ops::table_get(helpers, b)
            } else {
                match helpers.get(b) {
                    Some(v) => *v,
                    None => return Step::Cold,
                }
            };
            let Some(helper) = entry else {
                return Step::Cold;
            };
            helper
        }
        _ => return Step::Cold,
    };
    regs.set(a, v);
    Step::Next
}

/// Fuel cost of `Realm::name_string` for each of the 8 `typeof` answers:
/// undefined(9), boolean(7), number(6), string(6), symbol(6), bigint(6),
/// function(8), object(6).
const TYPEOF_FUEL: [u64; 8] = [9, 7, 6, 6, 6, 6, 8, 6];

pub(super) const METERED_CONST_STR: u8 = 1;
pub(super) const METERED_TYPEOF: u8 = 2;
pub(super) const METERED_STR_EQ: u8 = 4;

#[inline(always)]
fn typeof_tag<const VALUE: bool>(v: V) -> Option<usize> {
    if VALUE {
        match ops::decode_value(v) {
            RawValue::Undefined => Some(0),
            RawValue::Bool(_) => Some(1),
            RawValue::Number(_) => Some(2),
            RawValue::Null => Some(7),
            RawValue::Handle(K::String, _) => Some(3),
            RawValue::Handle(K::Symbol, _) => Some(4),
            RawValue::Handle(K::BigInt, _) => Some(5),
            RawValue::Handle(
                K::Closure | K::Class | K::NativeFn | K::BuiltinFn | K::BoundFn,
                _,
            ) => Some(6),
            RawValue::Handle(K::Proxy, _) => None,
            RawValue::Handle(_, _) => Some(7),
            RawValue::Native(_) | RawValue::Hole => None,
        }
    } else if v.native().is_some() || v.typed_id().is_some() {
        None
    } else if v.as_bool().is_some() {
        Some(1)
    } else if v.as_number().is_some() {
        Some(2)
    } else if v == V::UNDEFINED {
        Some(0)
    } else {
        match v.reference() {
            Some((K::String, _)) => Some(3),
            Some((K::Symbol, _)) => Some(4),
            Some((K::BigInt, _)) => Some(5),
            Some((K::Proxy, _)) => None,
            Some((K::Closure | K::Class | K::NativeFn | K::BuiltinFn | K::BoundFn, _)) => Some(6),
            _ => Some(7),
        }
    }
}

/// Out-of-line metered straight-line operations (`LoadConst` string cache,
/// `TypeOf` turn cache, short-string `StrictEq`), keeping `dispatch::run`
/// register pressure flat for non-metered spans.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub(super) fn step_metered<
    const FETCH: bool,
    const VALUE: bool,
    const OBJECT: bool,
    R: RegAccess,
>(
    word: Word,
    regs: &R,
    constants: &[Literal],
    const_strings: &[(V, u64)],
    typeof_cache: &[(V, u64); 8],
    heap: &Heap,
    generation: u64,
    flags: u8,
) -> Option<(usize, V, u64)> {
    match word.opcode() {
        dispatch::LOAD_CONST => {
            if flags & METERED_CONST_STR != 0 {
                inline_constant::<FETCH>(word, constants, const_strings, generation)
            } else {
                None
            }
        }
        dispatch::TYPE_OF => {
            if flags & METERED_TYPEOF == 0 {
                return None;
            }
            let idx = typeof_tag::<VALUE>(regs.get(word.b()))?;
            let (res, made) = typeof_cache[idx];
            (made == generation).then_some((word.a(), res, TYPEOF_FUEL[idx]))
        }
        dispatch::STRICT_EQ => {
            if flags & METERED_STR_EQ == 0 {
                return None;
            }
            let x = regs.get(word.b());
            let y = regs.get(word.c());
            let (id_x, id_y) = (x.handle_id(K::String)?, y.handle_id(K::String)?);
            let (bx, by) = if OBJECT {
                (
                    ops::entry_bytes_unchecked(heap, id_x),
                    ops::entry_bytes_unchecked(heap, id_y),
                )
            } else {
                (heap.bytes(x).ok()?, heap.bytes(y).ok()?)
            };
            if bx.len() != by.len() {
                return Some((word.a(), V::bool(false), 0));
            }
            if bx.len() > work::BATCH {
                return None;
            }
            let fuel = (bx.len() as u64).div_ceil(4);
            Some((word.a(), V::bool(bx == by), fuel))
        }
        _ => None,
    }
}
