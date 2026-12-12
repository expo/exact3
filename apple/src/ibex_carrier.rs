//! Opt-in runtime-only `ibex3` app carrier for Apple sessions (`LLP 1208` S1, P9, P12).
//!
//! Links zero compiler / Oxc crates and holds all VM state strictly inside the session-owned
//! handle returned by [`exact_ibex_carrier_create`].

use exact_engine_api::Reply;
use exact_js_api::EngineConfig;
pub use exact_js_ibex::IbexAppCarrier;
use std::ffi::c_void;
use std::slice;

/// Drain pending app-source calls from `session`, execute each through `carrier`, and deliver its
/// reply back into `session`. Returns `true` if at least one call reply was delivered.
pub fn pump_session_calls<E: exact_engine_api::Engine + exact_engine_api::Calls>(
    session: &mut crate::SessionState<E>,
    carrier: &mut AppleIbexCarrier,
) -> bool {
    let Ok(loaded) = session.engine() else {
        return false;
    };
    let mut delivered = false;
    for _ in 0..64 {
        let calls = loaded.engine.take_calls();
        if calls.is_empty() {
            break;
        }
        for call in calls {
            let reply = carrier.call(&call.source, &call.args);
            let _ = loaded.engine.deliver(&call.capability, reply);
            delivered = true;
        }
    }
    delivered
}

type Respond = unsafe extern "C" fn(*mut c_void, *const u8, usize);
pub type Service =
    unsafe extern "C" fn(*const u8, usize, *const u8, usize, *mut c_void, Respond) -> bool;

struct BundledService {
    handler: Service,
    memory: String,
}

impl exact_js_ibex::TurnHost for BundledService {
    fn wait_budget(&self) -> std::time::Duration {
        std::time::Duration::from_secs(120)
    }

    fn request(&mut self, op: &str, text: &str) -> Result<String, String> {
        match op {
            "session.read" => return Ok(self.memory.clone()),
            "session.replace" => {
                if text.len() > 64 * 1024 {
                    return Err(
                        "Session data exceeds 64 KiB. Store larger records in the app database."
                            .into(),
                    );
                }
                self.memory = text.to_owned();
                return Ok(String::new());
            }
            _ => {}
        }
        unsafe extern "C" fn respond(context: *mut c_void, bytes: *const u8, len: usize) {
            let reply = &mut *context.cast::<Option<String>>();
            if len == 0 {
                *reply = Some(String::new());
            } else if !bytes.is_null() {
                *reply = std::str::from_utf8(slice::from_raw_parts(bytes, len))
                    .ok()
                    .map(str::to_owned);
            }
        }
        let mut reply: Option<String> = None;
        // Swift copies its reply before returning and never retains the stack slot.
        let accepted = unsafe {
            (self.handler)(
                op.as_ptr(),
                op.len(),
                text.as_ptr(),
                text.len(),
                std::ptr::addr_of_mut!(reply).cast(),
                respond,
            )
        };
        let value =
            reply.ok_or("The app service did not return UTF-8. Check its reply encoder.")?;
        if accepted {
            Ok(value)
        } else {
            Err(value)
        }
    }
}

/// # Safety
/// Install once on an exclusive bundled carrier. The callback enforces app grants, lives
/// for the carrier lifetime and calls respond synchronously with a valid UTF-8 buffer.
/// Neither the buffers nor the context may escape the callback.
#[no_mangle]
pub unsafe extern "C" fn exact_ibex_carrier_bind_service(
    raw: *mut c_void,
    service: Service,
) -> bool {
    let Some(holder) = raw.cast::<AppleIbexCarrier>().as_mut() else {
        return false;
    };
    if holder.service.is_some() {
        return false;
    }
    let Some(carrier) = holder.carrier.take() else {
        return false;
    };
    holder.carrier = Some(carrier.with_turn_host());
    holder.service = Some(std::rc::Rc::new(std::cell::RefCell::new(BundledService {
        handler: service,
        memory: String::new(),
    })));
    true
}

/// Session-owned Apple carrier wrapping [`IbexAppCarrier`] with borrowed FFI reply buffers.
pub struct AppleIbexCarrier {
    carrier: Option<IbexAppCarrier>,
    service: Option<std::rc::Rc<std::cell::RefCell<BundledService>>>,
    reply: Vec<u8>,
    error: String,
}

impl AppleIbexCarrier {
    /// Open a precompiled `.ibc` carrier for `plan_bytes` and `ibc_bytes`.
    pub fn open(
        plan_bytes: &[u8],
        ibc_bytes: Vec<u8>,
        config: EngineConfig,
    ) -> Result<Self, String> {
        let carrier = IbexAppCarrier::from_bytes(plan_bytes, ibc_bytes, config)?;
        Ok(Self {
            carrier: Some(carrier),
            service: None,
            reply: Vec::new(),
            error: String::new(),
        })
    }

    /// Execute one app call and return its [`Reply`].
    pub fn call(&mut self, source: &str, args_bytes: &[u8]) -> Reply {
        match self.carrier.as_mut() {
            Some(carrier) => match &self.service {
                None => carrier.call_reply(source, args_bytes),
                Some(service) => Reply::Called(
                    carrier
                        .invoke_bytes_with_host(source, args_bytes, service.clone())
                        .map(|(bytes, _)| bytes)
                        .map_err(|fault| fault.to_call_failure(source)),
                ),
            },
            None => Reply::Called(Err(exact_engine_api::CallFailure {
                kind: exact_engine_api::CallFailureKind::Unavailable,
                message: self.error.clone(),
            })),
        }
    }

    pub fn carrier(&self) -> Option<&IbexAppCarrier> {
        self.carrier.as_ref()
    }
}

