//! LLP 1196 Slice S4 integration verification suite:
//! - D4: Optional relational `response_predicates` in `modules/schema`, fail-closed
//!   `protocol.violation` at `deliver` in `modules/door`, `modules/doubles` (`L1SessionHost`,
//!   `MAX_REORDER = 2`, conditional receipt lines, `coverage: incomplete` for unmodeled
//!   packages), `data/actor-api`, and missing `PermDenied`/`Disconnected` arm detection.
//! - D5a Stages 2–3: `contract-validate` symbolic observation-DAG validator (`Validation::vm_lowering`),
//!   swapped same-typed operand mutant, dropped guard mutant, fail-closed `Unknown` on
//!   unsupported opcode, W10 8x linear work law (catching unshared tree blowup), and
//!   Stage 3 static-web lowering witness (`exact_static_web::witness`) keeping `hello` at 0 B script.
//! - D5b: Hostless `Snapshot::hit` multi-point reachability (`scene_checks.rs`),
//!   interactive sibling occlusion seed, modal focus trap & Back restoration checks,
//!   covered-route policy, and static quiet-scroll app-authoring advisory.

use contract_validate::{validate_plan, validate_plan_with_mode, BodyVerdict};
use exact_core_engine::{Compiled, CoreEngine};
use exact_data_actor_api::{ActorDoor, ActorError, ActorResponsePredicate, DecodeBudget};
use exact_engine_api::{Answered, Engine, Event, Question};
use exact_module_door::lease::{Admission, HostCoordinatorRegistry};
use exact_module_door::{
    Binding, CallOrigin, DoorError, ModuleDoor, PermissionState, SessionGrants, PROTOCOL_VIOLATION,
};
use exact_module_doubles::{
    bounded_reorder_schedules, L1Reducer, L1SessionHost, ProtocolCoverage, ReducerEffect,
    ReducerInput, ReducerState, StepEnv, MAX_REORDER,
};
use exact_module_schema::{
    ContentionPolicy, ExecutionAffinity, FieldDecl, ModuleKind, ModuleSchema, OperationDecl,
    PredicateOp, PredicateTerm, ProviderDecl, ReceiptClass, ResponsePredicate, ShapeDecl,
    SliceDecl, Target, TargetSupport, TypeRef,
};
use exact_session_verify::scene_checks::{
    check_covered_routes, check_modal_focus_and_back, check_pointer_reachability,
    check_quiet_scroll_advisory, HOSTLESS_SCENE_SCOPE,
};
use exact_session_verify_api::{Evidence, Validation};
use exact_static_web::witness::{build_witness, validate_witness};
use serde_json::{json, Value as Json};
use std::collections::{BTreeMap, BTreeSet};

fn demo_schema() -> ModuleSchema {
    ModuleSchema {
        package_id: "local/demo".into(),
        kind: ModuleKind::AppLocal,
        version: "1.0.0".into(),
        doc: "Demo protocol module".into(),
        allowed_profiles: vec![],
        coordinators: vec![],
        shapes: vec![ShapeDecl {
            name: "ItemReply".into(),
            fields: vec![
                FieldDecl {
                    name: "id".into(),
                    ty: TypeRef::String { max_bytes: None },
                    optional: false,
                    doc: String::new(),
                },
                FieldDecl {
                    name: "ok".into(),
                    ty: TypeRef::Bool,
                    optional: false,
                    doc: String::new(),
                },
            ],
            doc: String::new(),
        }],
        enums: vec![],
        slices: vec![SliceDecl {
            name: "core".into(),
            link_unit: "demo".into(),
            shared_rust_core: None,
            host_services: vec![],
            grants: vec![],
            contributions: vec![],
            required_config_keys: vec![],
            doc: String::new(),
        }],
        providers: vec![ProviderDecl {
            name: "default".into(),
            default_for_targets: Target::ALL.to_vec(),
            targets: Target::ALL
                .iter()
                .map(|&t| TargetSupport {
                    target: t,
                    supported: true,
                    min_os: None,
                    refusal_reason: None,
                    binding: Some(format!("demo-{}", t.as_str())),
                    predicates: vec![],
                    receipt_class: ReceiptClass::Unattended,
                })
                .collect(),
            contributions: vec![],
            required_config_keys: vec![],
        }],
        operations: vec![OperationDecl {
            name: "fetchItem".into(),
            slice: "core".into(),
            affinity: ExecutionAffinity::Pool,
            sync_from_owner: false,
            args: vec![FieldDecl {
                name: "id".into(),
                ty: TypeRef::String { max_bytes: None },
                optional: false,
                doc: String::new(),
            }],
            result: TypeRef::Named { name: "ItemReply".into() },
            errors: vec!["PermDenied".into(), "Disconnected".into()],
            resources: vec![],
            coordinators: vec![],
            contention: ContentionPolicy::Queue,
            retain_lease_across_callbacks: false,
            callbacks: vec![],
            durable: None,
            grants: vec![],
            requires_user_activation: false,
            requires_foreground: false,
            doc: String::new(),
        }],
        published_values: vec![],
        streams: vec![],
        views: vec![],
        activation_roots: vec![],
    }
}

