//! Register simplification on compiler-owned instructions, before encoding.
//! A label names an original instruction even when that instruction emits
//! nothing. Branches, handler ranges, resume PCs and source positions all
//! follow the same projection back to byte offsets.
use super::{Body, Op, Span};
use exact_js_vm_api::bytecode::{HandlerRange, Operand, WIDE};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug)]
struct Inst {
    op: Op,
    args: [u32; 5],
}

#[derive(Clone, Copy)]
enum Normal {
    Next,
    Jump(usize),
    Test(usize),
    /// A call may suspend. Its destination receives the value on resume.
    Resume,
    Exit,
}

impl Inst {
    /// The verified caller may lend the callee this entire register suffix.
    fn lends_window(self) -> bool {
        self.op == Op::CallMethod && self.args[2] + 1 == self.args[3]
    }

    fn normal(self) -> Normal {
        use exact_js_vm_api::bytecode::Continuation;
        match self.op.continuation() {
            Continuation::Jump => Normal::Jump(self.args[0] as usize),
            Continuation::Test => Normal::Test(self.args[1] as usize),
            Continuation::Resume => Normal::Resume,
            Continuation::Exit => Normal::Exit,
            Continuation::Next => Normal::Next,
        }
    }

    /// These instructions change only their destination. String constants
    /// can allocate and are intentionally outside this set.
    fn discardable(self) -> bool {
        use Op::*;
        matches!(
            self.op,
            Move | LoadInt
                | LoadUndef
                | LoadNull
                | LoadBool
                | LoadGlobal
                | LoadClosure
                | LoadUpvalue
                | Not
        )
    }

    fn reads(self, mut visit: impl FnMut(u32)) {
        for (i, kind) in self.op.operands().iter().enumerate() {
            match kind {
                Operand::Reg if i == 0 && self.op.writes_destination() => {}
                Operand::Reg if self.op == Op::IteratorStep && i == 3 => {}
                Operand::Reg => visit(self.args[i]),
                Operand::Span => {
                    for r in self.args[i]..self.args[i] + self.args[i + 1] {
                        visit(r);
                    }
                }
                _ => {}
            }
        }
    }
}

/// Schedule 11 charges one unit at each emitted site plus its opcode's
/// existing work tariff. A removed instruction has neither a PC nor a debit.
/// Only the compiler's proven scalar operations may become a bypass.
#[derive(Clone, Copy)]
enum Site {
    Charged(Inst),
    Bypass,
}

/// A case a test leaves out, to show that the generated differential refuses
/// the omission.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Omit {
    /// Copies are forwarded into a suspension point's two destinations.
    SuspendCopies,
    /// A suspension point's destinations may share a register with each
    /// other and with a name live after the point.
    SuspendConflicts,
}

struct Graph {
    sites: Vec<Site>,
    /// The handler selected at the throwing instruction, before it commits
    /// its destination. This edge also applies to rejection or abrupt resume.
    unwind: Vec<Option<usize>>,
    handlers: Vec<HandlerRange>,
    entry: Vec<bool>,
    anchor: Vec<bool>,
    #[cfg(test)]
    omit: Option<Omit>,
}

