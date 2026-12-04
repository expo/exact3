//! Thin Hermes v1 stateless native JavaScript engine implementing
//! `exact_js_api::JsEngine` (LLP 1198 D3, D5).
//!
//! Enforces every v1 containment and isolation invariant:
//! - Fresh isolated `HermesRuntime` per stateless call initialized from precompiled
//!   `.hbc` bytecode (`prelude.hbc` + `module.hbc`) with `InitHeapSize` clamped to
//!   `min(max_heap, 4 MiB)`, frozen shared intrinsic prototypes, extensible `globalThis`,
//!   and `HermesInternal` hidden from user JS.
//! - Unforgeable native `JSOutOfMemoryError` covering BOTH JS heap objects AND
//!   cumulative external/carrier `ArrayBuffer` backing stores via
//!   `js/hermes-sys/patches/external-memory-cap.patch` (never spoofable via `throw`).
//! - Watchdog thread calling `asyncTriggerTimeout()` with immediate engine retirement
//!   (`live_vm_count() == 0`).
//! - ES2023+ compliance via `hermesc -Xes6-block-scoping` + `js/prelude` shims.
//! - Session-owned `exact_data::crypto::AgentStream` (`"typescript"` label).

mod host;
mod lower;
mod watchdog;
mod wire;

#[cfg(test)]
mod tests;

use crate::host::{CallHostState, SessionCrypto};
pub use crate::lower::BundleInput;
use crate::lower::{compile_script_to_hbc, missing_export_range, validate_hbc, CompilerOutput};
use crate::watchdog::Watchdog;
use crate::wire::{decode_value, encode_args};
use exact_hermes_sys::{
    exact_hermes_call_export, exact_hermes_call_with_detached_buffer, exact_hermes_create,
    exact_hermes_destroy, exact_hermes_eval_hbc, exact_hermes_push_carrier_buffers,
    exact_hermes_run_prelude, ExactBytesOut, ExactHermesRt, EXACT_HERMES_BAD_REPLY,
    EXACT_HERMES_JS_ERROR, EXACT_HERMES_OK, EXACT_HERMES_OOM, EXACT_HERMES_TIMEOUT,
    EXACT_HERMES_UNKNOWN_EXPORT, EXACT_HERMES_UNKNOWN_POST_EXPORT, EXACT_HERMES_UNSETTLED_PROMISE,
};
use exact_js_api::{
    BytecodeFormat, CallOutcome, CallSignature, CompiledModule, EngineConfig, JsEngine,
    RuntimeFault,
};
pub use exact_js_prelude::check_forbidden_globals;
use exact_js_prelude::V1_PRELUDE_JS;
use exact_plan::Value;
use std::cell::Cell;
use std::ffi::{c_char, CStr, CString};
use std::ops::Range;

struct ScopedRt<'a>(*mut ExactHermesRt, &'a Cell<usize>);

impl<'a> ScopedRt<'a> {
    fn new(
        config: &EngineConfig,
        host: &'a mut CallHostState<'_>,
        detach: bool,
        shapes: &[u8],
        live_vms: &'a Cell<usize>,
    ) -> Result<Self, RuntimeFault> {
        let mut err_buf = [0 as c_char; 512];
        let rt = unsafe {
            exact_hermes_create(
                config.memory_limit_bytes,
                config.disable_eval,
                detach,
                host.callbacks(),
                shapes.as_ptr(),
                shapes.len(),
                err_buf.as_mut_ptr(),
                err_buf.len(),
            )
        };
        if rt.is_null() {
            return Err(RuntimeFault::RuntimeError {
                detail: c_err_string(&err_buf),
            });
        }
        live_vms.set(live_vms.get() + 1);
        Ok(Self(rt, live_vms))
    }
}

impl Drop for ScopedRt<'_> {
    fn drop(&mut self) {
        if unsafe { exact_hermes_destroy(self.0) } {
            self.1.set(self.1.get() - 1);
        }
    }
}