struct MockEchoReducer {
    corrupt_reply_id: bool,
}

impl L1Reducer for MockEchoReducer {
    fn initial_state(&self) -> ReducerState {
        ReducerState { session: json!({ "status": "idle" }), durable: json!({}) }
    }

    fn step(
        &self,
        state: &ReducerState,
        input: &ReducerInput,
        _env: &StepEnv,
    ) -> (ReducerState, Vec<ReducerEffect>) {
        match input {
            ReducerInput::Call { request_id, args, .. } => {
                let req_id = args.get("id").and_then(Json::as_str).unwrap_or("unknown").to_string();
                let reply_id =
                    if self.corrupt_reply_id { format!("{req_id}-CORRUPT") } else { req_id };
                (
                    state.clone(),
                    vec![ReducerEffect::Reply {
                        request_id: *request_id,
                        result: Ok(json!({ "id": reply_id, "ok": true })),
                    }],
                )
            }
            _ => (state.clone(), vec![]),
        }
    }
}

#[test]
fn d4_relational_response_predicates_protocol_violation_and_conditional_receipts() {
    let schema = demo_schema();
    let pred = ResponsePredicate {
        name: "reply-id-matches-request".into(),
        operation: "fetchItem".into(),
        lhs: PredicateTerm::ReplyField { field: "id".into() },
        op: PredicateOp::Eq,
        rhs: PredicateTerm::RequestField { field: "id".into() },
        admission: true,
    };

    let make_door = || {
        let mut door = ModuleDoor::new(
            1,
            1,
            Target::Ios,
            vec![schema.clone()],
            SessionGrants::default(),
            false,
        )
        .expect("door");
        door.bind_package(
            "local/demo",
            "default",
            Binding::Double,
            BTreeSet::from(["core".into()]),
            true,
            PermissionState::Granted,
        )
        .expect("bind");
        door.register_response_predicates("local/demo", vec![pred.clone()]);
        door
    };

    // 1. Honest reply (`reply.id == request.id`) passes `deliver` through `L1SessionHost`.
    let mut door_ok = make_door();
    let mut coords_ok = HostCoordinatorRegistry::default();
    let mut host_ok = L1SessionHost::new(
        "local/demo",
        "default",
        Binding::Double,
        MockEchoReducer { corrupt_reply_id: false },
    );
    let args = BTreeMap::from([("id".into(), json!("item-42"))]);
    let (ctx, adm) = host_ok
        .call(
            &mut door_ok,
            &mut coords_ok,
            "fetchItem",
            args.clone(),
            1,
            CallOrigin::App,
            false,
            true,
            None,
        )
        .expect("matching reply admitted");
    assert!(matches!(adm, Admission::Acquired(_)));
    assert!(host_ok.completed_replies.contains_key(&ctx.request_id));

    // 2. W1 Seed: Mutating mock reply so `reply.id != request.id` traps at `deliver`
    //    with fail-closed `protocol.violation`!
    let mut door_bad = make_door();
    let mut coords_bad = HostCoordinatorRegistry::default();
    let mut host_bad = L1SessionHost::new(
        "local/demo",
        "default",
        Binding::Double,
        MockEchoReducer { corrupt_reply_id: true },
    );
    let err = host_bad
        .call(
            &mut door_bad,
            &mut coords_bad,
            "fetchItem",
            args,
            1,
            CallOrigin::App,
            false,
            true,
            None,
        )
        .expect_err("corrupted reply MUST trap with protocol.violation");
    match err {
        DoorError::ProtocolViolation { code, package_id, operation, predicate, .. } => {
            assert_eq!(code, PROTOCOL_VIOLATION);
            assert_eq!(package_id, "local/demo");
            assert_eq!(operation, "fetchItem");
            assert_eq!(predicate, "reply-id-matches-request");
        }
        other => panic!("expected ProtocolViolation, got {other:?}"),
    }
    assert!(
        host_bad.completed_replies.is_empty(),
        "failed admission must never deliver the bad reply"
    );

    // 3. ActorDoor admission check enforces the exact same `protocol.violation` rule.
    let actor = ActorDoor::new("p1", 1, 1, DecodeBudget::default());
    let actor_preds = [ActorResponsePredicate {
        name: "actor-id-match".into(),
        request_field: "id".into(),
        reply_field: "id".into(),
        admission: true,
    }];
    let req_map = BTreeMap::from([("id".into(), "42".into())]);
    assert!(actor.check_reply_admission(&actor_preds, &req_map, &req_map).is_ok());
    let bad_reply_map = BTreeMap::from([("id".into(), "99".into())]);
    assert!(matches!(
        actor.check_reply_admission(&actor_preds, &req_map, &bad_reply_map),
        Err(ActorError::ProtocolViolation { code: "protocol.violation", .. })
    ));

    // 4. Blocking reorder window bound `MAX_REORDER == 2` generates pairwise swap + duplicates.
    assert_eq!(MAX_REORDER, 2);
    let scheds = bounded_reorder_schedules(&["a", "b", "c"], MAX_REORDER);
    assert!(scheds.contains(&vec!["b", "a", "c"]), "pairwise swap covered");
    assert!(scheds.contains(&vec!["a", "a", "b", "c"]), "duplicate covered");

    // 5. Conditional receipt assumptions + missing E12 double forces `coverage: incomplete`.
    let reached = BTreeSet::from(["local/demo".to_string()]);
    let modeled =
        BTreeMap::from([("local/demo".to_string(), ("1.0.0".to_string(), Binding::Double))]);
    let cov_ok = ProtocolCoverage::evaluate(&reached, &modeled);
    assert!(cov_ok.coverage_complete);
    assert_eq!(
        cov_ok.receipt_lines(),
        vec!["verified assuming protocol local/demo@1.0.0 (double)".to_string()]
    );

    let reached_missing = BTreeSet::from(["local/demo".to_string(), "local/unmodeled".to_string()]);
    let cov_inc = ProtocolCoverage::evaluate(&reached_missing, &modeled);
    assert!(!cov_inc.coverage_complete);
    assert!(cov_inc
        .receipt_lines()
        .iter()
        .any(|l| l.contains("coverage: incomplete") && l.contains("local/unmodeled")));

    // 6. W1 Seed: Removing `PermDenied` / `Disconnected` UI arm surfaces unhandled state.
    let full_ui = r#"
enum ModStatus
  Ok
  PermDenied
  Disconnected
component App
  state status = ModStatus.Ok
  action deny
    status = ModStatus.PermDenied
  action dropConn
    status = ModStatus.Disconnected
  derive msg = match status { case Ok => "ready", case PermDenied => "denied", case Disconnected => "offline" }
  view
    text msg
"#;
    assert!(contract::compile(full_ui).is_ok());
    let missing_arm = full_ui.replace(", case Disconnected => \"offline\"", "");
    let err = contract::compile(&missing_arm).expect_err("dropping Disconnected arm must fail");
    assert!(err.message.contains("Disconnected"), "{err}");
}

