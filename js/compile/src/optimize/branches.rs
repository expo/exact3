use super::{Graph, Normal, Op, Site};

impl Graph {
    /// A taken test establishes its register's truth at the destination.
    /// Follow only branches that read that same word and unconditional jumps.
    /// Bounded walks leave cyclic control flow with a charged instruction.
    pub(super) fn thread(&mut self) {
        let n = self.sites.len();
        let mut next = vec![n; n + 1];
        for pc in (0..n).rev() {
            next[pc] = if matches!(self.sites[pc], Site::Bypass) {
                next[pc + 1]
            } else {
                pc
            };
        }
        for pc in 0..n {
            let Site::Charged(mut i) = self.sites[pc] else {
                continue;
            };
            let k = match i.normal() {
                Normal::Jump(_) => 0,
                Normal::Test(_) => 1,
                _ => continue,
            };
            let known = (k == 1).then_some((i.args[0], i.op == Op::JumpIfTrue));
            let mut dest = next[i.args[k] as usize];
            for _ in 0..32 {
                let Some(Site::Charged(j)) = self.sites.get(dest).copied() else {
                    break;
                };
                let target = match j.normal() {
                    Normal::Jump(t) => t,
                    Normal::Test(t) => {
                        let Some((reg, truth)) = known else { break };
                        if reg != j.args[0] {
                            break;
                        }
                        if truth == (j.op == Op::JumpIfTrue) {
                            t
                        } else {
                            dest + 1
                        }
                    }
                    _ => break,
                };
                if next[target] == dest {
                    break;
                }
                dest = next[target];
            }
            if dest == next[pc + 1] && !self.anchor[pc] && pc + 1 < n {
                // Update targets in a second pass: the walk above must still
                // be able to read the branch at this label.
                i.args[k] = (pc + 1) as u32;
            } else {
                i.args[k] = dest as u32;
            }
            self.sites[pc] = Site::Charged(i);
        }
        for pc in 0..n.saturating_sub(1) {
            if !self.anchor[pc]
                && matches!(self.sites[pc],Site::Charged(i)
                if matches!(i.normal(),Normal::Jump(t)|Normal::Test(t) if t==pc+1))
            {
                self.sites[pc] = Site::Bypass;
            }
        }
    }
}