fn c_err_string(buf: &[c_char]) -> String {
    unsafe { CStr::from_ptr(buf.as_ptr()) }
        .to_string_lossy()
        .into_owned()
}

fn reply_fault(detail: String) -> RuntimeFault {
    let mut escaped = String::with_capacity(detail.len());
    for character in detail.chars() {
        if character.is_control() {
            escaped.extend(character.escape_debug());
        } else {
            escaped.push(character);
        }
    }
    RuntimeFault::RuntimeError { detail: escaped }
}

#[cfg(debug_assertions)]
type DiagnosticSink = Box<dyn Fn(&str, &str) + Send>;

/// Thin Hermes v1 stateless JS engine implementing `exact_js_api::JsEngine`.
pub struct HermesEngine {
    config: EngineConfig,
    prelude_hbc: Vec<u8>,
    #[cfg(feature = "seam-bench")]
    benchmark_named_wire: bool,
    crypto: SessionCrypto,
    retired: Option<String>,
    watchdog: Watchdog,
    #[cfg(debug_assertions)]
    watchdog_starts: Cell<usize>,
    live_vms: Cell<usize>,
    #[cfg(debug_assertions)]
    record_diagnostics: Option<DiagnosticSink>,
}

impl HermesEngine {
    pub fn new(config: EngineConfig) -> Result<Self, RuntimeFault> {
        Self::new_with_output(config, &|command| command.output())
    }

    /// Build the immutable prelude using the caller's compiler command runner.
    pub fn new_with_output(
        config: EngineConfig,
        output: &CompilerOutput<'_>,
    ) -> Result<Self, RuntimeFault> {
        let prelude_hbc = compile_script_to_hbc("exact:v1-prelude.js", V1_PRELUDE_JS, output)?;
        #[cfg(debug_assertions)]
        let watchdog_starts = Cell::new(0);
        let watchdog = Watchdog::new(
            config.runaway_timeout_ms,
            #[cfg(debug_assertions)]
            &watchdog_starts,
        )?;
        Ok(Self {
            crypto: SessionCrypto::new(config.agent_seed),
            config,
            prelude_hbc,
            retired: None,
            #[cfg(feature = "seam-bench")]
            benchmark_named_wire: false,
            watchdog,
            #[cfg(debug_assertions)]
            watchdog_starts,
            live_vms: Cell::new(0),
            #[cfg(debug_assertions)]
            record_diagnostics: None,
        })
    }

    /// Receive bridge warnings with the export name after a successful call.
    #[cfg(debug_assertions)]
    pub fn record_diagnostics(&mut self, sink: impl Fn(&str, &str) + Send + 'static) {
        self.record_diagnostics = Some(Box::new(sink));
    }

    #[cfg(feature = "seam-bench")]
    pub fn use_named_wire_for_benchmark(&mut self) {
        self.benchmark_named_wire = true;
    }

    /// Permit a fresh runtime after retirement. The retired call's runtime has already
    /// been destroyed. The prelude, watchdog and entropy stream belong to the session.
    pub fn replace_retired_runtime(&mut self) -> bool {
        self.retired.take().is_some()
    }

    /// Compile the verified bundle and the byte range reported by its build.
    pub fn compile_bundle(
        &self,
        module_name: &str,
        input: &BundleInput<'_>,
        range: Option<Range<usize>>,
    ) -> Result<CompiledModule, RuntimeFault> {
        self.compile_bundle_with_output(module_name, input, range, &|command| command.output())
    }

    /// Compile the verified bundle using the caller's compiler command runner.
    pub fn compile_bundle_with_output(
        &self,
        module_name: &str,
        input: &BundleInput<'_>,
        range: Option<Range<usize>>,
        output: &CompilerOutput<'_>,
    ) -> Result<CompiledModule, RuntimeFault> {
        let wrapped = input.wrap(range)?;
        let bytes = compile_script_to_hbc(module_name, &wrapped, output)?;
        Ok(CompiledModule {
            name: module_name.to_string(),
            format: BytecodeFormat::Hermes,
            bytes,
        })
    }

