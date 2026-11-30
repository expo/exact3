//! Whether a function's windowed calls may begin their callee's window at
//! the receiver (LLP 1189 §12.4, stage F1).
//!
//! From fuel schedule 8 a `CallMethod` whose receiver register is just below
//! its arguments starts the callee's window at the receiver, so the callee
//! writes every caller register from the receiver up. That is the copying
//! call's behaviour only if none of those registers is read again before it
//! is written: after the call returns, other than its destination, and at
//! the handler a throw out of the call reaches. The verifier proves that by
//! a backward liveness analysis over each function's registers from its
//! lowest windowed receiver up. A function where any such call is not proven
//! makes all its calls copy.
use crate::verify::Instruction;
use exact_js_vm_api::bytecode::{HandlerRange, Op, Operand};

/// The bits of liveness the proof holds for one function before it answers
/// "not proven", so verifying a program takes bounded memory and time.
const LIMIT: u64 = 1 << 24;

/// The steps an analysis of one function takes before it answers "not
/// proven": a step is one word of liveness joined or one handler range
/// examined.
pub(crate) const STEPS: u64 = 1 << 26;

/// The registers a suspension point restores, in the order its state
/// record holds them.
pub(crate) enum Restored {
    /// Those proven live where the point resumes.
    Listed(Vec<u32>),
    /// Past the bound: every register but the two the resumption writes.
    AllBut {
        registers: u32,
        dest: u32,
        mode: u32,
    },
}

/// A point's restored registers in order.
pub(crate) enum Registers<'a> {
    Listed(std::slice::Iter<'a, u32>),
    AllBut(std::ops::Range<u32>, u32, u32),
}

impl Iterator for Registers<'_> {
    type Item = u32;
    #[inline]
    fn next(&mut self) -> Option<u32> {
        match self {
            Self::Listed(list) => list.next().copied(),
            Self::AllBut(range, dest, mode) => range.find(|r| r != dest && r != mode),
        }
    }
}

impl Restored {
    pub(crate) fn len(&self) -> usize {
        match self {
            Self::Listed(list) => list.len(),
            Self::AllBut { registers, .. } => *registers as usize - 2,
        }
    }

    pub(crate) fn iter(&self) -> Registers<'_> {
        match *self {
            Self::Listed(ref list) => Registers::Listed(list.iter()),
            Self::AllBut {
                registers,
                dest,
                mode,
            } => Registers::AllBut(0..registers, dest, mode),
        }
    }

    /// The record word, counted from the first register's, that holds `r`.
    pub(crate) fn position(&self, r: u32) -> Option<usize> {
        match *self {
            Self::Listed(ref list) => list.iter().position(|&listed| listed == r),
            Self::AllBut { dest, mode, .. } if r == dest || r == mode => None,
            Self::AllBut { dest, mode, .. } => {
                Some((r - u32::from(dest < r) - u32::from(mode < r)) as usize)
            }
        }
    }

    /// The register indices this holds.
    #[cfg(test)]
    pub(crate) fn held(&self) -> usize {
        match self {
            Self::Listed(list) => list.len(),
            Self::AllBut { .. } => 0,
        }
    }
}

/// Whether `inst` would begin a window at its receiver.
pub(crate) fn windowed(inst: &Instruction) -> bool {
    inst.op == Op::CallMethod && inst.args[2] + 1 == inst.args[3]
}

/// Registers from `floor` up, one bit each.
struct Set<'a> {
    floor: u32,
    bits: &'a mut [u64],
}
impl Set<'_> {
    fn add(&mut self, r: u32) {
        if let Some(k) = r.checked_sub(self.floor) {
            self.bits[k as usize / 64] |= 1 << (k % 64);
        }
    }
    fn remove(&mut self, r: u32) {
        if let Some(k) = r.checked_sub(self.floor) {
            self.bits[k as usize / 64] &= !(1 << (k % 64));
        }
    }
    /// Whether a register from `from` up is in the set.
    fn any_from(&self, from: u32) -> bool {
        let k = (from - self.floor) as usize;
        let (word, bit) = (k / 64, k % 64);
        self.bits[word] >> bit != 0 || self.bits[word + 1..].iter().any(|&w| w != 0)
    }
}

/// The registers from `floor` up live before each instruction, `words`
/// words an instruction, or `None` past the bound. `steps` counts the
/// steps taken.
fn solve(
    code: &[Instruction],
    handlers: &[HandlerRange],
    floor: u32,
    words: usize,
    steps: &mut u64,
) -> Option<Vec<u64>> {
    let n = code.len();
    if n as u64 * words as u64 * 64 > LIMIT {
        return None;
    }
    let mut live = vec![0u64; n * words];
    let (mut normal, mut thrown) = (vec![0u64; words], vec![0u64; words]);
    let bound = *steps + STEPS;
    loop {
        let mut changed = false;
        for i in (0..n).rev() {
            *steps += outs(
                code,
                handlers,
                floor,
                words,
                &live,
                i,
                &mut normal,
                &mut thrown,
            );
            if *steps > bound {
                return None;
            }
            let inst = &code[i];
            let mut before = Set {
                floor,
                bits: &mut normal,
            };
            let operands = inst.op.operands();
            let written = inst.op.writes_destination() && operands.first() == Some(&Operand::Reg);
            if written {
                before.remove(inst.args[0]);
            }
            for (k, kind) in operands.iter().enumerate() {
                match kind {
                    Operand::Reg if !(written && k == 0) => before.add(inst.args[k]),
                    Operand::Span => {
                        for r in inst.args[k]..inst.args[k] + inst.args[k + 1] {
                            before.add(r);
                        }
                    }
                    _ => {}
                }
            }
            for (b, t) in normal.iter_mut().zip(&thrown) {
                *b |= t;
            }
            let at = &mut live[i * words..(i + 1) * words];
            if at != normal.as_slice() {
                at.copy_from_slice(&normal);
                changed = true;
            }
        }
        if !changed {
            return Some(live);
        }
    }
}

