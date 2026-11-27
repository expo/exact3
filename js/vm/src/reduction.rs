//! A verified counted loop can sum an immutable view slice in one dispatch.
//! The scalar words remain available at every entry, bailout and fuel edge.
use crate::{dispatch::Word, verify::Instruction, Realm, K, V};
use exact_js_vm_api::bytecode::Op::{self, *};

const STEPS: usize = 27;
const TEMPS: usize = 14;

pub(super) struct Reduction {
    pub original: Word,
    index: u32,
    end: u32,
    sum: u32,
    view: u32,
    sentinel: u32,
    temps: [u32; TEMPS],
}

impl Reduction {
    pub(super) fn lower(code: &[Instruction], words: &mut [Word]) -> Vec<Self> {
        let mut reductions = Vec::new();
        for (tail, inst) in code.iter().enumerate() {
            if inst.op != Jump {
                continue;
            }
            let head = inst.args[0] as usize;
            if head.checked_add(STEPS - 1) != Some(tail) {
                continue;
            }
            if let Some(reduction) = Self::recognize(&code[head..=tail], words[head], tail + 1) {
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
        let [num, convert_from] = pattern.take(ToNumber)?;
        let [one, imm] = pattern.take(LoadInt)?;
        let [next_index] = pattern.binary(Add, num, one)?;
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
        let sentinel = self.state.globals[loop_.sentinel as usize];
        if sentinel == view || sentinel.as_number().is_some() {
            return None;
        }
        let start = Self::index(index)?;
        let limit = Self::index(end)?;
        let fuel = usize::try_from(self.remaining / STEPS as u64).unwrap_or(usize::MAX);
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
        for (&reg, value) in loop_.temps.iter().zip(values) {
            regs[reg as usize] = value;
        }
        regs[loop_.sum as usize] = after_last;
        regs[loop_.index as usize] = final_index;
        // Count was limited by the fuel for whole iterations. The original
        // instructions handle the remaining prefix and the exact failing PC.
        let used = count as u64 * STEPS as u64;
        self.remaining -= used;
        self.state.fuel = self.state.fuel.saturating_add(used);
        Some(())
    }
}
