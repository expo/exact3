use super::*;
use exact_js_vm_api::bytecode::Op;
use heap::type_error;
use suspension::{Delivery, Segment};
use verify::Literal;
/// The frames a call may stack, the generators delegating for running
/// frames included.
pub(crate) const FRAME_LIMIT: usize = 10_000;
pub(crate) enum Control {
    Next,
    Return(V),
    Throw(V),
}
/// One run of the loop: every instruction it completes, through branches,
/// up to the one the general path takes; its value is that instruction, its
/// function and the position it ends at, or nothing where the run ended by
/// completing a call or a return (`window_step`) and another frame runs,
/// or by completing the one word a run of paid blocks left it: where such
/// runs run the realm's words (`Realm::pays`), `dispatch` tries one first
/// (`dispatch::Paid::run`) and this loop takes only what that run would
/// not. A
/// build compiles this text once, where it runs fastest or nests least (LLP
/// 1189 E1). An optimized build expands it in `dispatch`: the loop's state
/// is `dispatch`'s own, the program's constants are read in the arms that
/// take one, and the instruction is unpacked into the slot `execute` reads.
/// An unoptimized build keeps every arm's slots in the frame of the
/// function that holds the loop, so there it is the body of `span`, which
/// has returned before that instruction runs: a native callback nests none
/// of it.
macro_rules! run_loop {
    ($self:ident, $p:ident, $boundary:expr) => {{
        let f = $self.frames.last().unwrap();
        let (func, base, closure, argc, upval_base) =
            (f.func, f.base(), f.closure, f.argc(), f.upval_base());
        let body = &$p.functions[func as usize];
        let registers = body.registers as usize;
        #[cfg(debug_assertions)]
        let seeded = $self.general_dispatch();
        #[cfg(all(test, debug_assertions))]
        let seeded = seeded || $self.general_loop;
        #[cfg(debug_assertions)]
        let record_words = $self.seeded(counts::Seed::RecordWord);
        // Where runs of paid blocks run the realm's words (`Realm::pays`),
        // the loop completes one word, which such a run left it, and ends.
        let pays = $self.pays();
        let mut again = false;
        // A call of a closure and a return to a caller in this run complete
        // in the loop (`window_step`) unless the realm is seeded to run its
        // words another way or collects at every reservation, which the
        // general path's frames do.
        let windows = !$self.gc_stress;
        #[cfg(debug_assertions)]
        let windows = windows && $self.seeds == 0;
        #[cfg(test)]
        let windows = windows && !$self.general_loop;
        // From fuel schedule 7 a bitwise operator on numbers completes in
        // the span; earlier schedules keep the general path's reservations.
        let bitwise = $p.fuel_version >= 7;
        // The seeded helper search leaves every `CoreGlobal` to the general path.
        let helpers: &[Option<V>] = if $self.seeded(counts::Seed::HelperSearch) {
            &[]
        } else {
            &$p.helpers
        };
        let mut pc = f.pc;
        let inst = loop {
            if pays && std::mem::replace(&mut again, true) {
                $self.frames.last_mut().unwrap().pc = pc;
                break None;
            }
            if $self.remaining == 0 {
                $self.frames.last_mut().unwrap().pc = pc;
                return Err(Failure::Limit(LimitKind::Fuel));
            }
            // One run: every instruction completed here, through
            // branches, until one needs the general path or the fuel is
            // gone. `left` is the fuel not yet spent; the run debits what
            // it used once, where it ends. A metered read reserves its
            // surcharge before storing its answer.
            let entry = $self.remaining;
            let mut left = entry;
            // A string constant made earlier in the turn, while no
            // collection has run since, is the answer the general path gives.
            #[cfg(debug_assertions)]
            let span_seeds = (
                $self.seeded(counts::Seed::SpanReads),
                $self.seeded(counts::Seed::SpanAbsenceUnguarded),
                $self.seeded(counts::Seed::PrototypeIdentity),
                $self.seeded(counts::Seed::SiblingParent),
                $self.seeded(counts::Seed::DictionarySlotShaped),
                $self.seeded(counts::Seed::SiteMiss),
            );
            let turn_strings = state_strings_current($self)
                .then_some((&$self.constant_strings[..], $self.string_generation));
            // A realm seeded to check a key's kind before its bytes, or
            // one whose every reservation collects, leaves computed reads
            // to the general path that does so.
            let stressed = $self.gc_stress;
            let general = $self.seeded(counts::Seed::KeyBytes) || stressed;
            #[cfg(test)]
            let general = general || $self.general_loop;
            let keyed = (!general).then_some((&$self.keyed, $self.string_generation));
            // The names made earlier in the turn answer `typeof` as the
            // general path would.
            let engine_names = turn_strings.is_some() && !$self.seeded(counts::Seed::EngineNames);
            #[cfg(not(test))]
            let strings = true;
            #[cfg(test)]
            let strings = !$self.string_steps_off && !$self.general_loop;
            // Whether the root the general path reserves for a computed
            // key could not collect: nothing in a run allocates, so the
            // answer, asked at the first computed read, holds to its end.
            let mut room = None;
            let state = &mut $self.state;
            let mut inline = ic::InlineReads::new(
                &state.heap,
                &state.attributes,
                &state.views,
                state.object_proto,
                &mut $self.feedback,
                body.site_row,
                turn_strings,
                keyed,
                #[cfg(debug_assertions)]
                span_seeds,
            );
            let names = engine_names.then_some(&$self.names);
            let (caller_regs, regs) = $self.regs.split_at_mut(base);
            let upvals: &[V] = match upval_base {
                Some(at) => &caller_regs[at..],
                None => &[],
            };
            // Seeded: the loop counts one argument more, or reads each
            // capture of a callback from the register after its own.
            #[cfg(test)]
            let (argc, upvals) = match $self.loop_seed {
                4 => (argc + 1, upvals),
                5 if upvals.len() > 1 => (argc, &upvals[1..]),
                _ => (argc, upvals),
            };
            let exit = loop {
                if left == 0 {
                    break Exit::Spent;
                }
                #[cfg(test)]
                if $self.general_loop && left != entry {
                    break Exit::Ran;
                }
                if pays && left != entry {
                    break Exit::Ran;
                }
                let word = body.code[pc as usize].word;
                pc += 1;
                left -= 1;
                // A seeded realm completes one instruction a dispatch.
                #[cfg(debug_assertions)]
                let word = if seeded || record_words {
                    word.scalar()
                } else {
                    word
                };
                #[cfg(test)]
                let word = if $self.unfused { word.scalar() } else { word };
                #[cfg(debug_assertions)]
                if word.reduction_index().is_none() {
                    counts::bump(&state.counts.ops[word.scalar().opcode() as usize], 1);
                }
                #[cfg(debug_assertions)]
                if (seeded && word.seeded_general()) || (record_words && word.reads_record()) {
                    break Exit::General(word);
                }
                #[cfg(debug_assertions)]
                let (first, before) = (pc as usize, left);
                #[cfg(test)]
                let (paid, at) = (left, pc);
                let step = word.step::<false>(
                    word.opcode(),
                    &mut dispatch::Registers::new(&mut *regs, registers),
                    upvals,
                    &mut state.globals,
                    &state.heap,
                    closure,
                    argc,
                    &$p.constants,
                    &body.code,
                    &mut pc,
                    &mut left,
                    #[cfg(test)]
                    ($self.window_seed == 4),
                );
                if step != dispatch::Step::Leave {
                    // The instructions a fused word completed after its
                    // first are counted as their own words would be.
                    #[cfg(debug_assertions)]
                    for at in first..first + (before - left) as usize {
                        let opcode = body.code[at].word.scalar().opcode();
                        counts::bump(&state.counts.ops[opcode as usize], 1);
                        counts::bump(&state.counts.fused, 1);
                    }
                    #[cfg(test)]
                    if $self.fused_unpaid {
                        left = paid;
                    }
                    // Seeded: a fused copy stopped by the fuel makes its
                    // second copy anyway.
                    #[cfg(test)]
                    if $self.fused_late_copy && left == 0 && pc == at {
                        word.seeded_second_copy(regs);
                    }
                    continue;
                }
                let word = word.scalar();
                if word.rare() && word.step_rare(regs, helpers, bitwise, &mut pc) {
                    continue;
                }
                #[cfg(test)]
                if $self.general_loop {
                    break Exit::General(word);
                }
                let read = if word.loads_constant() {
                    inline.constant(word, &$p.constants)
                } else if strings && word.reads_strings() {
                    let read = word.step_string(
                        regs,
                        &state.heap,
                        names,
                        left,
                        #[cfg(debug_assertions)]
                        work::Pending {
                            reading: &$self.work_reading,
                            spent: state.fuel.saturating_add(entry - left),
                        },
                        #[cfg(test)]
                        ($self.string_seed == 4),
                    );
                    #[cfg(test)]
                    let read = read.map(|(dest, value, fuel)| match $self.string_seed {
                        1 => (dest, value, 0),
                        2 if value.as_bool().is_some() => {
                            (dest, V::bool(value != V::bool(true)), fuel)
                        }
                        3 if value.as_bool().is_none() => (dest, V::UNDEFINED, fuel),
                        _ => (dest, value, fuel),
                    });
                    read
                } else {
                    if room.is_none() && word.computed_read() {
                        let wanted = charged!($self, state, base + regs.len()).checked_add(8);
                        room = Some(wanted.is_some_and(|v| {
                            v <= state.limits.heap_bytes && v as u64 <= state.threshold
                        }));
                    }
                    let read = inline.execute(word, regs, room == Some(true));
                    #[cfg(debug_assertions)]
                    if read.is_some() {
                        counts::bump(&state.counts.inline_reads, 1);
                    }
                    read
                };
                if let Some((dest, value, fuel)) = read {
                    if fuel > left {
                        break Exit::Short;
                    }
                    left -= fuel;
                    regs[dest] = value;
                    continue;
                }
                break Exit::General(word);
            };
            #[cfg(test)]
            {
                $self.block_debits += 1;
            }
            let word = match exit {
                // Nothing is left for the next instruction: the turn ends
                // at it, with all its fuel spent.
                Exit::Spent => {
                    $self.spend(entry)?;
                    continue;
                }
                // A surcharge the fuel cannot cover ends the turn after
                // its instruction, with all its fuel spent.
                Exit::Short => {
                    $self.frames.last_mut().unwrap().pc = pc;
                    $self.spend($self.remaining)?;
                    return Err(Failure::Limit(LimitKind::Fuel));
                }
                Exit::Ran => {
                    $self.spend(entry - left)?;
                    continue;
                }
                Exit::General(word) => word,
            };
            if let Some(index) = word.reduction_index() {
                // A reduction is tried with the fuel its own word has not
                // yet taken, and answers before that word is counted.
                $self.spend(entry - left - 1)?;
                if $self.reduce_bytes(&body.reductions[index], base).is_some() {
                    #[cfg(debug_assertions)]
                    counts::bump(&$self.state.counts.reductions, 1);
                    pc -= 1;
                    continue;
                }
                #[cfg(debug_assertions)]
                counts::bump(&$self.state.counts.ops[word.opcode() as usize], 1);
                $self.spend(1)?;
            } else {
                $self.spend(entry - left)?;
            }
            $self.frames.last_mut().unwrap().pc = pc;
            if $self.store_hit(word, base, body.site_row)? || $self.add_hit(word, base)? {
                continue;
            }
            let inst = body.unpack(word);
            #[cfg(debug_assertions)]
            counts::bump(&$self.state.counts.general[inst.op as usize], 1);
            // A call or a return completed here leaves another frame
            // running: the run ends with no instruction for the general
            // path, and the next begins in that frame.
            if windows
                && matches!(inst.op, Op::Call | Op::CallMethod | Op::Return)
                && $self.window_step(&$p, inst, $boundary)
            {
                break None;
            }
            break Some(inst);
        };
        inst.map(|inst| (inst, func, pc))
    }};
}
impl Realm {
    /// An error's stack: the newest 32 frames, where a generator suspended
    /// at a delegation point for a running frame stands as the frame the
    /// iterator record's route keeps for it, just outside the frame it
    /// delegates to.
    pub(super) fn stack_text(&mut self, header: &[u8]) -> Run<V> {
        const LINES: usize = 32;
        let mut lines: Vec<(u32, u32)> = Vec::with_capacity(LINES);
        let mut delivered = self.deliveries.len();
        let mut suspended = self.delegating.len();
        for depth in (1..=self.frames.len()).rev() {
            if lines.len() == LINES {
                break;
            }
            let frame = &self.frames[depth - 1];
            lines.push((frame.func, frame.pc));
            while delivered > 0 && self.deliveries[delivered - 1].0 > depth {
                delivered -= 1;
            }
            if delivered == 0 || self.deliveries[delivered - 1].0 != depth {
                continue;
            }
            if let Delivery::Delegated { outer, inner } = self.deliveries[delivered - 1].1 {
                let most = LINES - lines.len();
                lines.extend(self.delegators(outer, inner, most, &mut suspended)?);
            }
        }
        let mut bytes = header.to_vec();
        for (func, pc) in lines {
            bytes.extend(format!("\n    at function {func} (pc {})", pc.saturating_sub(1)).bytes())
        }
        self.text(&bytes)
    }
    /// Globals 2 to 4 hold the global object, symbol registry and well-known
    /// symbols. Only the initializer stores them, each once and with an object; a slot's value
    /// is the record of its publication, which a checkpoint keeps. Any other
    /// store is refused and retires the realm, so a partly published set is
    /// never observed. The initializer publishes its global object before
    /// executing the module body.
    fn publish_reserved(&mut self, slot: u32, value: V, func: u32) -> Run<()> {
        let init = self.program()?.exports.get("__init__").copied();
        let slot = slot as usize;
        let earlier = self.state.globals[2..slot].iter().all(|v| v.is_object());
        if init != Some(func)
            || !value.is_object()
            || self.state.globals[slot] != V::UNDEFINED
            || !earlier
        {
            self.retired = true;
            return Err(Refusal::new(
                "ReservedGlobal",
                "the module initializer publishes globals 2 to 4 once, in order",
            )
            .into());
        }
        self.state.globals[slot] = value;
        if slot == 4 {
            self.install_selected_globals(self.state.globals[2])?;
        }
        Ok(())
    }
    /// The fuel schedule of the loaded program: a checkpoint keeps the one
    /// it was written under.
    pub(crate) fn fuel_version(&self) -> u32 {
        self.state
            .program
            .as_ref()
            .map_or(if self.state.heap.releases_slots { 6 } else { 5 }, |p| {
                p.0.fuel_version
            })
    }
    pub(crate) fn program_ref(&self) -> Run<&verify::Program> {
        self.state
            .program
            .as_ref()
            .map(|p| &*p.0)
            .ok_or_else(|| Refusal::new("NoModule", "load verified bytecode").into())
    }
    pub(crate) fn program(&self) -> Run<Rc<verify::Program>> {
        #[cfg(debug_assertions)]
        counts::bump(&self.state.counts.program_clones, 1);
        self.state
            .program
            .as_ref()
            .map(|p| p.0.clone())
            .ok_or_else(|| Refusal::new("NoModule", "load verified bytecode").into())
    }
    pub(super) fn check_frame_limit(&self) -> Run<()> {
        if self.frames.len() + self.delegating.len() >= FRAME_LIMIT {
            return Err(Failure::Thrown("RangeError: call stack depth".into()));
        }
        Ok(())
    }
    pub(super) fn frame(&mut self, func: u32, closure: V, args: &[V], dest: u32) -> Run<()> {
        self.check_frame_limit()?;
        #[cfg(debug_assertions)]
        counts::bump(&self.state.counts.frames, 1);
        let body = &self.program_ref()?.functions[func as usize];
        let (count, keep) = (body.registers as usize, body.preserve_args);
        #[cfg(debug_assertions)]
        let (count, keep) = if self.seeded(counts::Seed::FrameProgram) {
            (
                self.program()?.functions[func as usize].registers as usize,
                self.program()?.functions[func as usize].preserve_args,
            )
        } else {
            (count, keep)
        };
        let saved = if keep { args.len() } else { 0 };
        self.spend((count / 4096) as u64)?;
        self.ensure_roots(args, Some(closure), |_| (count + saved) * 8 + 48)?;
        let base = self.regs.len();
        self.regs.resize(base + count, V::UNDEFINED);
        let n = args.len().min(count);
        self.regs[base..base + n].copy_from_slice(&args[..n]);
        #[cfg(debug_assertions)]
        counts::bump(
            &self.state.counts.copied_registers,
            (n + if keep { args.len() } else { 0 }) as u64,
        );
        if keep {
            self.regs.extend_from_slice(args)
        }
        self.frames
            .push(Frame::new(func, closure, base, base, args.len(), dest)?);
        #[cfg(test)]
        self.seeded_write_below(base);
        Ok(())
    }
    /// From fuel schedule 8 a call whose receiver and arguments are the
    /// consecutive registers `at..at + argc` of the caller's window starts
    /// the callee's window at `at`, so no argument is copied. The verifier
    /// has proven every caller register from `at` up dead after the call
    /// (`liveness`). Those registers past the arguments are cleared before
    /// anything else, as the copying route clears them, so a collection sees
    /// the same values either way; a function that keeps its original
    /// arguments (for `arguments` or a rest parameter) copies them past its
    /// window, where `frame` puts them. The file grows only past its present
    /// end, and the return truncates it to its length before the call and
    /// clears what the window left below that length.
    pub(super) fn frame_in_place(
        &mut self,
        func: u32,
        closure: V,
        at: usize,
        argc: usize,
        dest: u32,
    ) -> Run<()> {
        let top = self.regs.len();
        // Seeded: the window is cleared one register short, from the
        // register after the callee's first local.
        #[cfg(test)]
        let cleared = at + argc + usize::from(self.window_seed == 1 && at + argc < top);
        #[cfg(not(test))]
        let cleared = at + argc;
        self.regs[cleared..top].fill(V::UNDEFINED);
        self.check_frame_limit()?;
        #[cfg(debug_assertions)]
        counts::bump(&self.state.counts.frames, 1);
        let body = &self.program_ref()?.functions[func as usize];
        let (count, keep) = (body.registers as usize, body.preserve_args);
        let saved = if keep { argc } else { 0 };
        self.spend((count / 4096) as u64)?;
        let end = (at + count + saved).max(top);
        self.ensure_roots(&[], Some(closure), |_| (end - top) * 8 + 48)?;
        self.regs.resize(end, V::UNDEFINED);
        if keep && !self.seeded(counts::Seed::WindowDropsArguments) {
            self.regs.copy_within(at..at + argc, at + count);
            #[cfg(debug_assertions)]
            counts::bump(&self.state.counts.copied_registers, argc as u64);
        }
        self.frames
            .push(Frame::new(func, closure, at, top, argc, dest)?);
        #[cfg(test)]
        self.seeded_write_below(at);
        Ok(())
    }
    /// Seeded: a callee writes the register below its window.
    #[cfg(test)]
    pub(super) fn seeded_write_below(&mut self, base: usize) {
        if self.window_seed == 2 && base > 0 {
            self.regs[base - 1] = V::UNDEFINED;
        }
    }
    /// Whether the running frame's windowed calls may begin their callee's
    /// window at the receiver (`verify::Body::windows`).
    pub(super) fn windows(&self) -> Run<bool> {
        let func = self.frames.last().unwrap().func;
        Ok(self.program_ref()?.functions[func as usize].windows)
    }
    pub(crate) fn function(&self, closure: V) -> Run<u32> {
        if self.seeded(counts::Seed::ClosureRead) {
            self.kind(closure, K::Closure)?;
        }
        Ok(self
            .state
            .heap
            .first_word(closure, K::Closure)?
            .as_number()
            .ok_or_else(type_error)? as u32)
    }
    pub(super) fn pop(&mut self) -> Frame {
        self.take_derived_fields();
        if self
            .constructors
            .last()
            .is_some_and(|entry| entry.depth == self.frames.len())
        {
            self.constructors.pop();
        }
        if self
            .resumptions
            .last()
            .is_some_and(|(depth, _)| *depth == self.frames.len())
        {
            self.resumptions.pop();
        }
        let frame = self.frames.pop().unwrap();
        let (base, top) = (frame.base(), frame.top());
        self.regs.truncate(top);
        // A window begun inside the caller's leaves its values there; the
        // caller reads none of those registers again.
        // Seeded: the window's values stay in the caller's registers.
        #[cfg(test)]
        let keeps = self.window_seed == 5;
        #[cfg(not(test))]
        let keeps = false;
        if base < top && !keeps && !self.seeded(counts::Seed::WindowKeepsValues) {
            self.regs[base..top].fill(V::UNDEFINED);
        }
        frame
    }
    pub(crate) fn run(&mut self, func: u32, closure: V, args: &[V], host: &mut dyn Host) -> Run<V> {
        let boundary = self.frames.len();
        self.frame(func, closure, args, 0)?;
        self.run_current(boundary, host)
    }
    #[cfg(debug_assertions)]
    pub fn peak_native_dispatch_depth(&self) -> u32 {
        self.peak_dispatch_depth
    }