/// The registers live after `i` on its normal edges and on the edges a
/// throw out of it takes, from the live sets at its successors; answers
/// the steps it took.
#[allow(clippy::too_many_arguments)]
fn outs(
    code: &[Instruction],
    handlers: &[HandlerRange],
    floor: u32,
    words: usize,
    live: &[u64],
    i: usize,
    normal: &mut [u64],
    thrown: &mut [u64],
) -> u64 {
    let n = code.len();
    let mut steps = (words + handlers.len()) as u64;
    normal.fill(0);
    thrown.fill(0);
    let inst = &code[i];
    let join = |out: &mut [u64], at: usize| {
        if at < n {
            for (o, l) in out.iter_mut().zip(&live[at * words..(at + 1) * words]) {
                *o |= l;
            }
        }
    };
    match inst.op {
        Op::Jump => join(normal, inst.args[0] as usize),
        Op::JumpIfFalse | Op::JumpIfTrue => {
            join(normal, i + 1);
            join(normal, inst.args[1] as usize);
        }
        Op::Return | Op::Throw => {}
        _ => join(normal, i + 1),
    }
    for h in handlers {
        if (h.start as usize..h.end as usize).contains(&i) {
            // The unwinder writes the thrown value before the handler runs.
            let mut at = vec![0u64; words];
            join(&mut at, h.handler_pc as usize);
            Set {
                floor,
                bits: &mut at,
            }
            .remove(h.catch_reg);
            for (t, a) in thrown.iter_mut().zip(&at) {
                *t |= a;
            }
            steps += words as u64;
        }
    }
    steps
}

/// Whether every windowed call of a function of `registers` registers is
/// proven to leave dead every register its callee's window could write.
pub(crate) fn windows_proven(
    code: &[Instruction],
    handlers: &[HandlerRange],
    registers: u32,
    steps: &mut u64,
) -> bool {
    let Some(floor) = code.iter().filter(|i| windowed(i)).map(|i| i.args[2]).min() else {
        return true;
    };
    let words = ((registers - floor) as usize).div_ceil(64);
    let Some(live) = solve(code, handlers, floor, words, steps) else {
        return false;
    };
    let (mut normal, mut thrown) = (vec![0u64; words], vec![0u64; words]);
    (0..code.len()).filter(|&i| windowed(&code[i])).all(|i| {
        *steps += outs(
            code,
            handlers,
            floor,
            words,
            &live,
            i,
            &mut normal,
            &mut thrown,
        );
        let (receiver, dest) = (code[i].args[2], code[i].args[0]);
        let mut after = Set {
            floor,
            bits: &mut normal,
        };
        after.remove(dest);
        let after_throw = Set {
            floor,
            bits: &mut thrown,
        };
        !after.any_from(receiver) && !after_throw.any_from(receiver)
    })
}

/// For each `Suspend` at `points`, the registers its resumption must
/// restore: those live on an edge out of it, which are the next
/// instruction, where it resumes, and the handler of each range that
/// covers it, where a throw out of a delegate arrives, other than the two
/// it writes on resuming (its received value and kind). A register not
/// restored is dead on each, so it reads `undefined` without any program
/// observing the difference. Past the bound every register is restored,
/// which each point states in three words whatever the function's size.
pub(crate) fn suspension_live(
    code: &[Instruction],
    handlers: &[HandlerRange],
    registers: u32,
    points: &[usize],
    steps: &mut u64,
) -> Vec<Restored> {
    let words = (registers as usize).div_ceil(64).max(1);
    let bound = *steps + STEPS;
    let live = solve(code, handlers, 0, words, steps);
    let (mut normal, mut thrown) = (vec![0u64; words], vec![0u64; words]);
    points
        .iter()
        .map(|&i| {
            let (dest, mode) = (code[i].args[0], code[i].args[1]);
            let all = Restored::AllBut {
                registers,
                dest,
                mode,
            };
            let Some(live) = live.as_ref().filter(|_| *steps <= bound) else {
                return all;
            };
            *steps += outs(code, handlers, 0, words, live, i, &mut normal, &mut thrown);
            if *steps > bound {
                return all;
            }
            let after =
                |r: u32| (normal[r as usize / 64] | thrown[r as usize / 64]) >> (r % 64) & 1;
            Restored::Listed(
                (0..registers)
                    .filter(|&r| r != dest && r != mode && after(r) != 0)
                    .collect(),
            )
        })
        .collect()
}