    #[cfg(debug_assertions)]
    pub fn watchdog_thread_starts(&self) -> usize {
        self.watchdog_starts.get()
    }

    /// Arming time and time of the native watchdog signal for the last call.
    #[cfg(debug_assertions)]
    pub fn last_watchdog_signal(&self) -> Option<(std::time::Instant, std::time::Instant)> {
        self.watchdog.last_signal
    }

    /// Execute `export` with a borrowed external `ArrayBuffer` that is deterministically
    /// detached before returning, optionally running `post_export` in the same call context
    /// to verify any retained `Uint8Array` view observes `byteLength === 0`.
    pub fn call_with_detached_buffer(
        &mut self,
        module: &CompiledModule,
        export: &str,
        post_export: Option<&str>,
        payload: &[u8],
    ) -> Result<Value, RuntimeFault> {
        self.ensure_ready(module.format, &module.bytes)?;
        let config = self.config.clone();
        let prelude_hbc = &self.prelude_hbc;
        let mut host = CallHostState::new(&mut self.crypto);
        let rt = ScopedRt::new(&config, &mut host, true, &[], &self.live_vms)?;
        let (res, timed_out) = self.watchdog.guard(&rt, config.runaway_timeout_ms, || {
            run_detached_inner(
                &config,
                prelude_hbc,
                rt.0,
                module,
                export,
                post_export,
                payload,
            )
        })?;
        drop(rt);
        drop(host);
        self.finalize_result(res, timed_out)
    }

    /// Exercise carrier-supplied external `ArrayBuffer` allocations against `memory_limit_bytes`
    /// to prove cumulative external-memory containment covers host-imported buffers too.
    pub fn test_carrier_buffer_oom(
        &mut self,
        count: usize,
        chunk_bytes: usize,
    ) -> Result<(), RuntimeFault> {
        if let Some(prior) = &self.retired {
            return Err(RuntimeFault::EngineRetired {
                prior_fault: prior.clone(),
            });
        }
        let config = self.config.clone();
        let mut host = CallHostState::new(&mut self.crypto);
        let rt = ScopedRt::new(&config, &mut host, false, &[], &self.live_vms)?;
        let mut err_buf = [0 as c_char; 512];
        let rc = unsafe {
            exact_hermes_push_carrier_buffers(
                rt.0,
                count,
                chunk_bytes,
                err_buf.as_mut_ptr(),
                err_buf.len(),
            )
        };
        drop(rt);
        drop(host);
        let res = map_status(&config, rc, "", &err_buf).map(|_| ());
        self.finalize_result(res, false)
    }

    fn ensure_ready(&self, format: BytecodeFormat, bytes: &[u8]) -> Result<(), RuntimeFault> {
        if let Some(prior) = &self.retired {
            return Err(RuntimeFault::EngineRetired {
                prior_fault: prior.clone(),
            });
        }
        if format != BytecodeFormat::Hermes {
            return Err(RuntimeFault::InvalidBytecode {
                detail: format!("expected Hermes bytecode, got {format:?}"),
            });
        }
        validate_hbc(bytes)
    }

    fn finalize_result<T>(
        &mut self,
        res: Result<T, RuntimeFault>,
        timed_out: bool,
    ) -> Result<T, RuntimeFault> {
        let res = if timed_out {
            Err(RuntimeFault::TurnTimeout {
                timeout_ms: self.config.runaway_timeout_ms,
            })
        } else {
            res
        };
        if let Err(ref fault) = res {
            if fault.retires_vm() {
                self.retired = Some(fault.to_string());
            }
        }
        res
    }
}

