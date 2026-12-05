//! Native `ibex3` JavaScript carrier behind [`exact_js_api::JsEngine`] (`LLP 1208` D2–D5).
//!
//! Runtime-only crate (zero compiler / Oxc dependencies — production mobile binaries link
//! ONLY `ibex-vm` + `ibex-seam` + opted-in host crates; P9).
//!
//! Key guarantees:
//! - **Pair C reusable-cage `RealmTemplate` bursts** (D3): compiles/captures one immutable
//!   `RealmTemplate` per verified `.ibc` module with 7 static prelude `HostCap` slots
//!   (`console.{log,info,warn,error}`, `crypto.{getRandomValues,randomUUID,subtle.digest}`),
//!   verifying top-level init never invokes any prelude capability, and resets a pooled `Vm`
//!   shell in place (~33 µs, zero `mmap`) on every stateless call. Modules that invoke host
//!   capabilities during top-level init automatically fall back to fresh `.ibc` evaluation.
//! - **Direct canonical byte frames** (D2): decodes `exact_plan::Value` bytes directly onto
//!   the `ibex3` VM heap and encodes JS replies directly back to `exact_plan::Value` bytes
//!   using ordinary ECMAScript `[[Get]]` (`LLP 1198.001` D2), eliminating intermediate Rust
//!   `exact_plan::Value` trees.
//! - **Containment**: hard `max_heap_bytes` covering BOTH JS heap objects and external
//!   `ArrayBuffer` backing stores, wall-clock deadline preemption (`vm.set_deadline`),
//!   intrinsic lockdown (`freeze_intrinsics`), disabled `eval`/`Function` (`disable_eval`),
//!   deterministic `DetachedBufferScope` (`BufferOwnership::DetachedOnReturn`), and immediate
//!   VM drop on containment fault (`live_vm_count() == 0`).

pub mod actor;
pub mod carrier;
pub use actor::{ActorState, IbexActorRuntime, ScheduledTimer};
pub use carrier::{IbexAppCarrier, IbexCarrierWorker};
mod host;
#[cfg(feature = "intl")]
pub mod intl;
mod wire;

use crate::host::{
    build_prelude_callbacks, install_prelude_globals, make_init_probe_rng, CallHostState,
    SessionCrypto, PRELUDE_CAP_COUNT,
};
use crate::wire::{
    decode_plan_bytes_args_to_vm, encode_js_reply_to_plan_bytes, encode_plan_args_to_vm,
    ReplyDecodeErr,
};
use exact_engine_api::{Call, Reply};
use exact_js_api::{
    BytecodeFormat, CallOutcome, CallSignature, CompiledModule, EngineConfig, JsEngine,
    RuntimeFault, StatelessDispatcher,
};
use exact_js_value::Shape;
use exact_plan::{Plan, Value as PlanValue};
use ibex_bc::verify_module_header;
use ibex_heap::{CellHeader, CellKind, PromiseCell};
use ibex_seam::direct::{BufferOwnership, DetachedBufferScope};
use ibex_value::Value as JsValue;
use ibex_vm::cap_table::CapSlot;
use ibex_vm::host::HostClock;
use ibex_vm::modules_rt::RuntimeProfile;
use ibex_vm::object::get_prop_result;
use ibex_vm::promise::{PROMISE_FULFILLED, PROMISE_PENDING, PROMISE_REJECTED};
use ibex_vm::realm_template::RealmTemplate;
use ibex_vm::{Vm, VmConfig, VmError};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[cfg(debug_assertions)]
type DiagnosticSink = Box<dyn Fn(&str, &str) + Send>;

