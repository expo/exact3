//! Definite undefined values on normal edges. Any register can hold an
//! excess actual argument at entry. A handler begins with no assumptions.
use super::{Graph, Inst, Normal, Op, Site};

impl Graph {
    pub(super) fn undefined(&mut self, registers: usize) {
        if registers > 128 || self.sites.len() > 32768 {
            return;
        }
        let n = self.sites.len();
        let mut incoming = vec![None; n + 1];
        incoming[0] = Some(0);
        for h in &self.handlers {
            incoming[h.handler_pc as usize] = Some(0);
        }
        for _ in 0..32 {
            let mut changed = false;
            for (pc, site) in self.sites.iter().enumerate() {
                let Some(before) = incoming[pc] else { continue };
                let (after, normal) = match site {
                    Site::Charged(i) => (transfer(*i, before), i.normal()),
                    Site::Bypass => (before, Normal::Next),
                };
                let mut join = |at: usize| {
                    let all = Some(incoming[at].unwrap_or(after) & after);
                    changed |= incoming[at] != all;
                    incoming[at] = all;
                };
                match normal {
                    Normal::Next | Normal::Resume => join(pc + 1),
                    Normal::Jump(to) => join(to),
                    Normal::Test(to) => {
                        join(to);
                        join(pc + 1);
                    }
                    Normal::Exit => {}
                }
            }
            if !changed {
                for (pc, site) in self.sites.iter_mut().enumerate() {
                    let (Some(known), Site::Charged(i)) = (incoming[pc], &mut *site) else {
                        continue;
                    };
                    if i.op == Op::LoadUndef && known & (1 << i.args[0]) != 0 && !self.anchor[pc] {
                        *site = Site::Bypass;
                    } else if matches!(i.op, Op::StrictEq | Op::Eq)
                        && [i.args[1], i.args[2]].iter().all(|r| known & (1 << r) != 0)
                    {
                        i.op = Op::LoadBool;
                        i.args[1] = 1;
                    }
                }
                return;
            }
        }
    }
}

fn transfer(i: Inst, mut known: u128) -> u128 {
    let dst = i.args[0];
    if i.lends_window() {
        // Keep a surviving name below the suffix a callee may borrow.
        known &= (1 << i.args[2]) - 1;
    }
    let undefined = i.op == Op::LoadUndef || (i.op == Op::Move && known & (1 << i.args[1]) != 0);
    if i.op.writes_destination() {
        known &= !(1 << dst);
        if undefined {
            known |= 1 << dst;
        }
    }
    for r in &i.args[..i.op.updates()] {
        known &= !(1 << r);
    }
    if i.op == Op::IteratorStep {
        known &= !((1 << i.args[2]) | (1 << i.args[3]));
    }
    known
}
