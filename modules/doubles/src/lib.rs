//! Package-owned L0/L1 test doubles, unified explorer & verifier state snapshots,
//! fork-versus-replay purity checks, adversarial schedule verification, and
//! door-alphabet trace parity (LLP 1172.008 E12).
#![forbid(unsafe_code)]

#[cfg(test)]
mod tests;

use exact_engine_api::{DurableCompletion, DurableFailure, DurableFailureKind, Recovery};
use exact_module_door::lease::{Admission, HostCoordinatorRegistry, LeaseId};
use exact_module_door::views::ViewIncarnation;
use exact_module_door::{
    Binding, CallContext, CallOrigin, CallbackAuthority, DoorError, DoorTraceEvent, ModuleDoor,
};
use exact_module_schema::{ModuleSchema, RecoveryKind, Target, TypeRef, ViewReplayPolicy};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value as Json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

// ============================================================================
// L0: Schema-generated zero-code, zero-JS interpreter + web JS printer (E12)
// ============================================================================

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum L0Outcome {
    Value(Json),
    Error { code: String, message: String },
    Cancel,
    Timeout,
}

/// Zero-code, zero-JS schema interpreter synthesizing typed outcomes directly from `ModuleSchema`.
#[derive(Clone, Debug)]
pub struct L0Interpreter {
    schema: ModuleSchema,
    overrides: BTreeMap<String, L0Outcome>,
    stream_series: BTreeMap<String, Vec<(u64, Json)>>,
}

impl L0Interpreter {
    pub fn new(schema: ModuleSchema) -> Self {
        Self {
            schema,
            overrides: BTreeMap::new(),
            stream_series: BTreeMap::new(),
        }
    }

    pub fn set_override(&mut self, operation: impl Into<String>, outcome: L0Outcome) {
        self.overrides.insert(operation.into(), outcome);
    }

    pub fn set_stream_series(&mut self, stream: impl Into<String>, samples: Vec<(u64, Json)>) {
        self.stream_series.insert(stream.into(), samples);
    }

    /// Evaluates an operation purely from its Contract-typed schema with zero JS VM.
    pub fn evaluate_operation(&self, operation: &str) -> Result<L0Outcome, String> {
        if let Some(ov) = self.overrides.get(operation) {
            return Ok(ov.clone());
        }
        let op = self
            .schema
            .operations
            .iter()
            .find(|o| o.name == operation)
            .ok_or_else(|| {
                format!(
                    "unknown operation {operation:?} in {}",
                    self.schema.package_id
                )
            })?;
        Ok(L0Outcome::Value(default_value_for_type(
            &self.schema,
            &op.result,
        )))
    }

