//! Blocks paid where control enters them (LLP 1189 E1, E5, §12.3).
//!
//! A run of paid blocks begins wherever the loop stands at a word this
//! module has an arm for. The charge beside the word at `pc` is taken if
//! the fuel left covers it, and the block's words then run with no count
//! kept: the fuel at any moment is what is left and the block's words not
//! yet run, which is what a unit an instruction leaves. A jump takes the
//! charge of the block it enters. The run ends where a word needs another
//! path, whose unit and those of the words after it in its block are given
//! back, or where the fuel left cannot pay for a block; the loop goes on
//! from there a unit an instruction, so a turn ends on the instruction it
//! would have ended on, with every unit spent.
//!
//! The run holds the realm exclusively, so beside the words `Word::step`
//! completes on registers and globals alone it completes a call of a
//! closure, a return to a caller in the same run, a read or a store its
//! site remembers, and the reads the loop completes (`arms.rs`). A call
//! gives back the units of its block after it and takes the charge of the
//! callee's first block; a return takes the charge of the block it lands
//! in; neither ends the run. A read's or a store's surcharge is taken from
//! the fuel left.
//!
//! Where an optimized build makes a call in tail position to a function of
//! the same signature a jump (x86-64 and arm64), each word's dispatch is a
//! function of the opcode it was compiled for and ends by calling the next
//! word's through a table. No more than `SLICE` units' worth of words are
//! dispatched that way before the calls return, so the native stack is
//! bounded whether or not the build makes those calls jumps. Every other
//! build walks the words in a `match` loop. Both are `Word::step`'s text.
use super::*;
use crate::{heap::Run, verify, vm::Control, Realm};
use exact_js_vm_api::Host;
use std::marker::PhantomData;
use std::ops::{Index, IndexMut};

/// A function's registers: the window of the register file that begins at
/// its frame's base, as one pointer. `Word::step` reads and writes a
/// register through it with no bounds check; the bound is checked once,
/// where the window is made.
pub(crate) struct Registers<'a> {
    first: *mut V,
    #[cfg(debug_assertions)]
    registers: usize,
    file: PhantomData<&'a mut [V]>,
}

impl<'a> Registers<'a> {
    /// The window of a function of `registers` registers over `regs`, the
    /// file from its frame's base, which holds at least that many.
    #[inline(always)]
    pub(crate) fn new(regs: &'a mut [V], registers: usize) -> Self {
        assert!(registers <= regs.len());
        Self {
            first: regs.as_mut_ptr(),
            #[cfg(debug_assertions)]
            registers,
            file: PhantomData,
        }
    }

    /// The window of a function of `registers` registers that begins at
    /// `base` of `file`, for a run of paid blocks, which holds the file
    /// through its realm and makes the window again wherever the file's
    /// length changes.
    #[inline(always)]
    fn at(file: &mut Vec<V>, base: usize, registers: usize) -> Self {
        assert!(base <= file.len() && registers <= file.len() - base);
        Self {
            first: file.as_mut_ptr().wrapping_add(base),
            #[cfg(debug_assertions)]
            registers,
            file: PhantomData,
        }
    }
}

impl Index<usize> for Registers<'_> {
    type Output = V;
    #[inline(always)]
    #[allow(unsafe_code)]
    fn index(&self, register: usize) -> &V {
        #[cfg(debug_assertions)]
        assert!(register < self.registers);
        // SAFETY: `register` is below the function's `registers`, and the
        // window was checked to hold that many where it was made: by `new`
        // of a file borrowed for as long as the window lives, or by `at`
        // of the realm's file, whose length a run of paid blocks changes
        // only in a call or a return (`Paid::call`, `Paid::back`), each of
        // which makes its window again before another register is read; no
        // reference to the file's registers outlives the arm that made it.
        // `Word::step` and the arms index a window only by a register
        // operand of a word of its function held in the register or
        // immediate format, or of the word after it where `Word::fuse`
        // found that one in such a format too; the verifier admits an
        // operand read as a register only below `registers`.
        unsafe { &*self.first.add(register) }
    }
}

impl IndexMut<usize> for Registers<'_> {
    #[inline(always)]
    #[allow(unsafe_code)]
    fn index_mut(&mut self, register: usize) -> &mut V {
        #[cfg(debug_assertions)]
        assert!(register < self.registers);
        // SAFETY: as `index`; the window is borrowed exclusively.
        unsafe { &mut *self.first.add(register) }
    }
}

/// The units of fuel one descent through the table of handlers holds, so
/// the words it dispatches before its calls return: the bound on the native
/// stack of a build that keeps a handler's frame for the next. A descent
/// pays for its first block from them and for each block after it where
/// control enters; a call gives back units the descent paid; a surcharge
/// they do not cover ends the descent (`Paid::pay_beyond`); and a block of
/// more words than this is walked in a loop, which keeps no frame.
const SLICE: u64 = 256;

