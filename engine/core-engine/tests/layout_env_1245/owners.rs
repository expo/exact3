use super::*;

fn routed_owners() -> (CoreEngine, Snapshot) {
    // Keep the actual Caltrain deck padding and cover policy without booting schedule data.
    let app = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/caltrain/app.contract"),
    )
    .unwrap();
    let deck = app
        .lines()
        .find(|l| l.contains("testId=\"deck-screen\""))
        .unwrap()
        .trim();
    let plan = compile(&r#"
routes nav
  home "/"
    edit "/edit" modal detents="large"

component App
  action present
    nav = push(nav, "/edit")
  action dismiss
    nav = back(nav)
  view
    main navigationKey=`${top(nav).id}` navigationBack="dismiss" viewport-fit="cover" width="100%" height="100%" testId="window"
      for e in stack(nav) key=e.id
        if e.name == "home"
          column navigationKey=`${e.id}` navigationBar="none" position="absolute" inset=0 testId="presenter"
            DECK
              button "Open" press=present testId="open"
        else
          column navigationKey=`${e.id}` position="absolute" inset=0 testId="sheet"
            column padding-top="var(--exact-safe-area-inset-top)"
              button "Close" press=dismiss testId="close"
            column position="absolute" top=-106 left=0 width=40 height=12 testId="bleed" padding-top="calc(var(--exact-safe-area-inset-top) + 4px)"
              column height=1 testId="depth"
"#.replace("DECK", deck));
    let mut sample = sample_at(402., 874.);
    sample.safe_area.top = 62.;
    sample.safe_area.bottom = 34.;
    let mut engine = CoreEngine::new(&plan, 1, host(sample.viewport())).unwrap();
    engine.open("/").unwrap();
    let mut scene = Snapshot::default();
    sync_snapshot(&mut engine, &mut scene);
    assert_eq!(engine.resize_with_sample(sample), Verdict::Accepted);
    sync_snapshot(&mut engine, &mut scene);
    (engine, scene)
}

#[test]
fn caltrain_cover_and_sheet_clear_once() {
    let (mut engine, mut scene) = routed_owners();
    assert_eq!(node_frame(&mut engine, &scene, "open").1, 82.);
    let presenter = mounted(&mut engine, &scene, "presenter");
    let viewport = engine.viewport_sample();
    let cover = OwnerSample {
        width: 402.,
        height: 874.,
        safe_area: viewport.safe_area,
        cover: 1,
    };
    assert!(matches!(
        engine.update_owner(presenter, Some(cover)),
        Verdict::Accepted | Verdict::Idle
    ));
    sync_snapshot(&mut engine, &mut scene);
    assert_eq!(engine.local_safe_area(presenter), Some(cover.safe_area));
    assert_eq!(
        node_frame(&mut engine, &scene, "presenter").1 + node_frame(&mut engine, &scene, "open").1,
        82.
    );
    let open = node_id(&mut engine, "open");
    engine.post(exact_engine_api::Event::Press { node: open });
    assert_eq!(engine.run(), Verdict::Accepted);
    sync_snapshot(&mut engine, &mut scene);
    let sheet = mounted(&mut engine, &scene, "sheet");
    let mut report = OwnerSample {
        width: 390.,
        height: 844.,
        cover: 0,
        safe_area: SafeAreaInsets {
            top: 106.,
            right: 10.,
            bottom: 34.,
            left: 20.,
        },
    };
    let close = mounted(&mut engine, &scene, "close");
    let bleed = mounted(&mut engine, &scene, "bleed");
    assert_eq!(
        engine.update_owner(close, Some(report)),
        Verdict::AppRefused
    );
    for top in [106., 47.] {
        report.safe_area.top = top;
        assert_eq!(engine.update_owner(sheet, Some(report)), Verdict::Accepted);
        sync_snapshot(&mut engine, &mut scene);
        assert_eq!(
            node_frame(&mut engine, &scene, "sheet"),
            (20., top, 360., 810. - top)
        );
        assert_eq!(
            engine.local_safe_area(close),
            Some(SafeAreaInsets::default())
        );
        assert_eq!(engine.local_safe_area(bleed).unwrap().top, top);
        assert_eq!(node_frame(&mut engine, &scene, "depth").1, top + 4.);
        assert_eq!(node_frame(&mut engine, &scene, "close").1, 0.);
        assert_eq!(
            node_frame(&mut engine, &scene, "presenter"),
            (0., 0., 402., 874.)
        );
        assert_eq!(node_frame(&mut engine, &scene, "open").1, 82.);
        assert_eq!(engine.viewport_sample(), viewport);
    }
    for width in [f32::NAN, f32::INFINITY, 0., 30.] {
        assert_eq!(
            engine.update_owner(sheet, Some(OwnerSample { width, ..report })),
            Verdict::AppRefused
        );
    }
    for top in [-1., f32::NAN, f32::INFINITY, 810.] {
        let mut invalid = report;
        invalid.safe_area.top = top;
        assert_eq!(
            engine.update_owner(sheet, Some(invalid)),
            Verdict::AppRefused
        );
    }
    assert!(engine.take_revision().unwrap().is_none());
    assert_eq!(engine.local_safe_area(bleed).unwrap().top, 47.);
    engine.post(exact_engine_api::Event::Press { node: close.node });
    assert_eq!(
        engine.update_owner(sheet, Some(report)),
        Verdict::AppRefused
    );
    sync_snapshot(&mut engine, &mut scene);
    assert_eq!(engine.local_safe_area(bleed), None);
    assert_eq!(engine.local_safe_area(presenter), Some(cover.safe_area));
    assert_eq!(node_frame(&mut engine, &scene, "open").1, 82.);
}

