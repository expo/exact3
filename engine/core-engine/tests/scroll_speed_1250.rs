//! W1 tests for LLP 1250.000 D3 (`scroll_quiet_interval`) and D4 (`revision.replaces` row pairing).
use exact_core_engine::{CoreEngine, HostInputs};
use exact_engine_api::*;
use exact_scene::Table;

struct Fixed;
impl StyledPlatform for Fixed {
    fn measure(&self, _: &exact_scene::text::Measurement<'_>) -> Metrics {
        Metrics::new(40., 16., 12.)
    }
}

fn boot(source: &str) -> (CoreEngine, u32) {
    let plan = contract::compile(source).unwrap();
    let host = HostInputs {
        viewport: Viewport {
            width: 320.,
            height: 200.,
            font: 16.,
        },
        platform: Box::new(Fixed),
        column: exact_kernel_style::style::metrics::Column::Web,
    };
    let mut engine = CoreEngine::new(&plan, 1, host).unwrap();
    #[cfg(not(target_os = "android"))]
    engine.set_row_pairs(Some(exact_core_engine::RowPairConfig::DEFAULT));
    engine.open("/").unwrap();
    let rev = engine
        .take_revision()
        .unwrap()
        .expect("initial whole revision");
    let h = rev.header;
    assert_eq!(
        engine.acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)),
        Verdict::Accepted
    );
    let Ok(Answered::Node(Some(list_node))) = engine.sync(Question::Find {
        test_id: "list".into(),
    }) else {
        panic!("list node not found");
    };
    (engine, list_node)
}

fn scroll_and_take(engine: &mut CoreEngine, node: u32, motion: ScrollMotion) -> Option<Revision> {
    engine.post(Event::Scroll {
        node,
        motion,
        position: None,
    });
    assert_eq!(engine.run(), Verdict::Accepted);
    let rev = engine.take_revision().unwrap();
    if let Some(r) = &rev {
        let h = r.header;
        assert_eq!(
            engine.acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)),
            Verdict::Accepted
        );
    }
    rev
}

const VIRTUAL_LIST: &str = r#"
component App
  state rows = range(80)
  view
    column width="100%" height="100%"
      list id="messages" virtualized=true listStyle="none" estimated-item-height=40 testId="list" width="100%" height=200
        for i in rows key=`r${i}`
          row width="100%" height=40
            text `Row ${i}` font-size=16
"#;

#[test]
fn row_replaces_pairs_retiring_and_entering_virtual_list_rows() {
    let (mut engine, list_node) = boot(VIRTUAL_LIST);
    // Initial scroll at offset 0 settles the mounted overscan window `[0..10]` (height=200, pitch=40).
    let _ = scroll_and_take(&mut engine, list_node, ScrollMotion::Offset(0.));
    // Scroll down by 400 pt (10 rows): rows retire from the top and fresh rows enter at the bottom.
    let delta = scroll_and_take(&mut engine, list_node, ScrollMotion::Offset(400.))
        .expect("delta revision");
    assert_eq!(delta.header.whole, 0, "scroll delta must be incremental");
    assert!(
        !delta.replaces.is_empty(),
        "CoreEngine must emit revision.replaces pairing retiring and entering list rows (LLP 1250.000 D4)"
    );
    let removed_nodes: std::collections::BTreeSet<u32> = delta
        .removals
        .iter()
        .filter(|r| r.table == Table::Node as u32)
        .map(|r| r.key as u32)
        .collect();
    let created_nodes: std::collections::BTreeSet<u32> =
        delta.nodes.iter().map(|n| n.node).collect();
    let mut seen_from = std::collections::BTreeSet::new();
    let mut seen_to = std::collections::BTreeSet::new();
    for pair in &delta.replaces {
        assert!(
            removed_nodes.contains(&pair.from),
            "replaces.from ({}) must be removed in the same revision",
            pair.from
        );
        assert!(
            created_nodes.contains(&pair.node),
            "replaces.node ({}) must be created in the same revision",
            pair.node
        );
        assert!(
            seen_from.insert(pair.from),
            "replaces.from must be one-to-one"
        );
        assert!(
            seen_to.insert(pair.node),
            "replaces.node must be one-to-one"
        );
    }
}