/// A run of paid blocks: the realm, held exclusively, and the running
/// frame's function, read again where a call or a return changes it.
pub(crate) struct Paid<'a> {
    pub(super) realm: &'a mut Realm,
    pub(super) p: &'a verify::Program,
    /// The frames below the first this run may return from.
    pub(super) boundary: usize,
    /// Whether the run completes calls and returns.
    pub(super) windows: bool,
    pub(super) func: u32,
    pub(super) body: &'a verify::Body,
    pub(super) code: &'a [Cell],
    pub(super) base: usize,
    pub(super) closure: V,
    pub(super) argc: usize,
    /// The fuel of this descent not yet taken, and the fuel beyond it.
    pub(super) left: u64,
    pub(super) beyond: u64,
    /// The next instruction.
    pub(super) pc: u32,
    /// The realm's charge less its registers' and its frames', from the
    /// first call or computed read that asks it: a call and a return move
    /// only those two terms.
    pub(super) sum: Option<usize>,
    /// Whether the word the run stands at is the loop's to complete.
    pub(super) for_loop: bool,
    /// What the realm had left when its fuel was last debited.
    pub(super) entry: u64,
    /// A seeded defect (`Realm::word_seed`), or 0.
    #[cfg(test)]
    pub(super) seed: u8,
}

impl<'a> Paid<'a> {
    /// Runs the realm's running frame, and the frames its calls and returns
    /// reach, from the index its record holds: paid blocks, and where a
    /// word needs the general path, that instruction from here, with its
    /// unit taken and the frame's record past it as the loop leaves them.
    /// It debits what it took, which is what a unit an instruction would
    /// have taken. It ends where the general path answers anything but to
    /// go on, with that answer, the instruction's function and the index
    /// past it; or with nothing, the running frame's record at a word that
    /// is the loop's to complete (a reduction, a computed store the realm
    /// remembers) or at a block the fuel left cannot pay for. It is a
    /// function of its own: the loop holds none of its text, and an
    /// instruction on the general path nests this frame and no word's.
    #[inline(never)]
    pub(crate) fn run(
        realm: &'a mut Realm,
        p: &'a verify::Program,
        boundary: usize,
        windows: bool,
        host: &mut dyn Host,
        #[cfg(test)] seed: u8,
    ) -> Option<(Run<Control>, u32, u32)> {
        let entry = realm.remaining;
        if entry == 0 {
            return None;
        }
        let body = &p.functions[realm.frames.last().unwrap().func as usize];
        let mut paid = Paid {
            realm,
            p,
            boundary,
            windows,
            func: 0,
            body,
            code: &body.code,
            base: 0,
            closure: V::UNDEFINED,
            argc: 0,
            left: 0,
            beyond: 0,
            pc: 0,
            sum: None,
            for_loop: false,
            entry,
            #[cfg(test)]
            seed,
        };
        paid.pc = paid.reload();
        let mut left = entry;
        loop {
            let at = paid.pc;
            let charge = u64::from(paid.code[at as usize].charge);
            // Seeded: a block the fuel left cannot pay for runs, and takes
            // what is left where it ends.
            #[cfg(test)]
            let late = seed == 1 && left < charge;
            #[cfg(test)]
            let charge = if late { left } else { charge };
            #[cfg(not(test))]
            let late = false;
            if left < charge {
                break;
            }
            let slice = left.min(SLICE.max(charge));
            paid.left = slice - charge;
            paid.beyond = left - slice;
            let regs = paid.window();
            let leave = paid.descend(regs, at, charge <= SLICE);
            left = paid.left + paid.beyond;
            if !leave {
                if late {
                    break;
                }
                continue;
            }
            // A word no arm completed, with nothing changed: its unit and
            // those of the words after it in its block come back. Seeded:
            // the word's alone, or none of a block that ran unpaid.
            let index = paid.pc;
            let word = paid.code[index as usize].word.scalar();
            let unrun = u64::from(paid.code[index as usize].charge);
            #[cfg(test)]
            let unrun = match seed {
                3 => 1,
                _ if late => 0,
                _ => unrun,
            };
            left += unrun;
            if late
                || left == 0
                || paid.for_loop
                || word.reduction_index().is_some()
                || word.opcode() == SET_ELEM
            {
                break;
            }
            // The general path, as the loop reaches it: the instruction's
            // unit, the fuel debited, the frame's record past it.
            left -= 1;
            let taken = paid.taken(left);
            let realm = &mut *paid.realm;
            let _ = realm.spend(taken);
            #[cfg(test)]
            {
                realm.block_debits += 1;
            }
            realm.frames.last_mut().unwrap().pc = index + 1;
            let inst = paid.body.unpack(word);
            #[cfg(debug_assertions)]
            {
                let counts = &realm.state.counts;
                crate::counts::bump(&counts.ops[word.opcode() as usize], 1);
                crate::counts::bump(&counts.general[inst.op as usize], 1);
                crate::counts::bump(&counts.paid_general, 1);
            }
            let scratch = realm.roots.len();
            let step = realm.execute(inst, host);
            realm.roots.truncate(scratch);
            if !matches!(step, Ok(Control::Next)) {
                return Some((step, paid.func, index + 1));
            }
            paid.entry = realm.remaining;
            left = paid.entry;
            paid.sum = None;
            paid.pc = paid.reload();
        }
        // What the run took is no more than the realm had left.
        let taken = paid.taken(left);
        let realm = paid.realm;
        let _ = realm.spend(taken);
        #[cfg(test)]
        {
            realm.block_debits += 1;
        }
        realm.frames.last_mut().unwrap().pc = paid.pc;
        None
    }

