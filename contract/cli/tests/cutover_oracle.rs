//! Format-6 behavioral cutover oracle & dry-run SCNF corpus census
//! (LLP 1228.001 S0(d), LLP 1228.003 D3.1 / S0(a)).
//!
//! Freezes exact Format-6 baselines (plan invariants, routes, `persist` keys,
//! exported SDUI components, booted/stepped scene snapshots, and initial
//! requests) across tracked apps BEFORE any Format-7 wire flip or Slate
//! rewrite, and inventories every bytecode body across `contract/corpus/` and
//! Tier-1 `apps/` against prefix-preserving SCNF.

use exact_kernel::{Kernel, PropId};
use exact_plan::{
    scnf::{check_scnf, ScnfError},
    Code, Plan, Value, VerifiedPlan, VerifyMode,
};
use exact_runner::{Answer, DataError, DataSource, Request, Runner, Store};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root")
}

/// Observable behavioral snapshot of a compiled app Plan used by both Tier-A
/// structural format flips and Tier-B Slate rewrites (LLP 1228.003 D3).
#[derive(Debug, Clone, PartialEq, Eq)]
struct AppOracle {
    routes: Vec<(String, String, bool, bool)>,
    persist_keys: Vec<String>,
    sdui_exports: Vec<(String, u32)>,
    boot_location: String,
    boot_texts: Vec<String>,
    pending_sources: Vec<String>,
}

fn collect_texts(kernel: &Kernel) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack: Vec<_> = kernel.roots().iter().copied().rev().collect();
    while let Some(id) = stack.pop() {
        let Some(node) = kernel.node(id) else {
            continue;
        };
        if let Some(t) = node.props.str(PropId::Text) {
            if !t.is_empty() {
                out.push(t.to_owned());
            }
        }
        for &child in node.children().iter().rev() {
            stack.push(child);
        }
    }
    out
}

/// Hostless oracle source that accepts any declared data-module query as a pending
/// async request so apps with TypeScript/Rust data modules (e.g. `apps/caltrain`)
/// boot cleanly and record their exact pending sources while real boot traps still
/// fail loudly (`LLP 1229.004` D3.2).
struct OracleSource;

impl DataSource for OracleSource {
    fn query(&mut self, source: &str, _: &[Value]) -> Result<Value, DataError> {
        Err(DataError::UnknownSource(source.into()))
    }

    fn answer(
        &mut self,
        _store: &mut Store,
        source: &str,
        _args: &[Value],
    ) -> Result<Answer, DataError> {
        Ok(Answer::Later(Request::get(&format!("oracle://{source}"))))
    }
}

fn observe_plan(plan: &Plan) -> Result<AppOracle, String> {
    let routes = plan
        .routes
        .iter()
        .map(|r| {
            (
                plan.str(r.name).to_owned(),
                plan.str(r.pattern).to_owned(),
                r.tab,
                r.notfound,
            )
        })
        .collect();
    let persist_keys = plan
        .slots
        .iter()
        .filter(|s| s.persist)
        .map(|s| plan.str(s.name).to_owned())
        .collect();
    let mut sdui_exports: Vec<(String, u32)> = plan
        .component_defs
        .iter()
        .map(|d| (plan.str(d.name).to_owned(), d.props.len))
        .collect();
    for exp in &plan.sdui_exports {
        sdui_exports.push((plan.str(exp.name).to_owned(), exp.prop_names.len));
    }
    let mut runner = Runner::boot(
        plan.clone(),
        OracleSource,
        Kernel::with_monospace(),
        Default::default(),
        "/",
    )
    .map_err(|err| format!("boot failed: {err:?}"))?;
    let boot_location = runner
        .take_router_change()
        .map_or_else(|| "/".to_owned(), |c| c.url);
    let boot_texts = collect_texts(runner.kernel());
    let mut pending_sources: Vec<String> = runner
        .pending()
        .into_iter()
        .map(|(source, _)| source)
        .collect();
    pending_sources.sort();
    Ok(AppOracle {
        routes,
        persist_keys,
        sdui_exports,
        boot_location,
        boot_texts,
        pending_sources,
    })
}

