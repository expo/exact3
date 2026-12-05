//! External automated acceptance grader for LLP 1210.001 D2.
//!
//! Runs identical, surface-blind acceptance checks over compiled `exact_plan::Plan` artifacts
//! from both Contract and bounded-TSX arms:
//! 1. Plan IR semantic byte identity (`canonical_plan_bytes`) and structural table parity
//! 2. P9 bundle byte bounds (`plan.encode().len() <= task.max_plan_bytes`)
//! 3. Live `CoreEngine` execution (layout/scene, component frame isolation, route-screen atomic
//!    entity replace & `OwnerGone`, static `component_slot_fills`, and `modules/door` double)
//! 4. W1 seeded-fault refusal (compile-time rejection with expected diagnostic id; zero escapes)
//! 5. Exact Studio / Forma P19 AST round-trip (`Op::SetToken` + byte-exact `undo` + P19 spans)
//! 6. Zero verification-only `Id<T, carrier>` / `parseId` / `formatId` wrappers

use crate::tasks::{BakeoffTask, RuntimeCheck};
use crate::tokenizer::{count_tokens, sha256_hex};
use exact_core_engine::{CoreEngine, HostInputs};
use exact_core_plan::components::{DeliveryVerdict, OwnerLife};
use exact_engine_api::{Engine, Metrics, StyledPlatform, Verdict, Viewport};
use exact_forma::{apply, undo, Op};
use exact_kernel::style::metrics::Column;
use exact_module_door::lease::{Admission, HostCoordinatorRegistry};
use exact_module_door::{Binding, CallOrigin, ModuleDoor, PermissionState, SessionGrants};
use exact_module_schema::{
    ContentionPolicy, ExecutionAffinity, FieldDecl, GrantSpec, ModuleKind, ModuleSchema,
    OperationDecl, ProviderDecl, ReceiptClass, SliceDecl, Target, TargetSupport, TypeRef,
};
use exact_plan::launch_set::LaunchSet;
use exact_plan::{ComponentUsesId, EventKind, Plan, Value};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use tsx_surface::{canonical_plan_bytes, compile_tsx, compile_tsx_with_sites};

/// Deterministic text measurement platform for hostless `CoreEngine` grading.
struct GraderMeasured;

impl StyledPlatform for GraderMeasured {
    fn measure(&self, r: &exact_scene::text::Measurement<'_>) -> Metrics {
        let width = match r.width {
            exact_scene::text::AxisOffer::Definite(w) => w,
            exact_scene::text::AxisOffer::MinContent => 0.,
            exact_scene::text::AxisOffer::MaxContent => f32::INFINITY,
        };
        let text: String = r.runs.iter().map(|run| run.text.as_ref()).collect();
        let size = r.runs.first().map_or(16.0, |run| run.style.font_size);
        let advance = size / 2.;
        let wrap = ((width / advance).floor() as usize).max(1);
        let n = text.chars().count();
        let lines = n.max(1).div_ceil(wrap);
        Metrics::new(
            (advance * n.min(wrap) as f32).min(width),
            size * lines as f32,
            size * 0.8,
        )
    }
}

fn host_inputs() -> HostInputs {
    HostInputs {
        viewport: Viewport {
            width: 800.0,
            height: 600.0,
            font: 16.0,
        },
        platform: Box::new(GraderMeasured),
        column: Column::Web,
    }
}

