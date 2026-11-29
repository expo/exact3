//! Executable words are derived from verified instructions. The wire format
//! and instruction indices stay the same, including in stack traces.
use crate::{
    graph::{self, Handler},
    heap::{self, Heap},
    verify::{Instruction, Literal},
    HandleKind as K, V,
};
use exact_js_vm_api::bytecode::Op;

macro_rules! opcode {
    ($($linear:ident => $linear_id:ident),+; $($end:ident => $end_id:ident),+) => {
        $(pub(super) const $linear_id: u8 = Op::$linear as u8;)+
        $(pub(super) const $end_id: u8 = Op::$end as u8;)+
        pub(super) fn handler(tag: u8) -> crate::graph::Handler {
            match tag {
                $($linear_id => crate::graph::scalar::<$linear_id>,)+
                $($end_id => crate::graph::scalar::<$end_id>,)+
                _ => crate::graph::slow,
            }
        }
        /// One load per instruction, whatever the opcodes' values.
        const LINEAR: [bool; 256] = {
            let mut table = [false; 256];
            $(table[$linear_id as usize] = true;)+
            table
        };
        #[inline(always)]
        fn linear(opcode: u8) -> bool {
            LINEAR[opcode as usize]
        }
    };
}
opcode! {
    LoadConst => LOAD_CONST, LoadInt => LOAD_INT, LoadUndef => LOAD_UNDEF,
    LoadNull => LOAD_NULL, LoadBool => LOAD_BOOL, LoadGlobal => LOAD_GLOBAL,
    StoreGlobal => STORE_GLOBAL, LoadUpvalue => LOAD_UPVALUE, LoadCell => LOAD_CELL,
    Move => MOVE, CheckBinding => CHECK_BINDING, CheckFuel => CHECK_FUEL,
    ToNumber => TO_NUMBER, ToNumeric => TO_NUMERIC, Add => ADD, Sub => SUB,
    Increment => INCREMENT, Decrement => DECREMENT, Mul => MUL, Div => DIV,
    Mod => MOD, Lt => LT, Le => LE, Gt => GT, Ge => GE, Not => NOT,
    StrictEq => STRICT_EQ, Eq => EQ, IsObject => IS_OBJECT, BitAnd => BIT_AND,
    BitOr => BIT_OR, BitXor => BIT_XOR, Shl => SHL, Shr => SHR, UShr => USHR,
    CoreGlobal => CORE_GLOBAL, GetProp => GET_PROP, GetElem => GET_ELEM;
    Jump => JUMP, JumpIfTrue => JUMP_IF_TRUE, JumpIfFalse => JUMP_IF_FALSE
}
/// Opcodes whose second field is one 32-bit immediate (a constant, an
/// integer, a global or a jump target) beside at most one 12-bit register.
const IMMEDIATE: [bool; 256] = {
    let mut table = [false; 256];
    table[LOAD_CONST as usize] = true;
    table[LOAD_INT as usize] = true;
    table[LOAD_GLOBAL as usize] = true;
    table[STORE_GLOBAL as usize] = true;
    table[JUMP as usize] = true;
    table[JUMP_IF_TRUE as usize] = true;
    table[JUMP_IF_FALSE as usize] = true;
    table
};
/// The opcodes `step_rare` completes.
const RARE: [bool; 256] = {
    let mut table = [false; 256];
    table[JUMP_IF_TRUE as usize] = true;
    table[JUMP_IF_FALSE as usize] = true;
    table[EQ as usize] = true;
    table[BIT_AND as usize] = true;
    table[BIT_OR as usize] = true;
    table[BIT_XOR as usize] = true;
    table[SHL as usize] = true;
    table[SHR as usize] = true;
    table[USHR as usize] = true;
    table[CORE_GLOBAL as usize] = true;
    table
};
/// The opcodes whose common case the span loop completes without leaving
/// it; a seeded realm sends them down the general path.
#[cfg(debug_assertions)]
const SPAN_CASES: [bool; 256] = {
    let mut table = [false; 256];
    table[STORE_GLOBAL as usize] = true;
    table[LOAD_UPVALUE as usize] = true;
    table[LOAD_CELL as usize] = true;
    table[NOT as usize] = true;
    table[STRICT_EQ as usize] = true;
    table[EQ as usize] = true;
    table[IS_OBJECT as usize] = true;
    table[BIT_AND as usize] = true;
    table[BIT_OR as usize] = true;
    table[BIT_XOR as usize] = true;
    table[SHL as usize] = true;
    table[SHR as usize] = true;
    table[USHR as usize] = true;
    table[CORE_GLOBAL as usize] = true;
    table[JUMP_IF_TRUE as usize] = true;
    table[JUMP_IF_FALSE as usize] = true;
    table[LOAD_CONST as usize] = true;
    table
};
const WIDE: u8 = u8::MAX;
const REDUCTION: u8 = WIDE - 1;
const OPERAND_MASK: u64 = 0xfff;
const MAX_SPAN: u16 = 1024;