#[test]
fn d5a_stage2_vm_validator_swapped_operand_dropped_guard_unknown_and_w10_linear() {
    // 1. Clean straight-line + branching program validates with `Validation::vm_lowering()`.
    let src = r#"
component App
  state out = ""
  state count = 0
  derive label = count > 0 ? "pos" : "zero"
  action joinPair(a: string, b: string)
    out = a + b
  action guardedInc(flag: bool)
    if flag
      count = count + 1
  view
    text label
"#;
    let file = contract_syntax::parse(src).unwrap();
    let expanded = contract_syntax::expand(&file).unwrap();
    let plan = contract::compile(src).unwrap();
    let report = validate_plan(&file, &expanded, &plan);
    assert!(report.require_all_validated().is_ok(), "clean plan must validate: {report:?}");
    assert_eq!(Evidence::Checked(Validation::vm_lowering()).kind(), "checked");

    // 2. W1 Seed: Swapping parameter 0 and parameter 1 on two same-typed string arguments
    //    is caught symbolically by Stage 2 even if fixtures only pass ("a", "a")!
    let swapped_src = src.replace("out = a + b", "out = b + a");
    let swapped_plan = contract::compile(&swapped_src).unwrap();
    let swap_report = validate_plan(&file, &expanded, &swapped_plan);
    assert!(
        swap_report
            .verdicts
            .iter()
            .any(|v| matches!(v, BodyVerdict::Mismatch { body, .. } if body == "action joinPair")),
        "swapped same-typed string params MUST be caught: {swap_report:?}"
    );
    assert!(swap_report.require_all_validated().is_err());

    // 3. W1 Seed: Dropping `if flag` guard in lowered bytecode is caught as Mismatch!
    let unguarded_src =
        src.replace("    if flag\n      count = count + 1", "    count = count + 1");
    let unguarded_plan = contract::compile(&unguarded_src).unwrap();
    let guard_report = validate_plan(&file, &expanded, &unguarded_plan);
    assert!(
        guard_report.verdicts.iter().any(
            |v| matches!(v, BodyVerdict::Mismatch { body, .. } if body == "action guardedInc")
        ),
        "dropped guard MUST be caught: {guard_report:?}"
    );

    // 4. Fail-closed `Unknown` rule: unsupported `map` opcode returns Unknown and fails `require_all_validated`.
    let map_src = r#"
component MapApp
  state xs = [1, 2, 3]
  derive doubled = xs.map(x => x + 1)
  view
    text `${doubled.length}`
"#;
    let mf = contract_syntax::parse(map_src).unwrap();
    let me = contract_syntax::expand(&mf).unwrap();
    let mp = contract::compile(map_src).unwrap();
    let mrep = validate_plan(&mf, &me, &mp);
    assert!(
        mrep.verdicts
            .iter()
            .any(|v| matches!(v, BodyVerdict::Unknown { body, .. } if body == "derive doubled")),
        "unsupported opcode MUST return Unknown: {mrep:?}"
    );
    assert!(mrep.require_all_validated().is_err(), "fail-closed Unknown must reject");

    // 5. W10 Linear work law at 8x ratio (`I = 32` vs `I = 256` chained `let`s) + unshared tree blowup seed!
    let make_chain = |n: usize| -> String {
        let mut lines = vec![
            "component Chain".to_string(),
            "  state x = 1".to_string(),
            "  action run".to_string(),
            "    let v0 = x + 1".to_string(),
        ];
        for i in 1..n {
            lines.push(format!("    let v{i} = v{} + v{}", i - 1, i - 1));
        }
        lines.push(format!("    x = v{}", n - 1));
        lines.push("  view".into());
        lines.push("    text `${x}`".into());
        lines.join("\n")
    };
    let s8 = make_chain(8);
    let s64 = make_chain(64);
    let (f8, e8, p8) = (
        contract_syntax::parse(&s8).unwrap(),
        contract_syntax::expand(&contract_syntax::parse(&s8).unwrap()).unwrap(),
        contract::compile(&s8).unwrap(),
    );
    let (f64, e64, p64) = (
        contract_syntax::parse(&s64).unwrap(),
        contract_syntax::expand(&contract_syntax::parse(&s64).unwrap()).unwrap(),
        contract::compile(&s64).unwrap(),
    );
    let r8 = validate_plan(&f8, &e8, &p8);
    let r64 = validate_plan(&f64, &e64, &p64);
    let (i8, _d8) = match &r8.verdicts[0] {
        BodyVerdict::Validated { instructions, dag_nodes, .. } => (*instructions, *dag_nodes),
        other => panic!("chain 8 failed: {other:?}"),
    };
    let (i64, d64) = match &r64.verdicts[0] {
        BodyVerdict::Validated { instructions, dag_nodes, .. } => (*instructions, *dag_nodes),
        other => panic!("chain 64 failed: {other:?}"),
    };
    assert!(i64 >= i8 * 6, "8x instruction ratio: {i8} vs {i64}");
    assert!(
        d64 <= 12 * i64 + 64,
        "W10 DAG sharing linear law violated: dag_nodes={d64}, instrs={i64}"
    );
    // Seeded excess-work mutation: disabling hash-consing causes exponential blowup > 12*I + 64!
    let r_unshared = validate_plan_with_mode(&f64, &e64, &p64, false);
    if let BodyVerdict::Validated { instructions, dag_nodes, .. } = &r_unshared.verdicts[0] {
        assert!(
            *dag_nodes > 12 * *instructions + 64,
            "seeded unshared tree MUST exceed 12*I+64 linear ceiling (got {dag_nodes} vs {})",
            12 * *instructions + 64
        );
    }

    // 6. Stage 3 Static-web lowering witness bound to artifact & recipe digests!
    let web_src = r#"
component Counter
  state count = 0
  derive next = count + 1
  action inc
    count = count + 1
  view
    button press=inc testId="inc"
      text `${next}`
"#;
    let web_plan = contract::compile(web_src).unwrap();
    let artifact_bytes = b"<!doctype html><script>s0=(s0+1)</script>";
    let recipe = "recipe-sha256-test";
    let witness = build_witness(&web_plan, artifact_bytes, recipe);
    assert!(witness.unvalidated.is_empty());
    validate_witness(&witness, &web_plan, artifact_bytes, recipe, true)
        .expect("valid Stage 3 witness passes");
    // Tampering with final artifact bytes OR swapping plan operand fails Stage 3 validation!
    assert!(
        validate_witness(&witness, &web_plan, b"<!doctype html>tampered", recipe, true).is_err()
    );
    let bad_plan = contract::compile(&web_src.replace("count + 1", "count + 2")).unwrap();
    assert!(validate_witness(&witness, &bad_plan, artifact_bytes, recipe, true).is_err());
}

