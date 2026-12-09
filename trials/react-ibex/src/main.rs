//! Comparative benchmark runner:
//! 1. Exact3 native Contract (`CoreEngine` + `CoreLayoutDriver` + `exact-scene`)
//! 2. React Native compat layer (`react-native` shim + React 19 Mutation Mode + `ibex3` + `CoreLayoutDriver` + `exact-scene`)
//! 3. Custom lightweight `exact-react` reconciler (`ibex3` + `CoreLayoutDriver` + `exact-scene`)
//! Measures 100-row and 500-row list mount + 50 single-row updates with JS vs Rust phase breakdown.

#[cfg(feature = "host-compilers")]
mod runner {
    use exact_engine_api::{
        Acknowledgement, Answered, Engine, Event, Question, Verdict, DEFAULT_VIEWPORT,
    };
    use exact_scene::Snapshot;
    use react_ibex::svg_preview::{render_report_html, render_svg, FrameCard};
    use react_ibex::{
        compile_esm_bundle, compile_tsx_app, load_dist_bundle, run_contract_list_bench,
        ReactEngine, BENCH_LIST_TSX,
    };
    use std::time::Instant;

    fn find(engine: &mut ReactEngine, test_id: &str) -> u32 {
        match engine.sync(Question::Find {
            test_id: test_id.to_string(),
        }) {
            Ok(Answered::Node(Some(id))) => id,
            other => panic!("testId={test_id} not found: {other:?}"),
        }
    }

    struct ListBench {
        name: String,
        rows: usize,
        artifact_bytes: usize,
        mount_ms: f64,
        total_median_us: f64,
        total_p95_us: f64,
        js_median_us: f64,
        rust_median_us: f64,
        minor_gcs: u64,
        major_gcs: u64,
    }

    fn bench_react_bundle(
        name: &str,
        entry: &str,
        esm_src: &str,
        rows: usize,
        session_id: u64,
    ) -> Result<ListBench, String> {
        let compiled = compile_esm_bundle(entry, esm_src)?;
        bench_compiled(name, &compiled, rows, session_id)
    }

    fn bench_compiled(
        name: &str,
        compiled: &react_ibex::CompiledReactApp,
        rows: usize,
        session_id: u64,
    ) -> Result<ListBench, String> {
        let t_m = Instant::now();
        let mut engine = ReactEngine::from_compiled(compiled, session_id, DEFAULT_VIEWPORT)?;
        engine.open("/").map_err(|e| format!("{e:?}"))?;
        let mut snap = Snapshot::default();
        let _ = engine.flush_to_snapshot(&mut snap)?.ok_or("rev1")?;
        let mount_ms = t_m.elapsed().as_secs_f64() * 1000.0;

        let btn42 = find(&mut engine, "row-btn-42");
        let mut total_us = Vec::with_capacity(50);
        let mut js_us = Vec::with_capacity(50);
        let mut rust_us = Vec::with_capacity(50);

        for _ in 0..50 {
            let t = Instant::now();
            engine.post(Event::Press { node: btn42 });
            engine.run();
            let rev = engine.take_revision()?.ok_or("delta")?;
            snap.apply(&rev)?;
            let ack = Acknowledgement {
                session: rev.header.session,
                generation: rev.header.generation,
                revision: rev.header.revision,
            };
            assert_eq!(engine.acknowledge(ack), Verdict::Accepted);
            let elapsed = t.elapsed().as_secs_f64() * 1e6;
            assert_eq!(rev.texts.len(), 1);
            total_us.push(elapsed);
            js_us.push(engine.last_js_us());
            rust_us.push(engine.last_rust_us());
        }

        total_us.sort_by(|a, b| a.total_cmp(b));
        js_us.sort_by(|a, b| a.total_cmp(b));
        rust_us.sort_by(|a, b| a.total_cmp(b));
        let heap = engine.heap_stats();

        Ok(ListBench {
            name: name.to_string(),
            rows,
            artifact_bytes: compiled.ibc_bytes.len(),
            mount_ms,
            total_median_us: total_us[total_us.len() / 2],
            total_p95_us: total_us[(total_us.len() * 95) / 100],
            js_median_us: js_us[js_us.len() / 2],
            rust_median_us: rust_us[rust_us.len() / 2],
            minor_gcs: heap.minor_gc_count,
            major_gcs: heap.major_gc_count,
        })
    }

