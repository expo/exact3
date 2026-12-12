use exact_engine_api::{Acknowledgement, Engine, Verdict, Viewport};
use exact_plan::Plan;
use exact_scene::{Snapshot, Text};

const VIEWPORT: Viewport = Viewport {
    width: 320.,
    height: 640.,
    font: 16.,
};

/// A grid measurer: half the size per character, one size a line.
fn host(viewport: Viewport) -> exact_core_engine::HostInputs {
    struct Grid;
    impl exact_engine_api::StyledPlatform for Grid {
        fn measure(&self, r: &exact_scene::text::Measurement<'_>) -> exact_engine_api::Metrics {
            let width = match r.width {
                exact_scene::text::AxisOffer::Definite(w) => w,
                exact_scene::text::AxisOffer::MinContent => 0.,
                exact_scene::text::AxisOffer::MaxContent => f32::INFINITY,
            };
            let text: String = r.runs.iter().map(|run| run.text.as_ref()).collect();
            let size = r.runs[0].style.font_size;
            let advance = size / 2.;
            let wrap = ((width / advance).floor() as usize).max(1);
            let (mut widest, mut lines) = (0, 0);
            for line in text.split('\n') {
                let n = line.chars().count();
                widest = widest.max(n.min(wrap));
                lines += n.max(1).div_ceil(wrap);
            }
            exact_engine_api::Metrics::new(
                (advance * widest as f32).min(width),
                size * lines as f32,
                size - size / 4.,
            )
        }
    }
    exact_core_engine::HostInputs {
        viewport,
        platform: Box::new(Grid),
        column: exact_kernel_style::style::metrics::Column::Web,
    }
}

#[test]
fn a_host_presents_hello_and_can_refuse_its_frozen_revision() {
    let hello = include_str!("../../../apps/hello/app.contract");
    let plan = Plan::decode(&contract::compile(hello).unwrap().encode()).unwrap();
    let mut engine = exact_core_engine::CoreEngine::new(&plan, 1, host(VIEWPORT)).unwrap();
    assert_eq!(engine.open("/").unwrap(), "/");
    let revision = engine.take_revision().unwrap().unwrap();
    let header = revision.header;
    let receipt = Acknowledgement::new(header.session, header.revision, header.generation);
    assert!(engine.take_revision().unwrap().is_none());
    assert_eq!(engine.refuse(receipt), Verdict::Accepted);
    let whole = engine.take_revision().unwrap().unwrap();
    assert!(whole.header.revision > header.revision);
    assert_eq!(whole.header.whole, 1);
    assert_eq!(engine.acknowledge(receipt), Verdict::OutOfOrder);
    let mut scene = Snapshot::default();
    scene.apply(&whole).unwrap();
    let node = scene.tables().roots[0];
    assert_eq!(scene.row::<Text>(node).unwrap().1, "Hello world");
}

/// Twelve characters of 3 million points, a size inside the range of a font size: one
/// line where the offer holds them, and twelve lines, 36 million points and past the
/// solvers' range, where it holds one.
const TALL: &str = "component App\n  view\n    text \"abcdefghijkl\" font-size=3000000\n";

fn sample(width: f32) -> Viewport {
    Viewport { width, ..VIEWPORT }
}

fn hello() -> Plan {
    contract::compile(include_str!("../../../apps/hello/app.contract")).unwrap()
}

fn received(engine: &mut impl Engine, scene: &mut Snapshot) -> Acknowledgement {
    let revision = engine.take_revision().unwrap().unwrap();
    scene.apply(&revision).unwrap();
    receipt(revision.header)
}

#[test]
fn plain_text_with_selection_and_outline_disabled_keeps_its_scene() {
    let render = |style: &str| {
        let source =
            format!("component App:\n  view:\n    text \"Hello\" testId=\"hello\" {style}\n");
        let plan = contract::compile(&source).unwrap();
        let mut engine = exact_core_engine::CoreEngine::new(&plan, 1, host(VIEWPORT)).unwrap();
        engine.open("/").unwrap();
        let mut scene = Snapshot::default();
        received(&mut engine, &mut scene);
        assert_eq!(
            scene.row::<Text>(scene.tables().roots[0]).unwrap().1,
            "Hello"
        );
        scene
    };
    let bare = render("");
    for style in ["outline-style=\"none\"", "user-select=\"none\""] {
        assert_eq!(render(style).tables(), bare.tables(), "{style}");
    }
}

fn receipt(h: exact_scene::Header) -> Acknowledgement {
    Acknowledgement::new(h.session, h.revision, h.generation)
}

#[test]
fn optional_display_reflows_the_panel_on_show_and_hide() {
    use exact_engine_api::Event;
    let plan = contract::compile(include_str!(
        "../../core-plan/tests/fixtures/optional-display.contract"
    ))
    .unwrap();
    let mut engine = exact_core_engine::CoreEngine::new(&plan, 1, host(VIEWPORT)).unwrap();
    engine.open("/").unwrap();
    let mut scene = Snapshot::default();
    let mut check = |engine: &mut exact_core_engine::CoreEngine, y, label: &str| {
        let ack = received(engine, &mut scene);
        assert_eq!(engine.acknowledge(ack), Verdict::Accepted);
        let root = scene.item(scene.tables().roots[0]).unwrap();
        assert_eq!(scene.item(root.children[1]).unwrap().node.y, y);
        assert_eq!(scene.row::<Text>(root.children[3]).unwrap().1, label);
        [root.children[1], root.children[2]]
    };
    let buttons = check(&mut engine, 0., "hidden");
    for (node, y, label) in [(buttons[0], 24., "shown"), (buttons[1], 0., "hidden")] {
        assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
        assert_eq!(engine.run(), Verdict::Accepted);
        assert_eq!(check(&mut engine, y, label), buttons);
    }
}

#[test]
fn host_acknowledges_the_taken_image_and_gets_the_suffix_afterward() {
    let plan = hello();
    let mut engine = exact_core_engine::CoreEngine::new(&plan, 1, host(VIEWPORT)).unwrap();
    let mut scene = Snapshot::default();
    engine.open("/").unwrap();
    let first = received(&mut engine, &mut scene);
    assert_eq!(engine.resize(sample(20.)), Verdict::Accepted);
    assert_eq!(engine.resize(sample(40.)), Verdict::Accepted);
    assert!(engine.take_revision().unwrap().is_none());
    assert_eq!(
        engine.acknowledge(Acknowledgement::new(2, first.revision, 1)),
        Verdict::WrongSession
    );
    assert_eq!(
        engine.acknowledge(Acknowledgement::new(
            1,
            first.revision,
            first.generation + 1
        )),
        Verdict::StaleGeneration
    );
    assert_eq!(engine.acknowledge(first), Verdict::Accepted);
    assert_eq!(engine.acknowledge(first), Verdict::Accepted);
    let next = engine.take_revision().unwrap().unwrap();
    assert_eq!(next.header.base, first.revision);
    assert_eq!(next.header.whole, 0);
    scene.apply(&next).unwrap();
    assert_eq!(engine.acknowledge(receipt(next.header)), Verdict::Accepted);
    assert_eq!(engine.acknowledge(first), Verdict::OutOfOrder);
    assert_eq!(engine.refuse(first), Verdict::OutOfOrder);
    assert!(engine.take_revision().unwrap().is_none());

    let mut cold = exact_core_engine::CoreEngine::new(&plan, 1, host(sample(40.))).unwrap();
    cold.open("/").unwrap();
    let mut fresh = Snapshot::default();
    received(&mut cold, &mut fresh);
    assert_eq!(scene.tables(), fresh.tables());
}