    /// Emits stream samples whose timestamps fall in `(since_ms, now_ms]` on the virtual clock.
    pub fn drain_stream_samples(&self, stream: &str, since_ms: u64, now_ms: u64) -> Vec<Json> {
        self.stream_series
            .get(stream)
            .map(|samples| {
                samples
                    .iter()
                    .filter(|(t, _)| *t > since_ms && *t <= now_ms)
                    .map(|(_, v)| v.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Single-source printer emitting matching L0 defaults for the web host (P11, E12).
    pub fn emit_web_l0_module(&self) -> String {
        let mut defaults = Map::new();
        for op in &self.schema.operations {
            let val = match self.overrides.get(&op.name) {
                Some(L0Outcome::Value(v)) => v.clone(),
                _ => default_value_for_type(&self.schema, &op.result),
            };
            defaults.insert(op.name.clone(), val);
        }
        let payload = serde_json::to_string_pretty(&Json::Object(defaults)).unwrap();
        format!(
            "// Generated L0 schema double for {} (LLP 1172.008 E12).\nexport const defaults = {payload};\nexport function answer(op) {{ if (!(op in defaults)) throw new Error('unknown op: ' + op); return structuredClone(defaults[op]); }}\n",
            self.schema.package_id
        )
    }
}

pub fn default_value_for_type(schema: &ModuleSchema, ty: &TypeRef) -> Json {
    match ty {
        TypeRef::Unit => Json::Null,
        TypeRef::Bool => Json::Bool(false),
        TypeRef::Int { min, .. } => json!(min.unwrap_or(0)),
        TypeRef::Float { min, .. } => json!(min.unwrap_or(0.0)),
        TypeRef::String { .. } => Json::String(String::new()),
        TypeRef::Bytes { .. } => Json::Array(vec![]),
        TypeRef::Option { .. } => Json::Null,
        TypeRef::List { .. } => Json::Array(vec![]),
        TypeRef::Handle { .. } => json!(0u64),
        TypeRef::Named { name } => {
            if let Some(e) = schema.enums.iter().find(|e| e.name == *name) {
                return Json::String(e.members.first().cloned().unwrap_or_default());
            }
            if let Some(shape) = schema.shapes.iter().find(|s| s.name == *name) {
                let mut map = Map::new();
                for f in &shape.fields {
                    let v = if f.optional {
                        Json::Null
                    } else {
                        default_value_for_type(schema, &f.ty)
                    };
                    map.insert(f.name.clone(), v);
                }
                return Json::Object(map);
            }
            Json::Null
        }
    }
}

// ============================================================================
// L1: Complete closed pure-reducer alphabet with split session/durable state
// ============================================================================

/// Split reducer state: `session` resets on `destroy()` and lives in session checkpoints;
/// `durable` is owned by the test world and survives crash and relaunch (LLP 1172.008 E12).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReducerState {
    pub session: Json,
    pub durable: Json,
}

/// Immutable per-step read-only environment passed to every reducer transition (E12).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepEnv {
    pub now_ms: u64,
    pub target: Target,
    pub provider: String,
    pub grants: BTreeSet<String>,
    pub binding: Binding,
}

/// Complete closed L1 input alphabet (10 variants, LLP 1172.008 E12).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReducerInput {
    Call {
        request_id: u64,
        operation: String,
        args: BTreeMap<String, Json>,
    },
    CallbackResult {
        request_id: u64,
        callback_name: String,
        result: Result<Json, String>,
    },
    ViewInput {
        view_incarnation: ViewIncarnation,
        command_name: String,
        payload: Json,
    },
    Stimulus {
        kind: String,
        payload: Json,
    },
    StreamTick {
        stream_name: String,
    },
    Timer {
        wake_id: u64,
    },
    Overflow {
        stream_name: String,
    },
    Gap {
        stream_name: String,
        dropped_count: u64,
        first_lost_seq: u64,
        last_lost_seq: u64,
    },
    Cancel {
        request_id: u64,
    },
    DurableResult {
        durable_op_id: u64,
        idempotency_key: String,
        ok: bool,
        payload: Json,
    },
}

/// Complete closed L1 effect alphabet (8 variants, LLP 1172.008 E12).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReducerEffect {
    Reply {
        request_id: u64,
        result: Result<Json, String>,
    },
    Publish {
        name: String,
        value: Json,
    },
    EmitStream {
        stream_name: String,
        item: Json,
    },
    EndStream {
        stream_name: String,
        error: Option<String>,
    },
    InvokeCallback {
        request_id: u64,
        callback_name: String,
        args: BTreeMap<String, Json>,
    },
    ViewCommand {
        target: ViewIncarnation,
        required_mount_revision: u64,
        command_name: String,
        payload: Json,
        replay: ViewReplayPolicy,
    },
    Wake {
        wake_id: u64,
        at_ms: u64,
    },
    DurableIntent {
        durable_op_id: u64,
        idempotency_key: String,
        recovery: RecoveryKind,
        payload: Json,
    },
}

