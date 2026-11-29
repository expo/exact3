//! The executable graph is indexed by verified instruction PC. Branches, saved
//! frames and exception handlers therefore all enter the same address space.
use crate::{
    dispatch::{self, Word},
    heap::Heap,
    verify::Literal,
    V,
};

pub(super) struct Activation<'a> {
    pub regs: &'a mut [V],
    pub globals: &'a mut [V],
    pub heap: &'a Heap,
    pub closure: V,
    pub constants: &'a [Literal],
    pub helpers: &'a [Option<V>],
    pub bitwise: bool,
    pub target: u32,
    #[cfg(debug_assertions)]
    pub seeded: bool,
    #[cfg(debug_assertions)]
    pub record_words: bool,
}

/// Success gives the number executed. An exit gives the number executed
/// before the word whose guard failed. Its register writes still belong to
/// the general interpreter and its instruction fuel has yet to be charged.
pub(super) type Handler = fn(&[Word], &mut Activation) -> Result<usize, usize>;

pub(super) fn link(words: &[Word]) -> Box<[Handler]> {
    words.iter().copied().map(dispatch::handler).collect()
}

#[inline(always)]
fn apply<const OP: u8>(word: Word, frame: &mut Activation) -> bool {
    #[cfg(debug_assertions)]
    if (frame.seeded && word.seeded_general()) || (frame.record_words && word.reads_record()) {
        return false;
    }
    word.step(
        OP,
        frame.regs,
        frame.globals,
        frame.heap,
        frame.closure,
        frame.constants,
        &mut frame.target,
    ) || (Word::rare(OP)
        && word.step_rare(
            OP,
            frame.regs,
            frame.helpers,
            frame.bitwise,
            &mut frame.target,
        ))
}

pub(super) fn scalar<const OP: u8>(words: &[Word], frame: &mut Activation) -> Result<usize, usize> {
    if apply::<OP>(words[0], frame) {
        Ok(1)
    } else {
        Err(0)
    }
}

pub(super) fn slow(_: &[Word], _: &mut Activation) -> Result<usize, usize> {
    Err(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::verify::Instruction;
    use exact_js_vm_api::bytecode::Op;

    #[test]
    fn a_move_node_reads_its_bound_operands_and_keeps_other_registers() {
        let word = Word::pack(
            Instruction {
                op: Op::Move,
                args: [2, 0, 0, 0, 0],
            },
            &mut vec![],
        );
        let mut regs = [V::int(17), V::int(39), V::UNDEFINED];
        let heap = Heap::new(1 << 20);
        let mut frame = Activation {
            regs: &mut regs,
            globals: &mut [],
            heap: &heap,
            closure: V::UNDEFINED,
            constants: &[],
            helpers: &[],
            bitwise: true,
            target: u32::MAX,
            #[cfg(debug_assertions)]
            seeded: false,
            #[cfg(debug_assertions)]
            record_words: false,
        };
        let handlers = link(&[word]);
        assert_eq!(handlers[0](&[word], &mut frame), Ok(1));
        assert_eq!(regs, [V::int(17), V::int(39), V::int(17)]);
    }
}
