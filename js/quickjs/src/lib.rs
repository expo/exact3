#![deny(unsafe_code)]
//! A single-runtime native implementation of the data module door.
//! `verify_bytecode` admits UTF-8 ES module source and returns private,
//! shareable QuickJS bytecode. `load` evaluates it in a fresh context.
//! The door exchanges declared JSON values and drains one engine job at a
//! time to quiescence. Stack space is 256 KiB. The interrupt callback
//! charges up to 10,000 fuel units per invocation, a polling estimate.
//! Heap snapshots return `SnapshotUnavailable`.
mod ffi;
use exact_js_vm_api::*;
pub use ffi::Module;
use serde_json::{json, Value as Json};
use std::collections::{BTreeMap, BTreeSet};

const STACK: usize = 256 << 10;
type Run<T> = Result<T, Failure>;

pub struct Realm {
    engine: Option<ffi::Engine>,
    limits: Limits,
    inputs: SessionInputs,
    loaded: bool,
    next_call: u64,
    requests: BTreeSet<RequestId>,
    shapes: BTreeMap<CallId, Shape>,
    answers: BTreeMap<CallId, Run<Value>>,
    spent_before_retirement: u64,
}

fn shape_error(message: impl Into<String>) -> Failure {
    Refusal::new("Shape", message).into()
}
fn host_args(bytes: &[u8]) -> Run<Vec<HostArg>> {
    let rows: Vec<Vec<Json>> =
        serde_json::from_slice(bytes).map_err(|e| shape_error(e.to_string()))?;
    rows.into_iter()
        .map(|row| {
            Ok(match row.as_slice() {
                [] => HostValue::Undefined,
                [Json::Null] => HostValue::Null,
                [Json::Bool(b)] => HostValue::Bool(*b),
                [Json::String(s)] => HostValue::String(s.clone()),
                [Json::Number(n)] => HostValue::Number(
                    n.as_f64()
                        .ok_or_else(|| shape_error("expected a finite number"))?,
                ),
                _ => return Err(shape_error("expected primitive host argument")),
            })
        })
        .collect()
}
fn completion(c: Completion) -> Run<(Json, &'static str)> {
    Ok(match c {
        Completion::Err { code, message } => (json!(format!("{code}: {message}")), "error"),
        Completion::Ok(v) => match v {
            HostValue::Undefined => (Json::Null, "undefined"),
            HostValue::Null => (Json::Null, "value"),
            HostValue::Bool(b) => (json!(b), "value"),
            HostValue::String(s) => (json!(s), "value"),
            HostValue::Number(n) if n.is_finite() => (json!(n), "value"),
            HostValue::Number(_) => return Err(shape_error("expected a finite number")),
            HostValue::Bytes(b) => (json!(b.as_ref()), "bytes"),
            HostValue::Buffer(h) => (json!(h.0), "buffer"),
            HostValue::Plan(v, s) => (
                exact_js_value::to_json(&v, &s).map_err(shape_error)?,
                "value",
            ),
        },
    })
}
fn snapshots() -> Refusal {
    Refusal::new(
        "SnapshotUnavailable",
        "open a fresh realm and evaluate its compiled module",
    )
}
#[derive(Debug)]
pub enum Snapshot {}
impl Realm {
    fn live(&mut self) -> Run<&mut ffi::Engine> {
        self.engine
            .as_mut()
            .ok_or_else(|| Refusal::new("Retired", "start a fresh realm").into())
    }
    fn begin(&mut self, fuel: u64) -> Run<()> {
        if !self.loaded && self.engine.is_some() {
            return Err(Refusal::new("Module", "load a module first").into());
        }
        self.live()?.begin(fuel);
        if fuel == 0 {
            return Err(Failure::Limit(LimitKind::Fuel));
        }
        Ok(())
    }
    fn finish<T>(&mut self, r: Run<T>) -> Run<T> {
        if matches!(r, Err(Failure::Limit(_))) {
            self.spent_before_retirement = self.fuel_spent();
            self.engine = None;
            self.shapes.clear();
            self.requests.clear();
            self.answers.clear();
        }
        r
    }
    fn drain(&mut self, host: &mut dyn Host, posted: &mut Vec<RequestId>) -> Run<()> {
        let mut job = Ok(true);
        loop {
            let from = posted.len();
            self.live()?.posts(host, posted)?;
            self.requests.extend(&posted[from..]);
            if !job? {
                break;
            }
            job = self.live()?.job();
        }
        let raw = self.live()?.dispatch(json!(["answers"]))?;
        let answers: Vec<(u64, bool, String)> =
            serde_json::from_str(&raw).map_err(|e| shape_error(e.to_string()))?;
        for (id, success, text) in answers {
            let id = CallId(id);
            let shape = self
                .shapes
                .remove(&id)
                .ok_or_else(|| shape_error("unexpected settled call"))?;
            let result = if success {
                exact_js_value::from_json_text(&text, &shape).map_err(shape_error)
            } else {
                Err(Failure::Thrown(text))
            };
            self.answers.insert(id, result);
        }
        Ok(())
    }
    fn dispatch(&mut self, msg: Json) -> Run<()> {
        let code = self.live()?.dispatch(msg)?;
        if code.is_empty() {
            Ok(())
        } else {
            Err(Refusal::new(&code, "check the module export or handle").into())
        }
    }
    fn turn(
        &mut self,
        host: &mut dyn Host,
        fuel: u64,
        action: impl FnOnce(&mut Self) -> Run<()>,
    ) -> TurnOutcome {
        let mut out = TurnOutcome::default();
        let result = (|| {
            self.begin(fuel)?;
            action(self)?;
            self.drain(host, &mut out.posted)?;
            out.settled = std::mem::take(&mut self.answers).into_iter().collect();
            Ok(())
        })();
        out.failed = self.finish(result).err();
        out
    }
}
impl JsRealm for Realm {
    type VerifiedBytecode = Module;
    type Snapshot = Snapshot;
    fn new(limits: Limits, inputs: SessionInputs) -> Self {
        Self {
            engine: ffi::Engine::new(limits.heap_bytes, STACK).ok(),
            inputs,
            limits,
            loaded: false,
            next_call: 0,
            requests: BTreeSet::new(),
            shapes: BTreeMap::new(),
            answers: BTreeMap::new(),
            spent_before_retirement: 0,
        }
    }
    fn verify_bytecode(bytes: &[u8]) -> Result<Module, Refusal> {
        let src = std::str::from_utf8(bytes)
            .map_err(|_| Refusal::new("Source", "supply a UTF-8 module"))?;
        exact_js_syntax::analyze(src, exact_js_syntax::Mode::Module, &Default::default()).map_err(
            |errors| {
                let first = &errors[0];
                Refusal::new(
                    first.code,
                    format!(
                        "{} at {}..{}",
                        first.message, first.start_offset, first.end_offset
                    ),
                )
            },
        )?;
        ffi::Engine::compile_module(bytes)
    }
    fn load(&mut self, code: Module) -> Run<()> {
        if self.loaded {
            return Err(Refusal::new("AlreadyLoaded", "use a fresh realm").into());
        }
        let mut engine = self.engine.take().ok_or(Failure::Limit(LimitKind::Heap))?;
        engine.begin(self.limits.call_fuel);
        let result = engine.load(&code, &self.inputs);
        if result.is_ok() {
            self.loaded = true;
            self.engine = Some(engine);
        } else {
            self.spent_before_retirement = engine.spent();
            drop(engine);
            if !matches!(result, Err(Failure::Limit(_))) {
                self.engine = ffi::Engine::new(self.limits.heap_bytes, STACK).ok();
            }
        }
        result
    }
    fn start_call(
        &mut self,
        export: &str,
        args: &[Value],
        shapes: &[Shape],
        answer: &Shape,
        host: &mut dyn Host,
    ) -> CallOutcome {
        let result = (|| {
            if args.len() != shapes.len() {
                return Err(Refusal::new("Arguments", "supply one shape per argument").into());
            }
            let args = args
                .iter()
                .zip(shapes)
                .map(|(v, s)| exact_js_value::to_json(v, s))
                .collect::<Result<Vec<_>, _>>()
                .map_err(shape_error)?;
            self.begin(self.limits.call_fuel)?;
            let id = CallId(self.next_call + 1);
            if id.0 > 9_007_199_254_740_991 {
                return Err(Refusal::new("CallId", "open a fresh realm").into());
            }
            let result = self.dispatch(json!(["start", id.0, export, args]));
            if result.is_ok() {
                self.next_call = id.0;
                self.shapes.insert(id, answer.clone());
            }
            // Posts issued before a throw or interrupt still reach the host.
            if matches!(result, Err(Failure::Limit(_))) {
                self.live()?.posts(host, &mut vec![])?;
            } else {
                self.drain(host, &mut vec![])?;
            }
            result?;
            Ok(if let Some(result) = self.answers.remove(&id) {
                CallOutcome::Settled(result)
            } else {
                CallOutcome::Pending(id)
            })
        })();
        self.finish(result)
            .unwrap_or_else(|e| CallOutcome::Settled(Err(e)))
    }
    fn deliver(
        &mut self,
        generation: Generation,
        id: RequestId,
        c: Completion,
        host: &mut dyn Host,
    ) -> TurnOutcome {
        if generation != self.generation() || !self.requests.contains(&id) || self.is_retired() {
            return TurnOutcome {
                failed: Some(
                    Refusal::new(
                        "StaleCompletion",
                        "use a pending request in its live generation",
                    )
                    .into(),
                ),
                ..Default::default()
            };
        }
        self.turn(host, self.limits.call_fuel, |r| {
            let (value, tag) = completion(c)?;
            r.dispatch(json!(["deliver", id.0, value, tag]))?;
            r.requests.remove(&id);
            Ok(())
        })
    }
    fn step_task(&mut self, host: &mut dyn Host) -> TurnOutcome {
        self.turn(host, self.limits.task_fuel, |_| Ok(()))
    }
    fn share_buffer(&mut self, b: HostBuffer) -> Run<BufferHandle> {
        self.begin(self.limits.call_fuel)?;
        let r = self
            .live()?
            .dispatch(json!(["buffer", 0, b.as_ref()]))
            .and_then(|s| {
                s.parse()
                    .map(BufferHandle)
                    .map_err(|_| shape_error("invalid buffer handle"))
            });
        self.finish(r)
    }
    fn detach(&mut self, b: BufferHandle) -> Run<()> {
        self.begin(self.limits.call_fuel)?;
        let r = self.dispatch(json!(["detach", b.0]));
        self.finish(r)
    }
    fn snapshot(&self) -> Result<Snapshot, Refusal> {
        Err(snapshots())
    }
    fn fork(_: &Snapshot) -> Result<Self, Refusal> {
        Err(snapshots())
    }
    fn encode_snapshot(s: &Snapshot) -> EncodedSnapshot {
        match *s {}
    }
    fn restore_in_session(
        &self,
        _: &EncodedSnapshot,
        _: Limits,
        _: Option<SessionInputs>,
    ) -> Result<Self, Refusal> {
        Err(snapshots())
    }
    fn from_checkpoint(_: &EncodedSnapshot, _: Limits) -> Result<Self, Refusal> {
        Err(snapshots())
    }
    fn from_launch_snapshot(
        _: &EncodedSnapshot,
        _: Limits,
        _: SessionInputs,
    ) -> Result<Self, Refusal> {
        Err(snapshots())
    }
    fn charged_bytes(&self) -> usize {
        self.engine.as_ref().map_or(0, ffi::Engine::charge)
    }
    fn generation(&self) -> Generation {
        Generation(if self.is_retired() { 2 } else { 1 })
    }
    fn is_retired(&self) -> bool {
        self.engine.is_none()
    }
    fn fuel_spent(&self) -> u64 {
        self.engine
            .as_ref()
            .map_or(self.spent_before_retirement, ffi::Engine::spent)
    }
}