/// Pure package-owned L1 state-transition reducer (LLP 1172.008 E12).
pub trait L1Reducer {
    fn initial_state(&self) -> ReducerState;
    fn step(
        &self,
        state: &ReducerState,
        input: &ReducerInput,
        env: &StepEnv,
    ) -> (ReducerState, Vec<ReducerEffect>);
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingCallbackRecord {
    pub authority: CallbackAuthority,
    pub callback_name: String,
    pub args: BTreeMap<String, Json>,
    pub deadline_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmittedDurableIntent {
    pub durable_op_id: u64,
    pub idempotency_key: String,
    pub recovery: RecoveryKind,
    pub payload: Json,
}

/// Unified future-relevant explorer & app-verifier state snapshot (LLP 1172.008 E12).
/// Consumed identically by `DoorSubject::state_key` and `session/verify` (`Answers::state_key`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoorSnapshot {
    pub package_id: String,
    pub provider: String,
    pub binding: Binding,
    pub session_state: Json,
    pub durable_state: Json,
    pub pending_requests: BTreeSet<u64>,
    pub pending_wakes: BTreeMap<u64, u64>,
    pub stream_positions: BTreeMap<String, u64>,
    pub pending_gaps: BTreeMap<String, u64>,
    pub active_callbacks: Vec<(u64, String, u64)>,
}

impl DoorSnapshot {
    pub fn canonical_state_key(&self) -> Vec<u8> {
        let bytes = serde_json::to_vec(self).expect("DoorSnapshot serialization is infallible");
        let mut hasher = Sha256::new();
        hasher.update(b"exact-door-snapshot-v1\0");
        hasher.update(&bytes);
        hasher.finalize().to_vec()
    }
}

/// Drives an `L1Reducer` behind the single common `ModuleDoor`, tracking virtual-clock wakes,
/// streams, callbacks, view commands, and world-owned durable state across crash/relaunch (E12).
pub struct L1SessionHost<R: L1Reducer> {
    pub package_id: String,
    pub provider: String,
    pub binding: Binding,
    pub reducer: R,
    pub state: ReducerState,
    pub now_ms: u64,
    pub completed_replies: BTreeMap<u64, Result<Json, String>>,
    pub emitted_stream_items: BTreeMap<String, Vec<Json>>,
    pub ended_streams: BTreeMap<String, Option<String>>,
    pub pending_callbacks: BTreeMap<u64, PendingCallbackRecord>,
    pub pending_wakes: BTreeMap<u64, u64>,
    pub pending_gaps: BTreeMap<String, u64>,
    /// World-owned durable log surviving crash/relaunch so settled `DurableIntent`s never re-emit.
    pub durable_emitted: Vec<EmittedDurableIntent>,
    pub durable_settled: BTreeMap<String, DurableCompletion>,
}

impl<R: L1Reducer> L1SessionHost<R> {
    pub fn new(
        package_id: impl Into<String>,
        provider: impl Into<String>,
        binding: Binding,
        reducer: R,
    ) -> Self {
        let state = reducer.initial_state();
        Self {
            package_id: package_id.into(),
            provider: provider.into(),
            binding,
            reducer,
            state,
            now_ms: 0,
            completed_replies: BTreeMap::new(),
            emitted_stream_items: BTreeMap::new(),
            ended_streams: BTreeMap::new(),
            pending_callbacks: BTreeMap::new(),
            pending_wakes: BTreeMap::new(),
            pending_gaps: BTreeMap::new(),
            durable_emitted: Vec::new(),
            durable_settled: BTreeMap::new(),
        }
    }

    fn env(&self, door: &ModuleDoor) -> StepEnv {
        StepEnv {
            now_ms: self.now_ms,
            target: door.target,
            provider: self.provider.clone(),
            grants: BTreeSet::new(),
            binding: self.binding,
        }
    }

    /// Submits a call through the common `ModuleDoor` and, if admitted immediately, steps the reducer.
    #[allow(clippy::too_many_arguments)]
    pub fn call(
        &mut self,
        door: &mut ModuleDoor,
        coordinators: &mut HostCoordinatorRegistry,
        operation: &str,
        args: BTreeMap<String, Json>,
        owner: u64,
        origin: CallOrigin,
        user_activation: bool,
        foreground: bool,
        parent_lease: Option<LeaseId>,
    ) -> Result<(CallContext, Admission), DoorError> {
        let (ctx, admission) = door.admit_call(
            coordinators,
            &self.package_id,
            operation,
            &args,
            owner,
            origin,
            user_activation,
            foreground,
            false,
            parent_lease,
            None,
        )?;
        if matches!(admission, Admission::Acquired(_) | Admission::Inherited(_)) {
            let input = ReducerInput::Call {
                request_id: ctx.request_id,
                operation: operation.into(),
                args,
            };
            self.apply_input(door, coordinators, input)?;
        }
        Ok((ctx, admission))
    }