fn assert_oracle_matches(
    app: &str,
    expected: &AppOracle,
    actual: &AppOracle,
) -> Result<(), String> {
    if expected.routes != actual.routes {
        return Err(format!(
            "{app}: route drift: expected {:?}, got {:?}",
            expected.routes, actual.routes
        ));
    }
    if expected.persist_keys != actual.persist_keys {
        return Err(format!(
            "{app}: persist key drift: expected {:?}, got {:?}",
            expected.persist_keys, actual.persist_keys
        ));
    }
    if expected.sdui_exports != actual.sdui_exports {
        return Err(format!(
            "{app}: SDUI export drift: expected {:?}, got {:?}",
            expected.sdui_exports, actual.sdui_exports
        ));
    }
    if expected.boot_location != actual.boot_location {
        return Err(format!(
            "{app}: boot location drift: expected {:?}, got {:?}",
            expected.boot_location, actual.boot_location
        ));
    }
    if expected.boot_texts != actual.boot_texts {
        return Err(format!(
            "{app}: boot scene text drift: expected {:?}, got {:?}",
            expected.boot_texts, actual.boot_texts
        ));
    }
    if expected.pending_sources != actual.pending_sources {
        return Err(format!(
            "{app}: pending request drift: expected {:?}, got {:?}",
            expected.pending_sources, actual.pending_sources
        ));
    }
    Ok(())
}

/// W1 seeded failure check (LLP 1228.003 S0(a)): mutating a published route
/// URL, `persist` key, SDUI component prop signature, or rendered scene text
/// MUST fail `assert_oracle_matches`.
#[test]
fn cutover_oracle_catches_seeded_route_persist_sdui_and_scene_drift() {
    let baseline = AppOracle {
        routes: vec![("home".into(), "/".into(), false, false)],
        persist_keys: vec!["draft".into()],
        sdui_exports: vec![("Card".into(), 2)],
        boot_location: "/".into(),
        boot_texts: vec!["Hello world".into()],
        pending_sources: vec!["allNotes".into()],
    };
    assert!(assert_oracle_matches("seed", &baseline, &baseline).is_ok());

    let mut bad_route = baseline.clone();
    bad_route.routes[0].1 = "/home".into();
    assert!(assert_oracle_matches("seed", &baseline, &bad_route)
        .unwrap_err()
        .contains("route drift"));

    let mut bad_persist = baseline.clone();
    bad_persist.persist_keys[0] = "draft_v2".into();
    assert!(assert_oracle_matches("seed", &baseline, &bad_persist)
        .unwrap_err()
        .contains("persist key drift"));

    let mut bad_sdui = baseline.clone();
    bad_sdui.sdui_exports[0].1 = 3;
    assert!(assert_oracle_matches("seed", &baseline, &bad_sdui)
        .unwrap_err()
        .contains("SDUI export drift"));

    let mut bad_scene = baseline.clone();
    bad_scene.boot_texts[0] = "Goodbye".into();
    assert!(assert_oracle_matches("seed", &baseline, &bad_scene)
        .unwrap_err()
        .contains("boot scene text drift"));

    let mut bad_req = baseline.clone();
    bad_req.pending_sources.clear();
    assert!(assert_oracle_matches("seed", &baseline, &bad_req)
        .unwrap_err()
        .contains("pending request drift"));

    // Real source-mutation W1 seeds (LLP 1229.004 D3.2): mutate Contract source before compilation.
    let hello_base = observe_plan(
        &contract::compile("component Hello\n  view\n    text \"Hello world\"\n").unwrap(),
    )
    .expect("clean hello boots");
    let hello_mut = observe_plan(
        &contract::compile("component Hello\n  view\n    text \"Goodbye world\"\n").unwrap(),
    )
    .expect("mutated hello boots");
    assert!(
        assert_oracle_matches("hello-source-seed", &hello_base, &hello_mut)
            .unwrap_err()
            .contains("boot scene text drift")
    );

    // Boot-trap W1 seed: a valid plan whose slot initializer traps at boot (AbortTurn / malformed op)
    // MUST return Err from observe_plan rather than encoding "ERR:..." into boot_location.
    let mut bad_boot =
        contract::compile("component Hello\n  state x = 1\n  view\n    text \"Hello world\"\n")
            .unwrap();
    let mut trap_code = exact_plan::asm::Asm::new();
    trap_code.abort_turn();
    let trap_bytes = trap_code.finish();
    let offset = bad_boot.code.len() as u32;
    bad_boot.code.to_mut().extend_from_slice(&trap_bytes);
    bad_boot.slots[0].init = Code {
        offset,
        len: trap_bytes.len() as u32,
    };
    assert!(
        observe_plan(&bad_boot).is_err(),
        "boot failure must return Err instead of encoding ERR:... into boot_location"
    );
}

