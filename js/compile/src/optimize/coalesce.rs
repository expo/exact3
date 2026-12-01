//! Two register names may share storage if a write to either cannot change
//! a later read of the other. The names initially live are fixed ABI inputs.
//! Span operands pin a consecutive window; handlers define their catch slot
//! at entry, even when the first instruction there does not read it.
use super::{Graph, Inst, Omit, Op, Operand, Site};

fn bit(r: usize) -> u64 {
    1 << (r % 64)
}

struct Groups {
    name: Vec<usize>,
    fixed: Vec<bool>,
    /// A callable window may overwrite every slot from its receiver up,
    /// including when the call throws. A surviving group must stay below it.
    ceiling: Vec<usize>,
    /// Written register by registers that must survive the write.
    conflicts: Vec<Vec<u64>>,
    /// Receivers and nonempty spans that must keep an independent frame.
    independent: Vec<(usize, usize)>,
}

impl Groups {
    fn conflict(&mut self, dst: usize, after: &[u64], same_value: Option<usize>) {
        for (w, (&live, blocked)) in after.iter().zip(&mut self.conflicts[dst]).enumerate() {
            let mask = same_value.filter(|r| r / 64 == w).map_or(!0, |r| !bit(r));
            *blocked |= live & mask;
        }
    }

    fn join(&mut self, dst: usize, src: usize) {
        let (a, b) = (self.name[dst], self.name[src]);
        if a == b
            || self.fixed[a] && self.fixed[b]
            || self.conflicts[a][b / 64] & bit(b) != 0
            || self.conflicts[b][a / 64] & bit(a) != 0
        {
            return;
        }
        let (keep, drop) = if self.fixed[a] || !self.fixed[b] && a < b {
            (a, b)
        } else {
            (b, a)
        };
        let ceiling = self.ceiling[keep].min(self.ceiling[drop]);
        if keep >= ceiling {
            return;
        }
        let renamed = |r: usize| {
            let group = self.name[r];
            if group == drop {
                keep
            } else {
                group
            }
        };
        if self
            .independent
            .iter()
            .any(|&(receiver, first)| renamed(receiver) + 1 == renamed(first))
        {
            return;
        }
        self.ceiling[keep] = ceiling;
        for w in 0..self.conflicts[keep].len() {
            self.conflicts[keep][w] |= self.conflicts[drop][w];
        }
        for row in &mut self.conflicts {
            if row[drop / 64] & bit(drop) != 0 {
                row[keep / 64] |= bit(keep);
            }
        }
        for name in &mut self.name {
            if *name == drop {
                *name = keep;
            }
        }
    }
}

impl Inst {
    /// A single argument needs no particular neighbour. A call that already
    /// lends its window keeps its receiver and argument together.
    fn scalar_argument(self, k: usize) -> bool {
        matches!(self.op, Op::Call | Op::CallMethod | Op::Construct)
            && self.op.operands()[k] == Operand::Span
            && self.args[k + 1] == 1
            && !self.lends_window()
    }
}

impl Graph {
    pub(super) fn coalesce(&mut self, regs: usize, live: &[u64], single_arguments: bool) {
        if regs > 256 {
            return;
        }
        let words = regs.div_ceil(64);
        let mut groups = Groups {
            name: (0..regs).collect(),
            fixed: (0..regs).map(|r| live[r / 64] & bit(r) != 0).collect(),
            conflicts: vec![vec![0; words]; regs],
            ceiling: vec![regs; regs],
            independent: Vec::new(),
        };
        let mut after = vec![0; words];
        for h in &self.handlers {
            groups.conflict(
                h.catch_reg as usize,
                &live[h.handler_pc as usize * words..][..words],
                None,
            );
        }
        for (pc, site) in self.sites.iter().enumerate() {
            let Site::Charged(i) = site else { continue };
            for (k, op) in i.op.operands().iter().enumerate() {
                if *op == Operand::Span && !(single_arguments && i.scalar_argument(k)) {
                    let start = i.args[k] as usize;
                    groups.fixed[start..start + i.args[k + 1] as usize].fill(true);
                }
            }
            if single_arguments && i.op == Op::CallMethod && i.args[4] != 0 && !i.lends_window() {
                groups
                    .independent
                    .push((i.args[2] as usize, i.args[3] as usize));
            }
            if i.lends_window() {
                groups.fixed[i.args[2] as usize] = true;
            }
            let updated = &i.args[..i.op.updates()];
            if !updated.is_empty() && (i.op != Op::Suspend || !self.omits(Omit::SuspendConflicts)) {
                // A register written in place shares with no name that
                // survives the write, and a suspension point's two, written
                // at once when it resumes, not with each other.
                Self::normal_out(pc, i.normal(), live, &mut after);
                for &r in updated {
                    after[r as usize / 64] |= bit(r as usize);
                }
                for &r in updated {
                    groups.conflict(r as usize, &after, Some(r as usize));
                }
            }
            if i.op.writes_destination() {
                Self::normal_out(pc, i.normal(), live, &mut after);
                groups.conflict(
                    i.args[0] as usize,
                    &after,
                    (i.op == Op::Move).then_some(i.args[1] as usize),
                );
                if i.op == Op::IteratorStep {
                    groups.conflict(i.args[2] as usize, &after, None);
                    groups.conflict(i.args[3] as usize, &after, None);
                }
                if i.lends_window() {
                    // The return defines its destination. A throw can read
                    // the old destination, so add that edge after killing it.
                    let receiver = i.args[2] as usize;
                    let dst = i.args[0] as usize;
                    after[dst / 64] &= !bit(dst);
                    self.add_unwind(pc, live, &mut after);
                    for (r, ceiling) in groups.ceiling[..receiver].iter_mut().enumerate() {
                        if after[r / 64] & bit(r) != 0 {
                            *ceiling = (*ceiling).min(receiver);
                        }
                    }
                }
            }
        }
        groups.independent.sort_unstable();
        groups.independent.dedup();
        for site in &self.sites {
            if let Site::Charged(i) = site {
                if i.op == Op::Move {
                    groups.join(i.args[0] as usize, i.args[1] as usize);
                }
            }
        }
        // Prefer move-related names first. Then reuse an earlier name for
        // any remaining scalar temporary whose lifetime permits it.
        for reg in 0..regs {
            if groups.name[reg] != reg || groups.fixed[reg] {
                continue;
            }
            for earlier in 0..reg {
                if groups.name[earlier] == earlier {
                    groups.join(reg, earlier);
                    if groups.name[reg] != reg {
                        break;
                    }
                }
            }
        }
        for (pc, site) in self.sites.iter_mut().enumerate() {
            let Site::Charged(i) = site else { continue };
            let original = *i;
            for (k, op) in i.op.operands().iter().enumerate() {
                if *op == Operand::Reg || single_arguments && original.scalar_argument(k) {
                    i.args[k] = groups.name[i.args[k] as usize] as u32;
                }
            }
            if i.op == Op::Move && i.args[0] == i.args[1] && !self.anchor[pc] {
                *site = Site::Bypass;
            }
        }
        for h in &mut self.handlers {
            h.catch_reg = groups.name[h.catch_reg as usize] as u32;
        }
    }
}
