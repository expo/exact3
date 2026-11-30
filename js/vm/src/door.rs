use super::*;
use exact_plan::Value;
use seam::shape_bytes;
use snapshot::Snapshot;
impl Realm {
    pub(crate) fn promise(&mut self) -> Run<V> {
        self.record(K::Promise, &[V::int(0), V::UNDEFINED], None)
    }
    pub(super) fn status(&self, p: V) -> Run<(i32, V)> {
        Ok((
            self.word(p, K::Promise, 0)?
                .as_number()
                .ok_or_else(heap::type_error)? as i32,
            self.word(p, K::Promise, 1)?,
        ))
    }
    pub(crate) fn react(&mut self, p: V, callback: V, target: V) -> Run<()> {
        self.spend((self.state.heap.bytes(p)?.len() / 8) as u64)?;
        let (status, arg) = self.status(p)?;
        if matches!(status, 0 | 3) {
            let mut words = self.state.heap.words(p)?.collect::<Vec<_>>();
            words.extend([callback, target]);
            self.record(K::Promise, &words, Some(p))?;
        } else {
            self.reserve(32)?;
            self.jobs.push_back(Job {
                callback,
                arg,
                target,
                reject: status == 2,
            });
            self.aux_charge += 32;
        }
        Ok(())
    }
    pub(crate) fn settle(&mut self, p: V, value: V, reject: bool) -> Run<()> {
        if self.status(p)?.0 != 0 {
            return Ok(());
        }
        self.resolve(p, value, reject)
    }
    fn resolve(&mut self, p: V, mut value: V, mut reject: bool) -> Run<()> {
        if !reject && self.kind_matches(value, K::Promise) {
            if value == p {
                value = self.thrown_value("TypeError: promise cycle")?;
                self.root(value)?;
                reject = true
            } else {
                self.react(value, V::UNDEFINED, p)?;
                let mut words = self.state.heap.words(p)?.collect::<Vec<_>>();
                words[0] = V::int(3);
                words[1] = value;
                self.record(K::Promise, &words, Some(p))?;
                return Ok(());
            }
        }
        self.spend((self.state.heap.bytes(p)?.len() / 8) as u64)?;
        let jobs = self.state.heap.words(p)?.skip(2).collect::<Vec<_>>();
        self.reserve((jobs.len() / 2).checked_mul(32).ok_or_else(oom)?)?;
        self.record(
            K::Promise,
            &[V::int(if reject { 2 } else { 1 }), value],
            Some(p),
        )?;
        for pair in jobs.chunks_exact(2) {
            self.jobs.push_back(Job {
                callback: pair[0],
                target: pair[1],
                arg: value,
                reject,
            });
            self.aux_charge += 32;
        }
        Ok(())
    }
    fn drain(&mut self, host: &mut dyn Host) -> Run<()> {
        let mut first_error = None;
        while let Some(job) = self.jobs.front().copied() {
            self.spend(1)?;
            let base = self.roots.len();
            for v in [job.callback, job.target, job.arg] {
                self.root(v)?
            }
            self.jobs.pop_front();
            self.aux_charge -= 32;
            let mut reject = job.reject;
            let internal = self.kind_matches(job.callback, K::NativeFn)
                && self
                    .word(job.callback, K::NativeFn, 0)?
                    .as_number()
                    .is_some_and(|tag| (2. ..=f64::from(promises::ASYNC_FROM_SYNC)).contains(&tag));
            let val = if job.target == V::UNDEFINED && !internal {
                match self.callback(job.callback, V::UNDEFINED, &[], host) {
                    Ok(value) => value,
                    Err(Failure::Thrown(message)) => {
                        let value = self.thrown.take();
                        self.roots.truncate(base);
                        if first_error.is_none() {
                            if let Some(value) = value {
                                self.root(value)?;
                            }
                            first_error = Some((message, value));
                        }
                        continue;
                    }
                    Err(error) => return Err(error),
                }
            } else if internal {
                match self.reaction(job.callback, job.arg, reject, host) {
                    Ok((v, err)) => {
                        reject = err;
                        v
                    }
                    Err(Failure::Thrown(s)) => {
                        reject = true;
                        self.thrown_value(&s)?
                    }
                    Err(e) => return Err(e),
                }
            } else if reject || job.callback == V::UNDEFINED {
                job.arg
            } else {
                match self.callback(job.callback, V::UNDEFINED, &[job.arg], host) {
                    Ok(v) => v,
                    Err(Failure::Thrown(s)) if job.target != V::UNDEFINED => {
                        reject = true;
                        self.thrown_value(&s)?
                    }
                    Err(e) => return Err(e),
                }
            };
            self.root(val)?;
            if job.target != V::UNDEFINED {
                if job.callback == V::UNDEFINED {
                    self.resolve(job.target, val, reject)?
                } else {
                    self.settle_js(job.target, val, reject, host)?
                }
            }
            self.roots.truncate(base);
        }
        if let Some((message, value)) = first_error {
            self.thrown = value;
            return Err(Failure::Thrown(message));
        }
        Ok(())
    }
    fn capture_thrown<T>(&mut self, result: &Run<T>) -> Run<Option<V>> {
        let value = self
            .thrown
            .take()
            .filter(|_| matches!(result, Err(Failure::Thrown(_))));
        if let Some(value) = value {
            self.root(value)?;
        }
        Ok(value)
    }
    fn retain_thrown(&mut self, failure: Failure, value: Option<V>) -> Run<Failure> {
        match (failure, value) {
            (Failure::Thrown(mut thrown), Some(value)) => {
                self.ensure_roots(&[value], None, |_| 48)?;
                // A turn starts with no entries and the host can release them
                // only after the turn returns. Identity distinguishes stale copies.
                let serial = self.thrown_values.len() as u64;
                let handle = ThrownHandle::new(serial);
                if self
                    .thrown_values
                    .insert(serial, (handle.clone(), value))
                    .is_none()
                {
                    self.aux_charge += 48;
                }
                thrown.handle = Some(handle);
                Ok(Failure::Thrown(thrown))
            }
            (failure, _) => Ok(failure),
        }
    }
    pub(super) fn retained_throw(&self, handle: &ThrownHandle) -> Result<V, Refusal> {
        self.thrown_values
            .get(&handle.serial())
            .filter(|(identity, _)| identity == handle)
            .map(|(_, value)| *value)
            .ok_or_else(|| {
                Refusal::new(
                    "ThrownHandle",
                    "use a handle from this realm before release or the next turn",
                )
            })
    }
    fn answer(&mut self, value: V, shape: &Shape) -> Run<Option<Value>> {
        if self.kind_matches(value, K::Promise) {
            let (status, v) = self.status(value)?;
            match status {
                0 | 3 => Ok(None),
                1 => Ok(Some(self.export(v, shape, 0)?)),
                _ => {
                    let failure = Failure::Thrown(self.describe_thrown(v)?.into());
                    Err(self.retain_thrown(failure, Some(v))?)
                }
            }
        } else {
            Ok(Some(self.export(value, shape, 0)?))
        }
    }
    pub(super) fn begin(&mut self, task: bool) -> Run<()> {
        self.available()?;
        self.active = true;
        self.host_parameter = 0;
        self.task_budget = task;
        self.remaining = if task {
            self.state.limits.task_fuel
        } else {
            self.state.limits.call_fuel
        };
        self.constant_strings_stale = true;
        self.posted.clear();
        self.sync_aux_charge();
        if let Some(sites) = &mut self.throw_sites {
            sites.clear();
        }
        Ok(())
    }
    fn begin_turn(&mut self, task: bool) -> Run<()> {
        self.begin(task)?;
        self.thrown_values.clear();
        self.sync_aux_charge();
        Ok(())
    }
    fn turn(
        &mut self,
        host: &mut dyn Host,
        task: bool,
        body: impl FnOnce(&mut Self, &mut dyn Host) -> Run<()>,
    ) -> TurnOutcome {
        let mut out = TurnOutcome::default();
        let result = (|| {
            self.begin_turn(task)?;
            let body = body(self, host);
            if matches!(&body, Err(Failure::Limit(_) | Failure::Refused(_))) {
                return body;
            }
            let body_throw = self.capture_thrown(&body)?;
            let drained = self.drain(host);
            if matches!(&drained, Err(Failure::Limit(_) | Failure::Refused(_))) {
                return drained;
            }
            let job_throw = self.capture_thrown(&drained)?;
            let mut after = CallId(0);
            while let Some((&id, (p, s))) = self
                .state
                .calls
                .range((std::ops::Bound::Excluded(after), std::ops::Bound::Unbounded))
                .next()
            {
                after = id;
                let p = *p;
                debit(&mut self.remaining, &mut self.state.fuel, 1)?;
                if matches!(self.status(p)?.0, 0 | 3) {
                    continue;
                }
                let s = s.clone();
                let result = match self.answer(p, &s) {
                    Ok(Some(v)) => Ok(v),
                    Ok(None) => continue,
                    Err(e @ Failure::Limit(_)) => return Err(e),
                    Err(e) => Err(e),
                };
                self.state.calls.remove(&id);
                self.state.call_shapes -= shape_bytes(&s, 0)?;
                self.state.sync_tables_charge();
                out.settled.push((id, result));
            }
            let value = if body.is_err() { body_throw } else { job_throw };
            match body.and(drained) {
                Ok(()) => Ok(()),
                Err(failure) => Err(self.retain_thrown(failure, value)?),
            }
        })();
        out.failed = self.finish(result).err();
        out.posted = std::mem::take(&mut self.posted);
        self.sync_aux_charge();
        out
    }
}
impl JsRealm for Realm {
    type Snapshot = Snapshot;
    type VerifiedBytecode = VerifiedBytecode;
    fn new(limits: Limits, inputs: SessionInputs) -> Self {
        let random = inputs.random_seed;
        let mut realm = Self::open(
            State {
                typed: None,
                regexp: None,
                bigint: None,
                normalizer: None,
                intl: None,
                attributes: Default::default(),
                #[cfg(debug_assertions)]
                counts: Default::default(),
                attr_bytes: 0,
                views: BTreeMap::new(),
                view_bytes: 0,
                shapes: Default::default(),
                layouts: Vec::new(),
                object_proto: V::NULL,
                function_proto: V::NULL,
                function_ctor: V::NULL,
                intrinsics: BTreeMap::new(),
                private: BTreeMap::new(),
                limits,
                inputs,
                random,
                random_position: 0,
                heap: Heap::new(limits.snapshot_holder_bytes),
                program: None,
                globals: vec![],
                shared: vec![],
                strings: BTreeMap::new(),
                index_bytes: 0,
                weak: vec![],
                pending: BTreeMap::new(),
                calls: BTreeMap::new(),
                call_shapes: 0,
                next_request: 1,
                next_call: 1,
                threshold: 256 << 10,
                fuel: 0,
                tables_charge: 0,
            },
            Rc::default(),
        )
        .unwrap();
        realm.state.sync_tables_charge();
        if realm.charged() > limits.heap_bytes {
            realm.state.inputs.locale = String::new();
            realm.state.inputs.time_zone = String::new();
            realm.state.sync_tables_charge();
            let _ = realm.finish::<()>(Err(heap::oom()));
        }
        realm
    }
    fn verify_bytecode(bytes: &[u8]) -> Result<VerifiedBytecode, Refusal> {
        verify::verify_bytecode(bytes)
    }
    fn load(&mut self, code: VerifiedBytecode) -> Run<()> {
        self.available()?;
        if self.state.program.is_some() {
            return Err(Refusal::new("AlreadyLoaded", "use a fresh realm").into());
        }
        if code.0.units & BuiltinUnit::TypedArrays as u32 != 0 {
            self.typed()?;
        }
        if code.0.units & BuiltinUnit::RegExp as u32 != 0 {
            regexp::admit(code.0.units, self.state.regexp)?;
        }
        if code.0.units & BuiltinUnit::BigInt as u32 != 0 && self.state.bigint.is_none() {
            return Err(bigint::unlinked().into());
        }
        if code.0.units & BuiltinUnit::Normalize as u32 != 0 && self.state.normalizer.is_none() {
            return Err(normalize::unlinked().into());
        }
        if code.0.units & BuiltinUnit::Intl as u32 != 0 {
            let provider = self.state.intl.ok_or_else(intl::unlinked)?;
            provider
                .admit(&self.state.inputs)
                .map_err(|why| Refusal::new("intl.session", why))?;
        }
        self.state.heap.set_releases_slots(code.0.fuel_version >= 6);
        let n = code.0.globals as usize;
        let result = (|| {
            for fields in &code.0.shapes {
                let mut shape = shape::ShapeId(0);
                for &k in fields {
                    let verify::Literal::String(bytes) = &code.0.constants[k as usize] else {
                        return Err(heap::type_error());
                    };
                    shape = self.transition(shape, bytes)?;
                }
                self.reserve(4)?;
                self.state.layouts.push(shape);
                self.state.tables_charge += 4;
            }
            self.reserve(
                (n * 8)
                    .checked_add(code.0.feedback_charge())
                    .ok_or_else(oom)?,
            )
        })();
        self.finish(result)?;
        self.state.globals.resize(n, V::UNDEFINED);
        self.constant_strings = code.0.empty_string_cache();
        self.state.program = Some(code);
        self.state.sync_tables_charge();
        Ok(())
    }
    fn start_call(
        &mut self,
        export: &str,
        args: &[Value],
        shapes: &[Shape],
        answer: &Shape,
        host: &mut dyn Host,
    ) -> CallOutcome {
        self.call_with(export, answer, host, |r| {
            if args.len() != shapes.len() {
                return Err(Refusal::new("Arguments", "argument and shape counts differ").into());
            }
            for (v, s) in args.iter().zip(shapes) {
                let arg = r.import(v, s, 0)?;
                r.root(arg)?;
            }
            Ok(())
        })
    }
    fn deliver(
        &mut self,
        generation: Generation,
        request: RequestId,
        completion: Completion,
        host: &mut dyn Host,
    ) -> TurnOutcome {
        if self.retired
            || generation != self.generation
            || !self.state.pending.contains_key(&request)
        {
            return TurnOutcome {
                failed: Some(
                    Refusal::new(
                        "StaleCompletion",
                        "request is outside this generation or already spent",
                    )
                    .into(),
                ),
                ..Default::default()
            };
        }
        self.turn(host, false, |r, _| {
            let p = *r.state.pending.get(&request).ok_or_else(heap::type_error)?;
            r.root(p)?;
            let (v, reject) = match completion {
                Completion::Ok(v) => (r.host_value(v)?, false),
                Completion::Err { code, message } => {
                    (r.text(format!("{code}: {message}").as_bytes())?, true)
                }
            };
            r.root(v)?;
            r.settle(p, v, reject)?;
            if r.state.pending.remove(&request).is_some() {
                r.state.tables_charge -= 64;
            }
            Ok(())
        })
    }
    fn step_task(&mut self, host: &mut dyn Host) -> TurnOutcome {
        self.turn(host, true, |r, host| {
            r.spend(r.state.weak.len() as u64)?;
            // Reserve all temporary roots together. Collection during this
            // preflight can itself turn more registrations into cleanup work.
            let first = |row: &WeakRow| row.kind == WeakKind::Cleanup && row.batch == 1;
            r.ensure(|r| {
                r.state
                    .weak
                    .iter()
                    .filter(|row| first(row))
                    .count()
                    .saturating_mul(16)
            })?;
            for row in &r.state.weak {
                if first(row) {
                    r.roots.extend([row.owner, row.value])
                }
            }
            r.state.weak.retain_mut(|row| {
                if first(row) {
                    return false;
                }
                if row.kind == WeakKind::Cleanup {
                    row.batch -= 1
                }
                true
            });
            r.state.sync_tables_charge();
            let end = r.roots.len();
            for at in (0..end).step_by(2) {
                let cb = r.roots[at];
                let arg = r.roots[at + 1];
                r.callback(cb, V::UNDEFINED, &[arg], host)?;
            }
            Ok(())
        })
    }
    fn read_thrown(
        &mut self,
        handle: &ThrownHandle,
        property: Option<&str>,
        shape: &Shape,
    ) -> Run<Option<Value>> {
        let value = self.retained_throw(handle)?;
        self.begin(false)?;
        let result = (|| {
            let Some(value) = (match property {
                Some(_) if matches!(value, V::NULL | V::UNDEFINED) => None,
                Some(name) => self.lookup(value, seam::Key::Name(name.as_bytes()))?,
                None => Some(value),
            }) else {
                return Ok(None);
            };
            if self.kind_matches(value, K::Getter) {
                return Err(Refusal::new(
                    "ThrownAccessor",
                    "read a data property of the thrown value",
                )
                .into());
            }
            // A property read can answer a fresh value (a string's indexed
            // unit) that only this read holds while `export` allocates.
            let start = self.roots.len();
            self.root(value)?;
            let exported = self.export(value, shape, 0).map(Some);
            self.roots.truncate(start);
            exported
        })();
        self.finish(result)
    }
    fn thrown_error_class(&mut self, handle: &ThrownHandle) -> Result<Option<String>, Refusal> {
        let value = self.retained_throw(handle)?;
        self.error_class_of(value).map_err(|e| match e {
            Failure::Refused(refusal) => refusal,
            _ => Refusal::new("ThrownHandle", "read the thrown value's prototype chain"),
        })
    }
    fn release_thrown(&mut self, handle: &ThrownHandle) -> Result<(), Refusal> {
        self.retained_throw(handle)?;
        if self.thrown_values.remove(&handle.serial()).is_some() {
            self.aux_charge -= 48;
        }
        Ok(())
    }
    fn share_buffer(&mut self, bytes: HostBuffer) -> Run<BufferHandle> {
        self.begin(false)?;
        let res = (|| {
            self.ensure(|r| 8 + r.state.heap.additional(bytes.len(), true, None))?;
            let v = self.buffer(bytes, true)?;
            let h = BufferHandle(
                self.state
                    .shared
                    .len()
                    .try_into()
                    .map_err(|_| heap::oom())?,
            );
            self.state.shared.push(v);
            self.state.tables_charge += 8;
            Ok(h)
        })();
        self.finish(res)
    }
    fn detach(&mut self, handle: BufferHandle) -> Run<()> {
        self.available()?;
        let v = *self
            .state
            .shared
            .get(handle.0 as usize)
            .ok_or_else(heap::type_error)?;
        self.state.heap.detach(v)
    }
    fn snapshot(&self) -> Result<Snapshot, Refusal> {
        snapshot::take(self)
    }
    fn fork(s: &Snapshot) -> Result<Self, Refusal> {
        snapshot::fork(s)
    }
    fn encode_snapshot(s: &Snapshot) -> EncodedSnapshot {
        snapshot::encode(s)
    }
    fn restore_in_session(
        &self,
        s: &EncodedSnapshot,
        l: Limits,
        i: Option<SessionInputs>,
    ) -> Result<Self, Refusal> {
        snapshot::restore(s, l, i, self.generations.clone(), self.providers())
    }
    fn from_checkpoint(s: &EncodedSnapshot, l: Limits) -> Result<Self, Refusal> {
        Self::from_checkpoint_with_providers(s, l, Providers::default())
    }
    fn from_launch_snapshot(
        s: &EncodedSnapshot,
        l: Limits,
        i: SessionInputs,
    ) -> Result<Self, Refusal> {
        snapshot::restore(s, l, Some(i), Rc::default(), Providers::default())
    }
    fn charged_bytes(&self) -> usize {
        self.charged()
    }
    fn generation(&self) -> Generation {
        self.generation
    }
    fn is_retired(&self) -> bool {
        self.retired
    }
    fn fuel_spent(&self) -> u64 {
        self.state.fuel
    }
}

