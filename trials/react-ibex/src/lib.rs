//! Prototype: React TSX running on Exact3's `ibex3` VM, `exact-core-layout` (LLP 1186),
//! `exact-scene` (retained typed revisions), and `exact-painted` behind `exact_engine_api::Engine`.

#[cfg(feature = "selective-aot")]
pub mod aot_registry;
pub mod commit_seam;
pub mod compiler;
#[cfg(feature = "host-compilers")]
pub mod contract_bench;
#[cfg(feature = "host-compilers")]
pub mod device_bench;
pub mod engine;
#[cfg(feature = "ios-embed")]
pub mod ios_ffi;
pub mod style;
#[cfg(feature = "host-compilers")]
pub mod svg_preview;
pub mod tree;

pub use compiler::CompiledReactApp;
#[cfg(feature = "host-compilers")]
pub use compiler::{
    compile_esm_bundle, compile_tsx_app, compile_tsx_graph, load_dist_bundle, BENCH_LIST_TSX,
    DEMO_APP_TSX,
};
#[cfg(feature = "host-compilers")]
pub use contract_bench::{run_contract_list_bench, run_contract_list_plan, ContractBenchResult};
#[cfg(feature = "host-compilers")]
pub use engine::boot_default;
pub use engine::{ReactEngine, ReactMetrics};

#[cfg(all(test, feature = "host-compilers"))]
mod tests {
    use super::*;
    use exact_engine_api::{
        Answered, Engine, Event, Question, Verdict, Viewport, DEFAULT_VIEWPORT,
    };
    use exact_scene::Snapshot;

    fn find_node(engine: &mut ReactEngine, test_id: &str) -> u32 {
        match engine.sync(Question::Find {
            test_id: test_id.to_string(),
        }) {
            Ok(Answered::Node(Some(id))) => id,
            other => panic!("expected node for testId={test_id:?}, got {other:?}"),
        }
    }

    fn node_text(engine: &mut ReactEngine, id: u32) -> String {
        match engine.sync(Question::Text { node: id }) {
            Ok(Answered::Texts(v)) => v.join(" "),
            other => panic!("expected text for node {id}, got {other:?}"),
        }
    }

    #[test]
    fn demo_tsx_boots_layouts_and_produces_valid_painted_scene() {
        let (mut engine, compiled) =
            boot_default("demo.tsx", DEMO_APP_TSX).expect("compile & boot");
        assert!(
            compiled.ibc_bytes.len() > 100,
            "compiled .ibc should be non-empty"
        );

        let url = engine.open("/").expect("open /");
        assert_eq!(url, "/");

        let mut snapshot = Snapshot::default();
        let (rev, read) = engine
            .flush_to_snapshot(&mut snapshot)
            .expect("flush")
            .expect("initial whole revision");

        assert_eq!(rev.header.revision, 1);
        assert_eq!(rev.header.whole, 1);
        assert!(engine.node_count() >= 15);
        assert!(!read.display.is_empty());
        assert!(!read.accessibility.is_empty());

        // Verify layout produced non-zero geometry inside the 390×844 phone viewport.
        let root_id = find_node(&mut engine, "app-root");
        let root_frame = snapshot.window_frame(root_id).expect("root frame");
        assert_eq!(root_frame.2, DEFAULT_VIEWPORT.width);
        assert!(
            root_frame.3 > 100.0,
            "expected laid out height > 100, got {}",
            root_frame.3
        );

        // Verify useEffect ran on mount (effectRuns === 1).
        let summary_id = find_node(&mut engine, "summary-text");
        let summary = node_text(&mut engine, summary_id);
        assert!(
            summary.contains("1 remaining / 3 total (route: /, effects: 1)"),
            "unexpected initial summary: {summary}"
        );
    }