#[test]
fn scroll_quiet_returns_bounded_interval_for_settled_list_and_respects_follow_end() {
    let (mut engine, list_node) = boot(VIRTUAL_LIST);
    let _ = scroll_and_take(&mut engine, list_node, ScrollMotion::Offset(600.));
    let (lo, hi) = engine
        .scroll_quiet_interval(list_node)
        .expect("settled middle list window must expose a non-empty quiet interval");
    assert!(
        lo < 600.0 && 600.0 < hi,
        "quiet interval ({lo}..{hi}) must enclose current settled offset 600"
    );
    assert!(
        hi - lo > 100.0,
        "quiet interval ({lo}..{hi}) must provide meaningful travel headroom"
    );

    // A list with scrollFollowEnd=true must clamp `hi` away from the bottom follow-end threshold.
    let follow_end_src = VIRTUAL_LIST.replace(
        "estimated-item-height=40",
        "estimated-item-height=40 scrollFollowEnd=true",
    );
    let (mut fe_engine, fe_node) = boot(&follow_end_src);
    let _ = scroll_and_take(&mut fe_engine, fe_node, ScrollMotion::Offset(2999.));
    if let Some((_, fe_hi)) = fe_engine.scroll_quiet_interval(fe_node) {
        assert!(
            fe_hi <= 2998.0 + 1e-6,
            "follow_end quiet interval hi ({fe_hi}) must not hide the bottom edge"
        );
    }
}

#[test]
fn directional_refills_grow_gradually_and_keep_fast_fling_coverage() {
    let (mut engine, list) = boot(VIRTUAL_LIST);
    let _ = scroll_and_take(&mut engine, list, 0.);
    let _ = scroll_and_take(&mut engine, list, 400.);
    // A 200-point viewport retains a 130-point guard. Rows round the
    // requested buffer out by less than one 40-point row at each edge.
    for (step, ahead) in [(92., 204.), (120., 267.), (160., 300.), (300., 405.)] {
        for direction in [1., -1.] {
            let _ = scroll_and_take(&mut engine, list, 800.);
            let at = 800. + step * direction;
            let _ = scroll_and_take(&mut engine, list, at);
            let (lo, hi) = engine.scroll_quiet_interval(list).unwrap();
            let (front, back) = if direction > 0. {
                (hi - at, at - lo)
            } else {
                (at - lo, hi - at)
            };
            let buffer = front + 130.;
            assert!(
                (ahead - 1.0..ahead + 40.).contains(&buffer),
                "step {step} direction {direction} mounted {buffer} points ahead"
            );
            assert!((70.0..110.).contains(&back), "trailing guard changed");
        }
    }
}