    /// Feeds any closed `ReducerInput` (`CallbackResult`, `ViewInput`, `Stimulus`, `Timer`,
    /// `StreamTick`, `Overflow`, `Gap`, `Cancel`, `DurableResult`) through the reducer and door.
    pub fn apply_input(
        &mut self,
        door: &mut ModuleDoor,
        coordinators: &mut HostCoordinatorRegistry,
        input: ReducerInput,
    ) -> Result<Vec<ReducerEffect>, DoorError> {
        if let ReducerInput::Cancel { request_id } = &input {
            door.cancel_call(coordinators, *request_id);
            self.pending_callbacks.remove(request_id);
        }
        if let ReducerInput::Gap {
            stream_name,
            dropped_count,
            ..
        } = &input
        {
            *self.pending_gaps.entry(stream_name.clone()).or_insert(0) += *dropped_count;
        }
        if let ReducerInput::DurableResult {
            durable_op_id,
            idempotency_key,
            ok,
            payload,
        } = &input
        {
            let outcome = if *ok {
                Ok(serde_json::to_vec(payload).unwrap_or_default())
            } else {
                Err(DurableFailure {
                    kind: DurableFailureKind::Unavailable,
                    message: payload.to_string(),
                })
            };
            let completion = DurableCompletion {
                operation: *durable_op_id,
                attempt: 1,
                recovery: Recovery::Idempotent,
                outcome,
            };
            self.durable_settled
                .insert(idempotency_key.clone(), completion.clone());
            door.settle_durable(*durable_op_id, idempotency_key.clone(), completion);
        }

        let env = self.env(door);
        let (next_state, effects) = self.reducer.step(&self.state, &input, &env);
        self.state = next_state;

        for effect in &effects {
            match effect {
                ReducerEffect::Reply { request_id, result } => {
                    self.pending_callbacks.remove(request_id);
                    door.deliver_reply(coordinators, *request_id, result)?;
                    self.completed_replies.insert(*request_id, result.clone());
                }
                ReducerEffect::Publish { name, value } => {
                    door.publish_value(&self.package_id, name, value.clone());
                }
                ReducerEffect::EmitStream { stream_name, item } => {
                    self.emitted_stream_items
                        .entry(stream_name.clone())
                        .or_default()
                        .push(item.clone());
                }
                ReducerEffect::EndStream { stream_name, error } => {
                    self.ended_streams
                        .insert(stream_name.clone(), error.clone());
                }
                ReducerEffect::InvokeCallback {
                    request_id,
                    callback_name,
                    args,
                } => {
                    if let Some(authority) = door.issue_callback_authority(*request_id) {
                        door.deliver_callback(authority, callback_name)?;
                        self.pending_callbacks.insert(
                            *request_id,
                            PendingCallbackRecord {
                                authority,
                                callback_name: callback_name.clone(),
                                args: args.clone(),
                                deadline_ms: self.now_ms + 50,
                            },
                        );
                    }
                }
                ReducerEffect::ViewCommand {
                    target,
                    required_mount_revision,
                    command_name,
                    payload,
                    replay,
                } => {
                    door.record_view_command(
                        true,
                        *target,
                        *required_mount_revision,
                        command_name,
                        payload.clone(),
                        *replay,
                    );
                }
                ReducerEffect::Wake { wake_id, at_ms } => {
                    self.pending_wakes.insert(*wake_id, *at_ms);
                }
                ReducerEffect::DurableIntent {
                    durable_op_id,
                    idempotency_key,
                    recovery,
                    payload,
                } => {
                    // LLP 1172.008 E12 / LLP 1172.009 E15: checkpoint/crash replay returns
                    // recorded outcome without re-emitting an already-settled DurableIntent!
                    if let Some(existing) = self.durable_settled.get(idempotency_key).cloned() {
                        let replay_payload = existing
                            .outcome
                            .as_ref()
                            .ok()
                            .and_then(|b| serde_json::from_slice::<Json>(b).ok())
                            .unwrap_or(Json::Null);
                        let replay_input = ReducerInput::DurableResult {
                            durable_op_id: *durable_op_id,
                            idempotency_key: idempotency_key.clone(),
                            ok: existing.outcome.is_ok(),
                            payload: replay_payload,
                        };
                        let (replayed_state, _) =
                            self.reducer.step(&self.state, &replay_input, &env);
                        self.state = replayed_state;
                    } else {
                        self.durable_emitted.push(EmittedDurableIntent {
                            durable_op_id: *durable_op_id,
                            idempotency_key: idempotency_key.clone(),
                            recovery: *recovery,
                            payload: payload.clone(),
                        });
                    }
                }
            }
        }
        Ok(effects)
    }