    #[test]
    fn toggle_and_add_task_emit_minimal_scene_deltas_and_preserve_memo() {
        let (mut engine, _) = boot_default("demo.tsx", DEMO_APP_TSX).expect("boot");
        engine.open("/").expect("open");
        let mut snapshot = Snapshot::default();
        let (rev1, _) = engine
            .flush_to_snapshot(&mut snapshot)
            .unwrap()
            .expect("rev 1");
        let total_nodes_whole = rev1.nodes.len();

        // 1. Toggle task 3 ("Publish minimal exact-scene deltas") -> done = true.
        let toggle3 = find_node(&mut engine, "task-toggle-3");
        assert_eq!(
            engine.post(Event::Press { node: toggle3 }),
            Verdict::Accepted
        );
        assert_eq!(engine.run(), Verdict::Accepted);

        let (rev2, read2) = engine
            .flush_to_snapshot(&mut snapshot)
            .unwrap()
            .expect("rev 2 delta");
        assert_eq!(rev2.header.revision, 2);
        assert_eq!(
            rev2.header.whole, 0,
            "second revision must be an incremental delta"
        );
        assert!(
            rev2.nodes.len() < total_nodes_whole,
            "delta should touch fewer nodes than whole snapshot: {} vs {}",
            rev2.nodes.len(),
            total_nodes_whole
        );
        assert!(
            read2.accessibility_text().contains("0 remaining / 3 total"),
            "accessibility tree should reflect 0 remaining"
        );

        let m = engine.react_metrics().unwrap();
        assert!(
            m.skipped_memos >= 2,
            "unchanged TaskRow memos should be skipped on toggle: {m:?}"
        );

        // 2. Type into draft field & press Add -> creates task 4.
        let input_id = find_node(&mut engine, "draft-input");
        assert_eq!(
            engine.post(Event::Text {
                node: input_id,
                text: "Ship React prototype".to_string(),
            }),
            Verdict::Accepted
        );
        assert_eq!(engine.run(), Verdict::Accepted);
        let _ = engine.flush_to_snapshot(&mut snapshot).unwrap();

        let add_btn = find_node(&mut engine, "add-btn");
        assert_eq!(
            engine.post(Event::Press { node: add_btn }),
            Verdict::Accepted
        );
        assert_eq!(engine.run(), Verdict::Accepted);
        let (rev4, _) = engine
            .flush_to_snapshot(&mut snapshot)
            .unwrap()
            .expect("rev 4 after add");
        assert_eq!(rev4.header.whole, 0);

        let task4_row = find_node(&mut engine, "task-row-4");
        assert!(node_text(&mut engine, task4_row).contains("Ship React prototype"));

        // 3. Pressing Add again with empty draft is a no-op -> P1: zero revision published!
        let add_btn = find_node(&mut engine, "add-btn");
        assert_eq!(
            engine.post(Event::Press { node: add_btn }),
            Verdict::Accepted
        );
        assert_eq!(engine.run(), Verdict::Accepted);
        assert_eq!(
            engine.last_commit_ops(),
            0,
            "P1: no-op press must emit 0 host ops"
        );
        assert!(
            engine.take_revision().unwrap().is_none(),
            "P1: no-op press must publish no scene revision"
        );
    }

    #[test]
    fn route_navigation_and_viewport_resize_work_end_to_end() {
        let (mut engine, _) = boot_default("demo.tsx", DEMO_APP_TSX).expect("boot");
        engine.open("/").expect("open /");
        let mut snapshot = Snapshot::default();
        let _ = engine.flush_to_snapshot(&mut snapshot).unwrap();

        // Click "active" filter tab -> navigates to /active via React RouteContext!
        let active_tab = find_node(&mut engine, "filter-active");
        engine.post(Event::Press { node: active_tab });
        engine.run();
        let (rev, _) = engine
            .flush_to_snapshot(&mut snapshot)
            .unwrap()
            .expect("filter delta");
        assert_eq!(rev.header.whole, 0);

        // Tasks 1 & 2 are done so they unmount; task 3 stays mounted with its exact node id!
        assert_eq!(
            engine.sync(Question::Find {
                test_id: "task-row-1".into()
            }),
            Ok(Answered::Node(None))
        );
        assert!(matches!(
            engine.sync(Question::Find {
                test_id: "task-row-3".into()
            }),
            Ok(Answered::Node(Some(_)))
        ));

        // Resize to tablet width 768 -> layout recomputes and publishes geometry delta!
        let tablet = Viewport {
            width: 768.0,
            height: 1024.0,
            font: 17.0,
        };
        assert_eq!(engine.resize(tablet), Verdict::Accepted);
        let (rev_resize, _) = engine
            .flush_to_snapshot(&mut snapshot)
            .unwrap()
            .expect("resize delta");
        assert_eq!(rev_resize.header.whole, 0);
        let root_id = find_node(&mut engine, "app-root");
        assert_eq!(snapshot.window_frame(root_id).unwrap().2, 768.0);
    }

