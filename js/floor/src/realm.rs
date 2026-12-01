//! The floor behind the engine interface: `FloorRealm` keeps the
//! interface's contract where a host can observe it (a turn's outcome, the
//! request and generation discipline, retirement on a limit, what a thrown
//! handle reads) over the floor's own heap, fuel schedule and image.
//!
//! Where this engine differs by design: its fuel is floor schedule 1, not
//! `js/vm`'s; its image is its own format, read and written here and
//! nowhere else; `from_checkpoint` of a `js/vm` image is refused (the
//! migration is a separate, one-time step through `carry`); its clock reads
//! zero, so a session opened with another clock is refused at load.
use crate::heap::{kind_of, ptr, Status, Vm, A_ACCESSOR, K_ARR, K_OBJ, K_STR};
use crate::seam::{BUFFER, CALL, TAGS, THROWN};
use crate::value::*;
use crate::Config;
use exact_js_vm_api::bytecode::{BytecodeArtifact, Constant, Function, HandlerRange};
use exact_js_vm_api::*;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

/// The configuration a realm runs under: block fuel, a heap limit and
/// liveness maps, threaded dispatch.
const CONFIG: Config = Config {
    fuel: 2,
    mem: true,
    roots: 2,
    count: false,
    threaded: true,
};

/// A program `js/vm` has verified, as the floor loads it.
#[derive(Clone)]
pub struct FloorProgram(Rc<BytecodeArtifact>);
impl FloorProgram {
    /// A compiled artifact, verified as `js/vm` verifies its bytes.
    pub fn new(artifact: BytecodeArtifact) -> Result<Self, Refusal> {
        exact_js_vm::verify_with_units(&artifact.encode(), artifact.required_units)?;
        Ok(Self(Rc::new(artifact)))
    }
    /// An artifact whose bytes `js/vm` has verified already.
    pub fn verified(artifact: BytecodeArtifact, _proof: &exact_js_vm::VerifiedBytecode) -> Self {
        Self(Rc::new(artifact))
    }
    pub fn artifact(&self) -> &BytecodeArtifact {
        &self.0
    }
}

/// A realm at a turn boundary: its image and the program its code is
/// translated from.
pub struct FloorSnapshot {
    image: Vec<u64>,
    program: FloorProgram,
    limits: Limits,
    inputs: SessionInputs,
    fuel: u64,
}

pub struct FloorRealm {
    vm: RefCell<Box<Vm>>,
    program: Option<FloorProgram>,
    limits: Limits,
    inputs: SessionInputs,
    /// The session's generations, shared by the realms restored in it.
    generations: Rc<Cell<u64>>,
    generation: Generation,
    retired: bool,
    fuel: u64,
    next_call: u64,
    /// Each pending call's answer shape; its promise is kept among the
    /// floor's pending records under `CALL`.
    calls: BTreeMap<CallId, Shape>,
    /// Thrown values kept for the host until the next turn, under `THROWN`.
    thrown: BTreeMap<u64, ThrownHandle>,
    shared: u32,
}

const IMAGE_MAGIC: &[u8; 8] = b"FLOORIM1";

fn refusal(code: &str, message: impl Into<String>) -> Refusal {
    Refusal::new(code, message)
}