/// External automated acceptance verdict for one arm on one task.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArmGrade {
    /// Whether compilation succeeded.
    pub compiled: bool,
    /// Encoded `exact_plan::Plan` size in bytes.
    pub plan_bytes: usize,
    /// Whether `plan_bytes <= task.max_plan_bytes` (P9).
    pub within_bundle_bound: bool,
    /// Deterministic cl100k-equivalent token count of the authored source.
    pub source_tokens: usize,
    /// UTF-8 byte length of the authored source.
    pub source_bytes: usize,
    /// Source line count.
    pub source_lines: usize,
    /// Whether `CoreEngine` (and `modules/door` where applicable) passed all runtime checks.
    pub runtime_passed: bool,
    /// Whether the seeded fault was refused at compile time with the expected diagnostic id.
    pub seeded_fault_refused: bool,
    /// Actual diagnostic id observed on the seeded fault.
    pub seeded_fault_observed_id: String,
    /// Whether Exact Studio / Forma visual edit + undo inverse + P19 provenance round-tripped 100%.
    pub forma_p19_roundtrip: bool,
    /// Whether authored source contains zero `Id<T, carrier>` / `parseId` / `formatId` wrappers.
    pub zero_id_wrappers: bool,
    /// Number of `component_defs` rows in the lowered Plan IR.
    pub component_defs: usize,
    /// Number of `component_uses` rows in the lowered Plan IR.
    pub component_uses: usize,
    /// Number of `component_slot_fills` rows in the lowered Plan IR.
    pub component_slot_fills: usize,
    /// Number of component/route-screen owned resources (`resources[].owner.is_some()`).
    pub owned_resources: usize,
    /// Failure details if any check failed.
    pub notes: Vec<String>,
}

impl ArmGrade {
    /// True iff every external acceptance gate passed.
    pub fn passed_all(&self) -> bool {
        self.compiled
            && self.within_bundle_bound
            && self.runtime_passed
            && self.seeded_fault_refused
            && self.forma_p19_roundtrip
            && self.zero_id_wrappers
    }
}

/// Complete paired evaluation record for one of the 12 bake-off tasks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PairedTaskGrade {
    /// Stable task identifier.
    pub task_id: String,
    /// Task class label.
    pub class_label: String,
    /// Task title.
    pub title: String,
    /// SHA-256 digest of the shared task brief.
    pub brief_sha256: String,
    /// Contract arm external grade.
    pub contract: ArmGrade,
    /// Bounded-TSX arm external grade.
    pub tsx: ArmGrade,
    /// True iff both arms lower to byte-for-byte identical semantic Plan IR (`canonical_plan_bytes`).
    pub plan_ir_byte_identical: bool,
    /// True iff both arms produce identical `LaunchSet::derive` cold-start request sets.
    pub launch_set_identical: bool,
    /// Source token delta `% = (contract - tsx) / contract * 100` (negative = TSX uses more tokens).
    pub source_token_reduction_pct: f64,
}

/// Grade one paired bake-off task end to end on both Contract and bounded-TSX arms.
pub fn grade_task(task: &BakeoffTask, session_seed: u64) -> PairedTaskGrade {
    let contract_res = contract::compile(task.contract_src);
    let tsx_res = compile_tsx(task.tsx_src);

    let contract_plan = contract_res.as_ref().ok();
    let tsx_plan = tsx_res.as_ref().ok();

    let plan_ir_byte_identical = match (contract_plan, tsx_plan) {
        (Some(c), Some(t)) => canonical_plan_bytes(c) == canonical_plan_bytes(t),
        _ => false,
    };
    let launch_set_identical = match (contract_plan, tsx_plan) {
        (Some(c), Some(t)) => LaunchSet::<String>::derive(c) == LaunchSet::<String>::derive(t),
        _ => false,
    };

    let contract_grade = grade_single_arm(
        task,
        task.contract_src,
        contract_res.map_err(|e| format!("{e}")),
        false,
        session_seed * 2,
    );
    let tsx_grade = grade_single_arm(
        task,
        task.tsx_src,
        tsx_res.map_err(|es| {
            es.iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("; ")
        }),
        true,
        session_seed * 2 + 1,
    );

    let c_tok = contract_grade.source_tokens as f64;
    let t_tok = tsx_grade.source_tokens as f64;
    let source_token_reduction_pct = if c_tok > 0.0 {
        ((c_tok - t_tok) / c_tok) * 100.0
    } else {
        0.0
    };

    PairedTaskGrade {
        task_id: task.id.to_owned(),
        class_label: task.class.label().to_owned(),
        title: task.title.to_owned(),
        brief_sha256: sha256_hex(task.brief),
        contract: contract_grade,
        tsx: tsx_grade,
        plan_ir_byte_identical,
        launch_set_identical,
        source_token_reduction_pct,
    }
}

