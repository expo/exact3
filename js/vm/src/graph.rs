//! The executable graph is indexed by verified instruction PC. Branches, saved
//! frames and exception handlers therefore all enter the same address space.
use crate::{
    dispatch::{self, Node},
    heap::{Heap, Run},
    verify::{Instruction, Program},
    vm::Control,
    Host, Realm, V,
};
use exact_js_vm_api::bytecode::Op;
pub(super) type Cold = fn(&mut Realm, Instruction, &Program, &mut dyn Host) -> Run<Control>;

pub(super) fn general(
    r: &mut Realm,
    inst: Instruction,
    _: &Program,
    host: &mut dyn Host,
) -> Run<Control> {
    r.execute(inst, host)
}

fn data<const OP: u8>(
    r: &mut Realm,
    inst: Instruction,
    p: &Program,
    host: &mut dyn Host,
) -> Run<Control> {
    r.data_op(
        Op::ALL[OP as usize],
        inst.args,
        r.frames.last().unwrap().base,
        p,
        host,
    )
}

fn basic<const OP: u8>(
    r: &mut Realm,
    inst: Instruction,
    _: &Program,
    host: &mut dyn Host,
) -> Run<Control> {
    r.execute_op(Op::ALL[OP as usize], inst, host)
}

pub(super) struct Activation<'a> {
    pub regs: &'a mut [V],
    pub globals: &'a mut [V],
    pub heap: &'a Heap,
    pub closure: V,
    pub helpers: bool,
    pub bitwise: bool,
    pub target: u32,
    pub cold: Cold,
    #[cfg(debug_assertions)]
    pub entries: u64,
    #[cfg(debug_assertions)]
    pub seeded: bool,
    #[cfg(debug_assertions)]
    pub record_words: bool,
}

/// A zero return completed the slice. Otherwise the return is the length of
/// the suffix starting with the first word the general interpreter must run.
/// A handler returns its successor's result unchanged, so a native backend
/// can use sibling jumps. The caller bounds the slice even on other backends.
pub(super) type Handler = fn(&Node, &[Node], &mut Activation) -> usize;
pub(super) const CHUNK: usize = 32;

#[inline(always)]
pub(super) fn enter(nodes: &[Node], frame: &mut Activation) -> usize {
    let Some((node, tail)) = nodes.split_first() else {
        return 0;
    };
    #[cfg(debug_assertions)]
    {
        frame.entries += 1;
    }
    (node.entry)(node, tail, frame)
}

#[inline(always)]
fn apply(word: &Node, op: u8, frame: &mut Activation) -> bool {
    if op == dispatch::GET_PROP {
        frame.cold = data::<{ Op::GetProp as u8 }>;
        return false;
    }
    if op == dispatch::GET_ELEM {
        frame.cold = data::<{ Op::GetElem as u8 }>;
        return false;
    }
    #[cfg(debug_assertions)]
    if (frame.seeded && word.seeded_general()) || (frame.record_words && word.reads_record()) {
        return false;
    }
    word.step(
        op,
        frame.regs,
        frame.globals,
        frame.heap,
        frame.closure,
        &mut frame.target,
    ) || (Node::rare(op)
        && word.step_rare(
            op,
            frame.regs,
            frame.helpers,
            frame.bitwise,
            &mut frame.target,
        ))
}

macro_rules! next {
    ($tail:expr, $frame:expr) => {{
        let Some((node, tail)) = $tail.split_first() else { return 0 };
        #[cfg(debug_assertions)]
        { $frame.entries += 1; }
        become (node.entry)(node, tail, $frame)
    }};
}

pub(super) fn scalar<const OP: u8>(node: &Node, tail: &[Node], frame: &mut Activation) -> usize {
    if !apply(node, OP, frame) {
        return tail.len() + 1;
    }
    next!(tail, frame)
}

/// These short straight-line sequences have one handler each. Every original
/// PC also has its own entry, including a jump or handler inside a sequence.
/// The scalar prefix handles a shortened fuel span without speculative writes.
const fn pack(tags: &[u8]) -> u64 {
    let mut bits = 0;
    let mut i = 0;
    while i < tags.len() {
        bits |= (tags[i] as u64) << (8 * i);
        i += 1;
    }
    bits
}

fn chain<const TAIL: usize, const OPS: u64>(
    node: &Node,
    tail: &[Node],
    frame: &mut Activation,
) -> usize {
    if !apply(node, OPS as u8, frame) {
        return tail.len() + 1;
    }
    let Some((bound, rest)) = tail.split_first_chunk::<TAIL>() else {
        next!(tail, frame);
    };
    macro_rules! one {
        ($i:literal) => {
            if TAIL > $i && !apply(&bound[$i], (OPS >> (8 * ($i + 1))) as u8, frame) {
                return tail.len() - $i;
            }
        };
    }
    one!(0);
    one!(1);
    one!(2);
    one!(3);
    one!(4);
    one!(5);
    one!(6);
    next!(rest, frame)
}

