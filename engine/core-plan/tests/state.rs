use exact_plan::{ActionsId, Plan, SlotsId, Value};

fn compile(source: &str) -> Plan {
    Plan::decode(&contract::compile(source).unwrap().encode()).unwrap()
}

#[test]
fn a_trap_after_a_write_preserves_slot_derive_scene_and_the_next_action() {
    let mut p = compile("component App\n  state a = \"old\"\n  state b = 2\n  derive label = a\n  action broken\n    a = \"new\"\n    b = 3\n  action good\n    a = \"ok\"\n  view\n    text label\n");
    let body = p.actions[0].body;
    let bytes = p.code(body);
    let str_operand = bytes[1..5].to_vec();
    let mut wrong = bytes.to_vec();
    let at = 10;
    assert_eq!(wrong[at], exact_plan::Opcode::Number as u8);
    wrong.splice(
        at..at + 9,
        [vec![exact_plan::Opcode::Str as u8], str_operand].concat(),
    );
    p.actions[0].body = exact_plan::Code {
        offset: p.code.len() as u32,
        len: wrong.len() as u32,
    };
    p.code.to_mut().extend(wrong);
    let p = Plan::decode(&p.encode()).unwrap();
    let mut s = exact_core_plan::boot(&p, 1, Default::default()).unwrap();
    let old = s.take_revision().unwrap();
    s.acknowledge(old.epoch).unwrap();
    assert_eq!(
        s.action(ActionsId(0), &[]),
        Err(exact_core_plan::ActionError::SlotType { slot: "b".into() })
    );
    assert_eq!(s.slot(SlotsId(0)), Some(&Value::str("old")));
    assert_eq!(s.slot(SlotsId(1)), Some(&Value::Number(2.0)));
    assert_eq!(s.derive(exact_plan::DerivesId(0)), Some(&Value::str("old")));
    assert_eq!(s.reader().node_at(0).unwrap().text, "old");
    assert!(s.take_revision().is_none());
    s.action(ActionsId(1), &[]).unwrap();
    assert_eq!(s.reader().node_at(0).unwrap().text, "ok");
}

/// The clock limit is the session's, whether or not the plan has state.
#[test]
fn the_clock_limit_holds_with_and_without_state() {
    const MAX: f64 = 9_007_199_254_740_991.;
    for source in [
        include_str!("../../../apps/hello/app.contract"),
        "component App\n  state n = 1\n  view\n    text \"x\"\n",
    ] {
        let p = contract::compile(source).unwrap();
        let mut s = exact_core_plan::boot_at(&p, 1, Default::default(), "/", MAX - 1.).unwrap();
        s.advance(1.).unwrap();
        assert_eq!(
            s.advance(1.),
            Err(exact_core_plan::ActionError::ClockOutOfRange)
        );
        s.advance(0.).unwrap();
    }
}
