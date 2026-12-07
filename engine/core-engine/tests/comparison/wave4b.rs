use super::*;
use contract_difftest::script::Event as CaseEvent;

#[test]
fn apple_gestures_app_matches_interim() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/apple-gestures/app.contract");
    let plan = Plan::decode(&contract::compile_path(&path).unwrap().encode()).unwrap();
    let missing = exact_core_link::admit(&plan).unwrap().missing;
    assert!(missing.is_empty(), "apple-gestures admit: {missing:?}");

    let (mut core, mut interim) = hosts(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "apple-gestures open: {:?}", run.other);

    for (label, ev) in [
        ("toggle-drawer", CaseEvent::Tap("toggle-drawer".into())),
        ("toggle-drawer-2", CaseEvent::Tap("toggle-drawer".into())),
        ("reset-photo", CaseEvent::Tap("reset-photo".into())),
        ("close-sheet", CaseEvent::Tap("close-sheet".into())),
    ] {
        let verdicts = (case_input(&mut core, &ev), case_input(&mut interim, &ev));
        run.compare(label, "input verdicts", verdicts.0, verdicts.1);
        run.checkpoint(label, &mut core, &mut interim);
        assert!(
            run.other.is_none(),
            "apple-gestures {label}: {:?}",
            run.other
        );
    }
}

#[test]
fn chronobounce_canvas_hud_and_surface_updates_match_interim() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/chronobounce/app.contract");
    let plan = Plan::decode(&contract::compile_path(&path).unwrap().encode()).unwrap();
    let missing = exact_core_link::admit(&plan).unwrap().missing;
    assert!(missing.is_empty(), "chronobounce admit: {missing:?}");

    let (mut core, mut interim) = hosts(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "chronobounce open: {:?}", run.other);

    for (label, ev) in [
        ("aim-left", CaseEvent::Tap("btn-aim-left".into())),
        ("fire", CaseEvent::Tap("btn-fire".into())),
        ("reset", CaseEvent::Tap("btn-reset".into())),
    ] {
        let verdicts = (case_input(&mut core, &ev), case_input(&mut interim, &ev));
        run.compare(label, "input verdicts", verdicts.0, verdicts.1);
        run.checkpoint(label, &mut core, &mut interim);
        assert!(run.other.is_none(), "chronobounce {label}: {:?}", run.other);
    }

    // Live exactSurface("world") JSON update propagates to HUD text and conditional toast.
    let v = core.engine.set_surface_record(
        "world",
        Some(
            r#"{"score":42,"combo":3,"bestStreak":5,"shotsLeft":2,"chimesRemaining":1,"aimDeg":30,"shardsCarried":4,"inFlight":true,"won":false,"note":"Nice shot!"}"#,
        ),
    );
    assert_eq!(v, Verdict::Accepted);
    core.receive().unwrap();
    let Ok(Answered::Node(Some(score))) = core.engine.sync(Question::Find {
        test_id: "score".into(),
    }) else {
        panic!("expected score node");
    };
    let Ok(Answered::Texts(texts)) = core.engine.sync(Question::Text { node: score }) else {
        panic!("expected score texts");
    };
    assert_eq!(texts, vec!["Score 42".to_owned()]);
    let Ok(Answered::Node(Some(toast))) = core.engine.sync(Question::Find {
        test_id: "toast".into(),
    }) else {
        panic!("expected toast node after surface note");
    };
    let Ok(Answered::Texts(toast_texts)) = core.engine.sync(Question::Text { node: toast }) else {
        panic!("expected toast texts");
    };
    assert_eq!(toast_texts, vec!["Nice shot!".to_owned()]);
}