    pub(super) fn run_current(&mut self, boundary: usize, host: &mut dyn Host) -> Run<V> {
        #[cfg(debug_assertions)]
        {
            self.dispatch_depth += 1;
            self.peak_dispatch_depth = self.peak_dispatch_depth.max(self.dispatch_depth);
        }
        let result = self.dispatch(boundary, host);
        #[cfg(debug_assertions)]
        {
            self.dispatch_depth -= 1;
        }
        result
    }

    /// Whether runs of paid blocks run this realm's words
    /// (`dispatch::Paid`): not where it is seeded to run them another way.
    #[inline(always)]
    fn pays(&self) -> bool {
        let pays = true;
        #[cfg(debug_assertions)]
        let pays = pays && self.seeds == 0;
        #[cfg(test)]
        let pays = pays
            && !(self.general_loop || self.unfused || self.fused_unpaid)
            && !self.fused_late_copy
            && self.loop_seed == 0
            && self.string_seed == 0
            && !self.string_steps_off;
        pays
    }

    fn dispatch(&mut self, boundary: usize, host: &mut dyn Host) -> Run<V> {
        let p = self.program()?;
        loop {
            // A run of paid blocks, which ends with what an instruction on
            // the general path answered, or leaves the loop a word.
            let paid = if self.pays() {
                // A realm that collects at every reservation makes its
                // frames on the general path.
                let windows = !self.gc_stress;
                #[cfg(test)]
                let seed = self.word_seed;
                dispatch::Paid::run(
                    self,
                    &p,
                    boundary,
                    windows,
                    host,
                    #[cfg(test)]
                    seed,
                )
            } else {
                None
            };
            let (step, func, pc) = match paid {
                Some(ended) => ended,
                None => {
                    #[cfg(not(debug_assertions))]
                    let run = run_loop!(self, p, boundary);
                    #[cfg(debug_assertions)]
                    let run = self.span(&p, boundary)?;
                    let Some((inst, func, pc)) = run else {
                        continue;
                    };
                    let scratch = self.roots.len();
                    let step = self.execute(inst, host);
                    self.roots.truncate(scratch);
                    (step, func, pc)
                }
            };
            let thrown = match step {
                Ok(Control::Next) => continue,
                Ok(Control::Return(value)) if !self.special_return() => {
                    let value = self.constructor_result(value);
                    let mut frame = self.pop();
                    while self.frames.len() > boundary
                        && self.frames.last().unwrap().forward_return()
                    {
                        frame = self.pop();
                    }
                    if self.frames.len() == boundary {
                        return Ok(value);
                    }
                    // Seeded: the value stays out of the caller's register.
                    #[cfg(test)]
                    if self.window_seed == 3 {
                        continue;
                    }
                    self.store_call(frame.dest, Some(value))?;
                    continue;
                }
                Ok(Control::Return(value)) => {
                    let segment = match self.pause.take() {
                        Some((frame, kind)) => Segment::Paused { frame, value, kind },
                        None => Segment::Returned(value),
                    };
                    match self.return_segment(segment, host) {
                        Ok((dest, value)) => {
                            if self.frames.len() == boundary {
                                if let Some(value) = value {
                                    return Ok(value);
                                }
                            }
                            self.store_call(dest, value)?;
                            continue;
                        }
                        Err(Failure::Thrown(message)) if self.frames.len() > boundary => {
                            self.thrown_value(&message)?
                        }
                        Err(failure) => return Err(failure),
                    }
                }
                Ok(Control::Throw(value)) => value,
                Err(Failure::Thrown(message)) => self.thrown_value(&message)?,
                Err(failure) => return Err(failure),
            };
            self.record_throw_site(thrown, func, pc.saturating_sub(1));
            if let Some(value) = self.unwind_throw(&p, boundary, thrown, host)? {
                return Ok(value);
            }
        }
    }