#[test]
fn owner_refusal_keeps_the_previous_allocation_and_reactive_restore() {
    let plan = compile(
        r#"
routes nav
  home "/"
component App
  state offset = 2
  action move
    offset = 9
  view
    main width="100%" height="100%"
      for e in stack(nav) key=e.id
        column navigationKey=`${e.id}` position="absolute" top=offset left=0 width=22000000 height=800 testId="owner"
          button "Move" press=move testId="move"
          text "abcdefghijkl" font-size=3000000
"#,
    );
    let mut engine =
        CoreEngine::new(&plan, 1, host(sample_at(25_000_000., 800.).viewport())).unwrap();
    engine.open("/").unwrap();
    let mut scene = Snapshot::default();
    sync_snapshot(&mut engine, &mut scene);
    let id = mounted(&mut engine, &scene, "owner");
    let mut report = OwnerSample {
        width: 24_000_000.,
        height: 800.,
        ..Default::default()
    };
    report.safe_area.top = 42.;
    assert_eq!(engine.update_owner(id, Some(report)), Verdict::Accepted);
    sync_snapshot(&mut engine, &mut scene);
    let frame = node_frame(&mut engine, &scene, "owner");
    assert_eq!((frame.1, frame.2), (42., 24_000_000.));
    // Twelve 3M-point lines overflow the solver when the allocation narrows.
    let mut bad = report;
    bad.width = 1.;
    bad.safe_area.top = 88.;
    assert_eq!(engine.update_owner(id, Some(bad)), Verdict::CommitRefused);
    assert!(engine.take_revision().unwrap().is_none());
    assert_eq!(engine.update_owner(id, Some(report)), Verdict::Idle);
    report.width = 23_000_000.;
    assert_eq!(engine.update_owner(id, Some(report)), Verdict::Accepted);
    sync_snapshot(&mut engine, &mut scene);
    let frame = node_frame(&mut engine, &scene, "owner");
    assert_eq!((frame.1, frame.2), (42., 23_000_000.));
    let node = node_id(&mut engine, "move");
    engine.post(exact_engine_api::Event::Press { node });
    assert_eq!(engine.run(), Verdict::Accepted);
    sync_snapshot(&mut engine, &mut scene);
    assert_eq!(node_frame(&mut engine, &scene, "owner"), frame);
    assert_eq!(engine.update_owner(id, None), Verdict::Accepted);
    sync_snapshot(&mut engine, &mut scene);
    assert_eq!(
        node_frame(&mut engine, &scene, "owner"),
        (0., 9., 22_000_000., 800.)
    );
}

