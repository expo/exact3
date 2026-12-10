#![cfg(exact_native)]
#[path = "navigation/presented_stack.rs"]
mod presented_stack;

use exact_kernel::{Kernel, NodeType, Op, PropId};
use exact_scene::*;

struct Mono;
impl exact_engine_api::StyledPlatform for Mono {
    fn measure(&self, r: &exact_engine_api::Measurement<'_>) -> exact_engine_api::Metrics {
        let size = r.runs.first().map_or(16., |run| run.style.font_size);
        exact_engine_api::Metrics::new(40., size * 1.25, size * 0.75)
    }
}
fn tables(attrs: &str, children: &str) -> Result<Tables, String> {
    route_tables("column", attrs, children)
}
fn route_tables(tag: &str, attrs: &str, children: &str) -> Result<Tables, String> {
    let source = format!(
        r#"routes nav
  home "/"
component App
  view
    main navigationKey="1" navigationBack="back"
      {tag} navigationKey="1" {attrs}
{children}"#
    );
    let plan = contract::compile(&source).map_err(|e| format!("{e:?}"))?;
    let kernel = exact_core_engine::project_static_kernel(&plan).unwrap();
    walk(&kernel, &Facts::default())
}

#[test]
fn navigation_scroll_can_follow_the_route_itself() {
    let t = route_tables("scroll", r#"id="body" navigationScroll="body" height=100"#, "").unwrap();
    let entry = t.items[0].children[0];
    assert_eq!(t.sides.chrome[&u64::from(entry)].0.scroll, entry);
}

#[test]
fn navigation_scroll_counts_a_route_and_child_with_the_same_id() {
    let error = route_tables(
        "scroll",
        r#"id="body" navigationScroll="body" height=100"#,
        "        scroll id=\"body\" height=100\n",
    )
    .unwrap_err();
    assert!(error.contains("navigationScroll `body` names 2 nodes"), "{error}");
}
#[test]
fn navigation_records_destinations_and_refuses_ambiguous_platform_intent() {
    let Href { node: _, external: _, destination_offset: _, destination_count: _ } =
        Href::default();
    let Chrome {
        node: _,
        bar: _,
        mode: _,
        large: _,
        scroll: _,
        header: _,
        title_offset: _,
        title_count: _,
    } = Chrome::default();
    let ViewportFit { node: _, cover: _ } = ViewportFit::default();
    let Covered { node: _, whole: _ } = Covered::default();
    let t = tables(
        "href=\"/detail\" viewport-fit=\"cover\" navigationBar=\"none\"",
        "        text \"Child\"\n",
    )
    .unwrap();
    assert_eq!(t.sides.hrefs.values().next().unwrap().1, "/detail");
    assert_eq!(t.sides.viewports.values().next().unwrap().0.cover, 1);
    assert!(t.sides.chrome.values().any(|(r, _)| r.mode == 1));
    for (attrs, name) in [
        ("href=\"relative\"", "href"),
        ("navigationBar=\"unknown\"", "navigationBar"),
        ("viewport-fit=\"unknown\"", "viewport-fit"),
    ] {
        assert!(tables(attrs, "        text \"Child\"\n").unwrap_err().contains(name));
    }
}

#[test]
fn gesture_side_table_projects_contract_dsl_raises_view_and_updates_incrementally() {
    let Gesture {
        node: _,
        style_mask: _,
        tx: _,
        ty: _,
        scale: _,
        rotate: _,
        opacity: _,
        height: _,
        spec_offset: _,
        spec_count: _,
    } = Gesture::default();
    let source = r#"component App:
  state open = true
  state detent = -220
  state h = 120
  action toggle:
    open = not open
  action closeSheet:
    detent = 0
    h = 64
  view:
    column:
      button press=toggle testId="toggle":
        text "Toggle"
      button press=closeSheet testId="close":
        text "Close"
      if open:
        column testId="sheet" translate=`0px ${detent}px` height=`${h}px` gesture="detents(translate, -220, -110, 0, resistance=0.2)":
          text "Sheet"
"#;
    let plan = contract::compile(source).expect("compile contract");
    let mut engine = exact_core_engine::CoreEngine::new(
        plan,
        1,
        exact_core_engine::HostInputs {
            viewport: exact_engine_api::Viewport { width: 390., height: 844., font: 16. },
            platform: Box::new(Mono),
            column: exact_kernel::style::metrics::column(),
        },
    )
    .unwrap();
    use exact_engine_api::Engine as _;
    engine.open("/").unwrap();
    let mut kernel = engine.style_snapshot().unwrap().into_kernel();
    let sheet_key = kernel.find_by_test_id("sheet")[0];
    let sheet_id = kernel.node_by_key(sheet_key).unwrap().id;
    let toggle_view = engine.style_snapshot().unwrap().find_by_test_id("toggle").unwrap();
    let close_view = engine.style_snapshot().unwrap().find_by_test_id("close").unwrap();

    let mut producer = Producer::new(1, 1).unwrap();
    let rev1 = producer.publish(&kernel, &Facts::default()).unwrap().unwrap();
    let mut snapshot = Snapshot::default();
    snapshot.apply(&rev1).unwrap();

    // Gesture row is atomically projected in Revision 1 with authored translate & raises View!
    let (row, spec) = snapshot.row::<Gesture>(sheet_id).expect("projected Gesture row");
    assert_eq!(row.node, sheet_id);
    assert_eq!(row.style_mask & 1, 1);
    assert_eq!(row.style_mask & (1 << 4), 1 << 4);
    assert_eq!(row.ty, -220.0);
    assert_eq!(row.height, 120.0);
    assert_eq!(spec, "detents(translate, -220, -110, 0, resistance=0.2)");
    assert_eq!(snapshot.tier(sheet_id, Host::Uikit), Some(Tier::View));
    producer
        .acknowledge(&Acknowledgement {
            session: 1,
            revision: rev1.header.revision,
            generation: 1,
            ..Acknowledgement::default()
        })
        .unwrap();

    let mut batch = 1u64;
    let sync = |dst: &mut Kernel, src: &Kernel, batch: &mut u64| {
        let mut ops = Vec::new();
        let old_ids: std::collections::BTreeSet<u32> =
            dst.preorder_where(&dst.roots(), |_, _| true).into_iter().collect();
        let new_order = src.preorder_where(&src.roots(), |_, _| true);
        let new_ids: std::collections::BTreeSet<u32> = new_order.iter().copied().collect();
        for &id in &new_order {
            let n = src.node(id).unwrap();
            let existed = old_ids.contains(&id);
            if !existed {
                ops.push(Op::CreateView { id, node_type: n.node_type });
            }
            if !existed || dst.node(id).is_none_or(|o| o.style != n.style) {
                ops.push(Op::SetStyle { id, patch: Box::new(n.style.clone()) });
            }
            for (prop, val) in n.props.iter() {
                if !existed || dst.node(id).and_then(|o| o.props.get(prop)) != Some(val) {
                    ops.push(Op::SetProp { id, prop, value: val.clone() });
                }
            }
        }
        for &id in &new_order {
            let children = src.node(id).unwrap().children();
            if !old_ids.contains(&id) || dst.node(id).is_none_or(|o| o.children() != children) {
                ops.push(Op::SetChildren { id, children });
            }
        }
        for &id in &old_ids {
            if !new_ids.contains(&id)
                && dst.node(id).and_then(|n| n.parent).is_none_or(|p| new_ids.contains(&p))
            {
                ops.push(Op::DestroyView { id });
            }
        }
        if !ops.is_empty() {
            *batch += 1;
            let root = src.roots().first().copied().unwrap_or(1);
            dst.apply(root, *batch, &ops).unwrap();
        }
    };

    // Authored translate update emits an incremental Gesture row delta (two-way state sync!).
    engine.post(exact_engine_api::Event::Press { node: close_view });
    engine.run();
    let next2 = engine.style_snapshot().unwrap().into_kernel();
    sync(&mut kernel, &next2, &mut batch);
    let rev2 = producer.publish(&kernel, &Facts::default()).unwrap().unwrap();
    assert_eq!(rev2.header.whole, 0);
    assert!(!rev2.gestures.is_empty(), "expected incremental Gesture style update");
    snapshot.apply(&rev2).unwrap();
    let (row2, _) = snapshot.row::<Gesture>(sheet_id).expect("updated Gesture row");
    assert_eq!(row2.ty, 0.0);
    assert_eq!(row2.height, 64.0);
    producer
        .acknowledge(&Acknowledgement {
            session: 1,
            revision: rev2.header.revision,
            generation: 1,
            ..Acknowledgement::default()
        })
        .unwrap();

    // Unmount via kernel commit: incremental Revision 3 cleanly removes the sheet & Gesture row.
    engine.post(exact_engine_api::Event::Press { node: toggle_view });
    engine.run();
    let next3 = engine.style_snapshot().unwrap().into_kernel();
    sync(&mut kernel, &next3, &mut batch);
    let rev3 = producer.publish(&kernel, &Facts::default()).unwrap().unwrap();
    assert_eq!(rev3.header.whole, 0);
    snapshot.apply(&rev3).unwrap();
    assert!(snapshot.row::<Gesture>(sheet_id).is_none());
}

#[test]
fn navigation_scroll_without_a_mounted_match_has_no_target() {
    let t = tables(
        r#"navigationScroll="body""#,
        concat!(
            "        if top(nav).url != \"/\"\n",
            "          scroll id=\"body\" height=100\n",
            "        else\n",
            "          text \"Loading\"\n",
        ),
    )
    .unwrap();
    let entry = t.items[0].children[0];
    assert_eq!(t.sides.chrome[&u64::from(entry)].0.scroll, 0);
}

#[test]
fn a_live_node_zero_does_not_supply_an_absent_navigation_scroll() {
    let mut kernel = scroll_fixture(0, 0);
    kernel
        .apply(
            0,
            2,
            &[Op::CreateView { id: 0, node_type: NodeType::ScrollView }, children(1, &[2, 0])],
        )
        .unwrap();
    let tables = walk(&kernel, &Facts::default()).unwrap();
    assert!(tables.items.iter().any(|item| item.node.node == 0));
    assert_eq!(tables.sides.chrome[&2].0.scroll, 0);
}

#[test]
fn navigation_scroll_still_refuses_duplicates_and_non_scrollers() {
    for (children, refusal) in [
        (
            concat!(
                "        scroll id=\"body\" height=100\n",
                "        scroll id=\"body\" height=100\n"
            ),
            "names 2 nodes in its route",
        ),
        ("        text \"Body\" id=\"body\"\n", "is not a scroll node"),
    ] {
        let error = tables(r#"navigationScroll="body""#, children).unwrap_err();
        assert!(error.contains("navigationScroll `body`") && error.contains(refusal), "{error}");
    }
}

fn prop(id: u32, prop: PropId, value: &str) -> Op {
    Op::SetProp { id, prop, value: value.into() }
}

fn children(id: u32, children: &[u32]) -> Op {
    Op::SetChildren { id, children: children.to_vec() }
}

fn scroll_fixture(other_routes: u32, filler: u32) -> Kernel {
    let mut kernel = Kernel::with_monospace();
    let mut ops = (1..=6)
        .map(|id| Op::CreateView {
            id,
            node_type: if id == 4 || id == 6 { NodeType::ScrollView } else { NodeType::View },
        })
        .collect::<Vec<_>>();
    let mut routes = vec![2];
    for route in 7..7 + other_routes {
        ops.push(Op::CreateView { id: route, node_type: NodeType::ScrollView });
        ops.push(prop(route, PropId::Id, "unrelated"));
        ops.push(prop(route, PropId::NavigationScroll, "unrelated"));
        routes.push(route);
    }
    let mut contents = vec![4];
    for id in 7 + other_routes..7 + other_routes + filler {
        ops.push(Op::CreateView { id, node_type: NodeType::View });
        contents.push(id);
    }
    ops.extend([
        Op::AttachRoot { id: 1 },
        children(1, &routes),
        children(2, &[3]),
        children(3, &contents),
        children(5, &[6]),
        prop(2, PropId::NavigationScroll, "body"),
        prop(4, PropId::Id, "elsewhere"),
        prop(6, PropId::Id, "body"),
    ]);
    kernel.apply(0, 1, &ops).unwrap();
    kernel
}

fn same_scroll(held: &Snapshot, fresh: &Tables, target: u32) -> Result<(), String> {
    let current = held.row::<Chrome>(2).ok_or("missing published chrome")?;
    let expected = &fresh.sides.chrome[&2];
    if expected.0.scroll == target && current == expected {
        Ok(())
    } else {
        Err(format!(
            "published scroll {}, fresh {}, expected {target}",
            current.0.scroll, expected.0.scroll
        ))
    }
}

fn acknowledge(producer: &mut Producer, held: &mut Snapshot, revision: &Revision) {
    held.apply(revision).unwrap();
    let h = revision.header;
    producer.acknowledge(&Acknowledgement::new(h.session, h.revision, h.generation)).unwrap();
}

#[test]
fn changing_an_unmatched_id_publishes_no_rows_under_a_projected_header() {
    let facts = Facts::default();
    let mut kernel = scroll_fixture(1, 0);
    kernel
        .apply(
            0,
            2,
            &[
                Op::CreateView { id: 8, node_type: NodeType::View },
                Op::CreateView { id: 9, node_type: NodeType::Text },
                children(2, &[8, 3]),
                children(8, &[9]),
                prop(8, PropId::SemanticTag, "header"),
                prop(9, PropId::AccessibilityRole, "heading"),
                prop(9, PropId::Text, "Title"),
                // A route has a navigation key and an outlet that names Back holds it, as the
                // compiler names the root's; its header is the bar's.
                prop(1, PropId::NavigationBack, "back"),
                prop(2, PropId::NavigationKey, "1"),
            ],
        )
        .unwrap();
    let mut producer = Producer::new(1, 1).unwrap();
    let mut held = Snapshot::default();
    let first = producer.publish(&kernel, &facts).unwrap().unwrap();
    acknowledge(&mut producer, &mut held, &first);
    assert!(held.row::<Covered>(8).is_some());

    kernel.apply(0, 3, &[prop(4, PropId::Id, "still-unmatched")]).unwrap();
    let publication = producer.publish(&kernel, &facts).unwrap();
    let covered = publication.as_ref().map_or(0, |revision| revision.covered.len());
    assert_eq!((usize::from(publication.is_some()), covered), (0, 0));
    assert_eq!(producer.snapshot().tables(), walk(&kernel, &facts).unwrap());

    for (stamp, mode, covered) in [(4, "none", false), (5, "auto", true)] {
        kernel.apply(0, stamp, &[prop(2, PropId::NavigationBar, mode)]).unwrap();
        let revision = producer.publish(&kernel, &facts).unwrap().unwrap();
        acknowledge(&mut producer, &mut held, &revision);
        assert_eq!(held.row::<Covered>(8).is_some(), covered);
        assert_eq!(held.tables(), walk(&kernel, &facts).unwrap());
    }
}

#[test]
fn acknowledged_navigation_scroll_matches_the_fresh_walk_after_each_change() {
    let mut findings = Vec::new();
    let facts = Facts::default();
    for (routes, filler) in [(1, 1), (8, 8)] {
        let mut contents = vec![4];
        contents.extend(7 + routes..7 + routes + filler);
        let mut mounted = contents.clone();
        mounted.push(5);
        let label = |name: &str| prop(4, PropId::Id, name);
        for (stage, setup, update, old_target, target) in [
            ("id becomes body", None, label("body"), 0, 4),
            ("id leaves body", Some(label("body")), label("elsewhere"), 4, 0),
            ("mount a subtree", None, children(3, &mounted), 0, 6),
            ("unmount a subtree", Some(children(3, &mounted)), children(3, &contents), 6, 0),
        ] {
            let mut kernel = scroll_fixture(routes, filler);
            if let Some(op) = setup {
                kernel.apply(0, 2, &[op]).unwrap();
            }
            let mut producer = Producer::new(1, 1).unwrap();
            let mut held = Snapshot::default();
            let first = producer.publish(&kernel, &facts).unwrap().unwrap();
            acknowledge(&mut producer, &mut held, &first);
            same_scroll(&held, &walk(&kernel, &facts).unwrap(), old_target).unwrap();

            let receipt = kernel.apply(0, 3, &[update]).unwrap();
            assert!(!receipt.touched.contains(&kernel.node(2).unwrap().key), "{stage}");
            let fresh = walk(&kernel, &facts).unwrap();
            let mut seed = held.clone();
            if let Some(revision) = producer.publish(&kernel, &facts).unwrap() {
                assert_eq!(revision.header.whole, 0);
                acknowledge(&mut producer, &mut held, &revision);
                let mut omitted = revision;
                omitted.chrome.retain(|row| row.node != 2);
                seed.apply(&omitted).unwrap();
            }
            let refusal = same_scroll(&seed, &fresh, target).expect_err("omitted chrome update");
            eprintln!("{stage}: {refusal}");
            if let Err(why) = same_scroll(&held, &fresh, target) {
                findings.push(format!("{routes} routes, {stage}: {why}"));
            }
        }
    }
    assert!(findings.is_empty(), "{}", findings.join("\n"));
}

#[test]
fn a_refused_or_aborted_scroll_publication_preserves_the_presented_target() {
    let facts = Facts::default();
    let mut kernel = scroll_fixture(1, 0);
    kernel.apply(0, 2, &[prop(4, PropId::Id, "body")]).unwrap();
    let mut producer = Producer::new(1, 1).unwrap();
    let mut held = Snapshot::default();
    let first = producer.publish(&kernel, &facts).unwrap().unwrap();
    acknowledge(&mut producer, &mut held, &first);
    let before = held.tables();
    let header = producer.snapshot().header;

    kernel.apply(0, 3, &[children(3, &[4, 5])]).unwrap();
    let error = producer.publish(&kernel, &facts).unwrap_err();
    assert!(error.contains("navigationScroll `body` names 2 nodes"), "{error}");
    assert_eq!(producer.snapshot().tables(), before);
    assert_eq!(producer.snapshot().header, header);

    kernel.apply(0, 4, &[children(3, &[4]), prop(4, PropId::Id, "elsewhere")]).unwrap();
    let mut rejected = producer.publish(&kernel, &facts).unwrap().unwrap();
    rejected.header.base = 0;
    assert!(held.apply(&rejected).unwrap_err().contains("does not follow the held"));
    assert_eq!(held.tables(), before);
    producer.refused();
    let recovered = producer.publish(&kernel, &facts).unwrap().unwrap();
    assert_eq!(recovered.header.whole, 1);
    acknowledge(&mut producer, &mut held, &recovered);
    same_scroll(&held, &walk(&kernel, &facts).unwrap(), 0).unwrap();
}
