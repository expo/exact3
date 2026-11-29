//! Executable words are derived from verified instructions. The wire format
//! and instruction indices stay the same, including in stack traces.
use crate::{
    heap::Heap,
    verify::{Instruction, Literal},
    HandleKind as K, V,
};
use exact_js_vm_api::bytecode::Op;

macro_rules! opcode {
    ($($linear:ident => $linear_id:ident),+; $($end:ident => $end_id:ident),+) => {
        $(const $linear_id: u8 = Op::$linear as u8;)+
        $(const $end_id: u8 = Op::$end as u8;)+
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
const SPAN_SHIFT: u32 = 52;
const MAX_SPAN: u64 = 1024;

#[derive(Clone, Copy)]
pub(super) struct Word(u64);
impl Word {
    #[cfg(debug_assertions)]
    pub(super) fn opcode(self) -> u8 {
        self.0 as u8
    }
    pub(super) fn reduction(index: usize) -> Self {
        Self((index as u64) << 8 | u64::from(REDUCTION))
    }

    pub(super) fn reduction_index(self) -> Option<usize> {
        (self.0 as u8 == REDUCTION).then_some((self.0 >> 8) as usize)
    }

    pub(super) fn pack(inst: Instruction, wide: &mut Vec<Instruction>) -> Self {
        let [a, b, c, d, e] = inst.args;
        if IMMEDIATE[inst.op as usize] {
            // The register field and the immediate, by operand order.
            let (reg, imm) = match inst.op {
                Op::Jump => (0, a),
                Op::StoreGlobal => (b, a),
                _ => (a, b),
            };
            if reg <= OPERAND_MASK as u32 {
                return Self(u64::from(inst.op as u8) | u64::from(reg) << 8 | u64::from(imm) << 20);
            }
        } else if (a | b | c) <= OPERAND_MASK as u32 && d <= u8::MAX.into() && e == 0 {
            return Self(
                u64::from(inst.op as u8)
                    | u64::from(a) << 8
                    | u64::from(b) << 20
                    | u64::from(c) << 32
                    | u64::from(d) << 44,
            );
        }
        let index = wide.len() as u64;
        wide.push(inst);
        Self(index << 8 | u64::from(WIDE))
    }

    pub(super) fn set_spans(code: &mut [Self]) {
        let mut tail = 0;
        for word in code.iter_mut().rev() {
            if word.reduction_index().is_some() {
                tail = 0;
                continue;
            }
            // A branch or a potentially effectful instruction may end a span.
            tail = if linear(word.0 as u8) {
                (tail + 1).min(MAX_SPAN)
            } else {
                1
            };
            word.0 = (word.0 & ((1 << SPAN_SHIFT) - 1)) | ((tail - 1) << SPAN_SHIFT);
        }
    }

    pub(super) fn span(self) -> u64 {
        (self.0 >> SPAN_SHIFT) + 1
    }

    /// The operands of a word in the register format.
    pub(super) fn packed_operands(self, op: Op) -> Option<[u32; 4]> {
        debug_assert!(!IMMEDIATE[op as usize]);
        (self.0 as u8 == op as u8).then(|| {
            [
                self.a() as u32,
                self.b() as u32,
                self.c() as u32,
                (self.0 >> 44) as u8 as u32,
            ]
        })
    }

    pub(super) fn unpack(self, wide: &[Instruction]) -> Instruction {
        if self.0 as u8 == WIDE {
            return wide[(self.0 >> 8) as usize];
        }
        let op = Op::decode(self.0 as u8).unwrap();
        if IMMEDIATE[op as usize] {
            let (reg, imm) = (self.a() as u32, self.imm());
            let args = match op {
                Op::Jump => [imm, 0, 0, 0, 0],
                Op::StoreGlobal => [imm, reg, 0, 0, 0],
                _ => [reg, imm, 0, 0, 0],
            };
            return Instruction { op, args };
        }
        Instruction {
            op: Op::decode(self.0 as u8).unwrap(),
            args: [
                self.a() as u32,
                self.b() as u32,
                self.c() as u32,
                (self.0 >> 44) as u8 as u32,
                0,
            ],
        }
    }

    /// Whether a seeded realm sends this word down the general path: one of
    /// the span cases, or an immediate the register format could not hold.
    #[cfg(debug_assertions)]
    pub(super) fn seeded_general(self) -> bool {
        let opcode = self.0 as u8;
        SPAN_CASES[opcode as usize]
            || (IMMEDIATE[opcode as usize] && self.imm() > OPERAND_MASK as u32)
    }

    /// Whether the word reads a captured variable's record, which a realm
    /// seeded to read record words one at a time leaves to the general path.
    #[cfg(debug_assertions)]
    pub(super) fn reads_record(self) -> bool {
        matches!(self.0 as u8, LOAD_UPVALUE | LOAD_CELL)
    }

    #[inline(always)]
    pub(super) fn rare(self) -> bool {
        RARE[self.0 as u8 as usize]
    }

    #[inline(always)]
    pub(super) fn loads_constant(self) -> bool {
        self.0 as u8 == LOAD_CONST
    }

    /// The register and immediate of a word in the immediate format.
    pub(super) fn immediate_operands(self, op: Op) -> Option<(u32, u32)> {
        debug_assert!(IMMEDIATE[op as usize]);
        (self.0 as u8 == op as u8).then(|| (self.a() as u32, self.imm()))
    }

    fn imm(self) -> u32 {
        (self.0 >> 20) as u32
    }
    fn a(self) -> usize {
        ((self.0 >> 8) & OPERAND_MASK) as usize
    }
    fn b(self) -> usize {
        ((self.0 >> 20) & OPERAND_MASK) as usize
    }
    fn c(self) -> usize {
        ((self.0 >> 32) & OPERAND_MASK) as usize
    }

    #[inline(always)]
    fn step(
        self,
        regs: &mut Window,
        globals: &mut [V],
        heap: &Heap,
        closure: V,
        constants: &[Literal],
        pc: &mut u32,
    ) -> bool {
        let a = self.a();
        let b = self.b();
        let opcode = self.0 as u8;
        macro_rules! numeric {
            ($op:ident) => {{
                let (Some(x), Some(y)) = (regs[b].as_number(), regs[self.c()].as_number()) else {
                    return false;
                };
                number_binary(Op::$op, x, y)
            }};
        }
        let v = match opcode {
            LOAD_INT => V::int(self.imm() as i32),
            LOAD_UNDEF => V::UNDEFINED,
            LOAD_NULL => V::NULL,
            LOAD_BOOL => V::bool(b != 0),
            LOAD_GLOBAL => globals[self.imm() as usize],
            LOAD_CONST => {
                let Literal::Word(word) = constants[self.imm() as usize] else {
                    return false;
                };
                word
            }
            // The reserved globals record their publication on the general path.
            STORE_GLOBAL => {
                let global = self.imm() as usize;
                if (2..=4).contains(&global) {
                    return false;
                }
                globals[global] = regs[a];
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
                *pc = self.imm();
                return true;
            }
            JUMP_IF_FALSE | JUMP_IF_TRUE => {
                let Some(test) = regs[a].as_bool() else {
                    return false;
                };
                if test == (opcode == JUMP_IF_TRUE) {
                    *pc = self.imm();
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
                let Some(equal) = strictly_equal(regs[b], regs[self.c()]) else {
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

impl Word {
    /// The span cases `step` leaves out, so the hottest opcodes' loop stays
    /// small: a jump on a value that is not a boolean, loose equality, the
    /// bitwise operators and resolved core helpers. Before fuel schedule 7
    /// (`bitwise` false) the bitwise operators take the general path, which
    /// reserves a root for each operand as it did then.
    #[inline(never)]
    fn step_rare(
        self,
        regs: &mut Window,
        helpers: &[Option<V>],
        bitwise: bool,
        pc: &mut u32,
    ) -> bool {
        let (a, b) = (self.a(), self.b());
        let opcode = self.0 as u8;
        let v = match opcode {
            JUMP_IF_FALSE | JUMP_IF_TRUE => {
                let Some(test) = truthy(regs[a]) else {
                    return false;
                };
                if test == (opcode == JUMP_IF_TRUE) {
                    *pc = self.imm();
                }
                return true;
            }
            EQ => {
                let Some(equal) = loosely_equal(regs[b], regs[self.c()]) else {
                    return false;
                };
                V::bool(equal)
            }
            BIT_AND | BIT_OR | BIT_XOR | SHL | SHR | USHR => {
                let (true, Some(x), Some(y)) =
                    (bitwise, regs[b].as_number(), regs[self.c()].as_number())
                else {
                    return false;
                };
                self::bitwise(opcode, x, y)
            }
            CORE_GLOBAL => {
                let Some(Some(helper)) = helpers.get(b) else {
                    return false;
                };
                *helper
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
    heap.record_word(v, kind, i).ok()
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
    let word = |v: f64| {
        if (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&v) {
            v as i32
        } else {
            (v.trunc() % 4294967296.) as i64 as i32
        }
    };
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

/// The only constructor is the span executor. It takes both the code and
/// the window size from the same verified function. Step reads or writes
/// only fields classified Reg in that opcode's operand table.
#[cfg(not(feature = "guard-registers"))]
struct Window<'a>(&'a mut [V]);
#[cfg(all(feature = "guard-registers", not(feature = "masked-registers")))]
struct Window<'a>(&'a mut [V; crate::register_file::PACKED]);
#[cfg(feature = "masked-registers")]
use crate::register_file::Masked as Window;

#[cfg(not(feature = "masked-registers"))]
impl std::ops::Index<usize> for Window<'_> {
    type Output = V;
    #[inline(always)]
    fn index(&self, index: usize) -> &Self::Output {
        #[cfg(all(feature = "unchecked-core", not(feature = "guard-registers")))]
        // SAFETY: verify accepted Reg < body.registers. run_span checked
        // that the active frame contains that many initialized values.
        unsafe {
            self.0.get_unchecked(index)
        }
        #[cfg(feature = "guard-registers")]
        {
            &self.0[index & (crate::register_file::PACKED - 1)]
        }
        #[cfg(not(any(feature = "unchecked-core", feature = "guard-registers")))]
        {
            &self.0[index]
        }
    }
}

#[cfg(not(feature = "masked-registers"))]
impl std::ops::IndexMut<usize> for Window<'_> {
    #[inline(always)]
    fn index_mut(&mut self, index: usize) -> &mut Self::Output {
        #[cfg(all(feature = "unchecked-core", not(feature = "guard-registers")))]
        // SAFETY: the destination is a verified Reg of this window. A
        // mutable borrow cannot outlive a step or cross a register resize.
        unsafe {
            self.0.get_unchecked_mut(index)
        }
        #[cfg(feature = "guard-registers")]
        {
            &mut self.0[index & (crate::register_file::PACKED - 1)]
        }
        #[cfg(not(any(feature = "unchecked-core", feature = "guard-registers")))]
        {
            &mut self.0[index]
        }
    }
}

impl crate::verify::Body {
    #[inline(always)]
    pub(super) fn run_span(
        &self,
        realm: &mut crate::Realm,
        p: &crate::verify::Program,
        base: usize,
        closure: V,
        pc: &mut u32,
        first: Word,
        helpers: &[Option<V>],
        bitwise: bool,
    ) -> crate::heap::Run<Option<Word>> {
        #[cfg(debug_assertions)]
        use crate::counts;
        use crate::{ic, vm};
        use exact_js_vm_api::{Failure, LimitKind};
        #[cfg(debug_assertions)]
        let seeded = realm.general_dispatch();
        #[cfg(debug_assertions)]
        let record_words = realm.seeded(counts::Seed::RecordWord);
        let start = *pc as usize;
        let span = first.span().min(realm.remaining) as usize;
        let mut cold = None;
        let mut used = span;
        let mut extra = 0;
        let mut end = span;
        // A string constant made earlier in the turn, while no
        // collection has run since, is the answer the general path gives.
        let turn_strings = vm::state_strings_current(realm)
            .then_some((&realm.constant_strings[..], realm.string_generation));
        let state = &mut realm.state;
        let mut inline = ic::InlineReads::new(
            &state.heap,
            &state.attributes,
            state.object_proto,
            &mut realm.feedback,
            self.site_row,
            turn_strings,
        );
        let globals = &mut state.globals;
        #[cfg(all(feature = "guard-registers", not(feature = "masked-registers")))]
        let regs = realm.regs.window(base);
        #[cfg(not(feature = "guard-registers"))]
        let regs = &mut realm.regs[base..base + self.registers as usize];
        #[cfg(not(feature = "masked-registers"))]
        let mut regs = Window(regs);
        #[cfg(feature = "masked-registers")]
        let mut regs = realm.regs.masked(base, self.registers as usize);
        for (offset, &word) in self.code[start..start + span].iter().enumerate() {
            if offset == end {
                used = end;
                break;
            }
            *pc += 1;
            #[cfg(debug_assertions)]
            counts::bump(&state.counts.ops[word.opcode() as usize], 1);
            #[cfg(debug_assertions)]
            if (seeded && word.seeded_general()) || (record_words && word.reads_record()) {
                cold = Some(word);
                used = offset + 1;
                break;
            }
            if word.step(&mut regs, globals, &state.heap, closure, &p.constants, pc)
                || (word.rare() && word.step_rare(&mut regs, helpers, bitwise, pc))
            {
                continue;
            }
            let read = if word.loads_constant() {
                inline.constant(word, &p.constants)
            } else {
                #[cfg(not(feature = "masked-registers"))]
                let source: &[V] = regs.0;
                #[cfg(feature = "masked-registers")]
                let source = regs.frame();
                let read = inline.execute(word, source);
                #[cfg(debug_assertions)]
                if read.is_some() {
                    counts::bump(&state.counts.inline_reads, 1);
                }
                read
            };
            if let Some((dest, value, fuel)) = read {
                if fuel > realm.remaining - (offset as u64 + 1) - extra {
                    realm.frames.last_mut().unwrap().pc = *pc;
                    realm.spend(realm.remaining)?;
                    return Err(Failure::Limit(LimitKind::Fuel));
                }
                extra += fuel;
                end = (span as u64).min(realm.remaining - extra) as usize;
                regs[dest] = value;
                continue;
            }
            cold = Some(word);
            used = offset + 1;
            break;
        }
        // The span reserves its instruction fuel before dispatch. The
        // metered reads also reserve their surcharge before storing the answer.
        #[cfg(test)]
        {
            realm.block_debits += 1;
        }
        realm.spend(used as u64 + extra)?;
        Ok(cold)
    }
}
