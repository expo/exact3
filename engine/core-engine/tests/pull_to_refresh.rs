#![cfg(exact_native)]
//! End-to-end hostless CoreEngine + core-link verification for native pull-to-refresh (`P9` / `P13`):
//! - Projects `Table::Refresh` (`node`, `flags` bit 0 = `refreshing`, bit 1 = `has_handler`)
//!   ONLY on `<scroll>` / `<list>` (`Kind::Scroll`) nodes binding `refresh=` or `refreshing=`.
//! - Leaves plain `<scroll>` and non-scroll containers without `Table::Refresh` rows.
//! - Updates `Table::Refresh` incrementally (`whole == 0`) when `refreshing` toggles.
//! - Dispatches `NativeEvent::Refresh` (both direct `post` and captured `post_shown`) to
//!   `EventKind::Refresh` and mutates Contract state.
//! - Fails closed (`Verdict::Dropped`, P13) for disabled, inert, non-scroll, handler-less,
//!   unmounted, and stale-generation/stale-revision targets.
//! - Verifies `exact_core_link::plan_uses_refresh` is `false` on `apps/hello/app.contract` (`P9`).

use exact_core_engine::{CoreEngine, HostInputs};
use exact_core_plan::StyleColumn;
use exact_engine_api::{
    Answered, Engine, Event, Question, ShownInputs, StyledPlatform, Verdict, Viewport,
};
use exact_plan::Plan;
use exact_scene::{Acknowledgement, Kind, Metrics, NativeEvent, Refresh, Snapshot, Target};
use std::path::Path;

struct FixedMeasure;
impl StyledPlatform for FixedMeasure {
    fn measure(&self, r: &exact_scene::text::Measurement<'_>) -> Metrics {
        let text: String = r.runs.iter().map(|run| run.text.as_ref()).collect();
        Metrics::new((text.len() as f32 * 8.0).max(8.0), 20.0, 15.0)
    }
}

fn compile_source(source: &str) -> Plan {
    let plan = contract::compile(source).expect("contract compiles");
    Plan::decode(&plan.encode()).expect("plan decodes")
}

fn boot(plan: Plan) -> (CoreEngine, Snapshot) {
    let host = HostInputs {
        viewport: Viewport {
            width: 390.0,
            height: 844.0,
            font: 16.0,
        },
        platform: Box::new(FixedMeasure),
        column: StyleColumn::Web,
    };
    let mut engine = CoreEngine::new(plan, 1, host).expect("CoreEngine boots");
    let mut snapshot = Snapshot::default();
    engine.open("/").expect("open root");
    let _ = apply_next(&mut engine, &mut snapshot);
    (engine, snapshot)
}

fn apply_next(engine: &mut CoreEngine, snapshot: &mut Snapshot) -> Option<u32> {
    let rev = engine.take_revision().expect("take revision")?;
    let whole = rev.header.whole;
    snapshot.apply(&rev).expect("apply revision");
    assert_eq!(
        engine.acknowledge(Acknowledgement {
            session: rev.header.session,
            generation: rev.header.generation,
            revision: rev.header.revision,
        }),
        Verdict::Accepted
    );
    Some(whole)
}

fn find_node(engine: &mut CoreEngine, test_id: &str) -> u32 {
    let Ok(Answered::Node(Some(node))) = engine.sync(Question::Find {
        test_id: test_id.into(),
    }) else {
        panic!("missing node with testId `{test_id}`");
    };
    node
}

fn node_text(snapshot: &Snapshot, node: u32) -> String {
    snapshot
        .row::<exact_scene::Text>(node)
        .map(|(_, s)| s.clone())
        .unwrap_or_default()
}

#[test]
fn plan_uses_refresh_predicate_is_p9_opt_in() {
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let hello =
        contract::compile_path(&repo_root.join("apps/hello/app.contract")).expect("compile hello");
    let hello = Plan::decode(&hello.encode()).expect("decode hello");
    assert!(
        !exact_core_link::plan_uses_refresh(&hello),
        "apps/hello must not opt into refresh (P9)"
    );

    let plain_scroll = compile_source(
        r#"component App
  view
    scroll height=200
      text "Plain"
"#,
    );
    assert!(!exact_core_link::plan_uses_refresh(&plain_scroll));

    let scroll_handler = compile_source(
        r#"component App
  state count = 0
  action reload
    count = count + 1
  view
    scroll refresh=reload height=200
      text `${count}`
"#,
    );
    assert!(exact_core_link::plan_uses_refresh(&scroll_handler));

    let scroll_prop_only = compile_source(
        r#"component App
  state busy = false
  view
    scroll refreshing=busy height=200
      text "Loading"
"#,
    );
    assert!(exact_core_link::plan_uses_refresh(&scroll_prop_only));

    let list_handler = compile_source(
        r#"component App
  state count = 0
  state items = ["a", "b"]
  action reload
    count = count + 1
  view
    list refresh=reload height=200
      for item in items key=item
        text item
"#,
    );
    assert!(exact_core_link::plan_uses_refresh(&list_handler));
}