    /// Advances the virtual clock and fires all due `Wake` timers in `(at_ms, wake_id)` order.
    pub fn advance_clock(
        &mut self,
        door: &mut ModuleDoor,
        coordinators: &mut HostCoordinatorRegistry,
        to_ms: u64,
    ) -> Result<Vec<u64>, DoorError> {
        self.now_ms = to_ms;
        let mut due: Vec<(u64, u64)> = self
            .pending_wakes
            .iter()
            .filter(|(_, &at)| at <= to_ms)
            .map(|(&id, &at)| (at, id))
            .collect();
        due.sort();
        let mut fired = Vec::new();
        for (_, wake_id) in due {
            self.pending_wakes.remove(&wake_id);
            self.apply_input(door, coordinators, ReducerInput::Timer { wake_id })?;
            fired.push(wake_id);
        }
        Ok(fired)
    }

    /// Simulates a crash and relaunch: resets `session` state, pending wakes, and callbacks,
    /// while preserving world-owned `durable` state and recorded durable settlements (E12).
    pub fn crash_and_relaunch(&mut self) {
        let fresh = self.reducer.initial_state();
        self.state.session = fresh.session;
        self.completed_replies.clear();
        self.pending_callbacks.clear();
        self.pending_wakes.clear();
        self.emitted_stream_items.clear();
        self.ended_streams.clear();
        self.pending_gaps.clear();
    }

    /// Produces the unified explorer + `session/verify` state snapshot (LLP 1172.008 E12).
    pub fn snapshot(&self, door: &ModuleDoor) -> DoorSnapshot {
        let mut pending_requests = BTreeSet::new();
        for &req_id in self.pending_callbacks.keys() {
            pending_requests.insert(req_id);
        }
        if door.pending_call_count() > pending_requests.len() {
            // Reflect active non-callback calls in snapshot distinction.
            pending_requests.insert(u64::MAX - door.pending_call_count() as u64);
        }
        let stream_positions = self
            .emitted_stream_items
            .iter()
            .map(|(k, v)| (k.clone(), v.len() as u64))
            .collect();
        let active_callbacks = self
            .pending_callbacks
            .iter()
            .map(|(&req, rec)| (req, rec.callback_name.clone(), rec.deadline_ms))
            .collect();
        DoorSnapshot {
            package_id: self.package_id.clone(),
            provider: self.provider.clone(),
            binding: self.binding,
            session_state: self.state.session.clone(),
            durable_state: self.state.durable.clone(),
            pending_requests,
            pending_wakes: self.pending_wakes.clone(),
            stream_positions,
            pending_gaps: self.pending_gaps.clone(),
            active_callbacks,
        }
    }
}

// ============================================================================
// Purity (repeat + fork-vs-replay), adversarial schedules, and trace parity
// ============================================================================

/// Checks L1 reducer purity via BOTH repeat execution and fork-versus-replay equality
/// across multi-step schedules (catching cross-step hidden VM/interior state, E12).
pub fn verify_reducer_purity<R: L1Reducer>(
    reducer: &R,
    schedule: &[(StepEnv, ReducerInput)],
    fork_index: usize,
) -> Result<(), String> {
    // 1. Run full schedule once (run A).
    let mut state_a = reducer.initial_state();
    let mut trace_a = Vec::new();
    let mut checkpoint_state = state_a.clone();
    for (idx, (env, input)) in schedule.iter().enumerate() {
        if idx == fork_index {
            checkpoint_state = state_a.clone();
        }
        let (next, effects) = reducer.step(&state_a, input, env);
        trace_a.push((next.clone(), effects));
        state_a = next;
    }

    // 2. Repeat identical full schedule from scratch (run B).
    let mut state_b = reducer.initial_state();
    for (idx, (env, input)) in schedule.iter().enumerate() {
        let (next, effects) = reducer.step(&state_b, input, env);
        if (next.clone(), effects) != trace_a[idx] {
            return Err(format!(
                "reducer failed repeat-execution purity at step {idx}"
            ));
        }
        state_b = next;
    }

    // 3. Fork from checkpoint at `fork_index` and compare suffix against full replay.
    let mut forked = checkpoint_state;
    for (offset, (env, input)) in schedule.iter().skip(fork_index).enumerate() {
        let step_idx = fork_index + offset;
        let (next, effects) = reducer.step(&forked, input, env);
        if (next.clone(), effects) != trace_a[step_idx] {
            return Err(format!(
                "reducer failed fork-versus-replay purity at step {step_idx} (hidden cross-step state detected)"
            ));
        }
        forked = next;
    }
    Ok(())
}

/// Normalized closed door-alphabet trace entry for cross-binding parity checks (E12).
/// Strips binding tag and concrete host timings while preserving every call/callback/publish/view-command/durable transition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NormalizedDoorAction {
    CallAdmitted {
        package_id: String,
        operation: String,
        inherited_lease: bool,
    },
    CallRefused {
        package_id: String,
        operation: String,
    },
    CallCompleted {
        package_id: String,
        operation: String,
    },
    CallCancelled,
    CallbackInvoked {
        callback_name: String,
    },
    CallbackDroppedStale {
        callback_name: String,
    },
    Published {
        package_id: String,
        name: String,
    },
    ViewCommandRecorded {
        command_name: String,
    },
    ViewCommandDelivered {
        command_name: String,
    },
    ViewCommandDiscarded {
        command_name: String,
    },
    DurableIssued {
        recovery: Recovery,
    },
    DurableSettled {
        ok: bool,
    },
    SessionDestroyed,
}

