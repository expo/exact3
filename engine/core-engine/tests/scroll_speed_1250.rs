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