#[cfg(test)]
mod cost {
    use super::*;
    struct Door(Vec<RequestId>);
    impl Host for Door {
        fn post(&mut self, id: RequestId, _: u32, _: Vec<HostArg>) {
            self.0.push(id)
        }
    }
    // One empty probe at each turn boundary, plus the promise reactions
    // caused by this reply. Other pending calls require no queue probes.
    fn probes(n: usize, body: &str) -> (usize, usize) {
        let start = std::time::Instant::now();
        let mut realm = Realm::new(Default::default(), Default::default());
        realm
            .load(Realm::verify_bytecode(body.as_bytes()).unwrap())
            .unwrap();
        let mut host = Door(vec![]);
        let mut ids = vec![];
        for _ in 0..n {
            let CallOutcome::Pending(id) =
                realm.start_call("main", &[], &[], &Shape::Number, &mut host)
            else {
                panic!("pending call")
            };
            ids.push(id);
        }
        assert_eq!(host.0.len(), n);
        let start_probes = realm.engine.as_ref().unwrap().1;
        for (id, call) in host.0.clone().into_iter().zip(ids).rev() {
            let turn = realm.deliver(
                realm.generation(),
                id,
                Completion::Ok(HostValue::Number(4.)),
                &mut host,
            );
            assert_eq!(turn.settled, [(call, Ok(Value::Number(4.)))]);
        }
        let delivery = realm.engine.as_ref().unwrap().1 - start_probes;
        eprintln!(
            "{n} calls: {start_probes} start probes, {delivery} delivery probes, {:?}",
            start.elapsed()
        );
        (start_probes, delivery)
    }
    #[test]
    fn seeded_job_bound() {
        for n in [8, 64] {
            let within = |(start, delivery)| start <= n && delivery <= 2 * n;
            assert!(within(probes(
                n,
                "export function main(){return hostCall(1)}"
            )));
            assert!(!within(probes(
                n,
                "export function main(){return hostCall(1).then(x=>x)}"
            )));
        }
    }
}