impl Realm {
    pub fn start_cursor_call(
        &mut self,
        export: &str,
        rows: exact_plan::Items,
        row: &Shape,
        answer: &Shape,
        host: &mut dyn Host,
    ) -> CallOutcome {
        self.call_with(export, answer, host, |r| {
            let cursor = r.cursor(rows, row)?;
            r.root(cursor)
        })
    }
    fn call_with(
        &mut self,
        export: &str,
        answer: &Shape,
        host: &mut dyn Host,
        arguments: impl FnOnce(&mut Realm) -> Run<()>,
    ) -> CallOutcome {
        let res = (|| {
            self.begin_turn(false)?;
            let func = *self
                .program()?
                .exports
                .get(export)
                .ok_or_else(|| Refusal::new("Export", "unknown export"))?;
            let charge = shape_bytes(answer, 0)?;
            arguments(self)?;
            let result = self.run(func, V::UNDEFINED, &self.roots.clone(), host);
            self.roots.clear();
            let body_throw = self.capture_thrown(&result)?;
            if let Ok(v) = result {
                self.root(v)?
            }
            if !matches!(result, Err(Failure::Limit(_) | Failure::Refused(_))) {
                if let Err(failure) = self.drain(host) {
                    let value = self.thrown.take();
                    return Err(self.retain_thrown(failure, value)?);
                }
            }
            let v = match result {
                Ok(value) => value,
                Err(failure) => return Err(self.retain_thrown(failure, body_throw)?),
            };
            if let Some(answer) = self.answer(v, answer)? {
                return Ok(CallOutcome::Settled(Ok(answer)));
            }
            self.reserve(96 + charge)?;
            let id = CallId(self.state.next_call);
            self.state.next_call = id.0.checked_add(1).ok_or_else(heap::oom)?;
            self.state.calls.insert(id, (v, answer.clone()));
            self.state.call_shapes += charge;
            self.state.sync_tables_charge();
            Ok(CallOutcome::Pending(id))
        })();
        self.posted.clear();
        self.sync_aux_charge();
        self.finish(res)
            .unwrap_or_else(|e| CallOutcome::Settled(Err(e)))
    }
}

