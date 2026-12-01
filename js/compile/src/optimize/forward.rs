//! A register name is usable until its next write. A label entered from
//! elsewhere, an abrupt handler entry and a resumed call start with no facts.
use super::{Graph, Inst, Normal, Omit, Op, Operand, Site};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Default)]
struct Register {
    version: usize,
    copy: Option<Name>,
    negated: Option<Name>,
    truth: Option<bool>,
    literal: bool,
}

#[derive(Clone, Copy)]
struct Name(u32, usize);

#[derive(Default)]
struct Block {
    registers: BTreeMap<u32, Register>,
    /// Primitive literals and immutable closure words already in registers.
    values: BTreeMap<(u8, u32), Name>,
}

impl Block {
    fn reg(&self, r: u32) -> Register {
        self.registers.get(&r).copied().unwrap_or_default()
    }

    fn name(&self, r: u32) -> Name {
        Name(r, self.reg(r).version)
    }

    fn valid(&self, Name(r, v): Name) -> Option<u32> {
        (self.reg(r).version == v).then_some(r)
    }

    fn source(&self, r: u32) -> u32 {
        self.reg(r).copy.and_then(|n| self.valid(n)).unwrap_or(r)
    }

    fn inputs(&self, i: &mut Inst, suspends: bool, read_arguments_in_place: bool) {
        let original = *i;
        let window = i.lends_window()
            && (!read_arguments_in_place || {
                let base = i.args[3];
                let count = i.args[4];
                count > 0 && (base..base + count).all(|r| self.reg(r).literal)
            });
        for (k, operand) in i.op.operands().iter().enumerate() {
            if window && (k == 2 || k == 3) {
                // Keep the reserved outgoing window for schedule 11 and for literal arguments.
                continue;
            }
            match operand {
                Operand::Reg if k == 0 && i.op.writes_destination() => {}
                Operand::Reg if i.op == Op::IteratorStep && k >= 2 => {}
                // Written in place: a suspension point writes its two when
                // it resumes.
                Operand::Reg if k < i.op.updates() && (suspends || i.op != Op::Suspend) => {}
                Operand::Reg => i.args[k] = self.source(i.args[k]),
                Operand::Span if i.args[k + 1] != 0 => {
                    let start = i.args[k];
                    let first = self.source(start);
                    if (1..i.args[k + 1]).all(|j| self.source(start + j) == first + j) {
                        i.args[k] = first;
                    }
                }
                _ => {}
            }
        }
        if read_arguments_in_place && i.op == Op::CallMethod {
            if i.lends_window() && i.args[2..4] != original.args[2..4] {
                // A lower receiver could lend registers still live at return or in a handler.
                i.args[2..4].copy_from_slice(&original.args[2..4]);
            }
            if !i.lends_window() && i.args[4] == 0 {
                // An independent empty span has no first argument to place.
                i.args[3] = 0;
            }
        }
    }
}

impl Graph {
    pub(super) fn forward(&mut self, read_arguments_in_place: bool) {
        use Op::*;
        let mut block = Block::default();
        let suspends = !self.omits(Omit::SuspendCopies);
        for pc in 0..self.sites.len() {
            if self.entry[pc] {
                block = Block::default();
            }
            let Site::Charged(mut i) = self.sites[pc] else {
                continue;
            };
            let normal = i.normal();
            block.inputs(&mut i, suspends, read_arguments_in_place);
            let [dst, b, ..] = i.args;
            let literal = matches!(
                i.op,
                LoadInt | LoadBool | LoadUndef | LoadNull | LoadUpvalue | LoadClosure
            )
            .then_some((i.op as u8, b));
            if let Some(other) = literal
                .and_then(|k| block.values.get(&k))
                .and_then(|&n| block.valid(n))
            {
                i.op = Move;
                i.args[1] = other;
            }

            if matches!(i.op, JumpIfFalse | JumpIfTrue) {
                if let Some(source) = block.reg(dst).negated.and_then(|n| block.valid(n)) {
                    i.args[0] = source;
                    i.op = if i.op == JumpIfTrue {
                        JumpIfFalse
                    } else {
                        JumpIfTrue
                    };
                }
                if let Some(truth) = block.reg(i.args[0]).truth {
                    if truth == (i.op == JumpIfTrue) {
                        i.op = Jump;
                        i.args[0] = i.args[1];
                    } else if !self.anchor[pc] {
                        self.sites[pc] = Site::Bypass;
                        block = Block::default();
                        continue;
                    }
                }
            }

            if i.op == CheckFuel && !self.anchor[pc] {
                // Keep the scalar back edge recognised by the byte-view sum.
                let back = self.sites.get(pc + 1).is_some_and(|s| {
                    matches!(s, Site::Charged(j) if matches!(j.normal(), Normal::Jump(to) if to <= pc))
                });
                if !back {
                    self.sites[pc] = Site::Bypass;
                    continue;
                }
            }
            if i.op == Move && dst == i.args[1] && !self.anchor[pc] {
                self.sites[pc] = Site::Bypass;
                continue;
            }
            if i.op.writes_destination() {
                let source = i.args[1];
                let mut fact = Register {
                    version: pc + 1,
                    literal: matches!(i.op, LoadInt | LoadBool | LoadNull | LoadUndef | LoadConst),
                    ..Default::default()
                };
                match i.op {
                    Move => {
                        let from = block.reg(source);
                        fact.copy = Some(block.name(source));
                        fact.negated = from.negated;
                        fact.truth = from.truth;
                        fact.literal = from.literal;
                    }
                    Not => {
                        fact.negated = Some(block.name(source));
                        fact.truth = block.reg(source).truth.map(|b| !b);
                    }
                    LoadNull | LoadUndef => fact.truth = Some(false),
                    LoadBool | LoadInt => fact.truth = Some(b != 0),
                    _ => {}
                }
                block.registers.insert(dst, fact);
                if let Some(key) = literal {
                    // Keep the first name: successive copies should all be
                    // able to use it directly.
                    if i.op != Move {
                        block.values.insert(key, block.name(dst));
                    }
                }
            }
            if !matches!(normal, Normal::Next) || i.op == IteratorStep {
                block = Block::default();
            }
            for &updated in &i.args[..i.op.updates()] {
                let fact = Register {
                    version: pc + 1,
                    ..Default::default()
                };
                block.registers.insert(updated, fact);
            }
            self.sites[pc] = Site::Charged(i);
        }
    }
}