#[test]
fn scroll_and_list_project_refresh_table_and_dispatch_refresh_event() {
    let source = r#"component App
  state scrollCount = 0
  state listCount = 0
  state scrollBusy = false
  state listBusy = false
  state onlyBusy = false
  state items = ["one", "two"]
  action onScrollRefresh
    scrollCount = scrollCount + 1
    scrollBusy = true
  action onListRefresh
    listCount = listCount + 1
    listBusy = true
  action finishAll
    scrollBusy = false
    listBusy = false
    onlyBusy = !onlyBusy
  view
    column testId="col"
      scroll refresh=onScrollRefresh refreshing=scrollBusy height=160 testId="scroll-ref"
        text "Scroll body"
      list refresh=onListRefresh refreshing=listBusy height=160 testId="list-ref"
        for item in items key=item
          text item
      scroll refreshing=onlyBusy height=80 testId="scroll-prop-only"
        text "Prop only"
      scroll height=80 testId="scroll-plain"
        text "Plain"
      button press=finishAll testId="finish"
        text "Finish"
      text `${scrollCount}|${listCount}|${scrollBusy}|${listBusy}` testId="status"
"#;
    let plan = compile_source(source);
    assert!(exact_core_link::plan_uses_refresh(&plan));
    let admission = exact_core_link::admit(&plan).expect("admit plan");
    assert!(admission.missing.is_empty(), "{:?}", admission.missing);

    let (mut engine, mut snapshot) = boot(plan);

    let scroll_ref = find_node(&mut engine, "scroll-ref");
    let list_ref = find_node(&mut engine, "list-ref");
    let prop_only = find_node(&mut engine, "scroll-prop-only");
    let scroll_plain = find_node(&mut engine, "scroll-plain");
    let col = find_node(&mut engine, "col");
    let finish = find_node(&mut engine, "finish");
    let status = find_node(&mut engine, "status");

    assert_eq!(
        snapshot.item(scroll_ref).unwrap().node.kind,
        Kind::Scroll as u32
    );
    assert_eq!(
        snapshot.item(list_ref).unwrap().node.kind,
        Kind::Scroll as u32
    );
    assert_eq!(
        snapshot.item(prop_only).unwrap().node.kind,
        Kind::Scroll as u32
    );

    // Table::Refresh projection: only scroll/list nodes with refresh= or refreshing=.
    assert_eq!(snapshot.row::<Refresh>(scroll_ref).unwrap().0.flags, 0b10);
    assert_eq!(snapshot.row::<Refresh>(list_ref).unwrap().0.flags, 0b10);
    assert_eq!(snapshot.row::<Refresh>(prop_only).unwrap().0.flags, 0b00);
    assert!(snapshot.row::<Refresh>(scroll_plain).is_none());
    assert!(snapshot.row::<Refresh>(col).is_none());

    // Direct NativeEvent::Refresh on <scroll> mutates state and flips refreshing bit incrementally.
    let target = Target::new(
        snapshot.header.revision,
        scroll_ref,
        snapshot.item(scroll_ref).unwrap().node.generation,
    );
    assert_eq!(
        engine.post(Event::Native {
            target,
            kind: NativeEvent::Refresh,
            request: 0,
            value: String::new(),
        }),
        Verdict::Queued
    );
    assert_eq!(engine.run(), Verdict::Accepted);
    assert_eq!(apply_next(&mut engine, &mut snapshot), Some(0));
    assert_eq!(snapshot.row::<Refresh>(scroll_ref).unwrap().0.flags, 0b11);
    assert_eq!(node_text(&snapshot, status), "1|0|true|false");

    // Captured shown-authority NativeEvent::Refresh on <list>.
    let identity = engine.shown_identity();
    let list_gen = snapshot.item(list_ref).unwrap().node.generation;
    let list_rev = snapshot.header.revision;
    assert_eq!(
        engine.post_shown(
            identity,
            list_rev,
            list_gen,
            Event::Native {
                target: Target::new(list_rev, list_ref, list_gen),
                kind: NativeEvent::Refresh,
                request: 0,
                value: String::new(),
            },
        ),
        Verdict::Queued
    );
    assert_eq!(engine.run(), Verdict::Accepted);
    assert_eq!(apply_next(&mut engine, &mut snapshot), Some(0));
    assert_eq!(snapshot.row::<Refresh>(list_ref).unwrap().0.flags, 0b11);
    assert_eq!(node_text(&snapshot, status), "1|1|true|true");

    // Stale shown generation is dropped fail-closed on run().
    assert_eq!(
        engine.post_shown(
            identity,
            list_rev,
            list_gen + 1,
            Event::Native {
                target: Target::new(list_rev, list_ref, list_gen + 1),
                kind: NativeEvent::Refresh,
                request: 0,
                value: String::new(),
            },
        ),
        Verdict::Queued
    );
    assert_eq!(engine.run(), Verdict::Dropped);

    // Toggling refreshing=false on scroll+list and refreshing=true on prop-only updates incrementally.
    assert_eq!(engine.post(Event::Press { node: finish }), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    assert_eq!(apply_next(&mut engine, &mut snapshot), Some(0));
    assert_eq!(snapshot.row::<Refresh>(scroll_ref).unwrap().0.flags, 0b10);
    assert_eq!(snapshot.row::<Refresh>(list_ref).unwrap().0.flags, 0b10);
    assert_eq!(snapshot.row::<Refresh>(prop_only).unwrap().0.flags, 0b01);
    assert_eq!(node_text(&snapshot, status), "1|1|false|false");
}

#[test]
fn native_refresh_fails_closed_for_disabled_inert_non_scroll_no_handler_and_stale_targets() {
    let source = r#"component App
  state hits = 0
  state busy = false
  action bumped
    hits = hits + 1
  view
    column testId="col"
      scroll refresh=bumped disabled=true height=100 testId="scroll-disabled"
        text "Disabled"
      column inert=true
        scroll refresh=bumped height=100 testId="scroll-inert"
          text "Inert"
      scroll refreshing=busy height=100 testId="scroll-prop-only"
        text "No handler"
      scroll refresh=bumped height=100 testId="scroll-live"
        text "Live"
      text `${hits}` testId="hits"
"#;
    let plan = compile_source(source);
    let (mut engine, mut snapshot) = boot(plan);

    let col = find_node(&mut engine, "col");
    let scroll_disabled = find_node(&mut engine, "scroll-disabled");
    let scroll_inert = find_node(&mut engine, "scroll-inert");
    let scroll_prop_only = find_node(&mut engine, "scroll-prop-only");
    let scroll_live = find_node(&mut engine, "scroll-live");
    let hits = find_node(&mut engine, "hits");

    fn post_refresh(
        engine: &mut CoreEngine,
        snapshot: &Snapshot,
        node: u32,
        gen_offset: u32,
    ) -> Verdict {
        let generation = snapshot
            .item(node)
            .map(|i| i.node.generation.wrapping_add(gen_offset))
            .unwrap_or(1);
        let target = Target::new(snapshot.header.revision, node, generation);
        assert_eq!(
            engine.post(Event::Native {
                target,
                kind: NativeEvent::Refresh,
                request: 0,
                value: String::new(),
            }),
            Verdict::Queued
        );
        engine.run()
    }

    // P13 fail-closed rejections: every invalid target must drop and leave state untouched.
    assert_eq!(
        post_refresh(&mut engine, &snapshot, scroll_disabled, 0),
        Verdict::Dropped
    );
    assert_eq!(
        post_refresh(&mut engine, &snapshot, scroll_inert, 0),
        Verdict::Dropped
    );
    assert_eq!(
        post_refresh(&mut engine, &snapshot, scroll_prop_only, 0),
        Verdict::Dropped
    );
    assert_eq!(
        post_refresh(&mut engine, &snapshot, col, 0),
        Verdict::Dropped
    );
    assert_eq!(
        post_refresh(&mut engine, &snapshot, scroll_live, 1),
        Verdict::Dropped
    );
    assert_eq!(
        post_refresh(&mut engine, &snapshot, scroll_live + 9999, 0),
        Verdict::Dropped
    );
    assert_eq!(node_text(&snapshot, hits), "0");

    // Shown-authority path also fails closed for disabled and inert scroll nodes.
    let identity = engine.shown_identity();
    for blocked in [scroll_disabled, scroll_inert] {
        let gen = snapshot.item(blocked).unwrap().node.generation;
        let rev = snapshot.header.revision;
        assert_eq!(
            engine.post_shown(
                identity,
                rev,
                gen,
                Event::Native {
                    target: Target::new(rev, blocked, gen),
                    kind: NativeEvent::Refresh,
                    request: 0,
                    value: String::new(),
                },
            ),
            Verdict::Queued
        );
        assert_eq!(engine.run(), Verdict::Dropped);
    }

    // Live enabled non-inert scroll with refresh= handler still delivers cleanly via post_shown.
    let live_gen = snapshot.item(scroll_live).unwrap().node.generation;
    let live_rev = snapshot.header.revision;
    assert_eq!(
        engine.post_shown(
            identity,
            live_rev,
            live_gen,
            Event::Native {
                target: Target::new(live_rev, scroll_live, live_gen),
                kind: NativeEvent::Refresh,
                request: 0,
                value: String::new(),
            },
        ),
        Verdict::Queued
    );
    assert_eq!(engine.run(), Verdict::Accepted);
    let _ = apply_next(&mut engine, &mut snapshot);
    assert_eq!(node_text(&snapshot, hits), "1");
}

#[test]
fn native_refresh_enforces_target_authorization_revision_and_empty_payload() {
    let source = r#"component App
  state aHits = 0
  state bHits = 0
  action onA
    aHits = aHits + 1
  action onB
    bHits = bHits + 1
  view
    column
      scroll refresh=onA height=100 testId="scroll-a"
        text "A"
      scroll refresh=onB height=100 testId="scroll-b"
        text "B"
      text `${aHits}|${bHits}` testId="counts"
"#;
    let plan = compile_source(source);
    let (mut engine, mut snapshot) = boot(plan);

    let scroll_a = find_node(&mut engine, "scroll-a");
    let scroll_b = find_node(&mut engine, "scroll-b");
    let counts = find_node(&mut engine, "counts");

    let rev = snapshot.header.revision;
    let gen_a = snapshot.item(scroll_a).unwrap().node.generation;
    let gen_b = snapshot.item(scroll_b).unwrap().node.generation;
    let target_a = Target::new(rev, scroll_a, gen_a);
    let target_b = Target::new(rev, scroll_b, gen_b);

    // (b) Direct `post` must reject revision 0 and future revisions (matching `post_shown`).
    for bad_rev in [0, rev + 1] {
        assert_eq!(
            engine.post(Event::Native {
                target: Target::new(bad_rev, scroll_a, gen_a),
                kind: NativeEvent::Refresh,
                request: 0,
                value: String::new(),
            }),
            Verdict::Queued
        );
        assert_eq!(engine.run(), Verdict::Dropped, "bad_rev={bad_rev}");
    }

    // (c) Direct `post` must reject non-empty payload and non-zero request ID.
    assert_eq!(
        engine.post(Event::Native {
            target: target_a,
            kind: NativeEvent::Refresh,
            request: 0,
            value: "unexpected".into(),
        }),
        Verdict::AppRefused
    );
    assert_eq!(
        engine.post(Event::Native {
            target: target_a,
            kind: NativeEvent::Refresh,
            request: 7,
            value: String::new(),
        }),
        Verdict::AppRefused
    );

    // Capture shown identity for `post_shown` and `dispatch_published_shown` checks.
    let identity = engine.shown_identity();

    // (c) `post_shown` must reject non-empty payload and non-zero request ID.
    assert_eq!(
        engine.post_shown(
            identity,
            rev,
            gen_a,
            Event::Native {
                target: target_a,
                kind: NativeEvent::Refresh,
                request: 0,
                value: "unexpected".into(),
            },
        ),
        Verdict::AppRefused
    );
    assert_eq!(
        engine.post_shown(
            identity,
            rev,
            gen_a,
            Event::Native {
                target: target_a,
                kind: NativeEvent::Refresh,
                request: 9,
                value: String::new(),
            },
        ),
        Verdict::AppRefused
    );

    // (a) `dispatch_published_shown` authorizing target B while Event::Native embeds target A
    //     (both direct and wrapped in `Event::Shown`) MUST drop with counters untouched (`0|0`).
    assert_eq!(
        engine.dispatch_published_shown(
            identity,
            target_b,
            Event::Native {
                target: target_a,
                kind: NativeEvent::Refresh,
                request: 0,
                value: String::new(),
            },
            |_, authorized| authorized == target_b,
        ),
        Verdict::Dropped
    );
    assert_eq!(
        engine.dispatch_published_shown(
            identity,
            target_b,
            Event::Shown {
                revision: target_a.revision,
                generation: target_a.generation,
                input: Box::new(Event::Native {
                    target: target_a,
                    kind: NativeEvent::Refresh,
                    request: 0,
                    value: String::new(),
                }),
            },
            |_, authorized| authorized == target_b,
        ),
        Verdict::Dropped
    );

    // `dispatch_published_shown` must also reject non-empty value, non-zero request, and bad revisions.
    assert_eq!(
        engine.dispatch_published_shown(
            identity,
            target_a,
            Event::Native {
                target: target_a,
                kind: NativeEvent::Refresh,
                request: 1,
                value: String::new(),
            },
            |_, _| true,
        ),
        Verdict::AppRefused
    );
    assert_eq!(
        engine.dispatch_published_shown(
            identity,
            target_a,
            Event::Native {
                target: target_a,
                kind: NativeEvent::Refresh,
                request: 0,
                value: "x".into(),
            },
            |_, _| true,
        ),
        Verdict::AppRefused
    );
    for bad_rev in [0, rev + 1] {
        let bad = Target::new(bad_rev, scroll_a, gen_a);
        assert_eq!(
            engine.dispatch_published_shown(
                identity,
                bad,
                Event::Native {
                    target: bad,
                    kind: NativeEvent::Refresh,
                    request: 0,
                    value: String::new(),
                },
                |_, _| true,
            ),
            Verdict::Dropped,
            "dispatch_published_shown bad_rev={bad_rev}"
        );
    }
    assert!(
        apply_next(&mut engine, &mut snapshot).is_none(),
        "rejected refresh events must not publish a revision"
    );
    assert_eq!(node_text(&snapshot, counts), "0|0");

    // Matching authorized target B delivers cleanly to B only.
    assert_eq!(
        engine.dispatch_published_shown(
            identity,
            target_b,
            Event::Native {
                target: target_b,
                kind: NativeEvent::Refresh,
                request: 0,
                value: String::new(),
            },
            |_, authorized| authorized == target_b,
        ),
        Verdict::Accepted
    );
    let _ = apply_next(&mut engine, &mut snapshot);
    assert_eq!(node_text(&snapshot, counts), "0|1");
}

#[test]
fn admission_refuses_non_scroll_refresh_and_non_native_emit_targets() {
    let box_handler = compile_source(
        r#"component App
  state count = 0
  action reload
    count = count + 1
  view
    column refresh=reload
      text `${count}`
"#,
    );
    assert!(!exact_core_link::plan_uses_refresh(&box_handler));
    let missing = exact_core_link::admit(&box_handler).unwrap().missing;
    assert!(
        missing.contains_key("handlers.refresh-target"),
        "expected handlers.refresh-target refusal, got {missing:?}"
    );

    let box_prop = compile_source(
        r#"component App
  state busy = true
  view
    column refreshing=busy
      text "Not a scroll"
"#,
    );
    assert!(!exact_core_link::plan_uses_refresh(&box_prop));
    let missing = exact_core_link::admit(&box_prop).unwrap().missing;
    assert!(
        missing.contains_key("prop.refreshing-target"),
        "expected prop.refreshing-target refusal, got {missing:?}"
    );

    let valid_scroll = compile_source(
        r#"component App
  state busy = false
  action reload
    busy = true
  view
    scroll refresh=reload refreshing=busy height=200
      text "Feed"
"#,
    );
    assert!(exact_core_link::plan_uses_refresh(&valid_scroll));
    assert!(exact_core_link::emit(&valid_scroll).is_err());
    assert!(exact_core_link::emit_terminal(&valid_scroll).is_err());
    assert!(exact_core_link::emit_native(&valid_scroll, false, false, false, false).is_err());
    assert!(exact_core_link::emit_native(&valid_scroll, false, false, true, false).is_ok());
}