    /// The run loop as a function of its own, in a build that does not
    /// optimize: `dispatch` holds none of this frame while the instruction
    /// it answers runs.
    #[cfg(debug_assertions)]
    #[inline(never)]
    fn span(
        &mut self,
        p: &verify::Program,
        boundary: usize,
    ) -> Run<Option<(verify::Instruction, u32, u32)>> {
        Ok(run_loop!(self, p, boundary))
    }
    pub(super) fn special_return(&self) -> bool {
        let depth = self.frames.len();
        self.pause.is_some()
            || self.deliveries.last().is_some_and(|(at, _)| *at == depth)
            || self
                .derived_fields
                .last()
                .is_some_and(|entry| entry.depth == depth)
            || self.frames.last().unwrap().iterator_result()
    }

    pub(super) fn constructor_result(&self, value: V) -> V {
        match self.constructors.last() {
            Some(entry) if self.frames.len() == entry.depth && !value.is_object() => entry.receiver,
            _ => value,
        }
    }

    #[cold]
    fn return_segment(&mut self, segment: Segment, host: &mut dyn Host) -> Run<(u32, Option<V>)> {
        let delivery = self.take_delivery();
        let fields = self.take_derived_fields();
        let scratch = self.roots.len();
        let value = match segment {
            Segment::Returned(value) | Segment::Paused { value, .. } => value,
        };
        let frame = if let Segment::Paused { frame, .. } = segment {
            frame
        } else {
            V::UNDEFINED
        };
        let [a, b, c, d] = delivery.as_ref().map_or([V::UNDEFINED; 4], Delivery::roots);
        let classes = fields.as_ref().map_or(V::UNDEFINED, |entry| entry.classes);
        let live = [a, b, c, d, value, frame, classes];
        self.ensure_roots(&live, None, |_| live.len() * 8)?;
        self.roots.extend(live);
        let value = self.constructor_result(value);
        let frame = self.pop();
        let result = match delivery {
            Some(Delivery::Generator(generator)) => {
                self.generator_segment(generator, segment).map(Some)
            }
            Some(Delivery::Delegated { outer, inner }) => match segment {
                Segment::Returned(value) => self.iterator_result(value, true).and_then(|result| {
                    let flag = frame.iterator_result();
                    self.delegation_completed(outer, inner, result, frame.dest, flag)?;
                    Ok(None)
                }),
                Segment::Paused { .. } => Err(type_error()),
            },
            Some(Delivery::Async(promise)) => self.async_segment(promise, segment, host).map(Some),
            Some(Delivery::AsyncGenerator { generator, answer }) => self
                .async_generator_segment(generator, segment, host)
                .map(|()| Some(answer)),
            Some(Delivery::Keep(value)) => Ok(Some(value)),
            Some(Delivery::Constructor {
                ctor,
                target,
                receiver,
                arguments,
                single,
            }) => {
                let result = (|| {
                    if single {
                        self.constructor_frame(ctor, target, receiver, &[arguments], frame.dest)?;
                    } else {
                        let args = self.materialize(arguments)?;
                        self.constructor_frame(ctor, target, receiver, &args, frame.dest)?;
                    }
                    self.frames
                        .last_mut()
                        .unwrap()
                        .set_iterator_result(frame.iterator_result());
                    Ok(None)
                })();
                result
            }
            None => {
                if let Segment::Paused { frame, kind, .. } = segment {
                    self.pause = Some((frame, kind));
                }
                Ok(Some(value))
            }
        };
        let result =
            result.and_then(|value| self.continue_derived_fields(fields, value, frame.dest));
        if matches!(result, Ok(None)) {
            self.frames
                .last_mut()
                .unwrap()
                .set_iterator_result(frame.iterator_result());
        }
        self.roots.truncate(scratch);
        let value = result?;
        let value = if frame.iterator_result() {
            value.map(iter::iterator_object).transpose()?
        } else {
            value
        };
        Ok((frame.dest, value))
    }

