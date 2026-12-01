//! Calls and returns the run loop completes where it stands (LLP 1189
//! §12.3).
//!
//! A function's registers are a window of the realm's one register file,
//! and a call's record is 32 bytes of the frame stack. A call of a closure
//! whose callee keeps no original arguments, and a return to a caller in
//! the same run, each move one record and the file's length: the loop does
//! both here and goes on in the other function, with no step through the
//! general path. What each leaves is what `Realm::frame`,
//! `Realm::frame_in_place` and `Realm::pop` leave: the same registers, the
//! same records, the same charge asked of the heap. Either declines, having
//! changed nothing, where the general path does more than that, and the
//! instruction then takes that path.
use super::*;
use exact_js_vm_api::bytecode::Op;

impl Realm {
    /// The realm's charge less its registers' and its frames', the two
    /// terms a call or a return moves: `sum` where it holds one, or the
    /// charge summed now and kept there. A development build holds a kept
    /// sum to the charge summed again at every asking.
    #[inline(always)]
    pub(super) fn charge_less_windows(&self, sum: &mut Option<usize>) -> usize {
        let moving = 8 * self.regs.len() + 48 * self.frames.len();
        let other = *sum.get_or_insert_with(|| self.charged().saturating_sub(moving));
        debug_assert_eq!(other.saturating_add(moving), self.charged());
        other
    }

    /// Completes the running frame's `inst` if it is a call or a return
    /// this module takes, and answers whether it did. The frame's `pc` is
    /// already past it. It is a function of its own, so the loop that calls
    /// it holds none of its text.
    #[inline(never)]
    pub(super) fn window_step(
        &mut self,
        p: &verify::Program,
        inst: verify::Instruction,
        boundary: usize,
    ) -> bool {
        match inst.op {
            Op::Call | Op::CallMethod => self.window_call(p, inst, &mut None),
            Op::Return => self.window_return(inst.args[0], boundary),
            _ => false,
        }
    }

    /// A call of a closure. The callee's window begins at the receiver's
    /// register where the verifier lends it (`Realm::frame_in_place`), so
    /// no argument moves; any other call's begins at the file's end and its
    /// arguments are copied there from the caller's registers, through no
    /// vector. It declines a target that is not a closure, a callee that
    /// keeps its original arguments or has 4,096 registers or more (whose
    /// frame is paid for in fuel), a stack at its limit, and a reservation
    /// that would collect or be refused.
    /// `sum` is the realm's charge less its registers' and its frames'
    /// where a run of paid blocks has asked it (`charge_less_windows`).
    #[inline(always)]
    pub(super) fn window_call(
        &mut self,
        p: &verify::Program,
        inst: verify::Instruction,
        sum: &mut Option<usize>,
    ) -> bool {
        let [a, b, c, d, e] = inst.args;
        let frame = self.frames.last().unwrap();
        let (base, caller) = (frame.base(), frame.func);
        let target = self.regs[base + b as usize];
        // A target of another kind is told by its word, with no error made
        // for it: most calls of a program are of built-ins.
        let Some(func) = (self.state.heap)
            .optional_record_bytes(target, K::Closure)
            .and_then(|words| heap::word_at(words, 0).ok())
            .and_then(V::as_number)
        else {
            return false;
        };
        let func = func as u32;
        let Some(body) = p.functions.get(func as usize) else {
            return false;
        };
        let count = body.registers as usize;
        if body.preserve_args
            || count >= 4096
            || self.frames.len() + self.delegating.len() >= vm::FRAME_LIMIT
        {
            return false;
        }
        let method = inst.op == Op::CallMethod;
        let (start, len) = if method { (d, e) } else { (c, d) };
        let argc = usize::from(method) + len as usize;
        let top = self.regs.len();
        let lent = method && c + 1 == start && p.functions[caller as usize].windows;
        let at = if lent { base + c as usize } else { top };
        let end = (at + count).max(top);
        // What the frame asks of the heap: its registers past the file's
        // end and its record.
        let other = self.charge_less_windows(sum);
        let frames = self.frames.len();
        let wanted = other.checked_add(8 * end + 48 * (frames + 1));
        // Seeded: the sum is asked as it stood before the frame.
        #[cfg(test)]
        let wanted = if self.word_seed == 8 {
            other.checked_add(8 * top + 48 * frames)
        } else {
            wanted
        };
        let Some(wanted) = wanted.filter(|&v| {
            v <= self.state.limits.heap_bytes && v as u64 <= self.state.threshold && end < 1 << 31
        }) else {
            return false;
        };
        self.reservations = self.reservations.wrapping_add(1);
        #[cfg(test)]
        self.asked.push(wanted);
        #[cfg(not(test))]
        let _ = wanted;
        #[cfg(debug_assertions)]
        counts::bump(&self.state.counts.frames, 1);
        self.count_call(counts::ORDINARY);
        if lent {
            // Seeded: the window is cleared one register short, from the
            // register after the callee's first local.
            #[cfg(test)]
            let cleared = at + argc + usize::from(self.window_seed == 1 && at + argc < top);
            #[cfg(not(test))]
            let cleared = at + argc;
            self.regs[cleared..top].fill(V::UNDEFINED);
            self.regs.resize(end, V::UNDEFINED);
        } else {
            self.regs.resize(end, V::UNDEFINED);
            let n = argc.min(count);
            let from = base + start as usize;
            if method && n != 0 {
                self.regs[at] = self.regs[base + c as usize];
                self.regs.copy_within(from..from + n - 1, at + 1);
            } else {
                self.regs.copy_within(from..from + n, at);
            }
            #[cfg(debug_assertions)]
            counts::bump(&self.state.counts.copied_registers, n as u64);
        }
        self.frames.push(Frame {
            closure: target,
            func,
            pc: 0,
            base: at as u32,
            top: top as u32,
            argc_flags: argc as u32,
            dest: a,
        });
        #[cfg(test)]
        self.seeded_write_below(at);
        true
    }

    /// A return to a caller in this run: the record leaves as `Realm::pop`
    /// takes it, with a constructor's receiver in place of a value that is
    /// no object, and the value goes to the caller's register, through
    /// every caller that forwards its callee's return, whose record leaves
    /// too. It declines the return that ends the run, and one a class's
    /// fields, a generator, an async function or a delegation has more to
    /// do for.
    #[inline(always)]
    pub(super) fn window_return(&mut self, a: u32, boundary: usize) -> bool {
        let depth = self.frames.len();
        if depth < boundary + 2 || self.special_return() {
            return false;
        }
        // The frame the value goes to: the first below that does not
        // forward its callee's return, which must be one of this run's.
        let mut to = depth - 2;
        while self.frames[to].forward_return() {
            if to <= boundary {
                return false;
            }
            to -= 1;
        }
        let base = self.frames[depth - 1].base();
        let value = self.constructor_result(self.regs[base + a as usize]);
        let mut dest = self.pop().dest;
        while self.frames.len() > to + 1 {
            dest = self.pop().dest;
        }
        // Seeded: the value stays out of the caller's register.
        #[cfg(test)]
        let dest = if self.window_seed == 3 {
            call::DISCARD
        } else {
            dest
        };
        if dest != call::DISCARD {
            let to = self.frames[to].base();
            self.regs[to + dest as usize] = value;
        }
        true
    }
}
