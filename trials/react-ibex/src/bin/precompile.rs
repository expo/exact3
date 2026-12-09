//! Precompiles RNTester + benchmark `.ibc` bytecode and Contract `.plan` bytes
//! so iOS/mobile builds link zero compiler/Oxc crates (P9).

#[cfg(feature = "host-compilers")]
fn main() -> Result<(), String> {
    use react_ibex::compiler::{
        compile_esm_bundle, compile_tsx_app, load_dist_bundle, BENCH_LIST_TSX,
    };
    use react_ibex::contract_bench::compile_contract_list_plan;
    use std::path::Path;

    let args: Vec<String> = std::env::args().collect();
    if args.len() >= 3 && args[1] == "--check" {
        let src =
            std::fs::read_to_string(&args[2]).map_err(|e| format!("read {}: {e}", args[2]))?;
        let app = compile_esm_bundle(&args[2], &src)?;
        println!("OK {} -> {} bytes .ibc", args[2], app.ibc_bytes.len());
        return Ok(());
    }
    if args.len() >= 2 && args[1] == "--emit-aot" {
        let budget_kb: Option<u64> = args
            .iter()
            .position(|a| a == "--budget-kb")
            .and_then(|i| args.get(i + 1))
            .and_then(|s| s.parse::<u64>().ok());
        let mode_all = args.iter().any(|a| a == "--all-eligible");
        let mode_hot = args.iter().any(|a| a == "--hot-reconciler");
        let aot_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("artifacts/aot");
        std::fs::create_dir_all(&aot_dir).map_err(|e| format!("mkdir aot: {e}"))?;
        let art_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("artifacts");

        let hot_reconciler_names: &[&str] = &[
            // React 19 reconciler hot loop & fiber traversal
            "workLoopSync",
            "performUnitOfWork",
            "beginWork",
            "completeUnitOfWork",
            "completeWork",
            "bubbleProperties",
            "attemptEarlyBailoutIfNoScheduledUpdate",
            "bailoutOnAlreadyFinishedWork",
            "createWorkInProgress",
            "FiberNode",
            "createFiber",
            "createFiberFromTypeAndProps",
            "createFiberFromText",
            "createFiberFromFragment",
            "useFiber",
            "cloneChildFibers",
            // Child reconciliation
            "reconcileChildren",
            "reconcileChildFibersImpl",
            "reconcileChildrenArray",
            "createChild",
            "updateSlot",
            "updateElement",
            "updateTextNode",
            "updateFromMap",
            "placeChild",
            "placeSingleChild",
            "deleteChild",
            "deleteRemainingChildren",
            "mapRemainingChildren",
            // Components, Memo, Hooks, JSX
            "updateFunctionComponent",
            "updateMemoComponent",
            "updateSimpleMemoComponent",
            "updateHostComponent",
            "updateHostContainer",
            "updateForwardRef",
            "updateFragment",
            "renderWithHooks",
            "finishRenderingHooks",
            "mountWorkInProgressHook",
            "updateWorkInProgressHook",
            "mountStateImpl",
            "updateReducer",
            "updateReducerImpl",
            "basicStateReducer",
            "updateCallback",
            "updateMemo",
            "areHookInputsEqual",
            "shallowEqual",
            "is",
            "jsxProd",
            "$createElement",
            // Commit phase & host seam
            "commitRootImpl",
            "commitMutationEffectsOnFiber",
            "commitHostUpdate",
            "commitHostMount",
            "commitReconciliationEffects",
            "flushHostOps",
            "extractHostPayload",
            "syncHandlers",
            "inlineTextFor",
            "collectInlineText",
            "isPlainObject",
            // RN compat & benchmark components
            "normalizeStyle",
            "flattenInto",
            "resolveAnimatedValue",
            "resolveColorValue",
            "View",
            "Text",
            "Pressable",
            "FlatList",
            "BenchRow",
            "RnBenchList",
            // Custom exact-react hot path
            "reconcileChildList",
            "syncHostChildren",
            "flattenChildren",
            "renderTree",
            "renderSlot",
            "createElement",
            "runEffects",
            "depsChanged",
            "unmountFiber",
            "createHostInstance",
            "updateHostInstance",
            "BenchList",
        ];

        let targets: &[(&str, &str)] = &[
            ("rn_tester.ibc", "rn_tester_aot"),
            ("rn_bench_100.ibc", "rn_bench_100_aot"),
            ("rn_bench_500.ibc", "rn_bench_500_aot"),
            ("custom_bench_100.ibc", "custom_bench_100_aot"),
        ];

        let mut objs = Vec::new();
        for &(ibc_name, prefix) in targets {
            let ibc = std::fs::read(art_dir.join(ibc_name))
                .map_err(|e| format!("read {ibc_name}: {e}"))?;
            let base_emit = ibex_aot::EmitOptions {
                emit_main: false,
                embed_abi_header: true,
                symbol_prefix: prefix.to_string(),
                compile_mask: None,
            };
            let compile_opts = ibex_aot::CompileAotOptions::default();
            let c_src = if mode_all {
                let c = ibex_aot::emit_c_module_with_options(&ibc, &base_emit)?;
                println!("[AOT all-eligible] {ibc_name} -> {} KB C11", c.len() / 1024);
                c
            } else {
                let manifest = if mode_hot {
                    let mut m = ibex_aot::SelectionManifest::default();
                    for (idx, &name) in hot_reconciler_names.iter().enumerate() {
                        m.weights.insert(name.to_string(), 10_000 - idx as u64);
                    }
                    m
                } else {
                    ibex_aot::auto_select_manifest(&ibc)?
                };
                let report = ibex_aot::plan_selective_aot(
                    &ibc,
                    Some(&manifest),
                    budget_kb,
                    &compile_opts,
                    &base_emit,
                )?;
                println!(
                    "[AOT selective] {ibc_name}: compiled {}/{} fns, .text = {:.1} KiB (budget={:?} KiB)",
                    report.compiled_count(),
                    report.entries.len(),
                    report.total_text_bytes as f64 / 1024.0,
                    budget_kb
                );
                let mut top: Vec<_> = report.entries.iter().filter(|e| e.compiled).collect();
                top.sort_by(|a, b| {
                    b.weight
                        .cmp(&a.weight)
                        .then_with(|| b.text_bytes.cmp(&a.text_bytes))
                });
                for e in top.iter().take(12) {
                    println!(
                        "    fn#{:<4} {:<32} {:>7} B  weight={}",
                        e.fn_id, e.name, e.text_bytes, e.weight
                    );
                }
                let emit = ibex_aot::EmitOptions {
                    compile_mask: Some(report.compile_mask),
                    ..base_emit
                };
                ibex_aot::emit_c_module_with_options(&ibc, &emit)?
            };
            let c_path = aot_dir.join(format!("{prefix}.c"));
            let o_path = aot_dir.join(format!("{prefix}.o"));
            std::fs::write(&c_path, &c_src)
                .map_err(|e| format!("write {}: {e}", c_path.display()))?;
            let status = std::process::Command::new("clang")
                .args([
                    "-O3",
                    "-ffp-contract=off",
                    "-fno-fast-math",
                    "-Wno-everything",
                    "-c",
                ])
                .arg(&c_path)
                .arg("-o")
                .arg(&o_path)
                .status()
                .map_err(|e| format!("clang failed: {e}"))?;
            if !status.success() {
                return Err(format!("clang failed on {}", c_path.display()));
            }
            let o_size = std::fs::metadata(&o_path).map(|m| m.len()).unwrap_or(0);
            println!(
                "  compiled {} ({:.1} KiB .o)",
                o_path.file_name().unwrap().to_string_lossy(),
                o_size as f64 / 1024.0
            );
            objs.push(o_path);
        }
        let lib_path = aot_dir.join("libreact_ibex_aot.a");
        let _ = std::fs::remove_file(&lib_path);
        let mut ar = std::process::Command::new("ar");
        ar.arg("rcs").arg(&lib_path);
        for o in &objs {
            ar.arg(o);
        }
        let status = ar.status().map_err(|e| format!("ar failed: {e}"))?;
        if !status.success() {
            return Err("ar rcs failed".to_string());
        }
        let lib_size = std::fs::metadata(&lib_path).map(|m| m.len()).unwrap_or(0);
        println!(
            "archived {} ({:.1} KiB)",
            lib_path.display(),
            lib_size as f64 / 1024.0
        );
        return Ok(());
    }

    let out_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("artifacts");
    std::fs::create_dir_all(&out_dir).map_err(|e| format!("mkdir artifacts: {e}"))?;

    let mut items: Vec<(&str, Vec<u8>)> = Vec::new();
    for (bundle_file, ibc_file) in [
        ("upstream_rntester.bundle.mjs", "upstream_rntester.ibc"),
        ("rn_paper.bundle.mjs", "rn_paper.ibc"),
    ] {
        let p = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("js-pkg/dist")
            .join(bundle_file);
        if let Ok(src) = std::fs::read_to_string(&p) {
            items.push((ibc_file, compile_esm_bundle(bundle_file, &src)?.ibc_bytes));
        }
    }

    let rn_tester_src = load_dist_bundle("rn_tester.bundle.mjs")?;
    let rn_bench_100_src = load_dist_bundle("rn_bench_100.bundle.mjs")?;
    let rn_bench_500_src = load_dist_bundle("rn_bench_500.bundle.mjs")?;

    items.extend([
        (
            "rn_tester.ibc",
            compile_esm_bundle("rn_tester.bundle.mjs", &rn_tester_src)?.ibc_bytes,
        ),
        (
            "rn_bench_100.ibc",
            compile_esm_bundle("rn_bench_100.bundle.mjs", &rn_bench_100_src)?.ibc_bytes,
        ),
        (
            "rn_bench_500.ibc",
            compile_esm_bundle("rn_bench_500.bundle.mjs", &rn_bench_500_src)?.ibc_bytes,
        ),
        (
            "custom_bench_100.ibc",
            compile_tsx_app("bench_list.tsx", BENCH_LIST_TSX)?.ibc_bytes,
        ),
        ("contract_list.plan", compile_contract_list_plan()?),
    ]);

    for (name, bytes) in &items {
        let p = out_dir.join(name);
        std::fs::write(&p, bytes).map_err(|e| format!("write {name}: {e}"))?;
        println!("wrote {:<22} ({} bytes)", name, bytes.len());
    }
    Ok(())
}

#[cfg(not(feature = "host-compilers"))]
fn main() {
    eprintln!("precompile requires --features host-compilers");
    std::process::exit(1);
}
