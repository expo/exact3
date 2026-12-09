//! Interactive dev live-reload driver for `exact-tui-stub` (`LLP 1211.003` D4–D8).
//!
//! Compiled strictly behind `#[cfg(all(unix, feature = "dev-reload"))]`; shipping
//! `IBEXBIN1` binaries link zero code from this module (P9, LLP 1172.010 E9).

use crate::ipc::{ControlMsg, ReloadSocket};
use crate::kernel_override::VmRasterKernelOverride;
use crate::reload::{
    GenerationRing, OverlayMode, ReloadDiagnostic, ReloadPhase, ReloadResult, ReloadStatus,
    WorkerReloadEvent, current_stub_profile,
};
use crate::worker::TsWorkerBridge;
use exact_plan::Plan;
use exact_terminal::grid::Grid;
use exact_terminal::inline::Inline;
use exact_terminal::keys::Key;
use exact_terminal::reload::{OverlayTone, ReloadReport, StagedPlanReload, render_overlay_grid};
use exact_terminal::term::InteractiveDriver;
use exact_terminal::{Host, Mode};
use std::collections::{BTreeMap, VecDeque};
use std::os::fd::RawFd;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

const PROBATION_WINDOW: Duration = Duration::from_millis(500);
const STAGE_TIMEOUT: Duration = Duration::from_secs(3);
const TOAST_DURATION: Duration = Duration::from_millis(1800);

fn profile_rank(p: &str) -> u8 {
    match p {
        "sqlite" => 3,
        "net" => 2,
        _ => 1,
    }
}

fn profile_compatible(running: &str, required: &str) -> bool {
    profile_rank(running) >= profile_rank(required)
}

/// Shared payload carried cleanly from staging -> interaction-idle -> commit.
struct PendingSwap {
    seq: u64,
    generation: u64,
    req_ids: Vec<u64>,
    started: Instant,
    staged_plan: Option<StagedPlanReload>,
    effective_plan: Plan,
    plan_bytes: Arc<[u8]>,
    ibc_bytes: Arc<[u8]>,
    has_ts: bool,
    is_rollback: bool,
    rollback_cause: Option<Vec<ReloadDiagnostic>>,
}