fn grade_single_arm(
    task: &BakeoffTask,
    src: &str,
    compiled: Result<Plan, String>,
    is_tsx: bool,
    session_id: u64,
) -> ArmGrade {
    let mut notes = Vec::new();
    let zero_id_wrappers =
        !src.contains("Id<") && !src.contains("parseId") && !src.contains("formatId");
    if !zero_id_wrappers {
        notes.push("authored source contains forbidden verification-only Id wrapper".into());
    }

    // Check seeded fault refusal.
    let (seeded_fault_refused, seeded_fault_observed_id) = if is_tsx {
        match compile_tsx(task.seeded_fault_tsx) {
            Ok(_) => {
                notes.push("seeded TSX fault unexpectedly compiled".into());
                (false, String::from("none"))
            }
            Err(errs) => {
                let matched = errs
                    .iter()
                    .find(|e| e.id.starts_with(task.expected_tsx_fault_id));
                let first_id = errs
                    .first()
                    .map(|e| e.id.clone())
                    .unwrap_or_else(|| "unknown".into());
                if matched.is_none() {
                    notes.push(format!(
                        "seeded TSX fault refused with `{first_id}`, expected `{}`",
                        task.expected_tsx_fault_id
                    ));
                }
                (matched.is_some(), first_id)
            }
        }
    } else {
        match contract::compile(task.seeded_fault_contract) {
            Ok(_) => {
                notes.push("seeded Contract fault unexpectedly compiled".into());
                (false, String::from("none"))
            }
            Err(err) => {
                let matched = err.id.starts_with(task.expected_contract_fault_id);
                if !matched {
                    notes.push(format!(
                        "seeded Contract fault refused with `{}`, expected `{}`",
                        err.id, task.expected_contract_fault_id
                    ));
                }
                (matched, err.id)
            }
        }
    };

    // Check Exact Studio / Forma round-trip.
    let forma_ok = verify_forma_roundtrip(task, &mut notes);

    match compiled {
        Err(msg) => {
            notes.push(format!("compile failed: {msg}"));
            ArmGrade {
                compiled: false,
                plan_bytes: 0,
                within_bundle_bound: false,
                source_tokens: count_tokens(src),
                source_bytes: src.len(),
                source_lines: src.lines().count(),
                runtime_passed: false,
                seeded_fault_refused,
                seeded_fault_observed_id,
                forma_p19_roundtrip: false,
                zero_id_wrappers,
                component_defs: 0,
                component_uses: 0,
                component_slot_fills: 0,
                owned_resources: 0,
                notes,
            }
        }
        Ok(plan) => {
            let encoded = plan.encode();
            let plan_bytes = encoded.len();
            let within_bundle_bound = plan_bytes <= task.max_plan_bytes;
            if !within_bundle_bound {
                notes.push(format!(
                    "plan size {plan_bytes} B exceeds bound {} B",
                    task.max_plan_bytes
                ));
            }
            let decoded = match Plan::decode(&encoded) {
                Ok(p) => p,
                Err(e) => {
                    notes.push(format!("Plan::decode failed: {e:?}"));
                    return ArmGrade {
                        compiled: true,
                        plan_bytes,
                        within_bundle_bound,
                        source_tokens: count_tokens(src),
                        source_bytes: src.len(),
                        source_lines: src.lines().count(),
                        runtime_passed: false,
                        seeded_fault_refused,
                        seeded_fault_observed_id,
                        forma_p19_roundtrip: false,
                        zero_id_wrappers,
                        component_defs: plan.component_defs.len(),
                        component_uses: plan.component_uses.len(),
                        component_slot_fills: plan.component_slot_fills.len(),
                        owned_resources: plan
                            .resources
                            .iter()
                            .filter(|r| r.owner.is_some())
                            .count(),
                        notes,
                    };
                }
            };

            let runtime_passed = verify_runtime(task, &decoded, session_id, &mut notes);
            let p19_ok = verify_p19_provenance(src, &decoded, is_tsx, session_id, &mut notes);

            ArmGrade {
                compiled: true,
                plan_bytes,
                within_bundle_bound,
                source_tokens: count_tokens(src),
                source_bytes: src.len(),
                source_lines: src.lines().count(),
                runtime_passed,
                seeded_fault_refused,
                seeded_fault_observed_id,
                forma_p19_roundtrip: forma_ok && p19_ok,
                zero_id_wrappers,
                component_defs: decoded.component_defs.len(),
                component_uses: decoded.component_uses.len(),
                component_slot_fills: decoded.component_slot_fills.len(),
                owned_resources: decoded
                    .resources
                    .iter()
                    .filter(|r| r.owner.is_some())
                    .count(),
                notes,
            }
        }
    }
}