#[test]
fn owner_observations_stop_at_the_scroll_port_and_restore_percentage_width() {
    let plan = compile(
        r#"
routes nav
  home "/"
component App
  view
    main width="100%" height="100%"
      for e in stack(nav) key=e.id
        column navigationKey=`${e.id}` position="absolute" top=0 width="100%" height="100%" testId="owner"
          scroll testId="port" height=240 margin-top=12
            column height=800 testId="content"
"#,
    );
    let mut engine = CoreEngine::new(&plan, 1, host(sample_at(402., 874.).viewport())).unwrap();
    engine.open("/").unwrap();
    let mut scene = Snapshot::default();
    sync_snapshot(&mut engine, &mut scene);
    let id = mounted(&mut engine, &scene, "owner");
    let port = mounted(&mut engine, &scene, "port");
    let content = mounted(&mut engine, &scene, "content");
    let mut report = OwnerSample {
        width: 360.,
        height: 800.,
        cover: 1,
        ..Default::default()
    };
    report.safe_area.top = 62.;
    report.safe_area.bottom = 34.;
    assert_eq!(engine.update_owner(id, Some(report)), Verdict::Accepted);
    sync_snapshot(&mut engine, &mut scene);
    assert_eq!(engine.local_safe_area(port).unwrap().top, 50.);
    assert_eq!(
        engine.local_safe_area(content),
        Some(SafeAreaInsets::default())
    );
    assert_eq!(engine.update_owner(id, None), Verdict::Accepted);
    sync_snapshot(&mut engine, &mut scene);
    assert_eq!(
        node_frame(&mut engine, &scene, "owner"),
        (0., 0., 402., 874.)
    );
    assert_eq!(engine.local_safe_area(port), None);
}

#[test]
fn self_moving_local_inset_refuses_without_publishing_intermediate_positions() {
    let plan = compile(
        r#"
routes nav
  home "/"
component App
  view
    main width="100%" height="100%"
      for e in stack(nav) key=e.id
        column navigationKey=`${e.id}` position="absolute" inset=0 testId="owner"
          column position="absolute" top="var(--exact-safe-area-inset-top)" height=20 testId="moving"
"#,
    );
    let mut engine = CoreEngine::new(&plan, 1, host(sample_at(402., 874.).viewport())).unwrap();
    engine.open("/").unwrap();
    let mut scene = Snapshot::default();
    sync_snapshot(&mut engine, &mut scene);
    let id = mounted(&mut engine, &scene, "owner");
    let mut report = OwnerSample {
        width: 402.,
        height: 874.,
        cover: 1,
        ..Default::default()
    };
    report.safe_area.top = 62.;
    // A cover box alternates between top=0 (62 exposed) and top=62 (0 exposed).
    assert_eq!(
        engine.update_owner(id, Some(report)),
        Verdict::CommitRefused
    );
    assert!(engine.take_revision().unwrap().is_none());
    assert_eq!(engine.local_safe_area(id), None);
    report.cover = 0;
    assert_eq!(engine.update_owner(id, Some(report)), Verdict::Accepted);
    sync_snapshot(&mut engine, &mut scene);
    assert_eq!(node_frame(&mut engine, &scene, "moving").1, 0.);
    assert_eq!(node_frame(&mut engine, &scene, "owner").1, 62.);
}

#[test]
fn local_math_combines_document_and_owner_without_crossing_between_siblings() {
    let plan = compile(
        r#"
routes nav
  home "/"
component App
  view
    main width="100%" height="100%"
      for e in stack(nav) key=e.id
        column navigationKey=`${e.id}` position="absolute" inset=0 testId="owner"
          column padding-top="calc(env(safe-area-inset-top) + var(--exact-safe-area-inset-top))" margin-top=10
            column height=12 testId="sum"
          column position="absolute" top=0 left=0 width=80 padding-left="var(--exact-safe-area-inset-left)"
            column height=12 testId="left"
"#,
    );
    let mut sample = sample_at(402., 874.);
    let mut engine = CoreEngine::new(&plan, 1, host(sample.viewport())).unwrap();
    engine.open("/").unwrap();
    let mut scene = Snapshot::default();
    sync_snapshot(&mut engine, &mut scene);
    let id = mounted(&mut engine, &scene, "owner");
    let mut report = OwnerSample {
        width: 402.,
        height: 874.,
        cover: 1,
        ..Default::default()
    };
    report.safe_area.top = 47.;
    report.safe_area.left = 12.;
    assert_eq!(engine.update_owner(id, Some(report)), Verdict::Accepted);
    sync_snapshot(&mut engine, &mut scene);
    for document in [62., 32.] {
        sample.safe_area.top = document;
        assert_eq!(engine.resize_with_sample(sample), Verdict::Accepted);
        sync_snapshot(&mut engine, &mut scene);
        assert_eq!(node_frame(&mut engine, &scene, "sum").1, document + 37.);
        assert_eq!(node_frame(&mut engine, &scene, "left").0, 12.);
    }
    report.safe_area.top = 24.;
    report.safe_area.left = 0.;
    assert_eq!(engine.update_owner(id, Some(report)), Verdict::Accepted);
    sync_snapshot(&mut engine, &mut scene);
    assert_eq!(node_frame(&mut engine, &scene, "sum").1, 46.);
    assert_eq!(node_frame(&mut engine, &scene, "left").0, 0.);
}

