//! Three-gate CapSec session runtime for `exact-js-ibex` (`Ibex design record 0013` §4, `Ibex design record 0013.000` §3.4–3.5).
//!
//! Architecture:
//! - Immutable `Arc<ResolvedPolicy>` serves lock-free Gate 1 load-time checks.
//! - Tightly scoped `Arc<Mutex<LiveSessionState>>` holds the live narrowed `session_grant`,
//!   `session_epoch`, turn-resettable cumulative budget counters, and active `in_flight` gauges.
//! - `Mutex<LiveSessionState>` is NEVER held while calling [`DenialSink`], [`Vm`], or host
//!   transport callbacks.
//! - Every [`BudgetLease`] is tagged with `session_epoch` so `reset_turn()` preserves active
//!   in-flight counts while stale drops after `reset_session()` / `revoke_all()` are no-ops.

use crate::capsec_carriers::{
    ExactEnvCarrier, ExactFsCarrier, ExactHttpCarrier, ExactNativeModuleCarrier, FsBackend,
    HttpTransport, NativeModuleDispatcher,
};
use exact_grants::policy::{
    ApprovedDeployRecord, CarrierBudgetSpec, ResolvedPolicy, APP_PRINCIPAL,
};
use exact_grants::{GrantSet, HttpMethod, Operation, Origin};
use ibex_bc::CapManifest;
use ibex_value::Value as JsValue;
use ibex_vm::cap_table::RevocationEpoch;
use ibex_vm::descriptor::freeze_object;
use ibex_vm::modules_rt::CapabilityResolver;
use ibex_vm::object::{alloc_object_with_proto, put_own_prop_unchecked};
use ibex_vm::string::heap_string_to_rust;
use ibex_vm::Vm;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

/// Machine-readable denial reason matching frozen JS `err.reason` (`Ibex design record 0013` §3.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DenialReason {
    OutsideGrant,
    MethodDenied,
    BudgetExhausted,
    Revoked,
    Cancelled,
}

impl DenialReason {
    /// Canonical JS `err.reason` string.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OutsideGrant => "outside_grant",
            Self::MethodDenied => "method_denied",
            Self::BudgetExhausted => "budget_exhausted",
            Self::Revoked => "revoked",
            Self::Cancelled => "cancelled",
        }
    }
}

/// Structured host diagnostic emitted on capability denial (`Ibex design record 0013` §3.6, `Ibex design record 0013.000` §3.4).
///
/// Guest-originated arguments are ALWAYS marked `untrusted: true` and NEVER auto-promoted
/// into trusted policy suggestions; `suggested_minimal_grant` is strictly `None` for every
/// non-`"app"` principal and omitted unless derived from parsed, sanitized inputs for `"app"`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DenialRecord {
    pub turn_id: u64,
    pub principal: String,
    pub cap: String,
    pub operation_summary: String,
    pub reason: DenialReason,
    pub untrusted: bool,
    pub suggested_minimal_grant: Option<String>,
}

/// Host observer for structured capability denials. Always invoked AFTER dropping internal locks.
pub trait DenialSink: Send + Sync {
    fn on_denial(&self, record: &DenialRecord);
}

/// Resource debit requested at Gate 3 admission.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BudgetDebit {
    pub calls: u64,
    pub request_bytes: u64,
    pub response_bytes: u64,
    pub bytes_out: u64,
    pub hold_concurrency: bool,
}

