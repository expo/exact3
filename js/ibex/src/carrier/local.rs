//! An app-owned invocation keeps its Promise roots in a private realm across
//! provider completions. The session owner only runs JavaScript while starting
//! or completing a call. Dropping the call releases its realm and pending work.

use super::{IbexAppCarrier, IbexEngine, Reply, RuntimeFault};
use crate::{
    decode_plan_bytes_args_to_vm, encode_js_reply_to_plan_bytes, exc_facts, exc_fault, is_callable,
    turn_host, unwrap_promise, CallHostState, JsValue, PumpStop, ReplyDecodeErr, TurnHost,
};
use exact_js_value::{from_json_text, to_json, PlanShapes, Shape};
use exact_plan::{Plan, Value};
use ibex_vm::object::get_prop_result;
use ibex_vm::{Vm, VmError};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

/// A call to one of this plan's declared operations. Arguments and successful
/// replies use the same plan value wire format as a Contract send.
#[derive(Debug)]
pub struct LocalRequest {
    pub id: u64,
    pub package: String,
    pub operation: String,
    pub args: Vec<u8>,
}

#[derive(Default)]
struct Host {
    allowed: BTreeMap<String, (Option<Shape>, Shape)>,
    pending: BTreeMap<u64, Shape>,
    requests: Vec<LocalRequest>,
    next: u64,
    response: Option<String>,
}

impl Host {
    fn new(plan: &Plan) -> Result<Self, String> {
        let mut host = Host::default();
        let mut shapes = PlanShapes::new(plan);
        for row in &plan.modules {
            let package = plan.str(row.package);
            let operation = plan.str(row.declared);
            if !package.starts_with("local/") || !row.send || operation.contains('.') {
                continue;
            }
            let src = plan.source(row.source);
            let params = src.params;
            let options = match params.len {
                0 => None,
                1 => Some(shapes.shape(plan.source_params[params.start as usize].ty)?),
                _ => {
                    return Err(format!(
                        "{package}.{operation} must take one options object"
                    ))
                }
            };
            host.allowed.insert(
                format!("{package}#{operation}"),
                (options, shapes.shape(src.ty)?),
            );
        }
        Ok(host)
    }
}

impl TurnHost for Host {
    fn request(&mut self, op: &str, text: &str) -> Result<String, String> {
        if op == "poll" {
            return Ok(self.response.take().unwrap_or_default());
        }
        let (options, result) = self
            .allowed
            .get(op)
            .ok_or_else(|| format!("undeclared operation {op}"))?;
        let (package, operation) = op.split_once('#').ok_or("invalid local operation")?;
        let args = match options {
            Some(shape) => vec![from_json_text(text, shape)?],
            None if text == "{}" => Vec::new(),
            None => return Err(format!("{op} takes no arguments")),
        };
        self.next += 1;
        let id = self.next;
        self.pending.insert(id, result.clone());
        self.requests.push(LocalRequest {
            id,
            package: package.into(),
            operation: operation.into(),
            args: Value::list(args).to_bytes(),
        });
        Ok(id.to_string())
    }
}

/// One session-owned app call. Drain the requests and check for a reply after
/// starting it and after each completion. A pending call needs no polling.
pub struct LocalCall {
    running: Option<Box<Invocation>>,
    reply: Option<Reply>,
}

struct Invocation {
    engine: IbexEngine,
    host: Rc<RefCell<Host>>,
    source: String,
    result: Option<Shape>,
    exports: usize,
    promise: usize,
}

impl IbexAppCarrier {
    pub fn start_local_call(&self, source: &str, args: &[u8]) -> LocalCall {
        let mut call = match Invocation::start(self, source, args) {
            Ok(invocation) => LocalCall {
                running: Some(Box::new(invocation)),
                reply: None,
            },
            Err(fault) => {
                return LocalCall {
                    running: None,
                    reply: Some(Reply::Called(Err(fault.to_call_failure(source)))),
                }
            }
        };
        call.resume();
        call
    }
}

impl LocalCall {
    pub fn take_reply(&mut self) -> Option<Reply> {
        self.reply.take()
    }

    pub fn take_requests(&mut self) -> Vec<LocalRequest> {
        self.running
            .as_ref()
            .map(|state| std::mem::take(&mut state.host.borrow_mut().requests))
            .unwrap_or_default()
    }

    pub fn complete(&mut self, id: u64, result: Result<Vec<u8>, String>) -> Result<(), String> {
        let state = self.running.as_ref().ok_or("app call is no longer live")?;
        let mut host = state.host.borrow_mut();
        let shape = host
            .pending
            .remove(&id)
            .ok_or("unknown or duplicate provider completion")?;
        let payload = result.and_then(|bytes| {
            let v = Value::from_bytes(&bytes).map_err(|e| e.to_string())?;
            to_json(&v, &shape).map(|j| j.to_string())
        });
        host.response = Some(match payload {
            Ok(json) => format!("{id}:+{json}"),
            Err(msg) => format!("{id}:-{msg}"),
        });
        drop(host);
        self.resume();
        Ok(())
    }

