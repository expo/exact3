use exact_core_link::{admit, boot};
use exact_plan::{ActionsId, Plan, SlotsId, Value};

#[test]
fn typed_expression_and_parameter_reach_the_mounted_text() {
    let source = r#"type Label = {
  name: string,
}

component App:
  state model = Label(name="first")
  state visible = true
  state label = "old"
  action change(input: string):
    label = visible == true ? model.name + input : "hidden"
  view:
    text label
"#;
    let plan = contract::compile(source).unwrap();
    let p = Plan::decode(&plan.encode()).unwrap();
    assert!(
        admit(&p).unwrap().missing.is_empty(),
        "{:?}",
        admit(&p).unwrap().missing
    );
    let mut s = boot(&p, 1, Default::default(), exact_core_plan::StyleColumn::Web).unwrap();
    s.action(ActionsId(0), &[Value::str("!")]).unwrap();
    assert_eq!(s.slot(SlotsId(2)), Some(&Value::str("first!")));
    assert_eq!(s.reader().node_at(0).unwrap().text, "first!");
}

#[test]
fn changing_the_guard_switches_only_the_active_slot_subscription() {
    let source = r#"component App
  state pick = true
  state a = "left"
  state b = "right"
  action right
    pick = false
  action editLeft
    a = "new left"
  action editRight
    b = "new right"
  view
    text (pick ? a : b)
"#;
    let p = contract::compile(source).unwrap();
    let mut s = boot(&p, 1, Default::default(), exact_core_plan::StyleColumn::Web).unwrap();
    let view =
        |s: &exact_core_plan::Session| s.reader().node_at(0).unwrap().text.try_string().unwrap();
    assert_eq!(view(&s), "left");
    for (action, expected) in [(0, "right"), (1, "right"), (2, "new right")] {
        s.action(ActionsId(action), &[]).unwrap();
        assert_eq!(view(&s), expected);
    }
}

#[test]
fn filtering_preserves_order_and_passes_the_original_index() {
    let source = r#"component App:
  state items = ["first", "skip", "last"]
  derive kept = items.filter((item, index) => index != 1 && item != "skip")
  view:
    text kept.join("|")
"#;
    let p = contract::compile(source).unwrap();
    let session = boot(&p, 1, Default::default(), exact_core_plan::StyleColumn::Web).unwrap();
    assert_eq!(session.reader().node_at(0).unwrap().text, "first|last");
}

#[test]
fn division_is_ieee_and_a_non_finite_quotient_refuses_the_turn() {
    let source = r#"component App
  state a = 7
  state b = 2
  derive q = a / b
  action zero
    b = 0
  action four
    b = 4
  view
    text `${q}`
"#;
    let p = contract::compile(source).unwrap();
    let p = Plan::decode(&p.encode()).unwrap();
    assert!(admit(&p).unwrap().missing.is_empty());
    let mut s = boot(&p, 1, Default::default(), exact_core_plan::StyleColumn::Web).unwrap();
    let text = |s: &exact_core_plan::Session| s.reader().node_at(0).unwrap().text;
    assert_eq!(text(&s), "3.5");
    let refused = s.action(ActionsId(0), &[]).unwrap_err();
    // Refused as the reference refuses it: the derive holds a number that is not finite.
    let cause = format!("{refused:?}");
    assert!(
        cause.contains("NonFiniteDerive { name: \"q\" }"),
        "7 / 0: {cause}"
    );
    assert_eq!(text(&s), "3.5");
    assert_eq!(s.slot(SlotsId(1)), Some(&Value::Number(2.)));
    s.action(ActionsId(1), &[]).unwrap();
    assert_eq!(text(&s), "1.75");
}
