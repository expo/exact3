//! Single-layer v1 stateless native JavaScript runtime over QuickJS-NG `-O3`
//! (W3 interim / CI backend behind `exact_js_api::JsEngine`; LLP 1198 D3, D5).
//!
//! Enforces:
//! - Fresh per-call execution context (`JS_NewContextRaw` over a retained `JSRuntime`)
//!   initialized from immutable serialized `.qjsb` bytecode with frozen shared intrinsic
//!   prototypes and extensible `globalThis` (so `zod` 4, `effect`, and strict `Error`
//!   subclasses run cleanly while cross-call state is impossible).
//! - Unforgeable native `JSMallocFunctions` memory limit covering both JS objects and
//!   `ArrayBuffer` backing stores (never string-matching OOM or `JS_IsNull` heuristics).
//! - Watchdog thread interrupt for runaway loops with immediate VM retirement (`0` retained
//!   dead VMs after OOM or timeout).
//! - Session-owned `exact_data::crypto::AgentStream` (`"typescript"` label) tracking
//!   randomness draws per call.

mod alloc;
mod codec;
mod host;

use crate::alloc::{ExactAlloc, EXACT_MALLOC_FUNCS};
use crate::codec::{js_to_rust_string, js_to_value, value_to_js};
use crate::host::{install_host_hooks, CallHostState, SessionCrypto};
use exact_js_api::{
    BytecodeFormat, CallOutcome, CallSignature, CompiledModule, EngineConfig, JsEngine,
    RuntimeFault,
};
pub use exact_js_prelude::check_forbidden_globals;
use exact_js_prelude::V1_PRELUDE_JS;
use exact_plan::Value;
use rquickjs_sys::{
    self as qjs, c_int, c_void, JSContext, JSModuleDef, JSRuntime, JSValue, JS_FALSE, JS_TRUE,
    JS_UNDEFINED,
};
use std::ffi::CString;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Condvar, Mutex,
};
use std::time::Duration;

struct LiveRuntime {
    rt: *mut JSRuntime,
    alloc: Box<ExactAlloc>,
    interrupted: Box<AtomicBool>,
    prelude_bc: Vec<u8>,
}

impl Drop for LiveRuntime {
    fn drop(&mut self) {
        unsafe { qjs::JS_FreeRuntime(self.rt) };
    }
}

unsafe extern "C" fn interrupt_cb(_rt: *mut JSRuntime, opaque: *mut c_void) -> c_int {
    let flag = &*(opaque as *const AtomicBool);
    c_int::from(flag.load(Ordering::Acquire))
}

struct FlagPtr(*const AtomicBool);
unsafe impl Send for FlagPtr {}