/// # Safety
/// `plan` is readable for `plan_len` and `ibc` is readable for `ibc_len`. Release once via
/// [`exact_ibex_carrier_free`].
#[no_mangle]
pub unsafe extern "C" fn exact_ibex_carrier_create(
    plan: *const u8,
    plan_len: usize,
    ibc: *const u8,
    ibc_len: usize,
) -> *mut c_void {
    let result = if plan.is_null() || plan_len == 0 || ibc.is_null() || ibc_len == 0 {
        Err("plan and .ibc bytecode must be non-empty".into())
    } else {
        let plan_bytes = slice::from_raw_parts(plan, plan_len);
        let ibc_bytes = slice::from_raw_parts(ibc, ibc_len).to_vec();
        AppleIbexCarrier::open(plan_bytes, ibc_bytes, EngineConfig::default())
    };
    Box::into_raw(Box::new(result.unwrap_or_else(|error| AppleIbexCarrier {
        carrier: None,
        service: None,
        reply: Vec::new(),
        error,
    })))
    .cast()
}

/// # Safety
/// `raw` is live and exclusive; `source`, `args`, `out_ptr`, and `out_len` are valid for the call.
#[no_mangle]
pub unsafe extern "C" fn exact_ibex_carrier_call(
    raw: *mut c_void,
    source: *const u8,
    source_len: usize,
    args: *const u8,
    args_len: usize,
    out_ptr: *mut *const u8,
    out_len: *mut usize,
) -> bool {
    let holder = &mut *raw.cast::<AppleIbexCarrier>();
    holder.reply.clear();
    let Ok(name) = std::str::from_utf8(slice::from_raw_parts(source, source_len)) else {
        holder.error = "source name must be valid UTF-8".into();
        return false;
    };
    let arg_bytes = if args.is_null() {
        &[]
    } else {
        slice::from_raw_parts(args, args_len)
    };
    match holder.call(name, arg_bytes) {
        Reply::Called(Ok(bytes)) => {
            holder.reply = bytes;
            holder.error.clear();
            *out_ptr = holder.reply.as_ptr();
            *out_len = holder.reply.len();
            true
        }
        Reply::Called(Err(failure)) => {
            holder.error = failure.message;
            *out_ptr = std::ptr::null();
            *out_len = 0;
            false
        }
        _ => false,
    }
}

/// # Safety
/// `raw` is live and exclusive; `len` is writable.
#[no_mangle]
pub unsafe extern "C" fn exact_ibex_carrier_error(raw: *mut c_void, len: *mut usize) -> *const u8 {
    let holder = &*raw.cast::<AppleIbexCarrier>();
    *len = holder.error.len();
    holder.error.as_ptr()
}

/// # Safety
/// `raw` is null or an unfreed handle returned by [`exact_ibex_carrier_create`].
#[no_mangle]
pub unsafe extern "C" fn exact_ibex_carrier_free(raw: *mut c_void) {
    if !raw.is_null() {
        drop(Box::from_raw(raw.cast::<AppleIbexCarrier>()));
    }
}

/// # Safety
/// `session` is a live exclusive `Session` (or `#[repr(C)]` wrapper with `Session<CoreEngine>`
/// first) and `carrier` is a live exclusive handle returned by [`exact_ibex_carrier_create`].
#[no_mangle]
pub unsafe extern "C" fn exact_ibex_carrier_pump_session(
    session: *mut c_void,
    carrier: *mut c_void,
) -> bool {
    if session.is_null() || carrier.is_null() {
        return false;
    }
    pump_session_calls(
        &mut *session.cast::<crate::Session>(),
        &mut *carrier.cast::<AppleIbexCarrier>(),
    )
}

struct Job {
    call: exact_engine_api::Call<<crate::Interim as exact_engine_api::Engine>::Capability>,
    reply: Option<Reply>,
}

/// # Safety
/// The caller owns the session exclusively. The callback must only enqueue the owned job,
/// without reentering the session. Consume each job once with exact_ibex_finish.
#[no_mangle]
pub unsafe extern "C" fn exact_ibex_drain(
    session: *mut c_void,
    context: *mut c_void,
    enqueue: unsafe extern "C" fn(*mut c_void, *mut c_void),
) {
    use exact_engine_api::Calls;
    let Some(session) = session.cast::<crate::Session>().as_mut() else {
        return;
    };
    let Ok(loaded) = session.engine() else { return };
    fn transferable<T: Send>() {}
    transferable::<Job>();
    for call in loaded.engine.take_calls() {
        let job = Box::new(Job { call, reply: None });
        enqueue(context, Box::into_raw(job).cast());
    }
}

/// # Safety
/// Both handles must be live and exclusively held on the carrier queue.
#[no_mangle]
pub unsafe extern "C" fn exact_ibex_run(job: *mut c_void, carrier: *mut c_void) {
    let job = &mut *job.cast::<Job>();
    let carrier = &mut *carrier.cast::<AppleIbexCarrier>();
    job.reply = Some(carrier.call(&job.call.source, &job.call.args));
}

/// # Safety
/// Consume an exclusively owned job on its original session or pass null to discard it.
#[no_mangle]
pub unsafe extern "C" fn exact_ibex_finish(job: *mut c_void, session: *mut c_void) {
    use exact_engine_api::Engine;
    let job = Box::from_raw(job.cast::<Job>());
    if let (Some(session), Some(reply)) = (session.cast::<crate::Session>().as_mut(), job.reply) {
        if let Ok(loaded) = session.engine() {
            let _ = loaded.engine.deliver(&job.call.capability, reply);
        }
    }
}
