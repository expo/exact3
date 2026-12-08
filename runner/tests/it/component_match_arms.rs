//! A component that owns a request under a view `match` arm (LLP 1191 S4b):
//! its resource is gated on that arm showing, and its mount entry is the
//! same, so switching arms unmounts the instance, retires its request and
//! its answer, and switching back asks afresh with the stand-in shown.
//!
//! [`explore`] is the check; its seeds are the compiled plan with the mount
//! entries dropped (switching arms retires nothing) and with the two arms'
//! gates exchanged (each instance asks while the other arm shows).
use super::component_requests::{
    asked, boot, gated_on_the_first, never_unmounted, refused_as_stale, reply, shown, Receiver,
};
use exact_plan::Plan;

/// `Card` under two arms of a `match`, one arm binding a payload, and a
/// third arm with no instance.
const ARMS: &str = r##"shape Got {
  phase: string
}
enum Mode {
  First
  Second(n: number)
  Neither
}
component App {
  state m: Mode = Mode.First
  action toFirst { m = Mode.First }
  action toSecond { m = Mode.Second(2) }
  action toNeither { m = Mode.Neither }
  view {
    column {
      match m {
        case First { Card(id="a") }
        case Second(n) { Card(id="b") }
        case Neither { text("none", testId="none") }
      }
    }
  }
}
component Card(id: string) {
  resource got = receive(id) as shape Got
  view {
    column {
      text(`${id}:${got.phase}`, testId=id)
      text(`${pending(got)}`, testId=`pending-${id}`)
    }
  }
}
"##;

/// Every failure the arm switches show, in order.
fn explore(plan: Plan) -> Vec<String> {
    let mut found = Vec::new();
    let mut expect = |what: &str, got: Option<String>, want: Option<&str>| {
        if got.as_deref() != want {
            found.push(format!("{what}: {got:?}, want {want:?}"));
        }
    };
    let receiver = Receiver::default();
    let in_flight = receiver.in_flight.clone();
    let mut r = boot(plan, receiver);
    let names = |t: &[(String, u64)]| format!("{:?}", t.iter().map(|t| &t.0).collect::<Vec<_>>());
    let at = |t: &[(String, u64)], u: &str| t.iter().find(|t| t.0 == u).map_or(u64::MAX, |t| t.1);
    let boot_asks = asked(&mut r);
    expect(
        "boot asks the shown arm's",
        Some(names(&boot_asks)),
        Some("[\"a\"]"),
    );
    let _ = r.fulfill(at(&boot_asks, "a"), reply("a1"));
    expect("a's reply", shown(&r, "a"), Some("a:a1"));

    // The second arm: a is unmounted, b mounts and asks.
    r.act("toSecond", Vec::new()).unwrap();
    let second = asked(&mut r);
    expect("second arm asks", Some(names(&second)), Some("[\"b\"]"));
    expect("a unmounted", shown(&r, "a"), None);
    expect("b pending", shown(&r, "pending-b"), Some("true"));

    // Back with b's request in flight: it is let go, and a mounts afresh.
    r.act("toFirst", Vec::new()).unwrap();
    let first = asked(&mut r);
    expect("first arm asks again", Some(names(&first)), Some("[\"a\"]"));
    let live = in_flight.borrow().join(",");
    expect("b's request let go", Some(live), Some("a"));
    expect(
        "a remounted shows the old answer",
        shown(&r, "a"),
        Some("a:"),
    );
    expect(
        "a remounted is pending",
        shown(&r, "pending-a"),
        Some("true"),
    );
    let late = refused_as_stale(&mut r, at(&second, "b"), reply("late"));
    expect("b's late reply", late, None);
    expect("b's late reply on a", shown(&r, "a"), Some("a:"));
    let _ = r.fulfill(at(&first, "a"), reply("a2"));
    expect("a's own reply", shown(&r, "a"), Some("a:a2"));

    // The arm with no instance: everything is unmounted and let go.
    r.act("toSecond", Vec::new()).unwrap();
    let b2 = at(&asked(&mut r), "b");
    r.act("toNeither", Vec::new()).unwrap();
    expect("nothing asked", Some(names(&asked(&mut r))), Some("[]"));
    let live = in_flight.borrow().join(",");
    expect("nothing in flight", Some(live), Some(""));
    let late = refused_as_stale(&mut r, b2, reply("late"));
    expect("b's reply after its arm left", late, None);
    found
}