enum DriverState {
    Idle,
    Staging {
        swap: PendingSwap,
        deadline: Instant,
    },
    WaitingIdle(PendingSwap),
    Probation {
        seq: u64,
        generation: u64,
        req_ids: Vec<u64>,
        started: Instant,
        deadline: Instant,
        report: ReloadReport,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum UndoTarget {
    App,
    Kernel(String),
}

struct KernelStageOutcome {
    seq: u64,
    name: String,
    generation: u64,
    ibc_bytes: Arc<[u8]>,
    is_rollback: bool,
    started: Instant,
    result: Result<Arc<VmRasterKernelOverride>, ReloadDiagnostic>,
}

/// Interactive terminal driver managing the inherited supervisor `socketpair`, coordinated
/// Contract + TS swaps, 500 ms probation auto-rollback, 8-entry Generation Ring, live VM
/// kernel overrides (`LLP 1211.004`), host diagnostic overlay, and `Ctrl+Alt+Z`/`R`/`D` + `SIGUSR2`.
pub struct DevReloadDriver {
    sock: ReloadSocket,
    ring: GenerationRing,
    next_generation: u64,
    status: ReloadStatus,
    supervisor_status: Option<(ReloadPhase, Vec<ReloadDiagnostic>)>,
    state: DriverState,
    queued_bundle: Option<ControlMsg>,
    pending_req_ids: Vec<u64>,
    kernel_stage_tx: Sender<KernelStageOutcome>,
    kernel_stage_rx: Receiver<KernelStageOutcome>,
    active_raster_kernel: Option<Arc<VmRasterKernelOverride>>,
    kernel_rings: BTreeMap<String, VecDeque<Option<Arc<[u8]>>>>,
    kernel_gen_counter: u64,
    kernel_errors: BTreeMap<String, Vec<ReloadDiagnostic>>,
    undo_stack: VecDeque<UndoTarget>,
    show_details: bool,
    overlay_gen: u64,
    toast: Option<(OverlayTone, String, Instant)>,
    pid: u32,
}

impl DevReloadDriver {
    pub fn new(
        mut sock: ReloadSocket,
        initial_plan_bytes: Vec<u8>,
        initial_ibc_bytes: Vec<u8>,
        mode: Mode,
        auto_reload: bool,
        overlay: OverlayMode,
    ) -> Self {
        let pid = std::process::id();
        let mode_str = match mode {
            Mode::Inline => "inline",
            Mode::Fullscreen => "fullscreen",
        };
        sock.send(&ControlMsg::Hello {
            pid,
            profile: current_stub_profile().to_string(),
            mode: mode_str.to_string(),
            auto_reload,
        });
        let mut ring = GenerationRing::new(8);
        ring.push(0, initial_plan_bytes.into(), initial_ibc_bytes.into());
        let (kernel_stage_tx, kernel_stage_rx) = mpsc::channel();
        Self {
            sock,
            ring,
            next_generation: 1,
            status: ReloadStatus {
                enabled: true,
                generation: 0,
                auto_reload,
                overlay,
                phase: ReloadPhase::Idle,
                pending_contract: false,
                pending_ts: false,
                can_rollback: false,
                reloads_in_vm: 0,
                last_error: None,
            },
            supervisor_status: None,
            state: DriverState::Idle,
            queued_bundle: None,
            pending_req_ids: Vec::new(),
            kernel_stage_tx,
            kernel_stage_rx,
            active_raster_kernel: None,
            kernel_rings: BTreeMap::new(),
            kernel_gen_counter: 0,
            kernel_errors: BTreeMap::new(),
            undo_stack: VecDeque::new(),
            show_details: false,
            overlay_gen: 1,
            toast: None,
            pid,
        }
    }

    fn any_kernel_can_rollback(&self) -> bool {
        self.kernel_rings.values().any(|r| r.len() >= 2)
    }

    fn refresh_can_rollback(&mut self) {
        self.status.can_rollback = self.ring.can_rollback() || self.any_kernel_can_rollback();
    }

    fn push_undo(&mut self, target: UndoTarget) {
        self.undo_stack.push_back(target);
        while self.undo_stack.len() > 16 {
            self.undo_stack.pop_front();
        }
    }

    fn spawn_kernel_stage(
        &mut self,
        host: &Host<TsWorkerBridge, ()>,
        seq: u64,
        name: String,
        ibc_bytes: Vec<u8>,
        is_rollback: bool,
    ) {
        if name != "raster" {
            let diag = ReloadDiagnostic::simple(
                "unknown-kernel",
                format!("unknown kernel `{name}` (supported: `raster`)"),
            );
            self.kernel_errors.insert(name, vec![diag.clone()]);
            self.bump_overlay();
            self.finish_request(
                host,
                seq,
                Vec::new(),
                ReloadResult {
                    ok: false,
                    generation: self.status.generation,
                    rolled_back: false,
                    reset_slots: Vec::new(),
                    route_reset: false,
                    duration_ms: 0,
                    diagnostics: vec![diag],
                },
            );
            return;
        }
        self.kernel_gen_counter = self.kernel_gen_counter.wrapping_add(1).max(1);
        let generation = self.kernel_gen_counter;
        let metrics = host.calls().kernel_metrics().entry(&name);
        let wake = host.calls().wake_handle();
        let tx = self.kernel_stage_tx.clone();
        let ibc_arc: Arc<[u8]> = ibc_bytes.clone().into();
        let started = Instant::now();
        let wake_done = wake.clone();
        std::thread::spawn(move || {
            let result =
                VmRasterKernelOverride::stage_from_ibc(ibc_bytes, generation, metrics, wake);
            let _ = tx.send(KernelStageOutcome {
                seq,
                name,
                generation,
                ibc_bytes: ibc_arc,
                is_rollback,
                started,
                result,
            });
            (wake_done)();
        });
    }

    fn reset_kernel_local(
        &mut self,
        host: &mut Host<TsWorkerBridge, ()>,
        seq: u64,
        req_ids: Vec<u64>,
        name: &str,
    ) {
        if name != "raster" {
            let diag = ReloadDiagnostic::simple(
                "unknown-kernel",
                format!("unknown kernel `{name}` (supported: `raster`)"),
            );
            self.finish_request(
                host,
                seq,
                req_ids,
                ReloadResult {
                    ok: false,
                    generation: 0,
                    rolled_back: false,
                    reset_slots: Vec::new(),
                    route_reset: false,
                    duration_ms: 0,
                    diagnostics: vec![diag],
                },
            );
            return;
        }
        self.active_raster_kernel = None;
        host.set_raster_override(None);
        host.calls().kernel_metrics().entry(name).set_aot_active();
        self.kernel_errors.remove(name);
        let ring = self
            .kernel_rings
            .entry(name.to_string())
            .or_insert_with(|| VecDeque::from([None]));
        ring.clear();
        ring.push_back(None);
        self.undo_stack
            .retain(|u| !matches!(u, UndoTarget::Kernel(k) if k == name));
        self.refresh_can_rollback();
        self.push_status_to_worker(host);
        self.set_toast(
            OverlayTone::Info,
            format!("Kernel `{name}` reset to native C11"),
        );
        self.finish_request(
            host,
            seq,
            req_ids,
            ReloadResult {
                ok: true,
                generation: 0,
                rolled_back: true,
                reset_slots: Vec::new(),
                route_reset: false,
                duration_ms: 0,
                diagnostics: Vec::new(),
            },
        );
    }

    fn rollback_kernel(&mut self, host: &mut Host<TsWorkerBridge, ()>, name: &str) {
        let prev_entry = self.kernel_rings.get_mut(name).and_then(|ring| {
            if ring.len() < 2 {
                return None;
            }
            let _ = ring.pop_back();
            ring.back().cloned()
        });
        match prev_entry {
            Some(Some(prev_ibc)) => {
                self.spawn_kernel_stage(host, 0, name.to_string(), prev_ibc.to_vec(), true);
            }
            Some(None) => {
                self.reset_kernel_local(host, 0, Vec::new(), name);
            }
            None => {
                self.set_toast(
                    OverlayTone::Warn,
                    format!("No previous `{name}` kernel to roll back to"),
                );
            }
        }
    }

    fn drain_kernel_events(&mut self, host: &mut Host<TsWorkerBridge, ()>) {
        while let Ok(outcome) = self.kernel_stage_rx.try_recv() {
            let dur_ms = outcome
                .started
                .elapsed()
                .as_millis()
                .min(u128::from(u32::MAX)) as u32;
            match outcome.result {
                Ok(ov) => {
                    host.set_raster_override(Some(ov.clone()));
                    self.active_raster_kernel = Some(ov);
                    host.calls()
                        .kernel_metrics()
                        .entry(&outcome.name)
                        .set_vm_active(outcome.generation);
                    self.kernel_errors.remove(&outcome.name);
                    if !outcome.is_rollback {
                        let ring = self
                            .kernel_rings
                            .entry(outcome.name.clone())
                            .or_insert_with(|| VecDeque::from([None]));
                        ring.push_back(Some(outcome.ibc_bytes));
                        while ring.len() > 8 {
                            ring.pop_front();
                        }
                        self.push_undo(UndoTarget::Kernel(outcome.name.clone()));
                    }
                    self.refresh_can_rollback();
                    self.push_status_to_worker(host);
                    self.set_toast(
                        OverlayTone::Success,
                        format!(
                            "Kernel `{}` live in VM (gen {}, {}ms)",
                            outcome.name, outcome.generation, dur_ms
                        ),
                    );
                    self.finish_request(
                        host,
                        outcome.seq,
                        Vec::new(),
                        ReloadResult {
                            ok: true,
                            generation: outcome.generation,
                            rolled_back: outcome.is_rollback,
                            reset_slots: Vec::new(),
                            route_reset: false,
                            duration_ms: dur_ms,
                            diagnostics: Vec::new(),
                        },
                    );
                }
                Err(diag) => {
                    self.kernel_errors
                        .insert(outcome.name.clone(), vec![diag.clone()]);
                    self.bump_overlay();
                    self.finish_request(
                        host,
                        outcome.seq,
                        Vec::new(),
                        ReloadResult {
                            ok: false,
                            generation: 0,
                            rolled_back: false,
                            reset_slots: Vec::new(),
                            route_reset: false,
                            duration_ms: dur_ms,
                            diagnostics: vec![diag],
                        },
                    );
                }
            }
        }

        if let Some(ov) = &self.active_raster_kernel
            && let Some(fault) = ov.take_pending_fault()
        {
            self.active_raster_kernel = None;
            host.set_raster_override(None);
            self.kernel_errors.insert("raster".into(), vec![fault]);
            self.bump_overlay();
        }
    }

    pub fn status(&self) -> &ReloadStatus {
        &self.status
    }

    fn bump_overlay(&mut self) {
        self.overlay_gen = self.overlay_gen.wrapping_add(1).max(1);
    }

    fn set_toast(&mut self, tone: OverlayTone, msg: impl Into<String>) {
        self.toast = Some((tone, msg.into(), Instant::now() + TOAST_DURATION));
        self.bump_overlay();
    }

    fn push_status_to_worker(&self, host: &Host<TsWorkerBridge, ()>) {
        host.calls().notify_reload_status(self.status.clone());
    }

    fn finish_request(
        &mut self,
        host: &Host<TsWorkerBridge, ()>,
        seq: u64,
        req_ids: Vec<u64>,
        result: ReloadResult,
    ) {
        if seq != 0 {
            self.sock.send(&ControlMsg::ReloadAck {
                seq,
                ok: result.ok,
                generation: result.generation,
                rolled_back: result.rolled_back,
                reset_slots: result.reset_slots.clone(),
                route_reset: result.route_reset,
                duration_ms: result.duration_ms,
                diagnostics: result.diagnostics.clone(),
            });
        }
        for id in req_ids {
            host.calls().settle_reload_request(id, result.clone());
        }
    }

    fn fail_before_commit(
        &mut self,
        host: &Host<TsWorkerBridge, ()>,
        seq: u64,
        req_ids: Vec<u64>,
        started: Instant,
        diagnostics: Vec<ReloadDiagnostic>,
    ) {
        let dur_ms = started.elapsed().as_millis().min(u128::from(u32::MAX)) as u32;
        self.status.phase = ReloadPhase::Error;
        self.status.last_error = Some(diagnostics.clone());
        self.push_status_to_worker(host);
        self.bump_overlay();
        self.finish_request(
            host,
            seq,
            req_ids,
            ReloadResult {
                ok: false,
                generation: self.status.generation,
                rolled_back: false,
                reset_slots: Vec::new(),
                route_reset: false,
                duration_ms: dur_ms,
                diagnostics,
            },
        );
    }

    fn handle_control_msg(
        &mut self,
        host: &mut Host<TsWorkerBridge, ()>,
        msg: ControlMsg,
        inline: Option<&mut Inline>,
        in_interaction: bool,
    ) {
        match msg {
            ControlMsg::Status {
                phase,
                pending_contract,
                pending_ts,
                diagnostics,
            } => {
                self.status.pending_contract = pending_contract;
                self.status.pending_ts = pending_ts;
                if matches!(self.state, DriverState::Idle) {
                    self.supervisor_status = None;
                    self.status.phase = phase;
                    if !diagnostics.is_empty() {
                        self.status.last_error = Some(diagnostics.clone());
                    } else if phase == ReloadPhase::Idle {
                        self.status.last_error = None;
                    }
                    if matches!(phase, ReloadPhase::Idle | ReloadPhase::Error)
                        && !self.pending_req_ids.is_empty()
                    {
                        let req_ids = std::mem::take(&mut self.pending_req_ids);
                        self.finish_request(
                            host,
                            0,
                            req_ids,
                            ReloadResult {
                                ok: phase == ReloadPhase::Idle,
                                generation: self.status.generation,
                                rolled_back: false,
                                reset_slots: Vec::new(),
                                route_reset: false,
                                duration_ms: 0,
                                diagnostics,
                            },
                        );
                    }
                    self.push_status_to_worker(host);
                    self.bump_overlay();
                } else {
                    self.supervisor_status = Some((phase, diagnostics));
                }
            }
            bundle @ ControlMsg::ReloadBundle { .. } => {
                if !matches!(self.state, DriverState::Idle) {
                    self.queued_bundle = Some(bundle);
                    return;
                }
                self.begin_bundle(host, bundle, inline, in_interaction);
            }
            ControlMsg::KernelOverride {
                seq,
                name,
                ibc_bytes,
            } => {
                self.spawn_kernel_stage(host, seq, name, ibc_bytes, false);
            }
            ControlMsg::ClearKernelOverride { seq, name } => {
                self.reset_kernel_local(host, seq, Vec::new(), &name);
            }
            ControlMsg::KernelStatus { name, diagnostics } => {
                if diagnostics.is_empty() {
                    self.kernel_errors.remove(&name);
                } else {
                    self.kernel_errors.insert(name, diagnostics);
                }
                self.bump_overlay();
            }
            _ => {}
        }
    }

    fn begin_bundle(
        &mut self,
        host: &mut Host<TsWorkerBridge, ()>,
        msg: ControlMsg,
        inline: Option<&mut Inline>,
        in_interaction: bool,
    ) {
        let ControlMsg::ReloadBundle {
            seq,
            required_profile,
            plan_bytes,
            ibc_bytes,
        } = msg
        else {
            return;
        };
        let req_ids = std::mem::take(&mut self.pending_req_ids);
        self.supervisor_status = None;
        let started = Instant::now();

        let running_profile = current_stub_profile();
        if !profile_compatible(running_profile, &required_profile) {
            self.fail_before_commit(
                host,
                seq,
                req_ids,
                started,
                vec![ReloadDiagnostic {
                    file: None,
                    line: None,
                    column: None,
                    id: "profile-mismatch".into(),
                    message: format!(
                        "reload requires profile `{required_profile}` but running stub has `{running_profile}`"
                    ),
                    fix: Some("restart dev session with `--profile net`".into()),
                }],
            );
            return;
        }

        // Stage Contract Plan off-`self` first (P13: zero live mutation on error).
        let (staged_plan, effective_plan, next_plan_bytes) = if let Some(pb) = plan_bytes {
            let decoded = match Plan::decode_terminal(&pb) {
                Ok(p) => p,
                Err(e) => {
                    self.fail_before_commit(
                        host,
                        seq,
                        req_ids,
                        started,
                        vec![ReloadDiagnostic::simple(
                            "plan-decode",
                            format!("invalid terminal.plan: {e:?}"),
                        )],
                    );
                    return;
                }
            };
            match host.stage_plan_reload(decoded) {
                Ok(staged) => {
                    let eff = staged.plan().clone();
                    (Some(staged), eff, Arc::<[u8]>::from(pb))
                }
                Err(e) => {
                    self.fail_before_commit(
                        host,
                        seq,
                        req_ids,
                        started,
                        vec![ReloadDiagnostic::simple("plan-stage", e)],
                    );
                    return;
                }
            }
        } else {
            let Some(pb) = self.ring.current().map(|e| e.plan_bytes.clone()) else {
                self.fail_before_commit(
                    host,
                    seq,
                    req_ids,
                    started,
                    vec![ReloadDiagnostic::simple(
                        "missing-base-plan",
                        "no active plan in generation ring",
                    )],
                );
                return;
            };
            let decoded = match Plan::decode_terminal(&pb) {
                Ok(p) => p,
                Err(e) => {
                    self.fail_before_commit(
                        host,
                        seq,
                        req_ids,
                        started,
                        vec![ReloadDiagnostic::simple(
                            "plan-decode",
                            format!("invalid cached plan: {e:?}"),
                        )],
                    );
                    return;
                }
            };
            (None, decoded, pb)
        };

        let Some(cur_ibc) = self.ring.current().map(|e| e.ibc_bytes.clone()) else {
            self.fail_before_commit(
                host,
                seq,
                req_ids,
                started,
                vec![ReloadDiagnostic::simple(
                    "missing-base-ibc",
                    "no active bytecode in generation ring",
                )],
            );
            return;
        };

        let generation = self.next_generation;
        self.next_generation = self.next_generation.wrapping_add(1).max(1);
        let _ = host.calls().take_structural_failures();

        let has_ts = ibc_bytes.is_some();
        let next_ibc_arc = ibc_bytes
            .as_ref()
            .map(|b| Arc::<[u8]>::from(b.as_slice()))
            .unwrap_or(cur_ibc);

        let swap = PendingSwap {
            seq,
            generation,
            req_ids,
            started,
            staged_plan,
            effective_plan: effective_plan.clone(),
            plan_bytes: next_plan_bytes,
            ibc_bytes: next_ibc_arc,
            has_ts,
            is_rollback: false,
            rollback_cause: None,
        };

        if let Some(new_ibc) = ibc_bytes {
            self.status.phase = ReloadPhase::Applying;
            self.push_status_to_worker(host);
            self.bump_overlay();
            host.calls()
                .stage_ts_reload(generation, effective_plan, new_ibc);
            self.state = DriverState::Staging {
                swap,
                deadline: Instant::now() + STAGE_TIMEOUT,
            };
        } else if in_interaction {
            self.state = DriverState::WaitingIdle(swap);
        } else {
            self.commit_swap(host, inline, swap);
        }
    }

    fn commit_swap(
        &mut self,
        host: &mut Host<TsWorkerBridge, ()>,
        inline: Option<&mut Inline>,
        swap: PendingSwap,
    ) {
        let report = if let Some(sp) = swap.staged_plan {
            match host.commit_staged_reload(sp) {
                Ok(rep) => {
                    if let Some(writer) = inline {
                        writer.rebind_after_reload(host);
                    }
                    rep
                }
                Err(e) => {
                    if swap.has_ts {
                        host.calls().abort_ts_reload(swap.generation);
                    }
                    self.fail_before_commit(
                        host,
                        swap.seq,
                        swap.req_ids,
                        swap.started,
                        vec![ReloadDiagnostic::simple("plan-commit", e)],
                    );
                    return;
                }
            }
        } else {
            ReloadReport::default()
        };

        host.calls_mut()
            .commit_reload(swap.generation, swap.effective_plan);
        let _ = host.settle();

        if !swap.is_rollback {
            self.ring
                .push(swap.generation, swap.plan_bytes, swap.ibc_bytes);
            self.push_undo(UndoTarget::App);
            self.status.reloads_in_vm += 1;
        }
        self.status.generation = swap.generation;
        self.refresh_can_rollback();
        self.status.pending_contract = false;
        self.status.pending_ts = false;

        if swap.is_rollback {
            let dur_ms = swap.started.elapsed().as_millis().min(u128::from(u32::MAX)) as u32;
            let diags = swap.rollback_cause.unwrap_or_default();
            let auto_rolled = !diags.is_empty();
            self.status.phase = if auto_rolled {
                ReloadPhase::Error
            } else {
                ReloadPhase::Idle
            };
            self.status.last_error = auto_rolled.then(|| diags.clone());
            self.push_status_to_worker(host);
            self.set_toast(
                if auto_rolled {
                    OverlayTone::Error
                } else {
                    OverlayTone::Warn
                },
                format!("Rolled back to gen {}", swap.generation),
            );
            self.finish_request(
                host,
                swap.seq,
                swap.req_ids,
                ReloadResult {
                    ok: !auto_rolled,
                    generation: swap.generation,
                    rolled_back: true,
                    reset_slots: report.reset_slots,
                    route_reset: report.route_reset,
                    duration_ms: dur_ms,
                    diagnostics: diags,
                },
            );
            self.state = DriverState::Idle;
        } else {
            self.status.last_error = None;
            self.status.phase = ReloadPhase::Applying;
            self.push_status_to_worker(host);
            self.bump_overlay();
            self.state = DriverState::Probation {
                seq: swap.seq,
                generation: swap.generation,
                req_ids: swap.req_ids,
                started: swap.started,
                deadline: Instant::now() + PROBATION_WINDOW,
                report,
            };
        }
    }

    /// Initiate rollback to the previous known-good generation in the Generation Ring.
    /// Works in every phase (`Idle`, `Staging`, `WaitingIdle`, `Probation`, `Error`).
    pub fn trigger_rollback(
        &mut self,
        host: &mut Host<TsWorkerBridge, ()>,
        _inline: Option<&mut Inline>,
        mut req_ids: Vec<u64>,
        cause: Option<(u64, Instant, Vec<ReloadDiagnostic>)>,
    ) {
        self.supervisor_status = None;
        match std::mem::replace(&mut self.state, DriverState::Idle) {
            DriverState::Staging { swap, .. } => {
                host.calls().abort_ts_reload(swap.generation);
                req_ids.extend(swap.req_ids);
            }
            DriverState::WaitingIdle(swap) => {
                if swap.has_ts {
                    host.calls().abort_ts_reload(swap.generation);
                }
                req_ids.extend(swap.req_ids);
            }
            DriverState::Probation { req_ids: prev, .. } => {
                req_ids.extend(prev);
            }
            DriverState::Idle => {}
        }

        let (seq, started, cause_diags) = match cause {
            Some((s, st, d)) => (s, st, Some(d)),
            None => (0, Instant::now(), None),
        };

        let Some((prev_gen, prev_plan_bytes, prev_ibc_bytes)) = self.ring.pop_to_previous() else {
            self.set_toast(OverlayTone::Warn, "No previous generation to roll back to");
            self.finish_request(
                host,
                0,
                req_ids,
                ReloadResult {
                    ok: false,
                    generation: self.status.generation,
                    rolled_back: false,
                    reset_slots: Vec::new(),
                    route_reset: false,
                    duration_ms: 0,
                    diagnostics: vec![ReloadDiagnostic::simple(
                        "rollback-unavailable",
                        "no previous generation in ring to roll back to",
                    )],
                },
            );
            return;
        };

        let decoded = match Plan::decode_terminal(&prev_plan_bytes) {
            Ok(p) => p,
            Err(e) => {
                self.fail_before_commit(
                    host,
                    seq,
                    req_ids,
                    started,
                    vec![ReloadDiagnostic::simple(
                        "rollback-plan-decode",
                        format!("{e:?}"),
                    )],
                );
                return;
            }
        };
        let staged_plan = match host.stage_plan_reload(decoded) {
            Ok(sp) => sp,
            Err(e) => {
                self.fail_before_commit(
                    host,
                    seq,
                    req_ids,
                    started,
                    vec![ReloadDiagnostic::simple("rollback-plan-stage", e)],
                );
                return;
            }
        };
        let effective_plan = staged_plan.plan().clone();
        let _ = host.calls().take_structural_failures();
        host.calls()
            .stage_ts_reload(prev_gen, effective_plan.clone(), prev_ibc_bytes.to_vec());
        self.state = DriverState::Staging {
            swap: PendingSwap {
                seq,
                generation: prev_gen,
                req_ids,
                started,
                staged_plan: Some(staged_plan),
                effective_plan,
                plan_bytes: prev_plan_bytes,
                ibc_bytes: prev_ibc_bytes,
                has_ts: true,
                is_rollback: true,
                rollback_cause: cause_diags,
            },
            deadline: Instant::now() + STAGE_TIMEOUT,
        };
        self.status.phase = ReloadPhase::Applying;
        self.push_status_to_worker(host);
        self.bump_overlay();
    }

    fn drain_worker_events(
        &mut self,
        host: &mut Host<TsWorkerBridge, ()>,
        mut inline: Option<&mut Inline>,
        in_interaction: bool,
    ) {
        for ev in host.calls().drain_reload_events() {
            match ev {
                WorkerReloadEvent::StageResult { generation, result } => {
                    let matches = matches!(
                        &self.state,
                        DriverState::Staging { swap, .. } if swap.generation == generation
                    );
                    if !matches {
                        continue;
                    }
                    let DriverState::Staging { swap, .. } =
                        std::mem::replace(&mut self.state, DriverState::Idle)
                    else {
                        unreachable!();
                    };
                    match result {
                        Ok(()) => {
                            if in_interaction && !swap.is_rollback {
                                self.state = DriverState::WaitingIdle(swap);
                            } else {
                                self.commit_swap(host, inline.as_deref_mut(), swap);
                            }
                        }
                        Err(diags) => {
                            self.fail_before_commit(
                                host,
                                swap.seq,
                                swap.req_ids,
                                swap.started,
                                diags,
                            );
                        }
                    }
                }
                WorkerReloadEvent::RequestReload { req_id } => {
                    // Coalesce overlapping `tui.hot.apply()` calls onto any in-flight swap.
                    match &mut self.state {
                        DriverState::Staging { swap, .. } | DriverState::WaitingIdle(swap) => {
                            swap.req_ids.push(req_id);
                        }
                        DriverState::Probation { req_ids, .. } => {
                            req_ids.push(req_id);
                        }
                        DriverState::Idle => {
                            self.pending_req_ids.push(req_id);
                            if self.pending_req_ids.len() == 1 {
                                self.sock.send(&ControlMsg::RequestReload { req_id });
                            }
                        }
                    }
                }
                WorkerReloadEvent::RequestRollback { req_id } => {
                    self.trigger_rollback(host, inline.as_deref_mut(), vec![req_id], None);
                }
                WorkerReloadEvent::SetAutoReload { enabled } => {
                    self.status.auto_reload = enabled;
                    self.sock.send(&ControlMsg::SetAutoReload { enabled });
                    self.push_status_to_worker(host);
                    self.bump_overlay();
                }
                WorkerReloadEvent::SetOverlay { mode } => {
                    self.status.overlay = mode;
                    self.push_status_to_worker(host);
                    self.bump_overlay();
                }
                WorkerReloadEvent::ResetKernel { req_id, name } => {
                    self.reset_kernel_local(host, 0, vec![req_id], &name);
                }
            }
        }
    }

    fn advance_state(
        &mut self,
        host: &mut Host<TsWorkerBridge, ()>,
        mut inline: Option<&mut Inline>,
        in_interaction: bool,
    ) {
        let now = Instant::now();
        if let Some((_, _, exp)) = &self.toast
            && now >= *exp
        {
            self.toast = None;
            self.bump_overlay();
        }

        match &self.state {
            DriverState::Staging { deadline, .. } if now >= *deadline => {
                let DriverState::Staging { swap, .. } =
                    std::mem::replace(&mut self.state, DriverState::Idle)
                else {
                    unreachable!();
                };
                host.calls().abort_ts_reload(swap.generation);
                self.fail_before_commit(
                    host,
                    swap.seq,
                    swap.req_ids,
                    swap.started,
                    vec![ReloadDiagnostic::simple(
                        "ts-stage-timeout",
                        "TS module staging exceeded 3s deadline",
                    )],
                );
            }
            DriverState::WaitingIdle(_) if !in_interaction => {
                let DriverState::WaitingIdle(swap) =
                    std::mem::replace(&mut self.state, DriverState::Idle)
                else {
                    unreachable!();
                };
                self.commit_swap(host, inline.as_deref_mut(), swap);
            }
            DriverState::Probation { deadline, .. } => {
                let failures = host.calls().take_structural_failures();
                if !failures.is_empty() {
                    let DriverState::Probation {
                        seq,
                        req_ids,
                        started,
                        ..
                    } = std::mem::replace(&mut self.state, DriverState::Idle)
                    else {
                        unreachable!();
                    };
                    self.trigger_rollback(
                        host,
                        inline.as_deref_mut(),
                        req_ids,
                        Some((seq, started, failures)),
                    );
                } else if now >= *deadline {
                    let DriverState::Probation {
                        seq,
                        generation,
                        req_ids,
                        started,
                        report,
                        ..
                    } = std::mem::replace(&mut self.state, DriverState::Idle)
                    else {
                        unreachable!();
                    };
                    let dur_ms = started.elapsed().as_millis().min(u128::from(u32::MAX)) as u32;
                    if let Some((sup_phase, sup_diags)) = self.supervisor_status.take() {
                        self.status.phase = sup_phase;
                        self.status.last_error = (!sup_diags.is_empty()).then_some(sup_diags);
                    } else {
                        self.status.phase = ReloadPhase::Idle;
                        self.status.last_error = None;
                    }
                    self.push_status_to_worker(host);
                    self.set_toast(
                        OverlayTone::Success,
                        format!("Reloaded gen {generation} ({dur_ms}ms)"),
                    );
                    self.finish_request(
                        host,
                        seq,
                        req_ids,
                        ReloadResult {
                            ok: true,
                            generation,
                            rolled_back: false,
                            reset_slots: report.reset_slots,
                            route_reset: report.route_reset,
                            duration_ms: dur_ms,
                            diagnostics: Vec::new(),
                        },
                    );
                }
            }
            _ => {}
        }

        if matches!(self.state, DriverState::Idle)
            && let Some(bundle) = self.queued_bundle.take()
        {
            self.begin_bundle(host, bundle, inline, in_interaction);
        }
    }
}

impl InteractiveDriver<TsWorkerBridge, ()> for DevReloadDriver {
    fn wants_sigusr2(&self) -> bool {
        true
    }

    fn extra_fd(&self) -> Option<(RawFd, bool)> {
        if self.sock.is_closed() {
            None
        } else {
            Some((self.sock.raw_fd(), self.sock.has_pending_write()))
        }
    }

    fn on_extra_fd(
        &mut self,
        host: &mut Host<TsWorkerBridge, ()>,
        readable: bool,
        writable: bool,
        mut inline: Option<&mut Inline>,
        in_interaction: bool,
    ) {
        if writable {
            let _ = self.sock.flush_writes();
        }
        if readable {
            for msg in self.sock.poll_read() {
                self.handle_control_msg(host, msg, inline.as_deref_mut(), in_interaction);
            }
        }
    }

    fn on_tick(
        &mut self,
        host: &mut Host<TsWorkerBridge, ()>,
        mut inline: Option<&mut Inline>,
        in_interaction: bool,
    ) {
        let _ = self.sock.flush_writes();
        self.drain_kernel_events(host);
        self.drain_worker_events(host, inline.as_deref_mut(), in_interaction);
        self.advance_state(host, inline, in_interaction);
    }

    fn intercept_key(
        &mut self,
        host: &mut Host<TsWorkerBridge, ()>,
        key: &Key,
        inline: Option<&mut Inline>,
    ) -> bool {
        let Key::Chord(chord) = key else {
            return false;
        };
        match chord.as_str() {
            "Control+Alt+z" => {
                match self.undo_stack.pop_back() {
                    Some(UndoTarget::Kernel(name)) => self.rollback_kernel(host, &name),
                    Some(UndoTarget::App) | None => {
                        self.trigger_rollback(host, inline, Vec::new(), None);
                    }
                }
                true
            }
            "Control+Alt+r" => {
                self.sock.send(&ControlMsg::RequestReload { req_id: 0 });
                true
            }
            "Control+Alt+d" => {
                self.show_details = !self.show_details;
                self.bump_overlay();
                true
            }
            _ => false,
        }
    }

    fn on_sigusr2(&mut self, host: &mut Host<TsWorkerBridge, ()>, inline: Option<&mut Inline>) {
        if self.active_raster_kernel.is_some() {
            self.reset_kernel_local(host, 0, Vec::new(), "raster");
        } else {
            self.trigger_rollback(host, inline, Vec::new(), None);
        }
    }

    fn next_deadline(&self) -> Option<Instant> {
        if self
            .active_raster_kernel
            .as_ref()
            .is_some_and(|k| k.has_pending_fault())
        {
            return Some(Instant::now());
        }
        let mut d: Option<Instant> = match &self.state {
            DriverState::Staging { deadline, .. } | DriverState::Probation { deadline, .. } => {
                Some(*deadline)
            }
            DriverState::WaitingIdle(_) => Some(Instant::now() + Duration::from_millis(20)),
            DriverState::Idle => None,
        };
        if let Some((_, _, exp)) = &self.toast {
            d = Some(d.map_or(*exp, |cur| cur.min(*exp)));
        }
        d
    }

    fn overlay(&self, cols: usize, rows: usize, mode: Mode) -> Option<(Grid, u64)> {
        let ov_mode = self.status.overlay;
        if ov_mode == OverlayMode::Off && !self.show_details {
            return None;
        }
        let max_rows = if self.show_details {
            rows.saturating_sub(2).clamp(1, 12)
        } else {
            rows.saturating_sub(2).clamp(1, 2)
        };
        let mut combined_diags: Vec<String> = Vec::new();
        if let Some(diags) = &self.status.last_error {
            for d in diags {
                let mut line = format!("  {}", d.format_one_line());
                if let Some(fix) = &d.fix {
                    line.push_str(&format!("  (fix: {fix})"));
                }
                combined_diags.push(line);
            }
        }
        for (kname, diags) in &self.kernel_errors {
            for d in diags {
                combined_diags.push(format!("  [kernel:{kname}] {}", d.format_one_line()));
            }
        }
        if !combined_diags.is_empty() {
            let headline = if self.status.last_error.is_none() && !self.kernel_errors.is_empty() {
                format!(
                    " Kernel error (C11 fallback active) | Ctrl+Alt+D details | Ctrl+Alt+Z rollback | kill -USR2 {} ",
                    self.pid
                )
            } else {
                format!(
                    " Reload error (kept gen {}) | Ctrl+Alt+D details | Ctrl+Alt+Z rollback | kill -USR2 {} ",
                    self.status.generation, self.pid
                )
            };
            let grid = render_overlay_grid(
                cols,
                OverlayTone::Error,
                &headline,
                &combined_diags,
                max_rows,
            )?;
            return Some((grid, self.overlay_gen));
        }
        if ov_mode != OverlayMode::Auto {
            return None;
        }
        match self.status.phase {
            ReloadPhase::WaitingForMatch => {
                let headline = format!(
                    " Waiting for matching edit (gen {}) | Ctrl+Alt+R force | Ctrl+Alt+Z rollback ",
                    self.status.generation
                );
                let grid = render_overlay_grid(cols, OverlayTone::Warn, &headline, &[], 1)?;
                return Some((grid, self.overlay_gen));
            }
            ReloadPhase::Staged => {
                let what = match (self.status.pending_contract, self.status.pending_ts) {
                    (true, true) => "Contract + TS",
                    (true, false) => "Contract",
                    (false, true) => "TS",
                    (false, false) => "changes",
                };
                let headline = format!(
                    " Reload staged ({what}, gen {}) | Ctrl+Alt+R apply | Ctrl+Alt+Z rollback ",
                    self.status.generation
                );
                let grid = render_overlay_grid(cols, OverlayTone::Info, &headline, &[], 1)?;
                return Some((grid, self.overlay_gen));
            }
            ReloadPhase::Compiling | ReloadPhase::Applying => {
                let headline = format!(" Reloading (gen {})… ", self.status.generation);
                let grid = render_overlay_grid(cols, OverlayTone::Info, &headline, &[], 1)?;
                return Some((grid, self.overlay_gen));
            }
            ReloadPhase::Idle | ReloadPhase::Error => {}
        }
        if mode == Mode::Fullscreen
            && let Some((tone, msg, exp)) = &self.toast
            && Instant::now() < *exp
        {
            let grid = render_overlay_grid(cols, *tone, &format!(" {msg} "), &[], 1)?;
            return Some((grid, self.overlay_gen));
        }
        None
    }
}
