use super::*;
use contract_difftest::script::Event as CaseEvent;

#[test]
fn inset_grouped_list_and_password_input_match_interim() {
    let source = r##"
component App
  state user = ""
  state secret = ""
  action setUser(v: string)
    user = v
  action setSecret(v: string)
    secret = v
  view
    column width="100%" height="100%"
      list listStyle="inset-grouped" flex=1 min-height=0 testId="settings"
        section
          header
            text "Account"
          row
            input value=user input=setUser autocomplete="username" placeholder="Username" aria-label="Username" testId="user" flex=1
          row
            input type="password" value=secret input=setSecret autocomplete="current-password" placeholder="Password" aria-label="Password" testId="pass" flex=1
          footer
            text "Use a long hyphenatable\u00ADphrase to verify overflow-wrap and hyphens."
"##;
    let plan = contract::compile(source).unwrap();
    let missing = exact_core_link::admit(&plan).unwrap().missing;
    assert!(missing.is_empty(), "inset-grouped list: {missing:?}");

    let (mut core, mut interim) = hosts(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(
        run.other.is_none(),
        "inset-grouped list open: {:?}",
        run.other
    );
}

#[test]
fn math_min_max_clamp_and_env_lengths_match_interim() {
    let source = r##"
component App
  state wide = false
  derive gutter = "max(0px, calc((100% - 480px) / 2))"
  derive pad = `max(0px, calc(env(-exact-readable-content-corners-inset-left) - 16px - ${gutter}))`
  action toggle
    wide = not wide
  view
    column width="100%" height="100%" padding-top="calc(env(-exact-safe-area-corners-inset-top) + 8px)" padding-left="max(calc(env(-exact-safe-area-corners-inset-left) + 16px), env(-exact-readable-content-corners-inset-left))"
      column margin-left=gutter margin-right=gutter padding-left=pad testId="centered"
        button press=toggle testId="toggle"
          text (wide ? "Wide" : "Narrow")
      column width="clamp(80px, 50%, 240px)" height="env(viewport-segment-height 0 0)" padding-left=(wide ? "env(viewport-segment-left 1 0)" : "12px") testId="clamped"
        text "Clamped box"
"##;
    let plan = contract::compile(source).unwrap();
    let missing = exact_core_link::admit(&plan).unwrap().missing;
    assert!(missing.is_empty(), "math/env lengths: {missing:?}");

    let (mut core, mut interim) = hosts(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "math/env open: {:?}", run.other);

    // Resize wide (800px > 480px) so max(0px, (100% - 480px) / 2) = 160px and clamp = 240px.
    let wide_vp = Viewport {
        width: 800.,
        height: 600.,
        ..VIEWPORT
    };
    #[cfg(exact_native)]
    let verdicts = {
        let insets = SafeAreaInsets {
            top: 24.,
            right: 12.,
            bottom: 16.,
            left: 20.,
        };
        (
            core.engine.resize_with_insets(wide_vp, insets),
            interim.engine.resize_with_insets(wide_vp, insets),
        )
    };
    #[cfg(not(exact_native))]
    let verdicts = (core.engine.resize(wide_vp), interim.engine.resize(wide_vp));
    run.compare("resize-wide", "resize verdicts", verdicts.0, verdicts.1);
    run.checkpoint("resize-wide", &mut core, &mut interim);
    assert!(run.other.is_none(), "math/env wide: {:?}", run.other);

    // Toggle computed env(viewport-segment-left 1 0) branch on single screen (falls back to 0px).
    let ev = CaseEvent::Tap("toggle".into());
    let verdicts = (case_input(&mut core, &ev), case_input(&mut interim, &ev));
    run.compare("toggle", "input verdicts", verdicts.0, verdicts.1);
    run.checkpoint("toggle", &mut core, &mut interim);
    assert!(run.other.is_none(), "math/env toggle: {:?}", run.other);
}

#[test]
fn native_props_and_top_layer_popover_match_interim() {
    let source = r##"
component App
  state tag = "first"
  state count = 1
  action next
    tag = "second"
    count = count + 1
  action openPop
    showModal("confirm-pop")
  view
    column width="100%" height="100%"
      column hatch="test-box" data-mode=tag data-step=`${count}` testId="hatched"
        button press=next testId="next"
          text `${tag}:${count}`
        button press=openPop testId="open-pop"
          text "Open"
      column id="confirm-pop" popover="auto" role="alertdialog" aria-label="Confirm?" width="50%" testId="pop"
        text "Proceed with action?"
        button popovertarget="confirm-pop" popovertargetaction="hide" testId="pop-close"
          text "Cancel"
"##;
    let plan = contract::compile(source).unwrap();
    let missing = exact_core_link::admit(&plan).unwrap().missing;
    assert!(missing.is_empty(), "native props & popover: {missing:?}");

    let (mut core, mut interim) = hosts(&plan, false).unwrap();
    #[cfg(exact_native)]
    interim.engine.select_dialog_commands().unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(
        run.other.is_none(),
        "native props & popover open: {:?}",
        run.other
    );

    let ev = CaseEvent::Tap("next".into());
    let verdicts = (case_input(&mut core, &ev), case_input(&mut interim, &ev));
    run.compare("next", "input verdicts", verdicts.0, verdicts.1);
    run.checkpoint("next", &mut core, &mut interim);
    assert!(
        run.other.is_none(),
        "native props & popover next: {:?}",
        run.other
    );
}

#[cfg(exact_canvas_images)]
#[test]
fn duo_lab_app_tabs_and_screens_match_interim() {
    use exact_plan::Value;

    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/duo-lab/app.contract");
    let plan = Plan::decode(&contract::compile_path(&path).unwrap().encode()).unwrap();
    let missing = exact_core_link::admit(&plan).unwrap().missing;
    assert!(missing.is_empty(), "duo-lab admit: {missing:?}");

    let mut core = Host::new(CoreEngine::new(&plan, 7, measured()).unwrap(), &plan);
    let mut interim_engine = exact_engine_interim::Calling::<exact_engine_calls::AppSources>::new(
        &plan.encode(),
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
    let mut interim = Host::new(interim_engine, &plan);

    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "duo-lab open: {:?}", run.other);

    // Deliver realistic replies for all 6 declared duo-lab data sources.
    let answer_for = |name: &str| -> Value {
        match name {
            "arrangementSupport" => Value::record(vec![Value::Bool(false)]),
            "items" => Value::list(vec![
                Value::record(vec![
                    Value::Number(1.),
                    Value::str("First item"),
                    Value::str("Summary one"),
                    Value::list(vec![Value::str("Body paragraph one.")]),
                ]),
                Value::record(vec![
                    Value::Number(2.),
                    Value::str("Second item"),
                    Value::str("Summary two"),
                    Value::list(vec![Value::str("Body paragraph two.")]),
                ]),
            ]),
            "imageRows" => Value::list(vec![Value::record(vec![
                Value::Number(1.),
                Value::str("https://example.test/one.png"),
                Value::str("Sample photo"),
            ])]),
            "document" => Value::record(vec![Value::list(vec![Value::record(vec![
                Value::Number(1.),
                Value::str("Plain paragraph"),
            ])])]),
            "feed" => Value::list(vec![Value::record(vec![
                Value::Number(1.),
                Value::str("User"),
                Value::str("Reflow post"),
            ])]),
            "keyboardRows" => Value::list(vec![
                Value::record(vec![Value::Number(0.)]),
                Value::record(vec![Value::Number(1.)]),
            ]),
            other => panic!("unexpected duo-lab source {other}"),
        }
    };
    let cc = core.engine.take_calls();
    let rc = interim.engine.take_calls();
    assert_eq!(cc.len(), rc.len(), "duo-lab initial call count");
    for (c, r) in cc.iter().zip(rc.iter()) {
        assert_eq!(c.source, r.source);
        let reply = Reply::Called(Ok(answer_for(&c.source).to_bytes()));
        let vc = core.engine.deliver(&c.capability, reply.clone());
        let vr = interim.engine.deliver(&r.capability, reply);
        run.compare(&c.source, "deliver", vc, vr);
        run.checkpoint(&c.source, &mut core, &mut interim);
        assert!(run.other.is_none(), "duo-lab {}: {:?}", c.source, run.other);
    }

    for (label, ev) in [
        ("tab-panes", CaseEvent::Tap("tab-panes".into())),
        ("tab-images", CaseEvent::Tap("tab-images".into())),
        ("tab-reflow", CaseEvent::Tap("tab-reflow".into())),
        ("tab-combos", CaseEvent::Tap("tab-combos".into())),
        ("open-note", CaseEvent::Tap("open-note".into())),
        ("note-back", CaseEvent::Tap("note-back".into())),
        ("tab-keyboard", CaseEvent::Tap("tab-keyboard".into())),
        ("open-form", CaseEvent::Tap("keyboard-open-form".into())),
        ("tab-arrangement", CaseEvent::Tap("tab-arrangement".into())),
        ("tab-fold", CaseEvent::Tap("tab-fold".into())),
    ] {
        let verdicts = (case_input(&mut core, &ev), case_input(&mut interim, &ev));
        run.compare(label, "input verdicts", verdicts.0, verdicts.1);
        run.checkpoint(label, &mut core, &mut interim);
        assert!(run.other.is_none(), "duo-lab {label}: {:?}", run.other);
    }
}