#[test]
fn host_refusal_after_a_later_turn_keeps_the_latest_committed_reader() {
    let plan = hello();
    let mut engine = exact_core_engine::CoreEngine::new(&plan, 1, host(VIEWPORT)).unwrap();
    engine.open("/").unwrap();
    let mut scene = Snapshot::default();
    let first = received(&mut engine, &mut scene);
    assert_eq!(engine.acknowledge(first), Verdict::Accepted);
    assert_eq!(engine.resize(sample(20.)), Verdict::Accepted);
    let refused = receipt(engine.take_revision().unwrap().unwrap().header);
    assert_eq!(engine.resize(sample(32.)), Verdict::Accepted);
    assert_eq!(engine.resize(sample(f32::NAN)), Verdict::AppRefused);
    assert_eq!(engine.refuse(refused), Verdict::Accepted);
    assert_eq!(engine.acknowledge(first), Verdict::OutOfOrder);
    assert_eq!(engine.refuse(refused), Verdict::OutOfOrder);
    assert_eq!(engine.resize(sample(40.)), Verdict::Accepted);
    let whole = engine.take_revision().unwrap().unwrap();
    assert_eq!(whole.header.whole, 1);
    assert!(whole.header.revision > refused.revision);
    assert_eq!(engine.acknowledge(refused), Verdict::OutOfOrder);
    scene.apply(&whole).unwrap();
    assert_eq!(engine.acknowledge(receipt(whole.header)), Verdict::Accepted);
    assert!(engine.take_revision().unwrap().is_none());

    let mut cold = exact_core_engine::CoreEngine::new(&plan, 1, host(sample(40.))).unwrap();
    cold.open("/").unwrap();
    let mut fresh = Snapshot::default();
    received(&mut cold, &mut fresh);
    assert_eq!(scene.tables(), fresh.tables());
}

#[test]
fn display_includes_distinguishes_substrings_from_list_members() {
    use exact_engine_api::Event;
    let plan = contract::compile(
        r#"component App:
  state filter = "friends"
  state tags = ["friend", "work"]
  action toggle:
    filter = (filter == "friends" ? "work" : "friends")
  view:
    column:
      view height=24 display=(filter.includes("friend") ? "flex" : "none")
      view height=36 display=(tags.includes(filter) ? "flex" : "none")
      button "Toggle" press=toggle
"#,
    )
    .unwrap();
    let mut engine = exact_core_engine::CoreEngine::new(&plan, 1, host(VIEWPORT)).unwrap();
    engine.open("/").unwrap();
    let mut scene = Snapshot::default();
    let mut check = |engine: &mut exact_core_engine::CoreEngine, y| {
        let ack = received(engine, &mut scene);
        assert_eq!(engine.acknowledge(ack), Verdict::Accepted);
        let root = scene.item(scene.tables().roots[0]).unwrap();
        let button = root.children[2];
        assert_eq!(scene.item(button).unwrap().node.y, y);
        button
    };
    let node = check(&mut engine, 24.);
    for y in [36., 24.] {
        assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
        assert_eq!(engine.run(), Verdict::Accepted);
        assert_eq!(check(&mut engine, y), node);
    }
}

#[test]
fn host_cold_route_refusal_keeps_the_session_unopened() {
    let source = "routes nav\n  tab home \"/\"\n    post \"/p/:id\"\n\ncomponent App\n  view\n    text \"home\"\n";
    let plan = contract::compile(source).unwrap();
    let mut engine = exact_core_engine::CoreEngine::new(&plan, 1, host(VIEWPORT)).unwrap();
    assert_eq!(
        engine.open("/missing").unwrap_err().reason,
        exact_location::Reason::UnknownRoute
    );
    assert_eq!(engine.url(), "");
    assert!(engine.take_revision().unwrap().is_none());
    assert!(engine.turns(0).is_empty());

    assert_eq!(engine.open("/p/7").unwrap(), "/p/7");
    let mut scene = Snapshot::default();
    let shown = received(&mut engine, &mut scene);
    assert_eq!(engine.acknowledge(shown), Verdict::Accepted);
    assert_eq!(
        scene
            .entries()
            .iter()
            .map(|(_, url)| url.as_str())
            .collect::<Vec<_>>(),
        ["/", "/p/7"]
    );
    assert!(engine.open("/missing").is_err());
    assert_eq!(engine.url(), "/p/7");
    assert!(engine.take_revision().unwrap().is_none());
    assert_eq!(engine.open("/").unwrap(), "/");
    let update = received(&mut engine, &mut scene);
    assert_eq!(engine.acknowledge(update), Verdict::Accepted);
    assert_eq!(scene.entries().last().unwrap().1, "/");
    assert!(engine.take_revision().unwrap().is_none());
}

#[test]
fn host_bounded_input_drains_in_order_without_effects() {
    use exact_engine_api::{Answered, Deadlines, Event, Question};
    let plan = hello();
    let mut engine = exact_core_engine::CoreEngine::new(&plan, 1, host(VIEWPORT)).unwrap();
    engine.open("/").unwrap();
    for step in 0..16 {
        assert_eq!(
            engine.post(Event::Clock {
                by_ms: Some(f64::from(step))
            }),
            Verdict::Queued
        );
    }
    assert_eq!(engine.post(Event::Back), Verdict::QueueFull);
    assert_eq!(
        engine.sync(Question::Find {
            test_id: "missing".into()
        }),
        Ok(Answered::Node(None))
    );
    let turns = engine.turns(1);
    assert_eq!(turns.len(), 16);
    for (step, turn) in turns.into_iter().enumerate() {
        assert_eq!(turn.index, step as u64 + 1);
        assert_eq!(
            turn.cause,
            exact_engine_api::Cause::Event(Event::Clock {
                by_ms: Some(step as f64)
            })
        );
        assert_eq!(turn.verdict, Verdict::Accepted);
    }
    assert_eq!(engine.run(), Verdict::Idle);
    assert_eq!(engine.deadline(), None);
    assert_eq!(engine.armed_deadline(), None);
    assert!(engine.take_work().is_empty());
    assert!(engine.take_cancelled().is_empty());
}

#[test]
fn display_empty_guards_reflow_search_and_results_independently() {
    use exact_engine_api::Event;

    let plan = contract::compile(
        r#"component App:
  state query = "   "
  state items = ["one"]
  action edit:
    query = (query == "   " ? "train" : "   ")
  action refill:
    items = (items.isEmpty() ? ["one"] : [])
  view:
    column:
      view height=24 display=(query.trim().isEmpty() ? "flex" : "none")
      view height=40 display=(items.isEmpty() ? "flex" : "none")
      button "Edit" press=edit
      button "Refill" press=refill
"#,
    )
    .unwrap();
    let mut engine = exact_core_engine::CoreEngine::new(&plan, 1, host(VIEWPORT)).unwrap();
    engine.open("/").unwrap();
    let mut scene = Snapshot::default();
    let mut check = |engine: &mut exact_core_engine::CoreEngine, y| {
        let ack = received(engine, &mut scene);
        assert_eq!(engine.acknowledge(ack), Verdict::Accepted);
        let root = scene.item(scene.tables().roots[0]).unwrap();
        let edit = root.children[2];
        assert_eq!(scene.item(edit).unwrap().node.y, y);
        (edit, root.children[3])
    };
    let (edit, refill) = check(&mut engine, 24.);
    for (node, y) in [(edit, 0.), (refill, 40.), (edit, 64.), (refill, 24.)] {
        assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
        assert_eq!(engine.run(), Verdict::Accepted);
        assert_eq!(check(&mut engine, y), (edit, refill));
    }
}