impl FloorRealm {
    fn open(limits: Limits, inputs: SessionInputs, generations: Rc<Cell<u64>>) -> Self {
        // SAFETY: the realm is owned here and used on one thread.
        let mut vm = unsafe { Vm::new(2 * (limits.heap_bytes / 8 + crate::gc::SLACK)) };
        CONFIG.install(&mut vm);
        vm.random_seed = inputs.random_seed;
        let id = generations.get() + 1;
        generations.set(id);
        Self {
            vm: RefCell::new(vm),
            program: None,
            limits,
            inputs,
            generations,
            generation: Generation(id),
            retired: false,
            fuel: 0,
            next_call: 1,
            calls: BTreeMap::new(),
            thrown: BTreeMap::new(),
            shared: 0,
        }
    }
    /// A turn begins: thrown handles from the last are released and the
    /// fuel for this one is set.
    fn begin(&mut self, task: bool) -> Result<u64, Failure> {
        if self.retired {
            return Err(refusal("Retired", "start a fresh realm").into());
        }
        let vm = self.vm.get_mut();
        vm.pending.retain(|p| p.0 & TAGS != THROWN);
        self.thrown.clear();
        let budget = if task {
            self.limits.task_fuel
        } else {
            self.limits.call_fuel
        };
        vm.fuel = budget as i64;
        Ok(budget)
    }
    fn end(&mut self, budget: u64) {
        let left = self.vm.get_mut().fuel.max(0) as u64;
        self.fuel += budget.saturating_sub(left);
    }
    /// A limit retires the realm: its generation ends, and its requests
    /// and calls with it.
    fn retire(&mut self) {
        self.retired = true;
        let id = self.generations.get() + 1;
        self.generations.set(id);
        self.generation = Generation(id);
        self.calls.clear();
        self.thrown.clear();
        self.vm.get_mut().pending.clear();
    }
    /// The failure a stopped run reports.
    unsafe fn failure(&mut self, status: Status, text: String) -> Failure {
        match status {
            Status::Fuel => {
                self.retire();
                Failure::Limit(LimitKind::Fuel)
            }
            Status::Heap => {
                self.retire();
                Failure::Limit(LimitKind::Heap)
            }
            Status::Thrown => {
                let vm = self.vm.get_mut();
                let v = vm.thrown;
                let text = if is_str(v) && kind_of(ptr(v)) == K_STR {
                    String::from_utf8_lossy(vm.bytes(v)).into_owned()
                } else {
                    text
                };
                let serial = self.thrown.len() as u64;
                let handle = ThrownHandle::new(serial);
                vm.pending.push((THROWN | serial, v));
                self.thrown.insert(serial, handle.clone());
                Failure::Thrown(Thrown {
                    text,
                    handle: Some(handle),
                })
            }
            Status::LeftOut => Failure::Refused(refusal("floor.left-out", text)),
            _ => Failure::Refused(refusal("floor", text)),
        }
    }
    /// A promise's state and value: 0 pending, 1 fulfilled, 2 rejected.
    unsafe fn promise(vm: &mut Vm, p: V) -> Option<(i32, V)> {
        if !vm.is_promise(p) {
            return None;
        }
        let (s, v) = (vm.atom(b"\0promiseState"), vm.atom(b"\0promiseValue"));
        let state = as_int(*vm.own(p, s)?.0);
        Some((state, *vm.own(p, v)?.0))
    }
    /// An answer as its declared shape, or the call's answer when it is a
    /// promise: `None` while it is pending.
    unsafe fn answer(&mut self, v: V, shape: &Shape) -> Result<Option<Value>, Failure> {
        let vm = self.vm.get_mut();
        if let Some((state, value)) = Self::promise(vm, v) {
            return match state {
                0 => Ok(None),
                1 => export(vm, value, shape, 0).map(Some),
                _ => {
                    vm.thrown = value;
                    let text = vm.describe_thrown(value);
                    Err(self.failure(Status::Thrown, text))
                }
            };
        }
        export(vm, v, shape, 0).map(Some)
    }
    /// The pending calls whose promises have settled, in call order.
    unsafe fn settled(&mut self) -> Vec<(CallId, Result<Value, Failure>)> {
        let mut out = vec![];
        let ids: Vec<CallId> = self.calls.keys().copied().collect();
        for id in ids {
            let vm = self.vm.get_mut();
            let Some(&(_, p)) = vm.pending.iter().find(|e| e.0 == CALL | id.0) else {
                continue;
            };
            if Self::promise(vm, p).is_some_and(|(s, _)| s == 0) {
                continue;
            }
            let shape = self.calls.remove(&id).unwrap();
            let result = self.answer(p, &shape).map(|v| v.unwrap_or(Value::Unit));
            self.vm.get_mut().pending.retain(|e| e.0 != CALL | id.0);
            if matches!(result, Err(Failure::Limit(_))) {
                out.push((id, result));
                return out;
            }
            out.push((id, result));
        }
        out
    }
    /// The requests a turn posted: those past `from` still pending.
    fn posted(&mut self, from: u64) -> Vec<RequestId> {
        let vm = self.vm.get_mut();
        vm.pending
            .iter()
            .filter(|p| p.0 & TAGS == 0 && p.0 >= from)
            .map(|p| RequestId(p.0))
            .collect()
    }
    /// A realm read from an image in this format.
    fn decode(
        encoded: &EncodedSnapshot,
        limits: Limits,
        inputs: Option<SessionInputs>,
        generations: Rc<Cell<u64>>,
    ) -> Result<Self, Refusal> {
        let b = &encoded.bytes;
        if !b.starts_with(IMAGE_MAGIC) {
            return Err(refusal(
                "floor.image",
                "an image of another format: a js/vm image is migrated once, not opened",
            ));
        }
        if digest(b) != encoded.digest {
            return Err(refusal("floor.image", "the image's digest differs"));
        }
        let mut r = Reader { b, at: 8 };
        let program = r
            .blob()
            .ok_or_else(|| refusal("floor.image", "truncated"))?;
        let artifact = decode_artifact(program)?;
        let program = FloorProgram::new(artifact)?;
        let fuel = r
            .word()
            .ok_or_else(|| refusal("floor.image", "truncated"))?;
        let seed = r
            .blob()
            .ok_or_else(|| refusal("floor.image", "truncated"))?;
        let words = r.rest_words();
        let mut realm = Self::open(limits, inputs.clone().unwrap_or_default(), generations);
        if inputs.is_none() {
            realm
                .inputs
                .random_seed
                .copy_from_slice(&seed[..32.min(seed.len())]);
        }
        // SAFETY: the image was written by `write_image` for this program
        // (its digest holds), and the realm is new and local.
        unsafe {
            let mut vm = Vm::read_image(
                &words,
                realm.vm.get_mut().arena_words,
                program.artifact(),
                CONFIG.options(),
            );
            CONFIG.install(&mut vm);
            if let Some(i) = &inputs {
                vm.random_seed = i.random_seed;
            }
            *realm.vm.get_mut() = vm;
        }
        realm.program = Some(program);
        realm.fuel = fuel;
        Ok(realm)
    }
}