struct Watchdog {
    done: Arc<(Mutex<bool>, Condvar)>,
    timed_out: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Watchdog {
    fn start(flag: &AtomicBool, timeout_ms: u64) -> Self {
        let done = Arc::new((Mutex::new(false), Condvar::new()));
        let timed_out = Arc::new(AtomicBool::new(false));
        let handle = if timeout_ms == 0 {
            None
        } else {
            let done_c = Arc::clone(&done);
            let timed_out_c = Arc::clone(&timed_out);
            let target = FlagPtr(flag as *const AtomicBool);
            Some(std::thread::spawn(move || {
                let target = target;
                let (lock, cv) = &*done_c;
                let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                if *guard {
                    return;
                }
                let (guard, res) = cv
                    .wait_timeout(guard, Duration::from_millis(timeout_ms))
                    .unwrap_or_else(|e| e.into_inner());
                if !*guard && res.timed_out() {
                    timed_out_c.store(true, Ordering::Release);
                    unsafe { (*target.0).store(true, Ordering::Release) };
                }
            }))
        };
        Self {
            done,
            timed_out,
            handle,
        }
    }

    fn finish(mut self) -> bool {
        let (lock, cv) = &*self.done;
        *lock.lock().unwrap_or_else(|e| e.into_inner()) = true;
        cv.notify_one();
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
        self.timed_out.load(Ordering::Acquire)
    }
}

impl Drop for Watchdog {
    fn drop(&mut self) {
        let (lock, cv) = &*self.done;
        *lock.lock().unwrap_or_else(|e| e.into_inner()) = true;
        cv.notify_one();
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn compile_bytecode(name: &str, src: &str, eval_flags: c_int) -> Result<Vec<u8>, RuntimeFault> {
    let filename = CString::new(name).map_err(|_| RuntimeFault::InvalidBytecode {
        detail: "module name contains NUL".into(),
    })?;
    let source = CString::new(src).map_err(|_| RuntimeFault::InvalidBytecode {
        detail: "source contains NUL byte".into(),
    })?;
    unsafe {
        let rt = qjs::JS_NewRuntime();
        if rt.is_null() {
            return Err(RuntimeFault::RuntimeError {
                detail: "failed to allocate QuickJS compiler runtime".into(),
            });
        }
        let ctx = qjs::JS_NewContext(rt);
        if ctx.is_null() {
            qjs::JS_FreeRuntime(rt);
            return Err(RuntimeFault::RuntimeError {
                detail: "failed to allocate QuickJS compiler context".into(),
            });
        }
        let obj = qjs::JS_Eval(
            ctx,
            source.as_ptr(),
            src.len() as qjs::size_t,
            filename.as_ptr(),
            eval_flags | (qjs::JS_EVAL_FLAG_COMPILE_ONLY as c_int),
        );
        if qjs::JS_IsException(obj) {
            let exc = qjs::JS_GetException(ctx);
            let msg = js_to_rust_string(ctx, exc).unwrap_or_else(|_| "compile error".into());
            qjs::JS_FreeValue(ctx, exc);
            qjs::JS_FreeContext(ctx);
            qjs::JS_FreeRuntime(rt);
            return Err(RuntimeFault::InvalidBytecode { detail: msg });
        }
        let mut bc_len: qjs::size_t = 0;
        let bc_ptr =
            qjs::JS_WriteObject(ctx, &mut bc_len, obj, qjs::JS_WRITE_OBJ_BYTECODE as c_int);
        qjs::JS_FreeValue(ctx, obj);
        if bc_ptr.is_null() {
            qjs::JS_FreeContext(ctx);
            qjs::JS_FreeRuntime(rt);
            return Err(RuntimeFault::InvalidBytecode {
                detail: "failed to serialize bytecode".into(),
            });
        }
        let bytes = std::slice::from_raw_parts(bc_ptr, bc_len as usize).to_vec();
        qjs::js_free(ctx, bc_ptr as *mut c_void);
        qjs::JS_FreeContext(ctx);
        qjs::JS_FreeRuntime(rt);
        Ok(bytes)
    }
}

/// QuickJS-NG `-O3` native JS engine implementing `exact_js_api::JsEngine`.
pub struct QjsEngine {
    config: EngineConfig,
    live: Option<LiveRuntime>,
    crypto: SessionCrypto,
    prior_fault: Option<String>,
}

// `QjsEngine` owns its `JSRuntime` exclusively; all calls require `&mut self`,
// matching exact3's single session-owned module thread discipline (LLP 1172.005 E8).
unsafe impl Send for QjsEngine {}

impl QjsEngine {
    pub fn new(config: EngineConfig) -> Result<Self, RuntimeFault> {
        let prelude_bc = compile_bytecode(
            "exact_prelude.js",
            V1_PRELUDE_JS,
            qjs::JS_EVAL_TYPE_GLOBAL as c_int,
        )?;
        let mut alloc = ExactAlloc::new(config.memory_limit_bytes);
        let mut interrupted = Box::new(AtomicBool::new(false));
        let rt = unsafe {
            let rt = qjs::JS_NewRuntime2(
                &EXACT_MALLOC_FUNCS,
                (&mut *alloc as *mut ExactAlloc) as *mut c_void,
            );
            if rt.is_null() {
                return Err(RuntimeFault::RuntimeError {
                    detail: "failed to create QuickJS-NG runtime".into(),
                });
            }
            if config.max_stack_bytes > 0 {
                qjs::JS_SetMaxStackSize(rt, config.max_stack_bytes as qjs::size_t);
            }
            qjs::JS_SetInterruptHandler(
                rt,
                Some(interrupt_cb),
                (&mut *interrupted as *mut AtomicBool) as *mut c_void,
            );
            rt
        };
        let crypto = SessionCrypto::new(config.agent_seed);
        Ok(Self {
            config,
            live: Some(LiveRuntime {
                rt,
                alloc,
                interrupted,
                prelude_bc,
            }),
            crypto,
            prior_fault: None,
        })
    }

    /// Live allocator-accounted bytes currently held by this runtime (`0` when retired).
    pub fn memory_used_bytes(&self) -> usize {
        self.live.as_ref().map_or(0, |l| l.alloc.used)
    }

    fn retire(&mut self, fault: &RuntimeFault) {
        self.live = None;
        self.prior_fault = Some(fault.to_string());
    }

    /// Execute `export_name(arrayBuffer)` with a borrowed Rust slice that is deterministically
    /// detached before `after_export` runs and before returning (LLP 1198 D3 buffer contract).
    pub fn call_with_detached_buffer(
        &mut self,
        module: &CompiledModule,
        export_name: &str,
        after_export: Option<&str>,
        payload: &[u8],
    ) -> Result<Value, RuntimeFault> {
        if module.format != BytecodeFormat::QuickJsNg {
            return Err(RuntimeFault::InvalidBytecode {
                detail: "expected QuickJsNg bytecode".into(),
            });
        }
        let export_c = CString::new(export_name).map_err(|_| RuntimeFault::UnknownExport {
            name: export_name.into(),
        })?;
        let after_c = after_export
            .map(|s| CString::new(s).map_err(|_| RuntimeFault::UnknownExport { name: s.into() }))
            .transpose()?;

        let config = self.config.clone();
        let Some(live) = self.live.as_mut() else {
            return Err(self.retired_fault());
        };
        let mut host_state = CallHostState {
            crypto: &mut self.crypto,
            entropy_draws: 0,
            console_lines: Vec::new(),
        };

        live.interrupted.store(false, Ordering::Release);
        let watchdog = Watchdog::start(&live.interrupted, config.runaway_timeout_ms);
        let call_res = unsafe {
            qjs::JS_UpdateStackTop(live.rt);
            let ctx = create_call_context(live, &config, &mut host_state)?;
            let outcome = (|| -> Result<Value, RuntimeFault> {
                let ns = instantiate_module(live, ctx, &config, &module.bytes)?;
                let fn_val = qjs::JS_GetPropertyStr(ctx, ns, export_c.as_ptr());
                if !qjs::JS_IsFunction(ctx, fn_val) {
                    qjs::JS_FreeValue(ctx, fn_val);
                    qjs::JS_FreeValue(ctx, ns);
                    return Err(RuntimeFault::UnknownExport {
                        name: export_name.into(),
                    });
                }
                let mut js_buf = qjs::JS_NewArrayBuffer(
                    ctx,
                    payload.as_ptr() as *mut u8,
                    payload.len() as qjs::size_t,
                    0,
                    None,
                    std::ptr::null_mut(),
                    false,
                );
                if qjs::JS_IsException(js_buf) {
                    qjs::JS_FreeValue(ctx, fn_val);
                    qjs::JS_FreeValue(ctx, ns);
                    return Err(classify_fault(live, ctx, &config));
                }
                let mut res = qjs::JS_Call(ctx, fn_val, JS_UNDEFINED, 1, &mut js_buf);
                // Unconditionally detach borrowed buffer before any probe or return.
                qjs::JS_DetachArrayBuffer(ctx, js_buf);
                qjs::JS_FreeValue(ctx, js_buf);
                qjs::JS_FreeValue(ctx, fn_val);

                if let Some(after_c) = &after_c {
                    if !qjs::JS_IsException(res) {
                        qjs::JS_FreeValue(ctx, res);
                        let probe = qjs::JS_GetPropertyStr(ctx, ns, after_c.as_ptr());
                        if !qjs::JS_IsFunction(ctx, probe) {
                            qjs::JS_FreeValue(ctx, probe);
                            qjs::JS_FreeValue(ctx, ns);
                            return Err(RuntimeFault::UnknownExport {
                                name: after_export.unwrap_or_default().into(),
                            });
                        }
                        res = qjs::JS_Call(ctx, probe, JS_UNDEFINED, 0, std::ptr::null_mut());
                        qjs::JS_FreeValue(ctx, probe);
                    }
                }
                qjs::JS_FreeValue(ctx, ns);
                settle_value(live, ctx, &config, res, None)
            })();
            qjs::JS_FreeContext(ctx);
            outcome
        };
        let timed_out = watchdog.finish();
        self.finalize_fault(call_res, timed_out)
    }

    fn retired_fault(&self) -> RuntimeFault {
        RuntimeFault::EngineRetired {
            prior_fault: self
                .prior_fault
                .clone()
                .unwrap_or_else(|| "engine retired".into()),
        }
    }

    fn finalize_fault<T>(
        &mut self,
        res: Result<T, RuntimeFault>,
        timed_out: bool,
    ) -> Result<T, RuntimeFault> {
        let was_oom = self.live.as_ref().is_some_and(|l| l.alloc.was_oom());
        match res {
            Ok(v) if !was_oom && !timed_out => Ok(v),
            _ if was_oom => {
                let fault = RuntimeFault::MemoryLimitExceeded {
                    limit_bytes: self.config.memory_limit_bytes,
                };
                self.retire(&fault);
                Err(fault)
            }
            _ if timed_out => {
                let fault = RuntimeFault::TurnTimeout {
                    timeout_ms: self.config.runaway_timeout_ms,
                };
                self.retire(&fault);
                Err(fault)
            }
            Err(fault) => {
                if fault.retires_vm() {
                    self.retire(&fault);
                }
                Err(fault)
            }
            Ok(v) => Ok(v),
        }
    }
}

unsafe fn create_call_context(
    live: &LiveRuntime,
    config: &EngineConfig,
    host_state: &mut CallHostState<'_>,
) -> Result<*mut JSContext, RuntimeFault> {
    let ctx = qjs::JS_NewContextRaw(live.rt);
    if ctx.is_null() {
        return Err(if live.alloc.was_oom() {
            RuntimeFault::MemoryLimitExceeded {
                limit_bytes: config.memory_limit_bytes,
            }
        } else {
            RuntimeFault::RuntimeError {
                detail: "failed to create call context".into(),
            }
        });
    }
    let failed = qjs::JS_AddIntrinsicBaseObjects(ctx) != 0
        || qjs::JS_AddIntrinsicDate(ctx) != 0
        || (!config.disable_eval && qjs::JS_AddIntrinsicEval(ctx) != 0)
        || qjs::JS_AddIntrinsicRegExp(ctx) != 0
        || qjs::JS_AddIntrinsicJSON(ctx) != 0
        || qjs::JS_AddIntrinsicProxy(ctx) != 0
        || qjs::JS_AddIntrinsicMapSet(ctx) != 0
        || qjs::JS_AddIntrinsicTypedArrays(ctx) != 0
        || qjs::JS_AddIntrinsicPromise(ctx) != 0
        || qjs::JS_AddIntrinsicWeakRef(ctx) != 0
        || qjs::JS_AddIntrinsicAToB(ctx) != 0
        || qjs::JS_AddIntrinsicDOMException(ctx) != 0;
    if failed {
        qjs::JS_FreeContext(ctx);
        return Err(if live.alloc.was_oom() {
            RuntimeFault::MemoryLimitExceeded {
                limit_bytes: config.memory_limit_bytes,
            }
        } else {
            RuntimeFault::RuntimeError {
                detail: "failed to initialize context intrinsics".into(),
            }
        });
    }
    qjs::JS_SetContextOpaque(ctx, (host_state as *mut CallHostState<'_>) as *mut c_void);
    install_host_hooks(ctx);

    let fn_obj = qjs::JS_ReadObject(
        ctx,
        live.prelude_bc.as_ptr(),
        live.prelude_bc.len() as qjs::size_t,
        qjs::JS_READ_OBJ_BYTECODE as c_int,
    );
    if qjs::JS_IsException(fn_obj) {
        let fault = classify_fault(live, ctx, config);
        qjs::JS_FreeContext(ctx);
        return Err(fault);
    }
    let init_fn = qjs::JS_EvalFunction(ctx, fn_obj);
    if qjs::JS_IsException(init_fn) {
        let fault = classify_fault(live, ctx, config);
        qjs::JS_FreeContext(ctx);
        return Err(fault);
    }
    let mut freeze = if config.freeze_intrinsics {
        JS_TRUE
    } else {
        JS_FALSE
    };
    let done = qjs::JS_Call(ctx, init_fn, JS_UNDEFINED, 1, &mut freeze);
    qjs::JS_FreeValue(ctx, init_fn);
    if qjs::JS_IsException(done) {
        let fault = classify_fault(live, ctx, config);
        qjs::JS_FreeContext(ctx);
        return Err(fault);
    }
    qjs::JS_FreeValue(ctx, done);
    Ok(ctx)
}

unsafe fn drain_microtasks(
    live: &LiveRuntime,
    ctx: *mut JSContext,
    config: &EngineConfig,
) -> Result<(), RuntimeFault> {
    let mut pctx: *mut JSContext = std::ptr::null_mut();
    loop {
        if live.alloc.was_oom() {
            return Err(RuntimeFault::MemoryLimitExceeded {
                limit_bytes: config.memory_limit_bytes,
            });
        }
        if live.interrupted.load(Ordering::Acquire) {
            return Err(RuntimeFault::TurnTimeout {
                timeout_ms: config.runaway_timeout_ms,
            });
        }
        let rc = qjs::JS_ExecutePendingJob(live.rt, &mut pctx);
        if rc == 0 {
            return Ok(());
        }
        if rc < 0 {
            let err_ctx = if pctx.is_null() { ctx } else { pctx };
            return Err(classify_fault(live, err_ctx, config));
        }
    }
}

unsafe fn instantiate_module(
    live: &LiveRuntime,
    ctx: *mut JSContext,
    config: &EngineConfig,
    bc: &[u8],
) -> Result<JSValue, RuntimeFault> {
    let mod_val = qjs::JS_ReadObject(
        ctx,
        bc.as_ptr(),
        bc.len() as qjs::size_t,
        qjs::JS_READ_OBJ_BYTECODE as c_int,
    );
    if qjs::JS_IsException(mod_val) {
        return Err(classify_fault(live, ctx, config));
    }
    if qjs::JS_VALUE_GET_TAG(mod_val) != qjs::JS_TAG_MODULE {
        qjs::JS_FreeValue(ctx, mod_val);
        return Err(RuntimeFault::InvalidBytecode {
            detail: "bytecode is not an ES module".into(),
        });
    }
    let m = qjs::JS_VALUE_GET_PTR(mod_val) as *mut JSModuleDef;
    if qjs::JS_ResolveModule(ctx, mod_val) < 0 {
        qjs::JS_FreeValue(ctx, mod_val);
        return Err(classify_fault(live, ctx, config));
    }
    let eval_res = qjs::JS_EvalFunction(ctx, mod_val);
    if qjs::JS_IsException(eval_res) {
        return Err(classify_fault(live, ctx, config));
    }
    if let Err(e) = drain_microtasks(live, ctx, config) {
        qjs::JS_FreeValue(ctx, eval_res);
        return Err(e);
    }
    if qjs::JS_IsPromise(eval_res) {
        let state = qjs::JS_PromiseState(ctx, eval_res);
        if state == qjs::JSPromiseStateEnum_JS_PROMISE_REJECTED {
            let rej = qjs::JS_PromiseResult(ctx, eval_res);
            qjs::JS_PromiseMarkAsHandled(ctx, eval_res);
            qjs::JS_FreeValue(ctx, eval_res);
            qjs::JS_Throw(ctx, rej);
            return Err(classify_fault(live, ctx, config));
        }
        if state == qjs::JSPromiseStateEnum_JS_PROMISE_PENDING {
            qjs::JS_FreeValue(ctx, eval_res);
            return Err(RuntimeFault::UnsettledMicrotask {
                detail: "module top-level evaluation remained pending".into(),
            });
        }
    }
    qjs::JS_FreeValue(ctx, eval_res);
    let ns = qjs::JS_GetModuleNamespace(ctx, m);
    if qjs::JS_IsException(ns) {
        return Err(classify_fault(live, ctx, config));
    }
    Ok(ns)
}

unsafe fn settle_value(
    live: &LiveRuntime,
    ctx: *mut JSContext,
    config: &EngineConfig,
    res: JSValue,
    result_shape: Option<&exact_js_value::Shape>,
) -> Result<Value, RuntimeFault> {
    if qjs::JS_IsException(res) {
        return Err(classify_fault(live, ctx, config));
    }
    if let Err(e) = drain_microtasks(live, ctx, config) {
        qjs::JS_FreeValue(ctx, res);
        return Err(e);
    }
    let final_val = if qjs::JS_IsPromise(res) {
        let state = qjs::JS_PromiseState(ctx, res);
        if state == qjs::JSPromiseStateEnum_JS_PROMISE_PENDING {
            qjs::JS_FreeValue(ctx, res);
            return Err(RuntimeFault::UnsettledMicrotask {
                detail: "returned Promise remained pending after microtask drain".into(),
            });
        }
        if state == qjs::JSPromiseStateEnum_JS_PROMISE_REJECTED {
            let rej = qjs::JS_PromiseResult(ctx, res);
            qjs::JS_PromiseMarkAsHandled(ctx, res);
            qjs::JS_FreeValue(ctx, res);
            qjs::JS_Throw(ctx, rej);
            return Err(classify_fault(live, ctx, config));
        }
        let unwrapped = qjs::JS_PromiseResult(ctx, res);
        qjs::JS_FreeValue(ctx, res);
        unwrapped
    } else {
        res
    };
    let decoded = js_to_value(ctx, final_val, result_shape, 0);
    qjs::JS_FreeValue(ctx, final_val);
    if live.alloc.was_oom() {
        return Err(RuntimeFault::MemoryLimitExceeded {
            limit_bytes: config.memory_limit_bytes,
        });
    }
    decoded.map_err(|detail| RuntimeFault::RuntimeError { detail })
}

unsafe fn classify_fault(
    live: &LiveRuntime,
    ctx: *mut JSContext,
    config: &EngineConfig,
) -> RuntimeFault {
    if live.alloc.was_oom() {
        let exc = qjs::JS_GetException(ctx);
        qjs::JS_FreeValue(ctx, exc);
        return RuntimeFault::MemoryLimitExceeded {
            limit_bytes: config.memory_limit_bytes,
        };
    }
    if live.interrupted.load(Ordering::Acquire) {
        let exc = qjs::JS_GetException(ctx);
        qjs::JS_FreeValue(ctx, exc);
        return RuntimeFault::TurnTimeout {
            timeout_ms: config.runaway_timeout_ms,
        };
    }
    let exc = qjs::JS_GetException(ctx);
    // Explicit JS `throw null` is a normal RuntimeError, NEVER misclassified as OOM!
    if qjs::JS_IsNull(exc) {
        qjs::JS_FreeValue(ctx, exc);
        return RuntimeFault::RuntimeError {
            detail: "thrown: null".into(),
        };
    }
    let msg = js_to_rust_string(ctx, exc).unwrap_or_else(|_| "unknown JS exception".into());
    qjs::JS_FreeValue(ctx, exc);
    if live.alloc.was_oom() {
        return RuntimeFault::MemoryLimitExceeded {
            limit_bytes: config.memory_limit_bytes,
        };
    }
    if config.disable_eval
        && (msg.contains("eval is not supported") || msg.contains("'eval' is not defined"))
    {
        return RuntimeFault::ForbiddenGlobal { name: msg };
    }
    RuntimeFault::RuntimeError { detail: msg }
}

impl JsEngine for QjsEngine {
    fn format(&self) -> BytecodeFormat {
        BytecodeFormat::QuickJsNg
    }

    fn config(&self) -> &EngineConfig {
        &self.config
    }

    fn compile_module(
        &self,
        module_name: &str,
        source: &str,
    ) -> Result<CompiledModule, RuntimeFault> {
        check_forbidden_globals(source)?;
        let bytes = compile_bytecode(module_name, source, qjs::JS_EVAL_TYPE_MODULE as c_int)?;
        Ok(CompiledModule {
            name: module_name.into(),
            format: BytecodeFormat::QuickJsNg,
            bytes,
        })
    }

    fn call_stateless(
        &mut self,
        module: &CompiledModule,
        export: &str,
        args: &[Value],
        signature: Option<&CallSignature>,
    ) -> Result<CallOutcome, RuntimeFault> {
        if module.format != BytecodeFormat::QuickJsNg {
            return Err(RuntimeFault::InvalidBytecode {
                detail: "expected QuickJsNg bytecode".into(),
            });
        }
        let export_c = CString::new(export).map_err(|_| RuntimeFault::UnknownExport {
            name: export.into(),
        })?;
        if let Some(sig) = signature {
            if !sig.args.is_empty() && sig.args.len() != args.len() {
                return Err(RuntimeFault::BadArguments {
                    detail: format!("expected {} arguments, got {}", sig.args.len(), args.len()),
                });
            }
        }

        let config = self.config.clone();
        let Some(live) = self.live.as_mut() else {
            return Err(self.retired_fault());
        };
        let mut host_state = CallHostState {
            crypto: &mut self.crypto,
            entropy_draws: 0,
            console_lines: Vec::new(),
        };

        live.interrupted.store(false, Ordering::Release);
        let watchdog = Watchdog::start(&live.interrupted, config.runaway_timeout_ms);
        let call_res = unsafe {
            qjs::JS_UpdateStackTop(live.rt);
            let ctx = create_call_context(live, &config, &mut host_state)?;
            let outcome = (|| -> Result<Value, RuntimeFault> {
                let ns = instantiate_module(live, ctx, &config, &module.bytes)?;
                let fn_val = qjs::JS_GetPropertyStr(ctx, ns, export_c.as_ptr());
                qjs::JS_FreeValue(ctx, ns);
                if qjs::JS_IsException(fn_val) {
                    return Err(classify_fault(live, ctx, &config));
                }
                if !qjs::JS_IsFunction(ctx, fn_val) {
                    qjs::JS_FreeValue(ctx, fn_val);
                    return Err(RuntimeFault::UnknownExport {
                        name: export.into(),
                    });
                }
                let mut js_args = Vec::with_capacity(args.len());
                for (i, arg) in args.iter().enumerate() {
                    let shape = signature.and_then(|s| s.args.get(i));
                    match value_to_js(ctx, arg, shape, 0) {
                        Ok(jv) => js_args.push(jv),
                        Err(detail) => {
                            for prev in js_args {
                                qjs::JS_FreeValue(ctx, prev);
                            }
                            qjs::JS_FreeValue(ctx, fn_val);
                            return Err(RuntimeFault::BadArguments { detail });
                        }
                    }
                }
                let argv = if js_args.is_empty() {
                    std::ptr::null_mut()
                } else {
                    js_args.as_mut_ptr()
                };
                let res = qjs::JS_Call(ctx, fn_val, JS_UNDEFINED, js_args.len() as c_int, argv);
                for jv in js_args {
                    qjs::JS_FreeValue(ctx, jv);
                }
                qjs::JS_FreeValue(ctx, fn_val);
                settle_value(
                    live,
                    ctx,
                    &config,
                    res,
                    signature.and_then(|s| s.result.as_ref()),
                )
            })();
            qjs::JS_FreeContext(ctx);
            outcome
        };
        let timed_out = watchdog.finish();
        let entropy_draws = host_state.entropy_draws;
        let console_lines = host_state.console_lines;
        let value = self.finalize_fault(call_res, timed_out)?;
        Ok(CallOutcome {
            value_bytes: value.to_bytes(),
            entropy_draws,
            console_lines,
            engine_crossings: 1,
        })
    }

    fn call_stateless_bytes(
        &mut self,
        module: &CompiledModule,
        export: &str,
        args_bytes: &[u8],
        signature: Option<&CallSignature>,
    ) -> Result<CallOutcome, RuntimeFault> {
        let args = exact_js_api::decode_arg_list(args_bytes)?;
        self.call_stateless(module, export, &args, signature)
    }

    fn is_retired(&self) -> bool {
        self.live.is_none()
    }

    fn live_vm_count(&self) -> usize {
        usize::from(self.live.is_some())
    }
}