enum CachedModule {
    Template {
        template: RealmTemplate,
        prelude_slots: Vec<CapSlot>,
    },
    FreshEval,
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h = (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// Validate `.ibc` header and bytecode format before instantiating a VM.
pub fn verify_ibc_bytes(bytes: &[u8]) -> Result<(), RuntimeFault> {
    verify_module_header(bytes).map_err(|e| RuntimeFault::InvalidBytecode {
        detail: format!("invalid ibex3 bytecode: {e}"),
    })?;
    Ok(())
}

fn reply_fault(detail: String) -> RuntimeFault {
    let mut escaped = String::with_capacity(detail.len());
    for ch in detail.chars() {
        if ch.is_control() {
            escaped.extend(ch.escape_debug());
        } else {
            escaped.push(ch);
        }
    }
    RuntimeFault::RuntimeError { detail: escaped }
}

/// Native `ibex3` stateless carrier implementing [`JsEngine`].
pub struct IbexEngine {
    config: EngineConfig,
    crypto: Arc<Mutex<SessionCrypto>>,
    retired: Option<String>,
    pooled_vm: Option<Vm>,
    cached: Option<(u64, usize, CachedModule)>,
    template_resets: u64,
    fresh_fallbacks: u64,
    last_used_template: bool,
    last_fuel_spent: u64,
    last_charged_bytes: usize,
    fixed_now_ms: Option<i64>,
    runtime_profile: RuntimeProfile,
    #[cfg(feature = "intl")]
    intl_provider: Option<crate::intl::IntlProvider>,
    #[cfg(debug_assertions)]
    record_diagnostics: Option<DiagnosticSink>,
}

impl IbexEngine {
    /// Creates a new `ibex3` carrier with `config`.
    pub fn new(config: EngineConfig) -> Result<Self, RuntimeFault> {
        Ok(Self {
            crypto: Arc::new(Mutex::new(SessionCrypto::new(config.agent_seed))),
            config,
            retired: None,
            pooled_vm: None,
            cached: None,
            template_resets: 0,
            fresh_fallbacks: 0,
            last_used_template: false,
            last_fuel_spent: 0,
            last_charged_bytes: 0,
            fixed_now_ms: None,
            runtime_profile: RuntimeProfile::CORE,
            #[cfg(feature = "intl")]
            intl_provider: None,
            #[cfg(debug_assertions)]
            record_diagnostics: None,
        })
    }

    /// Pin a deterministic Unix-epoch host clock (`Date.now()` / `new Date()`) across calls.
    pub fn with_fixed_now_ms(mut self, epoch_ms: i64) -> Self {
        self.fixed_now_ms = Some(epoch_ms);
        self
    }

    /// Update or clear the deterministic Unix-epoch host clock (`None` restores system UTC).
    pub fn set_fixed_now_ms(&mut self, epoch_ms: Option<i64>) {
        self.fixed_now_ms = epoch_ms;
    }

    /// Configure the native `.ibc` runtime profile enforced at module load time
    /// (`manifest.required_profiles ⊆ profile`).
    pub fn with_runtime_profile(mut self, profile: RuntimeProfile) -> Self {
        self.runtime_profile = profile;
        self
    }

    /// Attach an immutable `.postcard` `icu4x` `BufferProvider` catalogue (opt-in `intl` feature).
    #[cfg(feature = "intl")]
    pub fn with_intl_postcard(mut self, postcard_bytes: &[u8]) -> Result<Self, RuntimeFault> {
        self.intl_provider = Some(crate::intl::IntlProvider::from_postcard(postcard_bytes)?);
        self.runtime_profile = self.runtime_profile.with(ibex_bc::PROFILE_INTL);
        Ok(self)
    }

    #[cfg(feature = "intl")]
    pub fn intl_provider(&self) -> Option<&crate::intl::IntlProvider> {
        self.intl_provider.as_ref()
    }

    fn apply_host_env(&self, vm: &mut Vm) {
        vm.set_runtime_profile(self.runtime_profile);
        let clock = match self.fixed_now_ms {
            Some(ms) => HostClock::Fixed(ms),
            None => HostClock::System,
        };
        vm.set_host_clock(clock);
    }

    /// Receive bridge warnings (e.g. undeclared extra record fields) in debug builds.
    #[cfg(debug_assertions)]
    pub fn record_diagnostics(&mut self, sink: impl Fn(&str, &str) + Send + 'static) {
        self.record_diagnostics = Some(Box::new(sink));
    }

    /// Permit a fresh runtime after retirement (dead VM was already dropped on fault).
    pub fn replace_retired_runtime(&mut self) -> bool {
        self.retired.take().is_some()
    }

    /// Number of Pair C calls executed via zero-`mmap` `RealmTemplate` reset.
    pub fn template_resets(&self) -> u64 {
        self.template_resets
    }

    /// Number of calls executed via fresh `.ibc` evaluation fallback.
    pub fn fresh_fallbacks(&self) -> u64 {
        self.fresh_fallbacks
    }

    /// Whether the most recent stateless call used a cached `RealmTemplate` reset.
    pub fn last_used_template(&self) -> bool {
        self.last_used_template
    }

    /// Fuel spent by the most recent call.
    pub fn last_fuel_spent(&self) -> u64 {
        self.last_fuel_spent
    }

    /// Heap + external bytes charged at the end of the most recent call.
    pub fn last_charged_bytes(&self) -> usize {
        self.last_charged_bytes
    }

    fn vm_config(&self) -> VmConfig {
        VmConfig {
            max_heap_bytes: self.config.memory_limit_bytes,
            fuel_budget: u64::MAX,
            lockdown: false,
            allow_eval: !self.config.disable_eval,
            ..VmConfig::default()
        }
    }

    fn deadline(&self) -> Option<Instant> {
        if self.config.runaway_timeout_ms == 0 {
            None
        } else {
            Some(Instant::now() + Duration::from_millis(self.config.runaway_timeout_ms))
        }
    }

    fn ensure_ready(&self, module: &CompiledModule) -> Result<(), RuntimeFault> {
        if let Some(prior) = &self.retired {
            return Err(RuntimeFault::EngineRetired {
                prior_fault: prior.clone(),
            });
        }
        if module.format != BytecodeFormat::Ibex {
            return Err(RuntimeFault::InvalidBytecode {
                detail: format!("expected Ibex bytecode, got {:?}", module.format),
            });
        }
        verify_ibc_bytes(&module.bytes)
    }

    fn map_vm_error(&self, err: VmError, vm: Option<&Vm>) -> RuntimeFault {
        if vm.is_some_and(Vm::timed_out) {
            return RuntimeFault::TurnTimeout {
                timeout_ms: self.config.runaway_timeout_ms,
            };
        }
        match err {
            VmError::OutOfMemory => RuntimeFault::MemoryLimitExceeded {
                limit_bytes: self.config.memory_limit_bytes,
            },
            VmError::BudgetExceeded => RuntimeFault::TurnTimeout {
                timeout_ms: self.config.runaway_timeout_ms,
            },
            VmError::Verify(detail) => RuntimeFault::InvalidBytecode { detail },
            VmError::Thrown(detail) | VmError::Internal(detail) => {
                RuntimeFault::RuntimeError { detail }
            }
        }
    }

    fn finalize_fault(&mut self, fault: RuntimeFault) -> RuntimeFault {
        if fault.retires_vm() {
            self.pooled_vm = None;
            self.retired = Some(fault.to_string());
        }
        fault
    }

    /// Ensure the Pair C template cache is populated for `module`, capturing a reusable
    /// `RealmTemplate` whenever top-level module evaluation does not invoke a prelude cap.
    fn ensure_module_cache(&mut self, module: &CompiledModule) -> Result<(), RuntimeFault> {
        let hash = fnv1a_64(&module.bytes);
        let len = module.bytes.len();
        if let Some((h, l, _)) = &self.cached {
            if *h == hash && *l == len {
                return Ok(());
            }
        }
        let mut init_vm = Vm::new(self.vm_config()).map_err(|e| self.map_vm_error(e, None))?;
        self.apply_host_env(&mut init_vm);
        let init_used_rng = Arc::new(AtomicBool::new(false));
        init_vm.host_env.rng = Some(make_init_probe_rng(init_used_rng.clone()));
        #[allow(unused_mut)]
        let mut prelude_slots =
            install_prelude_globals(&mut init_vm, None).map_err(|e| self.map_vm_error(e, None))?;
        #[cfg(feature = "intl")]
        if self.intl_provider.is_some() {
            let intl_slots = crate::intl::install_intl_globals(&mut init_vm, None)
                .map_err(|e| self.map_vm_error(e, None))?;
            prelude_slots.extend(intl_slots);
        }
        if self.config.freeze_intrinsics {
            init_vm.lockdown_intrinsics();
        }
        init_vm.set_deadline(self.deadline());
        let init_res = init_vm.run_module(module.bytes.clone());
        match init_res {
            Ok(exports_val) => {
                if init_vm.drain_microtasks().is_err() || init_used_rng.load(Ordering::Relaxed) {
                    self.cached = Some((hash, len, CachedModule::FreshEval));
                    return Ok(());
                }
                init_vm.host_env.rng = None;
                init_vm.set_deadline(None);
                match init_vm.capture_realm_template_with_prelude_caps(exports_val, &prelude_slots)
                {
                    Ok(template) => {
                        self.cached = Some((
                            hash,
                            len,
                            CachedModule::Template {
                                template,
                                prelude_slots,
                            },
                        ));
                    }
                    Err(_) => {
                        self.cached = Some((hash, len, CachedModule::FreshEval));
                    }
                }
                Ok(())
            }
            Err(VmError::Thrown(ref msg))
                if msg.contains("RealmTemplate initialization")
                    || msg.contains("prelude HostCap") =>
            {
                // Module called a prelude host cap during top-level init -> fall back cleanly
                // to fresh per-call evaluation so side effects run with live turn callbacks.
                self.cached = Some((hash, len, CachedModule::FreshEval));
                Ok(())
            }
            Err(err) => {
                let fault = self.map_vm_error(err, Some(&init_vm));
                Err(self.finalize_fault(fault))
            }
        }
    }

    /// Prepare a fresh (or Pair C template-reset) `Vm` with bound per-turn prelude callbacks
    /// and return `(&mut Vm, exports_val)`.
    fn prepare_turn_vm(
        &mut self,
        module: &CompiledModule,
        host_state: Rc<RefCell<CallHostState>>,
    ) -> Result<(JsValue, bool), RuntimeFault> {
        self.ensure_module_cache(module)?;
        let use_template = matches!(
            self.cached.as_ref().map(|(_, _, c)| c),
            Some(CachedModule::Template { .. })
        );
        if use_template {
            if self.pooled_vm.is_none() {
                let shell = Vm::new(self.vm_config()).map_err(|e| self.map_vm_error(e, None))?;
                self.pooled_vm = Some(shell);
            }
            let deadline = self.deadline();
            let (template, prelude_slots) = match &self.cached {
                Some((
                    _,
                    _,
                    CachedModule::Template {
                        template,
                        prelude_slots,
                    },
                )) => (template, prelude_slots),
                _ => unreachable!(),
            };
            #[allow(unused_mut)]
            let mut caps =
                build_prelude_callbacks(host_state.clone(), &prelude_slots[..PRELUDE_CAP_COUNT]);
            #[cfg(feature = "intl")]
            if let Some(ref provider) = self.intl_provider {
                if prelude_slots.len() > PRELUDE_CAP_COUNT {
                    caps.extend(crate::intl::build_intl_callbacks(
                        provider,
                        &prelude_slots[PRELUDE_CAP_COUNT..],
                    ));
                }
            }
            let reset_res = self
                .pooled_vm
                .as_mut()
                .unwrap()
                .reset_from_template_with_caps(template, caps);
            let exports = match reset_res {
                Ok(v) => v,
                Err(e) => return Err(self.map_vm_error(e, None)),
            };
            let vm_mut = self.pooled_vm.as_mut().unwrap();
            vm_mut.set_deadline(deadline);
            let clock = match self.fixed_now_ms {
                Some(ms) => HostClock::Fixed(ms),
                None => HostClock::System,
            };
            vm_mut.set_host_clock(clock);
            vm_mut.host_env.rng = Some(host_state.borrow().turn_rng());
            vm_mut.set_runtime_profile(self.runtime_profile);
            self.template_resets += 1;
            self.last_used_template = true;
            return Ok((exports, true));
        }

        // Fresh-evaluation fallback (also handles modules whose top-level invokes host caps).
        let mut vm = Vm::new(self.vm_config()).map_err(|e| self.map_vm_error(e, None))?;
        self.apply_host_env(&mut vm);
        vm.host_env.rng = Some(host_state.borrow().turn_rng());
        let _slots = install_prelude_globals(&mut vm, Some(host_state))
            .map_err(|e| self.map_vm_error(e, None))?;
        #[cfg(feature = "intl")]
        if let Some(ref provider) = self.intl_provider {
            let _ = crate::intl::install_intl_globals(&mut vm, Some(provider))
                .map_err(|e| self.map_vm_error(e, None))?;
        }
        if self.config.freeze_intrinsics {
            vm.lockdown_intrinsics();
        }
        vm.set_deadline(self.deadline());
        let exports = match vm.run_module(module.bytes.clone()) {
            Ok(v) => v,
            Err(e) => {
                let fault = self.map_vm_error(e, Some(&vm));
                return Err(self.finalize_fault(fault));
            }
        };
        if let Err(e) = vm.drain_microtasks() {
            let fault = self.map_vm_error(e, Some(&vm));
            return Err(self.finalize_fault(fault));
        }
        self.pooled_vm = Some(vm);
        self.fresh_fallbacks += 1;
        self.last_used_template = false;
        Ok((exports, false))
    }

    fn classify_exc(&mut self, msg: String, timed_out: bool, oom: bool) -> RuntimeFault {
        let fault = if timed_out {
            RuntimeFault::TurnTimeout {
                timeout_ms: self.config.runaway_timeout_ms,
            }
        } else if oom {
            RuntimeFault::MemoryLimitExceeded {
                limit_bytes: self.config.memory_limit_bytes,
            }
        } else {
            RuntimeFault::RuntimeError { detail: msg }
        };
        self.finalize_fault(fault)
    }

    /// Execute one stateless call with separate handling of declared shape refusals
    /// (matches `HermesEngine::call_with_shape_refusal` for `exact-engine-js-carrier`).
    pub fn call_with_shape_refusal(
        &mut self,
        module: &CompiledModule,
        export: &str,
        args: &[PlanValue],
        signature: Option<&CallSignature>,
        refuse_shape: impl FnOnce(String) -> Result<Vec<u8>, RuntimeFault>,
    ) -> Result<CallOutcome, RuntimeFault> {
        self.exec_rooted(
            module,
            export,
            ArgsInput::Values(args),
            signature,
            refuse_shape,
        )
    }

    /// Execute one stateless call directly from canonical `exact_plan::Value` bytes with
    /// separate handling of declared shape refusals.
    pub fn call_bytes_with_shape_refusal(
        &mut self,
        module: &CompiledModule,
        export: &str,
        args_bytes: &[u8],
        signature: Option<&CallSignature>,
        refuse_shape: impl FnOnce(String) -> Result<Vec<u8>, RuntimeFault>,
    ) -> Result<CallOutcome, RuntimeFault> {
        self.exec_rooted(
            module,
            export,
            ArgsInput::Bytes(args_bytes),
            signature,
            refuse_shape,
        )
    }

    fn exec_rooted(
        &mut self,
        module: &CompiledModule,
        export: &str,
        args_source: ArgsInput<'_>,
        signature: Option<&CallSignature>,
        refuse_shape: impl FnOnce(String) -> Result<Vec<u8>, RuntimeFault>,
    ) -> Result<CallOutcome, RuntimeFault> {
        self.ensure_ready(module)?;
        let host_state = Rc::new(RefCell::new(CallHostState::new(self.crypto.clone())));
        let (exports_initial, used_template) = self.prepare_turn_vm(module, host_state.clone())?;

        let arg_shapes = signature.map(|s| s.args.as_slice());
        let ret_shape = signature.and_then(|s| s.result.as_ref());

        // Root `exports` across argument encoding AND export lookup so moving GC never
        // invalidates `exports` or any encoded argument cell.
        let (r_exp, arg_base, arg_count) = {
            let vm = self.pooled_vm.as_mut().unwrap();
            let r_exp = vm.push_root(exports_initial);
            let encoded = match args_source {
                ArgsInput::Values(vals) => encode_plan_args_to_vm(vm, vals, arg_shapes),
                ArgsInput::Bytes(bytes) => decode_plan_bytes_args_to_vm(vm, bytes, arg_shapes),
            };
            match encoded {
                Ok(js_args) => {
                    let arg_base = vm.roots.handles.len();
                    for a in &js_args {
                        vm.push_root(*a);
                    }
                    (r_exp, arg_base, js_args.len())
                }
                Err(fault) => {
                    vm.pop_roots(r_exp);
                    if !used_template {
                        self.pooled_vm = None;
                    }
                    return Err(self.finalize_fault(fault));
                }
            }
        };

        let call_outcome = {
            let vm = self.pooled_vm.as_mut().unwrap();
            let atom = vm.roots.atoms.intern(export);
            let exports_live = vm.root_at(r_exp);
            let callee = match get_prop_result(vm, exports_live, atom, None) {
                Ok(v) => v,
                Err(exc) => {
                    let msg = vm.format_value(exc);
                    vm.pop_roots(r_exp);
                    let timed = vm.timed_out();
                    let oom = vm.heap.is_poisoned();
                    if !used_template {
                        self.pooled_vm = None;
                    }
                    return Err(self.classify_exc(msg, timed, oom));
                }
            };
            if !is_callable(vm, callee) {
                vm.pop_roots(r_exp);
                if !used_template {
                    self.pooled_vm = None;
                }
                return Err(RuntimeFault::UnknownExport {
                    name: export.to_string(),
                });
            }
            let r_callee = vm.push_root(callee);
            let live_args_post: Vec<JsValue> =
                (0..arg_count).map(|i| vm.root_at(arg_base + i)).collect();
            let callee_live = vm.root_at(r_callee);
            let res = vm.call_value(callee_live, JsValue::UNDEFINED, &live_args_post);
            vm.pop_roots(r_exp);
            res
        };

        let ret_val = match call_outcome {
            Ok(v) => v,
            Err(exc) => {
                let (msg, timed, oom) = {
                    let vm = self.pooled_vm.as_mut().unwrap();
                    (vm.format_value(exc), vm.timed_out(), vm.heap.is_poisoned())
                };
                if !used_template {
                    self.pooled_vm = None;
                }
                return Err(self.classify_exc(msg, timed, oom));
            }
        };

        let settled = {
            let vm = self.pooled_vm.as_mut().unwrap();
            let r_ret = vm.push_root(ret_val);
            let drain_res = vm.drain_microtasks();
            let timed = vm.timed_out();
            let ret_live = vm.root_at(r_ret);
            vm.pop_roots(r_ret);
            match drain_res {
                Ok(()) => unwrap_promise(vm, ret_live, export),
                Err(err) => {
                    let fault = if timed {
                        RuntimeFault::TurnTimeout {
                            timeout_ms: self.config.runaway_timeout_ms,
                        }
                    } else {
                        self.map_vm_error(err, None)
                    };
                    Err(fault)
                }
            }
        };
        let settled = match settled {
            Ok(v) => v,
            Err(fault) => {
                if !used_template {
                    self.pooled_vm = None;
                }
                return Err(self.finalize_fault(fault));
            }
        };

        #[cfg(debug_assertions)]
        let mut diagnostic = self.record_diagnostics.as_ref().map(|_| String::new());

        let reply_res = {
            let vm = self.pooled_vm.as_mut().unwrap();
            let r = encode_js_reply_to_plan_bytes(
                vm,
                settled,
                ret_shape,
                #[cfg(debug_assertions)]
                diagnostic.as_mut(),
            );
            vm.set_deadline(None);
            vm.host_env.rng = None;
            self.last_fuel_spent = vm.fuel_spent();
            self.last_charged_bytes = vm.heap.charged_bytes();
            r
        };

        if !used_template {
            self.pooled_vm = None;
        }

        let value_bytes = match reply_res {
            Ok(bytes) => bytes,
            Err(ReplyDecodeErr::Shape(detail)) => refuse_shape(detail)?,
            Err(ReplyDecodeErr::Fault(fault)) => {
                let fault = match fault {
                    RuntimeFault::TurnTimeout { .. } => RuntimeFault::TurnTimeout {
                        timeout_ms: self.config.runaway_timeout_ms,
                    },
                    other => other,
                };
                return Err(self.finalize_fault(fault));
            }
        };

        #[cfg(debug_assertions)]
        if let (Some(sink), Some(msg)) = (
            &self.record_diagnostics,
            diagnostic.filter(|m| !m.is_empty()),
        ) {
            sink(export, &msg);
        }

        let st = host_state.borrow();
        Ok(CallOutcome {
            value_bytes,
            entropy_draws: st.entropy_draws(),
            console_lines: st.console_lines.clone(),
            engine_crossings: 1,
        })
    }

    /// Execute `export` with a borrowed `ArrayBuffer` (`BufferOwnership::DetachedOnReturn`)
    /// deterministically detached via [`DetachedBufferScope`] before returning, optionally
    /// invoking `post_export` in the same realm to prove any retained view observes
    /// `byteLength === 0` (`LLP 1198` D3).
    pub fn call_with_detached_buffer(
        &mut self,
        module: &CompiledModule,
        export: &str,
        post_export: Option<&str>,
        payload: &[u8],
    ) -> Result<PlanValue, RuntimeFault> {
        self.ensure_ready(module)?;
        let host_state = Rc::new(RefCell::new(CallHostState::new(self.crypto.clone())));
        let (exports, used_template) = self.prepare_turn_vm(module, host_state)?;

        let r_exp = self.pooled_vm.as_mut().unwrap().push_root(exports);

        // Allocate borrowed ArrayBuffer inside DetachedBufferScope so it detaches on scope exit.
        let first_res = {
            let vm = self.pooled_vm.as_mut().unwrap();
            let mut scope = DetachedBufferScope::new(vm);
            let ab_val = scope
                .alloc_array_buffer(payload, BufferOwnership::DetachedOnReturn)
                .map_err(|_| RuntimeFault::MemoryLimitExceeded {
                    limit_bytes: self.config.memory_limit_bytes,
                })?;
            let vm = scope.vm();
            let r_ab = vm.push_root(ab_val);
            let atom = vm.roots.atoms.intern(export);
            let exp_live = vm.root_at(r_exp);
            let callee = get_prop_result(vm, exp_live, atom, None).map_err(|exc| {
                RuntimeFault::RuntimeError {
                    detail: vm.format_value(exc),
                }
            })?;
            if !is_callable(vm, callee) {
                vm.pop_roots(r_ab);
                return Err(RuntimeFault::UnknownExport {
                    name: export.to_string(),
                });
            }
            let r_callee = vm.push_root(callee);
            let ab_live = vm.root_at(r_ab);
            let callee_live = vm.root_at(r_callee);
            let res = vm.call_value(callee_live, JsValue::UNDEFINED, &[ab_live]);
            vm.pop_roots(r_ab);
            res.map_err(|exc| {
                let msg = vm.format_value(exc);
                (msg, vm.timed_out(), vm.heap.is_poisoned())
            })
            // `scope` drops here -> detaches `ab_val` deterministically!
        };

        let first_val = match first_res {
            Ok(v) => v,
            Err((msg, timed, oom)) => {
                self.pooled_vm.as_mut().unwrap().pop_roots(r_exp);
                if !used_template {
                    self.pooled_vm = None;
                }
                return Err(self.classify_exc(msg, timed, oom));
            }
        };

        let final_val = if let Some(post) = post_export {
            let vm = self.pooled_vm.as_mut().unwrap();
            let atom = vm.roots.atoms.intern(post);
            let exp_live = vm.root_at(r_exp);
            let callee = match get_prop_result(vm, exp_live, atom, None) {
                Ok(v) => v,
                Err(exc) => {
                    let msg = vm.format_value(exc);
                    let timed = vm.timed_out();
                    let oom = vm.heap.is_poisoned();
                    vm.pop_roots(r_exp);
                    if !used_template {
                        self.pooled_vm = None;
                    }
                    return Err(self.classify_exc(msg, timed, oom));
                }
            };
            if !is_callable(vm, callee) {
                vm.pop_roots(r_exp);
                if !used_template {
                    self.pooled_vm = None;
                }
                return Err(RuntimeFault::UnknownExport {
                    name: post.to_string(),
                });
            }
            match vm.call_value(callee, JsValue::UNDEFINED, &[]) {
                Ok(v) => v,
                Err(exc) => {
                    let msg = vm.format_value(exc);
                    let timed = vm.timed_out();
                    let oom = vm.heap.is_poisoned();
                    vm.pop_roots(r_exp);
                    if !used_template {
                        self.pooled_vm = None;
                    }
                    return Err(self.classify_exc(msg, timed, oom));
                }
            }
        } else {
            first_val
        };

        let bytes_res = {
            let vm = self.pooled_vm.as_mut().unwrap();
            vm.pop_roots(r_exp);
            let r = encode_js_reply_to_plan_bytes(
                vm,
                final_val,
                None,
                #[cfg(debug_assertions)]
                None,
            );
            vm.set_deadline(None);
            r
        };
        if !used_template {
            self.pooled_vm = None;
        }
        let bytes = match bytes_res {
            Ok(b) => b,
            Err(ReplyDecodeErr::Shape(d)) => return Err(reply_fault(d)),
            Err(ReplyDecodeErr::Fault(f)) => return Err(self.finalize_fault(f)),
        };
        PlanValue::from_bytes(&bytes).map_err(|e| RuntimeFault::RuntimeError {
            detail: format!("decode detached buffer reply: {e:?}"),
        })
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
        let mut vm = Vm::new(self.vm_config()).map_err(|e| self.map_vm_error(e, None))?;
        let chunk = vec![0u8; chunk_bytes];
        let mut pinned = Vec::with_capacity(count);
        for _ in 0..count {
            match ibex_seam::direct::alloc_array_buffer_from_bytes(&mut vm, &chunk) {
                Ok(ab) => {
                    pinned.push(vm.push_root(ab));
                }
                Err(_) => {
                    let fault = RuntimeFault::MemoryLimitExceeded {
                        limit_bytes: self.config.memory_limit_bytes,
                    };
                    return Err(self.finalize_fault(fault));
                }
            }
        }
        Ok(())
    }
}

enum ArgsInput<'a> {
    Values(&'a [PlanValue]),
    Bytes(&'a [u8]),
}

fn is_callable(vm: &Vm, val: JsValue) -> bool {
    let Some(ptr) = val.as_ptr() else {
        return false;
    };
    let hdr = unsafe { *(vm.heap.ptr_to_raw(ptr) as *const CellHeader) };
    matches!(
        hdr.kind(),
        Some(CellKind::Closure | CellKind::NativeFn | CellKind::Proxy)
    )
}

fn unwrap_promise(vm: &mut Vm, val: JsValue, export: &str) -> Result<JsValue, RuntimeFault> {
    if let Some(p_ptr) = val.as_ptr() {
        let hdr = unsafe { *(vm.heap.ptr_to_raw(p_ptr) as *const CellHeader) };
        if hdr.kind() == Some(CellKind::Promise) {
            let (state, sv) = unsafe {
                let p = &*(vm.heap.ptr_to_raw(p_ptr) as *const PromiseCell);
                (p.header.aux(), p.result)
            };
            let inner = vm.unpack_small_value(sv);
            return match state {
                PROMISE_FULFILLED => Ok(inner),
                PROMISE_REJECTED => Err(RuntimeFault::RuntimeError {
                    detail: vm.format_value(inner),
                }),
                PROMISE_PENDING | _ => Err(RuntimeFault::UnsettledMicrotask {
                    detail: format!("export `{export}` returned an unsettled Promise"),
                }),
            };
        }
    }
    Ok(val)
}

impl JsEngine for IbexEngine {
    fn format(&self) -> BytecodeFormat {
        BytecodeFormat::Ibex
    }

    fn config(&self) -> &EngineConfig {
        &self.config
    }

    fn compile_module(
        &self,
        _module_name: &str,
        _source: &str,
    ) -> Result<CompiledModule, RuntimeFault> {
        Err(RuntimeFault::InvalidBytecode {
            detail: "runtime IbexEngine executes precompiled .ibc bytecode; compile with exact-js-ibex-compile"
                .into(),
        })
    }

    fn call_stateless(
        &mut self,
        module: &CompiledModule,
        export: &str,
        args: &[PlanValue],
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
        self.call_bytes_with_shape_refusal(module, export, args_bytes, signature, |detail| {
            Err(reply_fault(detail))
        })
    }

    fn is_retired(&self) -> bool {
        self.retired.is_some()
    }

    fn live_vm_count(&self) -> usize {
        usize::from(self.pooled_vm.is_some())
    }
}

/// Extracts typed [`CallSignature`]s for every declared source in `plan`.
pub fn signatures_from_plan(plan: &Plan) -> Result<BTreeMap<String, CallSignature>, RuntimeFault> {
    let mut out = BTreeMap::new();
    for source in &plan.sources {
        let name = plan.str(source.name);
        if name.starts_with("exact") {
            continue;
        }
        let mut args = Vec::with_capacity(source.params.len as usize);
        for param_id in source.params.iter() {
            let ty = plan.source_param(param_id).ty;
            let shape =
                Shape::from_plan(plan, ty).map_err(|detail| RuntimeFault::RuntimeError {
                    detail: format!("{name}: param shape: {detail}"),
                })?;
            args.push(shape);
        }
        let result =
            Shape::from_plan(plan, source.ty).map_err(|detail| RuntimeFault::RuntimeError {
                detail: format!("{name}: return shape: {detail}"),
            })?;
        out.insert(
            name.to_string(),
            CallSignature {
                args,
                result: Some(result),
            },
        );
    }
    Ok(out)
}

type IbexFactory = fn(&EngineConfig) -> Result<IbexEngine, RuntimeFault>;

fn make_ibex_engine(cfg: &EngineConfig) -> Result<IbexEngine, RuntimeFault> {
    IbexEngine::new(cfg.clone())
}

/// High-level runtime-only `ibex3` dispatcher over precompiled `.ibc` bytecode.
pub struct IbexRuntime {
    dispatcher: StatelessDispatcher<IbexEngine, IbexFactory>,
    bytecode: Vec<u8>,
}

impl IbexRuntime {
    /// Boots directly from precompiled `.ibc` bytecode with zero parse/compile cost.
    pub fn from_bytecode(
        name: &str,
        bytes: Vec<u8>,
        signatures: BTreeMap<String, CallSignature>,
        config: EngineConfig,
    ) -> Result<Self, RuntimeFault> {
        verify_ibc_bytes(&bytes)?;
        let module = CompiledModule {
            name: name.to_string(),
            format: BytecodeFormat::Ibex,
            bytes: bytes.clone(),
        };
        let dispatcher =
            StatelessDispatcher::new(config, make_ibex_engine as IbexFactory, module, signatures)?;
        Ok(Self {
            dispatcher,
            bytecode: bytes,
        })
    }

    /// Raw verified `BytecodeFormat::Ibex` (`.ibc`) bytes.
    pub fn bytecode(&self) -> &[u8] {
        &self.bytecode
    }

    /// Answers an [`exact_engine_api::Call`] directly on `ibex3` without double conversion.
    pub fn answer<C>(&mut self, call: &Call<C>) -> Reply {
        self.dispatcher.answer(call)
    }

    /// Invokes exported function `source` with typed `exact_plan::Value` arguments.
    pub fn call(&mut self, source: &str, args: &[PlanValue]) -> Result<PlanValue, RuntimeFault> {
        let call = Call {
            capability: (),
            target: source.to_string(),
            source: source.to_string(),
            args: PlanValue::list(args.to_vec()).to_bytes(),
        };
        match self.dispatcher.answer(&call) {
            Reply::Called(Ok(bytes)) => {
                PlanValue::from_bytes(&bytes).map_err(|e| RuntimeFault::RuntimeError {
                    detail: format!("decode answer for `{source}`: {e:?}"),
                })
            }
            Reply::Called(Err(failure)) => Err(RuntimeFault::RuntimeError {
                detail: failure.message,
            }),
            other => Err(RuntimeFault::RuntimeError {
                detail: format!("unexpected reply for `{source}`: {other:?}"),
            }),
        }
    }
}
