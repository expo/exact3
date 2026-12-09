//! Live reload JS bindings (`globalThis.tui.hot`), pure-artifact Generation Ring,
//! and non-blocking Unix `socketpair` control framing (`LLP 1211.003` D1, D5–D8).
//!
//! Shipping binaries compiled without `dev-reload` link only the inert `tui.hot` shim
//! (`enabled: false`) and zero JSON/IPC/ring code (P9, LLP 1172.010 E9).

use ibex_heap::ElementsKind;
use ibex_value::Value as JsValue;
use ibex_vm::array::{alloc_array, array_delete, array_get, array_len, array_push};
use ibex_vm::coerce::to_string_val;
use ibex_vm::host::HostRoot;
use ibex_vm::object::{alloc_object_with_proto, get_prop_by_atom, put_own_prop_unchecked};
use ibex_vm::promise::{alloc_promise, resolve_promise, settle_promise};
use ibex_vm::stack_trace::make_error_with_proto;
use ibex_vm::{Vm, alloc_external_native_fn, register_named_external_native};
use std::cell::RefCell;
#[cfg(feature = "dev-reload")]
use std::collections::VecDeque;
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

/// Distinguishes reload-induced structural failures (which trigger probation rollback)
/// from ordinary async/IO rejections (`LLP 1211.003` D7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureOrigin {
    Structural,
    AsyncRejected,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReloadPhase {
    Idle,
    Compiling,
    Staged,
    WaitingForMatch,
    Applying,
    Error,
}

impl ReloadPhase {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Compiling => "compiling",
            Self::Staged => "staged",
            Self::WaitingForMatch => "waiting_for_match",
            Self::Applying => "applying",
            Self::Error => "error",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "compiling" => Self::Compiling,
            "staged" => Self::Staged,
            "waiting_for_match" => Self::WaitingForMatch,
            "applying" => Self::Applying,
            "error" => Self::Error,
            _ => Self::Idle,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReloadDiagnostic {
    pub file: Option<String>,
    pub line: Option<u32>,
    pub column: Option<u32>,
    pub id: String,
    pub message: String,
    pub fix: Option<String>,
}

impl ReloadDiagnostic {
    pub fn simple(id: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            file: None,
            line: None,
            column: None,
            id: id.into(),
            message: message.into(),
            fix: None,
        }
    }

    pub fn format_one_line(&self) -> String {
        match (&self.file, self.line, self.column) {
            (Some(f), Some(l), Some(c)) => format!("{f}:{l}:{c} [{}] {}", self.id, self.message),
            (Some(f), Some(l), None) => format!("{f}:{l} [{}] {}", self.id, self.message),
            (Some(f), None, _) => format!("{f} [{}] {}", self.id, self.message),
            _ => format!("[{}] {}", self.id, self.message),
        }
    }
}

/// Controls which host-rendered dev reload overlay strips `exact-tui-stub-dev` paints
/// below the app (`LLP 1211.003` D4, D6).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OverlayMode {
    /// Render compiling, waiting-for-match, staged, error, and (fullscreen) success strips.
    #[default]
    Auto,
    /// Suppress non-error strips so the app owns its own reload UI, while keeping the
    /// emergency host error / auto-rollback banner.
    ErrorsOnly,
    /// Suppress all automatic host overlays (`Ctrl+Alt+D` still toggles diagnostics on demand,
    /// and `Ctrl+Alt+Z`/`R` + `SIGUSR2` remain active).
    Off,
}

impl OverlayMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::ErrorsOnly => "errors-only",
            Self::Off => "off",
        }
    }

    pub fn parse_strict(s: &str) -> Result<Self, String> {
        match s.trim() {
            "auto" => Ok(Self::Auto),
            "errors-only" => Ok(Self::ErrorsOnly),
            "off" => Ok(Self::Off),
            other => Err(format!(
                "invalid overlay mode {other:?}: expected auto, errors-only, or off"
            )),
        }
    }
}

#[derive(Clone, Debug)]
pub struct ReloadStatus {
    pub enabled: bool,
    pub generation: u64,
    pub auto_reload: bool,
    pub overlay: OverlayMode,
    pub phase: ReloadPhase,
    pub pending_contract: bool,
    pub pending_ts: bool,
    pub can_rollback: bool,
    pub reloads_in_vm: usize,
    pub last_error: Option<Vec<ReloadDiagnostic>>,
}