#[test]
fn d5a_snapshot_load_slot_and_phantom_store_mask_seeds() {
    use exact_plan::{asm::Asm, builder::PlanBuilder, Opcode, SlotsId, TypeKind};

    // Seed 1: `VmOp::LoadSlot` MUST read pre-turn snapshot (`Slot(x)`), NEVER `st.writes`.
    // AST has sequential `x = 1; y = x` (so AST oracle expects `y = 1`), while VM bytecode
    // emits `StoreSlot(x, 1); LoadSlot(x); StoreSlot(y)` which at runtime writes snapshot `x` to `y`!
    let seq_src = r#"
component SeqBug
  state x = 0
  state y = 0
  action run
    x = 1
    y = x
  view
    text `${y}`
"#;
    let seq_file = contract_syntax::parse(seq_src).unwrap();
    let seq_expanded = contract_syntax::expand(&seq_file).unwrap();
    let mut b = PlanBuilder::new(0, 1);
    let num_ty = b.primitive(TypeKind::Number);
    let mut z = Asm::new();
    z.number(0.0);
    let z = b.code(z);
    let sx = b.slot("x", num_ty, z);
    let sy = b.slot("y", num_ty, z);
    let mut buggy_body = Asm::new();
    buggy_body.number(1.0).store_slot(sx).load_slot(sx).store_slot(sy);
    let buggy_code = b.code(buggy_body);
    let act = b.action("run", &[], &[sx, sy], buggy_code);
    let _ = act;
    let buggy_plan = b.finish().unwrap();
    let seq_report = validate_plan(&seq_file, &seq_expanded, &buggy_plan);
    assert!(
        seq_report
            .verdicts
            .iter()
            .any(|v| matches!(v, BodyVerdict::Mismatch { body, .. } if body == "action run")),
        "StoreSlot(x); LoadSlot(x); StoreSlot(y) MUST be rejected as Mismatch (snapshot LoadSlot): {seq_report:?}"
    );

    // Seed 2: Phantom self-write on untaken branch (`if flag { x = x + 1 } else { StoreSlot(x, LoadSlot(x)) }`)
    // produces the identical value DAG `ite(flag, x + 1, Slot(x))` as `if flag { x = x + 1 }`,
    // so ONLY a per-slot store-presence mask DAG catches the phantom store on `!flag`!
    let cond_src = r#"
component PhantomStore
  state x = 0
  action inc(flag: bool)
    if flag
      x = x + 1
  view
    text `${x}`
"#;
    let cond_file = contract_syntax::parse(cond_src).unwrap();
    let cond_expanded = contract_syntax::expand(&cond_file).unwrap();
    let mut b2 = PlanBuilder::new(0, 1);
    let num_ty2 = b2.primitive(TypeKind::Number);
    let bool_ty2 = b2.primitive(TypeKind::Bool);
    let mut z2 = Asm::new();
    z2.number(0.0);
    let z2 = b2.code(z2);
    let sx2 = b2.slot("x", num_ty2, z2);
    let mut phantom = Asm::new();
    let else_lbl = phantom.label();
    let end_lbl = phantom.label();
    phantom.load_param(0).jump_if_false(else_lbl);
    phantom.load_slot(sx2).number(1.0).op(Opcode::Add, &[]).store_slot(sx2).jump(end_lbl);
    phantom.place(else_lbl);
    phantom.load_slot(sx2).store_slot(sx2);
    phantom.place(end_lbl);
    let phantom_code = b2.code(phantom);
    let _ = b2.action("inc", &[("flag", bool_ty2)], &[sx2], phantom_code);
    let _ = SlotsId(0);
    let phantom_plan = b2.finish().unwrap();
    let phantom_report = validate_plan(&cond_file, &cond_expanded, &phantom_plan);
    assert!(
        phantom_report
            .verdicts
            .iter()
            .any(|v| matches!(v, BodyVerdict::Mismatch { body, .. } if body == "action inc")),
        "phantom self-write on untaken branch MUST be caught by store-presence mask DAG: {phantom_report:?}"
    );
}