    #[test]
    fn bench_100_row_memo_update_only_touches_one_row() {
        let (mut engine, _) = boot_default("bench_list.tsx", BENCH_LIST_TSX).expect("boot bench");
        engine.open("/").expect("open /");
        let mut snapshot = Snapshot::default();
        let (rev1, _) = engine
            .flush_to_snapshot(&mut snapshot)
            .unwrap()
            .expect("rev 1");
        assert!(
            rev1.nodes.len() > 300,
            "100 rows should have >300 scene nodes"
        );

        let btn42 = find_node(&mut engine, "row-btn-42");
        engine.post(Event::Press { node: btn42 });
        engine.run();

        // Only 1 text op should cross the JS -> Rust boundary!
        assert_eq!(
            engine.last_commit_ops(),
            1,
            "bumping 1 of 100 memoized rows should emit exactly 1 host op"
        );
        let (rev2, _) = engine
            .flush_to_snapshot(&mut snapshot)
            .unwrap()
            .expect("rev 2");
        assert_eq!(rev2.header.whole, 0);
        assert!(
            rev2.texts.len() == 1,
            "exact-scene delta should contain exactly 1 changed Text row, got {}",
            rev2.texts.len()
        );
        let text42 = find_node(&mut engine, "row-text-42");
        assert_eq!(node_text(&mut engine, text42), "Item 42: 1");

        let metrics = engine.react_metrics().unwrap();
        assert_eq!(
            metrics.skipped_memos, 99,
            "99 unchanged BenchRow components must be skipped"
        );
    }

    #[test]
    fn real_react_19_mutation_mode_runs_end_to_end_in_ibex3() {
        let src = load_dist_bundle("demo.bundle.mjs").expect("load demo.bundle.mjs");
        let (mut engine, compiled) =
            ReactEngine::from_esm_bundle("demo.bundle.mjs", &src, DEFAULT_VIEWPORT)
                .expect("compile & boot real React 19 + react-reconciler in ibex3");

        assert!(compiled.ibc_bytes.len() > 10_000);
        assert_eq!(engine.react_version().as_deref(), Some("19.0.0"));

        let url = engine.open("/").expect("open / on real React 19");
        assert_eq!(url, "/");

        let mut snapshot = Snapshot::default();
        let (rev1, read1) = engine
            .flush_to_snapshot(&mut snapshot)
            .unwrap()
            .expect("rev 1 whole snapshot");
        assert_eq!(rev1.header.whole, 1);
        assert!(rev1.nodes.len() >= 25);

        let title_id = find_node(&mut engine, "app-title");
        assert_eq!(node_text(&mut engine, title_id), "React 19.0.0 on Exact3");
        let summary_id = find_node(&mut engine, "summary-text");
        assert!(
            node_text(&mut engine, summary_id)
                .contains("1 remaining / 3 total (route: /, effects: 1)"),
            "unexpected summary: {}",
            node_text(&mut engine, summary_id)
        );
        assert!(!read1.display.is_empty());

        // Toggle task 3 via real React 19 Event::Press -> discreteUpdates -> Mutation Mode commit!
        let toggle3 = find_node(&mut engine, "task-toggle-3");
        assert_eq!(
            engine.post(Event::Press { node: toggle3 }),
            Verdict::Accepted
        );
        assert_eq!(engine.run(), Verdict::Accepted);
        let (rev2, read2) = engine
            .flush_to_snapshot(&mut snapshot)
            .unwrap()
            .expect("rev 2 delta");
        assert_eq!(rev2.header.whole, 0);
        assert_eq!(
            rev2.nodes.len(),
            0,
            "in-place toggle should change 0 geometry boxes"
        );
        assert!(read2.accessibility_text().contains("0 remaining / 3 total"));

        // Add task 4 -> batched setState -> keyed Mutation Mode appendChild!
        let input_id = find_node(&mut engine, "draft-input");
        engine.post(Event::Text {
            node: input_id,
            text: "Mutation Mode works in ibex3".to_string(),
        });
        engine.run();
        let _ = engine.flush_to_snapshot(&mut snapshot).unwrap();

        let add_btn = find_node(&mut engine, "add-btn");
        engine.post(Event::Press { node: add_btn });
        engine.run();
        let (rev4, _) = engine
            .flush_to_snapshot(&mut snapshot)
            .unwrap()
            .expect("rev 4 after add");
        assert_eq!(rev4.header.whole, 0);
        let row4 = find_node(&mut engine, "task-row-4");
        assert!(node_text(&mut engine, row4).contains("Mutation Mode works in ibex3"));

        // Navigate to /active via React RouteContext -> Mutation Mode removeChild on 3 done rows!
        let active_btn = find_node(&mut engine, "filter-active");
        engine.post(Event::Press { node: active_btn });
        engine.run();
        let (rev5, _) = engine
            .flush_to_snapshot(&mut snapshot)
            .unwrap()
            .expect("rev 5 after route");
        assert_eq!(rev5.header.whole, 0);
        assert!(!rev5.removals.is_empty());
        assert_eq!(
            engine.sync(Question::Find {
                test_id: "task-row-1".into()
            }),
            Ok(Answered::Node(None))
        );
        assert!(matches!(
            engine.sync(Question::Find {
                test_id: "task-row-4".into()
            }),
            Ok(Answered::Node(Some(_)))
        ));

        // P1 no-op check: pressing Add with empty draft emits 0 host ops and 0 revisions!
        let add_btn = find_node(&mut engine, "add-btn");
        engine.post(Event::Press { node: add_btn });
        engine.run();
        assert_eq!(engine.last_commit_ops(), 0);
        assert!(engine.take_revision().unwrap().is_none());
    }

