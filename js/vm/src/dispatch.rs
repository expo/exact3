//! Executable words are derived from verified instructions. The wire format
//! and instruction indices stay the same, including in stack traces.
use crate::{
    heap::{self, Heap},
    strings::{self, Names},
    verify::{Instruction, Literal},
    work, HandleKind as K, V,
};
use exact_js_vm_api::bytecode::Op;

macro_rules! opcode {
    ($($op:ident => $id:ident),+) => {
        $(const $id: u8 = Op::$op as u8;)+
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
    CoreGlobal => CORE_GLOBAL, GetElem => GET_ELEM, TypeOf => TYPE_OF,
    ArgumentCount => ARGUMENT_COUNT, LazyArrayLen => LAZY_ARRAY_LEN,
    Jump => JUMP, JumpIfTrue => JUMP_IF_TRUE, JumpIfFalse => JUMP_IF_FALSE,
    Call => CALL, CallMethod => CALL_METHOD, Return => RETURN
}
/// Fused words. One dispatch completes the instruction at the word's index
/// and the one or two that follow it, each exactly as its own word would:
/// every register is written, each instruction takes its unit of fuel, and a
/// fused word stops after any instruction when the fuel is gone or the next
/// one needs another path, leaving the index at that instruction. The words
/// after a fused one are unchanged, so a branch into the sequence, a
/// resumption and the general path meet the instructions the program holds.
/// A fused opcode is its first instruction's opcode in `SCALAR`, with the
/// operand bits that instruction does not use carrying the rest. The fused
/// opcodes sit just below the reduction word, above every instruction.
const FUSED: u8 = REDUCTION - SCALAR.len() as u8;
const F_LT_JF: u8 = FUSED;
const F_LT_JT: u8 = FUSED + 1;
const F_LE_JF: u8 = FUSED + 2;
const F_LE_JT: u8 = FUSED + 3;
const F_GT_JF: u8 = FUSED + 4;
const F_GT_JT: u8 = FUSED + 5;
const F_GE_JF: u8 = FUSED + 6;
const F_GE_JT: u8 = FUSED + 7;
const F_STRICT_EQ_JF: u8 = FUSED + 8;
const F_STRICT_EQ_JT: u8 = FUSED + 9;
const F_EQ_JF: u8 = FUSED + 10;
const F_EQ_JT: u8 = FUSED + 11;
const F_GLOBAL_CHECK: u8 = FUSED + 12;
const F_CELL_CHECK: u8 = FUSED + 13;
const F_UPVALUE_CELL: u8 = FUSED + 14;
const F_INT_ADD: u8 = FUSED + 15;
const F_FUEL_JUMP: u8 = FUSED + 16;
const F_INT_BITWISE: u8 = FUSED + 17;
const F_MOVE_MOVE: u8 = FUSED + 18;
const F_UNDEF_MOVE: u8 = FUSED + 19;
/// Each fused opcode's first instruction, and how many low bits of the word
/// are that instruction's own.
const SCALAR: [(u8, u32); 20] = [
    (LT, 44),
    (LT, 44),
    (LE, 44),
    (LE, 44),
    (GT, 44),
    (GT, 44),
    (GE, 44),
    (GE, 44),
    (STRICT_EQ, 44),
    (STRICT_EQ, 44),
    (EQ, 44),
    (EQ, 44),
    (LOAD_GLOBAL, 52),
    (LOAD_CELL, 32),
    (LOAD_UPVALUE, 32),
    (LOAD_INT, 52),
    (CHECK_FUEL, 8),
    (LOAD_INT, 52),
    (MOVE, 32),
    (LOAD_UNDEF, 20),
];
const _: () = assert!(Op::ALL.len() < FUSED as usize);
/// Where a fused test keeps its branch target, and the widest it holds.
const TARGET_SHIFT: u32 = 44;
const MAX_TARGET: u32 = (1 << 20) - 1;
/// Where a fused load keeps a global's index.
const STASH_SHIFT: u32 = 52;
/// Where a fused copy keeps the register its second copy reads.
const MOVE_SHIFT: u32 = 44;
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
    table[TYPE_OF as usize] = true;
    table[ARGUMENT_COUNT as usize] = true;
    table[LAZY_ARRAY_LEN as usize] = true;
    table
};
const HAS_PROPERTY: u8 = Op::HasProperty as u8;
const WIDE: u8 = u8::MAX;
const REDUCTION: u8 = WIDE - 1;
const OPERAND_MASK: u64 = 0xfff;