#[test]
fn a_stationary_pane_keeps_measured_rows_through_a_small_height_change() {
    let source = VIRTUAL_LIST
        .replace("height=200", "height=\"100%\"")
        .replace("row width=", "row testId=`row-${i}` width=");
    let (mut engine, list) = boot(&source);
    let _ = scroll_and_take(&mut engine, list, 0.);
    let row = |engine: &mut CoreEngine, index: usize| {
        let Ok(Answered::Node(id)) = engine.sync(Question::Find {
            test_id: format!("row-{index}"),
        }) else {
            panic!("failed to query row {index}")
        };
        id
    };
    let last = row(&mut engine, 9).expect("ten rows at height 200");
    let resize = |engine: &mut CoreEngine, height| {
        assert_eq!(
            engine.resize(Viewport {
                height,
                width: 320.,
                font: 16.
            }),
            Verdict::Accepted
        );
        if let Some(rev) = engine.take_revision().unwrap() {
            let h = rev.header;
            assert_eq!(
                engine.acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)),
                Verdict::Accepted
            );
        }
        scroll_and_take(engine, list, 0.)
    };
    for h in [180., 160., 200., 160.] {
        let delta = resize(&mut engine, h);
        assert_eq!(row(&mut engine, 9), Some(last), "remounted tail at {h}");
        assert_eq!(row(&mut engine, 10), None, "overscan grew at {h}");
        let (_, hi) = engine.scroll_quiet_interval(list).expect("settled window");
        let live_height = f64::from(h);
        assert!(
            (hi - (400. - live_height * 1.65)).abs() < 1e-6,
            "wrong bounds at {h}"
        );
        if let Some(revision) = delta {
            assert!(!revision
                .removals
                .iter()
                .any(|r| r.table == Table::Node as u32));
        }
    }
    let _ = resize(&mut engine, 80.);
    assert!(row(&mut engine, 9).is_none(), "unbounded retained tail");
    assert!(row(&mut engine, 3).is_some());
    assert!(row(&mut engine, 4).is_none());
    let _ = resize(&mut engine, 200.);
    let _ = resize(&mut engine, 160.);
    assert!(row(&mut engine, 9).is_some());
    let _ = scroll_and_take(&mut engine, list, 40.);
    assert!(row(&mut engine, 8).is_some());
    assert!(row(&mut engine, 9).is_none(), "motion kept the larger band");
}

#[test]
fn worker_prepares_the_first_visible_band_before_publication() {
    let source = VIRTUAL_LIST.replace("height=200", "height=880");
    for prepare in [false, true] {
        let plan = contract::compile(&source).unwrap();
        let mut engine = CoreEngine::new(
            &plan,
            1,
            HostInputs {
                viewport: Viewport {
                    width: 320.,
                    height: 880.,
                    font: 16.,
                },
                platform: Box::new(Fixed),
                column: exact_kernel_style::style::metrics::Column::Web,
            },
        )
        .unwrap();
        engine.open("/").unwrap();
        if prepare {
            engine.prepare_list_viewports().unwrap();
        }
        let first = engine.take_revision().unwrap().unwrap();
        let text = String::from_utf8_lossy(&first.utf8);
        assert_eq!(
            text.contains("Row 21"),
            prepare,
            "first screen must include its bottom row"
        );
        assert!(!text.contains("Row 79"), "mounted all rows");
        engine.prepare_list_viewports().unwrap();
        assert!(engine.take_revision().unwrap().is_none());
    }
}

#[test]
fn derived_row_estimate_sets_the_extent_of_unmeasured_rows() {
    fn mounted(engine: &mut CoreEngine, id: &str) -> bool {
        let Answered::Node(node) = engine.sync(Question::Find { test_id: id.into() }).unwrap()
        else {
            panic!("expected a node lookup");
        };
        node.is_some()
    }

    let source = include_str!("../../core-plan/tests/fixtures/row-estimate.contract");
    let literal = source.replace("estimated-item-height=pitch", "estimated-item-height=40");
    for app in [&literal, source] {
        let (mut engine, list) = boot(app);
        assert!(mounted(&mut engine, "row-0"));
        assert!(!mounted(&mut engine, "row-79"));
        for (motion, offset, present, absent) in [
            (ScrollMotion::Offset(600.), 600., "row-15", "row-79"),
            (ScrollMotion::End, 3000., "row-79", "row-15"),
        ] {
            scroll_and_take(&mut engine, list, motion).expect("window change");
            let Cause::Event(Event::Scroll {
                position: Some(pos),
                ..
            }) = engine.turns(0).last().unwrap().cause
            else {
                panic!("missing scroll position");
            };
            assert_eq!((pos.offset, pos.maximum), (offset, 3000.));
            assert!(mounted(&mut engine, present));
            assert!(!mounted(&mut engine, absent));
        }
    }
}
