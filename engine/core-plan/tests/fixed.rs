use exact_core_plan::{admit, boot};
use exact_plan::{ActionsId, DerivesId, Value};

#[test]
fn immutable_derived_values_boot_in_order_and_idle_clock_preserves_the_last_settlement() {
    let fixed=contract::compile("component App\n  state label = \"😀\"\n  derive width = label.length\n  derive copy = width.toString()\n  derive clock = performanceNow()\n  view\n    text copy testId=\"width\"\n").unwrap();
    assert!(admit(&fixed).unwrap().missing.is_empty());
    let mut s = exact_core_plan::boot_at(&fixed, 11, Default::default(), "/", 3.).unwrap();
    assert_eq!(s.derive(DerivesId(1)), Some(&Value::str("2")));
    assert_eq!(s.derive(DerivesId(2)), Some(&Value::Number(3.)));
    s.advance(9.).unwrap();
    assert_eq!(s.derive(DerivesId(2)), Some(&Value::Number(3.)));
    assert_eq!(s.reader().node_at(0).unwrap().text, "2");
    let changing=contract::compile("component App\n  state label = \"😀\"\n  derive width = label.length\n  action change\n    label = \"x\"\n  view\n    text label\n").unwrap();
    assert!(admit(&changing)
        .unwrap()
        .missing
        .contains_key("derives.computed-or-scoped"));
}

#[test]
fn overflowing_an_authored_write_reports_its_name_and_restores_the_other_slot() {
    let p=contract::compile("component App\n  state n = 0\n  state label = \"old\"\n  action assign(v: number)\n    label = \"new\"\n    n = sum([v,v])\n  view\n    text label\n").unwrap();
    let mut s = boot(&p, 1, Default::default()).unwrap();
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
    let mut s = boot(&p, 1, Default::default()).unwrap();
    let before = s.reader();
    for args in [
        vec![],
        vec![Value::str("n"), Value::str("")],
        vec![Value::Number(f64::INFINITY), Value::str("")],
        vec![
            Value::Number(2.),
            Value::from("x".repeat(exact_plan::strings::MAX_STRING + 1)),
        ],
    ] {
        let expected =
            exact_runner::runner::check_action_arguments(&p, ActionsId(0), &args).unwrap_err();
        assert_eq!(
            format!("{:?}", s.action(ActionsId(0), &args).unwrap_err()),
            format!("{expected:?}")
        );
        assert_eq!(s.reader().epoch(), before.epoch());
        assert_eq!(s.slot(exact_plan::SlotsId(0)), Some(&Value::Number(0.)));
    }
}

#[test]
fn sampled_text_changes_on_a_commit_after_an_idle_advance() {
    let p=contract::compile("component App\n  state token = \"idle\"\n  action mark\n    token = \"marked\"\n  view\n    text performanceNow().toString()\n").unwrap();
    let mut s = boot(&p, 1, Default::default()).unwrap();
    s.advance(3.).unwrap();
    assert_eq!(s.reader().node_at(0).unwrap().text, "0");
    s.action(ActionsId(0), &[]).unwrap();
    assert_eq!(s.reader().node_at(0).unwrap().text, "3");
}
