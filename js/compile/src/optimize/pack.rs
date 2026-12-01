//! Remove holes in the file without changing the entry ABI or splitting a
//! consecutive span. The map includes the one-past-end of an empty span.
use super::{Graph, Operand, Site};

impl Graph {
    pub(super) fn pack(&mut self, regs: u32, inputs: u32, latest: bool) -> u32 {
        // A caller can lend its register suffix to a callee. Moving that
        // boundary changes the growth of a recursive stack and the collector
        // work debited on it. Pack only an independently owned register file.
        if self.sites.iter().any(|site| {
            matches!(site, Site::Charged(i)
            if i.lends_window())
        }) {
            return regs;
        }
        let mut used = vec![false; regs as usize];
        used[..inputs as usize].fill(true);
        for h in &self.handlers {
            used[h.catch_reg as usize] = true;
        }
        for site in &self.sites {
            let Site::Charged(i) = site else { continue };
            if latest && i.op == super::Op::CallMethod && i.args[2] + 1 < i.args[3] {
                // Removing every intervening slot would turn this call into a lent window.
                used[i.args[2] as usize + 1] = true;
            }
            for (k, operand) in i.op.operands().iter().enumerate() {
                let at = i.args[k] as usize;
                match operand {
                    Operand::Reg => used[at] = true,
                    Operand::Span => used[at..at + i.args[k + 1] as usize].fill(true),
                    _ => {}
                }
            }
        }
        let mut remap = Vec::with_capacity(used.len() + 1);
        let mut count = 0;
        for taken in used {
            remap.push(count);
            count += u32::from(taken);
        }
        remap.push(count);
        for site in &mut self.sites {
            let Site::Charged(i) = site else { continue };
            for (k, operand) in i.op.operands().iter().enumerate() {
                if matches!(operand, Operand::Reg | Operand::Span) {
                    i.args[k] = remap[i.args[k] as usize];
                }
            }
        }
        for h in &mut self.handlers {
            h.catch_reg = remap[h.catch_reg as usize];
        }
        count.max(1)
    }
}