fn compiled(source: &str) -> Plan {
    contract::compile(source).unwrap_or_else(|e| panic!("{e}"))
}

/// The plan with the two instances' gates exchanged: each asks while the
/// other's arm shows.
fn arms_exchanged(mut plan: Plan) -> Plan {
    assert_eq!(plan.resources.len(), 2, "the seed's anchor: two rows");
    let (a, b) = (plan.resources[0].gate, plan.resources[1].gate);
    plan.resources[0].gate = b;
    plan.resources[1].gate = a;
    plan
}

#[test]
fn an_instance_under_a_match_arm_owns_its_request_while_the_arm_shows() {
    let plan = compiled(ARMS);
    let gates: Vec<u32> = plan.resources.iter().map(|r| r.gate.len).collect();
    assert_eq!(gates, [2, 2], "a gate and a mount entry for each instance");
    let found = explore(plan);
    assert!(found.is_empty(), "{found:#?}");
}

#[test]
fn seeded_arm_switches_that_retire_nothing_or_gate_the_wrong_arm_are_refused() {
    let kept = explore(never_unmounted(compiled(ARMS)));
    let want = "a remounted shows the old answer: Some(\"a:a1\")";
    assert!(kept.iter().any(|f| f.starts_with(want)), "{kept:#?}");
    let exchanged = explore(arms_exchanged(compiled(ARMS)));
    let want = "boot asks the shown arm's: Some(\"[\\\"b\\\"]\")";
    assert!(
        exchanged.iter().any(|f| f.starts_with(want)),
        "{exchanged:#?}"
    );
}

/// `k` arms of a `match`, a `Card` under each.
fn arms(k: usize) -> String {
    let variants: String = (0..k).map(|i| format!("  V{i}\n")).collect();
    let actions: String = (0..k)
        .map(|i| format!("  action to{i} {{ m = Mode.V{i} }}\n"))
        .collect();
    let cases: String = (0..k)
        .map(|i| format!("        case V{i} {{ Card(id=\"c{i}\") }}\n"))
        .collect();
    format!("shape Got {{\n  phase: string\n}}\nenum Mode {{\n{variants}}}\ncomponent App {{\n  state m: Mode = Mode.V0\n{actions}  view {{\n    column {{\n      match m {{\n{cases}      }}\n    }}\n  }}\n}}\ncomponent Card(id: string) {{\n  resource got = receive(id) as shape Got\n  view {{\n    text(`${{id}}:${{got.phase}}`, testId=id)\n  }}\n}}\n")
}

/// The cost law (W10) over `k` arms, an instance owning one resource under
/// each: a mount asks one; a switch of arms lets exactly one request go
/// and asks exactly one, whatever `k`. A settlement evaluates each row's
/// gate, and the mount entry of each row whose gate is closed: at most
/// `2k - 1` `match`es of at most `k` arms, so `O(k²)` arm tests, and
/// inlining builds the `k` gates of `k` arms once. The requests asked and
/// let go do not grow with `k`. Counts that break it, in order.
fn counted(plan: Plan) -> Vec<String> {
    let k = plan.resources.len();
    let receiver = Receiver::default();
    let in_flight = receiver.in_flight.clone();
    let started = std::time::Instant::now();
    let mut r = boot(plan, receiver);
    let mut found = Vec::new();
    let mut law = |what: &str, got: usize, bound: usize| {
        if got != bound {
            found.push(format!("{what}: {got}, bound {bound}"));
        }
    };
    law("asks at mount", asked(&mut r).len(), 1);
    r.act("to1", Vec::new()).unwrap();
    law("asks on a switch", asked(&mut r).len(), 1);
    law("in flight after a switch", in_flight.borrow().len(), 1);
    r.act("to0", Vec::new()).unwrap();
    law("asks on a switch back", asked(&mut r).len(), 1);
    law("in flight after a switch back", in_flight.borrow().len(), 1);
    eprintln!("k = {k}: {:?}", started.elapsed());
    found
}

#[test]
fn the_arm_cost_law_holds_at_two_and_sixteen_arms_and_refuses_its_seed() {
    for k in [2, 16] {
        let found = counted(compiled(&arms(k)));
        assert!(found.is_empty(), "k = {k}: {found:#?}");
    }
    // Seed: every arm's instance gated, and mounted, on the first arm.
    let found = counted(gated_on_the_first(compiled(&arms(16))));
    for want in ["asks at mount: 16, bound 1", "asks on a switch: 0, bound 1"] {
        assert!(found.iter().any(|f| f == want), "{want:?}: {found:#?}");
    }
}