#[derive(Clone, Copy)]
pub(super) struct Word(u64);

/// What a function's code holds for each instruction: its word, and beside
/// it the charge control pays to enter here, which is the instructions from
/// this one to the end of its block. A block ends at a jump, a return or a
/// throw, so the run of words a charge covers is taken in order, and every
/// instruction in it costs its unit as schedule 11 says (LLP 1189 E5).
#[derive(Clone, Copy)]
pub(super) struct Cell {
    pub word: Word,
    pub charge: u32,
    /// Whether a run of paid blocks begins here: the head of a loop each of
    /// whose words `Word::step` has an arm for. It decides only which path
    /// runs the words; every path leaves the same fuel.
    pub pays: bool,
}

impl Cell {
    /// The cells of `words`, whose instructions are `code`.
    pub(super) fn charged(code: &[Instruction], words: Vec<Word>) -> Vec<Self> {
        // For each index, how many words before it `step` has no arm for,
        // a word after a fused one counted as part of it.
        let mut other = Vec::with_capacity(words.len() + 1);
        other.push(0u32);
        for (i, word) in words.iter().enumerate() {
            let fused = |w: &Word| (FUSED..REDUCTION).contains(&w.opcode());
            let stepped = word.stepped() || i.checked_sub(1).is_some_and(|b| fused(&words[b]));
            other.push(other[i] + u32::from(!stepped));
        }
        let mut cells: Vec<Self> = words
            .into_iter()
            .map(|word| Self {
                word,
                charge: 1,
                pays: false,
            })
            .collect();
        for i in (0..cells.len().saturating_sub(1)).rev() {
            if !matches!(
                code[i].op,
                Op::Jump | Op::JumpIfTrue | Op::JumpIfFalse | Op::Return | Op::Throw
            ) {
                cells[i].charge = cells[i + 1].charge + 1;
            }
        }
        for (i, inst) in code.iter().enumerate() {
            let head = match inst.op {
                Op::Jump => inst.args[0] as usize,
                Op::JumpIfTrue | Op::JumpIfFalse => inst.args[1] as usize,
                _ => continue,
            };
            if head <= i && other[head] == other[i + 1] {
                cells[head].pays = true;
            }
        }
        cells
    }
}

/// How a word's dispatch ends.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Step {
    /// The word's instructions are complete.
    Done,
    /// An unpaid word's instructions are complete, the last of them a jump:
    /// control stands at the start of a block.
    Jump,
    /// The word did nothing: another path completes its instruction.
    Leave,
    /// A paid word completed and control stands at a block the fuel left
    /// cannot pay for.
    Short,
}

impl Word {
    #[inline(always)]
    pub(super) fn opcode(self) -> u8 {
        self.0 as u8
    }
    /// Whether the word may be a call or a return: one in the register
    /// format, or a wide word, which its instruction tells.
    #[inline(always)]
    pub(super) fn enters(self) -> bool {
        matches!(self.0 as u8, CALL | CALL_METHOD | RETURN | WIDE)
    }
    pub(super) fn reduction(index: usize) -> Self {
        Self((index as u64) << 8 | u64::from(REDUCTION))
    }