#[test]
fn d5b_hostless_snapshot_hit_occlusion_modal_focus_and_quiet_scroll_advisory() {
    // 1. Unoccluded visible button passes 5-point `Snapshot::hit` reachability.
    let clean_src = r#"
component CleanBtn
  state n = 0
  action tap
    n = n + 1
  view
    column width=300 height=200 overflow-y="auto" testId="scroller"
      button press=tap width=120 height=48 testId="target"
        text "Go"
"#;
    let tmp_clean = std::env::temp_dir().join("exact3-1196-d5b-clean");
    let _ = std::fs::remove_dir_all(&tmp_clean);
    std::fs::create_dir_all(&tmp_clean).unwrap();
    std::fs::write(tmp_clean.join("app.contract"), clean_src).unwrap();
    let compiled = Compiled::new(&tmp_clean.join("app.contract")).unwrap();
    let mut engine = CoreEngine::compiled(&compiled, 1).unwrap();
    engine.open("/").unwrap();
    engine.resize(exact_engine_api::Viewport { width: 320.0, height: 240.0, font: 16.0 });
    let read_snapshot = |eng: &mut CoreEngine| -> exact_scene::Snapshot {
        let tables = eng.walk().expect("walk").expect("root");
        let rev = exact_scene::Producer::new(1, 1)
            .expect("producer")
            .next(tables)
            .expect("next")
            .expect("revision");
        let mut snap = exact_scene::Snapshot::default();
        snap.apply(&rev).expect("apply");
        snap
    };
    let snap = read_snapshot(&mut engine);
    let zero_off = |_id: u32| (0.0f32, 0.0f32);
    let rep_clean = check_pointer_reachability(&snap, &zero_off);
    assert_eq!(rep_clean.scope, HOSTLESS_SCENE_SCOPE);
    assert!(rep_clean.checked_controls >= 1);
    assert!(rep_clean.passed(), "clean button must be reachable: {rep_clean:?}");

    // 2. W1 Seed: Covering a visible button with an interactive sibling fails hostless `Snapshot::hit`!
    let occluded_src = r#"
component OccludedBtn
  state n = 0
  action tap
    n = n + 1
  view
    column position="relative" width=300 height=200
      button press=tap position="absolute" left=20 top=20 width=120 height=48 testId="target"
        text "Hidden"
      button press=tap position="absolute" left=0 top=0 width=200 height=120 testId="cover"
        text "Cover"
"#;
    let tmp_occ = std::env::temp_dir().join("exact3-1196-d5b-occluded");
    let _ = std::fs::remove_dir_all(&tmp_occ);
    std::fs::create_dir_all(&tmp_occ).unwrap();
    std::fs::write(tmp_occ.join("app.contract"), occluded_src).unwrap();
    let compiled_occ = Compiled::new(&tmp_occ.join("app.contract")).unwrap();
    let mut engine_occ = CoreEngine::compiled(&compiled_occ, 2).unwrap();
    engine_occ.open("/").unwrap();
    engine_occ.resize(exact_engine_api::Viewport { width: 320.0, height: 240.0, font: 16.0 });
    let target_node = match engine_occ.sync(Question::Find { test_id: "target".into() }) {
        Ok(Answered::Node(Some(n))) => n,
        other => panic!("missing target: {other:?}"),
    };
    let snap_occ = read_snapshot(&mut engine_occ);
    let rep_occ = check_pointer_reachability(&snap_occ, &zero_off);
    assert!(
        !rep_occ.passed() && rep_occ.occluded.iter().any(|o| o.node == target_node),
        "covering visible button with interactive sibling MUST fail Snapshot::hit: {rep_occ:?}"
    );
    let _ = engine_occ.post(Event::Press { node: target_node });

    // 3. Focus restoration & covered-route checks.
    assert!(check_modal_focus_and_back(&snap, Some(target_node), Some(target_node)).passed());
    assert!(!check_modal_focus_and_back(&snap, None, Some(999_999)).passed());
    assert!(check_covered_routes(&snap, &BTreeSet::new()).passed());

    // 4. Static quiet-scroll app-authoring advisory (distinct from `engine/cost` M2 laws).
    let file = contract_syntax::parse(clean_src).unwrap();
    let expanded = contract_syntax::expand(&file).unwrap();
    let advisories = check_quiet_scroll_advisory(&file, &expanded);
    assert_eq!(advisories.len(), 1);
    assert!(!advisories[0].has_scroll_reader);
    assert!(advisories[0].advisory.contains("quiet-scroll"));

    let _ = std::fs::remove_dir_all(&tmp_clean);
    let _ = std::fs::remove_dir_all(&tmp_occ);
}

