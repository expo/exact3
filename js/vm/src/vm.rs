use super::*;
use exact_js_builtins_core::Group;
use exact_js_builtins_core::Operation as Builtin;
use exact_js_vm_api::bytecode::Op;
use heap::type_error;
use suspension::{Delivery, Segment};
use verify::Literal;
pub(crate) enum Control {
    Next,
    Return(V),
    Throw(V),
}
impl Realm {
    pub(super) fn stack_text(&mut self, header: &[u8]) -> Run<V> {
        let mut bytes = header.to_vec();
        for f in self.frames.iter().rev().take(32) {
            bytes.extend(
                format!(
                    "\n    at function {} (pc {})",
                    f.func,
                    f.pc.saturating_sub(1)
                )
                .bytes(),
            )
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
        if self.frames.len() >= 10_000 {
            return Err(Failure::Thrown("RangeError: call stack depth".into()));
        }
        Ok(())
    }
    pub(super) fn frame(&mut self, func: u32, closure: V, args: &[V], dest: u32) -> Run<()> {
        self.check_frame_limit()?;
        #[cfg(debug_assertions)]
        counts::bump(&self.state.counts.frames, 1);
        #[cfg(debug_assertions)]
        if let Some(prof) = &mut self.profile {
            if let Some(c) = prof.func_calls.get_mut(func as usize) {
                *c += 1;
            }
        }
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
        if keep {
            self.regs.extend_from_slice(args)
        }
        self.frames.push(Frame {
            func,
            closure,
            base,
            argc: args.len(),
            pc: 0,
            dest,
            iterator_result: false,
        });
        Ok(())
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
        self.regs.truncate(frame.base);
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

    fn dispatch(&mut self, boundary: usize, host: &mut dyn Host) -> Run<V> {
        let p = self.program()?;
        loop {
            let f = self.frames.last().unwrap();
            let (func, base, closure) = (f.func, f.base, f.closure);
            let body = &p.functions[func as usize];
            #[cfg(debug_assertions)]
            let seeded = self.general_dispatch();
            #[cfg(debug_assertions)]
            let record_words = self.seeded(counts::Seed::RecordWord);
            // From fuel schedule 7 a bitwise operator on numbers completes in
            // the span; earlier schedules keep the general path's reservations.
            let bitwise = p.fuel_version >= 7;
            // The seeded helper search leaves every `CoreGlobal` to the general path.
            let helpers: &[Option<V>] = if self.seeded(counts::Seed::HelperSearch) {
                &[]
            } else {
                &p.helpers
            };
            let mut pc = f.pc;
            let inst = loop {
                if self.remaining == 0 {
                    self.frames.last_mut().unwrap().pc = pc;
                    return Err(Failure::Limit(LimitKind::Fuel));
                }
                let start = pc as usize;
                let first = body.code[start];
                if let Some(index) = first.reduction_index() {
                    if self.reduce_bytes(&body.reductions[index], base).is_some() {
                        #[cfg(debug_assertions)]
                        counts::bump(&self.state.counts.reductions, 1);
                        continue;
                    }
                }
                let span = first.span().min(self.remaining) as usize;
                let mut cold = None;
                let mut used = span;
                let mut extra = 0;
                let mut end = span;
                // A string constant made earlier in the turn, while no
                // collection has run since, is the answer the general path gives.
                let turn_strings = state_strings_current(self)
                    .then_some((&self.constant_strings[..], self.string_generation));
                let state = &mut self.state;
                let mut inline = ic::InlineReads::new(
                    &mut state.heap,
                    &state.attributes,
                    &state.views,
                    state.object_proto,
                    &mut self.feedback,
                    body.site_row,
                    turn_strings,
                );
                let globals = &mut state.globals;
                let regs = &mut self.regs[base..];
                #[cfg(debug_assertions)]
                let mut profile_ref = self.profile.as_mut();
                for (offset, &word) in body.code[start..start + span].iter().enumerate() {
                    if offset == end {
                        used = end;
                        break;
                    }
                    pc += 1;
                    #[cfg(debug_assertions)]
                    {
                        counts::bump(&state.counts.ops[word.opcode() as usize], 1);
                        if let Some(prof) = profile_ref.as_deref_mut() {
                            let actual = body.unpack(word);
                            let op_byte = actual.op as u8;
                            if let Some(c) = prof.func_insns.get_mut(func as usize) {
                                *c += 1;
                            }
                            if let Some(prev) = prof.prev_op.replace(op_byte) {
                                *prof.pairs.entry((prev, op_byte)).or_insert(0) += 1;
                            }
                            if actual.op == Op::CoreGlobal {
                                *prof.helpers.entry(actual.args[1]).or_insert(0) += 1;
                            }
                        }
                    }
                    #[cfg(debug_assertions)]
                    if (seeded && word.seeded_general()) || (record_words && word.reads_record()) {
                        cold = Some(word);
                        used = offset + 1;
                        break;
                    }
                    if word.step(regs, globals, inline.heap(), closure, &p.constants, &mut pc)
                        || (word.rare() && word.step_rare(regs, helpers, bitwise, &mut pc))
                    {
                        continue;
                    }
                    if word.is_guard_or_fast_check() && inline.execute_guard(word, regs) {
                        continue;
                    }
                    if word.is_set_slot() {
                        if let Some(fuel) = inline.execute_set_slot(word, regs) {
                            if fuel > self.remaining - (offset as u64 + 1) - extra {
                                self.frames.last_mut().unwrap().pc = pc;
                                self.spend(self.remaining)?;
                                return Err(Failure::Limit(LimitKind::Fuel));
                            }
                            extra += fuel;
                            end = (span as u64).min(self.remaining - extra) as usize;
                            continue;
                        }
                    }
                    let read = if word.loads_constant() {
                        inline.constant(word, &p.constants)
                    } else {
                        let read = inline.execute(word, regs);
                        #[cfg(debug_assertions)]
                        if read.is_some() {
                            counts::bump(&state.counts.inline_reads, 1);
                        }
                        read
                    };
                    if let Some((dest, value, fuel)) = read {
                        if fuel > self.remaining - (offset as u64 + 1) - extra {
                            self.frames.last_mut().unwrap().pc = pc;
                            self.spend(self.remaining)?;
                            return Err(Failure::Limit(LimitKind::Fuel));
                        }
                        extra += fuel;
                        end = (span as u64).min(self.remaining - extra) as usize;
                        regs[dest] = value;
                        continue;
                    }
                    cold = Some(word);
                    used = offset + 1;
                    break;
                }
                // The span reserves its instruction fuel before dispatch. The
                // metered reads also reserve their surcharge before storing the answer.
                #[cfg(test)]
                {
                    self.block_debits += 1;
                }
                self.spend(used as u64 + extra)?;
                let Some(word) = cold else { continue };
                self.frames.last_mut().unwrap().pc = pc;
                let inst = body.unpack(word);
                #[cfg(debug_assertions)]
                {
                    counts::bump(&self.state.counts.general[inst.op as usize], 1);
                    if let Some(prof) = &mut self.profile {
                        if let Some(c) = prof.func_general.get_mut(func as usize) {
                            *c += 1;
                        }
                        *prof
                            .general_sites
                            .entry((func, pc - 1, inst.op as u8))
                            .or_insert(0) += 1;
                    }
                }
                break inst;
            };
            let scratch = self.roots.len();
            let step = self.execute(inst, host);
            self.roots.truncate(scratch);
            let thrown = match step {
                Ok(Control::Next) => continue,
                Ok(Control::Return(value)) if !self.special_return() => {
                    let value = self.constructor_result(value);
                    let frame = self.pop();
                    if self.frames.len() == boundary {
                        return Ok(value);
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
    fn special_return(&self) -> bool {
        let depth = self.frames.len();
        self.pause.is_some()
            || self.deliveries.last().is_some_and(|(at, _)| *at == depth)
            || self
                .derived_fields
                .last()
                .is_some_and(|entry| entry.depth == depth)
            || self.frames.last().unwrap().iterator_result
    }

    fn constructor_result(&self, value: V) -> V {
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
            }) => {
                let result = (|| {
                    let args = self.materialize(arguments)?;
                    self.constructor_frame(ctor, target, receiver, &args, frame.dest)?;
                    self.frames.last_mut().unwrap().iterator_result = frame.iterator_result;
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
            self.frames.last_mut().unwrap().iterator_result = frame.iterator_result;
        }
        self.roots.truncate(scratch);
        let value = result?;
        let value = if frame.iterator_result {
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
            let pc = frame.pc.checked_sub(1);
            let handlers = &program.functions[frame.func as usize].handlers;
            self.spend(1 + handlers.len() as u64)?;
            if let Some(handler) = handlers
                .iter()
                .filter(|h| pc.is_some_and(|pc| h.start <= pc && pc < h.end))
                .min_by_key(|h| h.end - h.start)
            {
                let frame = self.frames.last_mut().unwrap();
                frame.pc = handler.handler_pc;
                self.regs[frame.base + handler.catch_reg as usize] = thrown;
                return Ok(None);
            }
            match self.take_delivery() {
                Some(Delivery::Generator(generator)) => self.complete_generator(generator)?,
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
                        self.frames.last_mut().unwrap().iterator_result = frame.iterator_result;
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
    fn execute(&mut self, inst: verify::Instruction, host: &mut dyn Host) -> Run<Control> {
        use Op::*;
        let [a, b, c, d, e] = inst.args;
        let f = self.frames.last().unwrap();
        let base = f.base;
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
            Return => return Ok(Control::Return(reg(a))),
            Throw => return Ok(Control::Throw(reg(a))),
            Jump | JumpIfFalse | JumpIfTrue => {
                if op == Jump {
                    self.frames.last_mut().unwrap().pc = a
                } else if self.builtin_truthy(reg(a)) == (op == JumpIfTrue) {
                    self.frames.last_mut().unwrap().pc = b
                }
                return Ok(Control::Next);
            }
            CheckFuel | PushTry | PopTry => return Ok(Control::Next),
            LoadGlobal => self.state.globals[b as usize],
            StoreGlobal => {
                let global = reg(b);
                if (2..=4).contains(&a) {
                    self.publish_reserved(a, global, f.func)?;
                } else {
                    self.state.globals[a as usize] = global;
                }
                return Ok(Control::Next);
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
                return Ok(Control::Next);
            }
            NewClosure => {
                let mut words = vec![V::int(b as i32)];
                words.extend_from_slice(&self.regs[base + c as usize..base + (c + d) as usize]);
                self.record(K::Closure, &words, None)?
            }
            LoadUpvalue => self.word(closure, K::Closure, 1 + b as usize)?,
            LoadClosureUpvalue => self.word(reg(b), K::Closure, 1 + c as usize)?,
            CallDirect => {
                let argc = 1 + e as usize;
                let mut stack = [V::UNDEFINED; 9];
                let mut heap = Vec::new();
                let args = if argc <= stack.len() && !self.seeded(counts::Seed::ArgumentVector) {
                    &mut stack[..argc]
                } else {
                    #[cfg(debug_assertions)]
                    counts::bump(&self.state.counts.argument_vectors, u64::from(argc != 0));
                    heap.resize(argc, V::UNDEFINED);
                    &mut heap[..]
                };
                args[0] = self.regs[base + c as usize];
                let from = base + d as usize;
                args[1..].copy_from_slice(&self.regs[from..from + e as usize]);
                self.count_call(counts::ORDINARY);
                self.frame(b, V::UNDEFINED, args, a)?;
                return Ok(Control::Next);
            }
            CallClosure => {
                let target = reg(b);
                let func = self.function(target)?;
                let argc = 1 + e as usize;
                let mut stack = [V::UNDEFINED; 9];
                let mut heap = Vec::new();
                let args = if argc <= stack.len() && !self.seeded(counts::Seed::ArgumentVector) {
                    &mut stack[..argc]
                } else {
                    #[cfg(debug_assertions)]
                    counts::bump(&self.state.counts.argument_vectors, u64::from(argc != 0));
                    heap.resize(argc, V::UNDEFINED);
                    &mut heap[..]
                };
                args[0] = self.regs[base + c as usize];
                let from = base + d as usize;
                args[1..].copy_from_slice(&self.regs[from..from + e as usize]);
                self.count_call(counts::ORDINARY);
                self.frame(func, target, args, a)?;
                return Ok(Control::Next);
            }
            GuardFunc => {
                let target = reg(a);
                let matched =
                    self.kind_matches(target, K::Closure) && self.function(target).ok() == Some(b);
                if !matched {
                    self.frames.last_mut().unwrap().pc = c;
                }
                return Ok(Control::Next);
            }
            TypeOfIs => {
                let v = reg(b);
                let tag = if v.native().is_some() || v.typed_id().is_some() {
                    6
                } else if v.as_bool().is_some() {
                    1
                } else if v.as_number().is_some() {
                    2
                } else if v == V::UNDEFINED {
                    0
                } else {
                    match v.reference() {
                        Some((K::String, _)) => 3,
                        Some((K::Symbol, _)) => 4,
                        Some((K::BigInt, _)) => 5,
                        Some((K::Proxy, _)) if self.proxy_flags(v) & 1 != 0 => 6,
                        Some((
                            K::Closure | K::Class | K::NativeFn | K::BuiltinFn | K::BoundFn,
                            _,
                        )) => 6,
                        _ => 7,
                    }
                };
                V::bool(tag == c)
            }
            FastCheck => match c {
                0 => V::bool(self.proxy_is_array(reg(b))?),
                1 => V::bool(reg(b).as_number().is_some_and(f64::is_nan)),
                2 => V::bool(reg(b).as_number().is_some_and(f64::is_finite)),
                3 => {
                    let v = reg(b);
                    let not_promise = if !v.is_object() {
                        true
                    } else if let Some(id) = v.handle_id(K::Object) {
                        object::proto_for(&self.state.attributes, V::NULL, self.state.object_proto)
                            == V::NULL
                            && !self.state.attributes.contains_key(&id)
                    } else {
                        false
                    };
                    V::bool(not_promise)
                }
                _ => unreachable!(),
            },
            JumpIfStrictEq | JumpIfNotStrictEq => {
                if self.equal(reg(a), reg(b))? == (op == JumpIfStrictEq) {
                    self.frames.last_mut().unwrap().pc = c;
                }
                return Ok(Control::Next);
            }
            GuardPackedArray => {
                let v = reg(a);
                let ok = if let Some(id) = v.handle_id(K::Array) {
                    !self.state.attributes.contains_key(&id)
                        && self.state.heap.is_packed_array_no_holes(v)
                        && self.array_iterator_intact()?
                } else {
                    false
                };
                if !ok {
                    self.frames.last_mut().unwrap().pc = b;
                }
                return Ok(Control::Next);
            }
            GuardShape => {
                let obj = reg(a);
                let func = f.func;
                let program = self.program()?;
                let body = &program.functions[func as usize];
                let row = body.site_row;
                let sites = body.sites;
                let mut ok = false;
                if matches!(obj.reference(), Some((K::Object | K::Instance, _))) {
                    let is_inst = obj.handle_id(K::Instance).is_some();
                    if let Ok(own) = self.own_object(obj) {
                        if let Some(own_id) = own.handle_id(K::Object) {
                            if !self.state.attributes.contains_key(&own_id)
                                && !self.state.views.contains_key(&own_id)
                            {
                                if let Ok(shape) = self.object_shape(own) {
                                    if shape != shape::DICTIONARY {
                                        let shape_word = V::number(f64::from(shape.0));
                                        let generation = self.feedback.shapes_generation;
                                        let pe = self.feedback.epoch;
                                        let le = self.feedback.layout_epoch;
                                        let slot = self.feedback.guard_slot(row, sites, b);
                                        match *slot {
                                            None => {
                                                *slot = Some(ic::ShapeGuard {
                                                    shape_word,
                                                    is_instance: is_inst,
                                                    shapes_generation: generation,
                                                    proto_epoch: pe,
                                                    layout_epoch: le,
                                                });
                                                ok = true;
                                            }
                                            Some(g)
                                                if g.shapes_generation != generation
                                                    || g.proto_epoch != pe
                                                    || g.layout_epoch != le =>
                                            {
                                                *slot = Some(ic::ShapeGuard {
                                                    shape_word,
                                                    is_instance: is_inst,
                                                    shapes_generation: generation,
                                                    proto_epoch: pe,
                                                    layout_epoch: le,
                                                });
                                                ok = true;
                                            }
                                            Some(g) => {
                                                ok = g.shape_word == shape_word
                                                    && g.is_instance == is_inst;
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                if !ok {
                    self.frames.last_mut().unwrap().pc = c;
                }
                return Ok(Control::Next);
            }
            Call | CallMethod | CallConstructor => {
                let mut target = reg(b);
                let (start, len) = if op == Call { (c, d) } else { (d, e) };
                if self.kind_matches(target, K::BoundFn) || target.handle_id(K::Proxy).is_some() {
                    let receiver = (op != Call).then(|| reg(c)).unwrap_or(V::UNDEFINED);
                    let args =
                        self.regs[base + start as usize..base + (start + len) as usize].to_vec();
                    let outcome =
                        self.dispatch_call(target, receiver, args, op == CallConstructor, a, host)?;
                    return self.store_call(a, outcome);
                }
                let mut allocated = None;
                if self.kind_matches(target, K::Class) {
                    let ctor = self.word(target, K::Class, 0)?;
                    if !matches!(ctor.core_operation(), Some((Group::Errors, _))) {
                        return Err(type_error());
                    }
                    let obj = self.instance(self.word(target, K::Class, 2)?)?;
                    self.root(obj)?;
                    allocated = Some(obj);
                    target = ctor;
                }
                if self.kind_matches(target, K::NativeFn) {
                    let mut args = [V::UNDEFINED; 2];
                    let count = (len as usize).min(args.len());
                    let start = base + start as usize;
                    args[..count].copy_from_slice(&self.regs[start..start + count]);
                    self.regs[base + a as usize] =
                        self.call_resolver(target, &args[..count], host)?;
                    return Ok(Control::Next);
                }
                let identity = self.builtin_identity(target)?.unwrap_or(target);
                if let Some(id) = identity.typed_id() {
                    if (op == CallConstructor) != self.typed()?.is_constructor(id) {
                        return Err(type_error());
                    }
                    let receiver = allocated.unwrap_or_else(|| {
                        if op != Call {
                            self.regs[base + c as usize]
                        } else {
                            V::UNDEFINED
                        }
                    });
                    let args =
                        self.regs[base + start as usize..base + (start + len) as usize].to_vec();
                    self.regs[base + a as usize] =
                        self.typed()?.call(self, id, receiver, &args, host)?;
                    return Ok(Control::Next);
                }
                if let Some(method) = identity.core_operation() {
                    let receiver = allocated.unwrap_or_else(|| {
                        if op != Call {
                            self.regs[base + c as usize]
                        } else {
                            V::UNDEFINED
                        }
                    });
                    let args =
                        self.regs[base + start as usize..base + (start + len) as usize].to_vec();
                    if method.0 == Group::Global {
                        match method.1 {
                            Builtin::GeneratorStart => {
                                return Ok(Control::Return(self.generator_start(false, host)?));
                            }
                            Builtin::AsyncGeneratorStart => {
                                return Ok(Control::Return(self.generator_start(true, host)?));
                            }
                            Builtin::AsyncStart => {
                                self.async_start()?;
                                return Ok(Control::Next);
                            }
                            Builtin::Yield | Builtin::Await => {
                                self.resumption()?;
                                let mut value = core_builtin::arg(&args, 0);
                                let pause = if method.1 == Builtin::Await {
                                    value = self.await_resolved(value, host)?;
                                    self.root(value)?;
                                    suspension::Pause::Await
                                } else {
                                    suspension::Pause::Yield(
                                        core_builtin::arg(&args, 1) == V::bool(true),
                                    )
                                };
                                let frame = self.suspend(V::number(a.into()))?;
                                self.pause = Some((frame, pause));
                                return Ok(Control::Return(value));
                            }
                            _ => {}
                        }
                    }
                    let construct = op == CallConstructor;
                    let outcome = if matches!(
                        method,
                        (Group::Function, Builtin::Call | Builtin::Apply)
                            | (Group::Global, Builtin::CallArray)
                    ) {
                        self.dispatch_call(identity, receiver, args, construct, a, host)?
                    } else {
                        self.dispatch_builtin(method, receiver, args, construct, a, host)?
                    };
                    return self.store_call(a, outcome);
                }
                if let Some(id) = identity.intl_id() {
                    let receiver = if op == Call {
                        V::UNDEFINED
                    } else {
                        self.regs[base + c as usize]
                    };
                    let args =
                        self.regs[base + start as usize..base + (start + len) as usize].to_vec();
                    self.regs[base + a as usize] =
                        self.call_intl(id, receiver, &args, op == CallConstructor, host)?;
                    return Ok(Control::Next);
                }
                let func = self.function(target)?;
                let receiver = usize::from(op != Call);
                let argc = receiver + len as usize;
                let mut stack = [V::UNDEFINED; 9];
                let mut heap = Vec::new();
                let args = if argc <= stack.len() && !self.seeded(counts::Seed::ArgumentVector) {
                    &mut stack[..argc]
                } else {
                    #[cfg(debug_assertions)]
                    counts::bump(&self.state.counts.argument_vectors, u64::from(argc != 0));
                    heap.resize(argc, V::UNDEFINED);
                    &mut heap[..]
                };
                if op != Call {
                    args[0] = self.regs[base + c as usize];
                }
                let from = base + start as usize;
                args[receiver..].copy_from_slice(&self.regs[from..from + len as usize]);
                self.count_call(counts::ORDINARY);
                self.frame(func, target, args, a)?;
                return Ok(Control::Next);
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
            RestArgs => {
                let saved = base + self.program()?.functions[f.func as usize].registers as usize;
                let end = saved + f.argc;
                let start = saved + (b as usize).min(f.argc);
                self.spend((end - start) as u64)?;
                self.reserve((end - start) * 8)?;
                let words = self.regs[start..end].to_vec();
                self.record(K::Array, &words, None)?
            }
            CallExport => {
                let target = reg(b);
                let func = self.function(target)?;
                let saved = base + self.program()?.functions[f.func as usize].registers as usize;
                let n = f.argc;
                self.reserve((n + 1) * 8)?;
                let mut args = vec![V::UNDEFINED];
                args.extend_from_slice(&self.regs[saved..saved + n]);
                self.count_call(counts::ORDINARY);
                self.frame(func, target, &args, a)?;
                return Ok(Control::Next);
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
                let name = if v.native().is_some() || v.typed_id().is_some() {
                    "function"
                } else if v.as_bool().is_some() {
                    "boolean"
                } else if v.as_number().is_some() {
                    "number"
                } else if v == V::UNDEFINED {
                    "undefined"
                } else {
                    match v.reference() {
                        Some((K::String, _)) => "string",
                        Some((K::BigInt, _)) => "bigint",
                        Some((K::Proxy, _)) if self.proxy_flags(v) & 1 != 0 => "function",
                        Some((
                            K::Closure | K::Class | K::NativeFn | K::BuiltinFn | K::BoundFn,
                            _,
                        )) => "function",
                        Some((K::Symbol, _)) => "symbol",
                        _ => "object",
                    }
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
            _ => return self.data_instruction(inst, base, host),
        };
        self.regs[base + a as usize] = value;
        Ok(Control::Next)
    }
}

/// Whether the turn's string constants answer as `constant_string` would,
/// without refreshing them.
fn state_strings_current(realm: &Realm) -> bool {
    realm.fuel_version() >= 6
        && !realm.seeded(counts::Seed::ConstantStrings)
        && !realm.constant_strings_stale
}