/// Both edges and captures are process-local. The last three operand slots of
/// a scalar constant or helper hold its bound immediate, or the string length
/// and an unset bound flag. A reduction uses its otherwise unused fifth slot.
#[derive(Clone, Copy)]
pub(super) struct Node {
    pub entry: Handler,
    pub args: [u32; 5],
    pub op: Op,
    pub tag: u8,
    pub span: u16,
}
impl Node {
    pub(super) fn new(
        inst: Instruction,
        constants: &[Literal],
        helpers: &[Option<V>],
        shapes: &[Vec<u32>],
    ) -> Self {
        let [a, b, c, d, e] = inst.args;
        let fits = if IMMEDIATE[inst.op as usize] {
            let reg = match inst.op {
                Op::Jump => 0,
                Op::StoreGlobal => b,
                _ => a,
            };
            reg <= OPERAND_MASK as u32
        } else {
            (a | b | c) <= OPERAND_MASK as u32 && d <= u8::MAX.into() && e == 0
        };
        let tag = if fits { inst.op as u8 } else { WIDE };
        let mut node = Self {
            entry: graph::effect(inst.op).unwrap_or_else(|| handler(tag)),
            tag,
            op: inst.op,
            span: 1,
            args: inst.args,
        };
        if inst.op == Op::NewObject {
            node.args[2] = shapes[b as usize].len() as u32;
        }
        let bound = match inst.op {
            Op::LoadConst => match &constants[b as usize] {
                Literal::Word(value) => Some(*value),
                Literal::String(bytes) => {
                    node.args[2] = bytes.len() as u32;
                    None
                }
            },
            Op::CoreGlobal => helpers[b as usize],
            _ => None,
        };
        if let Some(value) = bound {
            node.args[2] = value.bits() as u32;
            node.args[3] = (value.bits() >> 32) as u32;
            node.args[4] = 1;
        }
        node
    }

    #[inline(always)]
    fn bound(&self) -> Option<V> {
        (self.args[4] != 0)
            .then(|| V::word(u64::from(self.args[2]) | (u64::from(self.args[3]) << 32)))
    }

    pub(super) fn reduction(&mut self, index: usize) {
        self.tag = REDUCTION;
        self.args[4] = index as u32;
        self.entry = graph::slow;
    }
    pub(super) fn reduction_index(&self) -> Option<usize> {
        (self.tag == REDUCTION).then_some(self.args[4] as usize)
    }

    pub(super) fn link(nodes: &mut [Self]) {
        // Compiler helpers have immutable immediate identities. A branch or
        // restored frame can still enter between the load and its call. The
        // linked continuation checks the live callee before using that identity.
        let mut helper = None;
        for node in nodes.iter_mut() {
            match node.op {
                Op::CoreGlobal => {
                    helper = node
                        .bound()
                        .and_then(V::core_id)
                        .map(|id| (node.args[0], id))
                }
                Op::Move if helper.is_some_and(|(reg, _)| reg != node.args[0]) => {}
                Op::Call | Op::CallMethod | Op::CallConstructor => {
                    node.entry = graph::call;
                    if let Some((reg, id)) = helper.take() {
                        if node.op == Op::Call && node.args[1] == reg {
                            node.args[4] = u32::from(id) + 1;
                            node.entry = graph::linked;
                        }
                    }
                }
                Op::Return => {
                    helper = None;
                    node.entry = graph::returning;
                }
                _ => helper = None,
            }
        }
        let tags: Vec<_> = nodes.iter().map(|n| n.tag).collect();
        let mut tail = 0;
        for (pc, node) in nodes.iter_mut().enumerate().rev() {
            tail = if linear(node.tag) {
                (tail + 1).min(MAX_SPAN)
            } else {
                1
            };
            node.span = tail;
            if node.tag == REDUCTION {
                tail = 0;
            }
            if let Some(handler) = graph::fused(&tags[pc..]) {
                node.entry = handler;
            }
        }
    }

    pub(super) fn instruction(&self) -> Instruction {
        Instruction {
            op: self.op,
            args: self.args,
        }
    }

    /// Whether a seeded realm sends this word down the general path: one of
    /// the span cases, or an immediate the register format could not hold.
    #[cfg(debug_assertions)]
    pub(super) fn seeded_general(&self) -> bool {
        let opcode = self.tag;
        SPAN_CASES[opcode as usize]
            || (IMMEDIATE[opcode as usize]
                && (if matches!(opcode, JUMP | STORE_GLOBAL) {
                    self.args[0]
                } else {
                    self.args[1]
                }) > OPERAND_MASK as u32)
    }