/// The root and an unconditional child each own a mutation `saved`; the
/// child's `match saved` mounts a `Card` under three of its outcome arms.
/// Each arm's instance follows the child's own send, never the root's.
const OUTCOMES: &str = r##"shape Got {
  phase: string
}
component App {
  mutation saved as shape Got
  action saveRoot { send saved = receive("root") }
  view {
    column {
      button(press=saveRoot, testId="save-root") { text("root") }
      Editor()
    }
  }
}
component Editor {
  mutation saved as shape Got
  action save { send saved = receive("child") }
  view {
    column {
      button(press=save, testId="save-child") { text("child") }
      match saved {
        case Idle { Card(id="idle") }
        case Pending { Card(id="pending") }
        case Ok(_) { Card(id="ok") }
        case Failed(_) { text("failed", testId="failed") }
      }
    }
  }
}
component Card(id: string) {
  resource got = receive(id) as shape Got
  view {
    text(`${id}:${got.phase}`, testId=id)
  }
}
"##;

fn press(r: &mut exact_runner::Runner<Receiver>, id: &str) {
    let key = r.kernel().find_first_by_test_id(id).unwrap();
    let view = r.kernel().node_by_key(key).unwrap().id;
    r.dispatch(view, exact_runner::Event::Press).unwrap();
}

/// Every failure the child's sends show, in order. What a step asks and
/// what is in flight once it lets a request go, by URL tail, sorted.
fn outcomes(plan: Plan) -> Vec<String> {
    let mut found = Vec::new();
    let mut expect = |what: &str, got: String, want: &str| {
        if got != want {
            found.push(format!("{what}: {got}, want {want}"));
        }
    };
    let receiver = Receiver::default();
    let in_flight = receiver.in_flight.clone();
    let live = || sorted(in_flight.borrow().clone());
    let mut r = boot(plan, receiver);
    let at = |t: &[(String, u64)], u: &str| t.iter().find(|t| t.0 == u).map_or(u64::MAX, |t| t.1);
    expect("boot asks", names_of(asked(&mut r)), "idle");
    // The root's send leaves the child's arms as they are.
    press(&mut r, "save-root");
    let root = asked(&mut r);
    expect("the root's send asks", names_of(root.clone()), "root");
    let _ = r.fulfill(at(&root, "root"), reply("r1"));
    expect("the root's reply asks", names_of(asked(&mut r)), "");
    let idle = format!("{:?}", shown(&r, "idle"));
    expect("idle still shown", idle, "Some(\"idle:\")");
    // The child's send: Pending, then Ok, then Pending and Failed.
    press(&mut r, "save-child");
    let child = asked(&mut r);
    expect(
        "the child's send asks",
        names_of(child.clone()),
        "child,pending",
    );
    expect("and lets idle go", live(), "child,pending");
    let _ = r.fulfill(at(&child, "child"), reply("c1"));
    expect("the child's reply asks", names_of(asked(&mut r)), "ok");
    expect("and lets pending go", live(), "ok");
    press(&mut r, "save-child");
    let again = asked(&mut r);
    expect(
        "a second send asks",
        names_of(again.clone()),
        "child,pending",
    );
    expect("and lets ok go", live(), "child,pending");
    let failed = exact_runner::Outcome::Failed {
        kind: exact_runner::FailureKind::Network,
        message: "offline".into(),
    };
    let _ = r.fulfill(at(&again, "child"), failed);
    expect("a failed send asks", names_of(asked(&mut r)), "");
    expect("and lets pending go", live(), "");
    let shown_failed = format!("{:?}", shown(&r, "failed"));
    expect("failed shown", shown_failed, "Some(\"failed\")");
    found
}

fn sorted(mut names: Vec<String>) -> String {
    names.sort();
    names.join(",")
}

fn names_of(t: Vec<(String, u64)>) -> String {
    sorted(t.into_iter().map(|t| t.0).collect())
}

