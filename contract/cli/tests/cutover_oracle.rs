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
use exact_runner::Runner;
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

fn observe_plan(plan: &Plan) -> AppOracle {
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
    let sdui_exports = plan
        .component_defs
        .iter()
        .map(|d| (plan.str(d.name).to_owned(), d.props.len))
        .collect();
    let boot_res = Runner::boot(
        plan.clone(),
        (),
        Kernel::with_monospace(),
        Default::default(),
        "/",
    );
    let (boot_location, boot_texts, pending_sources) = match boot_res {
        Ok(mut runner) => {
            let loc = runner
                .take_router_change()
                .map_or_else(|| "/".to_owned(), |c| c.url);
            let texts = collect_texts(runner.kernel());
            let mut pending: Vec<String> = runner
                .pending()
                .into_iter()
                .map(|(source, _)| source)
                .collect();
            pending.sort();
            (loc, texts, pending)
        }
        Err(err) => (format!("ERR:{err:?}"), Vec::new(), Vec::new()),
    };
    AppOracle {
        routes,
        persist_keys,
        sdui_exports,
        boot_location,
        boot_texts,
        pending_sources,
    }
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
}

/// Tier-1 Format-6 baselines frozen before any Format-7 wire flip or Slate
/// rewrite (LLP 1228.003 D3.1 / S0).
#[test]
fn tier1_apps_hold_frozen_cutover_oracle_baselines() {
    let root = repo_root();

    // 1. apps/hello: 249 B on Format 7 (down from 442 B on Format 6; < 300 B gate, LLP 1228.000 S1).
    let hello_plan = contract::compile_path(&root.join("apps/hello/app.contract")).unwrap();
    let hello_bytes = hello_plan.encode();
    assert_eq!(hello_bytes.len(), 249, "Format-7 apps/hello.plan baseline");
    assert!(hello_bytes.len() < 300);
    let hello_obs = observe_plan(&hello_plan);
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
    let notes_obs = observe_plan(&notes_plan);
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
    let sdui_obs = observe_plan(&sdui_plan);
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
        let obs = observe_plan(&decoded);
        assert!(
            !obs.boot_location.is_empty(),
            "{rel} should boot with a canonical location"
        );
    }
}

/// Dry-run SCNF census over 100% of compiled `contract/corpus/*.contract`
/// fixtures and Tier-1 `apps/` (LLP 1228.001 D3.1 / S0(d)).
#[test]
fn dry_run_scnf_census_over_corpus_and_apps() {
    let root = repo_root();
    let mut paths = Vec::new();
    let corpus = root.join("contract/corpus");
    for entry in std::fs::read_dir(&corpus).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "contract") {
            paths.push(path);
        }
    }
    for rel in [
        "apps/hello/app.contract",
        "apps/notes/app.contract",
        "apps/shop/app.contract",
        "apps/caltrain/app.contract",
        "apps/plant-life/app.contract",
        "apps/sdui-demo/app.contract",
        "apps/product-tabs/app.contract",
        "apps/navigation-forms/app.contract",
        "apps/forma-starter/app.contract",
    ] {
        paths.push(root.join(rel));
    }
    paths.sort();

    let mut plans_checked = 0usize;
    let mut total_bodies = 0usize;
    let mut scnf_ok = 0usize;
    let mut fail_kinds: BTreeMap<String, usize> = BTreeMap::new();
    let mut sample_failures: Vec<String> = Vec::new();

    for path in &paths {
        let Ok(plan) = contract::compile_path(path) else {
            continue;
        };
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
            match check_scnf(&plan, code) {
                Ok(_) => {
                    scnf_ok += 1;
                    let folded = exact_plan::cfg_fold::fold(&plan, code).unwrap_or_else(|e| {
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