    /// The fuel the run has taken when it holds `left`. Nothing gives back
    /// more than was taken but a seeded defect, which the judge refuses by
    /// its reading.
    #[inline(always)]
    pub(super) fn taken(&self, left: u64) -> u64 {
        #[cfg(test)]
        if self.seed != 0 {
            return self.entry.saturating_sub(left);
        }
        self.entry - left
    }

    /// The realm's running frame becomes the run's; the index its record
    /// holds.
    #[inline(always)]
    pub(super) fn reload(&mut self) -> u32 {
        let frame = self.realm.frames.last().unwrap();
        let p = self.p;
        let body = &p.functions[frame.func as usize];
        (self.func, self.base) = (frame.func, frame.base());
        (self.closure, self.argc) = (frame.closure, frame.argc());
        self.body = body;
        self.code = &body.code;
        frame.pc
    }

    /// The running frame's window.
    #[inline(always)]
    pub(super) fn window(&mut self) -> Registers<'static> {
        Registers::at(
            &mut self.realm.regs,
            self.base,
            self.body.registers as usize,
        )
    }

    /// The words from `at`, whose block is paid for, until one needs
    /// another path (true: `pc` names it) or the fuel of this descent
    /// cannot pay for a block (false: `pc` is its start). `table`: that
    /// block holds no more words than a slice, so the table of handlers
    /// may run it where the build has one.
    #[inline(always)]
    fn descend(&mut self, regs: Registers<'_>, at: u32, table: bool) -> bool {
        let _ = table;
        #[cfg(all(
            not(debug_assertions),
            any(target_arch = "x86_64", target_arch = "aarch64")
        ))]
        {
            // A seeded realm walks its words, where the defects are.
            #[cfg(test)]
            let table = table && self.seed == 0;
            if table {
                let word = self.code[at as usize].word;
                return HANDLERS[word.opcode() as usize](self, regs, at + 1, word);
            }
        }
        self.walk(regs, at)
    }

    /// `descend` in a loop: every word's arm chosen by a `match`.
    fn walk(&mut self, mut regs: Registers<'_>, mut pc: u32) -> bool {
        loop {
            let index = pc;
            let word = self.code[pc as usize].word;
            pc += 1;
            let opcode = word.opcode();
            let first = word.scalar().opcode();
            let mut step = Step::Leave;
            if SCALAR_ARM[opcode as usize] {
                step = self.scalar(opcode, word, &mut regs, &mut pc);
            }
            #[cfg(debug_assertions)]
            let fused = if step == Step::Leave {
                0
            } else {
                word.fused_after(index, pc)
            };
            #[cfg(debug_assertions)]
            let code = self.code;
            if step == Step::Leave && REALM_ARM[first as usize] {
                step = self.arm(first, word.scalar(), &mut regs, &mut pc);
            }
            if step == Step::Leave {
                #[cfg(debug_assertions)]
                crate::counts::bump(&self.realm.state.counts.paid_left[first as usize], 1);
                self.pc = index;
                return true;
            }
            #[cfg(debug_assertions)]
            {
                let counts = &self.realm.state.counts;
                crate::counts::bump(&counts.ops[first as usize], 1);
                for at in index + 1..=index + fused {
                    let opcode = code[at as usize].word.scalar().opcode();
                    crate::counts::bump(&counts.ops[opcode as usize], 1);
                    crate::counts::bump(&counts.fused, 1);
                }
                crate::counts::bump(&counts.paid, 1 + u64::from(fused));
            }
            // Seeded: a jump lands one word past its target.
            #[cfg(test)]
            if self.seed == 2
                && matches!(opcode, JUMP | F_FUEL_JUMP)
                && (pc as usize) + 1 < self.code.len()
            {
                pc += 1;
            }
            if step == Step::Short {
                self.pc = pc;
                return false;
            }
        }
    }

    /// `Word::step`'s arm for `opcode`, over the realm's globals and heap.
    #[inline(always)]
    fn scalar(&mut self, opcode: u8, word: Word, regs: &mut Registers<'_>, pc: &mut u32) -> Step {
        let realm = &mut *self.realm;
        // A callback's captures are its caller's registers, below its own.
        let upvals: &[V] = match self.closure.as_number() {
            Some(at) => realm.regs.get(at as usize..self.base).unwrap_or(&[]),
            None => &[],
        };
        word.step::<true>(
            opcode,
            regs,
            upvals,
            &mut realm.state.globals,
            &realm.state.heap,
            self.closure,
            self.argc,
            &self.p.constants,
            self.code,
            pc,
            &mut self.left,
            #[cfg(test)]
            false,
        )
    }
}