impl Realm {
    pub(super) fn allow_session_access(&self) -> Run<()> {
        if self.launch_evaluation {
            return Err(Refusal::new(
                "LaunchEffect",
                "module initialization needs the live session",
            )
            .into());
        }
        Ok(())
    }
    /// Evaluate the compiler's initializer in an isolated realm. An effect
    /// bypasses JS handlers and drops the entire partially initialized heap.
    pub fn build_launch_snapshot(code: VerifiedBytecode, limits: Limits) -> Run<EncodedSnapshot> {
        struct BuildHost;
        impl Host for BuildHost {
            fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
                unreachable!("launch guard precedes host dispatch")
            }

            fn call_sync(&mut self, _: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
                unreachable!("launch guard precedes host dispatch")
            }
        }
        let mut r = Self::new(limits, Default::default());
        r.load(code)?;
        r.launch_evaluation = true;
        match r.start_call("__init__", &[], &[], &Shape::Unit, &mut BuildHost) {
            CallOutcome::Settled(Ok(_)) => Ok(Self::encode_snapshot(&r.snapshot()?)),
            CallOutcome::Settled(Err(e)) => Err(e),
            CallOutcome::Pending(_) => {
                Err(Refusal::new("LaunchEffect", "pending initializer").into())
            }
        }
    }
}

