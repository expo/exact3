//! Pluggable external deterministic backend simulator adapter for `exact verify` (LLP 1203 D5).
//!
//! Spawns a user-supplied `--sim-backend <command>` over stdio JSON lines using
//! `exact_explore_fault_api::ProcessSimBackend`, routes app source calls through
//! `handle-request`, extracts declared external-schema queries (`/q/<op>`) and
//! mutations (`/m/<op>`) from `Plan::modules`, runs a bounded fault schedule
//! (`set_clock`, `ServerCrashRestart`, multi-replica queries/mutations, and optional
//! `snapshot`/`restore`) with deterministic `ScheduleTrace::shrink` counterexample
//! reduction, and maps simulator provenance into `exact_session_verify_api::ExternalSimProvenance`.
#![forbid(unsafe_code)]

use crate::world::Answers;
use exact_engine_api::{CallFailure, CallFailureKind, Reply};
use exact_explore_fault_api::{
    BackendFaultKind, CanonicalTicket, ClockStepKind, DeliveryOutcome, EndpointId, FaultPlan,
    ProcessSimBackend, ScheduleTrace, SimBackend, SimEvent, SimHttpRequest,
};
use exact_plan::{Plan, TypeKind, TypesId};
use exact_session_verify_api::{
    Claim, Evidence, ExternalSimProvenance, Merge, Outcome, Replayed, Walked,
};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// Initial frozen virtual clock (Unix ms) passed on `reset`.
const INITIAL_CLOCK_MS: u64 = 1_700_000_000_000;
/// Deterministic seed for the post-walk bounded fault schedule.
const FAULT_PROBE_SEED: u64 = 1;

/// One query or mutation declared via an imported `"kind": "schema"` descriptor
/// (`Plan::modules`, LLP 1203 D4/D5).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SchemaOperation {
    pub name: String,
    pub schema: String,
    pub is_mutation: bool,
    pub sample_body: String,
}

impl SchemaOperation {
    fn path(&self) -> String {
        if self.is_mutation {
            format!("/m/{}", self.name)
        } else {
            format!("/q/{}", self.name)
        }
    }
}

/// Extract external-schema queries and mutations declared in `plan.modules`
/// (LLP 1203 D4) along with deterministic typed JSON argument payloads derived
/// from `Plan::source_params` and `Plan::types`.
pub fn extract_schema_operations(plan: &Plan) -> Vec<SchemaOperation> {
    let mut ops = Vec::new();
    for row in &plan.modules {
        let meta: Value = serde_json::from_str(plan.str(row.substitute)).unwrap_or(Value::Null);
        let Some(schema) = meta.get("schema").and_then(Value::as_str) else {
            continue;
        };
        let name = plan.str(row.declared).to_owned();
        let mut args = Map::new();
        if let Some(src) = plan.sources.get(row.source.0 as usize) {
            for (index, param_id) in src.params.iter().enumerate() {
                if let Some(param) = plan.source_params.get(param_id.0 as usize) {
                    args.insert(format!("arg{index}"), sample_value_for_type(plan, param.ty, 0));
                }
            }
        }
        ops.push(SchemaOperation {
            name,
            schema: schema.to_owned(),
            is_mutation: row.send,
            sample_body: Value::Object(args).to_string(),
        });
    }
    ops
}

fn sample_value_for_type(plan: &Plan, ty: TypesId, depth: u8) -> Value {
    if depth >= 4 {
        return Value::Null;
    }
    let Some(row) = plan.types.get(ty.0 as usize) else {
        return Value::Null;
    };
    match row.kind {
        TypeKind::Number => Value::from(1),
        TypeKind::Bool => Value::from(false),
        TypeKind::String => Value::String("sim-1".into()),
        TypeKind::Unit | TypeKind::Option => Value::Null,
        TypeKind::List => Value::Array(Vec::new()),
        TypeKind::Record => {
            let mut obj = Map::new();
            for fid in row.fields.iter() {
                if let Some(field) = plan.fields.get(fid.0 as usize) {
                    let fname = plan.str(field.name).to_owned();
                    obj.insert(fname, sample_value_for_type(plan, field.ty, depth + 1));
                }
            }
            Value::Object(obj)
        }
    }
}

#[derive(Clone, Debug)]
struct ProbeTarget {
    path: String,
    body: String,
}

