//! Zero-compiler runtime benchmark & RNTester 10-screen walkthrough.
//! Runs identically on macOS and ARM64 iOS devices over precompiled `.ibc` and `.plan` artifacts.

use crate::compiler::CompiledReactApp;
use crate::contract_bench::{run_contract_list_plan, ContractBenchResult};
use crate::engine::ReactEngine;
use exact_engine_api::{
    Acknowledgement, Answered, Engine, Event, Question, Verdict, DEFAULT_VIEWPORT,
};
use exact_scene::Snapshot;
use serde::Serialize;
use std::time::Instant;

fn find(engine: &mut ReactEngine, test_id: &str) -> Result<u32, String> {
    match engine.sync(Question::Find {
        test_id: test_id.to_string(),
    }) {
        Ok(Answered::Node(Some(id))) => Ok(id),
        other => Err(format!("testId={test_id:?} not found: {other:?}")),
    }
}

fn text_of(engine: &mut ReactEngine, test_id: &str) -> Result<String, String> {
    let id = find(engine, test_id)?;
    match engine.sync(Question::Text { node: id }) {
        Ok(Answered::Texts(v)) => Ok(v.join(" ")),
        other => Err(format!("text({test_id}) failed: {other:?}")),
    }
}

fn flush_ack(
    engine: &mut ReactEngine,
    snap: &mut Snapshot,
) -> Result<Option<exact_scene::Revision>, String> {
    let Some(rev) = engine.take_revision()? else {
        return Ok(None);
    };
    snap.apply(&rev)?;
    let ack = Acknowledgement {
        session: rev.header.session,
        generation: rev.header.generation,
        revision: rev.header.revision,
    };
    let v = engine.acknowledge(ack);
    if v != Verdict::Accepted {
        return Err(format!("acknowledge failed: {v:?}"));
    }
    Ok(Some(rev))
}