    #[test]
    fn real_react_19_mutation_mode_100_row_memo_list() {
        let src = load_dist_bundle("bench_list.bundle.mjs").expect("load bench_list.bundle.mjs");
        let (mut engine, _) =
            ReactEngine::from_esm_bundle("bench_list.bundle.mjs", &src, DEFAULT_VIEWPORT)
                .expect("boot real React 19 bench list");
        assert_eq!(engine.react_version().as_deref(), Some("19.0.0"));

        engine.open("/").expect("open /");
        let mut snapshot = Snapshot::default();
        let (rev1, _) = engine
            .flush_to_snapshot(&mut snapshot)
            .unwrap()
            .expect("rev 1");
        assert!(rev1.nodes.len() > 300);

        let before = engine.react_metrics().unwrap();
        let btn42 = find_node(&mut engine, "row-btn-42");
        engine.post(Event::Press { node: btn42 });
        engine.run();

        // Only 1 text mutation crosses __exact_commit!
        assert_eq!(engine.last_commit_ops(), 1);
        let (rev2, _) = engine
            .flush_to_snapshot(&mut snapshot)
            .unwrap()
            .expect("rev 2");
        assert_eq!(rev2.header.whole, 0);
        assert_eq!(rev2.texts.len(), 1);
        let text42 = find_node(&mut engine, "row-text-42");
        assert_eq!(node_text(&mut engine, text42), "Item 42: 1");

        // React.memo skipped 99 of 100 BenchRow components -> only BenchListApp + BenchRow #42 rendered (2 renders)!
        let after = engine.react_metrics().unwrap();
        assert_eq!(
            after.renders - before.renders,
            2,
            "React.memo should render only parent + 1 changed row (got {})",
            after.renders - before.renders
        );
    }