#[test]
fn visual_keyboard_only_reaches_outer_scroll_ports() {
    for (policy, expected) in [
        ("resizes-visual", 328.),
        ("overlays-content", 0.),
        ("resizes-content", 0.),
    ] {
        let plan = compile(
            &r#"
component App
  view
    main interactive-widget="POLICY" width="100%" height="100%"
      scroll height="100%" testId="outer"
        scroll height=874 testId="inner"
          column height=1000
        column height=500
"#
            .replace("POLICY", policy),
        );
        let mut sample = sample_at(402., 874.);
        let mut engine = CoreEngine::new(&plan, 1, host(sample.viewport())).unwrap();
        engine.open("/").unwrap();
        let mut scene = Snapshot::default();
        sync_snapshot(&mut engine, &mut scene);
        sample.keyboard_height = 328.;
        assert!(matches!(
            engine.resize_with_sample(sample),
            Verdict::Accepted | Verdict::Idle
        ));
        sync_snapshot(&mut engine, &mut scene);
        let outer = node_id(&mut engine, "outer");
        let inner = node_id(&mut engine, "inner");
        assert_eq!(
            engine
                .scroll_terms(scene.header.revision, outer)
                .unwrap()
                .keyboard
                .bottom,
            expected,
            "{policy}"
        );
        assert_eq!(
            engine
                .scroll_terms(scene.header.revision, inner)
                .unwrap()
                .keyboard
                .bottom,
            0.,
            "{policy}"
        );
    }
}

#[test]
fn fit_sheet_measures_children_while_owner_updates_edges_and_width() {
    let plan = compile(
        r#"
routes nav
  home "/"
    edit "/edit" modal detents="fit-content,large"
component App
  state extent = 140
  action present
    nav = push(nav, "/edit")
  action expand
    extent = 220
  action dismiss
    nav = back(nav)
  view
    main navigationKey=`${top(nav).id}` navigationBack="dismiss" width="100%" height="100%"
      for e in stack(nav) key=e.id
        if e.name == "home"
          column navigationKey=`${e.id}` position="absolute" inset=0 testId="deck"
            button "Open" press=present testId="open"
        else
          column navigationKey=`${e.id}` width="100%" position="absolute" left=0 top=0 testId="fit"
            column height=extent padding-top="var(--exact-safe-area-inset-top)"
              button "Grow" press=expand testId="grow"
"#,
    );
    let mut engine = CoreEngine::new(&plan, 1, host(sample_at(402., 874.).viewport())).unwrap();
    engine.open("/").unwrap();
    let mut scene = Snapshot::default();
    sync_snapshot(&mut engine, &mut scene);
    let node = node_id(&mut engine, "open");
    engine.post(exact_engine_api::Event::Press { node });
    assert_eq!(engine.run(), Verdict::Accepted);
    sync_snapshot(&mut engine, &mut scene);
    let fit = mounted(&mut engine, &scene, "fit");
    let group = scene
        .entries()
        .into_iter()
        .find(|(e, _)| e.node == fit.node)
        .unwrap()
        .0
        .modal_group;
    let mut report = OwnerSample {
        width: 350.,
        height: 700.,
        safe_area: SafeAreaInsets {
            top: 47.,
            right: 10.,
            bottom: 34.,
            left: 20.,
        },
        cover: 0,
    };
    assert_eq!(engine.update_owner(fit, Some(report)), Verdict::Accepted);
    sync_snapshot(&mut engine, &mut scene);
    assert_eq!(
        node_frame(&mut engine, &scene, "fit"),
        (20., 47., 320., 140.)
    );
    assert_eq!(node_frame(&mut engine, &scene, "grow").1, 0.);
    let node = node_id(&mut engine, "grow");
    engine.post(exact_engine_api::Event::Press { node });
    assert_eq!(engine.run(), Verdict::Accepted);
    sync_snapshot(&mut engine, &mut scene);
    report.width = 330.;
    report.height = 320.;
    report.safe_area.top = 36.;
    assert_eq!(engine.update_owner(fit, Some(report)), Verdict::Accepted);
    sync_snapshot(&mut engine, &mut scene);
    assert_eq!(
        node_frame(&mut engine, &scene, "fit"),
        (20., 36., 300., 220.)
    );
    assert_eq!(
        node_frame(&mut engine, &scene, "deck"),
        (0., 0., 402., 874.)
    );
    engine.set_modal_container_bounds(group, 275., 600.);
    sync_snapshot(&mut engine, &mut scene);
    assert_eq!(
        node_frame(&mut engine, &scene, "fit"),
        (20., 36., 300., 220.)
    );
    assert_eq!(engine.update_owner(fit, None), Verdict::Accepted);
    sync_snapshot(&mut engine, &mut scene);
    assert_eq!(node_frame(&mut engine, &scene, "fit"), (0., 0., 275., 220.));
}