/// Immutable implementations available to a fresh host session.
#[derive(Clone, Copy, Default)]
pub struct Providers {
    pub typed: Option<&'static dyn TypedArrayProvider>,
    pub regexp: Option<&'static dyn RegExpProvider>,
    pub bigint: Option<&'static dyn BigIntProvider>,
    pub normalizer: Option<&'static dyn NormalizeProvider>,
    pub intl: Option<&'static dyn IntlProvider>,
}
impl Providers {
    /// Implementations reached by a verified program.
    pub fn for_units(self, units: u32) -> Self {
        let has = |unit: BuiltinUnit| units & unit as u32 != 0;
        Self {
            typed: self.typed.filter(|_| has(BuiltinUnit::TypedArrays)),
            regexp: self.regexp.filter(|_| has(BuiltinUnit::RegExp)),
            bigint: self.bigint.filter(|_| has(BuiltinUnit::BigInt)),
            normalizer: self.normalizer.filter(|_| has(BuiltinUnit::Normalize)),
            intl: self.intl.filter(|_| has(BuiltinUnit::Intl)),
        }
    }
}
impl Realm {
    /// Advance wall time and return the input to append to the host's causal record.
    pub fn set_clock_ms(&mut self, now: i64) -> Result<SessionInput, Refusal> {
        let input = SessionInput::ClockMs(now);
        self.apply_session_input(input)?;
        Ok(input)
    }
    pub fn apply_session_input(&mut self, input: SessionInput) -> Result<(), Refusal> {
        if self.retired || self.active {
            return Err(Refusal::new(
                "SessionInput",
                "apply the clock input between turns of a live realm",
            ));
        }
        match input {
            SessionInput::ClockMs(now) if now >= self.state.inputs.clock_ms => {
                self.state.inputs.clock_ms = now
            }
            SessionInput::ClockMs(_) => {
                return Err(Refusal::new(
                    "SessionInput",
                    "advance the clock to the current time or later",
                ))
            }
        }
        Ok(())
    }

