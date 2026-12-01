//! A move can end a temporary's lifetime inside a block even when the
//! register has other, conflicting lifetimes elsewhere in the function.
use super::{Graph, Inst, Normal, Op, Operand, Site};

impl Graph {
    /// Redirect a definition and its intervening scalar reads to the final
    /// destination. A label, a window or an exceptional read can separate
    /// two lifetimes that appear consecutive in the instruction stream.
    pub(super) fn destinations(&mut self, live: &[u64], words: usize) -> bool {
        let mut changed = false;
        for pc in 0..self.sites.len() {
            let Site::Charged(i) = self.sites[pc] else {
                continue;
            };
            if i.op != Op::Move || self.anchor[pc] || self.entry[pc] {
                continue;
            }
            let [dst, src, ..] = i.args;
            let alive = |at: usize, r: u32| live[at * words + r as usize / 64] >> (r % 64) & 1 != 0;
            if dst == src || alive(pc + 1, src) {
                continue;
            }
            for at in (pc.saturating_sub(32)..pc).rev() {
                let Site::Charged(j) = self.sites[at] else {
                    if self.entry[at] {
                        break;
                    }
                    continue;
                };
                if j.op.writes_destination() && j.args[0] == src && j.op != Op::IteratorStep {
                    if let Site::Charged(producer) = &mut self.sites[at] {
                        producer.args[0] = dst;
                    }
                    for site in &mut self.sites[at + 1..pc] {
                        let Site::Charged(k) = site else { continue };
                        for (a, kind) in k.args.iter_mut().zip(k.op.operands()) {
                            if *kind == Operand::Reg && *a == src {
                                *a = dst;
                            }
                        }
                    }
                    self.sites[pc] = Site::Bypass;
                    changed = true;
                    break;
                }
                if self.entry[at] || !can_cross(j, dst, src) {
                    break;
                }
                if let Some(h) = self.unwind[at].map(|n| self.handlers[n]) {
                    if [src, dst]
                        .iter()
                        .any(|&r| r != h.catch_reg && alive(h.handler_pc as usize, r))
                    {
                        break;
                    }
                }
            }
        }
        changed
    }
}

fn can_cross(i: Inst, dst: u32, src: u32) -> bool {
    if !matches!(i.normal(), Normal::Next) || i.op.updates() != 0 || i.op == Op::IteratorStep {
        return false;
    }
    i.op.operands().iter().enumerate().all(|(k, operand)| {
        let r = i.args[k];
        match operand {
            Operand::Reg => r != dst,
            Operand::Span => {
                let range = r..r + i.args[k + 1];
                !range.contains(&src) && !range.contains(&dst)
            }
            _ => true,
        }
    })
}