#[test]
fn overlay_composer_tracks_only_keyboard_overlap_inside_the_route() {
    let plan = compile(
        r#"
routes nav
  home "/"
component App
  view
    main interactive-widget="overlays-content" width="100%" height="100%"
      for e in stack(nav) key=e.id
        column navigationKey=`${e.id}` position="absolute" inset=0 testId="owner"
          column flex=1
          column padding-bottom="var(--exact-keyboard-inset-bottom, 7px)" testId="composer"
            column height=36 testId="field"
"#,
    );
    let mut sample = sample_at(402., 874.);
    let mut engine = CoreEngine::new(&plan, 1, host(sample.viewport())).unwrap();
    engine.open("/").unwrap();
    let mut scene = Snapshot::default();
    sync_snapshot(&mut engine, &mut scene);
    let id = mounted(&mut engine, &scene, "owner");
    let report = OwnerSample {
        width: 402.,
        height: 874.,
        cover: 0,
        safe_area: SafeAreaInsets {
            top: 62.,
            bottom: 34.,
            ..Default::default()
        },
    };
    assert_eq!(engine.update_owner(id, Some(report)), Verdict::Accepted);
    sync_snapshot(&mut engine, &mut scene);
    for (keyboard, edge) in [(0., 840.), (328., 546.), (200., 674.), (0., 840.)] {
        sample.keyboard_height = keyboard;
        assert!(matches!(
            engine.resize_with_sample(sample),
            Verdict::Accepted | Verdict::Idle
        ));
        sync_snapshot(&mut engine, &mut scene);
        let (_, y, _, h) = node_frame(&mut engine, &scene, "composer");
        assert_eq!(62. + y + h, 840.);
        assert_eq!(62. + y + 36., edge);
    }
}

#[test]
fn nested_padding_only_charges_the_strip_a_child_reenters() {
    let plan = compile(
        r#"
routes nav
  home "/"
component App
  view
    main width="100%" height="100%"
      for e in stack(nav) key=e.id
        column navigationKey=`${e.id}` position="absolute" inset=0 testId="owner"
          column padding-left="max(16px, var(--exact-safe-area-inset-left))"
            column testId="cleared" padding-left="var(--exact-safe-area-inset-left)"
              column height=36 testId="inner"
            column margin-left=-20 testId="bleed" padding-left="var(--exact-safe-area-inset-left)"
              column height=36 testId="restored"
"#,
    );
    let mut engine = CoreEngine::new(&plan, 1, host(sample_at(951., 669.).viewport())).unwrap();
    engine.open("/").unwrap();
    let mut scene = Snapshot::default();
    sync_snapshot(&mut engine, &mut scene);
    let id = mounted(&mut engine, &scene, "owner");
    // At x = -4 the portion outside the owner adds nothing to the eight-point strip.
    for (left, start, overlap) in [(84., 84., 20.), (8., 16., 8.), (84., 84., 20.)] {
        let report = OwnerSample {
            width: 951.,
            height: 669.,
            cover: 1,
            safe_area: SafeAreaInsets {
                left,
                ..Default::default()
            },
        };
        assert_eq!(engine.update_owner(id, Some(report)), Verdict::Accepted);
        sync_snapshot(&mut engine, &mut scene);
        assert_eq!(node_frame(&mut engine, &scene, "cleared").0, start);
        assert_eq!(node_frame(&mut engine, &scene, "inner").0, 0.);
        assert_eq!(node_frame(&mut engine, &scene, "bleed").0, start - 20.);
        assert_eq!(node_frame(&mut engine, &scene, "restored").0, overlap);
    }
}