    #[test]
    fn react_native_compat_app_runs_flatlist_stylesheet_switch_and_dimensions() {
        let src = load_dist_bundle("rn_app.bundle.mjs").expect("load rn_app.bundle.mjs");
        let (mut engine, _) =
            ReactEngine::from_esm_bundle("rn_app.bundle.mjs", &src, DEFAULT_VIEWPORT)
                .expect("boot RN compat app in ibex3");
        assert_eq!(engine.react_version().as_deref(), Some("19.0.0"));

        engine.open("/").expect("open /");
        let mut snapshot = Snapshot::default();
        let (rev1, read1) = engine
            .flush_to_snapshot(&mut snapshot)
            .unwrap()
            .expect("rev 1");
        assert_eq!(rev1.header.whole, 1);
        assert!(!read1.display.is_empty());

        let title_id = find_node(&mut engine, "rn-title");
        assert_eq!(
            node_text(&mut engine, title_id),
            "React Native on Exact3 (iOS / Exact3)"
        );
        let summary_id = find_node(&mut engine, "rn-summary");
        assert!(
            node_text(&mut engine, summary_id).contains("1 left / 3 total • 390pt • React 19.0.0"),
            "unexpected RN summary: {}",
            node_text(&mut engine, summary_id)
        );

        // Toggle Switch (compact mode) -> StyleSheet style array updates root padding & gap!
        let sw = find_node(&mut engine, "compact-switch");
        engine.post(Event::Press { node: sw });
        engine.run();
        let (rev_sw, _) = engine
            .flush_to_snapshot(&mut snapshot)
            .unwrap()
            .expect("compact switch delta");
        assert_eq!(rev_sw.header.whole, 0);

        // Toggle task #3 via Pressable inside FlatList!
        let toggle3 = find_node(&mut engine, "task-toggle-3");
        engine.post(Event::Press { node: toggle3 });
        engine.run();
        let _ = engine.flush_to_snapshot(&mut snapshot).unwrap();
        assert!(node_text(&mut engine, summary_id).contains("0 left / 3 total"));

        // Add task #4 via TextInput + Button -> FlatList appends row #4!
        let input = find_node(&mut engine, "draft-input");
        engine.post(Event::Text {
            node: input,
            text: "Ship RN compat layer".to_string(),
        });
        engine.run();
        let _ = engine.flush_to_snapshot(&mut snapshot).unwrap();

        let add = find_node(&mut engine, "add-btn");
        engine.post(Event::Press { node: add });
        engine.run();
        let _ = engine.flush_to_snapshot(&mut snapshot).unwrap();
        let row4 = find_node(&mut engine, "task-row-4");
        assert!(node_text(&mut engine, row4).contains("Ship RN compat layer"));

        // Viewport resize updates Dimensions.get("window") listener live!
        let tablet = Viewport {
            width: 768.0,
            height: 1024.0,
            font: 17.0,
        };
        assert_eq!(engine.resize(tablet), Verdict::Accepted);
        let _ = engine.flush_to_snapshot(&mut snapshot).unwrap();
        let summary_id = find_node(&mut engine, "rn-summary");
        assert!(
            node_text(&mut engine, summary_id).contains("768pt"),
            "Dimensions listener should update width to 768pt, got: {}",
            node_text(&mut engine, summary_id)
        );
    }

    #[test]
    fn contract_core_engine_baseline_runs_100_row_list() {
        let res = run_contract_list_bench(100, 10).expect("contract 100-row baseline");
        assert!(res.scene_nodes >= 400);
        assert_eq!(res.last_delta_texts, 1);
    }

    #[test]
    fn rntester_all_10_examples_walkthrough_passes() {
        let src = load_dist_bundle("rn_tester.bundle.mjs").expect("load rn_tester.bundle.mjs");
        let compiled = compile_esm_bundle("rn_tester.bundle.mjs", &src).expect("compile RNTester");
        let report = device_bench::run_rntester_walkthrough(&compiled.ibc_bytes)
            .expect("RNTester 10-example walkthrough");
        assert_eq!(report.react_version, "19.0.0");
        assert_eq!(report.examples_verified, 10);
    }