/// Writes `v` as `shape`, as the door answers a call.
unsafe fn export(vm: &mut Vm, v: V, shape: &Shape, depth: u32) -> Result<Value, Failure> {
    let wrong = || -> Failure {
        Failure::Thrown(Thrown::from(
            "TypeError: an answer that does not have its declared shape",
        ))
    };
    if depth > 64 {
        return Err(wrong());
    }
    Ok(match shape {
        Shape::Number if is_num(v) => Value::Number(to_f64(v)),
        Shape::Bool if v >> 48 == T_BOOL >> 48 => Value::Bool(v == TRUE),
        Shape::String if is_str(v) && kind_of(ptr(v)) == K_STR => {
            if crate::wtf8::has_surrogate(vm.bytes(v)) {
                return Err(
                    refusal("LoneSurrogate", "an answer's string holds a lone surrogate").into(),
                );
            }
            Value::from(String::from_utf8_lossy(vm.bytes(v)).as_ref())
        }
        Shape::Unit if v == UNDEF || v == NULL => Value::Unit,
        Shape::Option(_) if v == UNDEF || v == NULL => Value::Option(None),
        Shape::Option(inner) => Value::Option(Some(Rc::new(export(vm, v, inner, depth + 1)?))),
        Shape::List(inner) if is_obj(v) && kind_of(ptr(v)) == K_ARR => {
            let mut items = vec![];
            for i in 0..vm.array_len(v) {
                let x = match vm.array_get(v, i) {
                    HOLE => UNDEF,
                    x => x,
                };
                items.push(export(vm, x, inner, depth + 1)?);
            }
            Value::list(items)
        }
        Shape::Record(fields) if is_obj(v) && kind_of(ptr(v)) == K_OBJ && !vm.is_proxy(v) => {
            let mut items = vec![];
            for (name, s) in fields {
                let a = vm.atom(name.as_bytes());
                let x = match vm.find(v, a) {
                    Some((_, _, attrs, _)) if attrs & A_ACCESSOR != 0 => {
                        return Err(refusal("Accessor", "an answer's field is an accessor").into())
                    }
                    Some((_, slot, _, _)) => *slot,
                    None => UNDEF,
                };
                items.push(export(vm, x, s, depth + 1)?);
            }
            Value::record(items)
        }
        _ => return Err(wrong()),
    })
}

/// SHA-256 over the image's bytes.
fn digest(bytes: &[u8]) -> [u8; 32] {
    use sha2::Digest;
    sha2::Sha256::digest(bytes).into()
}

struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}
impl Reader<'_> {
    fn word(&mut self) -> Option<u64> {
        let w = self.b.get(self.at..self.at + 8)?;
        self.at += 8;
        Some(u64::from_le_bytes(w.try_into().unwrap()))
    }
    fn u32(&mut self) -> Option<u32> {
        let w = self.b.get(self.at..self.at + 4)?;
        self.at += 4;
        Some(u32::from_le_bytes(w.try_into().unwrap()))
    }
    fn bytes(&mut self, n: usize) -> Option<&[u8]> {
        let w = self.b.get(self.at..self.at.checked_add(n)?)?;
        self.at += n;
        Some(w)
    }
    fn blob(&mut self) -> Option<Vec<u8>> {
        let n = self.word()? as usize;
        Some(self.bytes(n)?.to_vec())
    }
    fn blob32(&mut self) -> Option<Vec<u8>> {
        let n = self.u32()? as usize;
        Some(self.bytes(n)?.to_vec())
    }
    fn rest_words(&mut self) -> Vec<u64> {
        let rest = &self.b[self.at..];
        rest.chunks_exact(8)
            .map(|w| u64::from_le_bytes(w.try_into().unwrap()))
            .collect()
    }
}

/// The compiler's bytecode read back into the artifact the floor loads;
/// the bytes are the ones `js/vm` verified.
pub fn decode_artifact(bytes: Vec<u8>) -> Result<BytecodeArtifact, Refusal> {
    let bad = || refusal("floor.bytecode", "bytecode the floor cannot read");
    if !bytes.starts_with(exact_js_vm_api::bytecode::MAGIC) {
        return Err(bad());
    }
    let mut r = Reader { b: &bytes, at: 4 };
    let _version = r.u32().ok_or_else(bad)?;
    let _schedule = r.u32().ok_or_else(bad)?;
    let mut a = BytecodeArtifact::compiled();
    a.required_units = r.u32().ok_or_else(bad)?;
    a.globals = r.u32().ok_or_else(bad)?;
    let constants = r.u32().ok_or_else(bad)?;
    for _ in 0..constants {
        let tag = r.bytes(1).ok_or_else(bad)?[0];
        a.constants.push(match tag {
            0 => Constant::Number(f64::from_bits(r.word().ok_or_else(bad)?)),
            _ => Constant::String(r.blob32().ok_or_else(bad)?),
        });
    }
    a.shapes.clear();
    for _ in 0..r.u32().ok_or_else(bad)? {
        let n = r.u32().ok_or_else(bad)?;
        let mut keys = vec![];
        for _ in 0..n {
            keys.push(r.u32().ok_or_else(bad)?);
        }
        a.shapes.push(keys);
    }
    for _ in 0..r.u32().ok_or_else(bad)? {
        let name = String::from_utf8(r.blob32().ok_or_else(bad)?).map_err(|_| bad())?;
        let mut f = Function::new(&name, r.u32().ok_or_else(bad)?);
        f.upvalues = r.u32().ok_or_else(bad)?;
        f.sites = r.u32().ok_or_else(bad)?;
        for _ in 0..r.u32().ok_or_else(bad)? {
            let mut h = [0u32; 4];
            for x in &mut h {
                *x = r.u32().ok_or_else(bad)?;
            }
            f.handlers.push(HandlerRange {
                start: h[0],
                end: h[1],
                handler_pc: h[2],
                catch_reg: h[3],
            });
        }
        f.code = r.blob32().ok_or_else(bad)?;
        a.functions.push(f);
    }
    Ok(a)
}

impl JsRealm for FloorRealm {
    type VerifiedBytecode = FloorProgram;
    type Snapshot = FloorSnapshot;