#[test]
fn host_placement_clears_the_keyboard_once_without_changing_its_reported_height() {
    for (policy, height, gap, remaining) in [
        ("overlays-content", 778., 34., 294.),
        ("resizes-visual", 778., 34., 294.),
        ("resizes-content", 484., 328., 0.),
        ("resizes-content", 546., 328., 0.),
    ] {
        let plan = compile(&format!(
            r#"
component App
  view
    main interactive-widget="{policy}" width="100%" height="100%"
      column position="absolute" inset=0
        column flex=1
        column padding-bottom="var(--exact-keyboard-inset-bottom)" testId="composer"
          column height=36 testId="field"
"#
        ));
        let mut sample = sample_at(402., height);
        let mut engine = CoreEngine::new(&plan, 1, host(sample.viewport())).unwrap();
        engine.open("/").unwrap();
        let mut scene = Snapshot::default();
        sync_snapshot(&mut engine, &mut scene);
        sample.keyboard_height = 328.;
        for (paid, due) in [(gap, remaining), (0., 328.), (gap, remaining)] {
            assert!(matches!(
                engine.resize_placed(sample, paid),
                Verdict::Accepted | Verdict::Idle
            ));
            sync_snapshot(&mut engine, &mut scene);
            assert_eq!(engine.viewport_sample().keyboard_height, 328.);
            assert_eq!(
                node_frame(&mut engine, &scene, "composer").3,
                36. + due,
                "{policy} paid={paid}"
            );
        }
    }
}

#[test]
fn keyboard_remains_live_after_environment_fallback_substitution() {
    let plan = compile(
        r#"
component App
  view
    main interactive-widget="overlays-content" width="100%" height="100%"
      column position="absolute" inset=0
        column flex=1
        column padding-bottom="max(env(safe-area-inset-bottom, 0px), var(--exact-keyboard-inset-bottom, 7px))" testId="composer"
          column height=36
"#,
    );
    let mut sample = sample_at(402., 874.);
    sample.safe_area.bottom = 34.;
    let mut engine = CoreEngine::new(&plan, 1, host(sample.viewport())).unwrap();
    engine.open("/").unwrap();
    let mut scene = Snapshot::default();
    sync_snapshot(&mut engine, &mut scene);
    for (keyboard, padding) in [(0., 34.), (328., 328.), (18., 34.), (0., 34.)] {
        sample.keyboard_height = keyboard;
        assert!(matches!(
            engine.resize_with_sample(sample),
            Verdict::Accepted | Verdict::Idle
        ));
        sync_snapshot(&mut engine, &mut scene);
        assert_eq!(node_frame(&mut engine, &scene, "composer").3, 36. + padding);
    }
}

#[test]
fn moving_header_keeps_measured_rows_and_width_change_rewraps_them() {
    use std::cell::Cell;
    use std::rc::Rc;

    struct Count {
        base: Box<dyn exact_engine_api::StyledPlatform>,
        calls: Rc<Cell<usize>>,
    }
    impl exact_engine_api::StyledPlatform for Count {
        fn measure(&self, text: &exact_scene::text::Measurement<'_>) -> exact_engine_api::Metrics {
            self.calls.set(self.calls.get() + 1);
            self.base.measure(text)
        }
    }
    let plan = compile(
        r#"
routes nav
  home "/"
component App
  view
    main width="100%" height="100%"
      for e in stack(nav) key=e.id
        column navigationKey=`${e.id}` position="absolute" inset=0 testId="owner"
          scroll flex=1 testId="list"
            text "A row whose text must wrap when its available width becomes narrower." testId="row"
            column height=1200
"#,
    );
    for cover in [1, 0] {
        let mut inputs = host(sample_at(466., 678.).viewport());
        let calls = Rc::new(Cell::new(0));
        inputs.platform = Box::new(Count {
            base: inputs.platform,
            calls: calls.clone(),
        });
        let mut engine = CoreEngine::new(&plan, 1, inputs).unwrap();
        engine.open("/").unwrap();
        let mut scene = Snapshot::default();
        sync_snapshot(&mut engine, &mut scene);
        let id = mounted(&mut engine, &scene, "owner");
        let mut report = OwnerSample {
            width: 466.,
            height: 678.,
            cover,
            safe_area: SafeAreaInsets {
                top: 106.,
                right: 84.,
                bottom: 34.,
                left: 0.,
            },
        };
        assert!(matches!(
            engine.update_owner(id, Some(report)),
            Verdict::Accepted | Verdict::Idle
        ));
        sync_snapshot(&mut engine, &mut scene);
        let first = node_frame(&mut engine, &scene, "row");
        let list = node_id(&mut engine, "list");
        let settled = calls.get();
        assert!(settled > 0);
        for top in [98., 90., 82., 47., 106.] {
            report.safe_area.top = top;
            let result = engine.update_owner(id, Some(report));
            assert!(matches!(result, Verdict::Accepted | Verdict::Idle));
            sync_snapshot(&mut engine, &mut scene);
            let terms = engine.scroll_terms(scene.header.revision, list).unwrap();
            if cover == 1 {
                assert_eq!(result, Verdict::Idle);
                assert_eq!(terms.overlap.top, top);
            } else {
                assert_eq!(node_frame(&mut engine, &scene, "owner").1, top);
                assert_eq!(terms.overlap.top, 0.);
            }
            assert_eq!(node_frame(&mut engine, &scene, "row"), first);
            assert_eq!(
                calls.get(),
                settled,
                "remeasured at top={top} cover={cover}"
            );
        }
        report.width = 215.;
        assert_eq!(engine.update_owner(id, Some(report)), Verdict::Accepted);
        sync_snapshot(&mut engine, &mut scene);
        assert!(calls.get() > settled);
        assert!(node_frame(&mut engine, &scene, "row").3 > first.3);
    }
}