#[cfg(exact_canvas_images)]
#[test]
fn plant_life_canvas_hud_and_panels_match_interim() {
    // Power-of-two text metrics so f32 subtraction in Taffy never wraps a 1-line button
    // label across a 1/64 px boundary.
    struct ExactMeasurer;
    impl Platform for ExactMeasurer {
        fn measure(&self, text: &str, size: f32, width: f32) -> Metrics {
            let advance = size * 0.5;
            let per_line = ((width / advance).floor() as usize).max(1);
            let (mut widest, mut lines) = (0, 0);
            for line in text.split('\n') {
                let chars = line.chars().count();
                widest = widest.max(chars.min(per_line));
                lines += chars.max(1).div_ceil(per_line);
            }
            Metrics::new(
                (advance * widest as f32).min(width),
                size * 1.25 * lines as f32,
                size * 0.75,
            )
        }
    }

    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/plant-life/app.contract");
    let plan = Plan::decode(&contract::compile_path(&path).unwrap().encode()).unwrap();
    let missing = exact_core_link::admit(&plan).unwrap().missing;
    assert!(missing.is_empty(), "plant-life admit: {missing:?}");

    let mut host = measured();
    host.platform = Box::new(SizeOnly(ExactMeasurer));
    let mut core = Host::new(CoreEngine::new(&plan, 7, host).unwrap(), &plan);
    let mut interim_engine = field_policy(
        Interim::from_styled_plan(
            &plan.encode(),
            7,
            Box::new(SizeOnly(ExactMeasurer)),
            VIEWPORT,
            reference_links(),
        )
        .unwrap(),
        &plan,
    );
    #[cfg(exact_native)]
    interim_engine.select_dialog_commands().unwrap();
    let mut interim = Host::new(interim_engine, &plan);
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "plant-life open: {:?}", run.other);

    for (label, ev) in [
        ("open-shop", CaseEvent::Tap("tab-shop".into())),
        ("open-bag", CaseEvent::Tap("tab-bag".into())),
        ("open-market", CaseEvent::Tap("tab-market".into())),
        ("open-garden", CaseEvent::Tap("tab-garden".into())),
        ("close-garden", CaseEvent::Tap("tab-garden".into())),
    ] {
        let verdicts = (case_input(&mut core, &ev), case_input(&mut interim, &ev));
        run.compare(label, "input verdicts", verdicts.0, verdicts.1);
        run.checkpoint(label, &mut core, &mut interim);
        assert!(run.other.is_none(), "plant-life {label}: {:?}", run.other);
    }

    // Populate live surface JSON including bounded array rows (`shop`, `marketRows`).
    let v = core.engine.set_surface_record(
        "world",
        Some(
            r#"{"coins":125,"heldName":"Turnip","heldCount":3,"water":4,"waterMax":5,"food":2,"foodMax":5,"bag":1,"bagValue":18,"timeLabel":"Day 2","sky":"Clear","lookName":"Golden","note":"Harvested!","shop":[{"kind":1,"name":"Turnip","rarity":"Common","price":10,"growS":12,"stock":5,"owned":3,"affordable":true,"held":true}]}"#,
        ),
    );
    assert_eq!(v, Verdict::Accepted);
    core.receive().unwrap();
    let Ok(Answered::Node(Some(coins))) = core.engine.sync(Question::Find {
        test_id: "coins".into(),
    }) else {
        panic!("expected coins node");
    };
    let Ok(Answered::Texts(texts)) = core.engine.sync(Question::Text { node: coins }) else {
        panic!("expected coins texts");
    };
    assert_eq!(texts, vec!["125c".to_owned()]);
}

