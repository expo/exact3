use exact_plan::{EventKind, Plan, SlotsId, Value};

#[test]
fn press_uses_snapshot_arguments_and_refuses_a_bad_third_write_atomically() {
    let source = r#"component App
  state first = "old"
  state second = "before"
  state third = 0
  action change(v: string)
    first = "new"
    second = v
    third = 3
  view
    button press=change(first) testId="go"
      text second testId="result"
"#;
    // Isolate the control rows from the compiler's implied platform styles.
    let mut plan = contract::compile(source).unwrap();
    let schema: serde_json::Value =
        serde_json::from_str(include_str!("../../../scene/tables/schema.json")).unwrap();
    let role = schema["props"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "accessibilityRole")
        .unwrap()["id"]
        .as_u64()
        .unwrap() as u16;
    let mut bindings = Vec::new();
    for node in plan.nodes.to_mut() {
        let start = bindings.len() as u32;
        bindings.extend(
            node.bindings
                .iter()
                .map(|id| plan.bindings.get(id.0 as usize).unwrap())
                .filter(|b| b.kind == exact_plan::BindingKind::Prop && b.id != role),
        );
        node.bindings = exact_plan::BindingsRange {
            start,
            len: bindings.len() as u32 - start,
        };
    }
    *plan.bindings.to_mut() = bindings;
    for seed in [false, true] {
        let mut p = plan.clone();
        if seed {
            let body = p.actions[0].body;
            let mut bytes = p.code(body).to_vec();
            let at = bytes
                .iter()
                .rposition(|&b| b == exact_plan::Opcode::StoreSlot as u8)
                .unwrap();
            assert_eq!(&bytes[at + 1..at + 5], &2u32.to_le_bytes());
            assert_eq!(bytes[at - 9], exact_plan::Opcode::Number as u8);
            let old = bytes[..5].to_vec();
            assert_eq!(old[0], exact_plan::Opcode::Str as u8);
            bytes.splice(at - 9..at, old);
            p.actions[0].body = exact_plan::Code {
                offset: p.code.len() as u32,
                len: bytes.len() as u32,
            };
            p.code.to_mut().extend(bytes);
        }
        let p = Plan::decode(&p.encode()).unwrap();
        let mut s =
            exact_core_link::boot(&p, 1, Default::default(), exact_core_plan::StyleColumn::Web)
                .unwrap();
        let old = s.reader();
        let base = s.take_revision().unwrap();
        s.acknowledge(base.epoch).unwrap();
        let target = s.target("go").unwrap();
        // A button has no form payload conversion. The action checks the extra argument.
        let unexpected = s.dispatch(target, exact_plan::EventKind::Press, Some(Value::str("x")));
        assert!(
            matches!(
                unexpected,
                Err(exact_core_plan::ActionError::Arity {
                    expected: 1,
                    actual: 2,
                    ..
                })
            ),
            "{unexpected:?}"
        );
        let outcome = s.dispatch(target, exact_plan::EventKind::Press, None);
        if seed {
            assert_eq!(
                outcome,
                Err(exact_core_plan::ActionError::SlotType {
                    slot: "third".into()
                })
            );
            assert_eq!(s.slot(SlotsId(0)), Some(&Value::str("old")));
            assert_eq!(s.slot(SlotsId(1)), Some(&Value::str("before")));
            assert_eq!(s.slot(SlotsId(2)), Some(&Value::Number(0.)));
            assert_eq!(s.reader().epoch(), old.epoch());
            assert!(s.take_revision().is_none());
        } else {
            outcome.unwrap();
            assert_eq!(s.slot(SlotsId(0)), Some(&Value::str("new")));
            assert_eq!(s.slot(SlotsId(1)), Some(&Value::str("old")));
            assert_eq!(s.slot(SlotsId(2)), Some(&Value::Number(3.)));
            assert_eq!(
                s.reader().get(s.target("result").unwrap()).unwrap().text,
                "old"
            );
        }
        assert_eq!(old.get(s.target("result").unwrap()).unwrap().text, "before");
    }
}

#[test]
fn a_bound_argument_trap_keeps_the_previous_settlement_and_byte_offset() {
    let source = include_str!("fixtures/bound-input.contract");
    let plan = Plan::decode(&contract::compile(source).unwrap().encode()).unwrap();
    let mut session = exact_core_link::boot(
        &plan,
        1,
        Default::default(),
        exact_core_plan::StyleColumn::Web,
    )
    .unwrap();
    let target = session.target("go").unwrap();
    let payload = Some(Value::str("!"));
    session
        .dispatch(target, EventKind::Input, payload.clone())
        .unwrap();
    let held = session.reader();
    assert_eq!(held.get(target).unwrap().text, "0,1,2!");
    let revision = session.take_revision().unwrap();
    session.acknowledge(revision.epoch).unwrap();
    let expected = exact_core_plan::ActionError::Trap(exact_core_eval::Trap::RangeCount {
        pc: 5,
        non_finite: false,
    });
    assert_eq!(
        session.dispatch(target, EventKind::Input, payload),
        Err(expected)
    );
    assert_eq!(session.slot(SlotsId(0)), Some(&Value::Number(0.5)));
    assert_eq!(session.reader().get(target), held.get(target));
    assert_eq!(session.reader().epoch(), held.epoch());
    assert!(session.take_revision().is_none());
}

#[test]
fn refused_delivery_restores_the_clock_before_the_next_action() {
    let plan = contract::compile(
        r#"component App
  state stamp = 1
  action record(v: string)
    stamp = performanceNow()
  view
    text "go" input=record testId="clock"
"#,
    )
    .unwrap();
    let mut session = exact_core_link::boot(
        &plan,
        9,
        Default::default(),
        exact_core_plan::StyleColumn::Web,
    )
    .unwrap();
    let id = session.target("clock").unwrap();
    let epoch = session.reader().epoch();
    let refusal = session.dispatch_at(id, EventKind::Input, Some(Value::Bool(true)), Some(47.));
    assert!(matches!(
        refusal,
        Err(exact_core_plan::ActionError::ArgumentType { .. })
    ));
    assert_eq!(session.reader().epoch(), epoch);
    session
        .dispatch(id, EventKind::Input, Some(Value::str("ok")))
        .unwrap();
    assert_eq!(session.slot(SlotsId(0)), Some(&Value::Number(0.)));
    session
        .dispatch_at(id, EventKind::Input, Some(Value::str("ok")), Some(53.))
        .unwrap();
    assert_eq!(session.slot(SlotsId(0)), Some(&Value::Number(53.)));
}
