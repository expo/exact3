use exact_core_link::{admit, boot};
use exact_plan::{ActionsId, DerivesId, Value};

#[test]
fn immutable_derived_values_boot_in_order_and_idle_clock_preserves_the_last_settlement() {
    let fixed=contract::compile("component App\n  state label = \"😀\"\n  derive width = label.length\n  derive copy = width.toString()\n  derive clock = performanceNow()\n  view\n    text copy testId=\"width\"\n").unwrap();
    assert!(admit(&fixed).unwrap().missing.is_empty());
    let mut s = exact_core_link::boot_at(
        &fixed,
        11,
        Default::default(),
        "/",
        3.,
        exact_core_plan::StyleColumn::Web,
    )
    .unwrap();
    assert_eq!(s.derive(DerivesId(1)), Some(&Value::str("2")));
    assert_eq!(s.derive(DerivesId(2)), Some(&Value::Number(3.)));
    s.advance(9.).unwrap();
    assert_eq!(s.derive(DerivesId(2)), Some(&Value::Number(3.)));
    assert_eq!(s.reader().node_at(0).unwrap().text, "2");
    let changing=contract::compile("component App\n  state label = \"😀\"\n  derive width = label.length\n  action change\n    label = \"x\"\n  view\n    text label\n").unwrap();
    let mut s = boot(
        &changing,
        12,
        Default::default(),
        exact_core_plan::StyleColumn::Web,
    )
    .unwrap();
    s.action(ActionsId(0), &[]).unwrap();
    assert_eq!(s.derive(DerivesId(0)), Some(&Value::Number(1.)));
}

#[test]
fn overflowing_an_authored_write_reports_its_name_and_restores_the_other_slot() {
    let p=contract::compile("component App\n  state n = 0\n  state label = \"old\"\n  action assign(v: number)\n    label = \"new\"\n    n = sum([v,v])\n  view\n    text label\n").unwrap();
    let mut s = boot(&p, 1, Default::default(), exact_core_plan::StyleColumn::Web).unwrap();
    let first = s.reader();
    let failure = s
        .action(ActionsId(0), &[Value::Number(f64::MAX)])
        .unwrap_err();
    assert_eq!(format!("{failure:?}"), "NonFiniteValue { name: \"n\" }");
    assert_eq!(s.reader().epoch(), first.epoch());
    assert_eq!(s.slot(exact_plan::SlotsId(1)), Some(&Value::str("old")));
    s.action(ActionsId(0), &[Value::Number(0.5)]).unwrap();
    assert_eq!(s.slot(exact_plan::SlotsId(0)), Some(&Value::Number(1.)));
}

#[test]
fn authored_argument_refusals_match_the_runner_before_a_turn() {
    let p=contract::compile("component App\n  state n = 0\n  action assign(v: number, note: string)\n    n = v\n  view\n    text n.toString()\n").unwrap();
    let mut s = boot(&p, 1, Default::default(), exact_core_plan::StyleColumn::Web).unwrap();
    let before = s.reader();
    for (args, expected) in [
        (
            vec![],
            "Arity { action: \"assign\", expected: 2, actual: 0 }",
        ),
        (
            vec![Value::str("n"), Value::str("")],
            "ArgumentType { action: \"assign\", param: \"v\" }",
        ),
        (
            vec![Value::Number(f64::INFINITY), Value::str("")],
            "NonFiniteValue { name: \"v\" }",
        ),
        (
            vec![
                Value::Number(2.),
                Value::from("x".repeat(exact_plan::strings::MAX_STRING + 1)),
            ],
            "StringTooLong { name: \"note\" }",
        ),
    ] {
        assert_eq!(
            format!("{:?}", s.action(ActionsId(0), &args).unwrap_err()),
            expected
        );
        assert_eq!(s.reader().epoch(), before.epoch());
        assert_eq!(s.slot(exact_plan::SlotsId(0)), Some(&Value::Number(0.)));
    }
}

#[test]
fn sampled_text_changes_on_a_commit_after_an_idle_advance() {
    let p=contract::compile("component App\n  state token = \"idle\"\n  action mark\n    token = \"marked\"\n  view\n    text performanceNow().toString()\n").unwrap();
    let mut s = boot(&p, 1, Default::default(), exact_core_plan::StyleColumn::Web).unwrap();
    s.advance(3.).unwrap();
    assert_eq!(s.reader().node_at(0).unwrap().text, "0");
    s.action(ActionsId(0), &[]).unwrap();
    assert_eq!(s.reader().node_at(0).unwrap().text, "3");
}