fn verify_forma_roundtrip(task: &BakeoffTask, notes: &mut Vec<String>) -> bool {
    let vocab = contract_lower::forma_vocab();
    let op = Op::SetToken {
        name: task.forma_token.to_owned(),
        when: Vec::new(),
        value: task.forma_new_value.to_owned(),
        at: None,
        comment: None,
    };
    let edited = match apply(task.forma_src, &op, &vocab) {
        Ok(e) => e,
        Err(errs) => {
            notes.push(format!("forma apply failed: {errs:?}"));
            return false;
        }
    };
    if !edited.text.contains(task.forma_new_value) {
        notes.push("forma edited text missing new token value".into());
        return false;
    }
    let restored = match undo(&edited.text, &edited.inverse, &vocab) {
        Ok(r) => r,
        Err(errs) => {
            notes.push(format!("forma undo failed: {errs:?}"));
            return false;
        }
    };
    if restored.text != task.forma_src {
        notes.push("forma undo did not restore byte-exact source".into());
        return false;
    }
    true
}

fn verify_p19_provenance(
    src: &str,
    plan: &Plan,
    is_tsx: bool,
    session_id: u64,
    notes: &mut Vec<String>,
) -> bool {
    if is_tsx {
        let mapped = match compile_tsx_with_sites(src, contract_lower::CaptureSites::Mapped) {
            Ok(c) => c,
            Err(e) => {
                notes.push(format!("TSX mapped compile failed: {e:?}"));
                return false;
            }
        };
        if mapped.sites.is_none() {
            notes.push("TSX mapped compile returned no P19 sites".into());
            return false;
        }
    }
    if plan.component_uses.len() >= 2 {
        let mut engine = match CoreEngine::new(plan, session_id + 1000, host_inputs()) {
            Ok(e) => e,
            Err(e) => {
                notes.push(format!("P19 CoreEngine::new failed: {e:?}"));
                return false;
            }
        };
        if let Err(e) = engine.open("/") {
            notes.push(format!("P19 CoreEngine::open failed: {e:?}"));
            return false;
        }
        let Some(session) = engine.session() else {
            notes.push("P19 session missing".into());
            return false;
        };
        let p0 = session.component_provenance(ComponentUsesId(0));
        let p1 = session.component_provenance(ComponentUsesId(1));
        match (p0, p1) {
            (Some(a), Some(b)) => {
                if a.def_span.line == 0 || a.call_site_span.line == 0 || b.call_site_span.line == 0
                {
                    notes.push("P19 spans contain line 0".into());
                    return false;
                }
                if a.call_site_span == b.call_site_span {
                    notes.push("P19 call_site_span collided across two component uses".into());
                    return false;
                }
            }
            _ => {
                notes.push("P19 component_provenance missing for use 0 or 1".into());
                return false;
            }
        }
    }
    true
}