impl Default for ReloadStatus {
    fn default() -> Self {
        Self {
            enabled: false,
            generation: 0,
            auto_reload: true,
            overlay: OverlayMode::Auto,
            phase: ReloadPhase::Idle,
            pending_contract: false,
            pending_ts: false,
            can_rollback: false,
            reloads_in_vm: 0,
            last_error: None,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct ReloadResult {
    pub ok: bool,
    pub generation: u64,
    pub rolled_back: bool,
    pub reset_slots: Vec<String>,
    pub route_reset: bool,
    pub duration_ms: u32,
    pub diagnostics: Vec<ReloadDiagnostic>,
}

/// Lock-free hot-path metrics for one overridable AOT `.ibx.ts` kernel (`LLP 1211.004` D5).
#[derive(Default)]
pub struct KernelMetricsEntry {
    is_vm: AtomicBool,
    generation: AtomicU64,
    last_us: AtomicU64,
    last_error: Mutex<Option<String>>,
}

impl KernelMetricsEntry {
    pub fn set_vm_active(&self, generation: u64) {
        self.generation.store(generation, Ordering::Release);
        self.is_vm.store(true, Ordering::Release);
        *self.last_error.lock().unwrap() = None;
    }

    pub fn set_aot_active(&self) {
        self.is_vm.store(false, Ordering::Release);
        self.generation.store(0, Ordering::Release);
        self.last_us.store(0, Ordering::Release);
        *self.last_error.lock().unwrap() = None;
    }

    pub fn set_fault(&self, err: String) {
        self.is_vm.store(false, Ordering::Release);
        *self.last_error.lock().unwrap() = Some(err);
    }

    pub fn record_call_us(&self, us: u64) {
        self.last_us.store(us, Ordering::Relaxed);
    }

    pub fn last_error(&self) -> Option<String> {
        self.last_error.lock().unwrap().clone()
    }
}

/// Snapshot returned synchronously by `tui.hot.kernels()` with zero per-frame IPC.
#[derive(Clone, Debug)]
pub struct KernelOverrideSnapshot {
    pub name: String,
    pub is_vm: bool,
    pub generation: u64,
    pub last_ms: f64,
    pub last_error: Option<String>,
}

/// Session-scoped registry of overridable host kernels (shared between TTY and worker threads).
#[derive(Default)]
pub struct KernelMetricsRegistry {
    entries: Mutex<BTreeMap<String, Arc<KernelMetricsEntry>>>,
}

impl KernelMetricsRegistry {
    pub fn entry(&self, name: &str) -> Arc<KernelMetricsEntry> {
        let mut g = self.entries.lock().unwrap();
        g.entry(name.to_string())
            .or_insert_with(|| Arc::new(KernelMetricsEntry::default()))
            .clone()
    }

    pub fn snapshot(&self) -> Vec<KernelOverrideSnapshot> {
        let g = self.entries.lock().unwrap();
        g.iter()
            .map(|(name, e)| KernelOverrideSnapshot {
                name: name.clone(),
                is_vm: e.is_vm.load(Ordering::Acquire),
                generation: e.generation.load(Ordering::Acquire),
                last_ms: e.last_us.load(Ordering::Relaxed) as f64 / 1000.0,
                last_error: e.last_error.lock().unwrap().clone(),
            })
            .collect()
    }
}

/// Asynchronous events emitted from the TS worker thread back to the terminal host thread.
#[derive(Clone, Debug)]
pub enum WorkerReloadEvent {
    StageResult {
        generation: u64,
        result: Result<(), Vec<ReloadDiagnostic>>,
    },
    RequestReload {
        req_id: u64,
    },
    RequestRollback {
        req_id: u64,
    },
    SetAutoReload {
        enabled: bool,
    },
    SetOverlay {
        mode: OverlayMode,
    },
    ResetKernel {
        req_id: u64,
        name: String,
    },
}

const OP_HOT_STATE: u16 = 1;
const OP_HOT_ON_COMMIT: u16 = 2;
const OP_HOT_DISPOSE: u16 = 3;
const OP_HOT_STATUS: u16 = 4;
const OP_HOT_ON_STATUS: u16 = 5;
const OP_HOT_SET_AUTO: u16 = 6;
const OP_HOT_APPLY: u16 = 7;
const OP_HOT_ROLLBACK: u16 = 8;
const OP_HOT_UNSUB_STATUS: u16 = 9;
const OP_WRAP_SET_TIMEOUT: u16 = 10;
const OP_WRAP_SET_INTERVAL: u16 = 11;
const OP_HOT_SET_OVERLAY: u16 = 12;
const OP_HOT_KERNELS: u16 = 13;
const OP_HOT_RESET_KERNEL: u16 = 14;

const PROMISE_REJECTED_STATE: u16 = 2;

struct HotReloadCtx {
    enabled: bool,
    active_gen: u64,
    staging: bool,
    status: ReloadStatus,
    r_hot_obj: usize,
    r_state_bag: usize,
    r_status_listeners: usize,
    r_unsub_fn: usize,
    disposers: HashMap<u64, Vec<HostRoot>>,
    on_commits: HashMap<u64, Vec<HostRoot>>,
    status_listener_gens: Vec<(u64, usize)>,
    pending_promises: HashMap<u64, HostRoot>,
    orig_set_timeout: Option<HostRoot>,
    orig_set_interval: Option<HostRoot>,
    orig_clear_timeout: Option<HostRoot>,
    orig_clear_interval: Option<HostRoot>,
    staging_timers: Vec<(bool, HostRoot)>,
    next_req_id: u64,
    event_tx: Sender<WorkerReloadEvent>,
    wake: Arc<dyn Fn() + Send + Sync>,
    kernel_metrics: Arc<KernelMetricsRegistry>,
}

thread_local! {
    static HOT_CTX: RefCell<Option<HotReloadCtx>> = const { RefCell::new(None) };
}

fn make_err(vm: &mut Vm, msg: &str) -> JsValue {
    let proto = vm.roots.intrinsics.error_proto;
    make_error_with_proto(vm, proto, "Error", msg)
}

fn alloc_str(vm: &mut Vm, s: &str) -> Result<JsValue, JsValue> {
    vm.alloc_str(s)
        .map(JsValue::from_string)
        .map_err(|_| make_err(vm, "out of memory allocating string"))
}

fn set_prop(vm: &mut Vm, obj_root: usize, key: &str, val: JsValue) -> Result<(), JsValue> {
    let r_val = vm.push_root(val);
    let atom = vm.roots.atoms.intern(key);
    let ptr = vm.root_at(obj_root).as_ptr().unwrap();
    let v = vm.root_at(r_val);
    let res = put_own_prop_unchecked(vm, ptr, atom, v)
        .map_err(|_| make_err(vm, "out of memory setting property"));
    vm.pop_roots(r_val);
    res
}

fn build_diag_obj(vm: &mut Vm, d: &ReloadDiagnostic) -> Result<JsValue, JsValue> {
    let proto = vm.roots.intrinsics.object_proto;
    let obj = alloc_object_with_proto(vm, proto, 6)
        .map_err(|_| make_err(vm, "OOM allocating ReloadDiagnostic"))?;
    let r = vm.push_root(JsValue::from_object(obj));
    if let Some(f) = &d.file {
        let v = alloc_str(vm, f)?;
        set_prop(vm, r, "file", v)?;
    }
    if let Some(l) = d.line {
        set_prop(vm, r, "line", JsValue::from_f64(f64::from(l)))?;
    }
    if let Some(c) = d.column {
        set_prop(vm, r, "column", JsValue::from_f64(f64::from(c)))?;
    }
    let id = alloc_str(vm, &d.id)?;
    set_prop(vm, r, "id", id)?;
    let msg = alloc_str(vm, &d.message)?;
    set_prop(vm, r, "message", msg)?;
    if let Some(fix) = &d.fix {
        let v = alloc_str(vm, fix)?;
        set_prop(vm, r, "fix", v)?;
    }
    let out = vm.root_at(r);
    vm.pop_roots(r);
    Ok(out)
}

fn build_diags_array(vm: &mut Vm, diags: &[ReloadDiagnostic]) -> Result<JsValue, JsValue> {
    let arr = alloc_array(vm, diags.len(), ElementsKind::PackedValues)
        .map_err(|_| make_err(vm, "OOM allocating diagnostics array"))?;
    let r_arr = vm.push_root(JsValue::from_object(arr));
    for d in diags {
        let item = build_diag_obj(vm, d)?;
        let ptr = vm.root_at(r_arr).as_ptr().unwrap();
        array_push(vm, ptr, item).map_err(|_| make_err(vm, "OOM pushing diagnostic"))?;
    }
    let out = vm.root_at(r_arr);
    vm.pop_roots(r_arr);
    Ok(out)
}

fn build_status_obj(vm: &mut Vm, st: &ReloadStatus) -> Result<JsValue, JsValue> {
    let proto = vm.roots.intrinsics.object_proto;
    let obj = alloc_object_with_proto(vm, proto, 10)
        .map_err(|_| make_err(vm, "OOM allocating ReloadStatus"))?;
    let r = vm.push_root(JsValue::from_object(obj));
    set_prop(vm, r, "enabled", JsValue::from_bool(st.enabled))?;
    set_prop(vm, r, "generation", JsValue::from_f64(st.generation as f64))?;
    set_prop(vm, r, "autoReload", JsValue::from_bool(st.auto_reload))?;
    let overlay = alloc_str(vm, st.overlay.as_str())?;
    set_prop(vm, r, "overlay", overlay)?;
    let phase = alloc_str(vm, st.phase.as_str())?;
    set_prop(vm, r, "phase", phase)?;
    set_prop(
        vm,
        r,
        "pendingContract",
        JsValue::from_bool(st.pending_contract),
    )?;
    set_prop(vm, r, "pendingTs", JsValue::from_bool(st.pending_ts))?;
    set_prop(vm, r, "canRollback", JsValue::from_bool(st.can_rollback))?;
    set_prop(
        vm,
        r,
        "reloadsInVm",
        JsValue::from_f64(st.reloads_in_vm as f64),
    )?;
    let last_err = match &st.last_error {
        Some(list) => build_diags_array(vm, list)?,
        None => JsValue::NULL,
    };
    set_prop(vm, r, "lastError", last_err)?;
    let out = vm.root_at(r);
    vm.pop_roots(r);
    Ok(out)
}

fn build_result_obj(vm: &mut Vm, res: &ReloadResult) -> Result<JsValue, JsValue> {
    let proto = vm.roots.intrinsics.object_proto;
    let obj = alloc_object_with_proto(vm, proto, 7)
        .map_err(|_| make_err(vm, "OOM allocating ReloadResult"))?;
    let r = vm.push_root(JsValue::from_object(obj));
    set_prop(vm, r, "ok", JsValue::from_bool(res.ok))?;
    set_prop(
        vm,
        r,
        "generation",
        JsValue::from_f64(res.generation as f64),
    )?;
    set_prop(vm, r, "rolledBack", JsValue::from_bool(res.rolled_back))?;
    let slots = alloc_array(vm, res.reset_slots.len(), ElementsKind::PackedValues)
        .map_err(|_| make_err(vm, "OOM allocating resetSlots"))?;
    let r_slots = vm.push_root(JsValue::from_object(slots));
    for name in &res.reset_slots {
        let s = alloc_str(vm, name)?;
        let ptr = vm.root_at(r_slots).as_ptr().unwrap();
        array_push(vm, ptr, s).map_err(|_| make_err(vm, "OOM pushing resetSlot"))?;
    }
    let slots_val = vm.root_at(r_slots);
    vm.pop_roots(r_slots);
    set_prop(vm, r, "resetSlots", slots_val)?;
    set_prop(vm, r, "routeReset", JsValue::from_bool(res.route_reset))?;
    set_prop(
        vm,
        r,
        "durationMs",
        JsValue::from_f64(f64::from(res.duration_ms)),
    )?;
    let diags = build_diags_array(vm, &res.diagnostics)?;
    set_prop(vm, r, "diagnostics", diags)?;
    let out = vm.root_at(r);
    vm.pop_roots(r);
    Ok(out)
}

fn dispatch_hot_native(
    vm: &mut Vm,
    _this: JsValue,
    args: &[JsValue],
    op: u16,
) -> Result<JsValue, JsValue> {
    match op {
        OP_HOT_STATE => {
            let key_arg = args.first().copied().unwrap_or(JsValue::UNDEFINED);
            let init_fn = args.get(1).copied().unwrap_or(JsValue::UNDEFINED);
            let migrate_fn = args.get(2).copied().unwrap_or(JsValue::UNDEFINED);
            let r_init = vm.push_root(init_fn);
            let r_mig = vm.push_root(migrate_fn);
            let key = match to_string_val(vm, key_arg) {
                Ok(k) => k,
                Err(e) => {
                    vm.pop_roots(r_init);
                    return Err(e);
                }
            };
            let r_bag = HOT_CTX.with(|c| c.borrow().as_ref().expect("HOT_CTX").r_state_bag);
            let a_key = vm.roots.atoms.intern(&key);
            let existing = get_prop_by_atom(vm, vm.root_at(r_bag), a_key);
            if !existing.is_undefined() {
                let mig = vm.root_at(r_mig);
                if mig.is_object() {
                    let r_ex = vm.push_root(existing);
                    let res = vm.call_value(mig, JsValue::UNDEFINED, &[vm.root_at(r_ex)]);
                    match res {
                        Ok(migrated) => {
                            let _ = set_prop(vm, r_bag, &key, migrated);
                            let a_after = vm.roots.atoms.intern(&key);
                            let out = get_prop_by_atom(vm, vm.root_at(r_bag), a_after);
                            vm.pop_roots(r_init);
                            return Ok(out);
                        }
                        Err(exc) => {
                            vm.pop_roots(r_init);
                            return Err(exc);
                        }
                    }
                }
                vm.pop_roots(r_init);
                return Ok(existing);
            }
            let init = vm.root_at(r_init);
            if !init.is_object() {
                vm.pop_roots(r_init);
                return Err(make_err(vm, "tui.hot.state(key, init) requires a function"));
            }
            let created = match vm.call_value(init, JsValue::UNDEFINED, &[]) {
                Ok(v) => v,
                Err(exc) => {
                    vm.pop_roots(r_init);
                    return Err(exc);
                }
            };
            let r_created = vm.push_root(created);
            set_prop(vm, r_bag, &key, vm.root_at(r_created))?;
            let out = vm.root_at(r_created);
            vm.pop_roots(r_init);
            Ok(out)
        }

        OP_HOT_ON_COMMIT => {
            let cb = args.first().copied().unwrap_or(JsValue::UNDEFINED);
            if !cb.is_object() {
                return Err(make_err(vm, "tui.hot.onCommit(cb) requires a function"));
            }
            let (enabled, staging, active_gen) = HOT_CTX.with(|c| {
                let b = c.borrow();
                let ctx = b.as_ref().expect("HOT_CTX");
                (ctx.enabled, ctx.staging, ctx.active_gen)
            });
            if !enabled || !staging {
                // Initial boot (`gen == 0`) or release mode: invoke immediately.
                let r_cb = vm.push_root(cb);
                let res = vm.call_value(vm.root_at(r_cb), JsValue::UNDEFINED, &[]);
                vm.pop_roots(r_cb);
                res?;
                return Ok(JsValue::UNDEFINED);
            }
            let root = vm.pin_host_root(cb, active_gen as u32);
            HOT_CTX.with(|c| {
                if let Some(ctx) = c.borrow_mut().as_mut() {
                    ctx.on_commits.entry(active_gen).or_default().push(root);
                }
            });
            Ok(JsValue::UNDEFINED)
        }

        OP_HOT_DISPOSE => {
            let cb = args.first().copied().unwrap_or(JsValue::UNDEFINED);
            if !cb.is_object() {
                return Err(make_err(vm, "tui.hot.dispose(cb) requires a function"));
            }
            let (enabled, active_gen) = HOT_CTX.with(|c| {
                let b = c.borrow();
                let ctx = b.as_ref().expect("HOT_CTX");
                (ctx.enabled, ctx.active_gen)
            });
            if !enabled {
                return Ok(JsValue::UNDEFINED);
            }
            let root = vm.pin_host_root(cb, active_gen as u32);
            HOT_CTX.with(|c| {
                if let Some(ctx) = c.borrow_mut().as_mut() {
                    ctx.disposers.entry(active_gen).or_default().push(root);
                }
            });
            Ok(JsValue::UNDEFINED)
        }

        OP_HOT_STATUS => {
            let st = HOT_CTX.with(|c| c.borrow().as_ref().expect("HOT_CTX").status.clone());
            build_status_obj(vm, &st)
        }

        OP_HOT_ON_STATUS => {
            let cb = args.first().copied().unwrap_or(JsValue::UNDEFINED);
            if !cb.is_object() {
                return Err(make_err(vm, "tui.hot.onStatus(cb) requires a function"));
            }
            let (enabled, active_gen, r_arr, r_unsub) = HOT_CTX.with(|c| {
                let b = c.borrow();
                let ctx = b.as_ref().expect("HOT_CTX");
                (
                    ctx.enabled,
                    ctx.active_gen,
                    ctx.r_status_listeners,
                    ctx.r_unsub_fn,
                )
            });
            if !enabled {
                return Ok(vm.root_at(r_unsub));
            }
            let r_cb = vm.push_root(cb);
            let arr_ptr = vm.root_at(r_arr).as_ptr().unwrap();
            let idx = array_len(vm, arr_ptr);
            let cb_val = vm.root_at(r_cb);
            array_push(vm, arr_ptr, cb_val)
                .map_err(|_| make_err(vm, "OOM pushing status listener"))?;
            vm.pop_roots(r_cb);
            HOT_CTX.with(|c| {
                if let Some(ctx) = c.borrow_mut().as_mut() {
                    ctx.status_listener_gens.push((active_gen, idx));
                }
            });
            let a_bind = vm.roots.atoms.intern("bind");
            let unsub_fn = vm.root_at(r_unsub);
            let bind_fn = get_prop_by_atom(vm, unsub_fn, a_bind);
            vm.call_value(
                bind_fn,
                unsub_fn,
                &[JsValue::UNDEFINED, JsValue::from_f64(idx as f64)],
            )
        }

        OP_HOT_UNSUB_STATUS => {
            let idx = args.first().and_then(|v| v.as_f64()).unwrap_or(-1.0);
            if idx >= 0.0 {
                let r_arr = HOT_CTX.with(|c| c.borrow().as_ref().map(|ctx| ctx.r_status_listeners));
                if let Some(r_arr) = r_arr
                    && let Some(ptr) = vm.root_at(r_arr).as_ptr()
                {
                    let _ = array_delete(vm, ptr, idx as usize);
                }
            }
            Ok(JsValue::UNDEFINED)
        }

        OP_HOT_SET_AUTO => {
            let val = args.first().copied().unwrap_or(JsValue::UNDEFINED);
            let enabled_flag = val
                .as_bool()
                .unwrap_or(!val.is_null() && !val.is_undefined());
            HOT_CTX.with(|c| {
                if let Some(ctx) = c.borrow_mut().as_mut()
                    && ctx.enabled
                {
                    ctx.status.auto_reload = enabled_flag;
                    let _ = ctx.event_tx.send(WorkerReloadEvent::SetAutoReload {
                        enabled: enabled_flag,
                    });
                    (ctx.wake)();
                }
            });
            Ok(JsValue::UNDEFINED)
        }

        OP_HOT_SET_OVERLAY => {
            let raw = to_string_val(vm, args.first().copied().unwrap_or(JsValue::UNDEFINED))
                .map_err(|_| {
                    make_err(
                        vm,
                        "tui.hot.setOverlay expects \"auto\", \"errors-only\", or \"off\"",
                    )
                })?;
            let mode = OverlayMode::parse_strict(&raw).map_err(|e| make_err(vm, &e))?;
            HOT_CTX.with(|c| {
                let mut b = c.borrow_mut();
                let ctx = b.as_mut().expect("HOT_CTX");
                if ctx.enabled {
                    ctx.status.overlay = mode;
                    let _ = ctx.event_tx.send(WorkerReloadEvent::SetOverlay { mode });
                    (ctx.wake)();
                }
            });
            Ok(JsValue::UNDEFINED)
        }

        OP_HOT_KERNELS => {
            let (enabled, reg) = HOT_CTX.with(|c| {
                let b = c.borrow();
                let ctx = b.as_ref().expect("HOT_CTX");
                (ctx.enabled, ctx.kernel_metrics.clone())
            });
            let snaps = if enabled { reg.snapshot() } else { Vec::new() };
            let arr = alloc_array(vm, snaps.len(), ElementsKind::PackedValues)
                .map_err(|_| make_err(vm, "OOM allocating kernels array"))?;
            let r_arr = vm.push_root(JsValue::from_object(arr));
            let proto = vm.roots.intrinsics.object_proto;
            for snap in snaps {
                let obj = alloc_object_with_proto(vm, proto, 5)
                    .map_err(|_| make_err(vm, "OOM allocating KernelOverrideStatus"))?;
                let r_obj = vm.push_root(JsValue::from_object(obj));
                let name_v = alloc_str(vm, &snap.name)?;
                set_prop(vm, r_obj, "name", name_v)?;
                let mode_v = alloc_str(vm, if snap.is_vm { "vm" } else { "aot" })?;
                set_prop(vm, r_obj, "mode", mode_v)?;
                set_prop(
                    vm,
                    r_obj,
                    "generation",
                    JsValue::from_f64(snap.generation as f64),
                )?;
                set_prop(vm, r_obj, "lastMs", JsValue::from_f64(snap.last_ms))?;
                let err_v = match &snap.last_error {
                    Some(e) => alloc_str(vm, e)?,
                    None => JsValue::NULL,
                };
                set_prop(vm, r_obj, "lastError", err_v)?;
                let item = vm.root_at(r_obj);
                vm.pop_roots(r_obj);
                let arr_ptr = vm.root_at(r_arr).as_ptr().unwrap();
                array_push(vm, arr_ptr, item)
                    .map_err(|_| make_err(vm, "OOM pushing kernel status"))?;
            }
            let out = vm.root_at(r_arr);
            vm.pop_roots(r_arr);
            Ok(out)
        }

        OP_HOT_RESET_KERNEL => {
            let enabled = HOT_CTX.with(|c| c.borrow().as_ref().expect("HOT_CTX").enabled);
            let name = to_string_val(vm, args.first().copied().unwrap_or(JsValue::UNDEFINED))
                .unwrap_or_default();
            let promise = alloc_promise(vm).map_err(|_| make_err(vm, "OOM allocating Promise"))?;
            let p_val = JsValue::from_object(promise);
            let r_p = vm.push_root(p_val);
            if !enabled {
                let err = make_err(vm, "hot reload disabled in release build");
                let p_ptr = vm.root_at(r_p).as_ptr().unwrap();
                let _ = settle_promise(vm, p_ptr, PROMISE_REJECTED_STATE, err);
                let out = vm.root_at(r_p);
                vm.pop_roots(r_p);
                return Ok(out);
            }
            let req_id = HOT_CTX.with(|c| {
                let mut b = c.borrow_mut();
                let ctx = b.as_mut().expect("HOT_CTX");
                let id = ctx.next_req_id;
                ctx.next_req_id += 1;
                id
            });
            let pinned = vm.pin_host_root(vm.root_at(r_p), req_id as u32);
            HOT_CTX.with(|c| {
                let mut b = c.borrow_mut();
                let ctx = b.as_mut().expect("HOT_CTX");
                ctx.pending_promises.insert(req_id, pinned);
                let _ = ctx
                    .event_tx
                    .send(WorkerReloadEvent::ResetKernel { req_id, name });
                (ctx.wake)();
            });
            let out = vm.root_at(r_p);
            vm.pop_roots(r_p);
            Ok(out)
        }

        OP_HOT_APPLY | OP_HOT_ROLLBACK => {
            let enabled = HOT_CTX.with(|c| c.borrow().as_ref().expect("HOT_CTX").enabled);
            let promise = alloc_promise(vm).map_err(|_| make_err(vm, "OOM allocating Promise"))?;
            let p_val = JsValue::from_object(promise);
            let r_p = vm.push_root(p_val);
            if !enabled {
                let err = make_err(vm, "hot reload disabled in release build");
                let p_ptr = vm.root_at(r_p).as_ptr().unwrap();
                let _ = settle_promise(vm, p_ptr, PROMISE_REJECTED_STATE, err);
                let out = vm.root_at(r_p);
                vm.pop_roots(r_p);
                return Ok(out);
            }
            let req_id = HOT_CTX.with(|c| {
                let mut b = c.borrow_mut();
                let ctx = b.as_mut().expect("HOT_CTX");
                let id = ctx.next_req_id;
                ctx.next_req_id += 1;
                id
            });
            let pinned = vm.pin_host_root(vm.root_at(r_p), req_id as u32);
            HOT_CTX.with(|c| {
                let mut b = c.borrow_mut();
                let ctx = b.as_mut().expect("HOT_CTX");
                ctx.pending_promises.insert(req_id, pinned);
                let ev = if op == OP_HOT_APPLY {
                    WorkerReloadEvent::RequestReload { req_id }
                } else {
                    WorkerReloadEvent::RequestRollback { req_id }
                };
                let _ = ctx.event_tx.send(ev);
                (ctx.wake)();
            });
            let out = vm.root_at(r_p);
            vm.pop_roots(r_p);
            Ok(out)
        }

        OP_WRAP_SET_TIMEOUT | OP_WRAP_SET_INTERVAL => {
            let is_interval = op == OP_WRAP_SET_INTERVAL;
            let (orig_fn_opt, staging, active_gen) = HOT_CTX.with(|c| {
                let b = c.borrow();
                let ctx = b.as_ref().expect("HOT_CTX");
                let r = if is_interval {
                    ctx.orig_set_interval.as_ref()
                } else {
                    ctx.orig_set_timeout.as_ref()
                };
                (
                    r.and_then(|hr| vm.read_host_root(hr)),
                    ctx.staging,
                    ctx.active_gen,
                )
            });
            let Some(orig_fn) = orig_fn_opt else {
                return Err(make_err(vm, "timer native not installed"));
            };
            let res = vm.call_value(orig_fn, JsValue::UNDEFINED, args)?;
            if staging {
                let id_root = vm.pin_host_root(res, active_gen as u32);
                HOT_CTX.with(|c| {
                    if let Some(ctx) = c.borrow_mut().as_mut() {
                        ctx.staging_timers.push((is_interval, id_root));
                    }
                });
            }
            Ok(res)
        }

        _ => Ok(JsValue::UNDEFINED),
    }
}

/// Attach `globalThis.tui.hot` onto `globalThis.tui` (both fresh-module boot and `--snapshot`).
pub fn install_hot_reload_api(
    vm: &mut Vm,
    enabled: bool,
    event_tx: Sender<WorkerReloadEvent>,
    wake: Arc<dyn Fn() + Send + Sync>,
    kernel_metrics: Arc<KernelMetricsRegistry>,
) -> Result<(), String> {
    let mod_id = register_named_external_native(vm, "exact-tui-stub/hot", dispatch_hot_native);
    let obj_proto = vm.roots.intrinsics.object_proto;

    let state_bag = alloc_object_with_proto(vm, obj_proto, 8)
        .map_err(|_| "OOM allocating tui.hot state bag".to_string())?;
    let r_state_bag = vm.push_root(JsValue::from_object(state_bag));

    let status_listeners = alloc_array(vm, 0, ElementsKind::PackedValues)
        .map_err(|_| "OOM allocating tui.hot status listeners".to_string())?;
    let r_status_listeners = vm.push_root(JsValue::from_object(status_listeners));

    let unsub = alloc_external_native_fn(vm, "__tuiHotUnsub", mod_id, OP_HOT_UNSUB_STATUS)
        .map_err(|_| "OOM allocating __tuiHotUnsub".to_string())?;
    let r_unsub_fn = vm.push_root(JsValue::from_object(unsub));

    let hot_obj = alloc_object_with_proto(vm, obj_proto, 13)
        .map_err(|_| "OOM allocating tui.hot".to_string())?;
    let r_hot_obj = vm.push_root(JsValue::from_object(hot_obj));
    set_prop(vm, r_hot_obj, "enabled", JsValue::from_bool(enabled))
        .map_err(|_| "failed setting tui.hot.enabled".to_string())?;
    set_prop(vm, r_hot_obj, "generation", JsValue::from_f64(0.0))
        .map_err(|_| "failed setting tui.hot.generation".to_string())?;

    for (name, op) in [
        ("state", OP_HOT_STATE),
        ("onCommit", OP_HOT_ON_COMMIT),
        ("dispose", OP_HOT_DISPOSE),
        ("status", OP_HOT_STATUS),
        ("onStatus", OP_HOT_ON_STATUS),
        ("setAutoReload", OP_HOT_SET_AUTO),
        ("setOverlay", OP_HOT_SET_OVERLAY),
        ("apply", OP_HOT_APPLY),
        ("rollback", OP_HOT_ROLLBACK),
        ("kernels", OP_HOT_KERNELS),
        ("resetKernel", OP_HOT_RESET_KERNEL),
    ] {
        let f = alloc_external_native_fn(vm, name, mod_id, op)
            .map_err(|_| format!("OOM allocating tui.hot.{name}"))?;
        set_prop(vm, r_hot_obj, name, JsValue::from_object(f))
            .map_err(|_| format!("failed setting tui.hot.{name}"))?;
    }

    // Attach onto `globalThis.tui` (which `install_surface_tui_api` already created).
    let a_tui = vm.roots.atoms.intern("tui");
    let g = vm.roots.intrinsics.global_obj;
    let tui_val = get_prop_by_atom(vm, JsValue::from_object(g), a_tui);
    let r_tui = if tui_val.is_object() {
        vm.push_root(tui_val)
    } else {
        let obj = alloc_object_with_proto(vm, obj_proto, 4)
            .map_err(|_| "OOM allocating globalThis.tui".to_string())?;
        let r = vm.push_root(JsValue::from_object(obj));
        let a_tui2 = vm.roots.atoms.intern("tui");
        let v = vm.root_at(r);
        put_own_prop_unchecked(vm, g, a_tui2, v)
            .map_err(|_| "OOM assigning globalThis.tui".to_string())?;
        r
    };
    set_prop(vm, r_tui, "hot", vm.root_at(r_hot_obj))
        .map_err(|_| "failed setting tui.hot".to_string())?;
    vm.pop_roots(r_tui);

    let status = ReloadStatus {
        enabled,
        ..ReloadStatus::default()
    };
    HOT_CTX.with(|c| {
        *c.borrow_mut() = Some(HotReloadCtx {
            enabled,
            active_gen: 0,
            staging: false,
            status,
            r_hot_obj,
            r_state_bag,
            r_status_listeners,
            r_unsub_fn,
            disposers: HashMap::new(),
            on_commits: HashMap::new(),
            status_listener_gens: Vec::new(),
            pending_promises: HashMap::new(),
            orig_set_timeout: None,
            orig_set_interval: None,
            orig_clear_timeout: None,
            orig_clear_interval: None,
            staging_timers: Vec::new(),
            next_req_id: 1,
            event_tx,
            wake,
            kernel_metrics,
        });
    });
    Ok(())
}

pub fn clear_hot_reload_api() {
    HOT_CTX.with(|c| {
        *c.borrow_mut() = None;
    });
}

/// Update generation counter & staging guard inside `HOT_CTX` and `globalThis.__ibex_tui_staging`.
/// When committing (`!staging`), also updates `tui.hot.generation` and `status.generation`
/// synchronously so `tui.hot.onCommit` callbacks observe the new generation immediately.
pub fn set_hot_reload_staging(vm: &mut Vm, active_gen: u64, staging: bool) {
    let r_hot_obj = HOT_CTX.with(|c| {
        let mut b = c.borrow_mut();
        let ctx = b.as_mut()?;
        ctx.active_gen = active_gen;
        ctx.staging = staging;
        if !staging {
            ctx.status.generation = active_gen;
        }
        Some(ctx.r_hot_obj)
    });
    if !staging && let Some(r_hot_obj) = r_hot_obj {
        let _ = set_prop(
            vm,
            r_hot_obj,
            "generation",
            JsValue::from_f64(active_gen as f64),
        );
    }
    let g = vm.roots.intrinsics.global_obj;
    let a = vm.roots.atoms.intern("__ibex_tui_staging");
    let _ = put_own_prop_unchecked(vm, g, a, JsValue::from_bool(staging));
}

/// Update visible `tui.hot.generation` after a Plan-only reload without touching TS disposer buckets.
pub fn set_hot_reload_visible_generation(vm: &mut Vm, generation: u64) {
    let r_hot_obj = HOT_CTX.with(|c| {
        let mut b = c.borrow_mut();
        let ctx = b.as_mut()?;
        ctx.status.generation = generation;
        Some(ctx.r_hot_obj)
    });
    if let Some(r_hot_obj) = r_hot_obj {
        let _ = set_prop(
            vm,
            r_hot_obj,
            "generation",
            JsValue::from_f64(generation as f64),
        );
    }
}

/// Wrap `setTimeout` and `setInterval` natively (zero `eval`/`Function`, lockdown-safe)
/// so timers created during `StageReload` (`staging == true`) are cancelled automatically
/// if staging throws or aborts (`LLP 1211.003` D5).
#[cfg(feature = "dev-reload")]
pub fn install_staging_timer_guard(vm: &mut Vm) {
    let g = vm.roots.intrinsics.global_obj;
    let get_g = |vm: &mut Vm, name: &str| {
        let a = vm.roots.atoms.intern(name);
        let v = get_prop_by_atom(vm, JsValue::from_object(g), a);
        v.is_object().then(|| vm.pin_host_root(v, 0))
    };
    let orig_st = get_g(vm, "setTimeout");
    let orig_si = get_g(vm, "setInterval");
    let orig_ct = get_g(vm, "clearTimeout");
    let orig_ci = get_g(vm, "clearInterval");

    let mod_id =
        register_named_external_native(vm, "exact-tui-stub/hot-timer", dispatch_hot_native);
    if orig_st.is_some()
        && let Ok(f) = alloc_external_native_fn(vm, "setTimeout", mod_id, OP_WRAP_SET_TIMEOUT)
    {
        let a = vm.roots.atoms.intern("setTimeout");
        let _ = put_own_prop_unchecked(vm, g, a, JsValue::from_object(f));
    }
    if orig_si.is_some()
        && let Ok(f) = alloc_external_native_fn(vm, "setInterval", mod_id, OP_WRAP_SET_INTERVAL)
    {
        let a = vm.roots.atoms.intern("setInterval");
        let _ = put_own_prop_unchecked(vm, g, a, JsValue::from_object(f));
    }
    HOT_CTX.with(|c| {
        if let Some(ctx) = c.borrow_mut().as_mut() {
            ctx.orig_set_timeout = orig_st;
            ctx.orig_set_interval = orig_si;
            ctx.orig_clear_timeout = orig_ct;
            ctx.orig_clear_interval = orig_ci;
        }
    });
}

/// Cancel all timers registered while staging `new_ibc` (called on staging error/abort).
pub fn cancel_staging_timers(vm: &mut Vm) {
    let timers = HOT_CTX.with(|c| {
        c.borrow_mut()
            .as_mut()
            .map(|ctx| std::mem::take(&mut ctx.staging_timers))
            .unwrap_or_default()
    });
    for (is_interval, id_root) in timers {
        if let Some(id_val) = vm.read_host_root(&id_root) {
            let clear_fn = HOT_CTX.with(|c| {
                let b = c.borrow();
                let ctx = b.as_ref()?;
                let hr = if is_interval {
                    ctx.orig_clear_interval.as_ref()?
                } else {
                    ctx.orig_clear_timeout.as_ref()?
                };
                vm.read_host_root(hr)
            });
            if let Some(clear_fn) = clear_fn {
                let _ = vm.call_value(clear_fn, JsValue::UNDEFINED, &[id_val]);
            }
        }
        vm.unpin_host_root(id_root);
    }
}

/// Clear the staging timer buffer on successful commit (leaving committed timers running).
pub fn commit_staging_timers(vm: &mut Vm) {
    let timers = HOT_CTX.with(|c| {
        c.borrow_mut()
            .as_mut()
            .map(|ctx| std::mem::take(&mut ctx.staging_timers))
            .unwrap_or_default()
    });
    for (_, id_root) in timers {
        vm.unpin_host_root(id_root);
    }
}

/// Run all `tui.hot.dispose` callbacks for `target_gen` in LIFO order (try/catch isolated),
/// drop any uncommitted `onCommit` hooks for `target_gen`, and remove `target_gen` `onStatus`
/// listeners (`LLP 1211.003` D5).
pub fn dispose_hot_gen(vm: &mut Vm, target_gen: u64, logs: &Mutex<Vec<(bool, String)>>) {
    let (disposers, on_commits, status_indices, r_arr) = HOT_CTX.with(|c| {
        let mut b = c.borrow_mut();
        let Some(ctx) = b.as_mut() else {
            return (Vec::new(), Vec::new(), Vec::new(), None);
        };
        let d = ctx.disposers.remove(&target_gen).unwrap_or_default();
        let oc = ctx.on_commits.remove(&target_gen).unwrap_or_default();
        let mut s_idx = Vec::new();
        ctx.status_listener_gens.retain(|&(g, idx)| {
            if g == target_gen {
                s_idx.push(idx);
                false
            } else {
                true
            }
        });
        (d, oc, s_idx, Some(ctx.r_status_listeners))
    });
    for root in on_commits {
        vm.unpin_host_root(root);
    }
    if let Some(r_arr) = r_arr
        && let Some(ptr) = vm.root_at(r_arr).as_ptr()
    {
        for idx in status_indices {
            let _ = array_delete(vm, ptr, idx);
        }
    }
    for root in disposers.into_iter().rev() {
        if let Some(cb) = vm.read_host_root(&root)
            && cb.is_object()
        {
            let r_cb = vm.push_root(cb);
            if let Err(exc) = vm.call_value(vm.root_at(r_cb), JsValue::UNDEFINED, &[]) {
                let report = vm.inspect_thrown(exc);
                logs.lock().unwrap().push((
                    true,
                    format!("tui.hot.dispose error:\n{}\n", report.format_with_stack()),
                ));
            }
            vm.pop_roots(r_cb);
        }
        vm.unpin_host_root(root);
    }
}

/// Invoke `tui.hot.onCommit` callbacks registered for `target_gen` after commit.
pub fn run_on_commit_for_gen(vm: &mut Vm, target_gen: u64, logs: &Mutex<Vec<(bool, String)>>) {
    let hooks = HOT_CTX.with(|c| {
        c.borrow_mut()
            .as_mut()
            .and_then(|ctx| ctx.on_commits.remove(&target_gen))
            .unwrap_or_default()
    });
    for root in hooks {
        if let Some(cb) = vm.read_host_root(&root)
            && cb.is_object()
        {
            let r_cb = vm.push_root(cb);
            if let Err(exc) = vm.call_value(vm.root_at(r_cb), JsValue::UNDEFINED, &[]) {
                let report = vm.inspect_thrown(exc);
                logs.lock().unwrap().push((
                    true,
                    format!("tui.hot.onCommit error:\n{}\n", report.format_with_stack()),
                ));
            }
            vm.pop_roots(r_cb);
        }
        vm.unpin_host_root(root);
    }
}

/// Update `tui.hot.generation` / `status()` and notify all active `tui.hot.onStatus` listeners.
pub fn dispatch_reload_status(
    vm: &mut Vm,
    status: ReloadStatus,
    logs: &Mutex<Vec<(bool, String)>>,
) {
    let Some((r_hot_obj, r_arr)) = HOT_CTX.with(|c| {
        let mut b = c.borrow_mut();
        let ctx = b.as_mut()?;
        ctx.status = status.clone();
        Some((ctx.r_hot_obj, ctx.r_status_listeners))
    }) else {
        return;
    };
    let _ = set_prop(
        vm,
        r_hot_obj,
        "generation",
        JsValue::from_f64(status.generation as f64),
    );
    let Ok(st_val) = build_status_obj(vm, &status) else {
        return;
    };
    let r_arg = vm.push_root(st_val);
    let Some(arr_ptr) = vm.root_at(r_arr).as_ptr() else {
        vm.pop_roots(r_arg);
        return;
    };
    let len = array_len(vm, arr_ptr);
    for i in 0..len {
        let Some(ptr) = vm.root_at(r_arr).as_ptr() else {
            break;
        };
        let cb = array_get(vm, ptr, i);
        if !cb.is_object() {
            continue;
        }
        let r_cb = vm.push_root(cb);
        if let Err(exc) = vm.call_value(vm.root_at(r_cb), JsValue::UNDEFINED, &[vm.root_at(r_arg)])
        {
            let report = vm.inspect_thrown(exc);
            logs.lock().unwrap().push((
                true,
                format!("tui.hot.onStatus error:\n{}\n", report.format_with_stack()),
            ));
        }
        vm.pop_roots(r_cb);
    }
    vm.pop_roots(r_arg);
}

/// Resolve a `HostRoot`-pinned `Promise` returned by `tui.hot.apply()` or `tui.hot.rollback()`.
pub fn settle_reload_request(
    vm: &mut Vm,
    req_id: u64,
    result: &ReloadResult,
    logs: &Mutex<Vec<(bool, String)>>,
) {
    let Some(root) = HOT_CTX.with(|c| {
        c.borrow_mut()
            .as_mut()
            .and_then(|ctx| ctx.pending_promises.remove(&req_id))
    }) else {
        return;
    };
    if let Some(p_val) = vm.read_host_root(&root)
        && let Some(p_ptr) = p_val.as_ptr()
    {
        let r_p = vm.push_root(p_val);
        match build_result_obj(vm, result) {
            Ok(res_val) => {
                let live_p = vm.root_at(r_p).as_ptr().unwrap_or(p_ptr);
                let _ = resolve_promise(vm, live_p, res_val);
            }
            Err(_) => {
                logs.lock()
                    .unwrap()
                    .push((true, "OOM resolving tui.hot.apply() Promise\n".into()));
            }
        }
        vm.pop_roots(r_p);
    }
    vm.unpin_host_root(root);
}

/// Return the compiled-in profile of this stub binary (`"sqlite"`, `"net"`, or `"crypto"`).
pub fn current_stub_profile() -> &'static str {
    if cfg!(feature = "sqlite") {
        "sqlite"
    } else if cfg!(feature = "net") {
        "net"
    } else {
        "crypto"
    }
}

/// Bounded 8-entry pure-artifact Generation Ring (zero GC roots, `LLP 1211.003` D7).
#[cfg(feature = "dev-reload")]
pub struct GenerationEntry {
    pub generation: u64,
    pub plan_bytes: Arc<[u8]>,
    pub ibc_bytes: Arc<[u8]>,
}

#[cfg(feature = "dev-reload")]
pub struct GenerationRing {
    entries: VecDeque<GenerationEntry>,
    cap: usize,
}

#[cfg(feature = "dev-reload")]
pub type GenerationTuple = (u64, Arc<[u8]>, Arc<[u8]>);

#[cfg(feature = "dev-reload")]
impl GenerationRing {
    pub fn new(cap: usize) -> Self {
        Self {
            entries: VecDeque::with_capacity(cap.max(2)),
            cap: cap.max(2),
        }
    }

    pub fn push(&mut self, generation: u64, plan_bytes: Arc<[u8]>, ibc_bytes: Arc<[u8]>) {
        self.entries.push_back(GenerationEntry {
            generation,
            plan_bytes,
            ibc_bytes,
        });
        while self.entries.len() > self.cap {
            self.entries.pop_front();
        }
    }

    pub fn current(&self) -> Option<&GenerationEntry> {
        self.entries.back()
    }

    pub fn can_rollback(&self) -> bool {
        self.entries.len() >= 2
    }

    /// Pop the current (top) entry and return a clone of the previous known-good generation.
    pub fn pop_to_previous(&mut self) -> Option<GenerationTuple> {
        if self.entries.len() < 2 {
            return None;
        }
        let _ = self.entries.pop_back();
        let prev = self.entries.back()?;
        Some((
            prev.generation,
            prev.plan_bytes.clone(),
            prev.ibc_bytes.clone(),
        ))
    }
}

/// Portable non-blocking framed Unix `socketpair` transport (`LLP 1211.003` D1, §3).
#[cfg(all(unix, feature = "dev-reload"))]
pub use crate::ipc;
