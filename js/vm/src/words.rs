//! Blocks paid where control enters them (LLP 1189 E1, E5).
//!
//! A run of the loop begins here. The charge beside the word at `pc` is
//! taken if the fuel left covers it, and the block's words then run with no
//! count kept: the fuel at any moment is what is left and the block's words
//! not yet run, which is what a unit an instruction leaves. A jump takes the
//! charge of the block it enters. The run ends where a word needs another
//! path, whose unit and those of the words after it in its block are given
//! back, or where the fuel left cannot pay for a block; the loop goes on
//! from there a unit an instruction, so a turn ends on the instruction it
//! would have ended on, with every unit spent.
//!
//! The words run in a `match` loop. Where an optimized build makes a call in
//! tail position to a function of the same signature a jump (x86-64 and
//! arm64), a run that outlasts its first few words goes on through a table:
//! each word's dispatch is a function of the opcode it was compiled for and
//! ends by calling the next word's. Both are `Word::step`'s text.
use super::*;

/// What a run of paid blocks reads and leaves.
pub(crate) struct Paid<'a> {
    pub upvals: &'a [V],
    pub globals: &'a mut [V],
    pub heap: &'a Heap,
    pub closure: V,
    pub argc: usize,
    pub constants: &'a [Literal],
    pub code: &'a [Cell],
    /// The fuel not yet taken.
    pub left: u64,
    /// The next instruction.
    pub pc: u32,
    #[cfg(debug_assertions)]
    pub counts: &'a crate::counts::Counts,
    /// A seeded defect (`Realm::word_seed`), or 0.
    #[cfg(test)]
    pub seed: u8,
}

impl<'a> Paid<'a> {
    /// Runs paid blocks from `pc`. It answers whether the run stopped at a
    /// word that needs another path (otherwise it stopped at the start of a
    /// block the fuel left cannot pay for), the fuel not taken, which is
    /// what a unit an instruction would have left there, and that word's
    /// index.
    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn run(self, regs: &mut [V]) -> (bool, u64, u32) {
        let (mut pc, mut left) = (self.pc, self.left);
        let charge = self.code[pc as usize].charge;
        // Seeded: a block the fuel left cannot pay for runs, and takes what
        // is left where it ends.
        #[cfg(test)]
        let late = self.seed == 1 && left < charge;
        #[cfg(test)]
        let charge = if late { left } else { charge };
        if left < charge {
            return (false, left, pc);
        }
        left -= charge;
        #[cfg(all(
            not(debug_assertions),
            any(target_arch = "x86_64", target_arch = "aarch64")
        ))]
        let mut walked = 0;
        let refused = loop {
            #[cfg(all(
                not(debug_assertions),
                any(target_arch = "x86_64", target_arch = "aarch64")
            ))]
            {
                #[cfg(test)]
                let walked = if self.seed != 0 { 0 } else { walked };
                if walked == WALKED {
                    return self.thread(regs, left, pc);
                }
            }
            #[cfg(all(
                not(debug_assertions),
                any(target_arch = "x86_64", target_arch = "aarch64")
            ))]
            {
                walked += 1;
            }
            let index = pc;
            let word = self.code[pc as usize].word;
            pc += 1;
            let step = word.step::<true>(
                word.opcode(),
                regs,
                self.upvals,
                self.globals,
                self.heap,
                self.closure,
                self.argc,
                self.constants,
                self.code,
                &mut pc,
                &mut left,
            );
            if step == Step::Leave {
                // The word's unit and those of the words after it in its
                // block. Seeded: the word's alone, or none of a block that
                // ran unpaid.
                let unrun = self.code[index as usize].charge;
                #[cfg(test)]
                let unrun = match self.seed {
                    3 => 1,
                    _ if late => 0,
                    _ => unrun,
                };
                left += unrun;
                pc = index;
                break true;
            }
            #[cfg(debug_assertions)]
            for at in index..=index + word.fused_after(index, pc) {
                let opcode = self.code[at as usize].word.scalar().opcode();
                crate::counts::bump(&self.counts.ops[opcode as usize], 1);
                if at != index {
                    crate::counts::bump(&self.counts.fused, 1);
                }
            }
            // Seeded: a jump lands one word past its target.
            #[cfg(test)]
            if self.seed == 2 && word.opcode() == JUMP && (pc as usize) + 1 < self.code.len() {
                pc += 1;
            }
            if step == Step::Short {
                break false;
            }
        };
        (refused, left, pc)
    }

    /// The rest of a run through the table of handlers, from the word at
    /// `pc` of a block already paid for.
    #[cfg(all(
        not(debug_assertions),
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    #[inline(always)]
    fn thread(self, regs: &mut [V], left: u64, pc: u32) -> (bool, u64, u32) {
        let mut rest = Paid { left, pc, ..self };
        let word = rest.code[pc as usize].word;
        let refused = HANDLERS[word.opcode() as usize](&mut rest, regs, pc + 1, word);
        if refused {
            rest.left += rest.code[rest.pc as usize].charge;
        }
        (refused, rest.left, rest.pc)
    }
}

