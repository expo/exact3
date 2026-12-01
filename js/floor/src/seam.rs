//! The host seam: what `js/vm`'s `Host` gives a program, on the floor's
//! heap. A synchronous host operation answers in place; an asynchronous
//! one posts a request and answers a promise that a later delivery
//! settles. Arguments cross as `js/vm` sends them (numbers, booleans,
//! `null` and `undefined`, text, buffers' bytes, and arrays and plain
//! records as plan values with the shape their contents give); results
//! come back by their declared shape, `unit` and `none` as `null`.
use crate::heap::*;
use crate::value::*;
use exact_js_vm_api::{Completion, HostArg, HostValue, RequestId, Shape, Value};

type Run<T> = Result<T, V>;

/// The floor's pending records hold a host's requests by their ids; the
/// engine interface keeps its own records there under these tags, so the
/// collector, a fork and an image carry them with the requests.
pub const TAGS: u64 = 0xf << 60;
/// A pending call's promise, by its call id.
pub const CALL: u64 = 1 << 60;
/// A thrown value kept for its handle until the next turn.
pub const THROWN: u64 = 2 << 60;
/// A buffer the host shared, by its handle.
pub const BUFFER: u64 = 3 << 60;

impl Vm {
    /// A value as a host argument.
    pub unsafe fn host_arg(&mut self, v: V) -> Run<HostArg> {
        if is_num(v) {
            return Ok(HostArg::Number(to_f64(v)));
        }
        if v >> 48 == T_BOOL >> 48 {
            return Ok(HostArg::Bool(v == TRUE));
        }
        if v == NULL {
            return Ok(HostArg::Null);
        }
        if v == UNDEF {
            return Ok(HostArg::Undefined);
        }
        if is_str(v) && kind_of(ptr(v)) == K_STR {
            self.visit(*ptr(v).add(1))?;
            if crate::wtf8::has_surrogate(self.bytes(v)) {
                return Err(self.leaves_out("a host string with a lone surrogate is left out"));
            }
            return Ok(HostArg::String(
                String::from_utf8_lossy(self.bytes(v)).into_owned(),
            ));
        }
        if is_obj(v) && self.is_buffer(v) {
            let (p, n) = self.buffer_bytes(v).unwrap();
            self.visit(n as u64)?;
            let bytes: std::sync::Arc<[u8]> = std::slice::from_raw_parts(p, n).into();
            return Ok(HostArg::Bytes(bytes));
        }
        if is_kind(v, K_ARR) || is_kind(v, K_OBJ) {
            let (value, shape) = self.plan_arg(v, 0)?;
            return Ok(HostArg::Plan(value, shape));
        }
        Err(self.type_error("a host argument of a kind the seam does not carry"))
    }
    unsafe fn plan_arg(&mut self, v: V, depth: u32) -> Run<(Value, Shape)> {
        if depth > 64 {
            return Err(self.type_error("a host argument nested too deep"));
        }
        self.visit(1)?;
        if is_num(v) && to_f64(v).is_finite() {
            return Ok((Value::Number(to_f64(v)), Shape::Number));
        }
        if v >> 48 == T_BOOL >> 48 {
            return Ok((Value::Bool(v == TRUE), Shape::Bool));
        }
        if v == NULL || v == UNDEF {
            return Ok((Value::Unit, Shape::Unit));
        }
        if is_str(v) && kind_of(ptr(v)) == K_STR {
            self.visit(*ptr(v).add(1))?;
            if crate::wtf8::has_surrogate(self.bytes(v)) {
                return Err(self.leaves_out("a host string with a lone surrogate is left out"));
            }
            let text = String::from_utf8_lossy(self.bytes(v)).into_owned();
            return Ok((Value::from(text.as_str()), Shape::String));
        }
        if is_kind(v, K_ARR) {
            let mut items = vec![];
            let mut elem: Option<Shape> = None;
            for i in 0..self.array_len(v) {
                let x = match self.array_get(v, i) {
                    HOLE => UNDEF,
                    x => x,
                };
                let (x, s) = self.plan_arg(x, depth + 1)?;
                if elem.as_ref().is_some_and(|e| *e != s) {
                    return Err(self.type_error("a host argument's list of mixed shapes"));
                }
                elem = Some(s);
                items.push(x);
            }
            return Ok((
                Value::list(items),
                Shape::List(Box::new(elem.unwrap_or(Shape::Unit))),
            ));
        }
        if is_kind(v, K_OBJ) && !self.is_proxy(v) {
            let mut values = vec![];
            let mut fields = vec![];
            for (k, attrs) in self.charged_keys(*ptr(v) as u32)? {
                let key = self.atom_values[k as usize];
                if attrs & A_HIDDEN != 0 || !(is_str(key) && kind_of(ptr(key)) == K_STR) {
                    continue;
                }
                let name = String::from_utf8_lossy(self.bytes(key)).into_owned();
                if name.starts_with('\0') {
                    continue;
                }
                let (slot, attrs, _) = self.own(v, k).unwrap();
                if attrs & A_ACCESSOR != 0 {
                    return Err(self.leaves_out("a host argument with an accessor is left out"));
                }
                let (x, s) = self.plan_arg(*slot, depth + 1)?;
                fields.push((name, s));
                values.push(x);
            }
            return Ok((Value::record(values), Shape::Record(fields)));
        }
        Err(self.type_error("a host argument of a kind the seam does not carry"))
    }
    /// A host's answer as a value.
    pub unsafe fn host_value(&mut self, h: HostValue) -> Run<V> {
        Ok(match h {
            HostValue::Undefined => UNDEF,
            HostValue::Null => NULL,
            HostValue::Bool(b) => boolean(b),
            HostValue::Number(n) => num(n),
            HostValue::String(s) => {
                self.make_room(4 + s.len() / 8)?;
                self.new_string(s.as_bytes())
            }
            HostValue::Bytes(b) => {
                let buffer = self.new_buffer(b.len())?;
                let (p, _) = self.buffer_bytes(buffer).unwrap();
                self.visit(b.len() as u64)?;
                std::ptr::copy_nonoverlapping(b.as_ptr(), p, b.len());
                buffer
            }
            HostValue::Buffer(h) => {
                match self.pending.iter().find(|p| p.0 == BUFFER | h.0 as u64) {
                    Some(&(_, b)) => b,
                    None => return Err(self.type_error("an unknown host buffer")),
                }
            }
            HostValue::Plan(v, s) => self.import(&v, &s)?,
        })
    }
    unsafe fn import(&mut self, v: &Value, s: &Shape) -> Run<V> {
        self.visit(1)?;
        Ok(match (v, s) {
            (Value::Number(n), Shape::Number) => num(*n),
            (Value::Bool(b), Shape::Bool) => boolean(*b),
            (_, Shape::String) if v.as_str().is_some() => {
                let t = v.as_str().unwrap().to_owned();
                self.make_room(4 + t.len() / 8)?;
                self.new_string(t.as_bytes())
            }
            (Value::Unit, Shape::Unit) | (Value::Option(None), Shape::Option(_)) => NULL,
            (Value::Option(Some(x)), Shape::Option(inner)) => self.import(x, inner)?,
            (Value::List(items), Shape::List(inner)) => {
                let at = self.scratch.len();
                for x in items.iter() {
                    let x = self.import(x, inner);
                    match x {
                        Ok(x) => self.scratch.push(x),
                        Err(e) => {
                            self.scratch.truncate(at);
                            return Err(e);
                        }
                    }
                }
                let made = self.make_room(16 + items.len());
                let list = self.scratch[at..].to_vec();
                self.scratch.truncate(at);
                made?;
                self.array_from(&list)
            }
            (Value::Record(items), Shape::Record(fields)) if items.len() == fields.len() => {
                let at = self.scratch.len();
                self.make_room(16 + 2 * fields.len())?;
                let o = self.plain();
                self.scratch.push(o);
                for (x, (name, shape)) in items.iter().zip(fields) {
                    let x = match self.import(x, shape) {
                        Ok(x) => x,
                        Err(e) => {
                            self.scratch.truncate(at);
                            return Err(e);
                        }
                    };
                    self.scratch.push(x);
                    let room = self.make_room(16);
                    let x = self.scratch.pop().unwrap();
                    if let Err(e) = room {
                        self.scratch.truncate(at);
                        return Err(e);
                    }
                    let a = self.atom(name.as_bytes());
                    self.define(self.scratch[at], a, 0, x);
                }
                let o = self.scratch[at];
                self.scratch.truncate(at);
                o
            }
            _ => return Err(self.type_error("a host value that does not have its shape")),
        })
    }
    /// Settles the promise of request `id` with the host's completion and
    /// runs the microtasks it queued.
    pub unsafe fn deliver(
        &mut self,
        id: RequestId,
        completion: Completion,
    ) -> Result<(), (Status, String)> {
        let Some(at) = self
            .pending
            .iter()
            .position(|p| p.0 == id.0 && id.0 & TAGS == 0)
        else {
            return Err((Status::Thrown, "an unknown request".into()));
        };
        let (_, promise) = self.pending.remove(at);
        self.status = Status::Running;
        self.scratch.push(promise);
        let (value, reject) = match completion {
            Completion::Ok(h) => (self.host_value(h), false),
            Completion::Err { code, message } => {
                let text = format!("{code}: {message}");
                let made = self.make_room(4 + text.len() / 8);
                (made.map(|_| self.new_string(text.as_bytes())), true)
            }
        };
        let promise = self.scratch.pop().unwrap();
        let out = match value {
            Ok(v) if reject => self.settle(promise, 2, v),
            Ok(v) => self.resolve_promise(promise, v),
            Err(e) => self.settle(promise, 2, e),
        };
        let out = out.and_then(|_| self.drain());
        match (out, self.status) {
            (_, Status::LeftOut) => Err((Status::LeftOut, self.left_out.clone())),
            (Ok(()), _) => Ok(()),
            (Err(e), Status::Running | Status::Thrown) => {
                self.status = Status::Thrown;
                self.thrown = e;
                Err((Status::Thrown, self.describe_thrown(e)))
            }
            (Err(_), s) => Err((s, String::new())),
        }
    }
}