    /// Whether the word reads a captured variable's record, which a realm
    /// seeded to read record words one at a time leaves to the general path.
    #[cfg(debug_assertions)]
    pub(super) fn reads_record(&self) -> bool {
        matches!(self.tag, LOAD_UPVALUE | LOAD_CELL)
    }

    #[inline(always)]
    pub(super) fn rare(opcode: u8) -> bool {
        RARE[opcode as usize]
    }

    #[inline(always)]
    pub(super) fn loads_constant(&self) -> bool {
        self.tag == LOAD_CONST
    }

    #[inline(always)]
    pub(super) fn step(
        &self,
        opcode: u8,
        regs: &mut [V],
        globals: &mut [V],
        heap: &Heap,
        closure: V,
        pc: &mut u32,
    ) -> bool {
        let a = self.args[0] as usize;
        let b = self.args[1] as usize;
        macro_rules! numeric {
            ($op:ident) => {{
                let (Some(x), Some(y)) =
                    (regs[b].as_number(), regs[self.args[2] as usize].as_number())
                else {
                    return false;
                };
                number_binary(Op::$op, x, y)
            }};
        }
        let v = match opcode {
            LOAD_INT => V::int(self.args[1] as i32),
            LOAD_UNDEF => V::UNDEFINED,
            LOAD_NULL => V::NULL,
            LOAD_BOOL => V::bool(b != 0),
            LOAD_GLOBAL => globals[b],
            LOAD_CONST => {
                let Some(word) = self.bound() else {
                    return false;
                };
                word
            }
            // The reserved globals record their publication on the general path.
            STORE_GLOBAL => {
                let global = a;
                if (2..=4).contains(&global) {
                    return false;
                }
                globals[global] = regs[b];
                return true;
            }
            LOAD_UPVALUE => {
                let Some(v) = record_word(heap, closure, K::Closure, 1 + b) else {
                    return false;
                };
                v
            }
            LOAD_CELL => {
                let Some(v) = record_word(heap, regs[b], K::Cell, 0) else {
                    return false;
                };
                v
            }
            MOVE => regs[b],
            CHECK_BINDING => return regs[a] != globals[b],
            CHECK_FUEL => return true,
            JUMP => {
                *pc = self.args[0];
                return true;
            }
            JUMP_IF_FALSE | JUMP_IF_TRUE => {
                let Some(test) = regs[a].as_bool() else {
                    return false;
                };
                if test == (opcode == JUMP_IF_TRUE) {
                    *pc = self.args[1];
                }
                return true;
            }
            TO_NUMBER | TO_NUMERIC => {
                let Some(n) = regs[b].as_number() else {
                    return false;
                };
                V::number(n)
            }
            NOT => {
                let Some(test) = truthy(regs[b]) else {
                    return false;
                };
                V::bool(!test)
            }
            STRICT_EQ => {
                let Some(equal) = strictly_equal(regs[b], regs[self.args[2] as usize]) else {
                    return false;
                };
                V::bool(equal)
            }
            IS_OBJECT => V::bool(regs[b].is_object()),
            ADD | INCREMENT => numeric!(Add),
            SUB | DECREMENT => numeric!(Sub),
            MUL => numeric!(Mul),
            DIV => numeric!(Div),
            MOD => numeric!(Mod),
            LT => numeric!(Lt),
            LE => numeric!(Le),
            GT => numeric!(Gt),
            GE => numeric!(Ge),
            _ => return false,
        };
        regs[a] = v;
        true
    }
}

impl Node {
    /// The span cases `step` leaves out, so the hottest opcodes' loop stays
    /// small: a jump on a value that is not a boolean, loose equality, the
    /// bitwise operators and resolved core helpers. Before fuel schedule 7
    /// (`bitwise` false) the bitwise operators take the general path, which
    /// reserves a root for each operand as it did then.
    #[inline(always)]
    pub(super) fn step_rare(
        &self,
        opcode: u8,
        regs: &mut [V],
        helpers: bool,
        bitwise: bool,
        pc: &mut u32,
    ) -> bool {
        let (a, b) = (self.args[0] as usize, self.args[1] as usize);
        let v = match opcode {
            JUMP_IF_FALSE | JUMP_IF_TRUE => {
                let Some(test) = truthy(regs[a]) else {
                    return false;
                };
                if test == (opcode == JUMP_IF_TRUE) {
                    *pc = self.args[1];
                }
                return true;
            }
            EQ => {
                let Some(equal) = loosely_equal(regs[b], regs[self.args[2] as usize]) else {
                    return false;
                };
                V::bool(equal)
            }
            BIT_AND | BIT_OR | BIT_XOR | SHL | SHR | USHR => {
                let (true, Some(x), Some(y)) = (
                    bitwise,
                    regs[b].as_number(),
                    regs[self.args[2] as usize].as_number(),
                ) else {
                    return false;
                };
                self::bitwise(opcode, x, y)
            }
            CORE_GLOBAL => {
                let Some(helper) = self.bound().filter(|_| helpers) else {
                    return false;
                };
                helper
            }
            _ => return false,
        };
        regs[a] = v;
        true
    }
}