    fn new(limits: Limits, inputs: SessionInputs) -> Self {
        Self::open(limits, inputs, Rc::default())
    }
    fn verify_bytecode(bytes: &[u8]) -> Result<FloorProgram, Refusal> {
        let artifact = decode_artifact(bytes.to_vec())?;
        exact_js_vm::verify_with_units(bytes, artifact.required_units)?;
        Ok(FloorProgram(Rc::new(artifact)))
    }
    fn load(&mut self, code: FloorProgram) -> Result<(), Failure> {
        if self.retired {
            return Err(refusal("Retired", "start a fresh realm").into());
        }
        if self.program.is_some() {
            return Err(refusal("AlreadyLoaded", "use a fresh realm").into());
        }
        if self.inputs.clock_ms != 0 {
            return Err(refusal("floor.clock", "the floor's clock reads zero").into());
        }
        // SAFETY: the realm and its arena are this value's own.
        unsafe { self.vm.get_mut().load(code.artifact(), CONFIG.options()) };
        self.program = Some(code);
        Ok(())
    }
    fn start_call(
        &mut self,
        export_name: &str,
        args: &[Value],
        shapes: &[Shape],
        answer: &Shape,
        host: &mut dyn Host,
    ) -> CallOutcome {
        let budget = match self.begin(false) {
            Ok(b) => b,
            Err(e) => return CallOutcome::Settled(Err(e)),
        };
        if args.len() != shapes.len() {
            return CallOutcome::Settled(Err(refusal(
                "Arguments",
                "argument and shape counts differ",
            )
            .into()));
        }
        if self.program.is_none() {
            return CallOutcome::Settled(Err(refusal("Export", "unknown export").into()));
        }
        // SAFETY: the realm is used on this thread alone; the host outlives
        // the call that is given it.
        let out = unsafe {
            let vm = self.vm.get_mut();
            if vm.export(export_name).is_none() {
                self.end(budget);
                return CallOutcome::Settled(Err(refusal("Export", "unknown export").into()));
            }
            let at = vm.scratch.len();
            let mut imported = Ok(());
            for (v, s) in args.iter().zip(shapes) {
                match vm.host_value(HostValue::Plan(v.clone(), s.clone())) {
                    Ok(x) => vm.scratch.push(x),
                    Err(_) => {
                        imported = Err(vm.status);
                        break;
                    }
                }
            }
            let list = vm.scratch[at..].to_vec();
            let out = match imported {
                Ok(()) => vm.run_export_with(export_name, &list, host),
                Err(_) => Err((
                    if vm.status == Status::Running {
                        Status::Thrown
                    } else {
                        vm.status
                    },
                    "an argument that does not have its shape".into(),
                )),
            };
            vm.scratch.truncate(at);
            out
        };
        // SAFETY: the answer is read between turns, on this thread, before
        // anything allocates.
        let outcome = unsafe {
            match out {
                Err((status, text)) => CallOutcome::Settled(Err(self.failure(status, text))),
                Ok(v) => match self.answer(v, answer) {
                    Ok(Some(value)) => CallOutcome::Settled(Ok(value)),
                    Ok(None) => {
                        let id = CallId(self.next_call);
                        self.next_call += 1;
                        self.vm.get_mut().pending.push((CALL | id.0, v));
                        self.calls.insert(id, answer.clone());
                        CallOutcome::Pending(id)
                    }
                    Err(e) => CallOutcome::Settled(Err(e)),
                },
            }
        };
        if !self.retired {
            self.end(budget);
        }
        outcome
    }
    fn deliver(
        &mut self,
        generation: Generation,
        request: RequestId,
        completion: Completion,
        host: &mut dyn Host,
    ) -> TurnOutcome {
        let known =
            request.0 & TAGS == 0 && self.vm.get_mut().pending.iter().any(|p| p.0 == request.0);
        if self.retired || generation != self.generation || !known {
            return TurnOutcome {
                failed: Some(
                    refusal(
                        "StaleCompletion",
                        "request is outside this generation or already spent",
                    )
                    .into(),
                ),
                ..Default::default()
            };
        }
        let budget = match self.begin(false) {
            Ok(b) => b,
            Err(e) => {
                return TurnOutcome {
                    failed: Some(e),
                    ..Default::default()
                }
            }
        };
        let from = self.vm.get_mut().next_request;
        // SAFETY: as in `start_call`.
        let out = unsafe { self.vm.get_mut().deliver_with(request, completion, host) };
        let mut turn = TurnOutcome::default();
        // SAFETY: the realm is between turns and used on this thread alone.
        unsafe {
            if let Err((status, text)) = out {
                turn.failed = Some(self.failure(status, text));
            }
            if !self.retired {
                turn.settled = self.settled();
                turn.posted = self.posted(from);
                self.end(budget);
            }
        }
        turn
    }
    fn step_task(&mut self, host: &mut dyn Host) -> TurnOutcome {
        let _ = host;
        let budget = match self.begin(true) {
            Ok(b) => b,
            Err(e) => {
                return TurnOutcome {
                    failed: Some(e),
                    ..Default::default()
                }
            }
        };
        // The floor runs a call's microtasks as the call ends and has no
        // weak cleanups: a task turn answers the calls that have settled.
        let mut turn = TurnOutcome::default();
        // SAFETY: as in `deliver`.
        unsafe {
            turn.settled = self.settled();
        }
        if !self.retired {
            self.end(budget);
        }
        turn
    }
    fn read_thrown(
        &mut self,
        handle: &ThrownHandle,
        property: Option<&str>,
        shape: &Shape,
    ) -> Result<Option<Value>, Failure> {
        let v = self.retained(handle)?;
        let vm = self.vm.get_mut();
        // SAFETY: the value is kept among the pending records; the read
        // runs no program.
        unsafe {
            let v = match property {
                Some(_) if v == UNDEF || v == NULL => return Ok(None),
                Some(name) if is_obj(v) => {
                    let a = vm.atom(name.as_bytes());
                    match vm.find(v, a) {
                        Some((_, _, attrs, _)) if attrs & A_ACCESSOR != 0 => {
                            return Err(refusal(
                                "ThrownAccessor",
                                "read a data property of the thrown value",
                            )
                            .into())
                        }
                        Some((_, slot, _, _)) => *slot,
                        None => return Ok(None),
                    }
                }
                Some(_) => return Ok(None),
                None => v,
            };
            export(vm, v, shape, 0).map(Some)
        }
    }
    fn thrown_error_class(&mut self, handle: &ThrownHandle) -> Result<Option<String>, Refusal> {
        let v = self.retained(handle)?;
        let vm = self.vm.get_mut();
        // SAFETY: as in `read_thrown`.
        unsafe {
            let mut o = if is_obj(v) { vm.proto_of(v) } else { NULL };
            while is_obj(o) {
                for name in crate::objects::ERRORS {
                    let a = vm.atom(name.as_bytes());
                    if vm.error_protos.iter().any(|e| e.0 == a && e.1 == o) {
                        return Ok(Some(name.to_string()));
                    }
                }
                o = vm.proto_of(o);
            }
        }
        Ok(None)
    }
    fn release_thrown(&mut self, handle: &ThrownHandle) -> Result<(), Refusal> {
        self.retained(handle)?;
        self.thrown.remove(&handle.serial());
        let key = THROWN | handle.serial();
        self.vm.get_mut().pending.retain(|p| p.0 != key);
        Ok(())
    }
    fn share_buffer(&mut self, bytes: HostBuffer) -> Result<BufferHandle, Failure> {
        if self.retired {
            return Err(refusal("Retired", "start a fresh realm").into());
        }
        let vm = self.vm.get_mut();
        // Sharing is charged as a call is, and is not a turn: thrown handles
        // stay readable.
        vm.fuel = self.limits.call_fuel as i64;
        // SAFETY: the buffer's bytes are its own and `bytes.len()` long.
        unsafe {
            let b = match vm.new_buffer(bytes.len()) {
                Ok(b) => b,
                Err(_) => {
                    let (status, text) = (vm.status, vm.left_out.clone());
                    return Err(self.failure(status, text));
                }
            };
            let (p, _) = vm.buffer_bytes(b).unwrap();
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
            let h = BufferHandle(self.shared);
            self.shared += 1;
            vm.pending.push((BUFFER | h.0 as u64, b));
            Ok(h)
        }
    }
    fn detach(&mut self, handle: BufferHandle) -> Result<(), Failure> {
        if self.retired {
            return Err(refusal("Retired", "start a fresh realm").into());
        }
        let vm = self.vm.get_mut();
        let Some(&(_, b)) = vm.pending.iter().find(|p| p.0 == BUFFER | handle.0 as u64) else {
            return Err(Failure::Thrown(Thrown::from(
                "TypeError: an unknown buffer",
            )));
        };
        vm.fuel = self.limits.call_fuel as i64;
        // SAFETY: the buffer is kept among the pending records.
        unsafe {
            if vm.make_room(16).is_err() {
                let (status, text) = (vm.status, vm.left_out.clone());
                return Err(self.failure(status, text));
            }
            let b = vm
                .pending
                .iter()
                .find(|p| p.0 == BUFFER | handle.0 as u64)
                .unwrap()
                .1;
            let a = vm.atom(b"\0bufferDetached");
            if vm.own(b, a).is_none() {
                vm.add(b, a, crate::heap::A_HIDDEN, TRUE);
            }
        }
        let _ = b;
        Ok(())
    }
    fn snapshot(&self) -> Result<FloorSnapshot, Refusal> {
        if self.retired {
            return Err(refusal("Retired", "a retired realm has no image"));
        }
        let program = self
            .program
            .clone()
            .ok_or_else(|| refusal("NotLoaded", "load a program first"))?;
        if !self.calls.is_empty() {
            return Err(refusal(
                "floor.image",
                "an image with calls pending is left out",
            ));
        }
        let mut vm = self.vm.borrow_mut();
        // Thrown values are the host's until the next turn, not the realm's.
        let thrown: Vec<(u64, V)> = vm
            .pending
            .iter()
            .filter(|p| p.0 & TAGS == THROWN)
            .copied()
            .collect();
        vm.pending.retain(|p| p.0 & TAGS != THROWN);
        // SAFETY: the realm is between turns and used on this thread alone.
        let image = unsafe { vm.write_image() };
        vm.pending.extend(thrown);
        if image.len() * 8 > self.limits.snapshot_holder_bytes {
            return Err(refusal(
                "SnapshotTooLarge",
                "the image passes the holder's bytes",
            ));
        }
        Ok(FloorSnapshot {
            image,
            program,
            limits: self.limits,
            inputs: self.inputs.clone(),
            fuel: self.fuel,
        })
    }
    fn fork(s: &FloorSnapshot) -> Result<Self, Refusal> {
        let encoded = Self::encode_snapshot(s);
        Self::decode(&encoded, s.limits, Some(s.inputs.clone()), Rc::default())
    }
    fn encode_snapshot(s: &FloorSnapshot) -> EncodedSnapshot {
        let mut bytes = IMAGE_MAGIC.to_vec();
        let program = s.program.artifact().encode();
        bytes.extend((program.len() as u64).to_le_bytes());
        bytes.extend(program);
        bytes.extend(s.fuel.to_le_bytes());
        bytes.extend(32u64.to_le_bytes());
        bytes.extend(s.inputs.random_seed);
        for w in &s.image {
            bytes.extend(w.to_le_bytes());
        }
        let digest = digest(&bytes);
        EncodedSnapshot { bytes, digest }
    }
    fn restore_in_session(
        &self,
        encoded: &EncodedSnapshot,
        limits: Limits,
        inputs: Option<SessionInputs>,
    ) -> Result<Self, Refusal> {
        let inputs = Some(inputs.unwrap_or_else(|| self.inputs.clone()));
        Self::decode(encoded, limits, inputs, self.generations.clone())
    }
    fn from_checkpoint(encoded: &EncodedSnapshot, limits: Limits) -> Result<Self, Refusal> {
        Self::decode(encoded, limits, None, Rc::default())
    }
    fn from_launch_snapshot(
        encoded: &EncodedSnapshot,
        limits: Limits,
        inputs: SessionInputs,
    ) -> Result<Self, Refusal> {
        Self::decode(encoded, limits, Some(inputs), Rc::default())
    }
    fn charged_bytes(&self) -> usize {
        let vm = self.vm.borrow();
        // SAFETY: both pointers are within the realm's live half.
        unsafe { vm.top.offset_from(vm.arena.add(vm.space)) as usize * 8 }
    }
    fn fuel_spent(&self) -> u64 {
        self.fuel
    }
    fn generation(&self) -> Generation {
        self.generation
    }
    fn is_retired(&self) -> bool {
        self.retired
    }
}

impl FloorRealm {
    fn retained(&self, handle: &ThrownHandle) -> Result<V, Refusal> {
        let stale = || {
            refusal(
                "ThrownHandle",
                "use a handle from this realm before release or the next turn",
            )
        };
        let kept = self.thrown.get(&handle.serial()).ok_or_else(stale)?;
        if kept != handle {
            return Err(stale());
        }
        let vm = self.vm.borrow();
        vm.pending
            .iter()
            .find(|p| p.0 == THROWN | handle.serial())
            .map(|p| p.1)
            .ok_or_else(stale)
    }
    /// The floor's own realm, for readings that look inside it.
    pub fn vm(&mut self) -> &mut Vm {
        self.vm.get_mut()
    }
}