impl Graph {
    fn decode(body: &Body) -> Self {
        let mut pc = 0;
        let mut sites = Vec::new();
        let mut labels = BTreeMap::new();
        while pc < body.code.len() {
            labels.insert(pc as u32, sites.len() as u32);
            let wide = body.code[pc] == WIDE;
            pc += usize::from(wide);
            let op = Op::decode(body.code[pc]).expect("compiler opcode");
            pc += 1;
            let mut args = [0; 5];
            for a in &mut args[..op.operands().len()] {
                *a = if wide {
                    pc += 4;
                    u32::from_le_bytes(body.code[pc - 4..pc].try_into().unwrap())
                } else {
                    pc += 1;
                    u32::from(body.code[pc - 1])
                };
            }
            sites.push(Site::Charged(Inst { op, args }));
        }
        let n = sites.len();
        labels.insert(pc as u32, n as u32);
        let mut entry = vec![false; n + 1];
        let mut anchor = vec![false; n];
        for site in &mut sites {
            let Site::Charged(i) = site else {
                unreachable!()
            };
            for (k, operand) in i.op.operands().iter().enumerate() {
                if *operand == Operand::Target {
                    i.args[k] = labels[&i.args[k]];
                    entry[i.args[k] as usize] = true;
                }
            }
        }
        let mut handlers = body.handlers.clone();
        for h in &mut handlers {
            h.start = labels[&h.start];
            h.end = labels[&h.end];
            h.handler_pc = labels[&h.handler_pc];
            entry[h.handler_pc as usize] = true;
            // Even a region containing only dead writes must retain its
            // extent. Nested ranges must remain distinct after encoding.
            anchor[h.start as usize] = true;
            anchor[h.end as usize - 1] = true;
        }
        let mut unwind = vec![None; n];
        let mut order: Vec<_> = (0..handlers.len()).collect();
        order.sort_by_key(|&k| (handlers[k].start, std::cmp::Reverse(handlers[k].end)));
        let mut open = Vec::<usize>::new();
        let mut order = order.into_iter().peekable();
        for (at, edge) in unwind.iter_mut().enumerate() {
            while open.last().is_some_and(|&k| handlers[k].end as usize <= at) {
                open.pop();
            }
            while let Some(k) = order.next_if(|&k| handlers[k].start as usize == at) {
                open.push(k);
            }
            *edge = open.last().copied();
        }
        Self {
            sites,
            unwind,
            handlers,
            entry,
            anchor,
            #[cfg(test)]
            omit: None,
        }
    }

    /// Whether a test left `case` out; a build leaves none out.
    fn omits(&self, case: Omit) -> bool {
        #[cfg(test)]
        return self.omit == Some(case);
        #[cfg(not(test))]
        {
            let _ = case;
            false
        }
    }

    fn encode(self, body: &mut Body, positions: &mut Vec<Option<(usize, Span)>>) {
        let mut offsets = Vec::with_capacity(self.sites.len() + 1);
        let mut patches = Vec::new();
        let original = std::mem::take(positions);
        body.code.clear();
        for (pc, site) in self.sites.into_iter().enumerate() {
            offsets.push(body.code.len() as u32);
            let Site::Charged(i) = site else { continue };
            let operands = i.op.operands();
            if let Some(k) = operands.iter().position(|o| *o == Operand::Target) {
                let at = body.emit_wide(i.op, &i.args[..operands.len()]);
                patches.push((at as usize + 2 + k * 4, i.args[k] as usize));
            } else {
                body.emit(i.op, &i.args[..operands.len()]);
            }
            if !original.is_empty() {
                positions.push(original[pc]);
            }
        }
        offsets.push(body.code.len() as u32);
        for (patch, dest) in patches {
            body.code[patch..patch + 4].copy_from_slice(&offsets[dest].to_le_bytes());
        }
        body.handlers = self.handlers;
        for h in &mut body.handlers {
            h.start = offsets[h.start as usize];
            h.end = offsets[h.end as usize];
            h.handler_pc = offsets[h.handler_pc as usize];
        }
    }
}

mod branches;
mod coalesce;
mod condition;
mod destinations;
mod flow;
mod forward;
mod pack;
mod undefined;

pub(super) fn simplify(
    body: &mut Body,
    positions: &mut Vec<Option<(usize, Span)>>,
    inputs: u32,
    schedule: u32,
) {
    let mut graph = Graph::decode(body);
    let regs = body.reg_count as usize;
    if schedule >= 12 {
        graph.undefined(regs);
    }
    graph.forward(schedule >= 12);
    graph.remove_dead(regs, schedule >= 12);
    graph.thread();
    body.reg_count = graph.pack(body.reg_count, inputs, schedule >= 12);
    graph.encode(body, positions);
}

#[cfg(test)]
mod tests;