    pub(super) fn describe_limit(&self, kind: LimitKind) -> String {
        let limits = self.state.limits;
        match kind {
            LimitKind::Fuel => {
                let (name, budget) = if self.task_budget { ("task_fuel", limits.task_fuel) } else { ("call_fuel", limits.call_fuel) };
                let spent = budget.saturating_sub(self.remaining);
                format!("limit: {name}, spent {spent} of {budget} fuel. To retry, raise Limits::{name} when creating a fresh realm")
            }
            LimitKind::Heap => format!("limit: heap_bytes, charged {} of {} bytes. To retry, raise Limits::heap_bytes when creating a fresh realm", self.charged(), limits.heap_bytes),
            LimitKind::WallBackstop => "limit: wall backstop, inspect the host deadline and fuel calibration".into(),
        }
    }

    /// Explain a door failure using the budget recorded before retirement.
    pub fn failure_message(&self, failure: &Failure) -> String {
        match failure {
            Failure::Limit(kind) => self
                .limit_message
                .clone()
                .unwrap_or_else(|| self.describe_limit(*kind)),
            Failure::Thrown(thrown) => thrown.text.clone(),
            Failure::Refused(r) => format!("{}: {}", r.code, r.message),
        }
    }

    pub fn required_units(&self) -> u32 {
        self.state
            .program
            .as_ref()
            .map_or(0, VerifiedBytecode::required_units)
    }