    fn resume(&mut self) {
        let state = self.running.as_mut().unwrap();
        let result = match state.pump() {
            Ok(Some(bytes)) => Ok(bytes),
            Ok(None) => return,
            Err(fault) => Err(fault.to_call_failure(&state.source)),
        };
        self.reply = Some(Reply::Called(result));
        self.running = None;
    }
}

impl Invocation {
    fn start(carrier: &IbexAppCarrier, source: &str, args: &[u8]) -> Result<Self, RuntimeFault> {
        let spec = carrier
            .sources
            .get(source)
            .ok_or_else(|| RuntimeFault::UnknownExport {
                name: source.into(),
            })?;
        crate::wire::validate_plan_args_bytes(args, &carrier.plan, &spec.params)?;
        let mut engine = IbexEngine::new(carrier.engine.config.clone())?.with_turn_host();
        let host = Rc::new(RefCell::new(
            Host::new(&carrier.plan).map_err(|detail| RuntimeFault::BadArguments { detail })?,
        ));
        let _bound = engine.turn_host.as_ref().unwrap().bind(host.clone());
        let prelude = Rc::new(RefCell::new(CallHostState::new(engine.crypto.clone())));
        let (initial, _) = engine.prepare_turn_vm(&carrier.bytecode, prelude)?;
        let vm = engine.pooled_vm.as_mut().unwrap();
        let exports = vm.push_root(initial);
        let params = decode_plan_bytes_args_to_vm(vm, args, Some(&spec.signature.args))?;
        let roots: Vec<_> = params.iter().map(|v| vm.push_root(*v)).collect();
        let atom = vm.roots.atoms.intern(source);
        let live = vm.root_at(exports);
        let callee =
            get_prop_result(vm, live, atom, None).map_err(|e| thrown(vm, e, &engine.config))?;
        if !is_callable(vm, callee) {
            return Err(RuntimeFault::UnknownExport {
                name: source.into(),
            });
        }
        let args: Vec<_> = roots.into_iter().map(|r| vm.root_at(r)).collect();
        let ret = vm
            .call_value(callee, JsValue::UNDEFINED, &args)
            .map_err(|e| thrown(vm, e, &engine.config))?;
        let promise = vm.push_root(ret);
        Ok(Self {
            engine,
            host,
            source: source.into(),
            result: spec.signature.result.clone(),
            exports,
            promise,
        })
    }

    fn pump(&mut self) -> Result<Option<Vec<u8>>, RuntimeFault> {
        let engine = &mut self.engine;
        let _bound = engine.turn_host.as_ref().unwrap().bind(self.host.clone());
        let deadline = engine.deadline();
        let vm = engine.pooled_vm.as_mut().unwrap();
        vm.set_deadline(deadline);
        let (outcome, _) =
            turn_host::pump_turns(vm, self.exports, self.promise, "__exactLocalPump");
        let timed = vm.budget_exhausted();
        let oom = vm.memory_exhausted();
        if timed || oom {
            return Err(exc_fault(&engine.config, String::new(), timed, oom));
        }
        let value = match outcome {
            Ok(value) => value,
            Err(PumpStop::Thrown(e)) => return Err(thrown(vm, e, &engine.config)),
            Err(PumpStop::Vm(VmError::Thrown(_))) => {
                return Err(thrown(vm, vm.roots.pending_exception, &engine.config))
            }
            Err(PumpStop::Vm(err)) => return Err(engine.map_vm_error(err, None)),
        };
        let settled = match unwrap_promise(vm, value, &self.source, &engine.config) {
            Err(RuntimeFault::UnsettledMicrotask { .. })
                if !self.host.borrow().pending.is_empty() =>
            {
                vm.set_deadline(None);
                return Ok(None);
            }
            result => result?,
        };
        encode_js_reply_to_plan_bytes(
            vm,
            settled,
            self.result.as_ref(),
            engine.config.memory_limit_bytes,
            #[cfg(debug_assertions)]
            None,
        )
        .map(Some)
        .map_err(|e| match e {
            ReplyDecodeErr::Shape(detail) => RuntimeFault::RuntimeError { detail },
            ReplyDecodeErr::Fault(fault) => fault,
        })
    }
}

fn thrown(vm: &mut Vm, e: JsValue, config: &crate::EngineConfig) -> RuntimeFault {
    let (message, timed, oom) = exc_facts(vm, e);
    exc_fault(config, message, timed, oom)
}