    /// Rewrites the first word of each sequence a fused word completes.
    /// `code` is the verified instructions the words were packed from; a
    /// sequence is fused only where each of its words holds its instruction
    /// in the register or immediate format, so that the word's own dispatch
    /// would have completed it here too. `bitwise` is whether the loop
    /// completes a bitwise operator on numbers (fuel schedule 7 on).
    pub(super) fn fuse(code: &[Instruction], words: &mut [Self], bitwise: bool) {
        let plain: Vec<bool> = code
            .iter()
            .zip(words.iter())
            .map(|(inst, word)| word.0 as u8 == inst.op as u8)
            .collect();
        let next = |i: usize, op: Op| plain.get(i) == Some(&true) && code[i].op == op;
        for i in 0..code.len() {
            if !plain[i] {
                continue;
            }
            let (inst, word) = (code[i], words[i].0);
            let a = inst.args[0];
            let with = |opcode: u8, extra: u64| Self((word & !0xff) | u64::from(opcode) | extra);
            let fused = match inst.op {
                Op::Lt | Op::Le | Op::Gt | Op::Ge | Op::StrictEq | Op::Eq => {
                    let (sense, jump) = if next(i + 1, Op::JumpIfFalse) {
                        (0, code[i + 1])
                    } else if next(i + 1, Op::JumpIfTrue) {
                        (1, code[i + 1])
                    } else {
                        continue;
                    };
                    if jump.args[0] != a || jump.args[1] > MAX_TARGET {
                        continue;
                    }
                    let test = match inst.op {
                        Op::Lt => F_LT_JF,
                        Op::Le => F_LE_JF,
                        Op::Gt => F_GT_JF,
                        Op::Ge => F_GE_JF,
                        Op::StrictEq => F_STRICT_EQ_JF,
                        _ => F_EQ_JF,
                    };
                    with(test + sense, u64::from(jump.args[1]) << TARGET_SHIFT)
                }
                Op::LoadGlobal if next(i + 1, Op::CheckBinding) && code[i + 1].args[0] == a => {
                    with(
                        F_GLOBAL_CHECK,
                        u64::from(code[i + 1].args[1]) << STASH_SHIFT,
                    )
                }
                Op::LoadCell if next(i + 1, Op::CheckBinding) && code[i + 1].args[0] == a => {
                    with(F_CELL_CHECK, u64::from(code[i + 1].args[1]) << 32)
                }
                Op::LoadUpvalue if next(i + 1, Op::LoadCell) && code[i + 1].args[1] == a => {
                    let cell = code[i + 1].args[0];
                    // The checked sentinel's index and one, or zero for none.
                    let check = if next(i + 2, Op::CheckBinding) && code[i + 2].args[0] == cell {
                        code[i + 2].args[1] + 1
                    } else {
                        0
                    };
                    if u64::from(check) > OPERAND_MASK {
                        continue;
                    }
                    with(
                        F_UPVALUE_CELL,
                        u64::from(cell) << 32 | u64::from(check) << STASH_SHIFT,
                    )
                }
                Op::LoadInt if next(i + 1, Op::Add) || next(i + 1, Op::Increment) => {
                    with(F_INT_ADD, 0)
                }
                Op::LoadInt
                    if bitwise
                        && plain.get(i + 1) == Some(&true)
                        && matches!(
                            code[i + 1].op,
                            Op::BitAnd | Op::BitOr | Op::BitXor | Op::Shl | Op::Shr | Op::UShr
                        ) =>
                {
                    with(F_INT_BITWISE, 0)
                }
                Op::Move | Op::LoadUndef if next(i + 1, Op::Move) => {
                    let [to, from, ..] = code[i + 1].args;
                    let form = if inst.op == Op::Move {
                        F_MOVE_MOVE
                    } else {
                        F_UNDEF_MOVE
                    };
                    with(form, u64::from(to) << 32 | u64::from(from) << MOVE_SHIFT)
                }
                Op::CheckFuel if next(i + 1, Op::Jump) => {
                    with(F_FUEL_JUMP, u64::from(code[i + 1].args[0]) << 20)
                }
                _ => continue,
            };
            debug_assert_eq!(fused.scalar().0, word);
            words[i] = fused;
        }
    }