#[derive(Clone, Debug, Serialize)]
pub struct RnTesterWalkthrough {
    pub react_version: String,
    pub ibc_bytes: usize,
    pub boot_ms: f64,
    pub examples_verified: usize,
    pub mean_nav_us: f64,
    pub mean_interact_us: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct ListSuiteRow {
    pub engine: String,
    pub rows: usize,
    pub artifact_bytes: usize,
    pub mount_ms: f64,
    pub total_median_us: f64,
    pub total_p95_us: f64,
    pub js_median_us: f64,
    pub rust_median_us: f64,
    pub minor_gcs: u64,
    pub major_gcs: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct FullDeviceReport {
    pub rntester: RnTesterWalkthrough,
    pub rows_100: Vec<ListSuiteRow>,
    pub rows_500: Vec<ListSuiteRow>,
}

/// Boots RNTester from precompiled `.ibc` and interactively exercises all 10 example screens.
pub fn run_rntester_walkthrough(rn_tester_ibc: &[u8]) -> Result<RnTesterWalkthrough, String> {
    let compiled = CompiledReactApp::from_precompiled("rn_tester.ibc", rn_tester_ibc);
    let t_boot = Instant::now();
    let mut engine = ReactEngine::from_compiled(&compiled, 1, DEFAULT_VIEWPORT)?;
    let react_version = engine
        .react_version()
        .unwrap_or_else(|| "unknown".to_string());
    engine.open("/").map_err(|e| format!("{e:?}"))?;
    let mut snap = Snapshot::default();
    let rev1 = flush_ack(&mut engine, &mut snap)?.ok_or("expected RNTester rev 1")?;
    let boot_ms = t_boot.elapsed().as_secs_f64() * 1000.0;
    if rev1.header.whole != 1 {
        return Err("expected whole rev 1".into());
    }

    let mut nav_us = Vec::new();
    let mut interact_us = Vec::new();

    let press = |eng: &mut ReactEngine, sn: &mut Snapshot, tid: &str| -> Result<f64, String> {
        let id = find(eng, tid)?;
        let t = Instant::now();
        eng.post(Event::Press { node: id });
        eng.run();
        let _ = flush_ack(eng, sn)?;
        Ok(t.elapsed().as_secs_f64() * 1e6)
    };

    // Component examples (7)
    let component_steps: &[(&str, &str)] = &[
        ("open-example-view", "ex-view-toggle-dir"),
        ("open-example-text", "ex-text-inc"),
        ("open-example-textinput", "ex-input-clear"),
        ("open-example-pressable", "ex-pressable-btn"),
        ("open-example-switch", "ex-switch-wifi"),
        ("open-example-flatlist", "ex-flat-like-3"),
        ("open-example-sectionlist", "ex-sectionlist"),
    ];

    let mut verified = 0usize;
    for &(open_id, action_id) in component_steps {
        nav_us.push(press(&mut engine, &mut snap, open_id)?);
        if action_id != "ex-sectionlist" {
            interact_us.push(press(&mut engine, &mut snap, action_id)?);
        } else {
            let _ = find(&mut engine, action_id)?;
        }
        // Verify real painted scene on every screen
        if snap.paint_order().is_empty() {
            return Err(format!("empty paint order on {open_id}"));
        }
        nav_us.push(press(&mut engine, &mut snap, "rntester-back")?);
        verified += 1;
    }

    // Switch to APIs tab and exercise all 3 API examples
    nav_us.push(press(&mut engine, &mut snap, "tab-apis")?);
    let api_steps: &[(&str, &str)] = &[
        ("open-example-modal", "ex-modal-open"),
        ("open-example-animated", "ex-animated-step"),
        ("open-example-appearance", "ex-appearance-toggle"),
    ];
    for &(open_id, action_id) in api_steps {
        nav_us.push(press(&mut engine, &mut snap, open_id)?);
        interact_us.push(press(&mut engine, &mut snap, action_id)?);
        if open_id == "open-example-modal" {
            let _ = find(&mut engine, "ex-modal-dialog")?;
            interact_us.push(press(&mut engine, &mut snap, "ex-modal-close")?);
        } else if open_id == "open-example-animated" {
            let pct = text_of(&mut engine, "ex-animated-pct")?;
            if !pct.contains("50%") {
                return Err(format!("Animated example expected 50%, got {pct:?}"));
            }
        } else if open_id == "open-example-appearance" {
            let info = text_of(&mut engine, "ex-appearance-info")?;
            if !info.contains("dark") {
                return Err(format!("Appearance example expected dark, got {info:?}"));
            }
            // Restore light theme
            let _ = press(&mut engine, &mut snap, "ex-appearance-toggle")?;
        }
        if snap.paint_order().is_empty() {
            return Err(format!("empty paint order on {open_id}"));
        }
        nav_us.push(press(&mut engine, &mut snap, "rntester-back")?);
        verified += 1;
    }

    let mean_nav_us = nav_us.iter().sum::<f64>() / nav_us.len().max(1) as f64;
    let mean_interact_us = interact_us.iter().sum::<f64>() / interact_us.len().max(1) as f64;

    Ok(RnTesterWalkthrough {
        react_version,
        ibc_bytes: rn_tester_ibc.len(),
        boot_ms,
        examples_verified: verified,
        mean_nav_us,
        mean_interact_us,
    })
}

pub fn bench_precompiled_list(
    engine_label: &str,
    entry: &str,
    ibc_bytes: &[u8],
    rows: usize,
    iterations: usize,
    session_id: u64,
) -> Result<ListSuiteRow, String> {
    let compiled = CompiledReactApp::from_precompiled(entry, ibc_bytes);
    let t_m = Instant::now();
    let mut engine = ReactEngine::from_compiled(&compiled, session_id, DEFAULT_VIEWPORT)?;
    engine.open("/").map_err(|e| format!("{e:?}"))?;
    let mut snap = Snapshot::default();
    let _ = flush_ack(&mut engine, &mut snap)?.ok_or("rev 1")?;
    let mount_ms = t_m.elapsed().as_secs_f64() * 1000.0;

    let btn42 = find(&mut engine, "row-btn-42")?;
    let mut total = Vec::with_capacity(iterations);
    let mut js = Vec::with_capacity(iterations);
    let mut rust = Vec::with_capacity(iterations);

    for _ in 0..iterations {
        let t = Instant::now();
        engine.post(Event::Press { node: btn42 });
        engine.run();
        let rev = flush_ack(&mut engine, &mut snap)?.ok_or("delta")?;
        let elapsed = t.elapsed().as_secs_f64() * 1e6;
        if rev.texts.len() != 1 {
            return Err(format!("expected 1 text delta, got {}", rev.texts.len()));
        }
        total.push(elapsed);
        js.push(engine.last_js_us());
        rust.push(engine.last_rust_us());
    }

    total.sort_by(|a, b| a.total_cmp(b));
    js.sort_by(|a, b| a.total_cmp(b));
    rust.sort_by(|a, b| a.total_cmp(b));
    let heap = engine.heap_stats();

    Ok(ListSuiteRow {
        engine: engine_label.to_string(),
        rows,
        artifact_bytes: ibc_bytes.len(),
        mount_ms,
        total_median_us: total[total.len() / 2],
        total_p95_us: total[(total.len() * 95) / 100],
        js_median_us: js[js.len() / 2],
        rust_median_us: rust[rust.len() / 2],
        minor_gcs: heap.minor_gc_count,
        major_gcs: heap.major_gc_count,
    })
}

fn contract_row(res: ContractBenchResult) -> ListSuiteRow {
    ListSuiteRow {
        engine: "Exact3 Contract (CoreEngine)".to_string(),
        rows: res.row_count,
        artifact_bytes: res.plan_bytes,
        mount_ms: res.mount_ms,
        total_median_us: res.update_median_us,
        total_p95_us: res.update_p95_us,
        js_median_us: 0.0,
        rust_median_us: res.update_median_us,
        minor_gcs: 0,
        major_gcs: 0,
    }
}

/// Runs the complete on-device benchmark suite from embedded precompiled bytes.
pub fn run_full_device_suite(
    rn_tester_ibc: &[u8],
    rn_100_ibc: &[u8],
    rn_500_ibc: &[u8],
    custom_100_ibc: &[u8],
    contract_plan: &[u8],
    iterations: usize,
) -> Result<FullDeviceReport, String> {
    let rntester = run_rntester_walkthrough(rn_tester_ibc)?;

    let c100 = contract_row(run_contract_list_plan(contract_plan, 0.0, 100, iterations)?);
    let rn100 = bench_precompiled_list(
        "RN Compat (React 19 + ibex3)",
        "rn_bench_100.ibc",
        rn_100_ibc,
        100,
        iterations,
        10,
    )?;
    let cust100 = bench_precompiled_list(
        "Custom exact-react (ibex3)",
        "custom_bench_100.ibc",
        custom_100_ibc,
        100,
        iterations,
        11,
    )?;

    let c500 = contract_row(run_contract_list_plan(contract_plan, 0.0, 500, iterations)?);
    let rn500 = bench_precompiled_list(
        "RN Compat (React 19 + ibex3)",
        "rn_bench_500.ibc",
        rn_500_ibc,
        500,
        iterations,
        12,
    )?;

    Ok(FullDeviceReport {
        rntester,
        rows_100: vec![c100, rn100, cust100],
        rows_500: vec![c500, rn500],
    })
}