#[test]
fn host_resize_aborts_layout_overflow_and_retries_from_the_committed_viewport() {
    let plan = contract::compile(TALL).unwrap();
    let wide = sample(25_000_000.);
    let mut engine = exact_core_engine::CoreEngine::new(&plan, 1, host(wide)).unwrap();
    engine.open("/").unwrap();

    let mut held = Snapshot::default();
    let first = received(&mut engine, &mut held);
    assert_eq!(engine.acknowledge(first), Verdict::Accepted);
    assert_eq!(engine.resize(sample(1.)), Verdict::CommitRefused);
    assert!(engine.take_revision().unwrap().is_none());
    assert_eq!(engine.resize(wide), Verdict::Accepted);
    assert!(engine.take_revision().unwrap().is_none());

    let next = sample(21_000_000.);
    assert_eq!(engine.resize(next), Verdict::Accepted);
    let shown = received(&mut engine, &mut held);
    assert_eq!(engine.acknowledge(shown), Verdict::Accepted);
    assert_eq!(engine.url(), "/");

    let mut cold = exact_core_engine::CoreEngine::new(&plan, 1, host(next)).unwrap();
    cold.open("/").unwrap();
    let mut expected = Snapshot::default();
    received(&mut cold, &mut expected);
    assert_eq!(held.tables(), expected.tables());
}

#[test]
fn host_selected_session_uses_its_generated_bodies_and_rejects_a_foreign_plan() {
    let plan = contract::compile(include_str!(
        "../../core-link/tests/fixtures/state.contract"
    ))
    .unwrap();
    let mut selected = exact_core_engine::CoreEngine::selected(
        &plan,
        1,
        host(VIEWPORT),
        include!("../../core-link/tests/fixtures/body.expr"),
    )
    .unwrap();
    let mut dynamic = exact_core_engine::CoreEngine::new(&plan, 1, host(VIEWPORT)).unwrap();
    selected.open("/").unwrap();
    dynamic.open("/").unwrap();
    let mut a = Snapshot::default();
    let mut b = Snapshot::default();
    received(&mut selected, &mut a);
    received(&mut dynamic, &mut b);
    assert_eq!(a.tables(), b.tables());
    assert_eq!(selected.turns(0), dynamic.turns(0));

    let plan =
        contract::compile("component App\n  state n = 7\n  view\n    text n.toString()\n").unwrap();
    let refusal = exact_core_engine::CoreEngine::selected(
        &plan,
        1,
        host(VIEWPORT),
        include!("../../core-link/tests/fixtures/body.expr"),
    )
    .err()
    .unwrap();
    assert!(refusal.contains("evaluator.body-unlinked"), "{refusal}");
}

#[test]
fn zero_row_insets_preserve_geometry_across_resize_and_append() {
    use exact_engine_api::{Cause, Event, ScrollMotion};
    let plan = contract::compile(
        r#"component App:
  state count = 3
  state padded = false
  action add:
    count = 4
  action toggle:
    padded = !padded
  view:
    column:
      list listStyle="none" width="100%" height=40 overflow-y="auto":
        for i in range(count) key=i:
          view padding-top=(padded ? "4px" : "0%") padding-bottom="0%" margin-top="0%" margin-bottom="0%":
            view height=24
      button "Add" press=add
      button "Toggle" press=toggle
"#,
    )
    .unwrap();
    let mut engine = exact_core_engine::CoreEngine::new(&plan, 1, host(sample(101.))).unwrap();
    engine.open("/").unwrap();
    let mut scene = Snapshot::default();
    let mut check = |engine: &mut exact_core_engine::CoreEngine, width, count, height, maximum| {
        let ack = received(engine, &mut scene);
        assert_eq!(engine.acknowledge(ack), Verdict::Accepted);
        let root = scene.item(scene.tables().roots[0]).unwrap();
        let list = scene.item(root.children[0]).unwrap();
        assert_eq!(list.node.width, width);
        assert_eq!(list.children.len(), count);
        for (i, &id) in list.children.iter().enumerate() {
            let row = &scene.item(id).unwrap().node;
            assert_eq!((row.y, row.height), (i as f32 * height, height));
        }
        let end = Event::Scroll {
            node: list.node.node,
            motion: ScrollMotion::End,
            position: None,
        };
        assert_eq!(engine.post(end), Verdict::Queued);
        assert_eq!(engine.run(), Verdict::Accepted);
        let Cause::Event(Event::Scroll {
            position: Some(pos),
            ..
        }) = engine.turns(0).last().unwrap().cause
        else {
            panic!("missing scroll position");
        };
        assert_eq!((pos.offset, pos.maximum), (maximum, maximum));
        (root.children[1], root.children[2])
    };
    check(&mut engine, 101., 3, 24., 32.);
    assert_eq!(engine.resize(sample(217.)), Verdict::Accepted);
    let (add, toggle) = check(&mut engine, 217., 3, 24., 32.);
    for (node, height, maximum) in [(add, 24., 56.), (toggle, 28., 72.), (toggle, 24., 56.)] {
        assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
        assert_eq!(engine.run(), Verdict::Accepted);
        check(&mut engine, 217., 4, height, maximum);
    }
}