#[test]
fn landmarks_badges_clear_the_controller_while_the_hero_reads_the_window() {
    let plan = compile(
        r#"
routes nav
  home "/"
component App
  view
    main width="100%" height="100%" viewport-fit="cover" interactive-widget="resizes-visual"
      for e in stack(nav) key=e.id
        column navigationKey=`${e.id}` position="absolute" inset=0 testId="route-map"
          column position="absolute" inset=0 testId="map"
          column position="absolute" inset=0 padding-top="var(--exact-safe-area-inset-top, 0px)" padding-left="var(--exact-safe-area-inset-left, 0px)" padding-right="var(--exact-safe-area-inset-right, 0px)" padding-bottom="max(var(--exact-safe-area-inset-bottom, 0px), var(--exact-keyboard-inset-bottom, 0px))"
            column flex=1 position="relative" testId="bounds"
              column position="absolute" right=16 bottom=16 width=74 height=46 testId="badges"
          column position="absolute" height="calc(200px - env(safe-area-inset-top) / 2)" testId="hero"
          column position="absolute" top=80 height=400 width=200 padding-top="var(--exact-safe-area-inset-top)"
            column height=5 testId="mark"
"#,
    );
    let mut sample = sample_at(466., 678.);
    let mut engine = CoreEngine::new(&plan, 1, host(sample.viewport())).unwrap();
    engine.open("/").unwrap();
    let mut scene = Snapshot::default();
    sync_snapshot(&mut engine, &mut scene);
    let id = mounted(&mut engine, &scene, "route-map");
    for (window, top, left, right, keys) in [
        (62., 106., 0., 84., 0.),
        (62., 47., 0., 84., 0.),
        (62., 106., 0., 84., 0.),
        (32., 47., 84., 0., 280.),
        (32., 47., 84., 0., 0.),
    ] {
        sample.safe_area.top = window;
        sample.keyboard_height = keys;
        assert!(matches!(
            engine.resize_with_sample(sample),
            Verdict::Accepted | Verdict::Idle
        ));
        let report = OwnerSample {
            width: 466.,
            height: 678.,
            cover: 1,
            safe_area: SafeAreaInsets {
                top,
                left,
                right,
                bottom: 34.,
            },
        };
        assert!(matches!(
            engine.update_owner(id, Some(report)),
            Verdict::Accepted | Verdict::Idle
        ));
        sync_snapshot(&mut engine, &mut scene);
        assert_eq!(
            node_frame(&mut engine, &scene, "mark").1,
            (top - 80.).max(0.)
        );
        let width = 466. - left - right;
        let height = 678. - top - keys.max(34.);
        assert_eq!(node_frame(&mut engine, &scene, "map"), (0., 0., 466., 678.));
        assert_eq!(
            node_frame(&mut engine, &scene, "bounds"),
            (left, top, width, height)
        );
        assert_eq!(
            node_frame(&mut engine, &scene, "badges"),
            (width - 90., height - 62., 74., 46.)
        );
        assert_eq!(
            node_frame(&mut engine, &scene, "hero").3,
            200. - window / 2.
        );
    }
}

