//! A component-owned resource on `CoreEngine` (LLP 1191 S4b): its gate's
//! second entry says whether its instance is mounted. Unmounted, its request
//! is retired and its value goes back to the stand-in, so an instance mounted
//! again shows the stand-in and is pending until its own reply, and the old
//! instance's reply lands nowhere. An ordinary `when` gate has one entry and
//! keeps its value while closed.
//!
//! [`remount`] is the check; the seed is the compiled plan with the mount
//! entry stripped, run through it.
use super::*;
use exact_core_data::{cell, TicketState};
use exact_core_eval::ResourcePart;

const OWNED: &str = r#"
component App:
  state show = true
  action toggle:
    show = !show
  view:
    column:
      if show:
        Card(id="a")
component Card:
  props:
    id: string
  resource got = read(id) as shape number
  view:
    column:
      text `${id}:${got}` testId=id
"#;

fn compiled(source: &str) -> Plan {
    Plan::decode(&contract::compile(source).unwrap().encode()).unwrap()
}

/// The plan with each resource's mount entry dropped from its gate.
fn never_unmounted(mut plan: Plan) -> Plan {
    let mut stripped = 0;
    for row in &mut plan.resources {
        if row.gate.len == 2 {
            row.gate.len = 1;
            stripped += 1;
        }
    }
    assert_eq!(
        stripped, 1,
        "the seed's anchor: one resource with a mount entry"
    );
    plan
}

/// Take and acknowledge what the session has to publish.
fn shown(s: &mut Session) {
    while let Some(revision) = s.take_revision() {
        s.acknowledge(revision.epoch).unwrap();
    }
}

/// What the resource shows: its value and whether it is pending.
fn got(p: &Plan, s: &Session) -> (Option<Value>, bool) {
    let pending = cell(p, 0, ResourcePart::Pending);
    let pending = s.state.as_ref().unwrap().graph.slots[pending].value == Value::Bool(true);
    (s.resource_value(0).cloned(), pending)
}

/// Record `what` when the resource shows `got` where `want` was due.
fn expect(found: &mut Vec<String>, what: &str, got: (Option<Value>, bool), want: (f64, bool)) {
    let want = (Some(Value::Number(want.0)), want.1);
    if got != want {
        found.push(format!("{what}: {got:?}, want {want:?}"));
    }
}

/// Mount, answer, unmount and mount again twice, the second time with a
/// request in flight whose reply comes after the remount. Every failure.
fn remount(p: &Plan) -> Vec<String> {
    let mut found = Vec::new();
    let toggle = (p.actions.iter())
        .position(|a| p.str(a.name) == "toggle")
        .expect("the toggle action");
    let toggle = |s: &mut Session| {
        s.action(ActionsId(toggle as u32), &[]).unwrap();
        shown(s);
    };
    let mut s = boot_selected(
        p,
        7,
        Constraints::new(20_480, 40_960),
        "/",
        0.,
        crate::DYNAMIC,
    )
    .expect("the plan boots");
    shown(&mut s);
    let calls = s.take_calls();
    let [first] = &calls[..] else {
        return vec![format!("mount asks once: {} calls", calls.len())];
    };
    s.settle_work(first.capability, Some(Value::Number(7.)))
        .unwrap();
    shown(&mut s);
    expect(&mut found, "the first answer", got(p, &s), (7., false));

    // Unmounted and mounted again: the stand-in, pending, asked afresh.
    toggle(&mut s);
    expect(&mut found, "unmounted", got(p, &s), (0., false));
    toggle(&mut s);
    expect(
        &mut found,
        "remounted shows the old answer",
        got(p, &s),
        (0., true),
    );
    let calls = s.take_calls();
    let [second] = &calls[..] else {
        found.push(format!("remount asks afresh: {} calls", calls.len()));
        return found;
    };

    // Unmounted with that request in flight: retired, and its reply,
    // delivered once the next instance lives, lands nowhere.
    toggle(&mut s);
    if matches!(s.work_state(second.capability), TicketState::Live) {
        found.push("the unmounted instance's request is still live".into());
    }
    toggle(&mut s);
    let calls = s.take_calls();
    let [third] = &calls[..] else {
        found.push(format!(
            "the second remount asks afresh: {} calls",
            calls.len()
        ));
        return found;
    };
    let _ = s.settle_work(second.capability, Some(Value::Number(8.)));
    shown(&mut s);
    expect(
        &mut found,
        "the old instance's reply",
        got(p, &s),
        (0., true),
    );
    s.settle_work(third.capability, Some(Value::Number(9.)))
        .unwrap();
    shown(&mut s);
    expect(
        &mut found,
        "the new instance's own reply",
        got(p, &s),
        (9., false),
    );
    found
}

#[test]
fn a_remounted_instance_shows_the_stand_in_until_its_own_reply() {
    let p = compiled(OWNED);
    let found = remount(&p);
    assert!(found.is_empty(), "{found:#?}");
    // Seed: no mount entry, the closed gate keeps the old answer.
    let kept = remount(&never_unmounted(p));
    for want in [
        "unmounted: (Some(Number(7.0))",
        "remounted shows the old answer: (Some(Number(7.0)), true)",
    ] {
        assert!(
            kept.iter().any(|f| f.starts_with(want)),
            "a plan with no mount entry must fail with {want:?}: {kept:#?}"
        );
    }
}

#[test]
fn an_ordinary_when_gate_keeps_its_value_while_closed() {
    let p = compiled(
        r#"
component App:
  state open = true
  resource got = read("a") when open as shape number
  action toggle:
    open = not open
  view:
    column:
      text `${got}`
"#,
    );
    assert!(p.resources.iter().all(|r| r.gate.len == 1));
    let mut s = boot_selected(
        &p,
        7,
        Constraints::new(20_480, 40_960),
        "/",
        0.,
        crate::DYNAMIC,
    )
    .expect("the plan boots");
    shown(&mut s);
    let cap = s.take_calls().pop().expect("asked").capability;
    s.settle_work(cap, Some(Value::Number(7.))).unwrap();
    s.action(ActionsId(0), &[]).unwrap();
    shown(&mut s);
    assert_eq!(got(&p, &s), (Some(Value::Number(7.)), false));
}