#[test]
fn live_time_countdown_relative_and_formats_match_interim() {
    let source = r##"
shape Clock
  epochAtZero: number

component App
  resource clock = exactTime() as shape Clock
  view
    column width="100%" height="100%" gap=8 padding=12
      time datetime=(clock.epochAtZero + 95000) format="countdown" font-variant-numeric="tabular-nums" testId="cd"
      time datetime=(clock.epochAtZero - 180000) format="relative" testId="rel"
      time datetime=1700000000000 format="date-medium" testId="date"
      time datetime=(clock.epochAtZero + 10000) format="timer" testId="tmr"
"##;
    let plan = contract::compile(source).unwrap();
    let missing = exact_core_link::admit(&plan).unwrap().missing;
    assert!(missing.is_empty(), "live-time admit: {missing:?}");

    let (mut core, mut interim) = hosts(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "live-time open: {:?}", run.other);

    // Advance 1s (countdown ticks from 01:35 -> 01:34) and 60s (relative ticks too).
    for (label, by_ms) in [("tick-1s", 1000.0), ("tick-60s", 60_000.0)] {
        let ev = Event::Clock { by_ms: Some(by_ms) };
        let vc = core.send(ev.clone());
        let vr = interim.send(ev);
        run.compare(label, "clock verdicts", vc, vr);
        run.checkpoint(label, &mut core, &mut interim);
        assert!(run.other.is_none(), "live-time {label}: {:?}", run.other);
    }

    // Verify wall-clock update via set_time re-evaluates exactTime and `<time>` cleanly.
    assert_eq!(
        core.engine.set_time(1_700_000_000_000.0, 0.0),
        Verdict::Accepted
    );
    core.receive().unwrap();
    let Ok(Answered::Node(Some(cd))) = core.engine.sync(Question::Find {
        test_id: "cd".into(),
    }) else {
        panic!("expected countdown node");
    };
    let Ok(Answered::Texts(texts)) = core.engine.sync(Question::Text { node: cd }) else {
        panic!("expected countdown texts");
    };
    assert_eq!(texts, vec!["00:34".to_owned()]);
}

#[test]
fn colour_scope_webview_canvas_and_font_size_above_control_match_interim() {
    let source = r##"
component App
  state big = false
  action toggle
    big = not big
  view
    column width="100%" height="100%" font-size=(big ? 24 : 16) accent-color="light-dark(#a92d21, #ff9b90)" color-scheme="dark" gap=8
      button press=toggle testId="toggle"
        text "Toggle size"
      column color-scheme="light" padding=8
        text "Light card" color="CanvasText"
      canvas surface=sky() width="100%" testId="sky"
        text "HUD overlay"
      iframe src="/deck/index.html" sandbox="allow-scripts allow-same-origin" testId="deck"
"##;
    let plan = contract::compile(source).unwrap();
    let missing = exact_core_link::admit(&plan).unwrap().missing;
    assert!(
        missing.is_empty(),
        "wave4b controls/canvas/webview admit: {missing:?}"
    );

    let (mut core, mut interim) = hosts(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "wave4b layout open: {:?}", run.other);

    let ev = CaseEvent::Tap("toggle".into());
    let verdicts = (case_input(&mut core, &ev), case_input(&mut interim, &ev));
    run.compare("toggle", "input verdicts", verdicts.0, verdicts.1);
    run.checkpoint("toggle", &mut core, &mut interim);
    assert!(run.other.is_none(), "wave4b layout toggle: {:?}", run.other);
}