/// Tier-1 Format-6 baselines frozen before any Format-7 wire flip or Slate
/// rewrite (LLP 1228.003 D3.1 / S0).
#[test]
fn tier1_apps_hold_frozen_cutover_oracle_baselines() {
    let root = repo_root();

    // 1. apps/hello: 250 B on Format 7 (down from 442 B on Format 6; < 300 B gate, LLP 1228.000 S1).
    let hello_plan = contract::compile_path(&root.join("apps/hello/app.contract")).unwrap();
    let hello_bytes = hello_plan.encode();
    assert_eq!(hello_bytes.len(), 250, "Format-7 apps/hello.plan baseline");
    assert!(hello_bytes.len() < 300);
    let hello_obs = observe_plan(&hello_plan).expect("hello must boot cleanly");
    assert_oracle_matches(
        "hello",
        &AppOracle {
            routes: vec![],
            persist_keys: vec![],
            sdui_exports: vec![],
            boot_location: "/".into(),
            boot_texts: vec!["Hello world".into()],
            pending_sources: vec![],
        },
        &hello_obs,
    )
    .unwrap();

    // 2. apps/notes: routes, requests, and multi-turn navigation + edit trace.
    let notes_plan = contract::compile_path(&root.join("apps/notes/app.contract")).unwrap();
    let notes_obs = observe_plan(&notes_plan).expect("notes must boot cleanly");
    assert_oracle_matches(
        "notes",
        &AppOracle {
            routes: vec![
                ("notes".into(), "/".into(), false, false),
                ("note".into(), "/notes/:id".into(), false, false),
                ("notfound".into(), String::new(), false, true),
            ],
            persist_keys: vec![],
            sdui_exports: vec![],
            boot_location: "/".into(),
            boot_texts: vec![],
            pending_sources: vec!["list".into()],
        },
        &notes_obs,
    )
    .unwrap();
    let mut notes_runner = Runner::boot(
        notes_plan,
        (),
        Kernel::with_monospace(),
        Default::default(),
        "/",
    )
    .unwrap();
    notes_runner.take_router_change();
    notes_runner.act("open", vec![Value::Number(7.0)]).unwrap();
    assert_eq!(notes_runner.take_router_change().unwrap().url, "/notes/7");
    notes_runner.act("home", vec![]).unwrap();
    assert_eq!(notes_runner.take_router_change().unwrap().url, "/");

    // 3. apps/sdui-demo: routes + initial rendered feed shell + remote source.
    let sdui_plan = contract::compile_path(&root.join("apps/sdui-demo/app.contract")).unwrap();
    let sdui_obs = observe_plan(&sdui_plan).expect("sdui-demo must boot cleanly");
    assert_eq!(
        sdui_obs.routes,
        vec![
            ("home".into(), "/".into(), false, false),
            ("section".into(), "/section/:section".into(), false, false),
            ("widgets".into(), "/widgets".into(), false, false),
            ("artifacts".into(), "/artifacts".into(), false, false),
            ("notfound".into(), String::new(), false, true),
        ]
    );
    assert!(sdui_obs
        .boot_texts
        .iter()
        .any(|t| t == "Exact SDUI Showcase"));
    assert_eq!(sdui_obs.pending_sources, vec!["feed"]);

    // 4. Additional Tier-1 apps compile cleanly and boot without traps.
    for rel in [
        "apps/shop/app.contract",
        "apps/caltrain/app.contract",
        "apps/plant-life/app.contract",
        "apps/product-tabs/app.contract",
        "apps/navigation-forms/app.contract",
        "apps/forma-starter/app.contract",
    ] {
        let plan = contract::compile_path(&root.join(rel))
            .unwrap_or_else(|e| panic!("compile {rel}: {e:?}"));
        let decoded = Plan::decode(&plan.encode())
            .unwrap_or_else(|e| panic!("round-trip decode {rel}: {e:?}"));
        let obs = observe_plan(&decoded)
            .unwrap_or_else(|err| panic!("{rel} failed to boot cleanly: {err}"));
        assert!(
            !obs.boot_location.is_empty() && !obs.boot_location.starts_with("ERR:"),
            "{rel} should boot with a canonical location, got {:?}",
            obs.boot_location
        );
    }
}