#[test]
fn keyboard_and_all_four_local_edges_remain_independent() {
    let plan = compile(
        r#"
routes nav
  home "/"
component App
  view
    main viewport-fit="cover" interactive-widget="overlays-content" width="100%" height="100%"
      for e in stack(nav) key=e.id
        column navigationKey=`${e.id}` position="absolute" inset=0 testId="owner"
          column position="absolute" inset=0 padding-top="calc(env(safe-area-inset-top) + var(--exact-safe-area-inset-top, 9px) + var(--exact-safe-area-inset-right) * 2 + var(--exact-safe-area-inset-bottom) * 3 + var(--exact-safe-area-inset-left) * 4 + max(1px, var(--exact-keyboard-inset-bottom, 7px)))"
            column height=1 testId="mark"
"#,
    );
    let mut sample = sample_at(402., 874.);
    sample.safe_area.top = 62.;
    let mut engine = CoreEngine::new(&plan, 1, host(sample.viewport())).unwrap();
    engine.open("/").unwrap();
    let mut scene = Snapshot::default();
    sync_snapshot(&mut engine, &mut scene);
    let owner = mounted(&mut engine, &scene, "owner");
    for (top, right, bottom, left, keyboard) in [
        (106., 7., 34., 4., 0.),
        (106., 7., 34., 4., 280.),
        (47., 7., 34., 4., 280.),
        (47., 0., 34., 4., 280.),
        (47., 0., 0., 4., 280.),
        (47., 0., 0., 84., 280.),
        (0., 0., 0., 84., 0.),
        (106., 7., 34., 4., 0.),
    ] {
        sample.keyboard_height = keyboard;
        assert!(matches!(
            engine.resize_with_sample(sample),
            Verdict::Accepted | Verdict::Idle
        ));
        sync_snapshot(&mut engine, &mut scene);
        let report = OwnerSample {
            width: 402.,
            height: 874.,
            cover: 1,
            safe_area: SafeAreaInsets {
                top,
                right,
                bottom,
                left,
            },
        };
        assert!(matches!(
            engine.update_owner(owner, Some(report)),
            Verdict::Accepted | Verdict::Idle
        ));
        sync_snapshot(&mut engine, &mut scene);
        let expected = 62. + top + 2. * right + 3. * bottom + 4. * left + keyboard.max(1.);
        assert_eq!(node_frame(&mut engine, &scene, "mark").1, expected);
    }
}

#[test]
fn scroll_padding_credits_only_the_matching_window_edge() {
    for (top, credit) in [
        ("env(safe-area-inset-top)", 32.),
        ("calc(env(safe-area-inset-top) + 8px)", 32.),
        ("calc(env(safe-area-inset-top) - 8px)", 24.),
        ("env(safe-area-inset-bottom)", 0.),
        ("32px", 0.),
    ] {
        let plan = compile(&r#"
component App
  view
    main viewport-fit="cover" width="100%" height="100%" testId="root"
      scroll height="100%" testId="port" padding-top="VALUE" padding-right="env(safe-area-inset-right)" padding-bottom="env(safe-area-inset-bottom)" padding-left=12
        column height=1200
"#.replace("VALUE",top));
        let mut sample = sample_at(402., 874.);
        sample.safe_area.top = 32.;
        sample.safe_area.right = 17.;
        sample.safe_area.bottom = 32.;
        sample.safe_area.left = 12.;
        let mut engine = CoreEngine::new(&plan, 1, host(sample.viewport())).unwrap();
        engine.open("/").unwrap();
        let mut scene = Snapshot::default();
        sync_snapshot(&mut engine, &mut scene);
        assert_eq!(engine.resize_with_sample(sample), Verdict::Accepted);
        sync_snapshot(&mut engine, &mut scene);
        let port = node_id(&mut engine, "port");
        let root = node_id(&mut engine, "root");
        let revision = scene.header.revision;
        assert!(engine.scroll_padding(revision, root).is_none());
        assert!(engine.scroll_padding(revision + 1, port).is_none());
        let read = engine.scroll_padding(revision, port).unwrap();
        assert_eq!(
            [read.top, read.right, read.bottom, read.left],
            [credit, 17., 32., 0.],
            "{top}"
        );
    }
}
