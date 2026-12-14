use super::*;

const SOURCE: &str = r#"
routes nav:
  home "/":
    detail "/detail"
    info "/info"
component App:
  state segment = "Map"
  action follow(url: string):
    nav = push(nav, url)
  action pop:
    nav = back(nav)
  action selectActivities:
    segment = "Activities"
  view:
    main navigationKey=`${top(nav).id}` navigationBack="back" navigate=follow width="100%" height="100%":
      for e in stack(nav) key=e.id:
        if e.name == "home":
          column navigationKey=`${e.id}` navigationSplit="split" testId="sidebar" position="absolute" inset=0:
            header:
              h2 "Library"
            link href="/detail" height=64:
              text "Open landmark"
        if e.name == "detail":
          column navigationKey=`${e.id}` testId="detail" position="absolute" inset=0:
            header:
              h2 "Landmark"
            link href="/info" height=64:
              text "Show Info"
            text "Mountain trail"
        if e.name == "info":
          for l in ["one"] key=l:
            column navigationKey=`${e.id}` navigationPresentation="modal" navigationInspector=true testId="info" position="absolute" inset=0 display="flex" flex-direction="column":
              text "Information"
              button "Close" press=pop
              button "Show activities" press=selectActivities
              text segment
              column flex=1
              text "End of information"
"#;

#[test]
fn keyed_info_is_a_sheet_until_the_host_attaches_it() {
    let plan = compile(SOURCE);
    assert_eq!(
        plan.routes[2].presentation,
        exact_plan::RoutePresentation::Sheet
    );
    assert_eq!(plan.route_inspectors.len(), 1);
    assert_eq!(plan.route_inspectors[0].route.0, 2);
    assert!(!plan.uses_frames_format());
    let mut engine = CoreEngine::new(&plan, 1, host(sample_at(1024., 810.).viewport())).unwrap();
    engine.open("/info").unwrap();
    let mut scene = Snapshot::default();
    sync_snapshot(&mut engine, &mut scene);
    let id = node_id(&mut engine, "info");
    let row = scene
        .entries()
        .into_iter()
        .find(|(e, _)| e.node == id)
        .unwrap()
        .0;
    assert_ne!(row.modal_group, 0);
    assert!(!scene.inert(id));
    assert!(scene.inert(node_id(&mut engine, "sidebar")));
}