pub fn normalize_door_trace(events: &[DoorTraceEvent]) -> Vec<NormalizedDoorAction> {
    events
        .iter()
        .filter_map(|ev| match ev {
            DoorTraceEvent::CallAdmitted {
                package_id,
                operation,
                inherited_lease,
                ..
            } => Some(NormalizedDoorAction::CallAdmitted {
                package_id: package_id.clone(),
                operation: operation.clone(),
                inherited_lease: *inherited_lease,
            }),
            DoorTraceEvent::CallRefused {
                package_id,
                operation,
                ..
            } => Some(NormalizedDoorAction::CallRefused {
                package_id: package_id.clone(),
                operation: operation.clone(),
            }),
            DoorTraceEvent::CallCompleted {
                package_id,
                operation,
                ..
            } => Some(NormalizedDoorAction::CallCompleted {
                package_id: package_id.clone(),
                operation: operation.clone(),
            }),
            DoorTraceEvent::CallCancelled { .. } => Some(NormalizedDoorAction::CallCancelled),
            DoorTraceEvent::CallbackInvoked { callback_name, .. } => {
                Some(NormalizedDoorAction::CallbackInvoked {
                    callback_name: callback_name.clone(),
                })
            }
            DoorTraceEvent::CallbackDroppedStale { callback_name, .. } => {
                Some(NormalizedDoorAction::CallbackDroppedStale {
                    callback_name: callback_name.clone(),
                })
            }
            DoorTraceEvent::Published { package_id, name } => {
                Some(NormalizedDoorAction::Published {
                    package_id: package_id.clone(),
                    name: name.clone(),
                })
            }
            DoorTraceEvent::ViewCommandRecorded { command_name, .. } => {
                Some(NormalizedDoorAction::ViewCommandRecorded {
                    command_name: command_name.clone(),
                })
            }
            DoorTraceEvent::ViewCommandDelivered { command_name, .. } => {
                Some(NormalizedDoorAction::ViewCommandDelivered {
                    command_name: command_name.clone(),
                })
            }
            DoorTraceEvent::ViewCommandDiscarded { command_name, .. } => {
                Some(NormalizedDoorAction::ViewCommandDiscarded {
                    command_name: command_name.clone(),
                })
            }
            DoorTraceEvent::DurableIssued { recovery, .. } => {
                Some(NormalizedDoorAction::DurableIssued {
                    recovery: *recovery,
                })
            }
            DoorTraceEvent::DurableSettled { ok, .. } => {
                Some(NormalizedDoorAction::DurableSettled { ok: *ok })
            }
            DoorTraceEvent::SessionDestroyed { .. } => Some(NormalizedDoorAction::SessionDestroyed),
            DoorTraceEvent::ActivationDeferredPrewarm { .. }
            | DoorTraceEvent::ActivationStarted { .. }
            | DoorTraceEvent::BusyStarted { .. }
            | DoorTraceEvent::BusyEnded { .. } => None,
        })
        .collect()
}