/// Splits a `--sim-backend` command string into `(program, args)` supporting single and double quotes.
pub fn split_command(command: &str) -> Result<(String, Vec<String>), String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    let mut token_started = false;

    for ch in command.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            token_started = true;
            continue;
        }
        if in_single {
            if ch == '\'' {
                in_single = false;
            } else {
                current.push(ch);
            }
            continue;
        }
        if in_double {
            match ch {
                '"' => in_double = false,
                '\\' => escaped = true,
                _ => current.push(ch),
            }
            continue;
        }
        match ch {
            '\\' => {
                escaped = true;
                token_started = true;
            }
            '\'' => {
                in_single = true;
                token_started = true;
            }
            '"' => {
                in_double = true;
                token_started = true;
            }
            c if c.is_whitespace() => {
                if token_started {
                    parts.push(std::mem::take(&mut current));
                    token_started = false;
                }
            }
            _ => {
                current.push(ch);
                token_started = true;
            }
        }
    }
    if escaped || in_single || in_double {
        return Err("unterminated quote or escape in --sim-backend command".into());
    }
    if token_started {
        parts.push(current);
    }
    let mut iter = parts.into_iter();
    let Some(program) = iter.next().filter(|p| !p.is_empty()) else {
        return Err("--sim-backend requires a nonempty command".into());
    };
    Ok((program, iter.collect()))
}

/// Shared handle to one live external simulator process bound to an `exact verify` walk.
#[derive(Clone)]
pub struct SimBackendSession {
    backend: Arc<Mutex<ProcessSimBackend>>,
    provenance: ExternalSimProvenance,
}

impl SimBackendSession {
    pub fn spawn(command: &str) -> Result<Self, String> {
        let (program, args) = split_command(command)?;
        let mut backend = ProcessSimBackend::spawn(&program, &args)
            .map_err(|e| format!("sim-backend `{program}`: {e}"))?;
        let wire =
            backend.provenance().map_err(|e| format!("sim-backend `{program}` provenance: {e}"))?;
        backend
            .reset(FAULT_PROBE_SEED, INITIAL_CLOCK_MS)
            .map_err(|e| format!("sim-backend `{program}` reset: {e}"))?;
        let provenance = ExternalSimProvenance {
            name: wire.name,
            version: wire.version,
            capabilities: wire.capabilities,
            frozen_clock: wire.frozen_clock,
            assumed_protocols: wire.assumed_protocols,
        };
        Ok(Self { backend: Arc::new(Mutex::new(backend)), provenance })
    }

    pub fn provenance(&self) -> ExternalSimProvenance {
        self.provenance.clone()
    }

    pub fn answers(&self) -> SimBackendWorld {
        SimBackendWorld { backend: Arc::clone(&self.backend) }
    }