/// `HostCall` (asynchronous: a promise) and `CallBuiltin` (synchronous) of
/// host operation `op` on the `count` registers from `span`.
pub unsafe fn host_call(vm: &mut Vm, posted: bool, op: u32, span: usize, count: usize) -> Run<V> {
    let Some(host) = vm.host else {
        return Err(vm.leaves_out("a host operation with no host is left out"));
    };
    let mut args = Vec::with_capacity(count);
    for i in 0..count {
        let v = *vm.regs.add(span + i);
        args.push(vm.host_arg(v)?);
    }
    vm.charge(1)?;
    // SAFETY: the host was given for the run in progress and outlives it.
    let host = &mut *host;
    if !posted {
        return match host.call_sync(op, args) {
            Ok(h) => vm.host_value(h),
            Err(text) => Err(vm.type_error(&text)),
        };
    }
    vm.make_room(64)?;
    let promise = vm.new_promise();
    let id = vm.next_request;
    vm.next_request += 1;
    vm.pending.push((id, promise));
    host.post(RequestId(id), op, args);
    Ok(promise)
}

impl Vm {
    /// Runs an export with a host: the host serves the run's host
    /// operations and is forgotten when the run ends.
    pub unsafe fn run_export_with(
        &mut self,
        name: &str,
        args: &[V],
        host: &mut dyn exact_js_vm_api::Host,
    ) -> Result<V, (Status, String)> {
        // SAFETY: the pointer is dropped before `host`'s borrow ends.
        self.host = Some(std::mem::transmute::<
            *mut dyn exact_js_vm_api::Host,
            *mut (dyn exact_js_vm_api::Host + 'static),
        >(host));
        let out = self.run_export(name, args);
        self.host = None;
        out
    }
    /// Delivers a completion with a host for the turn it runs.
    pub unsafe fn deliver_with(
        &mut self,
        id: RequestId,
        completion: Completion,
        host: &mut dyn exact_js_vm_api::Host,
    ) -> Result<(), (Status, String)> {
        // SAFETY: as in `run_export_with`.
        self.host = Some(std::mem::transmute::<
            *mut dyn exact_js_vm_api::Host,
            *mut (dyn exact_js_vm_api::Host + 'static),
        >(host));
        self.fp = self.frames;
        self.regs = self.stack;
        self.nested.clear();
        self.refused = false;
        self.step_from = false;
        self.step_owed = false;
        self.work_carry = 0;
        self.runner = self.fast;
        self.block_fuel = self.block_fuel_configured;
        let out = self.deliver(id, completion);
        self.host = None;
        out
    }
}