/// Checks door-alphabet trace parity between a `double` run and a recorded `fixture`/`real` run (E12).
pub fn compare_door_traces(
    double_trace: &[DoorTraceEvent],
    reference_trace: &[DoorTraceEvent],
) -> Result<(), String> {
    let a = normalize_door_trace(double_trace);
    let b = normalize_door_trace(reference_trace);
    if a == b {
        Ok(())
    } else {
        Err(format!(
            "door-alphabet trace parity mismatch:\n  double:    {a:?}\n  reference: {b:?}"
        ))
    }
}

/// Blocking exploration reorder window bound (`LLP 1196` D4): covers pairwise swaps
/// and duplicate delivery without factorial blowup; deeper reorder runs hourly only.
pub const MAX_REORDER: usize = 2;

/// Generate bounded reorder and duplicate-delivery schedules within `max_reorder`
/// (typically [`MAX_REORDER`]).
pub fn bounded_reorder_schedules<T: Clone>(events: &[T], max_reorder: usize) -> Vec<Vec<T>> {
    let mut out = vec![events.to_vec()];
    if max_reorder == 0 || events.is_empty() {
        return out;
    }
    // Adjacent / within-window pairwise swaps.
    for i in 0..events.len() {
        for j in (i + 1)..=(i + max_reorder - 1).min(events.len().saturating_sub(1)) {
            let mut swapped = events.to_vec();
            swapped.swap(i, j);
            out.push(swapped);
        }
    }
    // Single duplicate delivery per event within the bounded window.
    for i in 0..events.len().min(max_reorder) {
        let mut dup = events.to_vec();
        dup.insert(i + 1, events[i].clone());
        out.push(dup);
    }
    out
}

/// Conditional protocol assumption printed in every verification receipt (`LLP 1196` D4).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProtocolAssumption {
    pub package_id: String,
    pub version: String,
    pub binding: Binding,
}

impl ProtocolAssumption {
    pub fn receipt_line(&self) -> String {
        let b = match self.binding {
            Binding::Double => "double",
            Binding::Fixture => "fixture",
            Binding::Real => "real",
        };
        format!(
            "verified assuming protocol {}@{} ({b})",
            self.package_id, self.version
        )
    }
}

/// Receipt protocol coverage summary (`LLP 1196` D4, `LLP 1194` D2).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProtocolCoverage {
    pub assumptions: Vec<ProtocolAssumption>,
    pub unmodeled_packages: Vec<String>,
    pub coverage_complete: bool,
}

impl ProtocolCoverage {
    /// Evaluate protocol coverage for `reached_packages` against the qualified E12 double map.
    /// Any reached package without a qualified double forces `coverage_complete = false`.
    pub fn evaluate(
        reached_packages: &BTreeSet<String>,
        modeled: &BTreeMap<String, (String, Binding)>,
    ) -> Self {
        let mut assumptions = Vec::new();
        let mut unmodeled_packages = Vec::new();
        for pkg in reached_packages {
            if let Some((ver, binding)) = modeled.get(pkg) {
                assumptions.push(ProtocolAssumption {
                    package_id: pkg.clone(),
                    version: ver.clone(),
                    binding: *binding,
                });
            } else {
                unmodeled_packages.push(pkg.clone());
            }
        }
        let coverage_complete = unmodeled_packages.is_empty();
        Self {
            assumptions,
            unmodeled_packages,
            coverage_complete,
        }
    }

    pub fn receipt_lines(&self) -> Vec<String> {
        let mut lines: Vec<String> = self.assumptions.iter().map(|a| a.receipt_line()).collect();
        for missing in &self.unmodeled_packages {
            lines.push(format!(
                "coverage: incomplete (reached unmodeled package `{missing}` without E12 L0/L1 double)"
            ));
        }
        lines
    }
}