fn verify_runtime(
    task: &BakeoffTask,
    plan: &Plan,
    session_id: u64,
    notes: &mut Vec<String>,
) -> bool {
    match task.runtime_check {
        RuntimeCheck::BootRoot => {
            let mut engine = match CoreEngine::new(plan, session_id, host_inputs()) {
                Ok(e) => e,
                Err(e) => {
                    notes.push(format!("CoreEngine::new failed: {e:?}"));
                    return false;
                }
            };
            if let Err(e) = engine.open("/") {
                notes.push(format!("CoreEngine::open(/) failed: {e:?}"));
                return false;
            }
            true
        }
        RuntimeCheck::DeepLinkRoute { url, min_routes } => {
            if plan.routes.len() < min_routes {
                notes.push(format!(
                    "expected >= {min_routes} routes, got {}",
                    plan.routes.len()
                ));
                return false;
            }
            let mut engine = match CoreEngine::new(plan, session_id, host_inputs()) {
                Ok(e) => e,
                Err(e) => {
                    notes.push(format!("CoreEngine::new failed: {e:?}"));
                    return false;
                }
            };
            if let Err(e) = engine.open(url) {
                notes.push(format!("CoreEngine::open({url}) failed: {e:?}"));
                return false;
            }
            true
        }
        RuntimeCheck::CompiledComponentToggle {
            defs,
            uses,
            target_use,
            slot_name,
        } => {
            if plan.component_defs.len() != defs || plan.component_uses.len() != uses {
                notes.push(format!(
                    "expected ({defs} defs, {uses} uses), got ({}, {})",
                    plan.component_defs.len(),
                    plan.component_uses.len()
                ));
                return false;
            }
            let mut engine = match CoreEngine::new(plan, session_id, host_inputs()) {
                Ok(e) => e,
                Err(e) => {
                    notes.push(format!("CoreEngine::new failed: {e:?}"));
                    return false;
                }
            };
            if let Err(e) = engine.open("/") {
                notes.push(format!("CoreEngine::open(/) failed: {e:?}"));
                return false;
            }
            let Some(session) = engine.session_mut() else {
                notes.push("missing live session".into());
                return false;
            };
            let key = {
                let Some(rt) = session.components() else {
                    notes.push("missing component runtime".into());
                    return false;
                };
                match rt.instance_for_use(ComponentUsesId(target_use)) {
                    Some(inst) => inst.key.clone(),
                    None => {
                        notes.push(format!("missing instance for use {target_use}"));
                        return false;
                    }
                }
            };
            let before = session.components().unwrap().evaluation_count();
            match session.dispatch_component_event(&key, Some("toggle"), EventKind::Press, None) {
                Ok(true) => {}
                other => {
                    notes.push(format!("toggle event failed: {other:?}"));
                    return false;
                }
            }
            let rt = session.components().unwrap();
            if rt.evaluation_count() - before != 1 {
                notes.push("P1 violation: toggling 1 component evaluated >1 instance".into());
                return false;
            }
            if rt.instance_slot(&key, slot_name, plan) != Some(&Value::Bool(true)) {
                notes.push(format!("slot `{slot_name}` did not flip to true"));
                return false;
            }
            true
        }
        RuntimeCheck::SlottedComponent {
            defs,
            uses,
            slot_fills,
        } => {
            if plan.component_defs.len() != defs
                || plan.component_uses.len() != uses
                || plan.component_slot_fills.len() != slot_fills
            {
                notes.push(format!(
                    "expected ({defs} defs, {uses} uses, {slot_fills} slot_fills), got ({}, {}, {})",
                    plan.component_defs.len(),
                    plan.component_uses.len(),
                    plan.component_slot_fills.len()
                ));
                return false;
            }
            let mut engine = match CoreEngine::new(plan, session_id, host_inputs()) {
                Ok(e) => e,
                Err(e) => {
                    notes.push(format!("CoreEngine::new failed: {e:?}"));
                    return false;
                }
            };
            if let Err(e) = engine.open("/") {
                notes.push(format!("CoreEngine::open(/) failed: {e:?}"));
                return false;
            }
            let rt = engine.session().unwrap().components().unwrap();
            let i0 = rt.instance_for_use(ComponentUsesId(0)).unwrap();
            let i1 = rt.instance_for_use(ComponentUsesId(1)).unwrap();
            i0.slot_fills.len() == 1 && i1.slot_fills.len() == 1
        }
        RuntimeCheck::EntityReplace {
            initial_url,
            replace_url,
            first_id,
            second_id,
            input_test_id,
        } => {
            if plan.resources.is_empty() || plan.resources[0].owner.is_none() {
                notes.push("expected route-screen owned resource (`resources[0].owner`)".into());
                return false;
            }
            let mut engine = match CoreEngine::new(plan, session_id, host_inputs()) {
                Ok(e) => e,
                Err(e) => {
                    notes.push(format!("CoreEngine::new failed: {e:?}"));
                    return false;
                }
            };
            if let Err(e) = engine.open(initial_url) {
                notes.push(format!("CoreEngine::open({initial_url}) failed: {e:?}"));
                return false;
            }
            let (key_1, ticket_1) = {
                let session = engine.session_mut().unwrap();
                let reqs = session.take_owned_requests();
                if reqs.len() != 1 || reqs[0].args != vec![Value::str(first_id)] {
                    notes.push(format!("unexpected initial owned requests: {reqs:?}"));
                    return false;
                }
                let k = reqs[0].instance.clone();
                let t = reqs[0].ticket;
                let _ = session.dispatch_component_event(
                    &k,
                    Some(input_test_id),
                    EventKind::Input,
                    Some(Value::str("draft-1")),
                );
                (k, t)
            };
            if engine.replace(replace_url) != Verdict::Accepted {
                notes.push(format!("engine.replace({replace_url}) not accepted"));
                return false;
            }
            let session = engine.session_mut().unwrap();
            if !session.last_cancelled_tickets().contains(&ticket_1) {
                notes.push("entity replace did not cancel in-flight owned ticket".into());
                return false;
            }
            if session.components().unwrap().instance(&key_1).unwrap().life != OwnerLife::Retired {
                notes.push("previous entity instance was not Retired".into());
                return false;
            }
            let stale = Value::record(vec![Value::str(first_id), Value::str("Stale")]);
            if session.deliver_owned_reply(ticket_1, Ok(stale)).ok()
                != Some(DeliveryVerdict::OwnerGone)
            {
                notes.push("late reply for retired entity was not rejected with OwnerGone".into());
                return false;
            }
            let next_reqs = session.take_owned_requests();
            if next_reqs.len() != 1 || next_reqs[0].args != vec![Value::str(second_id)] {
                notes.push(format!("unexpected second entity requests: {next_reqs:?}"));
                return false;
            }
            true
        }
        RuntimeCheck::NativeDoorDouble => {
            let mut engine = match CoreEngine::new(plan, session_id, host_inputs()) {
                Ok(e) => e,
                Err(e) => {
                    notes.push(format!("CoreEngine::new failed: {e:?}"));
                    return false;
                }
            };
            if let Err(e) = engine.open("/") {
                notes.push(format!("CoreEngine::open(/) failed: {e:?}"));
                return false;
            }
            verify_native_door_double(notes)
        }
    }
}