    pub fn verified_bytecode(&self) -> Option<&VerifiedBytecode> {
        self.state.program.as_ref()
    }

    pub fn providers(&self) -> Providers {
        Providers {
            typed: self.state.typed,
            regexp: self.state.regexp,
            bigint: self.state.bigint,
            normalizer: self.state.normalizer,
            intl: self.state.intl,
        }
    }
    pub fn with_providers(limits: Limits, inputs: SessionInputs, providers: Providers) -> Self {
        let mut r = Self::new(limits, inputs);
        r.bind_providers(providers);
        r
    }
    fn bind_providers(&mut self, providers: Providers) {
        self.state.typed = providers.typed;
        self.state.regexp = providers.regexp;
        self.state.bigint = providers.bigint;
        self.state.normalizer = providers.normalizer;
        self.state.intl = providers.intl;
    }
    /// Apply the same provider reach after checkpoint admission as on a fresh module load.
    pub fn retain_program_providers(&mut self) {
        if let Some(code) = self.verified_bytecode() {
            self.bind_providers(self.providers().for_units(code.required_units()));
        }
    }
    pub fn from_checkpoint_with_providers(
        image: &EncodedSnapshot,
        limits: Limits,
        providers: Providers,
    ) -> Result<Self, Refusal> {
        snapshot::restore(image, limits, None, Rc::default(), providers)
    }
}