    /// How many instructions after its first a word at `index` completed,
    /// when its dispatch in a paid block left the index at `pc`.
    #[cfg(debug_assertions)]
    pub(super) fn fused_after(self, index: u32, pc: u32) -> u32 {
        match self.0 as u8 {
            F_LT_JF..=F_EQ_JT | F_FUEL_JUMP => 1,
            FUSED..REDUCTION => pc - index - 1,
            _ => 0,
        }
    }

    /// Seeded: the second copy of a fused copy, made whatever the fuel.
    #[cfg(test)]
    pub(super) fn seeded_second_copy(self, regs: &mut [V]) {
        if matches!(self.0 as u8, F_MOVE_MOVE | F_UNDEF_MOVE) {
            regs[self.c()] = regs[(self.0 >> MOVE_SHIFT) as usize & OPERAND_MASK as usize];
        }
    }

    /// The word of the instruction at this word's index: a fused word's
    /// first instruction, any other word itself.
    #[inline(always)]
    pub(super) fn scalar(self) -> Self {
        let opcode = self.0 as u8;
        if !(FUSED..REDUCTION).contains(&opcode) {
            return self;
        }
        let (first, bits) = SCALAR[(opcode - FUSED) as usize];
        Self((self.0 & ((1 << bits) - 1) & !0xff) | u64::from(first))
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
        let this = self.scalar();
        let op = Op::decode(this.0 as u8).unwrap();
        if IMMEDIATE[op as usize] {
            let (reg, imm) = (this.a() as u32, this.imm());
            let args = match op {
                Op::Jump => [imm, 0, 0, 0, 0],
                Op::StoreGlobal => [imm, reg, 0, 0, 0],
                _ => [reg, imm, 0, 0, 0],
            };
            return Instruction { op, args };
        }
        Instruction {
            op,
            args: [
                this.a() as u32,
                this.b() as u32,
                this.c() as u32,
                (this.0 >> 44) as u8 as u32,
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
    pub(super) fn reads_strings(self) -> bool {
        matches!(self.0 as u8, STRICT_EQ | TYPE_OF)
    }

    /// Strict equality of two strings, and `typeof` where the turn already
    /// holds the name: the destination, the answer, and the fuel the general
    /// path takes beyond the instruction's own unit. Strings longer than one
    /// batch, a proxy and a name not yet made are left to the general path.
    /// A comparison's surcharge is checked against `left`, the fuel the run
    /// has not taken, before any byte is compared: an answer whose fuel
    /// exceeds `left` is not computed, and the run ends short of it.
    /// `pending` tells the work law what is paid and done, with the fuel
    /// the run has taken but not yet debited.
    #[inline(never)]
    pub(super) fn step_string(
        self,
        regs: &[V],
        heap: &Heap,
        names: Option<&Names>,
        left: u64,
        #[cfg(debug_assertions)] pending: work::Pending<'_>,
        #[cfg(test)] late: bool,
    ) -> Option<(usize, V, u64)> {
        match self.0 as u8 {
            STRICT_EQ => {
                let (x, y) = (regs[self.b()], regs[self.c()]);
                let first = heap.record_bytes(x, K::String).ok()?;
                let second = heap.record_bytes(y, K::String).ok()?;
                // One string is equal to itself and two of different lengths
                // are unequal, both free; two of one length are paid for,
                // then compared.
                if x == y || first.len() != second.len() {
                    return Some((self.a(), V::bool(x == y), 0));
                }
                if first.len() > work::BATCH {
                    return None;
                }
                let fuel = work::fuel(first.len());
                // Seeded: the bytes are compared before the fuel is checked.
                #[cfg(test)]
                if late {
                    #[cfg(debug_assertions)]
                    pending.doing(first.len());
                    std::hint::black_box(first == second);
                }
                if fuel > left {
                    return Some((self.a(), V::UNDEFINED, fuel));
                }
                #[cfg(debug_assertions)]
                pending.paid(fuel, first.len());
                Some((self.a(), V::bool(first == second), fuel))
            }
            TYPE_OF => {
                let name = type_name(regs[self.b()])?.as_bytes();
                let v = names?.get(strings::name_hash(name))?;
                (heap.record_bytes(v, K::String).ok()? == name).then_some((
                    self.a(),
                    v,
                    name.len() as u64,
                ))
            }
            _ => None,
        }
    }

    /// Whether the word is a computed read or `in`, whose key the general
    /// path converts and roots.
    #[inline(always)]
    pub(super) fn computed_read(self) -> bool {
        matches!(self.0 as u8, GET_ELEM | HAS_PROPERTY)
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

    /// One dispatch of this word, whose opcode is `opcode`: a caller that
    /// knows the opcode as it compiles gets that arm alone. Unpaid, each
    /// instruction after a fused word's first runs if a unit is left and
    /// takes it. `PAID`, the block's charge has been taken where control
    /// entered it: every instruction of the word runs, `left` is read and
    /// written only where a jump enters the next block, which pays that
    /// block's charge or ends `Short` with the jump made and nothing taken.
    /// Unpaid, a word that ends in a jump answers `Jump`.
    #[inline(always)]
    pub(super) fn step<const PAID: bool>(
        self,
        opcode: u8,
        regs: &mut Registers<'_>,
        upvals: &[V],
        globals: &mut [V],
        heap: &Heap,
        closure: V,
        argc: usize,
        constants: &[Literal],
        code: &[Cell],
        pc: &mut u32,
        left: &mut u64,
        #[cfg(test)] confused: bool,
    ) -> Step {
        let a = self.a();
        let b = self.b();
        // Whether a fused word's next instruction runs.
        macro_rules! more {
            () => {
                PAID || *left != 0
            };
        }
        // That instruction's unit, which a paid block has already given.
        macro_rules! take {
            () => {
                if !PAID {
                    *left -= 1;
                }
            };
        }
        // After a jump: the charge of the block control now stands at.
        macro_rules! enter {
            () => {{
                if PAID {
                    let charge = u64::from(code[*pc as usize].charge);
                    if *left < charge {
                        return Step::Short;
                    }
                    *left -= charge;
                    return Step::Done;
                }
                return Step::Jump;
            }};
        }
        // A fused comparison: the test's register, then the branch on it.
        macro_rules! test_jump {
            ($test:expr, $sense:expr) => {{
                let test: bool = $test;
                regs[a] = V::bool(test);
                if more!() {
                    take!();
                    *pc = if test == $sense {
                        (self.0 >> TARGET_SHIFT) as u32
                    } else {
                        *pc + 1
                    };
                    enter!();
                }
                return Step::Done;
            }};
        }
        macro_rules! compare {
            ($op:ident) => {{
                let (Some(x), Some(y)) = (regs[b].as_number(), regs[self.c()].as_number()) else {
                    return Step::Leave;
                };
                number_binary(Op::$op, x, y) == V::bool(true)
            }};
        }
        macro_rules! equal {
            ($equal:ident) => {{
                let Some(equal) = $equal(regs[b], regs[self.c()]) else {
                    return Step::Leave;
                };
                equal
            }};
        }
        macro_rules! numeric {
            ($op:ident) => {{
                let (Some(x), Some(y)) = (regs[b].as_number(), regs[self.c()].as_number()) else {
                    return Step::Leave;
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
                    return Step::Leave;
                };
                word
            }
            // The reserved globals record their publication on the general path.
            STORE_GLOBAL => {
                let global = self.imm() as usize;
                if (2..=4).contains(&global) {
                    return Step::Leave;
                }
                globals[global] = regs[a];
                return Step::Done;
            }
            LOAD_UPVALUE => {
                if !upvals.is_empty() {
                    upvals[b]
                } else {
                    let Some(v) = record_word(heap, closure, K::Closure, 1 + b) else {
                        return Step::Leave;
                    };
                    v
                }
            }
            LOAD_CELL => {
                let Some(v) = record_word(heap, regs[b], K::Cell, 0) else {
                    return Step::Leave;
                };
                v
            }
            MOVE => regs[b],
            CHECK_BINDING => {
                return if regs[a] != globals[b] {
                    Step::Done
                } else {
                    Step::Leave
                }
            }
            CHECK_FUEL => return Step::Done,
            JUMP => {
                *pc = self.imm();
                enter!();
            }
            JUMP_IF_FALSE | JUMP_IF_TRUE => {
                let test = regs[a].as_bool();
                // Seeded: an integer's tag is read as a boolean's.
                #[cfg(test)]
                let test = match regs[a].bits() {
                    bits if confused && bits >> 32 == V::int(0).bits() >> 32 => Some(bits & 1 == 1),
                    _ => test,
                };
                let Some(test) = test else {
                    return Step::Leave;
                };
                if test == (opcode == JUMP_IF_TRUE) {
                    *pc = self.imm();
                }
                enter!();
            }
            TO_NUMBER | TO_NUMERIC => {
                let Some(n) = regs[b].as_number() else {
                    return Step::Leave;
                };
                V::number(n)
            }
            NOT => {
                let Some(test) = truthy(regs[b]) else {
                    return Step::Leave;
                };
                V::bool(!test)
            }
            STRICT_EQ => {
                let Some(equal) = strictly_equal(regs[b], regs[self.c()]) else {
                    return Step::Leave;
                };
                V::bool(equal)
            }
            IS_OBJECT => V::bool(regs[b].is_object()),
            ARGUMENT_COUNT => V::number(argc.saturating_sub(1) as f64),
            LAZY_ARRAY_LEN => {
                let value = regs[b];
                if value == V::UNDEFINED {
                    V::int(0)
                } else if let Some(len) = heap.dense_array_length(value) {
                    V::number(len as f64)
                } else {
                    return Step::Leave;
                }
            }
            ADD | INCREMENT => numeric!(Add),
            SUB | DECREMENT => numeric!(Sub),
            MUL => numeric!(Mul),
            DIV => numeric!(Div),
            MOD => numeric!(Mod),
            LT => numeric!(Lt),
            LE => numeric!(Le),
            GT => numeric!(Gt),
            GE => numeric!(Ge),
            F_LT_JF => test_jump!(compare!(Lt), false),
            F_LT_JT => test_jump!(compare!(Lt), true),
            F_LE_JF => test_jump!(compare!(Le), false),
            F_LE_JT => test_jump!(compare!(Le), true),
            F_GT_JF => test_jump!(compare!(Gt), false),
            F_GT_JT => test_jump!(compare!(Gt), true),
            F_GE_JF => test_jump!(compare!(Ge), false),
            F_GE_JT => test_jump!(compare!(Ge), true),
            F_STRICT_EQ_JF => test_jump!(equal!(strictly_equal), false),
            F_STRICT_EQ_JT => test_jump!(equal!(strictly_equal), true),
            F_EQ_JF => test_jump!(equal!(loosely_equal), false),
            F_EQ_JT => test_jump!(equal!(loosely_equal), true),
            // A global and its binding check, which passes unless the value
            // is the sentinel; a failing check is left to its own word.
            F_GLOBAL_CHECK => {
                let v = globals[self.imm() as usize];
                regs[a] = v;
                if more!() && v != globals[(self.0 >> STASH_SHIFT) as usize] {
                    take!();
                    *pc += 1;
                }
                return Step::Done;
            }
            F_CELL_CHECK => {
                let Some(v) = record_word(heap, regs[b], K::Cell, 0) else {
                    return Step::Leave;
                };
                regs[a] = v;
                if more!() && v != globals[self.c()] {
                    take!();
                    *pc += 1;
                }
                return Step::Done;
            }
            // A captured variable's cell, the cell's word, and its check.
            F_UPVALUE_CELL => {
                let cell = if !upvals.is_empty() {
                    upvals[b]
                } else {
                    let Some(cell) = record_word(heap, closure, K::Closure, 1 + b) else {
                        return Step::Leave;
                    };
                    cell
                };
                regs[a] = cell;
                if !more!() {
                    return Step::Done;
                }
                let Some(v) = record_word(heap, cell, K::Cell, 0) else {
                    return Step::Done;
                };
                regs[self.c()] = v;
                take!();
                *pc += 1;
                let check = (self.0 >> STASH_SHIFT) as usize;
                if check != 0 && more!() && v != globals[check - 1] {
                    take!();
                    *pc += 1;
                }
                return Step::Done;
            }
            // An integer, then the sum the next word names.
            F_INT_ADD => {
                regs[a] = V::int(self.imm() as i32);
                if !more!() {
                    return Step::Done;
                }
                let sum = code[*pc as usize].word;
                let (Some(x), Some(y)) = (regs[sum.b()].as_number(), regs[sum.c()].as_number())
                else {
                    return Step::Done;
                };
                regs[sum.a()] = number_binary(Op::Add, x, y);
                take!();
                *pc += 1;
                return Step::Done;
            }
            F_FUEL_JUMP => {
                if more!() {
                    take!();
                    *pc = self.imm();
                    enter!();
                }
                return Step::Done;
            }
            // An integer, then the bitwise operator the next word names.
            F_INT_BITWISE => {
                regs[a] = V::int(self.imm() as i32);
                if !more!() {
                    return Step::Done;
                }
                let next = code[*pc as usize].word;
                let (Some(x), Some(y)) = (regs[next.b()].as_number(), regs[next.c()].as_number())
                else {
                    return Step::Done;
                };
                regs[next.a()] = bitwise(next.0 as u8, x, y);
                take!();
                *pc += 1;
                return Step::Done;
            }
            // A copy or `undefined`, then the copy the high bits name.
            F_MOVE_MOVE | F_UNDEF_MOVE => {
                regs[a] = if opcode == F_MOVE_MOVE {
                    regs[b]
                } else {
                    V::UNDEFINED
                };
                if more!() {
                    regs[self.c()] = regs[(self.0 >> MOVE_SHIFT) as usize & OPERAND_MASK as usize];
                    take!();
                    *pc += 1;
                }
                return Step::Done;
            }
            _ => return Step::Leave,
        };
        regs[a] = v;
        Step::Done
    }
}

impl Word {
    /// The span cases `step` leaves out, so the hottest opcodes' loop stays
    /// small: a jump on a value that is not a boolean, loose equality, the
    /// bitwise operators and resolved core helpers. Before fuel schedule 7
    /// (`bitwise` false) the bitwise operators take the general path, which
    /// reserves a root for each operand as it did then.
    #[inline(never)]
    pub(super) fn step_rare(
        self,
        regs: &mut [V],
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
    heap::word_at(heap.record_bytes(v, kind).ok()?, i).ok()
}

/// ToInt32 of a number: a 32-bit integer is itself, and any other number is
/// truncated modulo 2^32.
#[inline(always)]
pub(super) fn int32(v: f64) -> i32 {
    let i = v as i32;
    if f64::from(i) == v {
        i
    } else {
        wrapped(v)
    }
}

#[cold]
#[inline(never)]
pub(super) fn wrapped(v: f64) -> i32 {
    (v.trunc() % 4294967296.) as i64 as i32
}

/// The name `typeof` answers for a value, or `None` for a proxy, which
/// answers as its target does.
#[inline(always)]
pub(super) fn type_name(v: V) -> Option<&'static str> {
    Some(if v.native().is_some() || v.typed_id().is_some() {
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
            Some((K::BigInt, _)) => "bigint",
            Some((K::Proxy, _)) => return None,
            Some((K::Closure | K::Class | K::NativeFn | K::BuiltinFn | K::BoundFn, _)) => {
                "function"
            }
            Some((K::Symbol, _)) => "symbol",
            _ => "object",
        }
    })
}

/// A value's truth when no record need be read: a string's length and a
/// BigInt's value are left to the general path.
#[inline(always)]
pub(super) fn truthy(v: V) -> Option<bool> {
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
    let (i, j) = (int32(x), int32(y));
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

#[path = "words.rs"]
mod words;
pub(super) use words::{Paid, Registers};

#[cfg(test)]
#[path = "fusion_tests.rs"]
mod fusion_tests;
