//! A definition kills its old value only on successful completion. A use
//! in a handler is added after that kill. The handler's catch register is
//! the only register the throw edge itself defines.
use super::{Graph, Normal, Op, Site};

fn remove(bits: &mut [u64], r: u32) {
    bits[r as usize / 64] &= !(1 << (r % 64));
}

impl Graph {
    /// Writes the registers needed before this site into `out` and returns
    /// whether its instruction must be emitted. Both analysis and deletion
    /// use this transfer, including calls that return via a saved frame.
    fn transfer(&self, pc: usize, live: &[u64], out: &mut [u64]) -> bool {
        let Site::Charged(i) = self.sites[pc] else {
            Self::normal_out(pc, Normal::Next, live, out);
            return false;
        };
        Self::normal_out(pc, i.normal(), live, out);
        let dst = i.args[0];
        if i.discardable() && !self.anchor[pc] && out[dst as usize / 64] & (1 << (dst % 64)) == 0 {
            return false;
        }
        if i.op.writes_destination() {
            remove(out, dst);
        }
        if i.op == Op::IteratorStep {
            remove(out, i.args[3]);
        }
        i.reads(|r| out[r as usize / 64] |= 1 << (r % 64));
        self.add_unwind(pc, live, out);
        true
    }

    pub(super) fn add_unwind(&self, pc: usize, live: &[u64], out: &mut [u64]) {
        let words = out.len();
        if let Some(k) = self.unwind[pc] {
            let h = self.handlers[k];
            for (w, (before, handler)) in out
                .iter_mut()
                .zip(&live[h.handler_pc as usize * words..])
                .enumerate()
            {
                let mask = if w == h.catch_reg as usize / 64 {
                    !(1 << (h.catch_reg % 64))
                } else {
                    u64::MAX
                };
                *before |= handler & mask;
            }
        }
    }

    pub(super) fn normal_out(pc: usize, normal: Normal, live: &[u64], out: &mut [u64]) {
        let words = out.len();
        let at = |dest: usize| &live[dest * words..(dest + 1) * words];
        match normal {
            Normal::Next | Normal::Resume => out.copy_from_slice(at(pc + 1)),
            Normal::Jump(dest) => out.copy_from_slice(at(dest)),
            Normal::Test(dest) => {
                out.copy_from_slice(at(pc + 1));
                for (w, v) in out.iter_mut().zip(at(dest)) {
                    *w |= v;
                }
            }
            Normal::Exit => out.fill(0),
        }
    }

    pub(super) fn remove_dead(&mut self, registers: usize, latest: bool) {
        self.allocate(registers, latest, latest);
    }

    fn allocate(&mut self, registers: usize, redirect: bool, single_arguments: bool) {
        let n = self.sites.len();
        let words = registers.div_ceil(64);
        // A large or slow-to-converge function keeps all its writes.
        if (n + 1).saturating_mul(words) > 262144 {
            return;
        }
        let mut live = vec![0; (n + 1) * words];
        let mut before = vec![0; words];
        let mut keep = vec![true; n];
        for _ in 0..32 {
            let mut changed = false;
            for pc in (0..n).rev() {
                keep[pc] = self.transfer(pc, &live, &mut before);
                let row = &mut live[pc * words..(pc + 1) * words];
                if row != before {
                    row.copy_from_slice(&before);
                    changed = true;
                }
            }
            if !changed {
                for (s, k) in self.sites.iter_mut().zip(keep) {
                    if !k {
                        *s = Site::Bypass;
                    }
                }
                if redirect && self.destinations(&live, words) {
                    // A redirected definition starts its new lifetime earlier.
                    self.allocate(registers, false, single_arguments);
                } else {
                    self.coalesce(registers, &live, single_arguments);
                }
                return;
            }
        }
    }
}
