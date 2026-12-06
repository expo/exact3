use super::*;
use contract_difftest::script::Event as CaseEvent;

#[test]
fn dialog_command_and_wprops_alerts_match_interim() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps");

    let alerts = contract::compile_path(&root.join("web-fixture/wprops/alerts.contract")).unwrap();
    let missing = exact_core_link::admit(&alerts).unwrap().missing;
    assert!(missing.is_empty(), "wprops/alerts.contract: {missing:?}");
    let (mut core, mut interim) = hosts(&alerts, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "wprops/alerts open: {:?}", run.other);

    let plan =
        contract::compile_path(&root.join("web-fixture/dialog-command/app.contract")).unwrap();
    let missing = exact_core_link::admit(&plan).unwrap().missing;
    assert!(missing.is_empty(), "dialog-command: {missing:?}");
    let (mut core, mut interim) = hosts(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "dialog-command open: {:?}", run.other);

    for (label, ev) in [
        ("reveal-1", CaseEvent::Tap("reveal".into())),
        ("refuse-rollback", CaseEvent::Tap("refuse".into())),
        ("reveal-2", CaseEvent::Tap("reveal".into())),
    ] {
        let verdicts = (case_input(&mut core, &ev), case_input(&mut interim, &ev));
        run.compare(label, "input verdicts", verdicts.0, verdicts.1);
        run.checkpoint(label, &mut core, &mut interim);
        assert!(
            run.other.is_none(),
            "dialog-command {label}: {:?}",
            run.other
        );
    }
}

#[cfg(exact_canvas_images)]
#[test]
fn web_fixture_refusals_and_navigation_forms_match_interim() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps");
    let plan = contract::compile_path(&root.join("web-fixture/refusals/app.contract")).unwrap();
    let missing = exact_core_link::admit(&plan).unwrap().missing;
    assert!(missing.is_empty(), "web-fixture/refusals: {missing:?}");

    let (mut core, mut interim) = hosts(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "refusals open: {:?}", run.other);

    let forms = contract::compile_path(&root.join("navigation-forms/app.contract")).unwrap();
    let missing = exact_core_link::admit(&forms).unwrap().missing;
    assert!(missing.is_empty(), "navigation-forms: {missing:?}");

    let (mut core, mut interim) = hosts(&forms, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(
        run.other.is_none(),
        "navigation-forms open: {:?}",
        run.other
    );
    for (label, ev) in [
        ("settings-tab", CaseEvent::Tap("settings-tab".into())),
        ("toggle-pref", CaseEvent::Tap("preference".into())),
        ("items-tab", CaseEvent::Tap("items-tab".into())),
    ] {
        let verdicts = (case_input(&mut core, &ev), case_input(&mut interim, &ev));
        run.compare(label, "input verdicts", verdicts.0, verdicts.1);
        run.checkpoint(label, &mut core, &mut interim);
        assert!(
            run.other.is_none(),
            "navigation-forms {label}: {:?}",
            run.other
        );
    }
}