#[test]
fn window_padding_keeps_only_the_rows_around_each_scroll_position() {
    use exact_core_engine::CoreEngine;
    use exact_engine_api::{Answered, Cause, Event, Question, ScrollMotion};

    fn find(engine: &mut CoreEngine, id: &str) -> Option<u32> {
        let Answered::Node(node) = engine.sync(Question::Find { test_id: id.into() }).unwrap()
        else {
            panic!("expected a node lookup");
        };
        node
    }

    let source = include_str!("../../core-plan/tests/fixtures/window-padding.contract");
    let rows = include_str!("../../core-plan/tests/fixtures/window-row-padding.contract");
    let plans =
        [source, &rows.replace(r#""0%""#, r#""0px""#), rows].map(|s| contract::compile(s).unwrap());
    for (plan, origin) in plans.iter().flat_map(|p| [(p, true), (p, false)]) {
        let mut engine = if origin {
            CoreEngine::new_origin(plan, 1, host(VIEWPORT), false)
        } else {
            CoreEngine::new(plan, 1, host(VIEWPORT))
        }
        .unwrap();
        engine.open("/").unwrap();
        let mut scene = Snapshot::default();
        let ack = received(&mut engine, &mut scene);
        assert_eq!(engine.acknowledge(ack), Verdict::Accepted);
        let node = find(&mut engine, "list").unwrap();
        assert!(find(&mut engine, "row-0").is_some());
        assert_eq!(find(&mut engine, "row-79"), None);
        for (motion, offset, mounted, absent) in [
            (ScrollMotion::Offset(600.), 600., "row-15", "row-79"),
            (ScrollMotion::End, 3000., "row-79", "row-15"),
        ] {
            assert_eq!(
                engine.post(Event::Scroll {
                    node,
                    motion,
                    position: None
                }),
                Verdict::Queued
            );
            assert_eq!(engine.run(), Verdict::Accepted);
            let ack = received(&mut engine, &mut scene);
            assert_eq!(engine.acknowledge(ack), Verdict::Accepted);
            let row = &scene
                .item(find(&mut engine, mounted).unwrap())
                .unwrap()
                .node;
            assert_eq!((row.x, row.width, row.height), (0., VIEWPORT.width, 40.));
            assert_eq!(find(&mut engine, absent), None);
            let Cause::Event(Event::Scroll {
                position: Some(pos),
                ..
            }) = engine.turns(0).last().unwrap().cause
            else {
                panic!("missing scroll position");
            };
            assert_eq!((pos.offset, pos.maximum), (offset, 3000.));
            if offset == 600. {
                let (lo, hi) = engine.scroll_quiet_interval(node).unwrap();
                assert!(lo.is_finite() && lo < offset && offset < hi && hi.is_finite());
            }
        }
    }

    let mixed = source.replace(r#"padding-right="0%""#, r#"padding-right="1%""#);
    let plan = contract::compile(&mixed).unwrap();
    let mut eager = CoreEngine::new_origin(&plan, 1, host(VIEWPORT), false).unwrap();
    eager.open("/").unwrap();
    assert!(find(&mut eager, "row-79").is_some());
}

#[test]
fn zero_list_radius_tracks_paint_without_changing_scroll_extent() {
    use exact_engine_api::{Cause, Event, ScrollMotion};
    for background in ["", r#"background-color="light-dark(#eef2f6, #224466)""#] {
        let source = format!(
            r#"component App:
  state rounded = false
  action toggle:
    rounded = !rounded
  view:
    column:
      list listStyle="none" height=48 overflow-y="auto" {background} border-radius=(rounded ? "8px" : "0%"):
        for i in range(4) key=i:
          view height=24
      button "Toggle" press=toggle
"#
        );
        let plan = contract::compile(&source).unwrap();
        let mut engine = exact_core_engine::CoreEngine::new(&plan, 1, host(VIEWPORT)).unwrap();
        engine.open("/").unwrap();
        let mut scene = Snapshot::default();
        let mut check = |engine: &mut exact_core_engine::CoreEngine, width, radius| {
            let ack = received(engine, &mut scene);
            assert_eq!(engine.acknowledge(ack), Verdict::Accepted);
            let root = scene.item(scene.tables().roots[0]).unwrap();
            let list = root.children[0];
            let frame = &scene.item(list).unwrap().node;
            assert_eq!((frame.width, frame.height), (width, 48.));
            let corners = scene.row::<exact_scene::Paint>(list).map(|(paint, _)| {
                [
                    (paint.top_left_x, paint.top_left_y),
                    (paint.top_right_x, paint.top_right_y),
                    (paint.bottom_right_x, paint.bottom_right_y),
                    (paint.bottom_left_x, paint.bottom_left_y),
                ]
            });
            let drawn = !background.is_empty() || radius != 0.;
            assert_eq!(corners, drawn.then_some([(radius, radius); 4]));
            let end = Event::Scroll {
                node: list,
                motion: ScrollMotion::End,
                position: None,
            };
            assert_eq!(engine.post(end), Verdict::Queued);
            assert_eq!(engine.run(), Verdict::Accepted);
            let Cause::Event(Event::Scroll {
                position: Some(pos),
                ..
            }) = engine.turns(0).last().unwrap().cause
            else {
                panic!("missing scroll position");
            };
            assert_eq!((pos.offset, pos.maximum), (48., 48.));
            root.children[1]
        };
        check(&mut engine, VIEWPORT.width, 0.);
        assert_eq!(engine.resize(sample(237.)), Verdict::Accepted);
        let node = check(&mut engine, 237., 0.);
        for radius in [8., 0.] {
            assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
            assert_eq!(engine.run(), Verdict::Accepted);
            check(&mut engine, 237., radius);
        }
    }
}

#[test]
fn a_receipt_another_construction_issued_is_refused() {
    let plan = hello();
    let mut first = exact_core_engine::CoreEngine::new(&plan, 7, host(VIEWPORT)).unwrap();
    let mut second = exact_core_engine::CoreEngine::new(&plan, 7, host(VIEWPORT)).unwrap();
    let (mut a, mut b) = (Snapshot::default(), Snapshot::default());
    first.open("/").unwrap();
    second.open("/").unwrap();
    let from_first = received(&mut first, &mut a);
    let from_second = received(&mut second, &mut b);
    assert_eq!(from_first.session, from_second.session);
    assert_eq!(from_first.revision, from_second.revision);
    assert_ne!(from_first.generation, from_second.generation);
    assert_eq!(second.acknowledge(from_first), Verdict::StaleGeneration);
    assert_eq!(second.refuse(from_first), Verdict::StaleGeneration);
    assert_eq!(second.acknowledge(from_second), Verdict::Accepted);
    assert_eq!(first.acknowledge(from_first), Verdict::Accepted);
}

#[test]
fn zero_list_padding_preserves_row_width_and_scroll_extent_in_a_flex_row() {
    use exact_engine_api::{Cause, Event, ScrollMotion};
    let plan = contract::compile(
        r#"component App:
  state padded = false
  action toggle:
    padded = !padded
  view:
    row:
      list listStyle="none" width=120 height=48 box-sizing="border-box" padding-left=(padded ? "4px" : "0%") padding-right=(padded ? "8px" : "0%") overflow-y="auto":
        for i in range(4) key=i:
          view height=24
      button "Toggle" press=toggle
"#,
    )
    .unwrap();
    let mut engine = exact_core_engine::CoreEngine::new(&plan, 1, host(VIEWPORT)).unwrap();
    engine.open("/").unwrap();
    let mut scene = Snapshot::default();
    let mut check = |engine: &mut exact_core_engine::CoreEngine, x, width| {
        let ack = received(engine, &mut scene);
        assert_eq!(engine.acknowledge(ack), Verdict::Accepted);
        let root = scene.item(scene.tables().roots[0]).unwrap();
        let list = scene.item(root.children[0]).unwrap();
        let toggle = scene.item(root.children[1]).unwrap();
        assert_eq!((list.node.width, toggle.node.x), (120., 120.));
        assert_eq!(list.children.len(), 4);
        for &id in list.children.iter() {
            let row = &scene.item(id).unwrap().node;
            assert_eq!((row.x, row.width), (x, width));
        }
        let end = Event::Scroll {
            node: list.node.node,
            motion: ScrollMotion::End,
            position: None,
        };
        assert_eq!(engine.post(end), Verdict::Queued);
        assert_eq!(engine.run(), Verdict::Accepted);
        let Cause::Event(Event::Scroll {
            position: Some(pos),
            ..
        }) = engine.turns(0).last().unwrap().cause
        else {
            panic!("missing scroll position");
        };
        assert_eq!((pos.offset, pos.maximum), (48., 48.));
        toggle.node.node
    };
    check(&mut engine, 0., 120.);
    assert_eq!(engine.resize(sample(237.)), Verdict::Accepted);
    let node = check(&mut engine, 0., 120.);
    for (x, width) in [(4., 108.), (0., 120.)] {
        assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
        assert_eq!(engine.run(), Verdict::Accepted);
        check(&mut engine, x, width);
    }
}

#[test]
fn display_slot_toggle_reflows_the_sibling_on_each_press() {
    use exact_engine_api::Event;
    let plan = contract::compile(include_str!(
        "../../core-plan/tests/fixtures/display-toggle.contract"
    ))
    .unwrap();
    let mut engine = exact_core_engine::CoreEngine::new(&plan, 1, host(VIEWPORT)).unwrap();
    engine.open("/").unwrap();
    let mut scene = Snapshot::default();
    let mut check = |engine: &mut exact_core_engine::CoreEngine, y, label: &str| {
        let ack = received(engine, &mut scene);
        assert_eq!(engine.acknowledge(ack), Verdict::Accepted);
        let root = scene.item(scene.tables().roots[0]).unwrap();
        let button = root.children[1];
        assert_eq!(scene.item(button).unwrap().node.y, y);
        assert_eq!(scene.row::<Text>(root.children[2]).unwrap().1, label);
        button
    };
    let node = check(&mut engine, 24., "flex");
    for (y, label) in [(0., "none"), (24., "flex")] {
        assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
        assert_eq!(engine.run(), Verdict::Accepted);
        assert_eq!(check(&mut engine, y, label), node);
    }
}

#[test]
fn a_refused_resize_runs_the_input_queued_before_it() {
    let plan = hello();
    let mut engine = exact_core_engine::CoreEngine::new(&plan, 1, host(VIEWPORT)).unwrap();
    engine.open("/").unwrap();
    let before = engine.turns(0).len();
    assert_eq!(
        engine.post(exact_engine_api::Event::Clock { by_ms: Some(5.) }),
        Verdict::Queued
    );
    assert_eq!(engine.resize(sample(f32::NAN)), Verdict::AppRefused);
    assert_eq!(engine.turns(0).len(), before + 1, "the queued clock ran");
    assert_eq!(engine.run(), Verdict::Idle);
}

#[test]
fn recovery_right_after_a_refusal_presents_the_turn_committed_during_the_flight() {
    let plan = hello();
    let mut engine = exact_core_engine::CoreEngine::new(&plan, 1, host(VIEWPORT)).unwrap();
    engine.open("/").unwrap();
    let mut scene = Snapshot::default();
    let first = received(&mut engine, &mut scene);
    assert_eq!(engine.acknowledge(first), Verdict::Accepted);
    assert_eq!(engine.resize(sample(20.)), Verdict::Accepted);
    let refused = receipt(engine.take_revision().unwrap().unwrap().header);
    assert_eq!(engine.resize(sample(32.)), Verdict::Accepted);
    assert_eq!(engine.refuse(refused), Verdict::Accepted);
    let whole = engine.take_revision().unwrap().unwrap();
    assert_eq!(whole.header.whole, 1);
    let mut recovered = Snapshot::default();
    recovered.apply(&whole).unwrap();
    let root = recovered.tables().roots[0];
    assert_eq!(recovered.item(root).unwrap().node.width, 32.);
}

#[test]
fn centered_caption_matches_a_centered_button_in_both_directions() {
    use exact_engine_api::Event;
    use exact_kernel_style::style::metrics::Column;
    use exact_scene::{flag, TextStyle};

    for direction in ["rtl", "ltr"] {
        let plan = |alignment: &str| {
            contract::compile(&format!(
                r#"component App:
  state saved = false
  action save:
    saved = true
  view:
    view direction="{direction}":
      button press=save{alignment}:
        text (saved ? "Saved" : "Save") text-align="center"
"#
            ))
            .unwrap()
        };
        let explicit = plan(r#" text-align="center""#);
        let inherited = plan("");
        for column in [
            Column::Web,
            Column::Ios,
            Column::Mac,
            Column::Neutral,
            Column::Material,
            Column::Terminal,
        ] {
            let show = |plan: &Plan| {
                let mut inputs = host(VIEWPORT);
                inputs.column = column;
                let mut engine = exact_core_engine::CoreEngine::new(plan, 1, inputs).unwrap();
                engine.open("/").unwrap();
                let mut scene = Snapshot::default();
                ["Save", "Saved"].map(|label| {
                    let ack = received(&mut engine, &mut scene);
                    assert_eq!(engine.acknowledge(ack), Verdict::Accepted);
                    let root = scene.item(scene.tables().roots[0]).unwrap();
                    let button = scene.item(root.children[0]).unwrap();
                    let node = button.node.node;
                    let caption = button.children[0];
                    assert_eq!(scene.name(node).as_deref(), Some(label));
                    assert_eq!(scene.row::<TextStyle>(caption).unwrap().0.alignment, 2);
                    let flags = scene.item(caption).unwrap().node.flags;
                    assert_eq!(flags & flag::LAYOUTRTL != 0, direction == "rtl");
                    if label == "Save" {
                        assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
                        assert_eq!(engine.run(), Verdict::Accepted);
                    }
                    (
                        button.node.x,
                        button.node.y,
                        button.node.width,
                        button.node.height,
                    )
                })
            };
            assert_eq!(show(&explicit), show(&inherited), "{column:?} {direction}");
        }
    }
}

/// The host's body font is the root's size; a change restyles what inherits it. A named
/// text style opens at the size its row gives at the host's body.
#[test]
fn the_hosts_body_font_sizes_hello_and_a_change_restyles_it() {
    let at = |font| Viewport { font, ..VIEWPORT };
    let height = |scene: &Snapshot| scene.item(scene.tables().roots[0]).unwrap().node.height;
    let plan = hello();
    let mut engine = exact_core_engine::CoreEngine::new(&plan, 1, host(at(17.))).unwrap();
    engine.open("/").unwrap();
    let mut scene = Snapshot::default();
    let first = received(&mut engine, &mut scene);
    assert_eq!(height(&scene), 17.);
    assert_eq!(engine.acknowledge(first), Verdict::Accepted);
    assert_eq!(engine.resize(at(20.)), Verdict::Accepted);
    let second = received(&mut engine, &mut scene);
    assert_eq!(height(&scene), 20.);
    assert_eq!(engine.acknowledge(second), Verdict::Accepted);
    assert_eq!(engine.resize(at(f32::NAN)), Verdict::AppRefused);
    let named = Plan::decode(&contract::compile(&titled("")).unwrap().encode()).unwrap();
    let mut opened = exact_core_engine::CoreEngine::new(&named, 1, host(at(17.))).unwrap();
    assert_eq!(opened.open("/").unwrap(), "/");
    let mut scene = Snapshot::default();
    received(&mut opened, &mut scene);
    assert_eq!(font(&scene, "x"), 28.);
}

#[test]
fn root_font_command_can_pin_the_current_size_from_a_key() {
    let plan = contract::compile(
        r#"component App:
  action pin(k: string):
    setRootFontSize(16)
  view:
    column keydown=pin:
      text "Sample"
"#,
    )
    .unwrap();
    let mut engine: exact_core_engine::CoreEngine = exact_core_engine::CoreEngine::open_terminal(
        plan,
        1,
        host(VIEWPORT).platform,
        VIEWPORT,
        exact_core_link::terminal(),
    )
    .unwrap();
    engine.open("/").unwrap();
    assert!(engine.dispatch_terminal_key(None, None, "p").unwrap());
    assert!(!engine.dispatch_terminal_key(None, None, "p").unwrap());
    assert!(engine.drain_terminal_commands().is_empty());
}

#[test]
fn root_font_command_resizes_inherited_text_and_relative_lengths_in_one_revision() {
    use exact_engine_api::{Answered, Event, Question, ViewportSample};
    let plan = contract::compile(
        r#"component App:
  action larger:
    setRootFontSize("135%")
  action overflow:
    setRootFontSize(3000000)
  view:
    column:
      text "abcdefghijkl"
      column font-size=10:
        text "Fixed" width="2rem"
      button "Larger" testId="larger" press=larger
      button "Overflow" testId="overflow" press=overflow
"#,
    )
    .unwrap();
    let mut engine = exact_core_engine::CoreEngine::new(&plan, 1, host(VIEWPORT)).unwrap();
    engine.open("/").unwrap();
    let mut scene = Snapshot::default();
    let check = |engine: &mut exact_core_engine::CoreEngine, scene: &mut Snapshot, body: f32| {
        let ack = received(engine, scene);
        assert_eq!(engine.acknowledge(ack), Verdict::Accepted);
        assert_eq!(font(scene, "abcdefghijkl"), body);
        assert_eq!(font(scene, "Fixed"), 10.);
        let row = text_row(scene, "Fixed");
        assert!(
            (row.width - 2. * body).abs() < 1. / 64.,
            "width {} for body {body}",
            row.width
        );
    };
    let press = |engine: &mut exact_core_engine::CoreEngine, id: &str| {
        let Ok(Answered::Node(Some(node))) = engine.sync(Question::Find { test_id: id.into() })
        else {
            panic!("missing {id} button")
        };
        assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
        engine.run()
    };
    check(&mut engine, &mut scene, 16.);
    assert_eq!(press(&mut engine, "larger"), Verdict::Accepted);
    check(&mut engine, &mut scene, 21.6);
    assert_eq!(press(&mut engine, "overflow"), Verdict::CommitRefused);
    assert!(engine.take_revision().unwrap().is_none());
    let next = ViewportSample::from_viewport(Viewport {
        font: 20.,
        ..VIEWPORT
    });
    assert_eq!(engine.resize_with_sample(next), Verdict::Accepted);
    check(&mut engine, &mut scene, 27.);
    assert_eq!(engine.resize_with_sample(next), Verdict::Idle);
    assert!(engine.take_revision().unwrap().is_none());
}

/// A plan whose text "x" is sized by the named style `-exact-title1`, alone or under the
/// `holder` lines. The kernel's row gives the style 27 points at the 16-point body and
/// 28 at 17: no other size of the plan is either.
fn titled(holder: &str) -> String {
    let indent = " ".repeat(4 + 2 * holder.lines().count());
    format!("component App\n  view\n{holder}{indent}text \"x\" font-size=\"-exact-title1\"\n")
}

fn text_row(scene: &Snapshot, text: &str) -> exact_scene::Node {
    let shows = |item: &&exact_scene::Item| {
        scene
            .row::<Text>(item.node.node)
            .is_some_and(|(_, shown)| shown == text)
    };
    let tables = scene.tables();
    tables.items.iter().find(shows).expect("the text").node
}

/// The size the scene holds for the text that reads `text`.
fn font(scene: &Snapshot, text: &str) -> f32 {
    let node = text_row(scene, text).node;
    scene
        .row::<exact_scene::Font>(node)
        .expect("its font")
        .0
        .size
}

/// A named style is a dependent of the session's body wherever it is mounted: a resize to
/// another body lays it out at the size the kernel's row gives there, at the root, below
/// a container, and below one that inherits nothing from the body because it declares
/// its own size. The sizes are the kernel's at every body: a row of the ramp, the line
/// between two, and the nearest row scaled off either end.
#[test]
fn a_named_style_follows_the_body_wherever_it_is_mounted() {
    use exact_kernel_style::style::relative::{text_style, text_style_size};
    let at = |font| Viewport { font, ..VIEWPORT };
    let title1 = text_style("-exact-title1").unwrap();
    assert_eq!(
        [16., 17., 18., 20., 53.].map(|body| text_style_size(title1, body)),
        [27., 28., 29., 31., 58.]
    );
    for holder in ["", "    column\n", "    column font-size=10\n"] {
        let source = titled(holder);
        let named = Plan::decode(&contract::compile(&source).unwrap().encode()).unwrap();
        let mut engine = exact_core_engine::CoreEngine::new(&named, 1, host(at(16.))).unwrap();
        engine.open("/").unwrap();
        let mut scene = Snapshot::default();
        let first = received(&mut engine, &mut scene);
        assert_eq!(engine.acknowledge(first), Verdict::Accepted, "{source}");
        assert_eq!(font(&scene, "x"), 27., "{source}");
        for body in [17., 18., 20., 53., 106., 6.5, 17.515625, 16.] {
            assert_eq!(
                engine.resize(at(body)),
                Verdict::Accepted,
                "{source} at {body}"
            );
            assert_eq!(engine.resize_refusal(), None);
            let resized = received(&mut engine, &mut scene);
            assert_eq!(engine.acknowledge(resized), Verdict::Accepted, "{source}");
            let size = text_style_size(title1, body);
            assert_eq!(font(&scene, "x"), size, "{source} at {body}");
        }
    }
}

#[test]
fn window_start_matches_the_omitted_origin_on_open_and_scroll() {
    use exact_core_engine::CoreEngine;
    use exact_engine_api::{Answered, Cause, Event, Question, ScrollMotion};

    fn find(engine: &mut CoreEngine, id: &str) -> Option<u32> {
        let Answered::Node(node) = engine.sync(Question::Find { test_id: id.into() }).unwrap()
        else {
            panic!("expected a node lookup");
        };
        node
    }

    let explicit = include_str!("../../core-plan/tests/fixtures/window-start.contract");
    let default = explicit.replace(r#"scroll-start="start""#, "");
    for source in [explicit, &default] {
        let p = contract::compile(source).unwrap();
        for origin in [true, false] {
            let mut engine = if origin {
                CoreEngine::new_origin(&p, 1, host(VIEWPORT), false)
            } else {
                CoreEngine::new(&p, 1, host(VIEWPORT))
            }
            .unwrap();
            engine.open("/").unwrap();
            let mut scene = Snapshot::default();
            let ack = received(&mut engine, &mut scene);
            assert_eq!(engine.acknowledge(ack), Verdict::Accepted);
            let node = find(&mut engine, "list").unwrap();
            assert!(find(&mut engine, "row-0").is_some());
            assert_eq!(find(&mut engine, "row-79"), None);
            for (motion, offset, present, absent) in [
                (ScrollMotion::By(600.), 600., "row-15", "row-79"),
                (ScrollMotion::End, 3000., "row-79", "row-0"),
                (ScrollMotion::Start, 0., "row-0", "row-79"),
            ] {
                assert_eq!(
                    engine.post(Event::Scroll {
                        node,
                        motion,
                        position: None
                    }),
                    Verdict::Queued
                );
                assert_eq!(engine.run(), Verdict::Accepted);
                let ack = received(&mut engine, &mut scene);
                assert_eq!(engine.acknowledge(ack), Verdict::Accepted);
                let Cause::Event(Event::Scroll {
                    position: Some(pos),
                    ..
                }) = engine.turns(0).last().unwrap().cause
                else {
                    panic!("missing scroll position");
                };
                assert_eq!((pos.offset, pos.maximum), (offset, 3000.));
                assert!(scene.item(find(&mut engine, present).unwrap()).is_some());
                assert_eq!(find(&mut engine, absent), None);
            }
        }
    }

    let end = explicit.replace(r#"scroll-start="start""#, r#"scroll-start="end""#);
    let p = contract::compile(&end).unwrap();
    let mut eager = CoreEngine::new_origin(&p, 1, host(VIEWPORT), false).unwrap();
    eager.open("/").unwrap();
    assert!(find(&mut eager, "row-0").is_some());
    assert!(find(&mut eager, "row-79").is_some());
}

/// A host that forgets the turns it read keeps the newest, the count unchanged, and later
/// turns numbered on from it.
#[test]
fn forgotten_turns_are_dropped_and_the_newest_is_kept() {
    let plan = hello();
    let mut engine = exact_core_engine::CoreEngine::new(&plan, 1, host(VIEWPORT)).unwrap();
    engine.open("/").unwrap();
    let clock = |e: &mut exact_core_engine::CoreEngine| {
        let tick = exact_engine_api::Event::Clock { by_ms: Some(5.) };
        assert_eq!(e.post(tick), Verdict::Queued);
        e.run();
    };
    clock(&mut engine);
    clock(&mut engine);
    let next = engine.next_turn_index();
    let indexes = |turns: Vec<exact_engine_api::Turn>| -> Vec<u64> {
        turns.iter().map(|t| t.index).collect()
    };
    assert!(next >= 2);
    engine.forget_turns(next);
    assert_eq!(engine.next_turn_index(), next);
    assert_eq!(indexes(engine.turns(0)), [next - 1]);
    clock(&mut engine);
    assert_eq!(indexes(engine.turns(next)), [next]);
    assert_eq!(engine.next_turn_index(), next + 1);
}

/// A named style that a region mounts takes its size at the body the session then has:
/// hidden at 16 points and shown again at 17, it is the 17-point row's, and a text beside
/// it that was mounted throughout is too.
#[test]
fn a_named_style_mounted_at_another_body_takes_its_size_there() {
    use exact_engine_api::Event;
    let at = |font| Viewport { font, ..VIEWPORT };
    let source = "component App\n  state shown = true\n  action flip\n    shown = !shown\n  view\n    column\n      button press=flip testId=\"flip\"\n        text \"Flip\"\n      text \"kept\" font-size=\"-exact-title2\"\n      if shown\n        text \"x\" font-size=\"-exact-title1\"\n";
    let plan = Plan::decode(&contract::compile(source).unwrap().encode()).unwrap();
    let mut engine = exact_core_engine::CoreEngine::new(&plan, 1, host(at(16.))).unwrap();
    engine.open("/").unwrap();
    let mut scene = Snapshot::default();
    let mut shown = received(&mut engine, &mut scene);
    assert_eq!(engine.acknowledge(shown), Verdict::Accepted);
    assert_eq!((font(&scene, "x"), font(&scene, "kept")), (27., 21.));
    let mut flip = |engine: &mut exact_core_engine::CoreEngine, scene: &mut Snapshot| {
        let root = scene.tables().roots[0];
        let button = scene.item(root).unwrap().children[0];
        let generation = scene.item(button).unwrap().node.generation;
        let press = Event::Shown {
            revision: shown.revision,
            generation,
            input: Box::new(Event::Press { node: button }),
        };
        assert_eq!(engine.post(press), Verdict::Queued);
        assert_eq!(engine.run(), Verdict::Accepted);
        shown = received(engine, scene);
        assert_eq!(engine.acknowledge(shown), Verdict::Accepted);
    };
    flip(&mut engine, &mut scene);
    assert_eq!(engine.resize(at(17.)), Verdict::Accepted);
    let resized = received(&mut engine, &mut scene);
    assert_eq!(engine.acknowledge(resized), Verdict::Accepted);
    assert_eq!(font(&scene, "kept"), 22.);
    flip(&mut engine, &mut scene);
    assert_eq!((font(&scene, "x"), font(&scene, "kept")), (28., 22.));
}

/// A resize a solver refuses is refused as a turn under the solver's name and with its
/// fix, and the revision in flight is kept and acknowledged as it was: the twelve lines
/// of `TALL` are past the solvers' range when the offer narrows to one point.
#[test]
fn a_resize_a_solver_refuses_names_its_refusal_and_keeps_the_revision_in_flight() {
    let plan = contract::compile(TALL).unwrap();
    let wide = sample(25_000_000.);
    let mut engine = exact_core_engine::CoreEngine::new(&plan, 1, host(wide)).unwrap();
    engine.open("/").unwrap();
    let mut scene = Snapshot::default();
    let in_flight = received(&mut engine, &mut scene);
    let shown = scene.tables();
    assert_eq!(engine.resize(sample(1.)), Verdict::CommitRefused);
    let refusal = engine.resize_refusal().expect("the resize's refusal");
    assert_eq!(
        (refusal.detail.as_str(), refusal.fix),
        (
            "layout.measured-leaf",
            "repair the plan or launch URL, or regenerate its evaluator links"
        )
    );
    assert_eq!(engine.acknowledge(in_flight), Verdict::Accepted);
    assert!(engine.take_revision().unwrap().is_none());
    assert_eq!(scene.tables(), shown);
    assert_eq!(engine.resize(sample(21_000_000.)), Verdict::Accepted);
    assert_eq!(engine.resize_refusal(), None);
    let narrower = received(&mut engine, &mut scene);
    assert_eq!(engine.acknowledge(narrower), Verdict::Accepted);
}

#[test]
fn large_seek_clock_advance_is_bounded_and_refuses_invalid_targets() {
    use exact_engine_api::{Deadlines, Event};
    let source = "component App\n  state count = 0\n  action tick\n    count = count + 1\n  task pulse mount\n    every(10, tick)\n  view\n    text `${count}`\n";
    let plan = Plan::decode(&contract::compile(source).unwrap().encode()).unwrap();
    let mut engine = exact_core_engine::CoreEngine::new(&plan, 1, host(VIEWPORT)).unwrap();
    engine.open("/").unwrap();

    // Non-finite, negative, and > MAX_CLOCK seeks must refuse cleanly without hanging or mutating.
    for bad in [
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        -1.,
        exact_core_plan::MAX_CLOCK + 1.,
    ] {
        assert_eq!(
            engine.post(Event::Clock { by_ms: Some(bad) }),
            Verdict::Queued
        );
        assert_eq!(
            engine.run(),
            Verdict::AppRefused,
            "invalid clock delta {bad:?} must be refused"
        );
    }
    assert_eq!(engine.deadline().unwrap().at_ms, 10.);

    // A huge seek advance (`1e9` ms with `every(10, tick)` -> 1e8 fires) must stop at the
    // bounded commit budget rather than hanging across distinct timestamps.
    assert_eq!(
        engine.post(Event::Clock { by_ms: Some(1e9) }),
        Verdict::Queued
    );
    let verdict = engine.run();
    assert_eq!(
        verdict,
        Verdict::CommitRefused,
        "huge seek-clock advance must stop at the timer fire limit"
    );
    let fired = engine
        .turns(1)
        .iter()
        .filter(|t| t.verdict == Verdict::Accepted && !t.writes.is_empty())
        .count();
    assert_eq!(
        fired, 4096,
        "seek-clock advance must execute at most 4096 timer commits per call"
    );
    // The next timer remains resumable after the bounded chunk.
    assert_eq!(engine.deadline().unwrap().at_ms, 40_970.);
}

#[cfg(feature = "development")]
fn reindexed_grid(plan: &Plan) -> Plan {
    let mut edited = plan.clone();
    let id = |s| plan.strings.iter().position(|word| word == s).unwrap();
    let (a, b) = (id("40px 120px"), id("100px 60px"));
    edited.strings.set(a, &plan.strings[b]);
    edited.strings.set(b, &plan.strings[a]);
    let mut reader = exact_plan::bytes::Reader::new(&plan.code);
    while !reader.is_empty() {
        let start = reader.position() + 1;
        let (op, args) = exact_core_eval::instruction(&mut reader).unwrap();
        if op == exact_plan::Opcode::Str && [a, b].contains(&(args[0] as usize)) {
            let other = if args[0] as usize == a { b } else { a };
            edited.code.to_mut()[start..start + 4].copy_from_slice(&(other as u32).to_le_bytes());
        }
    }
    assert_eq!(edited.structure(), plan.structure());
    edited
}

#[test]
#[cfg(feature = "development")]
fn grid_column_choices_keep_handler_arguments_and_regions_after_reindexing() {
    let mut plan = contract::compile(r#"component App:
  state shown = true
  state mode = "off"
  action move(next: string):
    mode = next
  view:
    view:
      if shown:
        view display="grid" width=160 grid-template-columns=(mode == "40px 120px" ? "40px 120px" : "100px 60px"):
          view height=20
          view height=20
      button "Move" press=move("40px 120px")
      text mode
      view height="17px"
"#).unwrap();
    let height = plan.strings.iter().position(|s| s == "17px").unwrap();
    plan.strings.set(height, "box.height");
    let mut builder = exact_plan::builder::PlanBuilder::from_plan(plan);
    let token = builder.theme_token("box.height", "", "17px", 1, &[]);
    let plan = builder.finish().unwrap();
    let mut edited = reindexed_grid(&plan);
    edited
        .strings
        .set(plan.theme[token.0 as usize].value.0 as usize, "29px");
    let mut engine = exact_core_engine::CoreEngine::new(&plan, 1, host(VIEWPORT)).unwrap();
    engine.open("/").unwrap();
    let mut scene = Snapshot::default();
    let ack = received(&mut engine, &mut scene);
    assert_eq!(engine.acknowledge(ack), Verdict::Accepted);
    let root = scene.item(scene.tables().roots[0]).unwrap();
    let marker = root.children[3];
    assert_eq!(scene.item(marker).unwrap().node.height, 17.);
    let different = contract::compile("component App:\n  view:\n    text \"other\"\n").unwrap();
    assert!(engine.replace_design_plan(&different.encode()).is_err());
    engine.replace_design_plan(&edited.encode()).unwrap();
    assert_eq!(engine.plan().encode(), edited.encode());
    let ack = received(&mut engine, &mut scene);
    assert_eq!(engine.acknowledge(ack), Verdict::Accepted);
    let root = scene.item(scene.tables().roots[0]).unwrap();
    let node = root.children[1];
    assert_eq!(
        engine.post(exact_engine_api::Event::Press { node }),
        Verdict::Queued
    );
    assert_eq!(engine.run(), Verdict::Accepted);
    let ack = received(&mut engine, &mut scene);
    assert_eq!(engine.acknowledge(ack), Verdict::Accepted);
    let root = scene.item(scene.tables().roots[0]).unwrap();
    let grid = scene.item(root.children[0]).unwrap();
    assert_eq!(scene.item(marker).unwrap().node.height, 29.);
    assert_eq!(scene.item(grid.children[0]).unwrap().node.width, 40.);
    assert_eq!(scene.row::<Text>(root.children[2]).unwrap().1, "40px 120px");
}

#[test]
fn grid_column_choices_reflow_each_grid_on_a_press() {
    use exact_engine_api::Event;
    let source = include_str!("../../core-plan/tests/fixtures/grid-columns.contract");
    let plan = contract::compile(source).unwrap();
    #[cfg(feature = "development")]
    let replacement = reindexed_grid(&plan).encode();
    let mut engine = exact_core_engine::CoreEngine::new(&plan, 1, host(VIEWPORT)).unwrap();
    engine.open("/").unwrap();
    let mut scene = Snapshot::default();
    let initial = [40., 100., 40.];
    for (turn, widths) in [initial, [100., 40., 40.], initial].into_iter().enumerate() {
        if turn > 0 {
            let root = scene.item(scene.tables().roots[0]).unwrap();
            let node = root.children[3];
            assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
            assert_eq!(engine.run(), Verdict::Accepted);
        }
        let ack = received(&mut engine, &mut scene);
        assert_eq!(engine.acknowledge(ack), Verdict::Accepted);
        #[cfg(feature = "development")]
        {
            engine.replace_design_plan(&replacement).unwrap();
            let ack = received(&mut engine, &mut scene);
            assert_eq!(engine.acknowledge(ack), Verdict::Accepted);
        }
        let root = scene.item(scene.tables().roots[0]).unwrap();
        for (i, width) in widths.into_iter().enumerate() {
            let grid = scene.item(root.children[i]).unwrap();
            let left = &scene.item(grid.children[0]).unwrap().node;
            let right = &scene.item(grid.children[1]).unwrap().node;
            assert_eq!(
                (left.width, right.x, right.width),
                (width, width, 160. - width)
            );
        }
    }
}

#[test]
fn numeric_grid_lines_keep_the_solver_track_limit() {
    let line = exact_core::layout_seam::GRID_TRACK_LIMIT + 1;
    for value in [format!(r#""{line}""#), line.to_string()] {
        let source = format!("component App\n  view\n    view display=\"grid\"\n      view grid-column={value} height=1\n");
        let plan = contract::compile(&source).unwrap();
        let mut engine = exact_core_engine::CoreEngine::new(&plan, 1, host(VIEWPORT)).unwrap();
        let refusal = engine.open("/").unwrap_err();
        assert_eq!(refusal.detail, "layout.grid-track-limit");
    }
}

#[test]
fn numeric_grid_lines_move_a_tile_across_both_axes() {
    use exact_engine_api::Event;
    let source = include_str!("../../core-plan/tests/fixtures/grid-lines.contract");
    let quoted = source
        .replace("grid-column=-2", r#"grid-column="-2""#)
        .replace("grid-row=1", r#"grid-row="1""#)
        .replace("grid-row=2", r#"grid-row="2""#)
        .replace("right ? 2 : 1", r#"right ? "2" : "1""#);
    for input in [quoted.as_str(), source] {
        let plan = contract::compile(input).unwrap();
        let mut engine = exact_core_engine::CoreEngine::new(&plan, 1, host(VIEWPORT)).unwrap();
        engine.open("/").unwrap();
        let mut scene = Snapshot::default();
        for (turn, position) in [(0., 0.), (100., 30.), (0., 0.)].into_iter().enumerate() {
            if turn > 0 {
                let root = scene.item(scene.tables().roots[0]).unwrap();
                let node = root.children[1];
                assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
                assert_eq!(engine.run(), Verdict::Accepted);
            }
            let ack = received(&mut engine, &mut scene);
            assert_eq!(engine.acknowledge(ack), Verdict::Accepted);
            let root = scene.item(scene.tables().roots[0]).unwrap();
            let grid = scene.item(root.children[0]).unwrap();
            for (id, y) in grid.children.iter().zip([0., 30.]) {
                let anchor = scene.item(*id).unwrap();
                assert_eq!((anchor.node.x, anchor.node.y), (200., y));
            }
            let tile = scene.item(grid.children[2]).unwrap();
            assert_eq!((tile.node.x, tile.node.y), position);
            assert_eq!((tile.node.width, tile.node.height), (60., 20.));
        }
    }
}

#[test]
fn native_button_sizing_follows_the_label_from_open() {
    let plan = contract::compile(
        r#"component App:
  state saved = false
  action save:
    saved = true
  view:
    row:
      button press=save testId="save":
        text (saved ? "OK" : "Save Changes to Workspace")
"#,
    )
    .unwrap();
    for enabled in [false, true] {
        let mut engine = exact_core_engine::CoreEngine::new(&plan, 1, host(VIEWPORT)).unwrap();
        engine.set_native_button_sizing(enabled);
        engine.open("/").unwrap();
        let mut scene = Snapshot::default();
        let ack = received(&mut engine, &mut scene);
        assert_eq!(engine.acknowledge(ack), Verdict::Accepted);
        let root = scene.tables().roots[0];
        let button = scene.item(root).unwrap().children[0];
        let before = scene.item(button).unwrap().node.width;
        engine.post(exact_engine_api::Event::Press { node: button });
        assert_eq!(engine.run(), Verdict::Accepted);
        received(&mut engine, &mut scene);
        let after = scene.item(button).unwrap().node.width;
        if enabled {
            assert!(before > 160. && after < before, "{before} -> {after}");
        } else {
            assert_eq!((before, after), (64., 64.));
        }
    }
}

#[test]
fn viewport_zero_minima_distinguish_a_theme_entry_from_a_literal() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("app.forma"),
        "forma viewport\n\ntheme\n  box.zero: length = 0px\n",
    )
    .unwrap();
    let source = r#"component App:
  view:
    view width="100%" height="100%" min-width="box.zero":
      view position="absolute" right=0 bottom=0 width=20 height=20
"#;
    let build = |src: &str| {
        let plan = contract::compile_path_source(&dir.path().join("app.contract"), src).unwrap();
        exact_core_engine::CoreEngine::new(&plan, 1, host(VIEWPORT))
    };
    build(&source.replace("box.zero", "0px")).unwrap();
    let refusal = build(source).err().unwrap();
    assert!(
        refusal.contains("layout.positioned-viewport-geometry"),
        "{refusal}"
    );
}

#[test]
fn viewport_zero_minima_refuse_a_margin_that_can_move_the_root() {
    let source = r#"component App:
  view:
    view width="100%" height="100%" min-width=0 min-height=0:
      view height=10 margin-top=8
      view position="absolute" right=0 bottom=0 width=20 height=20
"#;
    let plan = contract::compile(source).unwrap();
    let refusal = exact_core_engine::CoreEngine::new(&plan, 1, host(VIEWPORT))
        .err()
        .unwrap();
    assert!(
        refusal.contains("layout.positioned-viewport-geometry"),
        "{refusal}"
    );
}

#[test]
fn viewport_zero_minima_keep_an_absolute_child_at_the_resized_corner() {
    let source = r#"component App:
  view:
    view width="100%" height="100%" min-width=0 min-height=0:
      view position="absolute" right=0 bottom=0 width=20 height=20
      text "Box"
"#;
    let plan = contract::compile(source).unwrap();
    let mut engine = exact_core_engine::CoreEngine::new(&plan, 1, host(VIEWPORT)).unwrap();
    engine.open("/").unwrap();
    let mut scene = Snapshot::default();
    let resized = Viewport {
        width: 481.5,
        height: 240.25,
        ..VIEWPORT
    };
    for (step, size) in [VIEWPORT, resized, VIEWPORT].into_iter().enumerate() {
        if step != 0 {
            assert_eq!(engine.resize(size), Verdict::Accepted);
        }
        let (width, height) = (size.width, size.height);
        let ack = received(&mut engine, &mut scene);
        assert_eq!(engine.acknowledge(ack), Verdict::Accepted);
        let root = scene.item(scene.tables().roots[0]).unwrap();
        assert_eq!((root.node.x, root.node.y), (0., 0.));
        assert_eq!((root.node.width, root.node.height), (width, height));
        let child = &scene.item(root.children[0]).unwrap().node;
        assert_eq!((child.x, child.y), (width - 20., height - 20.));
        assert_eq!((child.width, child.height), (20., 20.));
    }
}