    fn load_or_compile_artifact(
        artifact_name: &str,
        build: impl FnOnce() -> Result<Vec<u8>, String>,
    ) -> Result<Vec<u8>, String> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("artifacts")
            .join(artifact_name);
        if let Ok(bytes) = std::fs::read(&path) {
            return Ok(bytes);
        }
        build()
    }

    pub fn main() -> Result<(), String> {
        if std::env::args().any(|a| a == "--device-suite-json") {
            let rn_tester_ibc = load_or_compile_artifact("rn_tester.ibc", || {
                let src = load_dist_bundle("rn_tester.bundle.mjs")?;
                Ok(compile_esm_bundle("rn_tester.bundle.mjs", &src)?.ibc_bytes)
            })?;
            let rn_bench_100_ibc = load_or_compile_artifact("rn_bench_100.ibc", || {
                let src = load_dist_bundle("rn_bench_100.bundle.mjs")?;
                Ok(compile_esm_bundle("rn_bench_100.bundle.mjs", &src)?.ibc_bytes)
            })?;
            let rn_bench_500_ibc = load_or_compile_artifact("rn_bench_500.ibc", || {
                let src = load_dist_bundle("rn_bench_500.bundle.mjs")?;
                Ok(compile_esm_bundle("rn_bench_500.bundle.mjs", &src)?.ibc_bytes)
            })?;
            let custom_bench_100_ibc = load_or_compile_artifact("custom_bench_100.ibc", || {
                Ok(compile_tsx_app("bench_list.tsx", BENCH_LIST_TSX)?.ibc_bytes)
            })?;
            let contract_plan = load_or_compile_artifact(
                "contract_list.plan",
                react_ibex::contract_bench::compile_contract_list_plan,
            )?;
            let suite = react_ibex::device_bench::run_full_device_suite(
                &rn_tester_ibc,
                &rn_bench_100_ibc,
                &rn_bench_500_ibc,
                &custom_bench_100_ibc,
                &contract_plan,
                50,
            )?;
            let json = serde_json::to_string_pretty(&suite).map_err(|e| e.to_string())?;
            println!("{json}");
            return Ok(());
        }
        let out_html = std::env::args().skip_while(|a| a != "--out-html").nth(1);

        println!("=== React Native Compat on Exact3 vs Contract CoreEngine (--release) ===\n");

        // 1. Contract CoreEngine baselines (100 & 500 rows)
        let c100 = run_contract_list_bench(100, 50)?;
        let c500 = run_contract_list_bench(500, 50)?;

        // 2. React Native compat (React 19 Mutation Mode + FlatList + StyleSheet on ibex3)
        let rn_bench_100_src = load_dist_bundle("rn_bench_100.bundle.mjs")?;
        let rn_bench_500_src = load_dist_bundle("rn_bench_500.bundle.mjs")?;
        let rn100 = bench_react_bundle(
            "RN Compat (React 19 + ibex3)",
            "rn_bench_100.bundle.mjs",
            &rn_bench_100_src,
            100,
            10,
        )?;
        let rn500 = bench_react_bundle(
            "RN Compat (React 19 + ibex3)",
            "rn_bench_500.bundle.mjs",
            &rn_bench_500_src,
            500,
            11,
        )?;

        // 3. Custom lightweight reconciler (100 rows)
        let custom_compiled = compile_tsx_app("bench_list.tsx", BENCH_LIST_TSX)?;
        let cust100 = bench_compiled("Custom exact-react (ibex3)", &custom_compiled, 100, 12)?;

        println!(
            "{:<30} | {:>5} | {:>9} | {:>8} | {:>9} | {:>9} | {:>9} | {:>9} | {:>7}",
            "Engine",
            "Rows",
            "Artifact",
            "Mount",
            "Total med",
            "Total p95",
            "JS (VM)",
            "Rust L+S",
            "GC"
        );
        println!("{}", "-".repeat(118));
        println!(
            "{:<30} | {:>5} | {:>7} B | {:>6.2}ms | {:>7.1}µs | {:>7.1}µs | {:>9} | {:>9} | {:>7}",
            "Exact3 Contract (CoreEngine)",
            c100.row_count,
            c100.plan_bytes,
            c100.mount_ms,
            c100.update_median_us,
            c100.update_p95_us,
            "0 µs",
            format!("{:.1}µs", c100.update_median_us),
            "none"
        );
        for b in [&rn100, &cust100] {
            println!(
            "{:<30} | {:>5} | {:>7} B | {:>6.2}ms | {:>7.1}µs | {:>7.1}µs | {:>7.1}µs | {:>7.1}µs | {}/{}",
            b.name,
            b.rows,
            b.artifact_bytes,
            b.mount_ms,
            b.total_median_us,
            b.total_p95_us,
            b.js_median_us,
            b.rust_median_us,
            b.minor_gcs,
            b.major_gcs
        );
        }
        println!("{}", "-".repeat(118));
        println!(
            "{:<30} | {:>5} | {:>7} B | {:>6.2}ms | {:>7.1}µs | {:>7.1}µs | {:>9} | {:>9} | {:>7}",
            "Exact3 Contract (CoreEngine)",
            c500.row_count,
            c500.plan_bytes,
            c500.mount_ms,
            c500.update_median_us,
            c500.update_p95_us,
            "0 µs",
            format!("{:.1}µs", c500.update_median_us),
            "none"
        );
        println!(
        "{:<30} | {:>5} | {:>7} B | {:>6.2}ms | {:>7.1}µs | {:>7.1}µs | {:>7.1}µs | {:>7.1}µs | {}/{}",
        rn500.name,
        rn500.rows,
        rn500.artifact_bytes,
        rn500.mount_ms,
        rn500.total_median_us,
        rn500.total_p95_us,
        rn500.js_median_us,
        rn500.rust_median_us,
        rn500.minor_gcs,
        rn500.major_gcs
    );

        // 4. Also run the full RN Task App and optionally export its rendered frames
        if let Some(path) = out_html {
            let rn_app_src = load_dist_bundle("rn_app.bundle.mjs")?;
            let compiled_app = compile_esm_bundle("rn_app.bundle.mjs", &rn_app_src)?;
            let t_boot = Instant::now();
            let mut app = ReactEngine::from_compiled(&compiled_app, 30, DEFAULT_VIEWPORT)?;
            app.open("/").map_err(|e| format!("{e:?}"))?;
            let mut snap = Snapshot::default();
            let (r1, rd1) = app.flush_to_snapshot(&mut snap)?.ok_or("r1")?;
            let boot_us = t_boot.elapsed().as_secs_f64() * 1e6;

            let mut cards = vec![FrameCard {
                title: "1. RN App Mount (FlatList + Switch)".into(),
                subtitle: "import { View, Text, FlatList, Switch, StyleSheet } from 'react-native'"
                    .into(),
                svg: render_svg(&rd1, 390.0, 420.0),
                revision: r1.header.revision,
                whole: true,
                nodes_in_delta: r1.nodes.len(),
                host_ops: app.last_commit_ops(),
                layout_deltas: app.last_layout_deltas(),
                duration_us: boot_us,
            }];

            let t3 = find(&mut app, "task-toggle-3");
            let t = Instant::now();
            app.post(Event::Press { node: t3 });
            app.run();
            let (r2, rd2) = app.flush_to_snapshot(&mut snap)?.ok_or("r2")?;
            cards.push(FrameCard {
                title: "2. Toggle FlatList Item #3".into(),
                subtitle: "RN Pressable -> React 19 Mutation Mode -> exact-scene delta".into(),
                svg: render_svg(&rd2, 390.0, 420.0),
                revision: r2.header.revision,
                whole: false,
                nodes_in_delta: r2.nodes.len(),
                host_ops: app.last_commit_ops(),
                layout_deltas: app.last_layout_deltas(),
                duration_us: t.elapsed().as_secs_f64() * 1e6,
            });

            let summary = format!(
            "100 rows: Contract {:.1} µs vs RN+ibex3 {:.1} µs (JS {:.1} µs + Rust {:.1} µs) | Custom {:.1} µs\n\
             500 rows: Contract {:.1} µs vs RN+ibex3 {:.1} µs (JS {:.1} µs + Rust {:.1} µs)\n\
             Artifacts: Contract {} B plan vs RN+React19 {} B .ibc ({:.1}x)",
            c100.update_median_us,
            rn100.total_median_us,
            rn100.js_median_us,
            rn100.rust_median_us,
            cust100.total_median_us,
            c500.update_median_us,
            rn500.total_median_us,
            rn500.js_median_us,
            rn500.rust_median_us,
            c100.plan_bytes,
            rn100.artifact_bytes,
            rn100.artifact_bytes as f64 / c100.plan_bytes as f64
        );
            std::fs::write(&path, render_report_html(&cards, &summary))
                .map_err(|e| format!("write {path}: {e}"))?;
            println!("\nWrote RN report to {path}");
        }

        Ok(())
    }
}

#[cfg(feature = "host-compilers")]
fn main() -> Result<(), String> {
    runner::main()
}

#[cfg(not(feature = "host-compilers"))]
fn main() {}