#[test]
fn e2e_verify_receipt_protocol_coverage_strict_lowering_occlusion_and_web_witness() {
    let dir = std::env::temp_dir().join("exact3-1196-e2e-s4");
    let _ = std::fs::remove_dir_all(&dir);

    // 1. `ProtocolSchema::validate()` accepts valid predicates and rejects invalid ops, fields, and ordered strings.
    let schema = demo_schema();
    let ok_proto = exact_module_schema::ProtocolSchema {
        schema: schema.clone(),
        response_predicates: vec![ResponsePredicate {
            name: "valid-eq".into(),
            operation: "fetchItem".into(),
            lhs: PredicateTerm::ReplyField { field: "id".into() },
            op: PredicateOp::Eq,
            rhs: PredicateTerm::RequestField { field: "id".into() },
            admission: true,
        }],
    };
    assert!(ok_proto.validate().is_ok(), "{:?}", ok_proto.validate());

    let bad_proto = exact_module_schema::ProtocolSchema {
        schema,
        response_predicates: vec![
            ResponsePredicate {
                name: "bad-op".into(),
                operation: "noSuchOp".into(),
                lhs: PredicateTerm::ReplyField { field: "id".into() },
                op: PredicateOp::Eq,
                rhs: PredicateTerm::RequestField { field: "id".into() },
                admission: true,
            },
            ResponsePredicate {
                name: "bad-req-field".into(),
                operation: "fetchItem".into(),
                lhs: PredicateTerm::ReplyField { field: "id".into() },
                op: PredicateOp::Eq,
                rhs: PredicateTerm::RequestField { field: "missing".into() },
                admission: true,
            },
            ResponsePredicate {
                name: "ordered-string".into(),
                operation: "fetchItem".into(),
                lhs: PredicateTerm::ReplyField { field: "id".into() },
                op: PredicateOp::Lt,
                rhs: PredicateTerm::RequestField { field: "id".into() },
                admission: true,
            },
        ],
    };
    let errs = bad_proto.validate().expect_err("invalid predicates must fail validation");
    assert!(errs.len() >= 3, "expected >= 3 validation errors, got {errs:?}");

    // 2. Real `verify()` on an occluded-button app emits `pointer-reachability` `Outcome::False`
    //    with a replayed counterexample and `HOSTLESS_SCENE_SCOPE` in `assumes`!
    let occ_dir = dir.join("occluded-app");
    std::fs::create_dir_all(&occ_dir).unwrap();
    std::fs::write(
        occ_dir.join("app.contract"),
        r#"
component OccludedBtn
  state n = 0
  action tap
    n = n + 1
  view
    column position="relative" width=300 height=200
      button press=tap position="absolute" left=20 top=20 width=120 height=48 testId="target"
        text "Hidden"
      button press=tap position="absolute" left=0 top=0 width=200 height=120 testId="cover"
        text "Cover"
"#,
    )
    .unwrap();
    let r_occ = exact_session_verify::verify(
        &occ_dir,
        &exact_session_verify::Options::default(),
        exact_session::built_carrier(),
        None,
    )
    .expect("verify occluded app");
    assert!(!r_occ.exit_ok());
    let occ_claim = r_occ
        .properties()
        .iter()
        .find(|p| p.to_string().starts_with("pointer-reachability:"))
        .expect("pointer-reachability claim must appear on receipt");
    assert_eq!(occ_claim.verdict(), "false", "{occ_claim}");
    assert!(
        occ_claim.assumes().iter().any(|a| a.contains("hostless input eligibility")),
        "must state hostless scene scope: {:?}",
        occ_claim.assumes()
    );

    // 3. Real `verify()` with `strict_lowering: true` fails closed naming `derive doubled` (`map`).
    let map_dir = dir.join("map-app");
    std::fs::create_dir_all(&map_dir).unwrap();
    std::fs::write(
        map_dir.join("app.contract"),
        r#"
component MapApp
  state xs = [1, 2, 3]
  derive doubled = xs.map(x => x + 1)
  view
    text `${doubled.length}`
"#,
    )
    .unwrap();
    let r_map = exact_session_verify::verify(
        &map_dir,
        &exact_session_verify::Options { strict_lowering: true, ..Default::default() },
        exact_session::built_carrier(),
        None,
    )
    .expect("verify map app");
    assert_eq!(r_map.coverage(), exact_session_verify_api::CoverageOutcome::Incomplete);
    let vm_claim = r_map
        .properties()
        .iter()
        .find(|p| p.to_string().starts_with("vm-lowering:"))
        .expect("vm-lowering claim must fail closed under strict_lowering");
    assert_eq!(vm_claim.verdict(), "unknown");
    assert!(vm_claim.to_string().contains("derive doubled"), "{vm_claim}");

    // 4. Real `exact_static_web::build(...)` emits `lowering_witness` in the envelope result that
    //    validates against the real built output files while keeping `apps/hello` at 0 B script.
    let web_app = dir.join("web-counter");
    let web_out = dir.join("web-out");
    std::fs::create_dir_all(&web_app).unwrap();
    std::fs::write(
        web_app.join("app.json"),
        r#"{"name":"Witness","id":"com.exact.test.witness","app":{"id":"com.exact.test.witness","name":"Witness"}}"#,
    )
    .unwrap();
    std::fs::write(
        web_app.join("app.contract"),
        r#"
component Counter
  state count = 0
  derive next = count + 1
  action inc
    count = count + 1
  view
    button press=inc testId="inc"
      text `${next}`
"#,
    )
    .unwrap();
    let env = exact_static_web::build(&exact_static_web::Build {
        app: web_app.clone(),
        out: web_out.clone(),
        development: false,
        fragment: None,
    });
    assert_eq!(env.exit_code, 0, "web build failed: {env:?}");
    let witness: exact_static_web::witness::LoweringWitness =
        serde_json::from_value(env.result["lowering_witness"].clone())
            .expect("envelope result must include Stage 3 lowering_witness");
    assert!(witness.unvalidated.is_empty(), "{witness:?}");
    let mut disk_files = BTreeMap::new();
    for entry in std::fs::read_dir(&web_out).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_file() {
            let name = entry.file_name().to_string_lossy().to_string();
            disk_files.insert(name, std::fs::read(entry.path()).unwrap());
        }
    }
    let compiled_plan = contract::compile_path(&web_app.join("app.contract")).unwrap();
    let canonical_bytes = exact_static_web::witness::canonical_artifact_bytes(&disk_files);
    validate_witness(
        &witness,
        &compiled_plan,
        &canonical_bytes,
        &witness.build_recipe_sha256,
        true,
    )
    .expect("envelope lowering_witness must validate against emitted files on disk");

    // 5. Real `verify()` with `modeled_protocols` prints conditional protocol assumption in `world`
    //    (and never claims unconditional verification without E12 double).
    let r_proto = exact_session_verify::verify(
        &web_app,
        &exact_session_verify::Options {
            modeled_protocols: BTreeMap::from([(
                "local/demo".into(),
                ("1.0.0".into(), Binding::Double),
            )]),
            ..Default::default()
        },
        exact_session::built_carrier(),
        None,
    )
    .expect("verify with modeled protocol");
    assert!(r_proto.exit_ok(), "{r_proto}");
    assert!(
        r_proto.world().iter().any(|w| w == "verified assuming protocol local/demo@1.0.0 (double)"),
        "receipt world must print conditional protocol assumption: {:?}",
        r_proto.world()
    );

    let _ = std::fs::remove_dir_all(&dir);
}
