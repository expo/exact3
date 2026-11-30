//! A verified counted loop can sum an immutable view slice in one dispatch.
//! The scalar words remain available at every entry, bailout and fuel edge.
//! Two forms are recognised: the 27 words the compiler emitted before it
//! read locals in place (a checkpoint's program keeps them), and the 8 it
//! emits now, with no binding check and no temporary copies. From fuel
//! schedule 11 the compiler's register pass may give that form's three
//! temporaries one register.
use crate::{dispatch::Word, verify::Instruction, Realm, K, V};
use exact_js_vm_api::bytecode::Op::{self, *};

const STEPS: usize = 27;
const TEMPS: usize = 14;
/// The words of the loop that reads its locals in place.
const DIRECT_STEPS: usize = 8;

pub(super) struct Reduction {
    pub original: Word,
    index: u32,
    end: u32,
    sum: u32,
    view: u32,
    pub(super) sentinel: u32,
    temps: [u32; TEMPS],
    /// Whether this is the in-place form, whose temporaries are the test,
    /// the element and the step's constant (the first three of `temps`).
    direct: bool,
}

impl Reduction {
    pub(super) fn lower(code: &[Instruction], words: &mut [Word]) -> Vec<Self> {
        let mut reductions = Vec::new();
        for (tail, inst) in code.iter().enumerate() {
            if inst.op != Jump {
                continue;
            }
            let head = inst.args[0] as usize;
            let found = match tail.checked_sub(head) {
                Some(n) if n == STEPS - 1 => {
                    Self::recognize(&code[head..=tail], words[head], tail + 1)
                }
                Some(n) if n == DIRECT_STEPS - 1 => {
                    Self::recognize_direct(&code[head..=tail], words[head], tail + 1)
                }
                _ => None,
            };
            if let Some(reduction) = found {
                words[head] = Word::reduction(reductions.len());
                reductions.push(reduction);
            }
        }
        reductions
    }

    fn recognize(code: &[Instruction], original: Word, exit: usize) -> Option<Self> {
        let mut pattern = Pattern {
            code,
            sentinel: None,
        };

        let [test_index, index] = pattern.checked_move()?;
        let [test_end, end] = pattern.checked_move()?;
        let [test] = pattern.binary(Lt, test_index, test_end)?;
        if pattern.take(JumpIfFalse)? != [test, exit as u32] {
            return None;
        }

        let [old_sum, sum] = pattern.checked_move()?;
        let [body_view, view] = pattern.checked_move()?;
        let [body_index, index_again] = pattern.checked_move()?;
        let [element] = pattern.binary(GetElem, body_view, body_index)?;
        let [new_sum] = pattern.binary(Add, old_sum, element)?;
        let [sum_before_store, sum_again] = pattern.checked_move()?;
        if index != index_again || sum != sum_again || pattern.take(Move)? != [sum, new_sum] {
            return None;
        }

        let [inc_index, inc_from] = pattern.checked_move()?;
        let [num, convert_from] = pattern.take(ToNumeric)?;
        let [one, imm] = pattern.take(LoadInt)?;
        let [next_index] = pattern.binary(Increment, num, one)?;
        let [index_before_store, inc_again] = pattern.checked_move()?;
        if inc_from != index
            || inc_again != index
            || convert_from != inc_index
            || imm != 1
            || pattern.take(Move)? != [index, next_index]
        {
            return None;
        }
        let [] = pattern.take(CheckFuel)?;
        let temps = [
            test_index,
            test_end,
            test,
            old_sum,
            body_view,
            body_index,
            element,
            new_sum,
            sum_before_store,
            inc_index,
            num,
            one,
            next_index,
            index_before_store,
        ];

        let mut registers = [0; TEMPS + 4];
        registers[..TEMPS].copy_from_slice(&temps);
        registers[TEMPS..].copy_from_slice(&[index, end, sum, view]);
        registers.sort_unstable();
        if registers.windows(2).any(|pair| pair[0] == pair[1]) {
            return None;
        }

        Some(Self {
            original,
            index,
            end,
            sum,
            view,
            sentinel: pattern.sentinel?,
            temps,
            direct: false,
        })
    }