    #[test]
    #[ignore = "requires external upstream RNTester bundle built via js-pkg/build_upstream_rntester.mjs"]
    fn upstream_rntester_boots_and_opens_real_examples() {
        let bundle_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("js-pkg/dist/upstream_rntester.bundle.mjs");
        let src = std::fs::read_to_string(&bundle_path).expect("read upstream_rntester.bundle.mjs");
        let compiled = compile_esm_bundle("upstream_rntester.bundle.mjs", &src)
            .expect("compile upstream RNTester");
        let mut engine = ReactEngine::from_compiled(&compiled, 99, DEFAULT_VIEWPORT)
            .expect("boot upstream RNTester in ibex3");
        engine.open("/").expect("open /");
        let mut snap = Snapshot::default();
        let (rev, _read) = engine
            .flush_to_snapshot(&mut snap)
            .expect("flush")
            .expect("initial scene");
        assert!(
            rev.nodes.len() > 50,
            "expected upstream RNTester list, got {} nodes",
            rev.nodes.len()
        );

        // Real upstream RNTesterAppShared testIDs: "Button", "Switch", "View", "apis-tab", "components-tab"
        for target in ["Button", "Switch", "View", "Text", "Pressable"] {
            let row = find_node(&mut engine, target);
            engine.post(Event::Press { node: row });
            engine.run();
            let _ = engine
                .flush_to_snapshot(&mut snap)
                .expect("flush open example");
            // Press Back button ("Back" text inside title bar)
            // Find Back button via apis-tab or components-tab to return to list
            let comp_tab = find_node(&mut engine, "components-tab");
            engine.post(Event::Press { node: comp_tab });
            engine.run();
            let _ = engine
                .flush_to_snapshot(&mut snap)
                .expect("flush return to components");
        }
        let apis_tab = find_node(&mut engine, "apis-tab");
        eprintln!(
            "INITIAL rects: root={:?} comp={:?} apis={:?} btn_row={:?}",
            snap.window_frame(find_node(&mut engine, "upstream-rntester-root")),
            snap.window_frame(find_node(&mut engine, "components-tab")),
            snap.window_frame(apis_tab),
            snap.window_frame(find_node(&mut engine, "Button")),
        );
        engine.post(Event::Press { node: apis_tab });
        let v = engine.run();
        if v != Verdict::Accepted {
            panic!("apis-tab press refused ({v:?}); logs={:?}", engine.logs());
        }
        let _ = engine.flush_to_snapshot(&mut snap).expect("flush apis tab");
        eprintln!(
            "AFTER apis-tab test_ids ({}): {:?}",
            engine.all_test_ids().len(),
            &engine
                .all_test_ids()
                .into_iter()
                .take(25)
                .collect::<Vec<_>>()
        );
        eprintln!("LOGS: {:?}", engine.logs());
        let border_row = find_node(&mut engine, "Border");
        engine.post(Event::Press { node: border_row });
        assert_eq!(engine.run(), Verdict::Accepted);
        let _ = engine
            .flush_to_snapshot(&mut snap)
            .expect("flush Border example");
    }

    #[test]
    #[ignore = "requires external react-native-paper bundle built via js-pkg/build_rn_paper.mjs"]
    fn unmodified_rn_paper_boots_and_navigates_screens() {
        let bundle_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("js-pkg/dist/rn_paper.bundle.mjs");
        let src = std::fs::read_to_string(&bundle_path).expect("read rn_paper.bundle.mjs");
        let compiled = compile_esm_bundle("rn_paper.bundle.mjs", &src)
            .expect("compile unmodified react-native-paper Example");
        let mut engine = ReactEngine::from_compiled(&compiled, 101, DEFAULT_VIEWPORT)
            .expect("boot react-native-paper in ibex3");
        engine.open("/").expect("open /");
        // Drive any async restore effects / timers.
        for ms in [16.0, 50.0, 100.0] {
            let _ = engine.tick(ms);
        }
        let mut snap = Snapshot::default();
        let (rev, _read) = engine
            .flush_to_snapshot(&mut snap)
            .expect("flush")
            .expect("initial scene");

        let mut texts: Vec<(u32, String)> = Vec::new();
        for id in snap.paint_order() {
            if let Some((_, t)) = snap.row::<exact_scene::Text>(id) {
                texts.push((id, t.clone()));
            }
        }
        eprintln!(
            "RN-PAPER INITIAL: nodes={} texts={} logs={:?}",
            rev.nodes.len(),
            texts.len(),
            engine.logs()
        );
        eprintln!(
            "RN-PAPER SAMPLE TEXTS: {:?}",
            texts
                .iter()
                .take(25)
                .map(|(_, t)| t.as_str())
                .collect::<Vec<_>>()
        );
        assert!(
            texts
                .iter()
                .any(|(_, t)| t == "Button" || t == "Card" || t == "Examples"),
            "expected react-native-paper ExampleList to render, got texts={:?} logs={:?}",
            texts,
            engine.logs()
        );

        // Find pressable ancestor of a text node by exact label and press it!
        let press_by_text = |eng: &mut ReactEngine, s: &mut Snapshot, label: &str| -> bool {
            let mut target_text = None;
            for id in s.paint_order() {
                if let Some((_, t)) = s.row::<exact_scene::Text>(id) {
                    if t == label {
                        target_text = Some(id);
                        break;
                    }
                }
            }
            let Some(mut cur) = target_text else {
                return false;
            };
            while let Some(p) = s.parent(cur) {
                if s.takes_input(p) {
                    eng.post(Event::Press { node: p });
                    let v = eng.run();
                    assert_eq!(
                        v,
                        Verdict::Accepted,
                        "press {label} refused: {:?}",
                        eng.logs()
                    );
                    for ms in [120.0, 200.0] {
                        let _ = eng.tick(ms);
                    }
                    let _ = eng.flush_to_snapshot(s).expect("flush after press");
                    return true;
                }
                cur = p;
            }
            false
        };

        for screen_name in [
            "Button",
            "Card",
            "Chip",
            "Data Table",
            "Switch",
            "Floating Action Button",
            "Badge",
            "Avatar",
            "Searchbar",
            "TextInput",
        ] {
            assert!(
                press_by_text(&mut engine, &mut snap, screen_name),
                "could not navigate to {screen_name}"
            );
            let mut screen_texts = Vec::new();
            for id in snap.paint_order() {
                if let Some((_, t)) = snap.row::<exact_scene::Text>(id) {
                    screen_texts.push(t.clone());
                }
            }
            eprintln!(
                "RN-PAPER SCREEN '{}': nodes={} texts={} sample={:?}",
                screen_name,
                snap.paint_order().len(),
                screen_texts.len(),
                &screen_texts[..screen_texts.len().min(10)]
            );
            // Press Appbar.BackAction (aria-label="Back")
            let mut back_node = None;
            for id in snap.paint_order() {
                if snap.takes_input(id) {
                    if let Some((_, lbl)) = snap.row::<exact_scene::Label>(id) {
                        if lbl == "Back" {
                            back_node = Some(id);
                            break;
                        }
                    }
                }
            }
            if back_node.is_none() {
                let mut debug_in = Vec::new();
                for id in snap.paint_order() {
                    if snap.takes_input(id) {
                        debug_in.push((
                            id,
                            snap.window_frame(id),
                            snap.row::<exact_scene::Label>(id).map(|(_, l)| l.clone()),
                        ));
                    }
                }
                panic!(
                    "expected Appbar.BackAction in header; interactive={:?}",
                    &debug_in[..debug_in.len().min(10)]
                );
            }
            let bn = back_node.unwrap();
            engine.post(Event::Press { node: bn });
            assert_eq!(engine.run(), Verdict::Accepted);
            let _ = engine.flush_to_snapshot(&mut snap).expect("flush back");
        }
        eprintln!("RN-PAPER FINAL LOGS: {:?}", engine.logs());
    }