    /// Runs a bounded deterministic fault schedule (`set_clock`, `ServerCrashRestart`,
    /// multi-replica app-source and external-schema probes, and optional `snapshot`/`restore`)
    /// against the live simulator, shrinking and replaying any failure via `ScheduleTrace::shrink`.
    pub fn run_fault_probe(
        &self,
        app_sources: &[String],
        schema_ops: &[SchemaOperation],
    ) -> Result<Claim<String>, String> {
        let started = Instant::now();
        let targets = build_probe_targets(app_sources, schema_ops);
        let events = build_fault_schedule(&targets);
        let plan = FaultPlan {
            seed: FAULT_PROBE_SEED,
            max_steps: (events.len().max(1) as u32) + 4,
            max_reorder_window: 1,
            events: events.clone(),
        };
        plan.validate().map_err(|e| format!("invalid sim-backend fault plan: {e}"))?;

        let mut backend =
            self.backend.lock().map_err(|_| "sim-backend mutex poisoned".to_owned())?;

        let eval = eval_schedule(&mut backend, FAULT_PROBE_SEED, &events, &targets);
        let elapsed_ms = started.elapsed().as_millis() as u64;
        let walked = Walked {
            roots: vec![format!("sim-backend:{}", self.provenance.name)],
            depth: events.len() as u32,
            budget: u64::from(plan.max_steps),
            states: (events.len() as u64) + 1,
            deepest: events.len() as u32,
            events: events.len() as u64,
            cut: 0,
            merge: Merge::Path,
            exact_degraded: vec![],
            varied: vec![
                "sim-backend set_clock".into(),
                "sim-backend ServerCrashRestart".into(),
                "sim-backend multi-replica queries/mutations".into(),
                "sim-backend snapshot/restore".into(),
            ],
            fixed: vec![format!("seed={FAULT_PROBE_SEED}"), format!("clock_ms={INITIAL_CLOCK_MS}")],
            elapsed_ms,
        };

        match eval {
            Ok(used_snapshot) => Ok(Claim::authored(
                "sim-backend/fault-schedule".into(),
                Outcome::Held { evidence: Evidence::Tested(walked) },
                format!(
                    "external simulator {} {} passed bounded fault schedule ({} events, {} schema ops: set_clock, ServerCrashRestart, snapshot/restore={used_snapshot})",
                    self.provenance.name,
                    self.provenance.version,
                    events.len(),
                    schema_ops.len(),
                ),
            )),
            Err(first_err) => {
                let trace = ScheduleTrace { seed: FAULT_PROBE_SEED, events: events.clone() };
                let shrunk = trace
                    .shrink(|candidate| {
                        eval_schedule(&mut backend, FAULT_PROBE_SEED, candidate, &targets).is_err()
                    })
                    .map_err(|e| format!("sim-backend shrink failed: {e}"))?;
                let replay_err = match eval_schedule(
                    &mut backend,
                    FAULT_PROBE_SEED,
                    &shrunk.events,
                    &targets,
                ) {
                    Err(err) => err,
                    Ok(_) => {
                        return Err(format!(
                            "external simulator {} fault failure did not replay deterministically: {first_err}",
                            self.provenance.name
                        ));
                    }
                };
                let inputs: Vec<String> =
                    shrunk.events.iter().map(|ev| describe_event(ev, &targets)).collect();
                let checkpoint = format!("sim-backend:{}", self.provenance.name);
                let counterexample = Replayed::observed(
                    (&inputs, &replay_err),
                    (inputs.clone(), replay_err.clone()),
                    checkpoint,
                )?;
                Ok(Claim::authored(
                    "sim-backend/fault-schedule".into(),
                    Outcome::False { evidence: Evidence::Tested(walked), counterexample },
                    format!(
                        "external simulator {} failed fault schedule ({replay_err}); shrunk from {} to {} event(s)",
                        self.provenance.name,
                        events.len(),
                        shrunk.events.len()
                    ),
                ))
            }
        }
    }
}

/// `Answers` adapter backed by a shared [`SimBackendSession`].
pub struct SimBackendWorld {
    backend: Arc<Mutex<ProcessSimBackend>>,
}

impl Answers for SimBackendWorld {
    fn answer(&mut self, source: &str, args: &[u8]) -> Reply {
        let body = if args.is_empty() {
            "{}".to_owned()
        } else {
            String::from_utf8_lossy(args).into_owned()
        };
        let mut headers = BTreeMap::new();
        headers.insert("content-type".into(), "application/json".into());
        let request =
            SimHttpRequest { method: "POST".into(), path: format!("/q/{source}"), headers, body };
        let Ok(mut backend) = self.backend.lock() else {
            return Reply::Called(Err(CallFailure {
                kind: CallFailureKind::Unavailable,
                message: format!("{source}: sim-backend lock poisoned"),
            }));
        };
        match backend.handle_request(EndpointId(1), request) {
            Ok(resp) if (200..300).contains(&resp.status) => {
                Reply::Called(Ok(resp.body.into_bytes()))
            }
            Ok(resp) => Reply::Called(Err(CallFailure {
                kind: match resp.status {
                    404 => CallFailureKind::UnknownSource,
                    400 => CallFailureKind::BadArguments,
                    _ => CallFailureKind::Unavailable,
                },
                message: format!("{source}: HTTP {}: {}", resp.status, resp.body),
            })),
            Err(error) => Reply::Called(Err(CallFailure {
                kind: CallFailureKind::Unavailable,
                message: format!("{source}: {error}"),
            })),
        }
    }
}