impl BudgetDebit {
    /// Standard single-call debit holding one concurrency slot until the [`BudgetLease`] drops.
    pub fn one_call() -> Self {
        Self {
            calls: 1,
            request_bytes: 0,
            response_bytes: 0,
            bytes_out: 0,
            hold_concurrency: true,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct BudgetUsage {
    calls: u64,
    request_bytes: u64,
    response_bytes: u64,
    bytes_out: u64,
    in_flight: u32,
}

impl BudgetUsage {
    fn can_admit(&self, spec: &CarrierBudgetSpec, debit: BudgetDebit) -> bool {
        if let Some(max) = spec.max_calls {
            if self.calls.saturating_add(debit.calls) > max {
                return false;
            }
        }
        if let Some(max) = spec.max_request_bytes {
            if self.request_bytes.saturating_add(debit.request_bytes) > max {
                return false;
            }
        }
        if let Some(max) = spec.max_response_bytes {
            if self.response_bytes.saturating_add(debit.response_bytes) > max {
                return false;
            }
        }
        if let Some(max) = spec.max_bytes_out {
            if self.bytes_out.saturating_add(debit.bytes_out) > max {
                return false;
            }
        }
        if debit.hold_concurrency {
            if let Some(max) = spec.max_concurrent {
                if self.in_flight.saturating_add(1) > max {
                    return false;
                }
            }
        }
        true
    }

    fn apply(&mut self, debit: BudgetDebit) {
        self.calls = self.calls.saturating_add(debit.calls);
        self.request_bytes = self.request_bytes.saturating_add(debit.request_bytes);
        self.response_bytes = self.response_bytes.saturating_add(debit.response_bytes);
        self.bytes_out = self.bytes_out.saturating_add(debit.bytes_out);
        if debit.hold_concurrency {
            self.in_flight = self.in_flight.saturating_add(1);
        }
    }

    fn reset_cumulative(&mut self) {
        self.calls = 0;
        self.request_bytes = 0;
        self.response_bytes = 0;
        self.bytes_out = 0;
        // Intentionally preserves `in_flight` across `reset_turn()`.
    }
}

struct LiveSessionState {
    session_grant: GrantSet,
    session_epoch: u64,
    turn_id: u64,
    revoked: bool,
    app_accounts: BTreeMap<String, BudgetUsage>,
    pkg_accounts: BTreeMap<(String, String), BudgetUsage>,
}

/// RAII concurrency lease tagged with `session_epoch` (`Ibex design record 0013.000` §3.4).
///
/// Dropping a lease decrements `in_flight` ONLY when `LiveSessionState::session_epoch` still
/// matches the epoch at acquisition time, preventing stale drops after `reset_session()` or
/// `revoke_all()` from corrupting newer sessions.
pub struct BudgetLease {
    live: Arc<Mutex<LiveSessionState>>,
    session_epoch: u64,
    principal: String,
    family: String,
    holding_concurrency: bool,
}

impl BudgetLease {
    /// Epoch under which this lease was minted.
    pub fn session_epoch(&self) -> u64 {
        self.session_epoch
    }
}

impl Drop for BudgetLease {
    fn drop(&mut self) {
        if !self.holding_concurrency {
            return;
        }
        let mut state = self.live.lock().unwrap_or_else(|e| e.into_inner());
        if state.session_epoch != self.session_epoch {
            return;
        }
        if let Some(acc) = state.app_accounts.get_mut(&self.family) {
            acc.in_flight = acc.in_flight.saturating_sub(1);
        }
        if self.principal != APP_PRINCIPAL {
            if let Some(acc) = state
                .pkg_accounts
                .get_mut(&(self.principal.clone(), self.family.clone()))
            {
                acc.in_flight = acc.in_flight.saturating_sub(1);
            }
        }
    }
}

/// Result returned by [`CapSecSession::revoke_all`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RevocationReport {
    pub session_epoch: u64,
    pub vm_epoch: RevocationEpoch,
}

/// Shared session authority coordinator across Gate 1 (static policy), Gate 2 (capability
/// minting), and Gate 3 (live narrowed `session_grant` + hierarchical carrier budgets).
#[derive(Clone)]
pub struct CapSecSession {
    policy: Arc<ResolvedPolicy>,
    approval: Option<ApprovedDeployRecord>,
    live: Arc<Mutex<LiveSessionState>>,
    denial_sink: Option<Arc<dyn DenialSink>>,
}

impl CapSecSession {
    /// Create a new live session initialized with `session_grant = policy.policy().app`.
    pub fn new(policy: Arc<ResolvedPolicy>) -> Self {
        let initial_session = policy.policy().app.clone();
        Self {
            policy,
            approval: None,
            live: Arc::new(Mutex::new(LiveSessionState {
                session_grant: initial_session,
                session_epoch: 1,
                turn_id: 1,
                revoked: false,
                app_accounts: BTreeMap::new(),
                pkg_accounts: BTreeMap::new(),
            })),
            denial_sink: None,
        }
    }

    /// Attach an install/OTA [`ApprovedDeployRecord`] checked fail-closed at Gate 1.
    pub fn with_approval_record(mut self, record: ApprovedDeployRecord) -> Self {
        self.approval = Some(record);
        self
    }

    /// Attach a host [`DenialSink`] invoked strictly AFTER dropping internal mutex locks.
    pub fn with_denial_sink(mut self, sink: Arc<dyn DenialSink>) -> Self {
        self.denial_sink = Some(sink);
        self
    }

    /// Lock-free immutable reference to the resolved policy ceiling.
    pub fn policy(&self) -> &Arc<ResolvedPolicy> {
        &self.policy
    }

    /// Optional Gate 1 deploy approval record.
    pub fn approval_record(&self) -> Option<&ApprovedDeployRecord> {
        self.approval.as_ref()
    }

    /// Current session epoch (bumped on `reset_session()` and `revoke_all()`).
    pub fn session_epoch(&self) -> u64 {
        let state = self.live.lock().unwrap_or_else(|e| e.into_inner());
        state.session_epoch
    }

    /// Current turn identifier (incremented on `reset_turn()`).
    pub fn turn_id(&self) -> u64 {
        let state = self.live.lock().unwrap_or_else(|e| e.into_inner());
        state.turn_id
    }

    /// Snapshot of currently active `in_flight` count for `(principal, family)`.
    pub fn in_flight_count(&self, principal: &str, family: &str) -> u32 {
        let state = self.live.lock().unwrap_or_else(|e| e.into_inner());
        if principal == APP_PRINCIPAL {
            state
                .app_accounts
                .get(family)
                .map_or(0, |acc| acc.in_flight)
        } else {
            state
                .pkg_accounts
                .get(&(principal.to_string(), family.to_string()))
                .map_or(0, |acc| acc.in_flight)
        }
    }

    /// Narrow the live `session_grant` for subsequent Gate-3 calls (zero `.ibc` recompilation).
    /// Fails closed if `narrowed` exceeds the static `app` policy ceiling.
    pub fn set_session_grant(&self, narrowed: GrantSet) -> Result<(), String> {
        if !self.policy.policy().app.subsumes(&narrowed) {
            return Err("session_grant cannot widen beyond static app policy ceiling".into());
        }
        let mut state = self.live.lock().unwrap_or_else(|e| e.into_inner());
        if state.revoked {
            return Err("cannot update session_grant on a revoked session".into());
        }
        state.session_grant = narrowed;
        Ok(())
    }

    /// Clone of the active `session_grant` (used by carriers performing dual FS realization).
    pub fn session_grant_snapshot(&self) -> GrantSet {
        let state = self.live.lock().unwrap_or_else(|e| e.into_inner());
        state.session_grant.clone()
    }

    /// Advance to the next turn: resets cumulative counters while PRESERVING `session_epoch`
    /// and active `in_flight` concurrency gauges (`Ibex design record 0013.000` §3.4).
    pub fn reset_turn(&self) {
        let mut state = self.live.lock().unwrap_or_else(|e| e.into_inner());
        state.turn_id = state.turn_id.saturating_add(1);
        for acc in state.app_accounts.values_mut() {
            acc.reset_cumulative();
        }
        for acc in state.pkg_accounts.values_mut() {
            acc.reset_cumulative();
        }
    }

    /// Start a fresh session epoch: clears all accounts, restores `session_grant` to the
    /// static `app` ceiling, clears `revoked`, and bumps `session_epoch` so stale
    /// [`BudgetLease`] drops from the old session become safe no-ops.
    pub fn reset_session(&self) -> u64 {
        let mut state = self.live.lock().unwrap_or_else(|e| e.into_inner());
        state.session_epoch = state.session_epoch.saturating_add(1);
        state.turn_id = 1;
        state.revoked = false;
        state.session_grant = self.policy.policy().app.clone();
        state.app_accounts.clear();
        state.pkg_accounts.clear();
        state.session_epoch
    }

    /// Gate 3 admission & atomic hierarchical budget debit (`Ibex design record 0013` §4, `Ibex design record 0013.000` §3.4).
    ///
    /// Admits iff `!revoked && app.permits(op) && pkg.permits(op) && session.permits(op)` AND
    /// BOTH package and parent app carrier budgets can accommodate `debit`.
    /// Drops `Mutex<LiveSessionState>` BEFORE notifying [`DenialSink`].
    pub fn authorize_op(
        &self,
        principal: &str,
        op: &Operation,
        debit: BudgetDebit,
    ) -> Result<BudgetLease, DenialRecord> {
        self.authorize_at_epoch(principal, op, debit, None)
    }

    pub(crate) fn authorize_at_epoch(
        &self,
        principal: &str,
        op: &Operation,
        debit: BudgetDebit,
        expected: Option<u64>,
    ) -> Result<BudgetLease, DenialRecord> {
        let family = operation_family(op);
        let app_grants = &self.policy.policy().app;
        let pkg_grants = self.policy.grants_for_principal(principal);
        let app_budget = self.policy.app_budget(family);
        let pkg_budget = self.policy.package_budget(principal, family);

        let result: Result<BudgetLease, DenialRecord> = {
            let mut state = self.live.lock().unwrap_or_else(|e| e.into_inner());
            if state.revoked || expected.is_some_and(|epoch| epoch != state.session_epoch) {
                Err(build_denial(
                    state.turn_id,
                    principal,
                    family,
                    op,
                    DenialReason::Revoked,
                ))
            } else if !app_grants.permits(op)
                || !pkg_grants.permits(op)
                || !state.session_grant.permits(op)
            {
                let reason =
                    classify_grant_denial(op, app_grants, pkg_grants, &state.session_grant);
                Err(build_denial(state.turn_id, principal, family, op, reason))
            } else {
                // Two-phase check-then-commit so a failed parent budget never mutates child counters.
                let app_ok = match app_budget {
                    None => true,
                    Some(spec) => state
                        .app_accounts
                        .get(family)
                        .cloned()
                        .unwrap_or_default()
                        .can_admit(spec, debit),
                };
                let pkg_ok = match pkg_budget {
                    None => true,
                    Some(spec) => state
                        .pkg_accounts
                        .get(&(principal.to_string(), family.to_string()))
                        .cloned()
                        .unwrap_or_default()
                        .can_admit(spec, debit),
                };
                if !app_ok || !pkg_ok {
                    Err(build_denial(
                        state.turn_id,
                        principal,
                        family,
                        op,
                        DenialReason::BudgetExhausted,
                    ))
                } else {
                    state
                        .app_accounts
                        .entry(family.to_string())
                        .or_default()
                        .apply(debit);
                    if principal != APP_PRINCIPAL {
                        state
                            .pkg_accounts
                            .entry((principal.to_string(), family.to_string()))
                            .or_default()
                            .apply(debit);
                    }
                    Ok(BudgetLease {
                        live: self.live.clone(),
                        session_epoch: state.session_epoch,
                        principal: principal.to_string(),
                        family: family.to_string(),
                        holding_concurrency: debit.hold_concurrency,
                    })
                }
            }
        };

        // MutexGuard is strictly dropped before notifying external DenialSink!
        if let Err(ref record) = result {
            self.emit_denial(record);
        }
        result
    }

    /// Debit additional response bytes (e.g., before buffering an HTTP response body) against
    /// BOTH package and parent app `maxResponseBytes` budgets without taking a new concurrency slot.
    pub(crate) fn debit_response_bytes(
        &self,
        lease: &BudgetLease,
        bytes: u64,
    ) -> Result<(), DenialRecord> {
        let principal = lease.principal.as_str();
        let family = lease.family.as_str();
        let debit = BudgetDebit {
            response_bytes: bytes,
            ..BudgetDebit::default()
        };
        let app_budget = self.policy.app_budget(family);
        let pkg_budget = self.policy.package_budget(principal, family);
        let res = {
            let mut state = self.live.lock().unwrap_or_else(|e| e.into_inner());
            if state.revoked || state.session_epoch != lease.session_epoch {
                Err(DenialRecord {
                    turn_id: state.turn_id,
                    principal: principal.to_string(),
                    cap: family.to_string(),
                    operation_summary: family.to_string(),
                    reason: DenialReason::Revoked,
                    untrusted: true,
                    suggested_minimal_grant: None,
                })
            } else {
                let app_ok = match app_budget {
                    None => true,
                    Some(spec) => state
                        .app_accounts
                        .get(family)
                        .cloned()
                        .unwrap_or_default()
                        .can_admit(spec, debit),
                };
                let pkg_ok = match pkg_budget {
                    None => true,
                    Some(spec) => state
                        .pkg_accounts
                        .get(&(principal.to_string(), family.to_string()))
                        .cloned()
                        .unwrap_or_default()
                        .can_admit(spec, debit),
                };
                if !app_ok || !pkg_ok {
                    Err(DenialRecord {
                        turn_id: state.turn_id,
                        principal: principal.to_string(),
                        cap: family.to_string(),
                        operation_summary: family.to_string(),
                        reason: DenialReason::BudgetExhausted,
                        untrusted: true,
                        suggested_minimal_grant: None,
                    })
                } else {
                    state
                        .app_accounts
                        .entry(family.to_string())
                        .or_default()
                        .apply(debit);
                    if principal != APP_PRINCIPAL {
                        state
                            .pkg_accounts
                            .entry((principal.to_string(), family.to_string()))
                            .or_default()
                            .apply(debit);
                    }
                    Ok(())
                }
            }
        };
        if let Err(ref record) = res {
            self.emit_denial(record);
        }
        res
    }

    /// Emit a carrier-constructed [`DenialRecord`] strictly outside internal locks.
    pub fn emit_denial(&self, record: &DenialRecord) {
        if let Some(sink) = &self.denial_sink {
            sink.on_denial(record);
        }
    }

    /// Single coordinated session revocation (`Ibex design record 0013.000` §3.5):
    /// advances `LiveSessionState` (`revoked = true`, bumps `session_epoch`), drops the lock,
    /// invokes `vm.revoke_all_caps()`, and runs transport/native teardown outside the lock.
    pub fn revoke_all(
        &self,
        vm: &mut Vm,
        on_transport_teardown: impl FnOnce(),
    ) -> RevocationReport {
        let session_epoch = {
            let mut state = self.live.lock().unwrap_or_else(|e| e.into_inner());
            state.revoked = true;
            state.session_epoch = state.session_epoch.saturating_add(1);
            state.app_accounts.clear();
            state.pkg_accounts.clear();
            state.session_epoch
        };
        let vm_epoch = vm.revoke_all_caps();
        on_transport_teardown();
        RevocationReport {
            session_epoch,
            vm_epoch,
        }
    }
}

/// Gate 1 + Gate 2 [`CapabilityResolver`] bridging [`CapSecSession`] into `ibex_vm::Vm`.
#[derive(Clone)]
pub struct CapSecResolver {
    session: CapSecSession,
    env: Option<Arc<ExactEnvCarrier>>,
    fs: Option<Arc<ExactFsCarrier>>,
    http: Option<Arc<ExactHttpCarrier>>,
    native_modules: Option<Arc<ExactNativeModuleCarrier>>,
}

impl CapSecResolver {
    /// Create a resolver wired to `session`. Attach carriers via builder methods before installing
    /// on `vm.set_cap_resolver(Box::new(resolver))`.
    pub fn new(session: CapSecSession) -> Self {
        Self {
            session,
            env: None,
            fs: None,
            http: None,
            native_modules: None,
        }
    }

    pub fn with_env(mut self, backend: BTreeMap<String, String>) -> Self {
        self.env = Some(Arc::new(ExactEnvCarrier::new(
            self.session.clone(),
            backend,
        )));
        self
    }

    pub fn with_fs(mut self, backend: Arc<dyn FsBackend>) -> Self {
        self.fs = Some(Arc::new(ExactFsCarrier::new(self.session.clone(), backend)));
        self
    }

    pub fn with_http(mut self, backend: Arc<dyn HttpTransport>) -> Self {
        self.http = Some(Arc::new(ExactHttpCarrier::new(
            self.session.clone(),
            backend,
        )));
        self
    }

    pub fn with_native_modules(mut self, backend: Arc<dyn NativeModuleDispatcher>) -> Self {
        self.native_modules = Some(Arc::new(ExactNativeModuleCarrier::new(
            self.session.clone(),
            backend,
        )));
        self
    }

    fn mint_env_binding(&self, vm: &mut Vm, principal: &str) -> Result<JsValue, JsValue> {
        let Some(carrier) = self.env.clone() else {
            return Err(vm.make_cap_denied_error(
                DenialReason::OutsideGrant.as_str(),
                "env.read",
                "exact:env carrier not configured",
            ));
        };
        let pkg = principal.to_string();
        let (get_fn, _) = vm
            .mint_host_cap(
                "exact:env.get",
                Box::new(move |vm, _this, args| {
                    let Some(name_val) = args.first().copied() else {
                        return Err(vm.make_type_error("env.get(name) requires a string key"));
                    };
                    let Some(name) = js_str(vm, name_val) else {
                        return Err(vm.make_type_error("env.get(name) requires a string key"));
                    };
                    match carrier.get(&pkg, &name) {
                        Ok(Some(v)) => {
                            let sp = vm
                                .alloc_str(&v)
                                .map_err(|_| vm.make_range_error("out of memory"))?;
                            Ok(JsValue::from_string(sp))
                        }
                        Ok(None) => Ok(JsValue::UNDEFINED),
                        Err(denial) => Err(cap_denied_js(vm, &denial)),
                    }
                }),
            )
            .map_err(|_| vm.make_range_error("capability table exhausted"))?;
        wrap_frozen_binding(vm, &[("get", get_fn)])
    }

    fn mint_fs_binding(&self, vm: &mut Vm, principal: &str) -> Result<JsValue, JsValue> {
        let Some(carrier) = self.fs.clone() else {
            return Err(vm.make_cap_denied_error(
                DenialReason::OutsideGrant.as_str(),
                "fs.read",
                "exact:fs carrier not configured",
            ));
        };
        let read_carrier = carrier.clone();
        let pkg_r = principal.to_string();
        let (read_fn, _) = vm
            .mint_host_cap(
                "exact:fs.readText",
                Box::new(move |vm, _this, args| {
                    let Some(path) = args.first().copied().and_then(|v| js_str(vm, v)) else {
                        return Err(vm.make_type_error("fs.readText(path) requires a string path"));
                    };
                    let heap_headroom = vm
                        .heap
                        .max_heap_bytes
                        .saturating_sub(vm.heap.charged_bytes());
                    match read_carrier.read_text(&pkg_r, &path, heap_headroom) {
                        Ok(text) => {
                            let sp = vm
                                .alloc_str(&text)
                                .map_err(|_| vm.make_range_error("out of memory"))?;
                            Ok(JsValue::from_string(sp))
                        }
                        Err(err) => Err(err.into_js_error(vm)),
                    }
                }),
            )
            .map_err(|_| vm.make_range_error("capability table exhausted"))?;

        let write_carrier = carrier;
        let pkg_w = principal.to_string();
        let saved_r = vm.push_root(read_fn);
        let write_res = vm.mint_host_cap(
            "exact:fs.writeText",
            Box::new(move |vm, _this, args| {
                let Some(path) = args.first().copied().and_then(|v| js_str(vm, v)) else {
                    return Err(vm.make_type_error("fs.writeText(path, text) requires strings"));
                };
                let Some(text) = args.get(1).copied().and_then(|v| js_str(vm, v)) else {
                    return Err(vm.make_type_error("fs.writeText(path, text) requires strings"));
                };
                match write_carrier.write_text(&pkg_w, &path, &text) {
                    Ok(()) => Ok(JsValue::UNDEFINED),
                    Err(err) => Err(err.into_js_error(vm)),
                }
            }),
        );
        let read_live = vm.root_at(saved_r);
        vm.pop_roots(saved_r);
        let (write_fn, _) =
            write_res.map_err(|_| vm.make_range_error("capability table exhausted"))?;
        wrap_frozen_binding(vm, &[("readText", read_live), ("writeText", write_fn)])
    }

    fn mint_http_binding(&self, vm: &mut Vm, principal: &str) -> Result<JsValue, JsValue> {
        let Some(carrier) = self.http.clone() else {
            return Err(vm.make_cap_denied_error(
                DenialReason::OutsideGrant.as_str(),
                "net.fetch",
                "exact:http carrier not configured",
            ));
        };
        let pkg = principal.to_string();
        let (fetch_fn, _) = vm
            .mint_host_cap(
                "exact:http.fetch",
                Box::new(move |vm, _this, args| {
                    let Some(url) = args.first().copied().and_then(|v| js_str(vm, v)) else {
                        return Err(vm.make_type_error("http.fetch(url, method?) requires a URL"));
                    };
                    let method = args
                        .get(1)
                        .copied()
                        .and_then(|v| js_str(vm, v))
                        .unwrap_or_else(|| "GET".to_string());
                    let body = args
                        .get(2)
                        .copied()
                        .and_then(|v| js_str(vm, v))
                        .unwrap_or_default();
                    let heap_headroom = vm
                        .heap
                        .max_heap_bytes
                        .saturating_sub(vm.heap.charged_bytes());
                    match carrier.fetch_simple(
                        &pkg,
                        &url,
                        &method,
                        body.into_bytes(),
                        heap_headroom,
                    ) {
                        Ok(resp) => {
                            let text = String::from_utf8_lossy(&resp.body);
                            let sp = vm
                                .alloc_str(&text)
                                .map_err(|_| vm.make_range_error("out of memory"))?;
                            Ok(JsValue::from_string(sp))
                        }
                        Err(err) => Err(err.into_js_error(vm)),
                    }
                }),
            )
            .map_err(|_| vm.make_range_error("capability table exhausted"))?;
        wrap_frozen_binding(vm, &[("fetch", fetch_fn)])
    }

    fn mint_native_module_binding(
        &self,
        vm: &mut Vm,
        principal: &str,
        module_name: &str,
    ) -> Result<JsValue, JsValue> {
        let Some(carrier) = self.native_modules.clone() else {
            return Err(vm.make_cap_denied_error(
                DenialReason::OutsideGrant.as_str(),
                "native.module",
                "exact:mod carrier not configured",
            ));
        };
        let pkg = principal.to_string();
        let module = module_name.to_string();
        let cap_label = format!("exact:mod/{module_name}.invoke");
        let (invoke_fn, _) = vm
            .mint_host_cap(
                &cap_label,
                Box::new(move |vm, _this, args| {
                    let Some(op) = args.first().copied().and_then(|v| js_str(vm, v)) else {
                        return Err(vm.make_type_error("invoke(op, payload?) requires string op"));
                    };
                    let payload = args
                        .get(1)
                        .copied()
                        .and_then(|v| js_str(vm, v))
                        .unwrap_or_default();
                    let headroom = vm
                        .heap
                        .max_heap_bytes
                        .saturating_sub(vm.heap.charged_bytes());
                    match carrier.invoke(&pkg, &module, &op, &payload, headroom) {
                        Ok(out) => {
                            let sp = vm
                                .alloc_str(&out)
                                .map_err(|_| vm.make_range_error("out of memory"))?;
                            Ok(JsValue::from_string(sp))
                        }
                        Err(err) => Err(err.into_js_error(vm)),
                    }
                }),
            )
            .map_err(|_| vm.make_range_error("capability table exhausted"))?;
        wrap_frozen_binding(vm, &[("invoke", invoke_fn)])
    }
}

impl CapabilityResolver for CapSecResolver {
    /// Lock-free Gate 1 capability ceiling check (NEVER consults narrowed `session_grant`).
    fn allows(&self, package_id: &str, cap_spec: &str) -> bool {
        self.session
            .policy
            .allows_capability_binding(package_id, cap_spec)
    }

    /// Gate 1 whole-module check verifying [`ApprovedDeployRecord`] (if configured) and
    /// every `(package_id, cap_spec)` declared in `CapManifest`.
    fn verify_module_load(
        &self,
        ibc_bytes: &[u8],
        manifest: Option<&CapManifest>,
    ) -> Result<(), String> {
        if let Some(record) = self.session.approval_record() {
            record.verify_module_load(ibc_bytes, &self.session.policy)?;
        }
        if let Some(m) = manifest {
            for (pkg, cap) in &m.capabilities {
                if !self.allows(pkg, cap) {
                    return Err(format!(
                        "Gate 1 refusal: capability `{cap}` denied for package `{pkg}`"
                    ));
                }
            }
        }
        Ok(())
    }

    /// Gate 2 bind-time minting invoked by manifest-checked `BuiltinId::HostCapResolve` (`405`).
    fn resolve(
        &mut self,
        vm: &mut Vm,
        package_id: &str,
        cap_spec: &str,
    ) -> Result<JsValue, JsValue> {
        if !self.allows(package_id, cap_spec) {
            return Err(vm.make_cap_denied_error(
                DenialReason::OutsideGrant.as_str(),
                cap_spec,
                "capability denied by resolved policy",
            ));
        }
        match cap_spec {
            "exact:env" => self.mint_env_binding(vm, package_id),
            "exact:fs" => self.mint_fs_binding(vm, package_id),
            "exact:http" => self.mint_http_binding(vm, package_id),
            other if other.starts_with("exact:mod/") => {
                let module_name = &other["exact:mod/".len()..];
                self.mint_native_module_binding(vm, package_id, module_name)
            }
            other => Err(vm.make_cap_denied_error(
                DenialReason::OutsideGrant.as_str(),
                other,
                "unsupported virtual capability specifier",
            )),
        }
    }
}

pub(crate) fn cap_denied_js(vm: &mut Vm, denial: &DenialRecord) -> JsValue {
    vm.make_cap_denied_error(denial.reason.as_str(), &denial.cap, "capability denied")
}

fn js_str(vm: &Vm, val: JsValue) -> Option<String> {
    if !val.is_string() {
        return None;
    }
    let ptr = val.as_ptr()?;
    Some(unsafe { heap_string_to_rust(&vm.heap, ptr) })
}

fn wrap_frozen_binding(vm: &mut Vm, entries: &[(&str, JsValue)]) -> Result<JsValue, JsValue> {
    let saved = vm.push_root(JsValue::UNDEFINED);
    for (_, val) in entries {
        vm.push_root(*val);
    }
    let obj_ptr = alloc_object_with_proto(
        vm,
        ibex_value::HeapPtr32::NULL,
        entries.len().max(1).min(u16::MAX as usize) as u16,
    )
    .map_err(|_| {
        vm.pop_roots(saved);
        vm.make_range_error("out of memory")
    })?;
    let r_obj = vm.push_root(JsValue::from_object(obj_ptr));
    for (idx, (name, _)) in entries.iter().enumerate() {
        let atom = vm.roots.atoms.intern(name);
        let live_obj = vm.root_at(r_obj).as_ptr().unwrap();
        let live_val = vm.root_at(saved + 1 + idx);
        if put_own_prop_unchecked(vm, live_obj, atom, live_val).is_err() {
            vm.pop_roots(saved);
            return Err(vm.make_range_error("out of memory"));
        }
    }
    let final_ptr = vm.root_at(r_obj).as_ptr().unwrap();
    freeze_object(vm, final_ptr);
    let out = JsValue::from_object(final_ptr);
    vm.pop_roots(saved);
    Ok(out)
}

pub(crate) fn operation_family(op: &Operation) -> &'static str {
    match op {
        Operation::Fetch { .. } | Operation::FetchMethod { .. } => "net.fetch",
        Operation::WebSocket { .. } => "net.websocket",
        Operation::FsRead { .. } => "fs.read",
        Operation::FsWrite { .. } => "fs.write",
        Operation::EnvRead { .. } => "env.read",
        Operation::SqliteOpen { .. } => "sqlite.open",
        Operation::SecretKeep { .. } => "secret.keep",
        Operation::StorageKv { .. } => "storage.kv",
        Operation::NativeModule { .. } => "native.module",
    }
}

fn classify_grant_denial(
    op: &Operation,
    app: &GrantSet,
    pkg: &GrantSet,
    session: &GrantSet,
) -> DenialReason {
    if let Operation::FetchMethod { origin, .. } = op {
        let origin_permitted_some_method = HttpMethod::ALL.iter().any(|&m| {
            let probe = Operation::FetchMethod {
                origin: origin.clone(),
                method: m,
            };
            app.permits(&probe) && pkg.permits(&probe) && session.permits(&probe)
        });
        if origin_permitted_some_method {
            return DenialReason::MethodDenied;
        }
    }
    DenialReason::OutsideGrant
}

fn build_denial(
    turn_id: u64,
    principal: &str,
    family: &str,
    op: &Operation,
    reason: DenialReason,
) -> DenialRecord {
    let summary = sanitize_summary(&format_op_summary(op));
    // Guest-originated arguments are ALWAYS marked untrusted. Only the `app` principal may
    // receive an untrusted minimal-grant hint derived strictly from parsed, schema-validated
    // operation fields; third-party packages ALWAYS get `None` (`Ibex design record 0013` §3.6, `Ibex design record 0013.000` §3.4).
    let suggested_minimal_grant = if principal == APP_PRINCIPAL
        && matches!(
            reason,
            DenialReason::OutsideGrant | DenialReason::MethodDenied
        ) {
        safe_app_hint(op)
    } else {
        None
    };
    DenialRecord {
        turn_id,
        principal: principal.to_string(),
        cap: family.to_string(),
        operation_summary: summary,
        reason,
        untrusted: true,
        suggested_minimal_grant,
    }
}

fn format_op_summary(op: &Operation) -> String {
    match op {
        Operation::Fetch { origin } => format!("fetch {}", format_origin(origin)),
        Operation::FetchMethod { origin, method } => {
            format!("fetch {} {}", method.as_str(), format_origin(origin))
        }
        Operation::WebSocket { origin } => format!("ws {}", format_origin(origin)),
        Operation::FsRead { path } => format!("fs.read {path}"),
        Operation::FsWrite { path } => format!("fs.write {path}"),
        Operation::EnvRead { name } => format!("env.read {name}"),
        Operation::SqliteOpen { path } => format!("sqlite.open {path}"),
        Operation::SecretKeep { name } => format!("secret.keep {name}"),
        Operation::StorageKv { scope } => format!("storage.kv {scope}"),
        Operation::NativeModule { module, op } => format!("native.module {module}.{op}"),
    }
}

fn format_origin(o: &Origin) -> String {
    format!("{}://{}:{}", o.scheme, o.host, o.port)
}

fn safe_app_hint(op: &Operation) -> Option<String> {
    match op {
        Operation::FetchMethod { origin, method } => Some(format!(
            "net.fetch origin={} methods=[{}]",
            format_origin(origin),
            method.as_str()
        )),
        Operation::Fetch { origin } => Some(format!("net.fetch origin={}", format_origin(origin))),
        Operation::WebSocket { origin } => {
            Some(format!("net.websocket origin={}", format_origin(origin)))
        }
        Operation::EnvRead { name }
            if !name.is_empty() && !name.contains('=') && !name.chars().any(char::is_control) =>
        {
            Some(format!("env.read name={name}"))
        }
        Operation::NativeModule { module, op }
            if exact_grants::valid_name(module)
                && (1..=64).contains(&op.len())
                && op
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')) =>
        {
            Some(format!("native.module module={module} ops=[{op}]"))
        }
        // Filesystem/secret hints are intentionally omitted so untrusted paths/names are never
        // auto-drafted into policy suggestions.
        _ => None,
    }
}

pub(crate) fn sanitize_summary(raw: &str) -> String {
    const MAX_LEN: usize = 256;
    let mut out = String::with_capacity(raw.len().min(MAX_LEN));
    for ch in raw.chars() {
        if out.len() >= MAX_LEN {
            break;
        }
        if ch.is_control() {
            out.push('?');
        } else {
            out.push(ch);
        }
    }
    out
}
