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
    /// Completes the running frame's `word` if it is a call or a return
    /// this module takes, and answers whether it did. The frame's `pc` is
    /// already past it. It is a function of its own, so the loop that calls
    /// it holds none of its text.
    #[inline(never)]
    pub(super) fn window_step(
        &mut self,
        p: &verify::Program,
        word: dispatch::Word,
        boundary: usize,
    ) -> bool {
        let func = self.frames.last().unwrap().func;
        let inst = p.functions[func as usize].unpack(word);
        match inst.op {
            Op::Call | Op::CallMethod => self.window_call(p, inst),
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
    #[inline(always)]
    fn window_call(&mut self, p: &verify::Program, inst: verify::Instruction) -> bool {
        let [a, b, c, d, e] = inst.args;
        let frame = self.frames.last().unwrap();
        let (base, caller) = (frame.base(), frame.func);
        let target = self.regs[base + b as usize];
        let Some(func) = (self.state.heap)
            .first_word(target, K::Closure)
            .ok()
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
        let wanted = self.charged().checked_add((end - top) * 8 + 48);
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

    /// A return to a caller in this run: the record leaves, the file is cut
    /// to its length before the call, a lent window's registers are cleared
    /// and the value goes to the caller's register. It declines the return
    /// that ends the run, and one whose frame a constructor, a class's
    /// fields, a generator, an async function, a delegation or a forwarding
    /// caller has more to do for.
    #[inline(always)]
    fn window_return(&mut self, a: u32, boundary: usize) -> bool {
        let depth = self.frames.len();
        if depth < boundary + 2 {
            return false;
        }
        let (frame, caller) = (&self.frames[depth - 1], &self.frames[depth - 2]);
        if frame.iterator_result()
            || caller.forward_return()
            || self.pause.is_some()
            || self.deliveries.last().is_some_and(|(at, _)| *at == depth)
            || self.derived_fields.last().is_some_and(|e| e.depth == depth)
            || self.constructors.last().is_some_and(|e| e.depth == depth)
            || self.resumptions.last().is_some_and(|(at, _)| *at == depth)
        {
            return false;
        }
        let (base, top, dest) = (frame.base(), frame.top(), frame.dest);
        let to = caller.base();
        let value = self.regs[base + a as usize];
        self.frames.pop();
        self.regs.truncate(top);
        // Seeded: a lent window's values stay in the caller's registers,
        // or the value stays out of the caller's register.
        #[cfg(test)]
        let (keeps, lost) = (self.window_seed == 5, self.window_seed == 3);
        #[cfg(not(test))]
        let (keeps, lost) = (false, false);
        if base < top && !keeps {
            self.regs[base..top].fill(V::UNDEFINED);
        }
        if dest != call::DISCARD && !lost {
            self.regs[to + dest as usize] = value;
        }
        true
    }
}
