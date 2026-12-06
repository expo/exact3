use super::*;
use contract_difftest::script::Event as CaseEvent;

#[test]
fn apple_list_and_clock_debounced_timers_match_interim() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps");

    let clock_plan = contract::compile_path(&root.join("web-fixture/clock/app.contract")).unwrap();
    let missing = exact_core_link::admit(&clock_plan).unwrap().missing;
    assert!(missing.is_empty(), "web-fixture/clock: {missing:?}");
    let (mut core, mut interim) = hosts(&clock_plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert_eq!(core.engine.deadline(), interim.engine.deadline());
    assert!(run.other.is_none(), "clock open: {:?}", run.other);

    for (label, ev) in [
        ("type-a", CaseEvent::Type("search".into(), "a".into())),
        ("clock-100", CaseEvent::Clock(100.)),
        ("rekey-ab", CaseEvent::Type("search".into(), "ab".into())),
        ("clock-200", CaseEvent::Clock(200.)),
        ("fire-debounce", CaseEvent::Clock(100.)),
        ("leave", CaseEvent::Tap("leave".into())),
    ] {
        let verdicts = (case_input(&mut core, &ev), case_input(&mut interim, &ev));
        run.compare(label, "input verdicts", verdicts.0, verdicts.1);
        run.checkpoint(label, &mut core, &mut interim);
        assert_eq!(
            core.engine.deadline(),
            interim.engine.deadline(),
            "clock deadline at {label}"
        );
        assert!(run.other.is_none(), "clock {label}: {:?}", run.other);
    }

    let list_plan = contract::compile_path(&root.join("apple-list/app.contract")).unwrap();
    let missing = exact_core_link::admit(&list_plan).unwrap().missing;
    assert!(missing.is_empty(), "apple-list: {missing:?}");
    let (mut core, mut interim) = hosts(&list_plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert_eq!(core.engine.deadline(), interim.engine.deadline());
    assert!(run.other.is_none(), "apple-list open: {:?}", run.other);

    for (label, ev) in [
        ("type-q", CaseEvent::Type("search".into(), "q".into())),
        ("clock-150", CaseEvent::Clock(150.)),
        ("rekey-qu", CaseEvent::Type("search".into(), "qu".into())),
        ("clock-200", CaseEvent::Clock(200.)),
        ("fire-seek", CaseEvent::Clock(100.)),
        ("close-search", CaseEvent::Tap("close-search".into())),
    ] {
        let verdicts = (case_input(&mut core, &ev), case_input(&mut interim, &ev));
        run.compare(label, "input verdicts", verdicts.0, verdicts.1);
        run.checkpoint(label, &mut core, &mut interim);
        assert_eq!(
            core.engine.deadline(),
            interim.engine.deadline(),
            "apple-list deadline at {label}"
        );
        assert!(run.other.is_none(), "apple-list {label}: {:?}", run.other);
    }
}

#[test]
fn repeating_oneshot_and_gated_timers_match_interim() {
    let source = r#"component App
  state count = 0
  state done = 0
  state active = false
  state phase = 0
  action tick
    count = count + 1
  action finish
    done = done + 1
  action enable
    active = true
  action bump
    phase = phase + 1
  action disable
    active = false
  task beat mount
    every(100, tick)
  task waiter when active key=phase
    after(250, finish)
  view
    column
      text `${count}|${done}|${active}|${phase}` testId="status"
      button "Enable" press=enable testId="enable"
      button "Bump" press=bump testId="bump"
      button "Disable" press=disable testId="disable"
"#;
    let plan = contract::compile(source).unwrap();
    let missing = exact_core_link::admit(&plan).unwrap().missing;
    assert!(missing.is_empty(), "{missing:?}");
    let (mut core, mut interim) = hosts(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert_eq!(core.engine.deadline(), interim.engine.deadline());
    assert!(run.other.is_none(), "open: {:?}", run.other);

    for (label, ev) in [
        ("advance-350", CaseEvent::Clock(350.)),
        ("enable-at-350", CaseEvent::Tap("enable".into())),
        ("advance-250-tie", CaseEvent::Clock(250.)),
        ("stay-fired-100", CaseEvent::Clock(100.)),
        ("bump-rekey", CaseEvent::Tap("bump".into())),
        ("advance-100", CaseEvent::Clock(100.)),
        ("disable-cancel", CaseEvent::Tap("disable".into())),
        ("advance-200", CaseEvent::Clock(200.)),
    ] {
        let verdicts = (case_input(&mut core, &ev), case_input(&mut interim, &ev));
        run.compare(label, "input verdicts", verdicts.0, verdicts.1);
        run.checkpoint(label, &mut core, &mut interim);
        assert_eq!(
            core.engine.deadline(),
            interim.engine.deadline(),
            "deadline at {label}"
        );
        assert!(run.other.is_none(), "{label}: {:?}", run.other);
    }

    // `by_ms: None` advances to the next due deadline on both engines.
    let v_core = core.send(Event::Clock { by_ms: None });
    let v_interim = interim.send(Event::Clock { by_ms: None });
    assert_eq!(v_core, v_interim);
    run.checkpoint("advance-next-deadline", &mut core, &mut interim);
    assert_eq!(core.engine.deadline(), interim.engine.deadline());
    assert!(run.other.is_none(), "next deadline: {:?}", run.other);
}