    /// `i < n`, its branch, `sum += view[i]` into the sum's register, `i++`
    /// in place, the fuel check and the back edge.
    fn recognize_direct(code: &[Instruction], original: Word, exit: usize) -> Option<Self> {
        let mut pattern = Pattern {
            code,
            sentinel: None,
        };
        let [test, index, end] = pattern.take(Lt)?;
        if pattern.take(JumpIfFalse)? != [test, exit as u32] {
            return None;
        }
        let [element, view, index_again] = pattern.take(GetElem)?;
        let [sum, sum_again, element_again] = pattern.take(Add)?;
        let [one, imm] = pattern.take(LoadInt)?;
        let [next, from, step] = pattern.take(Increment)?;
        let [] = pattern.take(CheckFuel)?;
        if index_again != index
            || sum_again != sum
            || element_again != element
            || imm != 1
            || next != index
            || from != index
            || step != one
        {
            return None;
        }
        // The loop's four variables are distinct from each other and from
        // every temporary. Each temporary is written and then read before
        // the next is written, so the three may share a register.
        let variables = [index, end, sum, view];
        let shared = |at: usize, reg: &u32| {
            variables[..at].contains(reg) || [test, element, one].contains(reg)
        };
        if variables
            .iter()
            .enumerate()
            .any(|(at, reg)| shared(at, reg))
        {
            return None;
        }
        let mut temps = [0; TEMPS];
        temps[..3].copy_from_slice(&[test, element, one]);
        Some(Self {
            original,
            index,
            end,
            sum,
            view,
            sentinel: u32::MAX,
            temps,
            direct: true,
        })
    }
}

struct Pattern<'a> {
    code: &'a [Instruction],
    sentinel: Option<u32>,
}

impl Pattern<'_> {
    fn take<const N: usize>(&mut self, op: Op) -> Option<[u32; N]> {
        let (instruction, tail) = self.code.split_first()?;
        if instruction.op != op {
            return None;
        }
        self.code = tail;
        Some(instruction.args[..N].try_into().unwrap())
    }

    fn checked_move(&mut self) -> Option<[u32; 2]> {
        let args = self.take(Move)?;
        let [checked, sentinel, _class] = self.take(CheckBinding)?;
        if checked != args[0] || *self.sentinel.get_or_insert(sentinel) != sentinel {
            return None;
        }
        Some(args)
    }

    fn binary(&mut self, op: Op, left: u32, right: u32) -> Option<[u32; 1]> {
        let [dest, source, operand] = self.take(op)?;
        (source == left && operand == right).then_some([dest])
    }
}

impl Realm {
    pub(super) fn reduce_bytes(&mut self, loop_: &Reduction, base: usize) -> Option<()> {
        let regs = &self.regs[base..];
        let index = regs[loop_.index as usize];
        let end = regs[loop_.end as usize];
        let sum = regs[loop_.sum as usize];
        let view = regs[loop_.view as usize];
        view.handle_id(K::TypedArray)?;
        if !loop_.direct {
            let sentinel = self.state.globals[loop_.sentinel as usize];
            if sentinel == view || sentinel.as_number().is_some() {
                return None;
            }
        }
        let steps = if loop_.direct { DIRECT_STEPS } else { STEPS };
        let start = Self::index(index)?;
        let limit = Self::index(end)?;
        let fuel = usize::try_from(self.remaining / steps as u64).unwrap_or(usize::MAX);
        if start >= limit || fuel == 0 {
            return None;
        }
        let n = sum.as_number()?;
        let bytes = self.state.typed?.uint8_elements(self, view)?;
        let count = (limit - start)
            .min(bytes.len().saturating_sub(start))
            .min(fuel);
        let bytes = bytes.get(start..start + count)?;
        let (&last, prefix) = bytes.split_last()?;
        let before_last = prefix.iter().fold(n, |acc, &byte| acc + f64::from(byte));
        let after_last = V::number(before_last + f64::from(last));
        let final_index = V::number((start + count) as f64);
        let prior_index = if count == 1 {
            index
        } else {
            V::number((start + count - 1) as f64)
        };
        let prior_sum = if count == 1 {
            sum
        } else {
            V::number(before_last)
        };
        // Leave the exact register words from the final logical iteration.
        let values = [
            prior_index,
            end,
            V::bool(true),
            prior_sum,
            view,
            prior_index,
            V::number(f64::from(last)),
            after_last,
            prior_sum,
            prior_index,
            V::number(prior_index.as_number().unwrap()),
            V::int(1),
            final_index,
            prior_index,
        ];
        let regs = &mut self.regs[base..];
        if loop_.direct {
            // In the order the loop writes them: where the temporaries
            // share a register it keeps the last, the step's constant.
            let values = [V::bool(true), V::number(f64::from(last)), V::int(1)];
            for (&reg, value) in loop_.temps.iter().zip(values) {
                regs[reg as usize] = value;
            }
        } else {
            for (&reg, value) in loop_.temps.iter().zip(values) {
                regs[reg as usize] = value;
            }
        }
        regs[loop_.sum as usize] = after_last;
        regs[loop_.index as usize] = final_index;
        // Count was limited by the fuel for whole iterations. The original
        // instructions handle the remaining prefix and the exact failing PC.
        let used = count as u64 * steps as u64;
        self.remaining -= used;
        self.state.fuel = self.state.fuel.saturating_add(used);
        Some(())
    }
}