/// The words a run takes in its `match` loop before it goes on through the
/// table of handlers: a run that an instruction for another path ends within
/// a few words calls nothing, and a loop that keeps to these words is in the
/// table from its second turn or so.
#[cfg(all(
    not(debug_assertions),
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
const WALKED: u32 = 8;

impl Word {
    /// Whether `Word::step` has an arm for this word's opcode. A run of
    /// paid blocks begins only at such a word.
    #[inline(always)]
    pub(crate) fn stepped(self) -> bool {
        STEPPED[self.opcode() as usize]
    }
}

/// The opcodes `Word::step` has an arm for, given to `$with`. An arm this
/// list leaves out is never run: its words take the loop's other paths.
macro_rules! stepped {
    ($with:ident) => {
        $with!(
            LOAD_INT,
            LOAD_UNDEF,
            LOAD_NULL,
            LOAD_BOOL,
            LOAD_GLOBAL,
            LOAD_CONST,
            STORE_GLOBAL,
            LOAD_UPVALUE,
            LOAD_CELL,
            MOVE,
            CHECK_BINDING,
            CHECK_FUEL,
            JUMP,
            JUMP_IF_FALSE,
            JUMP_IF_TRUE,
            TO_NUMBER,
            TO_NUMERIC,
            NOT,
            STRICT_EQ,
            IS_OBJECT,
            ARGUMENT_COUNT,
            LAZY_ARRAY_LEN,
            ADD,
            INCREMENT,
            SUB,
            DECREMENT,
            MUL,
            DIV,
            MOD,
            LT,
            LE,
            GT,
            GE,
            F_LT_JF,
            F_LT_JT,
            F_LE_JF,
            F_LE_JT,
            F_GT_JF,
            F_GT_JT,
            F_GE_JF,
            F_GE_JT,
            F_STRICT_EQ_JF,
            F_STRICT_EQ_JT,
            F_EQ_JF,
            F_EQ_JT,
            F_GLOBAL_CHECK,
            F_CELL_CHECK,
            F_UPVALUE_CELL,
            F_INT_ADD,
            F_FUEL_JUMP,
            F_INT_BITWISE,
            F_MOVE_MOVE,
            F_UNDEF_MOVE,
        )
    };
}

const STEPPED: [bool; 256] = {
    let mut table = [false; 256];
    macro_rules! mark {
        ($($opcode:ident),+ $(,)?) => {
            $(table[$opcode as usize] = true;)+
        };
    }
    stepped!(mark);
    table
};

/// A word's dispatch: the run's state, the registers, the index after the
/// word, and the word. It answers whether the run ended at a word that did
/// nothing, which `Paid::pc` then names.
#[cfg(all(
    not(debug_assertions),
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
type Handler = for<'a, 'b, 'c> fn(&'a mut Paid<'b>, &'c mut [V], u32, Word) -> bool;

/// The dispatch of a word whose opcode is `OP`: `Word::step`'s arm for it,
/// then the next word's dispatch, a call in tail position that the build
/// makes a jump.
#[cfg(all(
    not(debug_assertions),
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
#[allow(unsafe_code)]
fn handler<const OP: u8>(paid: &mut Paid<'_>, regs: &mut [V], pc: u32, word: Word) -> bool {
    let mut at = pc;
    let step = word.step::<true>(
        OP,
        regs,
        paid.upvals,
        paid.globals,
        paid.heap,
        paid.closure,
        paid.argc,
        paid.constants,
        paid.code,
        &mut at,
        &mut paid.left,
    );
    match step {
        Step::Done => {
            // SAFETY: `at` is below the length. The verifier admits a
            // function only if its last instruction is a jump, a return or
            // a throw and every jump's target is one of its instructions,
            // and a word that completes leaves the index at a jump's target
            // or just past an instruction that is not the last.
            let next = unsafe { paid.code.get_unchecked(at as usize) }.word;
            HANDLERS[next.opcode() as usize](paid, regs, at + 1, next)
        }
        Step::Leave => {
            paid.pc = pc - 1;
            true
        }
        Step::Short => {
            paid.pc = at;
            false
        }
    }
}

/// The dispatch of a word `Word::step` has no arm for.
#[cfg(all(
    not(debug_assertions),
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
fn leave(paid: &mut Paid<'_>, _: &mut [V], pc: u32, _: Word) -> bool {
    paid.pc = pc - 1;
    true
}

#[cfg(all(
    not(debug_assertions),
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
static HANDLERS: [Handler; 256] = {
    let mut table: [Handler; 256] = [leave; 256];
    macro_rules! arms {
        ($($opcode:ident),+ $(,)?) => {
            $(table[$opcode as usize] = handler::<$opcode>;)+
        };
    }
    stepped!(arms);
    table
};