/// The opcodes `Word::step` has an arm for, given to `$with`.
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

/// The opcodes `Paid::arm` has an arm for, which needs the realm: a word
/// `Word::step` has an arm for too comes here where that arm leaves.
macro_rules! realm_arms {
    ($with:ident) => {
        $with!(
            CALL,
            CALL_METHOD,
            WIDE,
            RETURN,
            STORE_CELL,
            IS_FORWARDING_THUNK,
            GET_PROP,
            SET_PROP,
            JUMP_IF_FALSE,
            JUMP_IF_TRUE,
            EQ,
            BIT_AND,
            BIT_OR,
            BIT_XOR,
            SHL,
            SHR,
            USHR,
            CORE_GLOBAL,
            LOAD_CONST,
            STRICT_EQ,
            TYPE_OF,
            GET_ELEM,
            HAS_PROPERTY,
        )
    };
}

const SCALAR_ARM: [bool; 256] = {
    let mut table = [false; 256];
    macro_rules! mark {
        ($($opcode:ident),+ $(,)?) => {
            $(table[$opcode as usize] = true;)+
        };
    }
    stepped!(mark);
    table
};

pub(super) const REALM_ARM: [bool; 256] = {
    let mut table = [false; 256];
    macro_rules! mark {
        ($($opcode:ident),+ $(,)?) => {
            $(table[$opcode as usize] = true;)+
        };
    }
    realm_arms!(mark);
    table
};

/// Whether a run of paid blocks has an arm for an instruction's opcode.
#[cfg(test)]
pub(crate) fn has_arm(opcode: u8) -> bool {
    SCALAR_ARM[opcode as usize] || REALM_ARM[opcode as usize]
}

/// The opcode of a word's first instruction: a fused word's, or its own.
const fn first(opcode: u8) -> u8 {
    if opcode >= FUSED && opcode < REDUCTION {
        SCALAR[(opcode - FUSED) as usize].0
    } else {
        opcode
    }
}

/// A word's dispatch: the run's state, the function's window, the index
/// after the word, and the word. It answers whether the run ended at a word
/// that did nothing, which `Paid::pc` then names.
#[cfg(all(
    not(debug_assertions),
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
type Handler = for<'a, 'b, 'c> fn(&'a mut Paid<'b>, Registers<'c>, u32, Word) -> bool;

/// The dispatch of a word whose opcode is `OP`: `Word::step`'s arm for it,
/// the realm's where that leaves, then the next word's dispatch, a call in
/// tail position that the build makes a jump.
#[cfg(all(
    not(debug_assertions),
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
#[allow(unsafe_code)]
fn handler<const OP: u8>(
    paid: &mut Paid<'_>,
    mut regs: Registers<'_>,
    pc: u32,
    word: Word,
) -> bool {
    let mut at = pc;
    let mut step = Step::Leave;
    if SCALAR_ARM[OP as usize] {
        step = paid.scalar(OP, word, &mut regs, &mut at);
    }
    if step == Step::Leave && REALM_ARM[first(OP) as usize] {
        step = paid.arm(first(OP), word.scalar(), &mut regs, &mut at);
    }
    match step {
        Step::Done | Step::Jump => {
            // SAFETY: `at` is below the length of the running function's
            // code. The verifier admits a function only if its last
            // instruction is a jump, a return or a throw and every jump's
            // target is one of its instructions; a word that completes
            // leaves the index at a jump's target or just past an
            // instruction that is not the last; a call leaves it at the
            // callee's first instruction, and a return at the index its
            // caller's record holds, which is just past that caller's call.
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

/// The dispatch of a word no arm completes.
#[cfg(all(
    not(debug_assertions),
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
fn leave(paid: &mut Paid<'_>, _: Registers<'_>, pc: u32, _: Word) -> bool {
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
    realm_arms!(arms);
    table
};