fn run_prelude_and_module(
    config: &EngineConfig,
    prelude_hbc: &[u8],
    rt: *mut ExactHermesRt,
    module: &CompiledModule,
) -> Result<(), RuntimeFault> {
    let mut err_buf = [0 as c_char; 512];
    let rc = unsafe {
        exact_hermes_run_prelude(
            rt,
            prelude_hbc.as_ptr(),
            prelude_hbc.len(),
            config.freeze_intrinsics,
            err_buf.as_mut_ptr(),
            err_buf.len(),
        )
    };
    map_status(config, rc, "prelude", &err_buf)?;

    let url = CString::new(module.name.as_str()).unwrap_or_else(|_| CString::new("mod").unwrap());
    let rc = unsafe {
        exact_hermes_eval_hbc(
            rt,
            module.bytes.as_ptr(),
            module.bytes.len(),
            url.as_ptr(),
            err_buf.as_mut_ptr(),
            err_buf.len(),
        )
    };
    map_status(config, rc, &module.name, &err_buf)
}

fn run_detached_inner(
    config: &EngineConfig,
    prelude_hbc: &[u8],
    rt: *mut ExactHermesRt,
    module: &CompiledModule,
    export: &str,
    post_export: Option<&str>,
    payload: &[u8],
) -> Result<Value, RuntimeFault> {
    run_prelude_and_module(config, prelude_hbc, rt, module)?;
    let mut out = ExactBytesOut::default();
    let mut err_buf = [0 as c_char; 512];
    let (post_ptr, post_len) = match post_export {
        Some(p) => (p.as_ptr(), p.len()),
        None => (std::ptr::null(), 0),
    };
    let rc = unsafe {
        exact_hermes_call_with_detached_buffer(
            rt,
            export.as_ptr(),
            export.len(),
            post_ptr,
            post_len,
            payload.as_ptr(),
            payload.len(),
            &mut out,
            err_buf.as_mut_ptr(),
            err_buf.len(),
        )
    };
    let (rc, export) = match (rc, post_export) {
        (EXACT_HERMES_UNKNOWN_POST_EXPORT, Some(post)) => (EXACT_HERMES_UNKNOWN_EXPORT, post),
        _ => (rc, export),
    };
    if rc == EXACT_HERMES_BAD_REPLY {
        return Err(reply_fault(
            String::from_utf8_lossy(out.as_slice()).into_owned(),
        ));
    }
    map_status(config, rc, export, &err_buf)?;
    decode_value(out.as_slice(), None).map_err(|detail| RuntimeFault::RuntimeError { detail })
}

fn map_status(
    config: &EngineConfig,
    rc: i32,
    export: &str,
    err_buf: &[c_char],
) -> Result<(), RuntimeFault> {
    match rc {
        EXACT_HERMES_OK => Ok(()),
        EXACT_HERMES_OOM => Err(RuntimeFault::MemoryLimitExceeded {
            limit_bytes: config.memory_limit_bytes,
        }),
        EXACT_HERMES_TIMEOUT => Err(RuntimeFault::TurnTimeout {
            timeout_ms: config.runaway_timeout_ms,
        }),
        EXACT_HERMES_UNSETTLED_PROMISE => Err(RuntimeFault::UnsettledMicrotask {
            detail: c_err_string(err_buf),
        }),
        EXACT_HERMES_UNKNOWN_EXPORT => Err(RuntimeFault::UnknownExport {
            name: export.to_string(),
        }),
        EXACT_HERMES_JS_ERROR => Err(RuntimeFault::RuntimeError {
            detail: c_err_string(err_buf),
        }),
        _ => Err(RuntimeFault::RuntimeError {
            detail: c_err_string(err_buf),
        }),
    }
}

impl JsEngine for HermesEngine {
    fn format(&self) -> BytecodeFormat {
        BytecodeFormat::Hermes
    }

    fn config(&self) -> &EngineConfig {
        &self.config
    }

    fn compile_module(
        &self,
        _module_name: &str,
        _source: &str,
    ) -> Result<CompiledModule, RuntimeFault> {
        Err(missing_export_range())
    }