#[cfg(exact_canvas_images)]
#[test]
fn caltrain_watch_and_app_match_interim() {
    use exact_plan::Value;

    let caltrain_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/caltrain");
    let app_json = std::fs::read_to_string(caltrain_dir.join("app.json")).unwrap();
    assert!(app_json.contains("watch.contract"));

    let station = |id: &str, name: &str| {
        Value::record(vec![
            Value::str(id),
            Value::str(name),
            Value::Number(3.),
            Value::Number(420.),
        ])
    };
    let departures = || {
        Value::list(vec![
            Value::record(vec![
                Value::str("d1"),
                Value::Number(101.),
                Value::str("Local"),
                Value::str("San Francisco"),
                Value::Number(1_787_916_000_000.),
            ]),
            Value::record(vec![
                Value::str("d2"),
                Value::Number(405.),
                Value::str("Limited"),
                Value::str("San Jose"),
                Value::Number(1_787_916_900_000.),
            ]),
        ])
    };
    let caltrain_answer = |name: &str| -> Value {
        match name {
            "defaultLocation" => Value::record(vec![Value::Number(37.39), Value::Number(-122.07)]),
            "station" => station("mv", "Mountain View"),
            "board" => departures(),
            "nearest" | "stations" | "search" => Value::list(vec![
                station("mv", "Mountain View"),
                station("sf", "San Francisco"),
            ]),
            "startActivity" | "updateActivity" | "endActivity" => {
                Value::record(vec![Value::str("act-1")])
            }
            other => panic!("unexpected caltrain source {other}"),
        }
    };

    // 1. Caltrain Watch entry (exactTime + live <time format="countdown"> + timer + routes).
    let watch_plan = Plan::decode(
        &contract::compile_path(&caltrain_dir.join("watch.contract"))
            .unwrap()
            .encode(),
    )
    .unwrap();
    let missing = exact_core_link::admit(&watch_plan).unwrap().missing;
    assert!(missing.is_empty(), "caltrain/watch admit: {missing:?}");
    let mut core = Host::new(
        CoreEngine::new(&watch_plan, 7, measured()).unwrap(),
        &watch_plan,
    );
    let mut interim_engine = exact_engine_interim::Calling::<exact_engine_calls::AppSources>::new(
        &watch_plan.encode(),
        7,
        Box::new(Measurer),
        VIEWPORT,
        reference_links(),
    )
    .unwrap();
    #[cfg(exact_native)]
    {
        if watch_plan.handlers.iter().any(|h| {
            matches!(
                h.event,
                exact_plan::EventKind::Focus
                    | exact_plan::EventKind::Blur
                    | exact_plan::EventKind::Submit
            )
        }) {
            interim_engine.install_field_policy();
        }
        interim_engine.select_dialog_commands().unwrap();
    }
    let mut interim = Host::new(interim_engine, &watch_plan);
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "caltrain/watch open: {:?}", run.other);

    let cc = core.engine.take_calls();
    let rc = interim.engine.take_calls();
    assert_eq!(cc.len(), rc.len(), "caltrain/watch initial call count");
    for (c, r) in cc.iter().zip(rc.iter()) {
        assert_eq!(c.source, r.source);
        let reply = Reply::Called(Ok(caltrain_answer(&c.source).to_bytes()));
        let vc = core.engine.deliver(&c.capability, reply.clone());
        let vr = interim.engine.deliver(&r.capability, reply);
        run.compare(&c.source, "deliver", vc, vr);
        run.checkpoint(&c.source, &mut core, &mut interim);
        assert!(
            run.other.is_none(),
            "caltrain/watch {}: {:?}",
            c.source,
            run.other
        );
    }

    // 2. Caltrain main app (under exact_scene_admission, Head is admitted too!).
    #[cfg(exact_scene_admission)]
    {
        let app_plan = Plan::decode(
            &contract::compile_path(&caltrain_dir.join("app.contract"))
                .unwrap()
                .encode(),
        )
        .unwrap();
        let missing = exact_core_link::admit(&app_plan).unwrap().missing;
        assert!(missing.is_empty(), "caltrain/app admit: {missing:?}");

        let mut core_engine = CoreEngine::new(&app_plan, 7, measured()).unwrap();
        core_engine.select_back_guards().unwrap();
        let mut core = Host::new(core_engine, &app_plan);
        let mut interim_engine =
            exact_engine_interim::Calling::<exact_engine_calls::AppSources>::new(
                &app_plan.encode(),
                7,
                Box::new(Measurer),
                VIEWPORT,
                reference_links(),
            )
            .unwrap();
        #[cfg(exact_native)]
        {
            interim_engine.install_field_policy();
            interim_engine.select_dialog_commands().unwrap();
        }
        let mut interim = Host::new(interim_engine, &app_plan);
        let mut run = Run::default();
        open(&mut run, &mut core, &mut interim);
        assert!(run.other.is_none(), "caltrain/app open: {:?}", run.other);

        // Drain initial + dependent call waves in lockstep.
        for wave in 0..3 {
            let cc = core.engine.take_calls();
            let rc = interim.engine.take_calls();
            assert_eq!(cc.len(), rc.len(), "caltrain/app wave {wave} call count");
            if cc.is_empty() {
                break;
            }
            for (c, r) in cc.iter().zip(rc.iter()) {
                assert_eq!(c.source, r.source);
                let reply = Reply::Called(Ok(caltrain_answer(&c.source).to_bytes()));
                let vc = core.engine.deliver(&c.capability, reply.clone());
                let vr = interim.engine.deliver(&r.capability, reply);
                run.compare(&c.source, "deliver", vc, vr);
                run.checkpoint(&c.source, &mut core, &mut interim);
                assert!(
                    run.other.is_none(),
                    "caltrain/app wave {wave} {}: {:?}",
                    c.source,
                    run.other
                );
            }
        }

        // Toggle sky canvas, switch to stations & web-deck (`iframe` WebView), and go back!
        for (label, ev) in [
            ("sky-off", CaseEvent::Tap("sky-toggle".into())),
            ("sky-on", CaseEvent::Tap("sky-toggle".into())),
            ("open-deck", CaseEvent::Tap("open-deck".into())),
            ("deck-back", CaseEvent::Tap("deck-back".into())),
            ("open-stations", CaseEvent::Tap("change-station".into())),
        ] {
            let verdicts = (case_input(&mut core, &ev), case_input(&mut interim, &ev));
            run.compare(label, "input verdicts", verdicts.0, verdicts.1);
            run.checkpoint(label, &mut core, &mut interim);
            assert!(run.other.is_none(), "caltrain/app {label}: {:?}", run.other);
        }

        // Verify host-owned exactDelivery & exactActivities + startActivity send on Core!
        assert_eq!(
            core.engine
                .set_delivery(exact_core_plan::host_facts::DeliveryFacts {
                    stream: "main".into(),
                    seq: 7,
                    staged: true,
                    ..Default::default()
                }),
            Verdict::Accepted
        );
        assert_eq!(
            core.engine.set_activities(
                true,
                Some(r#"{"activities":[],"frequentPushesEnabled":true}"#)
            ),
            Verdict::Accepted
        );
        core.receive().unwrap();
        assert!(matches!(
            core.engine.sync(Question::Find {
                test_id: "update-banner".into()
            }),
            Ok(Answered::Node(Some(_)))
        ));
        assert_eq!(
            case_input(&mut core, &CaseEvent::Tap("start-activity".into())),
            Ok((Verdict::Queued, Verdict::Accepted))
        );
        let activity_calls = core.engine.take_calls();
        assert_eq!(activity_calls.len(), 1);
        assert_eq!(activity_calls[0].source, "startActivity");
        let reply = Reply::Called(Ok(caltrain_answer("startActivity").to_bytes()));
        assert_eq!(
            core.engine.deliver(&activity_calls[0].capability, reply),
            Verdict::Accepted
        );
        core.receive().unwrap();
        assert_eq!(
            case_input(&mut core, &CaseEvent::Tap("delay-train".into())),
            Ok((Verdict::Queued, Verdict::Accepted))
        );
        let update_calls = core.engine.take_calls();
        assert_eq!(update_calls.len(), 1);
        assert_eq!(update_calls[0].source, "updateActivity");
        let reply = Reply::Called(Ok(caltrain_answer("updateActivity").to_bytes()));
        assert_eq!(
            core.engine.deliver(&update_calls[0].capability, reply),
            Verdict::Accepted
        );
        core.receive().unwrap();
        assert_eq!(
            case_input(&mut core, &CaseEvent::Tap("end-activity".into())),
            Ok((Verdict::Queued, Verdict::Accepted))
        );
        let end_calls = core.engine.take_calls();
        assert_eq!(end_calls.len(), 1);
        assert_eq!(end_calls[0].source, "endActivity");
    }
}
