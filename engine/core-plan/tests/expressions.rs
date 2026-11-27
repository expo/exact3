use exact_core_plan::{admit, boot};
use exact_plan::{ActionsId, Plan, SlotsId, Value};

#[test]
fn typed_expression_and_parameter_reach_the_mounted_text() {
    let source = r#"shape Label
  name: string

component App
  state model = Label(name="first")
  state visible = true
  state label = "old"
  action change(input: string)
    label = visible == true ? model.name + input : "hidden"
  view
    text label
"#;
    let plan = contract::compile(source).unwrap();
    let p = Plan::decode(&plan.encode()).unwrap();
    assert!(
        admit(&p).unwrap().missing.is_empty(),
        "{:?}",
        admit(&p).unwrap().missing
    );
    let mut s = boot(&p, 1, Default::default()).unwrap();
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
    let mut s = boot(&p, 1, Default::default()).unwrap();
    let view = |s: &exact_core_plan::Session<'_>| {
        s.reader().node_at(0).unwrap().text.try_string().unwrap()
    };
    assert_eq!(view(&s), "left");
    for (action, expected) in [(0, "right"), (1, "right"), (2, "new right")] {
        s.action(ActionsId(action), &[]).unwrap();
        assert_eq!(view(&s), expected);
    }
}