#[test]
fn apple_alerts_dialogs_and_native_events_match_interim() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps");
    let plan = contract::compile_path(&root.join("apple-alerts/app.contract")).unwrap();
    let missing = exact_core_link::admit(&plan).unwrap().missing;
    assert!(missing.is_empty(), "apple-alerts: {missing:?}");

    let (mut core, mut interim) = hosts(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "apple-alerts open: {:?}", run.other);

    let widen = CaseEvent::Tap("widen".into());
    let verdicts = (
        case_input(&mut core, &widen),
        case_input(&mut interim, &widen),
    );
    run.compare("widen", "input verdicts", verdicts.0, verdicts.1);
    run.checkpoint("widen", &mut core, &mut interim);
    assert!(run.other.is_none(), "apple-alerts widen: {:?}", run.other);

    let resized = Viewport {
        width: 500.,
        height: 700.,
        font: 16.,
    };
    let verdicts = (core.engine.resize(resized), interim.engine.resize(resized));
    run.compare("resize", "resize verdicts", verdicts.0, verdicts.1);
    run.checkpoint("resize", &mut core, &mut interim);
    assert!(run.other.is_none(), "apple-alerts resize: {:?}", run.other);

    #[cfg(exact_native)]
    {
        use exact_scene::{NativeEvent, Target};
        let target_of = |host: &mut Host<CoreEngine>, name: &str| {
            let node = generated::find(host, name).unwrap();
            let rev = host.scene.header.revision;
            let gen = host.scene.item(node).unwrap().node.generation;
            Target::new(rev, node, gen)
        };
        let target_ref = |host: &mut Host<Interim>, name: &str| {
            let node = generated::find(host, name).unwrap();
            let rev = host.scene.header.revision;
            let gen = host.scene.item(node).unwrap().node.generation;
            Target::new(rev, node, gen)
        };

        // 1. RequestClose on confirm (no cancel handler) -> allowed = 1
        let c_t = target_of(&mut core, "alert");
        let i_t = target_ref(&mut interim, "alert");
        let cv = core.send(Event::Native {
            target: c_t,
            kind: NativeEvent::RequestClose,
            request: 11,
            value: String::new(),
        });
        let iv = interim.send(Event::Native {
            target: i_t,
            kind: NativeEvent::RequestClose,
            request: 11,
            value: String::new(),
        });
        assert_eq!(cv, iv);
        assert_eq!(cv.1, Verdict::Accepted);
        assert_eq!(
            (
                core.engine.native_decision().request,
                core.engine.native_decision().allowed
            ),
            (11, 1)
        );
        assert_eq!(
            (
                core.engine.native_decision().request,
                core.engine.native_decision().allowed
            ),
            (
                interim.engine.native_decision().request,
                interim.engine.native_decision().allowed
            )
        );

        // 2. RequestClose on guarded (cancel=block -> preventDefault()) -> allowed = 0, cancels = 1
        let c_t = target_of(&mut core, "guarded");
        let i_t = target_ref(&mut interim, "guarded");
        let cv = core.send(Event::Native {
            target: c_t,
            kind: NativeEvent::RequestClose,
            request: 12,
            value: String::new(),
        });
        let iv = interim.send(Event::Native {
            target: i_t,
            kind: NativeEvent::RequestClose,
            request: 12,
            value: String::new(),
        });
        assert_eq!(cv, iv);
        assert_eq!(cv.1, Verdict::Accepted);
        assert_eq!(
            (
                core.engine.native_decision().request,
                core.engine.native_decision().allowed
            ),
            (12, 0)
        );
        assert_eq!(
            (
                core.engine.native_decision().request,
                core.engine.native_decision().allowed
            ),
            (
                interim.engine.native_decision().request,
                interim.engine.native_decision().allowed
            )
        );
        run.checkpoint("guarded-cancel", &mut core, &mut interim);
        assert!(run.other.is_none(), "guarded cancel: {:?}", run.other);

        // 3. Close on confirm (close=closed) -> closes = 1, allowed = 0
        let c_t = target_of(&mut core, "alert");
        let i_t = target_ref(&mut interim, "alert");
        let cv = core.send(Event::Native {
            target: c_t,
            kind: NativeEvent::Close,
            request: 13,
            value: String::new(),
        });
        let iv = interim.send(Event::Native {
            target: i_t,
            kind: NativeEvent::Close,
            request: 13,
            value: String::new(),
        });
        assert_eq!(cv, iv);
        assert_eq!(cv.1, Verdict::Accepted);
        assert_eq!(
            (
                core.engine.native_decision().request,
                core.engine.native_decision().allowed
            ),
            (13, 0)
        );
        assert_eq!(
            (
                core.engine.native_decision().request,
                core.engine.native_decision().allowed
            ),
            (
                interim.engine.native_decision().request,
                interim.engine.native_decision().allowed
            )
        );
        run.checkpoint("confirm-close", &mut core, &mut interim);
        assert!(run.other.is_none(), "confirm close: {:?}", run.other);

        // 4. Activate on keep (press=keep) -> chosen = "keep", allowed = 0
        let c_t = target_of(&mut core, "keep");
        let i_t = target_ref(&mut interim, "keep");
        let cv = core.send(Event::Native {
            target: c_t,
            kind: NativeEvent::Activate,
            request: 14,
            value: String::new(),
        });
        let iv = interim.send(Event::Native {
            target: i_t,
            kind: NativeEvent::Activate,
            request: 14,
            value: String::new(),
        });
        assert_eq!(cv, iv);
        assert_eq!(cv.1, Verdict::Accepted);
        assert_eq!(
            (
                core.engine.native_decision().request,
                core.engine.native_decision().allowed
            ),
            (
                interim.engine.native_decision().request,
                interim.engine.native_decision().allowed
            )
        );
        run.checkpoint("activate-keep", &mut core, &mut interim);
        assert!(run.other.is_none(), "activate keep: {:?}", run.other);

        // 5. Activate on cancel (no press handler) -> Accepted, allowed = 0
        let c_t = target_of(&mut core, "cancel");
        let i_t = target_ref(&mut interim, "cancel");
        let cv = core.send(Event::Native {
            target: c_t,
            kind: NativeEvent::Activate,
            request: 15,
            value: String::new(),
        });
        let iv = interim.send(Event::Native {
            target: i_t,
            kind: NativeEvent::Activate,
            request: 15,
            value: String::new(),
        });
        assert_eq!(cv, iv);
        assert_eq!(cv.1, Verdict::Accepted);
        assert_eq!(
            (
                core.engine.native_decision().request,
                core.engine.native_decision().allowed
            ),
            (
                interim.engine.native_decision().request,
                interim.engine.native_decision().allowed
            )
        );
    }
}

#[test]
fn dynamic_commandfor_matches_interim() {
    let source = r#"
component App
  state prefix = "alpha"
  action swap
    prefix = prefix == "alpha" ? "beta" : "alpha"
  view
    column
      button press=swap testId="swap"
        text "Swap"
      button commandfor=`${prefix}-sheet` command="show-modal" testId="open"
        text "Open"
      dialog id=`${prefix}-sheet` role="alertdialog" aria-label="Dynamic?" testId="dialog"
        text "Body"
        button commandfor=`${prefix}-sheet` command="close" testId="close"
          text "Close"
"#;
    let plan = contract::compile(source).unwrap();
    let missing = exact_core_link::admit(&plan).unwrap().missing;
    assert!(missing.is_empty(), "dynamic commandfor: {missing:?}");

    let (mut core, mut interim) = hosts(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(
        run.other.is_none(),
        "dynamic commandfor open: {:?}",
        run.other
    );

    let swap = CaseEvent::Tap("swap".into());
    let verdicts = (
        case_input(&mut core, &swap),
        case_input(&mut interim, &swap),
    );
    run.compare("swap", "input verdicts", verdicts.0, verdicts.1);
    run.checkpoint("swap", &mut core, &mut interim);
    assert!(
        run.other.is_none(),
        "dynamic commandfor swap: {:?}",
        run.other
    );
}