    #[test]
    #[ignore = "requires external Bluesky bundle built via js-pkg/build_bsky.mjs"]
    fn unmodified_bluesky_boots_in_ibex3() {
        let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let bundle_path = manifest_dir.join("js-pkg/dist/bsky.bundle.mjs");
        let ibc_path = manifest_dir.join("artifacts/bsky.ibc");
        let src = std::fs::read_to_string(&bundle_path).expect("read bsky.bundle.mjs");
        let use_cached = ibc_path
            .metadata()
            .and_then(|im| {
                bundle_path
                    .metadata()
                    .map(|bm| (im.modified().ok(), bm.modified().ok()))
            })
            .map(|(im, bm)| matches!((im, bm), (Some(i), Some(b)) if i >= b))
            .unwrap_or(false);
        let compiled = if use_cached {
            let bytes = std::fs::read(&ibc_path).expect("read cached artifacts/bsky.ibc");
            eprintln!("BLUESKY CACHE HIT: {} bytes .ibc", bytes.len());
            CompiledReactApp {
                entry: "bsky.bundle.mjs".to_string(),
                ibc_bytes: bytes,
            }
        } else {
            let t_compile = std::time::Instant::now();
            let c = compile_esm_bundle("bsky.bundle.mjs", &src)
                .expect("compile unmodified Bluesky v1.140.0");
            let _ = std::fs::create_dir_all(manifest_dir.join("artifacts"));
            std::fs::write(&ibc_path, &c.ibc_bytes).expect("write artifacts/bsky.ibc");
            eprintln!(
                "BLUESKY COMPILE: {} bytes ESM -> {} bytes .ibc in {:.2}s",
                src.len(),
                c.ibc_bytes.len(),
                t_compile.elapsed().as_secs_f64()
            );
            c
        };

        let t_boot = std::time::Instant::now();
        let mut engine = ReactEngine::from_compiled(&compiled, 202, DEFAULT_VIEWPORT)
            .expect("boot unmodified Bluesky in ibex3");
        engine.open("/").expect("open /");
        let mut snap = Snapshot::default();
        let mut now_ms = 0.0_f64;

        let settle = |engine: &mut ReactEngine, snap: &mut Snapshot, now_ms: &mut f64| {
            for _ in 0..30 {
                let _ = engine.flush_to_snapshot(snap).expect("flush");
                for cmd_json in engine.drain_native_cmds() {
                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&cmd_json) {
                        if v.get("cmd").and_then(|c| c.as_str()) == Some("fetch") {
                            let cb = v
                                .get("cbId")
                                .or_else(|| v.get("callbackId"))
                                .and_then(|c| c.as_u64());
                            if let Some(cb) = cb {
                                engine.fire_callback(cb as u32, r#"{"status":503,"body":""}"#);
                            }
                        }
                    }
                }
                for (id, x, y, w, h) in engine.layout_callbacks_due() {
                    engine.dispatch_layout(id, x, y, w, h);
                }
                *now_ms += 50.0;
                let _ = engine.tick(*now_ms);
            }
            let _ = engine.flush_to_snapshot(snap).expect("final flush");
        };

        settle(&mut engine, &mut snap, &mut now_ms);
        let boot_ms = t_boot.elapsed().as_secs_f64() * 1000.0;

        let collect_texts = |snap: &Snapshot| -> Vec<String> {
            snap.paint_order()
                .into_iter()
                .filter_map(|id| snap.row::<exact_scene::Text>(id).map(|(_, t)| t.clone()))
                .filter(|t| !t.trim().is_empty())
                .collect()
        };

        let landing_texts = collect_texts(&snap);
        eprintln!(
            "BLUESKY LANDING ({:.1} ms): nodes={} texts={:?} logs={:?}",
            boot_ms,
            engine.node_count(),
            landing_texts,
            engine.logs()
        );
        assert!(
            landing_texts.iter().any(|t| t == "Create account"),
            "expected Create account on Bluesky landing; got {:?}",
            landing_texts
        );
        assert!(
            landing_texts.iter().any(|t| t == "Sign in"),
            "expected Sign in on Bluesky landing; got {:?}",
            landing_texts
        );

        // Tap Sign in (testId == signInButton)
        let sign_in_node = snap
            .paint_order()
            .into_iter()
            .find(|&id| {
                engine.node_meta(id).and_then(|m| m.test_id.as_deref()) == Some("signInButton")
            })
            .expect("signInButton node");
        engine.post(Event::Press { node: sign_in_node });
        assert_eq!(engine.run(), Verdict::Accepted);
        settle(&mut engine, &mut snap, &mut now_ms);
        let signin_texts = collect_texts(&snap);
        eprintln!(
            "BLUESKY SIGN IN: nodes={} texts={:?}",
            engine.node_count(),
            signin_texts
        );
        assert!(
            signin_texts.iter().any(|t| t.contains("Username or email")),
            "expected Username or email on Sign in screen; got {:?}",
            signin_texts
        );
        assert!(
            signin_texts.iter().any(|t| t.contains("Hosting provider")),
            "expected Hosting provider on Sign in screen; got {:?}",
            signin_texts
        );

        // Tap Go back
        let go_back_node = snap
            .paint_order()
            .into_iter()
            .find(|&id| {
                snap.takes_input(id)
                    && snap
                        .row::<exact_scene::Label>(id)
                        .is_some_and(|(_, l)| l == "Go back")
            })
            .expect("Go back node");
        engine.post(Event::Press { node: go_back_node });
        assert_eq!(engine.run(), Verdict::Accepted);
        settle(&mut engine, &mut snap, &mut now_ms);

        // Tap Create account (testId == createAccountButton)
        let create_node = snap
            .paint_order()
            .into_iter()
            .find(|&id| {
                engine.node_meta(id).and_then(|m| m.test_id.as_deref())
                    == Some("createAccountButton")
            })
            .expect("createAccountButton node");
        engine.post(Event::Press { node: create_node });
        assert_eq!(engine.run(), Verdict::Accepted);
        settle(&mut engine, &mut snap, &mut now_ms);
        let signup_texts = collect_texts(&snap);
        eprintln!(
            "BLUESKY CREATE ACCOUNT: nodes={} texts={:?}",
            engine.node_count(),
            signup_texts
        );
        assert!(
            signup_texts.iter().any(|t| t.contains("Step 1 of 3")),
            "expected Step 1 of 3 on Create account screen; got {:?}",
            signup_texts
        );
        assert!(
            signup_texts.iter().any(|t| t.contains("Bluesky Social")),
            "expected Bluesky Social on Create account screen; got {:?}",
            signup_texts
        );
    }
}