    #[cold]
    fn unwind_throw(
        &mut self,
        program: &verify::Program,
        boundary: usize,
        thrown: V,
        host: &mut dyn Host,
    ) -> Run<Option<V>> {
        loop {
            let frame = self.frames.last_mut().unwrap();
            let forward = frame.forward_return();
            let pc = frame.pc.checked_sub(1);
            let handlers = &program.functions[frame.func as usize].handlers;
            self.spend(1 + handlers.len() as u64)?;
            if !forward {
                if let Some(handler) = handlers
                    .iter()
                    .filter(|h| pc.is_some_and(|pc| h.start <= pc && pc < h.end))
                    .min_by_key(|h| h.end - h.start)
                {
                    let frame = self.frames.last_mut().unwrap();
                    frame.pc = handler.handler_pc;
                    self.regs[frame.base() + handler.catch_reg as usize] = thrown;
                    return Ok(None);
                }
            }
            match self.take_delivery() {
                Some(Delivery::Generator(generator)) => self.complete_generator(generator)?,
                Some(Delivery::Delegated { outer, inner }) => {
                    // The throw continues from the delegating generator's
                    // delegation point, in the frame's place. The frame's
                    // registers go with it and the delegating generator's
                    // are restored before its handler receives the value,
                    // so the realm holds the value until then.
                    let frame = self.pop();
                    let flag = frame.iterator_result();
                    let held = self.thrown.replace(thrown);
                    let completed =
                        self.delegation_completed(outer, inner, V::UNDEFINED, frame.dest, flag);
                    self.thrown = held;
                    completed?;
                    continue;
                }
                Some(Delivery::Async(promise)) => {
                    let scratch = self.roots.len();
                    self.ensure_roots(&[promise, thrown], None, |_| 16)?;
                    self.roots.extend([promise, thrown]);
                    let dest = self.pop().dest;
                    let result = self.settle_js(promise, thrown, true, host);
                    self.roots.truncate(scratch);
                    result?;
                    if self.frames.len() == boundary {
                        return Ok(Some(promise));
                    }
                    self.store_call(dest, Some(promise))?;
                    return Ok(None);
                }
                Some(Delivery::AsyncGenerator { generator, answer }) => {
                    let scratch = self.roots.len();
                    let live = [generator, answer, thrown];
                    self.ensure_roots(&live, None, |_| 24)?;
                    self.roots.extend(live);
                    let frame = self.pop();
                    let result =
                        self.reject_async_generator(generator, answer, frame.dest, thrown, host);
                    self.roots.truncate(scratch);
                    let result = result?;
                    if let Some(value) = result {
                        if self.frames.len() == boundary {
                            return Ok(Some(value));
                        }
                        self.store_call(frame.dest, Some(value))?;
                    } else {
                        self.frames
                            .last_mut()
                            .unwrap()
                            .set_iterator_result(frame.iterator_result());
                    }
                    return Ok(None);
                }
                Some(Delivery::Keep(_) | Delivery::Constructor { .. }) | None => {}
            }
            if self.frames.len() == boundary + 1 {
                let message = self.describe_thrown(thrown)?;
                self.pop();
                self.thrown = Some(thrown);
                return Err(Failure::Thrown(message.into()));
            }
            self.pop();
        }
    }
    pub(crate) fn describe(&self, v: V) -> String {
        if self.kind_matches(v, K::String) {
            String::from_utf8_lossy(self.state.heap.bytes(v).unwrap()).into_owned()
        } else if let Some(n) = v.as_number() {
            exact_js_builtins_core::number_to_string(n)
        } else if let Some(b) = v.as_bool() {
            b.to_string()
        } else if v == V::NULL {
            "null".into()
        } else if v == V::UNDEFINED {
            "undefined".into()
        } else {
            "[object Object]".into()
        }
    }
    pub fn builtin_truthy(&self, v: V) -> bool {
        if let Some(n) = v.as_number() {
            n != 0. && !n.is_nan()
        } else if self.kind_matches(v, K::String) {
            !self.state.heap.bytes(v).unwrap().is_empty()
        } else if v.handle_id(K::BigInt).is_some() {
            self.bigint_nonzero(v)
        } else {
            v != V::NULL && v != V::UNDEFINED && v != V::bool(false)
        }
    }
    pub(super) fn numeric(&self, v: V) -> f64 {
        if let Some(n) = v.as_number() {
            return n;
        }
        if let Some(b) = v.as_bool() {
            return b as u8 as f64;
        }
        if v == V::NULL {
            return 0.;
        }
        let s = self.describe(v);
        exact_js_builtins_core::string_number(&s)
    }
    pub(super) fn equal(&mut self, x: V, y: V) -> Run<bool> {
        if let (Some(a), Some(b)) = (x.as_number(), y.as_number()) {
            return Ok(a == b);
        }
        if x == y {
            return Ok(true);
        }
        if self.kind_matches(x, K::String) && self.kind_matches(y, K::String) {
            let a = self.state.heap.bytes(x)?;
            let b = self.state.heap.bytes(y)?;
            return meter!(self).equal_bytes(a, b);
        }
        if x.handle_id(K::BigInt).is_some() && y.handle_id(K::BigInt).is_some() {
            return self.bigint_equal(x, y);
        }
        Ok(false)
    }
    /// A string constant's value: the string it last evaluated to while no
    /// collection has run since, debited as a new string of its bytes would be.
    pub(super) fn constant_string(&mut self, index: usize, bytes: &[u8]) -> Run<V> {
        if self.fuel_version() < 6 || self.seeded(counts::Seed::ConstantStrings) {
            return self.text(bytes);
        }
        self.refresh_turn_strings();
        let generation = self.string_generation;
        if let Some(&(v, _)) = self
            .constant_strings
            .get(index)
            .filter(|(_, made)| *made == generation)
        {
            self.spend(bytes.len() as u64)?;
            return Ok(v);
        }
        let v = self.text(bytes)?;
        self.constant_strings[index] = (v, self.string_generation);
        Ok(v)
    }
    /// Empties the strings kept for this turn if a turn began since.
    pub(super) fn refresh_turn_strings(&mut self) {
        if std::mem::take(&mut self.constant_strings_stale) {
            self.next_string_generation();
        }
    }
    /// Empties the per-turn string caches: the constants' by advancing the
    /// generation, the names' by clearing its fixed storage.
    pub(super) fn next_string_generation(&mut self) {
        self.string_generation += 1;
        #[cfg(debug_assertions)]
        crate::counts::bump(
            &self.state.counts.cache_entries_cleared,
            self.names.len() as u64,
        );
        self.names.clear();
        #[cfg(debug_assertions)]
        if self.seeded(counts::Seed::ConstantSweep) {
            crate::counts::bump(
                &self.state.counts.cache_entries_cleared,
                self.constant_strings.len() as u64,
            );
            self.constant_strings.fill((V::UNDEFINED, 0));
        }
    }
    /// An engine-generated string, such as a key or a type name.
    /// From version 6 a hit reuses the current entry for its hash after
    /// comparing the bytes. Both a hit and a miss pay for the string bytes.
    pub(super) fn name_string(&mut self, bytes: &[u8]) -> Run<V> {
        if self.fuel_version() < 6 || self.seeded(counts::Seed::EngineNames) {
            return self.text(bytes);
        }
        self.refresh_turn_strings();
        let hash = strings::name_hash(bytes);
        if let Some(v) = self.names.get(hash) {
            if self.state.heap.record_bytes(v, K::String)? == bytes {
                self.spend(bytes.len() as u64)?;
                return Ok(v);
            }
        }
        let v = self.text(bytes)?;
        self.names.insert(hash, v, &self.state.heap);
        Ok(v)
    }
    #[inline(never)]
    /// One instruction on the general path. A call leaves from here, and a
    /// data instruction once `plain_instruction` has declined it, so a native
    /// callback under either nests this frame and none of that function's
    /// arms (LLP 1189 E1).
    pub(super) fn execute(
        &mut self,
        inst: verify::Instruction,
        host: &mut dyn Host,
    ) -> Run<Control> {
        if matches!(inst.op, Op::Call | Op::CallMethod | Op::CallConstructor) {
            return self.call_instruction(inst, host);
        }
        if let Some(control) = self.plain_instruction(inst, host)? {
            return Ok(control);
        }
        let base = self.frames.last().unwrap().base();
        self.data_instruction(inst, base, host)
    }