/// Dry-run SCNF census over 100% of compiled `contract/corpus/*.contract`
/// fixtures and Tier-1 `apps/` (LLP 1228.001 D3.1 / S0(d)).
#[test]
fn dry_run_scnf_census_over_corpus_and_apps() {
    let root = repo_root();
    let mut corpus_paths = Vec::new();
    let corpus = root.join("contract/corpus");
    for entry in std::fs::read_dir(&corpus).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "contract") {
            corpus_paths.push(path);
        }
    }
    corpus_paths.sort();

    let tier1_apps: Vec<PathBuf> = [
        "apps/hello/app.contract",
        "apps/notes/app.contract",
        "apps/shop/app.contract",
        "apps/caltrain/app.contract",
        "apps/plant-life/app.contract",
        "apps/sdui-demo/app.contract",
        "apps/product-tabs/app.contract",
        "apps/navigation-forms/app.contract",
        "apps/forma-starter/app.contract",
    ]
    .into_iter()
    .map(|rel| root.join(rel))
    .collect();

    let mut plans_checked = 0usize;
    let mut total_bodies = 0usize;
    let mut scnf_ok = 0usize;
    let mut fail_kinds: BTreeMap<String, usize> = BTreeMap::new();
    let mut sample_failures: Vec<String> = Vec::new();

    let mut compiled: Vec<(PathBuf, Plan)> = Vec::new();
    // Tier-1 apps MUST NOT fail to compile (LLP 1229.004 D3.2).
    for path in &tier1_apps {
        let plan = contract::compile_path(path)
            .unwrap_or_else(|e| panic!("Tier-1 app {} failed to compile: {e:?}", path.display()));
        compiled.push((path.clone(), plan));
    }
    for path in &corpus_paths {
        if let Ok(plan) = contract::compile_path(path) {
            compiled.push((path.clone(), plan));
        }
    }

    for (path, plan) in &compiled {
        plans_checked += 1;
        let name = path.strip_prefix(&root).unwrap_or(path).display();
        VerifiedPlan::verify(plan.clone(), VerifyMode::LegacyScnfExempt)
            .unwrap_or_else(|err| panic!("{name}: plan::verify failed: {err:?}"));
        let mut seen = std::collections::BTreeSet::<(u32, u32)>::new();
        plan.each_code(&mut |code: Code| {
            if code.len == 0 || !seen.insert((code.offset, code.len)) {
                return;
            }
            total_bodies += 1;
            match check_scnf(plan, code) {
                Ok(_) => {
                    scnf_ok += 1;
                    let folded = exact_plan::cfg_fold::fold(plan, code).unwrap_or_else(|e| {
                        panic!(
                            "{name} [{}:{}]: cfg_fold failed on SCNF-valid body: {e:?}",
                            code.offset, code.len
                        )
                    });
                    let roundtrip = exact_plan::cfg_fold::emit(&folded);
                    assert_eq!(
                        roundtrip.as_slice(),
                        plan.code(code),
                        "{name} [{}:{}]: emit(cfg_fold(code)) != code",
                        code.offset,
                        code.len
                    );
                }
                Err(err) => {
                    let kind = match &err {
                        ScnfError::Empty => "Empty",
                        ScnfError::MalformedBytecode { .. } => "MalformedBytecode",
                        ScnfError::MissingReturn => "MissingReturn",
                        ScnfError::UnexpectedJump { .. } => "UnexpectedJump",
                        ScnfError::VacuousJump { .. } => "VacuousJump",
                        ScnfError::BackwardOrCrossJump { .. } => "BackwardOrCrossJump",
                        ScnfError::StackUnderflow { .. } => "StackUnderflow",
                        ScnfError::StackPrefixViolation { .. } => "StackPrefixViolation",
                        ScnfError::LocalUnderflow { .. } => "LocalUnderflow",
                        ScnfError::LocalPrefixViolation { .. } => "LocalPrefixViolation",
                        ScnfError::StatementBranchNonZeroEntry { .. } => {
                            "StatementBranchNonZeroEntry"
                        }
                        ScnfError::ArmStackMismatch { .. } => "ArmStackMismatch",
                        ScnfError::ArmLocalMismatch { .. } => "ArmLocalMismatch",
                        ScnfError::InvalidIfSome { .. } => "InvalidIfSome",
                        ScnfError::CallbackInvalidExit { .. } => "CallbackInvalidExit",
                        ScnfError::UnreachableTail { .. } => "UnreachableTail",
                        ScnfError::InvalidResultHeight { .. } => "InvalidResultHeight",
                        ScnfError::CfgTooDeep { .. } => "CfgTooDeep",
                    };
                    *fail_kinds.entry(kind.into()).or_default() += 1;
                    if sample_failures.len() < 20 {
                        let name = path.strip_prefix(&root).unwrap_or(path).display();
                        sample_failures
                            .push(format!("{name} [{}:{}]: {err:?}", code.offset, code.len));
                    }
                }
            }
        });
    }

    assert!(
        plans_checked >= 50,
        "expected >= 50 compiled plans, got {plans_checked}"
    );
    assert!(total_bodies > 0, "expected non-empty bytecode census");
    for (kind, count) in &fail_kinds {
        assert!(
            matches!(kind.as_str(), "LocalPrefixViolation" | "VacuousJump"),
            "unexpected non-SCNF legacy category {kind} ({count}): {sample_failures:?}"
        );
    }
    eprintln!(
        "SCNF census: {plans_checked} plans, {total_bodies} unique bodies, {scnf_ok} SCNF-valid, {} non-SCNF: {fail_kinds:?}",
        total_bodies - scnf_ok
    );
    for sample in &sample_failures {
        eprintln!("  non-SCNF sample: {sample}");
    }
}