fn build_probe_targets(app_sources: &[String], schema_ops: &[SchemaOperation]) -> Vec<ProbeTarget> {
    let mut targets = Vec::new();
    for source in app_sources.iter().take(4) {
        targets.push(ProbeTarget { path: format!("/q/{source}"), body: "{}".into() });
    }
    for op in schema_ops.iter().take(4) {
        targets.push(ProbeTarget { path: op.path(), body: op.sample_body.clone() });
    }
    targets
}

fn build_fault_schedule(targets: &[ProbeTarget]) -> Vec<SimEvent> {
    let mut events = vec![SimEvent::ClockStep { step: ClockStepKind::FixedDeltaMs(5_000) }];
    for (idx, _) in targets.iter().enumerate() {
        events.push(SimEvent::Deliver {
            target: EndpointId(1),
            ticket: CanonicalTicket(idx as u64),
            seq: Some(1),
            outcome: DeliveryOutcome::Ok,
        });
    }
    events.push(SimEvent::BackendFault { action: BackendFaultKind::ServerCrashRestart });
    events.push(SimEvent::ClockStep { step: ClockStepKind::FixedDeltaMs(1_000) });
    for (idx, _) in targets.iter().enumerate() {
        events.push(SimEvent::Deliver {
            target: EndpointId(2),
            ticket: CanonicalTicket(idx as u64),
            seq: Some(2),
            outcome: DeliveryOutcome::Ok,
        });
    }
    events
}

fn eval_schedule(
    backend: &mut ProcessSimBackend,
    seed: u64,
    events: &[SimEvent],
    targets: &[ProbeTarget],
) -> Result<bool, String> {
    let mut clock_ms = INITIAL_CLOCK_MS;
    backend.reset(seed, clock_ms).map_err(|e| format!("reset: {e}"))?;
    let snapshot = backend.snapshot().map_err(|e| format!("snapshot: {e}"))?;

    for ev in events {
        match ev {
            SimEvent::ClockStep { step: ClockStepKind::FixedDeltaMs(ms) } => {
                clock_ms = clock_ms.saturating_add(u64::from(*ms));
                backend.set_clock(clock_ms).map_err(|e| format!("set_clock({clock_ms}): {e}"))?;
            }
            SimEvent::BackendFault { action } => {
                backend
                    .inject_fault(action.clone())
                    .map_err(|e| format!("inject_fault({action:?}): {e}"))?;
            }
            SimEvent::Deliver { target, ticket, .. } if !targets.is_empty() => {
                let probe = &targets[(ticket.0 as usize) % targets.len()];
                let mut headers = BTreeMap::new();
                headers.insert("content-type".into(), "application/json".into());
                let req = SimHttpRequest {
                    method: "POST".into(),
                    path: probe.path.clone(),
                    headers,
                    body: probe.body.clone(),
                };
                let resp = backend
                    .handle_request(*target, req)
                    .map_err(|e| format!("handle_request({}): {e}", probe.path))?;
                if resp.status >= 500 {
                    return Err(format!(
                        "{} returned HTTP {} on endpoint {}",
                        probe.path, resp.status, target.0
                    ));
                }
            }
            _ => {}
        }
    }

    if let Some(id) = snapshot {
        backend.restore(id).map_err(|e| format!("restore({}): {e}", id.0))?;
        Ok(true)
    } else {
        Ok(false)
    }
}

fn describe_event(ev: &SimEvent, targets: &[ProbeTarget]) -> String {
    match ev {
        SimEvent::ClockStep { step: ClockStepKind::FixedDeltaMs(ms) } => {
            format!("clock-step(+{ms}ms)")
        }
        SimEvent::BackendFault { action } => format!("backend-fault({action:?})"),
        SimEvent::Deliver { target, ticket, .. } => {
            let path = targets
                .get((ticket.0 as usize) % targets.len().max(1))
                .map(|p| p.path.as_str())
                .unwrap_or("unknown");
            format!("deliver(endpoint={}, POST {path})", target.0)
        }
        other => format!("{other:?}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_command_handles_quotes_and_refuses_malformed() {
        assert_eq!(
            split_command("sim-bin --dir \"my app\" --clock '1000'").unwrap(),
            (
                "sim-bin".into(),
                vec!["--dir".into(), "my app".into(), "--clock".into(), "1000".into()]
            )
        );
        assert!(split_command("   ").is_err());
        assert!(split_command("sim-bin \"unterminated").is_err());
    }
}