    fn call_stateless(
        &mut self,
        module: &CompiledModule,
        export: &str,
        args: &[Value],
        signature: Option<&CallSignature>,
    ) -> Result<CallOutcome, RuntimeFault> {
        self.call_with_shape_refusal(module, export, args, signature, |detail| {
            Err(reply_fault(detail))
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
        self.retired.is_some()
    }

    fn live_vm_count(&self) -> usize {
        self.live_vms.get()
    }
}

impl HermesEngine {
    /// Read a returned value's shape refusal separately from execution faults.
    pub fn call_with_shape_refusal(
        &mut self,
        module: &CompiledModule,
        export: &str,
        args: &[Value],
        signature: Option<&CallSignature>,
        refuse_shape: impl FnOnce(String) -> Result<Vec<u8>, RuntimeFault>,
    ) -> Result<CallOutcome, RuntimeFault> {
        self.ensure_ready(module.format, &module.bytes)?;
        let ret_shape = signature.and_then(|s| s.result.as_ref());
        let wire_signature = signature;
        #[cfg(feature = "seam-bench")]
        let wire_signature = wire_signature.filter(|_| !self.benchmark_named_wire);
        let shapes = wire_signature
            .map_or_else(|| Ok(Vec::new()), wire::encode_signature)
            .map_err(|detail| RuntimeFault::BadArguments { detail })?;
        let reply_tags = wire_signature
            .and_then(|signature| signature.result.as_ref())
            .filter(|_| shapes.is_empty())
            .map(wire::reply_tags)
            .transpose()
            .map_err(|detail| RuntimeFault::BadArguments { detail })?;
        let args_wire = encode_args(args, signature.map(|s| s.args.as_slice()))
            .map_err(|detail| RuntimeFault::BadArguments { detail })?;

        let config = self.config.clone();
        let prelude_hbc = &self.prelude_hbc;
        let mut host = CallHostState::new(&mut self.crypto);
        #[cfg(debug_assertions)]
        {
            host.diagnostic = self.record_diagnostics.as_ref().map(|_| String::new());
        }
        let rt = ScopedRt::new(&config, &mut host, false, &shapes, &self.live_vms)?;
        let (call_res, timed_out) = self.watchdog.guard(&rt, config.runaway_timeout_ms, || {
            run_prelude_and_module(&config, prelude_hbc, rt.0, module)?;
            let mut out = ExactBytesOut::default();
            let mut err_buf = [0 as c_char; 512];
            let rc = unsafe {
                exact_hermes_call_export(
                    rt.0,
                    export.as_ptr(),
                    export.len(),
                    args_wire.as_ptr(),
                    args_wire.len(),
                    reply_tags
                        .as_ref()
                        .map_or(std::ptr::null(), |tags| tags.as_ptr()),
                    &mut out,
                    err_buf.as_mut_ptr(),
                    err_buf.len(),
                )
            };
            if rc == EXACT_HERMES_BAD_REPLY {
                return Ok(Err(String::from_utf8_lossy(out.as_slice()).into_owned()));
            }
            map_status(&config, rc, export, &err_buf)?;
            Ok(decode_value(out.as_slice(), ret_shape).map(|value| value.to_bytes()))
        })?;
        drop(rt);
        let entropy_draws = host.entropy_draws;
        let console_lines = host.console_lines;
        #[cfg(debug_assertions)]
        let diagnostic = host.diagnostic.filter(|message| !message.is_empty());
        let reply = self.finalize_result(call_res, timed_out)?;
        let value_bytes = self.finalize_result(reply.or_else(refuse_shape), false)?;
        #[cfg(debug_assertions)]
        if let (Some(sink), Some(message)) = (&self.record_diagnostics, diagnostic) {
            sink(export, &message);
        }
        Ok(CallOutcome {
            value_bytes,
            entropy_draws,
            console_lines,
            engine_crossings: 1,
        })
    }
}