/// Word `i` of a record of `kind`, or `None` for the general path to refuse.
#[inline(always)]
fn record_word(heap: &Heap, v: V, kind: K, i: usize) -> Option<V> {
    heap::word_at(heap.record_bytes(v, kind).ok()?, i).ok()
}

/// A value's truth when no record need be read: a string's length and a
/// BigInt's value are left to the general path.
#[inline(always)]
fn truthy(v: V) -> Option<bool> {
    if let Some(test) = v.as_bool() {
        return Some(test);
    }
    if let Some(n) = v.as_number() {
        return Some(n != 0. && !n.is_nan());
    }
    if matches!(v.reference(), Some((K::String | K::BigInt, _))) {
        return None;
    }
    Some(v != V::NULL && v != V::UNDEFINED && v != V::bool(false))
}

/// A 32-bit operation on two numbers, each truncated modulo 2^32 as ToInt32
/// does.
#[inline(always)]
pub(super) fn bitwise(opcode: u8, x: f64, y: f64) -> V {
    let word = |v: f64| (v.trunc() % 4294967296.) as i64 as i32;
    let (i, j) = (word(x), word(y));
    match opcode {
        BIT_AND => V::int(i & j),
        BIT_OR => V::int(i | j),
        BIT_XOR => V::int(i ^ j),
        SHL => V::int(i << (j & 31)),
        SHR => V::int(i >> (j & 31)),
        _ => V::number(((i as u32) >> (j & 31)) as f64),
    }
}

/// Loose equality where it agrees with strict equality or one side is
/// `null` or `undefined`; every conversion is left to the general path.
#[inline(always)]
fn loosely_equal(x: V, y: V) -> Option<bool> {
    if strictly_equal(x, y)? {
        return Some(true);
    }
    let nullish = |v| matches!(v, V::NULL | V::UNDEFINED);
    if nullish(x) || nullish(y) {
        return Some(nullish(x) && nullish(y));
    }
    (x.as_number().is_some() && y.as_number().is_some()).then_some(false)
}

/// Strict equality when no record need be read: two distinct strings or two
/// distinct BigInts are compared, and metered, on the general path.
#[inline(always)]
fn strictly_equal(x: V, y: V) -> Option<bool> {
    if let (Some(a), Some(b)) = (x.as_number(), y.as_number()) {
        return Some(a == b);
    }
    if x == y {
        return Some(true);
    }
    match (x.reference(), y.reference()) {
        (Some((K::String, _)), Some((K::String, _)))
        | (Some((K::BigInt, _)), Some((K::BigInt, _))) => None,
        _ => Some(false),
    }
}

#[inline]
pub(super) fn number_binary(op: Op, x: f64, y: f64) -> V {
    match op {
        Op::Add => V::number(x + y),
        Op::Sub => V::number(x - y),
        Op::Mul => V::number(x * y),
        Op::Div => V::number(x / y),
        Op::Mod => {
            let numerator = x as u32;
            let denominator = y as u32;
            if x.is_sign_positive()
                && numerator as f64 == x
                && denominator as f64 == y
                && denominator.is_power_of_two()
            {
                V::number(f64::from(numerator & (denominator - 1)))
            } else {
                V::number(x % y)
            }
        }
        Op::Lt => V::bool(x < y),
        Op::Le => V::bool(x <= y),
        Op::Gt => V::bool(x > y),
        Op::Ge => V::bool(x >= y),
        _ => unreachable!(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn number_remainder_matches_binary64_at_integer_fast_path_edges() {
        let numerators = [
            0.0,
            -0.0,
            1.0,
            -8.0,
            8.5,
            31.0,
            f64::from(u32::MAX),
            f64::from(u32::MAX) + 1.0,
            f64::INFINITY,
            f64::NAN,
        ];
        let denominators = [
            0.0,
            -0.0,
            1.0,
            2.0,
            -2.0,
            3.0,
            4.5,
            8.0,
            f64::INFINITY,
            f64::NAN,
        ];
        for x in numerators {
            for y in denominators {
                let got = number_binary(Op::Mod, x, y);
                assert_eq!(got.bits(), V::number(x % y).bits(), "{x} % {y}");
            }
        }
    }
}