    /// An instruction that is neither a call nor a data instruction; `None`
    /// for a data instruction.
    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    fn plain_instruction(
        &mut self,
        inst: verify::Instruction,
        host: &mut dyn Host,
    ) -> Run<Option<Control>> {
        use Op::*;
        let [a, b, c, d, e] = inst.args;
        let f = self.frames.last().unwrap();
        let base = f.base();
        let closure = f.closure;
        // Read only operands the verifier classified as registers.
        let reg = |i: u32| self.regs[base + i as usize];
        let op = inst.op;
        let value = match op {
            LoadInt => V::int(b as i32),
            LoadNull => V::NULL,
            LoadUndef => V::UNDEFINED,
            LoadBool => V::bool(b != 0),
            Move => reg(b),
            LoadConst => match &self.program()?.constants[b as usize] {
                Literal::Word(word) => *word,
                Literal::String(s) => self.constant_string(b as usize, s)?,
            },
            Return => return Ok(Some(Control::Return(reg(a)))),
            Throw => return Ok(Some(Control::Throw(reg(a)))),
            Jump | JumpIfFalse | JumpIfTrue => {
                if op == Jump {
                    self.frames.last_mut().unwrap().pc = a
                } else if self.builtin_truthy(reg(a)) == (op == JumpIfTrue) {
                    self.frames.last_mut().unwrap().pc = b
                }
                return Ok(Some(Control::Next));
            }
            CheckFuel | PushTry | PopTry => return Ok(Some(Control::Next)),
            Suspend => return self.suspend_at([a, b, c], d, e, host).map(Some),
            LoadGlobal => self.state.globals[b as usize],
            StoreGlobal => {
                let global = reg(b);
                if (2..=4).contains(&a) {
                    self.publish_reserved(a, global, f.func)?;
                } else {
                    self.state.globals[a as usize] = global;
                }
                return Ok(Some(Control::Next));
            }
            NewCell => self.record(K::Cell, &[reg(b)], None)?,
            LoadCell => self.word(reg(b), K::Cell, 0)?,
            StoreCell => {
                let cell = reg(a);
                let val = reg(b);
                self.kind(cell, K::Cell)?;
                // From fuel schedule 6 a cell's word is written in place.
                if self.fuel_version() >= 6 && !self.seeded(counts::Seed::CellRewrite) {
                    self.state.heap.set_word(cell, 0, val)?;
                } else {
                    self.record(K::Cell, &[val], Some(cell))?;
                }
                return Ok(Some(Control::Next));
            }
            NewClosure | NewFunction => self.closure_instruction(inst, base)?,
            LoadUpvalue => {
                if let Some(at) = f.upval_base() {
                    self.regs[at + b as usize]
                } else {
                    self.word(closure, K::Closure, 1 + b as usize)?
                }
            }
            HostCall | CallBuiltin => {
                self.allow_session_access()?;
                let mut args = Vec::new();
                for i in c..c + d {
                    let v = self.regs[base + i as usize];
                    let len = self.state.heap.bytes(v).map_or(1, <[u8]>::len);
                    self.spend(len as u64)?;
                    args.push(self.host_arg(v)?)
                }
                if op == CallBuiltin {
                    let result = host
                        .call_sync(b, args)
                        .map_err(|text| Failure::Thrown(text.into()))?;
                    self.host_value(result)?
                } else {
                    let promise = self.promise()?;
                    self.root(promise)?;
                    self.reserve(72)?;
                    let id = RequestId(self.state.next_request);
                    self.state.next_request = id.0.checked_add(1).ok_or_else(heap::oom)?;
                    self.state.pending.insert(id, promise);
                    self.posted.push(id);
                    host.post(id, b, args);
                    promise
                }
            }
            Not => V::bool(!self.builtin_truthy(reg(b))),
            ToNumber => V::number(self.to_number(reg(b), host)?),
            LoadClosure => closure,
            ArgumentCount => V::number(f.argc().saturating_sub(1) as f64),
            Construct => return self.construct_instruction(inst, base, host).map(Some),
            DefineField | PrivateField | PrivateGet | PrivateSet | PrivateHas
            | IsForwardingThunk | CallStackClosure | LazyArrayLen | EnsureArray => {
                return self.form_instruction(inst, base, host).map(Some);
            }
            RestArgs => {
                let saved = base + self.program()?.functions[f.func as usize].registers as usize;
                let end = saved + f.argc();
                let start = saved + (b as usize).min(f.argc());
                self.spend((end - start) as u64)?;
                self.reserve((end - start) * 8)?;
                let words = self.regs[start..end].to_vec();
                self.record(K::Array, &words, None)?
            }
            CallExport => {
                let target = reg(b);
                let func = self.function(target)?;
                let saved = base + self.program()?.functions[f.func as usize].registers as usize;
                let n = f.argc();
                self.reserve((n + 1) * 8)?;
                let mut args = vec![V::UNDEFINED];
                args.extend_from_slice(&self.regs[saved..saved + n]);
                self.count_call(counts::ORDINARY);
                self.frame(func, target, &args, a)?;
                return Ok(Some(Control::Next));
            }
            Neg => {
                let value = self.to_primitive(reg(b), conversions::Hint::Number, host)?;
                if value.handle_id(K::BigInt).is_some() {
                    self.bigint_negate(value)?
                } else {
                    V::number(-self.to_number(value, host)?)
                }
            }
            TypeOf => {
                let v = reg(b);
                let name = match dispatch::type_name(v) {
                    Some(name) => name,
                    None if self.proxy_flags(v) & 1 != 0 => "function",
                    None => "object",
                };
                #[cfg(all(test, debug_assertions))]
                let name = if self.general_loop {
                    loop_differential::reference::type_name(self, v)
                } else {
                    name
                };
                self.name_string(name.as_bytes())?
            }
            StrictEq => V::bool(self.equal(reg(b), reg(c))?),
            Eq => V::bool(self.abstract_equal(reg(b), reg(c), host)?),
            Add => self.add_values(reg(b), reg(c), host)?,
            Lt | Le | Gt | Ge => self.compare_values(op, reg(b), reg(c), host)?,
            Sub | Mul | Div | Mod | BitAnd | BitOr | BitXor | Shl | Shr | UShr => {
                self.numeric_binary(op, reg(b), reg(c), host)?
            }
            _ => return Ok(None),
        };
        self.regs[base + a as usize] = value;
        Ok(Some(Control::Next))
    }
}

/// How a run of the loop ends.
enum Exit {
    /// No fuel is left before the next instruction.
    Spent,
    /// A surcharge exceeds the fuel left after its instruction.
    Short,
    /// The instruction goes to the general path.
    General(dispatch::Word),
    /// The loop completed a word and the next begins another run: of paid
    /// blocks, or in a realm seeded to run one instruction a run, the next.
    Ran,
}

/// Whether the turn's string constants answer as `constant_string` would,
/// without refreshing them.
pub(super) fn state_strings_current(realm: &Realm) -> bool {
    realm.fuel_version() >= 6
        && !realm.seeded(counts::Seed::ConstantStrings)
        && !realm.constant_strings_stale
}