pub(super) fn fused(tags: &[u8]) -> Option<Handler> {
    use crate::dispatch::*;
    macro_rules! sequences {
        ($( [$($op:ident),+] ),+ $(,)?) => {
            match tags {
                $([$($op),+, ..] => Some(chain::<{[$($op),+].len() - 1}, {pack(&[$($op),+])}> as Handler),)+
                _ => None,
            }
        };
    }
    sequences![
        [CHECK_FUEL, LOAD_UNDEF, LOAD_GLOBAL, MOVE],
        [
            MOVE,
            CHECK_BINDING,
            TO_NUMERIC,
            LOAD_INT,
            INCREMENT,
            MOVE,
            CHECK_BINDING,
            MOVE
        ],
        [MOVE, CHECK_BINDING, LOAD_INT, LT, JUMP_IF_FALSE],
        [MOVE, CHECK_BINDING, MOVE, CHECK_BINDING],
        [MOVE, CHECK_BINDING, LOAD_UPVALUE, LOAD_CELL],
        [MOVE, CHECK_BINDING, MOVE],
        [MOVE, CHECK_BINDING, GET_PROP],
        [MOVE, CHECK_BINDING, GET_ELEM],
        [MOVE, CHECK_BINDING],
        [CORE_GLOBAL, MOVE, MOVE, MOVE, MOVE, MOVE],
        [CORE_GLOBAL, MOVE, MOVE, MOVE],
        [CORE_GLOBAL, MOVE, MOVE],
        [CORE_GLOBAL, MOVE],
        [MOVE, MOVE, MOVE, MOVE, MOVE],
        [MOVE, MOVE, MOVE, MOVE],
        [MOVE, MOVE, MOVE],
        [MOVE, MOVE],
        [LOAD_UPVALUE, LOAD_CELL, CHECK_BINDING],
        [LOAD_UPVALUE, LOAD_CELL],
        [LOAD_CELL, CHECK_BINDING],
        [LOAD_GLOBAL, CHECK_BINDING, GET_PROP],
        [LOAD_GLOBAL, CHECK_BINDING, LOAD_UNDEF],
        [LOAD_GLOBAL, CHECK_BINDING],
        [LOAD_GLOBAL, MOVE, LOAD_GLOBAL, MOVE],
        [LOAD_GLOBAL, MOVE],
        [LOAD_UNDEF, MOVE],
        [LOAD_INT, BIT_AND, ADD],
        [LOAD_INT, MOVE],
        [STRICT_EQ, JUMP_IF_FALSE],
        [STRICT_EQ, JUMP_IF_TRUE],
        [NOT, JUMP_IF_FALSE],
        [CHECK_FUEL, JUMP],
    ]
}

/// The effectful node names its continuation before releasing the borrowed
/// registers. A call can then grow the register file or reenter the realm.
macro_rules! cold_entry {
    ($($name:ident => $method:ident),+) => { $(
        pub(super) fn $name(_: &Node, tail: &[Node], f: &mut Activation) -> usize {
            f.cold = |realm, inst, _, host| realm.$method(inst, host);
            tail.len() + 1
        }
    )+ };
}
cold_entry!(call => call_instruction, linked => linked_core_instruction, returning => return_instruction);

fn data_exit<const OP: u8>(_: &Node, tail: &[Node], f: &mut Activation) -> usize {
    f.cold = data::<OP>;
    tail.len() + 1
}

fn basic_exit<const OP: u8>(_: &Node, tail: &[Node], f: &mut Activation) -> usize {
    f.cold = basic::<OP>;
    tail.len() + 1
}

/// These effectful nodes select their operation at load. The borrowed
/// verified program supplies literal layouts and property-name bytes.
pub(super) fn effect(op: Op) -> Option<Handler> {
    macro_rules! entries {
        ($($data:ident),+; $($basic:ident),+) => {
            match op {
                $(Op::$data => Some(data_exit::<{Op::$data as u8}>),)+
                $(Op::$basic => Some(basic_exit::<{Op::$basic as u8}>),)+
                _ => None,
            }
        };
    }
    entries!(NewObject, NewArray, SetElem, SetProp, HasProperty, InstanceOf, RegistrySymbol;
             NewCell, StoreCell, NewClosure, TypeOf, LoadClosure)
}

pub(super) fn slow(_: &Node, tail: &[Node], _: &mut Activation) -> usize {
    tail.len() + 1
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::verify::Instruction;
    use exact_js_vm_api::bytecode::Op;

    #[test]
    fn a_move_node_reads_its_bound_operands_and_keeps_other_registers() {
        let mut nodes = [Node::new(
            Instruction {
                op: Op::Move,
                args: [2, 0, 0, 0, 0],
            },
            &[],
            &[],
            &[],
        )];
        Node::link(&mut nodes);
        let mut regs = [V::int(17), V::int(39), V::UNDEFINED];
        let heap = Heap::new(1 << 20);
        let mut frame = Activation {
            regs: &mut regs,
            globals: &mut [],
            heap: &heap,
            closure: V::UNDEFINED,
            helpers: true,
            bitwise: true,
            target: u32::MAX,
            cold: general,
            #[cfg(debug_assertions)]
            entries: 0,
            #[cfg(debug_assertions)]
            seeded: false,
            #[cfg(debug_assertions)]
            record_words: false,
        };
        assert_eq!(enter(&nodes, &mut frame), 0);
        assert_eq!(regs, [V::int(17), V::int(39), V::int(17)]);
    }
}