#[test]
fn keyed_info_declined_by_an_expanded_host_keeps_the_sheet_until_back() {
    let plan = compile(
        &SOURCE
            .replace("    info \"/info\"", "      info \"/detail/info\"")
            .replace("href=\"/info", "href=\"/detail/info"),
    );
    let mut engine = CoreEngine::new(&plan, 1, host(sample_at(390., 810.).viewport())).unwrap();
    engine.open("/detail/info").unwrap();
    let mut scene = Snapshot::default();
    sync_snapshot(&mut engine, &mut scene);
    let id = node_id(&mut engine, "info");
    let detail = node_id(&mut engine, "detail");
    assert_eq!(
        engine.resize_with_sample(sample_at(1024., 810.)),
        Verdict::Accepted
    );
    sync_snapshot(&mut engine, &mut scene);
    let owner = ContentOwnerId {
        node: id,
        generation: scene.item(id).unwrap().node.generation,
    };
    let row = scene
        .entries()
        .into_iter()
        .find(|(e, _)| e.node == id)
        .unwrap()
        .0;
    assert_ne!(row.modal_group, 0);
    assert_eq!(
        engine.attach_inspector(row.visit, owner, false),
        Verdict::Idle
    );
    assert!(scene.inert(detail) && !scene.inert(id));
    assert_eq!(engine.post(exact_engine_api::Event::Back), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    sync_snapshot(&mut engine, &mut scene);
    assert_eq!(engine.url(), "/detail");
    assert!(!scene.inert(detail));
}

#[test]
fn keyed_info_attaches_only_to_its_live_detail_and_back_commits_once() {
    use exact_engine_api::Event;
    let src = SOURCE
        .replace("    info \"/info\"", "      info \"/detail/info\"")
        .replace("href=\"/info", "href=\"/detail/info");
    let plan = compile(&src);
    for action in ["back", "close", "compact", "fold", "reopen"] {
        let mut engine =
            CoreEngine::new(&plan, 1, host(sample_at(1024., 810.).viewport())).unwrap();
        engine.open("/detail/info").unwrap();
        let mut scene = Snapshot::default();
        sync_snapshot(&mut engine, &mut scene);
        let id = node_id(&mut engine, "info");
        let detail = node_id(&mut engine, "detail");
        let owner = ContentOwnerId {
            node: id,
            generation: scene.item(id).unwrap().node.generation,
        };
        let visit = scene
            .entries()
            .into_iter()
            .find(|(e, _)| e.node == id)
            .unwrap()
            .0
            .visit;
        assert!(scene.inert(detail));
        let stale = ContentOwnerId {
            generation: owner.generation + 1,
            ..owner
        };
        assert_eq!(engine.attach_inspector(visit, stale, true), Verdict::Idle);
        assert_eq!(
            engine.attach_inspector(visit + 1, owner, true),
            Verdict::Idle
        );
        assert_eq!(
            engine.attach_inspector(visit, owner, true),
            Verdict::Accepted
        );
        sync_snapshot(&mut engine, &mut scene);
        assert!(!scene.inert(detail) && !scene.inert(id));
        assert_eq!(engine.attach_inspector(visit, owner, true), Verdict::Idle);
        assert!(engine.take_revision().unwrap().is_none());
        if matches!(action, "fold" | "reopen") {
            assert_eq!(
                engine.resize_with_sample(sample_at(390., 810.)),
                Verdict::Accepted
            );
            sync_snapshot(&mut engine, &mut scene);
            assert_eq!(node_id(&mut engine, "info"), id);
            assert_eq!(scene.item(id).unwrap().node.generation, owner.generation);
            assert!(scene.inert(detail));
            assert_eq!(engine.attach_inspector(visit, owner, true), Verdict::Idle);
            if action == "reopen" {
                assert_eq!(
                    engine.resize_with_sample(sample_at(1024., 810.)),
                    Verdict::Accepted
                );
                sync_snapshot(&mut engine, &mut scene);
                assert_eq!(
                    engine.attach_inspector(visit, owner, true),
                    Verdict::Accepted
                );
                sync_snapshot(&mut engine, &mut scene);
                assert!(!scene.inert(detail));
            }
        }
        if action == "compact" {
            assert_eq!(
                engine.attach_inspector(visit, owner, false),
                Verdict::Accepted
            );
            sync_snapshot(&mut engine, &mut scene);
            assert!(scene.inert(detail));
        }
        let event = if action == "close" {
            Event::DismissModal {
                modal_root_visit: visit,
            }
        } else {
            Event::Back
        };
        assert_eq!(engine.post(event), Verdict::Queued);
        assert_eq!(engine.run(), Verdict::Accepted);
        sync_snapshot(&mut engine, &mut scene);
        assert_eq!(
            engine.url(),
            if matches!(action, "back" | "reopen") {
                "/"
            } else {
                "/detail"
            }
        );
        assert_eq!(engine.attach_inspector(visit, owner, true), Verdict::Idle);
    }
}

#[test]
fn keyed_info_requires_a_keyed_sheet_and_unique_valid_routes() {
    for src in [
        SOURCE.replace("navigationPresentation=\"modal\"", ""),
        SOURCE.replace("navigationInspector=true", "navigationInspector=false"),
        SOURCE.replace("for l in", "for e in"),
        SOURCE.replace(
            "navigationKey=`${e.id}` navigationPresentation",
            "navigationKey=\"info\" navigationPresentation",
        ),
    ] {
        assert!(contract::compile(&src).is_err(), "{src}");
    }
    let plain = compile(&SOURCE.replace("navigationInspector=true", ""));
    assert!(plain.route_inspectors.is_empty());
    let mut plan = compile(SOURCE);
    plan.route_inspectors.push(plan.route_inspectors[0].clone());
    assert!(Plan::decode(&plan.encode()).is_err());
    plan.route_inspectors.pop();
    for route in [0, 1, 3] {
        plan.route_inspectors[0].route.0 = route;
        assert!(Plan::decode(&plan.encode()).is_err());
    }
}

#[cfg(exact_native)]
#[test]
fn keyed_info_back_guard_survives_sheet_to_inspector_move() {
    let src = SOURCE
        .replace("    info \"/info\"", "      second \"/detail/second\":\n        info \"/detail/second/info\"")
        .replace("            link href=\"/info\"", r#"            link href="/detail/second" height=64:
              text "Go deeper"
        if e.name == "second":
          column navigationKey=`${e.id}` testId="second" position="absolute" inset=0:
            header:
              h2 "Second Landmark"
            link href="/detail/second/info""#)
        .replace("  action pop:", "  action guarded:\n    if segment == \"Activities\":\n      nav = back(nav)\n    else:\n      segment = \"Activities\"\n  action pop:");
    for guard_info in [true, false] {
        let guarded = if guard_info {
            src.replace(
                "button \"Close\" press=pop",
                "button id=\"back\" press=guarded \"Close\"",
            )
        } else {
            src.replace("            link href=\"/detail/second/info\"", "            button id=\"back\" press=guarded \"Leave\"\n            link href=\"/detail/second/info\"")
        };
        let plan = compile(&guarded);
        let mut engine = CoreEngine::new(&plan, 1, host(sample_at(390., 810.).viewport())).unwrap();
        engine.attach_app(exact_core_engine::ExactApp::new(plan), true, || {});
        engine.open("/detail/second/info").unwrap();
        let mut scene = Snapshot::default();
        sync_snapshot(&mut engine, &mut scene);
        let id = node_id(&mut engine, "info");
        let owner = ContentOwnerId {
            node: id,
            generation: scene.item(id).unwrap().node.generation,
        };
        let visit = scene
            .entries()
            .into_iter()
            .find(|(e, _)| e.node == id)
            .unwrap()
            .0
            .visit;
        assert_eq!(
            engine.resize_with_sample(sample_at(1024., 810.)),
            Verdict::Accepted
        );
        sync_snapshot(&mut engine, &mut scene);
        assert_eq!(
            engine.attach_inspector(visit, owner, true),
            Verdict::Accepted
        );
        sync_snapshot(&mut engine, &mut scene);
        let second = node_id(&mut engine, "second");
        let selected = |scene: &Snapshot| {
            let rows = scene.entries();
            let row = rows.into_iter().find(|(e, _)| e.node == second).unwrap().0;
            assert_eq!(row.column, 1);
            assert_ne!(row.back_guarded(), guard_info);
            assert!(!scene.inert(second));
            row.visit
        };
        let original = selected(&scene);
        for target in ["/detail/second/info", "/detail/second"] {
            let entry = scene
                .entries()
                .into_iter()
                .find(|(e, _)| e.visit == visit)
                .unwrap()
                .0;
            assert_eq!(entry.back_guarded(), guard_info);
            assert_eq!(entry.column, 3);
            assert_eq!(engine.post(exact_engine_api::Event::Back), Verdict::Queued);
            assert_eq!(engine.run(), Verdict::Accepted);
            sync_snapshot(&mut engine, &mut scene);
            assert_eq!(engine.url(), target);
            assert_eq!(selected(&scene), original);
        }
    }
}

#[test]
fn keyed_info_replacement_must_establish_its_own_attachment() {
    use exact_engine_api::Event;
    let src = SOURCE
        .replace("    info \"/info\"", "      info \"/detail/info\"")
        .replace("href=\"/info", "href=\"/detail/info")
        .replace("for l in [\"one\"]", "for l in [segment]")
        .replace(
            "press=selectActivities",
            "press=selectActivities testId=\"change\"",
        );
    let plan = compile(&src);
    for attach in [false, true] {
        let mut engine =
            CoreEngine::new(&plan, 1, host(sample_at(1024., 810.).viewport())).unwrap();
        engine.open("/detail/info").unwrap();
        let mut scene = Snapshot::default();
        sync_snapshot(&mut engine, &mut scene);
        let id = node_id(&mut engine, "info");
        let owner = ContentOwnerId {
            node: id,
            generation: scene.item(id).unwrap().node.generation,
        };
        let visit = scene
            .entries()
            .into_iter()
            .find(|(e, _)| e.node == id)
            .unwrap()
            .0
            .visit;
        assert_eq!(
            engine.attach_inspector(visit, owner, true),
            Verdict::Accepted
        );
        sync_snapshot(&mut engine, &mut scene);
        let node = node_id(&mut engine, "change");
        assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
        assert_eq!(engine.run(), Verdict::Accepted);
        sync_snapshot(&mut engine, &mut scene);
        let id = node_id(&mut engine, "info");
        let fresh = ContentOwnerId {
            node: id,
            generation: scene.item(id).unwrap().node.generation,
        };
        assert_ne!(owner, fresh);
        let row = scene
            .entries()
            .into_iter()
            .find(|(e, _)| e.visit == visit)
            .unwrap()
            .0;
        assert_eq!(row.node, id);
        assert_ne!(row.modal_group, 0);
        assert_eq!(engine.attach_inspector(visit, owner, true), Verdict::Idle);
        assert_eq!(
            engine.attach_inspector(visit, fresh, attach),
            if attach {
                Verdict::Accepted
            } else {
                Verdict::Idle
            }
        );
        sync_snapshot(&mut engine, &mut scene);
        assert_eq!(scene.inert(node_id(&mut engine, "detail")), !attach);
        assert_eq!(engine.post(Event::Back), Verdict::Queued);
        assert_eq!(engine.run(), Verdict::Accepted);
        sync_snapshot(&mut engine, &mut scene);
        assert_eq!(engine.url(), if attach { "/" } else { "/detail" });
    }
}