/// Seed: the child's outcome arms read the root's mutation, what lifting
/// with the subject renamed and its outcome name left made the plan read.
fn read_the_root(mut plan: Plan) -> Plan {
    use exact_plan::Opcode::{FailedMutation, FailureMutation, PendingMutation};
    let index = |name: &str| {
        let found = plan.mutations.iter().position(|m| plan.str(m.name) == name);
        found.unwrap_or_else(|| panic!("the seed's anchor: mutation {name}")) as u32
    };
    let lifted = plan.mutations.iter().map(|m| plan.str(m.name));
    let lifted = lifted
        .filter(|n| n.starts_with("saved#"))
        .collect::<Vec<_>>();
    assert_eq!(lifted.len(), 1, "the seed's anchor: the child's mutation");
    let (root, child) = (index("saved"), index(&lifted[0].to_owned()));
    let mut bodies = Vec::new();
    plan.each_code(&mut |body| bodies.push((body.offset as usize, body.len as usize)));
    bodies.sort();
    bodies.dedup();
    let mut moved = 0;
    for (start, len) in bodies {
        let body = plan.code[start..start + len].to_vec();
        for i in exact_runner::vm::instructions(&body) {
            let i = i.unwrap();
            let reads = matches!(i.op, PendingMutation | FailedMutation | FailureMutation);
            if reads && i.args[0] == u64::from(child) {
                let at = start + i.pc + 1;
                plan.code.to_mut()[at..at + 4].copy_from_slice(&root.to_le_bytes());
                moved += 1;
            }
        }
    }
    assert!(
        moved > 0,
        "the seed's anchor: a read of the child's mutation"
    );
    plan
}

#[test]
fn a_childs_outcome_arms_gate_on_its_own_mutation_and_refuse_the_roots() {
    let plan = compiled(OUTCOMES);
    let gates: Vec<u32> = plan.resources.iter().map(|r| r.gate.len).collect();
    assert_eq!(gates, [2, 2, 2], "a gate and a mount entry for each arm's");
    let found = outcomes(plan);
    assert!(found.is_empty(), "{found:#?}");
    let seeded = outcomes(read_the_root(compiled(OUTCOMES)));
    let want = "the root's send asks: pending,root";
    assert!(seeded.iter().any(|f| f.starts_with(want)), "{seeded:#?}");
}

/// A wildcard arm, and an `if` inside an arm, each owning an instance.
const NESTED: &str = r##"shape Got {
  phase: string
}
enum Mode {
  A
  B
  C
}
component App {
  state m: Mode = Mode.A
  state on = true
  action toA { m = Mode.A }
  action toB { m = Mode.B }
  action toC { m = Mode.C }
  action flip { on = not on }
  view {
    column {
      match m {
        case A {
          if on { Card(id="a") }
        }
        case _ { Card(id="w") }
      }
    }
  }
}
component Card(id: string) {
  resource got = receive(id) as shape Got
  view {
    text(`${id}:${got.phase}`, testId=id)
  }
}
"##;

/// Every failure the switches show, in order: what each asks, and what is
/// in flight once it lets a request go.
fn nested(plan: Plan) -> Vec<String> {
    let mut found = Vec::new();
    let mut expect = |what: &str, got: String, want: &str| {
        if got != want {
            found.push(format!("{what}: {got}, want {want}"));
        }
    };
    let receiver = Receiver::default();
    let in_flight = receiver.in_flight.clone();
    let live = || sorted(in_flight.borrow().clone());
    let mut r = boot(plan, receiver);
    let mut step = |action: &str| {
        r.act(action, Vec::new()).unwrap();
        asked(&mut r)
    };
    expect("boot asks", names_of(step("toA")), "a");
    expect("hiding the inner `if` asks", names_of(step("flip")), "");
    expect("and lets a go", live(), "");
    expect("showing it asks", names_of(step("flip")), "a");
    expect("the wildcard arm asks", names_of(step("toB")), "w");
    expect("and lets a go", live(), "w");
    let w = step("toA");
    expect("back to A asks", names_of(w), "a");
    let w = step("toB");
    expect("the wildcard arm again", names_of(w.clone()), "w");
    let ticket = w.first().map_or(u64::MAX, |t| t.1);
    expect("the same wildcard arm asks", names_of(step("toC")), "");
    let kept = r.holds(ticket).to_string();
    expect("and keeps w's request", kept, "true");
    found
}

#[test]
fn a_wildcard_arm_and_an_if_inside_an_arm_own_their_instances() {
    let found = nested(compiled(NESTED));
    assert!(found.is_empty(), "{found:#?}");
    // Seed: the wildcard arm's instance gated on the first arm's `if`.
    let seeded = nested(gated_on_the_first(compiled(NESTED)));
    let want = "boot asks: a,w, want a";
    assert!(seeded.iter().any(|f| f == want), "{seeded:#?}");
}