/// Exercise `modules/door` `Binding::Double` over a real typed `ModuleSchema` (Task T11).
fn verify_native_door_double(notes: &mut Vec<String>) -> bool {
    let targets: Vec<TargetSupport> = Target::ALL
        .into_iter()
        .map(|t| {
            let ok = matches!(t, Target::Ios | Target::Android | Target::Web);
            TargetSupport {
                target: t,
                supported: ok,
                min_os: ok.then(|| "16.0".into()),
                refusal_reason: (!ok).then(|| format!("{} unsupported", t.as_str())),
                binding: ok.then(|| format!("haptics_{}", t.as_str())),
                predicates: vec![],
                receipt_class: ReceiptClass::Unattended,
            }
        })
        .collect();
    let schema = ModuleSchema {
        package_id: "@exact/haptics".into(),
        kind: ModuleKind::FirstParty,
        version: "0.1.0".into(),
        doc: "Haptic feedback module schema for bake-off T11.".into(),
        allowed_profiles: vec![],
        coordinators: vec![],
        shapes: vec![],
        enums: vec![],
        slices: vec![SliceDecl {
            name: "core".into(),
            link_unit: "haptics_core".into(),
            shared_rust_core: None,
            host_services: vec![],
            grants: vec![GrantSpec::Capability {
                name: "haptics.pulse".into(),
            }],
            contributions: vec![],
            required_config_keys: vec![],
            doc: "".into(),
        }],
        providers: vec![ProviderDecl {
            name: "default".into(),
            default_for_targets: vec![Target::Ios, Target::Android, Target::Web],
            targets,
            contributions: vec![],
            required_config_keys: vec![],
        }],
        operations: vec![OperationDecl {
            name: "pulse".into(),
            slice: "core".into(),
            affinity: ExecutionAffinity::Main,
            sync_from_owner: false,
            args: vec![FieldDecl {
                name: "intensity".into(),
                ty: TypeRef::Int {
                    min: Some(1),
                    max: Some(100),
                },
                optional: false,
                doc: "".into(),
            }],
            result: TypeRef::Bool,
            errors: vec![],
            resources: vec![],
            coordinators: vec![],
            contention: ContentionPolicy::Queue,
            retain_lease_across_callbacks: false,
            callbacks: vec![],
            durable: None,
            grants: vec![],
            requires_user_activation: true,
            requires_foreground: true,
            doc: "".into(),
        }],
        streams: vec![],
        published_values: vec![],
        views: vec![],
        activation_roots: vec![],
    };
    let mut grants = SessionGrants::default();
    grants.allow_capability("haptics.pulse");
    let mut door = match ModuleDoor::new(1, 1, Target::Ios, vec![schema], grants, true) {
        Ok(d) => d,
        Err(e) => {
            notes.push(format!("ModuleDoor::new failed: {e:?}"));
            return false;
        }
    };
    if let Err(e) = door.bind_package(
        "@exact/haptics",
        "default",
        Binding::Double,
        BTreeSet::from(["core".into()]),
        true,
        PermissionState::Granted,
    ) {
        notes.push(format!("ModuleDoor::bind_package failed: {e:?}"));
        return false;
    }
    let mut coords = HostCoordinatorRegistry::default();
    let valid_args = BTreeMap::from([("intensity".into(), json!(85))]);
    let (ctx, adm) = match door.admit_call(
        &mut coords,
        "@exact/haptics",
        "pulse",
        &valid_args,
        10,
        CallOrigin::UserGesture,
        true,
        true,
        false,
        None,
        None,
    ) {
        Ok(v) => v,
        Err(e) => {
            notes.push(format!("ModuleDoor::admit_call failed: {e:?}"));
            return false;
        }
    };
    if !matches!(adm, Admission::Acquired(_)) {
        notes.push(format!("expected Admission::Acquired, got {adm:?}"));
        return false;
    }
    if let Err(e) = door.complete_call(&mut coords, ctx.request_id, true) {
        notes.push(format!("ModuleDoor::complete_call failed: {e:?}"));
        return false;
    }
    // Verify out-of-range intensity (150 > 100) is refused loudly by the door.
    let bad_args = BTreeMap::from([("intensity".into(), json!(150))]);
    if door
        .admit_call(
            &mut coords,
            "@exact/haptics",
            "pulse",
            &bad_args,
            11,
            CallOrigin::UserGesture,
            true,
            true,
            false,
            None,
            None,
        )
        .is_ok()
    {
        notes.push("ModuleDoor failed to refuse out-of-range intensity=150".into());
        return false;
    }
    true
}
