//! The arms of a run of paid blocks that need the realm (LLP 1189 §12.3).
//!
//! Each completes its instruction as the loop's other paths do, or leaves
//! having changed nothing. The paths it stands for debit the realm as they
//! go; a run of paid blocks holds the fuel it has not taken, of which the
//! units of the block's words not yet run are already out. So a surcharge
//! is taken from the fuel left where that covers it, and where it does not
//! the units of the words after the instruction come back first: the run
//! then stands unpaid just past the instruction, or, where even those do
//! not cover the surcharge, with nothing left and the instruction's value
//! unwritten, which is where a unit an instruction ends that turn.
use super::words::{Paid, Registers};
use super::*;
#[cfg(debug_assertions)]
use crate::counts;
use crate::{ic, vm};

/// How a surcharge was met.
#[derive(PartialEq)]
enum Pay {
    /// From the fuel left: the run goes on.
    Taken,
    /// With fuel this descent did not hold, the units of the block's words
    /// not yet run among it: the run stands just past the instruction, its
    /// block unpaid.
    Stand,
    /// Not at all: the turn's fuel is spent and the instruction's value is
    /// not written.
    Out,
}

impl Paid<'_> {
    /// The realm's arm for `opcode`, the opcode of `word`'s instruction:
    /// `at` is the index after it, which a jump, a call or a return moves,
    /// and `regs` the running frame's window, which a call or a return
    /// replaces.
    #[inline(always)]
    pub(super) fn arm(
        &mut self,
        opcode: u8,
        word: Word,
        regs: &mut Registers<'_>,
        at: &mut u32,
    ) -> Step {
        match opcode {
            GET_PROP => self.property(word, regs, *at),
            SET_PROP => self.store(word, *at),
            CALL | CALL_METHOD | WIDE => self.call(word, regs, at),
            STORE_CELL | IS_FORWARDING_THUNK => self.plain(word),
            RETURN => self.back(word, regs, at),
            JUMP_IF_FALSE | JUMP_IF_TRUE | EQ | BIT_AND | BIT_OR | BIT_XOR | SHL | SHR | USHR
            | CORE_GLOBAL => self.rare(word, at),
            LOAD_CONST | STRICT_EQ | TYPE_OF | GET_ELEM | HAS_PROPERTY => self.read(word, *at),
            _ => Step::Leave,
        }
    }

    /// Control stands at the start of the block at `at`: its charge, or
    /// `Short` with nothing taken.
    #[inline(always)]
    fn enter(&mut self, at: u32) -> Step {
        let charge = u64::from(self.code[at as usize].charge);
        if self.left < charge {
            return Step::Short;
        }
        self.left -= charge;
        Step::Done
    }

    /// Takes the surcharge `fuel` of the instruction before `after`.
    #[inline(always)]
    fn pay(&mut self, fuel: u64, after: u32) -> Pay {
        if fuel <= self.left {
            self.left -= fuel;
            return Pay::Taken;
        }
        self.pay_beyond(fuel, after)
    }

    /// The fuel of this descent does not cover the surcharge. The fuel
    /// beyond it and the units of the block's words after the instruction
    /// come back, and where they cover it the descent ends just past the
    /// instruction with that block unpaid: a descent that went on with all
    /// the run's fuel would dispatch words without bound, and a build that
    /// keeps a handler's frame for the next would keep that many.
    #[cold]
    #[inline(never)]
    fn pay_beyond(&mut self, fuel: u64, after: u32) -> Pay {
        let all = self.left
            + std::mem::take(&mut self.beyond)
            + u64::from(self.code[after as usize].charge);
        if fuel <= all {
            self.left = all - fuel;
            return Pay::Stand;
        }
        self.left = 0;
        Pay::Out
    }

    /// Whether the root the general path reserves for a computed key could
    /// not collect, as the loop asks it.
    fn room(&mut self) -> bool {
        let realm = &*self.realm;
        let other = realm.charge_less_windows(&mut self.sum);
        let moving = 8 * realm.regs.len() + 48 * realm.frames.len();
        other.checked_add(moving + 8).is_some_and(|v| {
            v <= realm.state.limits.heap_bytes && v as u64 <= realm.state.threshold
        })
    }

    /// A named read from its site's entry (`ic::InlineReads::property`).
    #[inline(never)]
    fn property(&mut self, word: Word, regs: &mut Registers<'_>, after: u32) -> Step {
        let Some([a, b, key, site]) = word.packed_operands(Op::GetProp) else {
            return Step::Leave;
        };
        let realm = &mut *self.realm;
        let state = &realm.state;
        let mut reads = ic::InlineReads::new(
            &state.heap,
            &state.attributes,
            &state.views,
            state.object_proto,
            &mut realm.feedback,
            self.body.site_row,
            None,
            None,
            #[cfg(debug_assertions)]
            (false, false, false, false, false, false),
        );
        let Some((value, fuel)) = reads.property(regs[b as usize], key, site) else {
            return Step::Leave;
        };
        #[cfg(debug_assertions)]
        {
            counts::bump(&state.counts.inline_reads, 1);
            counts::bump(&state.counts.paid_reads, 1);
        }
        // Seeded: a read's surcharge is not taken.
        #[cfg(test)]
        let fuel = if self.seed == 6 { 0 } else { fuel };
        let pay = self.pay(fuel, after);
        if pay != Pay::Out {
            regs[a as usize] = value;
        }
        if pay == Pay::Taken {
            Step::Done
        } else {
            Step::Short
        }
    }

    /// A store its site remembers (`Realm::store_site`).
    #[inline(never)]
    fn store(&mut self, word: Word, after: u32) -> Step {
        let site = (self.realm).store_site(word, self.base, self.body.site_row);
        let Ok(site) = site else {
            // The loop answers what reading the site did.
            self.for_loop = true;
            return Step::Leave;
        };
        let Some((holder, at, value, fuel)) = site else {
            return Step::Leave;
        };
        // Seeded: a store's surcharge is not taken.
        #[cfg(test)]
        let fuel = if self.seed == 7 { 0 } else { fuel };
        let pay = self.pay(fuel, after);
        if pay != Pay::Out {
            // The holder's record was read at this index just now.
            let stored = self.realm.state.heap.set_word(holder, at, value);
            debug_assert!(stored.is_ok());
            #[cfg(debug_assertions)]
            counts::bump(&self.realm.state.counts.paid_stores, 1);
        }
        if pay == Pay::Taken {
            Step::Done
        } else {
            Step::Short
        }
    }

    /// A call of a closure (`Realm::window_call`): the units of the
    /// caller's block after the call go back, and the run goes on at the
    /// callee's first block.
    #[inline(never)]
    fn call(&mut self, word: Word, regs: &mut Registers<'_>, at: &mut u32) -> Step {
        if !self.windows {
            return Step::Leave;
        }
        let inst = self.body.unpack(word);
        if !matches!(inst.op, Op::Call | Op::CallMethod) {
            return Step::Leave;
        }
        let after = *at;
        if !self.realm.window_call(self.p, inst, &mut self.sum) {
            return Step::Leave;
        }
        let depth = self.realm.frames.len();
        self.realm.frames[depth - 2].pc = after;
        #[cfg(debug_assertions)]
        {
            let counts = &self.realm.state.counts;
            counts::bump(&counts.general[inst.op as usize], 1);
            counts::bump(&counts.paid_calls, 1);
        }
        // Seeded: the caller's units stay taken.
        #[cfg(test)]
        let back = self.seed != 4;
        #[cfg(not(test))]
        let back = true;
        if back {
            self.left += u64::from(self.code[after as usize].charge);
        }
        self.frame(regs, at);
        self.enter(*at)
    }

    /// A return to a caller in this run (`Realm::window_return`): the run
    /// goes on at the block the caller's record names.
    #[inline(never)]
    fn back(&mut self, word: Word, regs: &mut Registers<'_>, at: &mut u32) -> Step {
        if !self.windows {
            return Step::Leave;
        }
        let Some([a, ..]) = word.packed_operands(Op::Return) else {
            return Step::Leave;
        };
        let realm = &mut *self.realm;
        let held = realm.constructors.len() + realm.resumptions.len();
        if !realm.window_return(a, self.boundary) {
            return Step::Leave;
        }
        // A constructor's or a resumption's record left with the frame, so
        // the sum is asked again.
        if realm.constructors.len() + realm.resumptions.len() != held {
            self.sum = None;
        }
        #[cfg(debug_assertions)]
        {
            counts::bump(&realm.state.counts.general[Op::Return as usize], 1);
            counts::bump(&realm.state.counts.paid_returns, 1);
        }
        self.frame(regs, at);
        // Seeded: the block the return lands in is not charged.
        #[cfg(test)]
        if self.seed == 5 {
            return Step::Done;
        }
        self.enter(*at)
    }

    /// The realm's running frame becomes the run's: its function, its
    /// window and the index its record holds.
    #[inline(always)]
    fn frame(&mut self, regs: &mut Registers<'_>, at: &mut u32) {
        *at = self.reload();
        *regs = self.window();
    }

    /// A captured variable's cell written in place, and whether a closure
    /// forwards its call: each as the general path completes it, for its
    /// instruction's unit alone.
    #[inline(never)]
    fn plain(&mut self, word: Word) -> Step {
        let (realm, base) = (&mut *self.realm, self.base);
        if let Some([a, b, ..]) = word.packed_operands(Op::StoreCell) {
            let (cell, value) = (realm.regs[base + a as usize], realm.regs[base + b as usize]);
            // Before fuel schedule 6 a cell is made again.
            if self.p.fuel_version < 6 || realm.state.heap.record_bytes(cell, K::Cell).is_err() {
                return Step::Leave;
            }
            return match realm.state.heap.set_word(cell, 0, value) {
                Ok(()) => Step::Done,
                Err(_) => Step::Leave,
            };
        }
        let Some([a, b, ..]) = word.packed_operands(Op::IsForwardingThunk) else {
            return Step::Leave;
        };
        let Ok(forwards) = realm.is_forwarding_thunk(realm.regs[base + b as usize]) else {
            return Step::Leave;
        };
        realm.regs[base + a as usize] = V::bool(forwards);
        Step::Done
    }

    /// The cases `Word::step_rare` completes; a jump among them enters the
    /// block it lands in.
    #[inline(never)]
    fn rare(&mut self, word: Word, at: &mut u32) -> Step {
        let jump = matches!(word.opcode(), JUMP_IF_FALSE | JUMP_IF_TRUE);
        let regs = &mut self.realm.regs[self.base..];
        if !word.step_rare(regs, &self.p.helpers, self.p.fuel_version >= 7, at) {
            return Step::Leave;
        }
        if jump {
            self.enter(*at)
        } else {
            Step::Done
        }
    }

    /// The reads the loop completes: a string constant the turn has made,
    /// strict equality of strings and `typeof` (`Word::step_string`), an
    /// array's element, and a computed read or `in` the realm remembers
    /// (`ic::InlineReads::execute`).
    #[inline(never)]
    fn read(&mut self, word: Word, after: u32) -> Step {
        let room = word.computed_read() && self.room();
        // The fuel a unit an instruction would have left after this one.
        let unit_left = self.left + self.beyond + u64::from(self.code[after as usize].charge);
        #[cfg(debug_assertions)]
        let taken = self.taken(unit_left);
        let realm = &mut *self.realm;
        let current = vm::state_strings_current(realm);
        let generation = realm.string_generation;
        let state = &realm.state;
        let regs = &realm.regs[self.base..];
        let read = if word.reads_strings() {
            word.step_string(
                regs,
                &state.heap,
                current.then_some(&realm.names),
                unit_left,
                #[cfg(debug_assertions)]
                work::Pending {
                    reading: &realm.work_reading,
                    spent: state.fuel.saturating_add(taken),
                },
                #[cfg(test)]
                false,
            )
        } else {
            let mut reads = ic::InlineReads::new(
                &state.heap,
                &state.attributes,
                &state.views,
                state.object_proto,
                &mut realm.feedback,
                self.body.site_row,
                current.then_some((&realm.constant_strings[..], generation)),
                (!realm.gc_stress).then_some((&realm.keyed, generation)),
                #[cfg(debug_assertions)]
                (false, false, false, false, false, false),
            );
            if word.loads_constant() {
                reads.constant(word, &self.p.constants)
            } else {
                let read = reads.execute(word, regs, room);
                #[cfg(debug_assertions)]
                if read.is_some() {
                    counts::bump(&state.counts.inline_reads, 1);
                }
                read
            }
        };
        let Some((dest, value, fuel)) = read else {
            return Step::Leave;
        };
        let pay = self.pay(fuel, after);
        if pay != Pay::Out {
            self.realm.regs[self.base + dest] = value;
        }
        if pay == Pay::Taken {
            Step::Done
        } else {
            Step::Short
        }
    }
}