#[test]
fn mutable_derived_chains_settle_before_readers_and_keep_the_old_projection() {
    let p = contract::compile(
        r#"component App
  state label = "old"
  derive full = prefix + "!"
  derive prefix = label + "?"
  action edit(v: string)
    label = v
  view
    text full input=edit testId="label"
"#,
    )
    .unwrap();
    let mut s = boot(&p, 1, Default::default(), exact_core_plan::StyleColumn::Web).unwrap();
    let held = s.reader();
    let target = s.target("label").unwrap();
    s.dispatch(
        target,
        exact_plan::EventKind::Input,
        Some(Value::str("new")),
    )
    .unwrap();
    assert_eq!(s.reader().get(target).unwrap().text, "new?!");
    assert_eq!(held.get(target).unwrap().text, "old?!");
    let refused = s.dispatch(
        target,
        exact_plan::EventKind::Input,
        Some(Value::Number(1.)),
    );
    assert!(matches!(
        refused,
        Err(exact_core_plan::ActionError::ArgumentType { .. })
    ));
    assert_eq!(s.reader().get(target).unwrap().text, "new?!");
}

#[test]
fn an_invalid_computed_colour_clears_and_commits_the_runners_note() {
    let p = contract::compile(
        r##"component App
  state ink = "#123456"
  action change
    ink = "notacolour"
  view
    view color="#abcdef"
      text "edit" color=ink
      button "Change" press=change
"##,
    )
    .unwrap();
    let mut core =
        exact_core_link::boot(&p, 1, Default::default(), exact_core_plan::StyleColumn::Web)
            .unwrap();
    let first = core.reader();
    assert_eq!(first.node_at(1).unwrap().layout.unwrap().color, 0x123456ff);
    core.action(exact_plan::ActionsId(0), &[]).unwrap();
    assert_eq!(
        core.reader().node_at(1).unwrap().layout.unwrap().color,
        0xabcdefff
    );
    assert_eq!(first.node_at(1).unwrap().layout.unwrap().color, 0x123456ff);
    assert_eq!(
        core.journal(),
        ["view 2: invalid text-color value \"notacolour\"; unset"]
    );
}

#[path = "fixtures/style_forms.rs"]
mod style_forms;

/// Every computed form the census admits, stored, stored again and replaced by the next
/// form: invalid declarations commit well-formed view-scoped notes and never repeat
/// unchanged or match a mutated view number.
#[test]
fn every_admitted_computed_value_commits_the_runners_whole_note() {
    std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(|| {
            let (mut compared, mut noted) = (0, 0);
            let mut failures = Vec::new();
            for (attribute, bases, forms) in style_forms::computed() {
                for (i, form) in forms.iter().enumerate() {
                    let base = bases[usize::from(matches!(form, style_forms::Form::Str(_)))];
                    let string = |f: &style_forms::Form| matches!(f, style_forms::Form::Str(_));
                    let Some(second) = (1..forms.len())
                        .map(|k| forms[(i + k) % forms.len()])
                        .find(|f| string(f) == string(form))
                    else {
                        continue;
                    };
                    let source = format!(
                        "component App\n  state v = {}\n  action first\n    v = {}\n  action again\n    v = {}\n  action second\n    v = {}\n  view\n    view\n      view {attribute}=v\n        text \"label\"\n      button \"First\" press=first\n      button \"Again\" press=again\n      button \"Second\" press=second\n",
                        base.source(),
                        form.source(),
                        form.source(),
                        second.source()
                    );
                    let Ok(p) = contract::compile(&source) else {
                        continue;
                    };
                    if !admit(&p).is_ok_and(|a| a.missing.is_empty()) {
                        continue;
                    }
                    let mut core = boot(&p, 1, Default::default(), exact_core_plan::StyleColumn::Web).unwrap();
                    let mut replay = boot(&p, 2, Default::default(), exact_core_plan::StyleColumn::Web).unwrap();
                    for action in 0..3 {
                        core.action(ActionsId(action), &[]).unwrap();
                        replay.action(ActionsId(action), &[]).unwrap();
                    }
                    compared += 1;
                    let notes = core.journal();
                    noted += usize::from(!notes.is_empty());
                    if notes != replay.journal() {
                        failures.push(format!("{attribute} {}: non-deterministic journal", form.source()));
                    }
                    for line in notes {
                        if !line.starts_with("view 2: invalid ") || !line.ends_with("; unset") {
                            failures.push(format!("{attribute} {}: unexpected note {line:?}", form.source()));
                        }
                    }
                    // Seed: a note naming another view must never match the committed note.
                    let seeded: Vec<_> = notes
                        .iter()
                        .map(|line| line.replacen("view ", "view 9", 1))
                        .collect();
                    if !notes.is_empty() && seeded == notes {
                        failures.push(format!("{attribute}: the seeded view number passed"));
                    }
                }
            }
            println!("{compared} compared, {noted} with notes");
            assert!(failures.is_empty(), "{}", failures.join("\n"));
            assert!(compared >= 200 && noted >= 20, "{compared} compared, {noted} noted");
        })
        .unwrap()
        .join()
        .unwrap();
}
