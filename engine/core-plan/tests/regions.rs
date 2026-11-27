use exact_core_plan::{admit, boot};
use exact_plan::{ActionsId, Plan};
const EACH: &str = include_str!("fixtures/each.contract");
const WHEN: &str = include_str!("fixtures/when.contract");

fn visible(s: &exact_core_plan::Session<'_>) -> Vec<String> {
    let scene = s.reader();
    let parent = scene.node_at(0).unwrap().id;
    let order = scene.child_order(parent);
    (0..order.len())
        .map(|i| {
            scene
                .get(order.get(i).unwrap())
                .unwrap()
                .text
                .try_string()
                .unwrap()
        })
        .collect()
}
fn compile(source: &str) -> Plan {
    let p = contract::compile(source).unwrap();
    let p = Plan::decode(&p.encode()).unwrap();
    let missing = admit(&p).unwrap().missing;
    assert!(
        missing.is_empty(),
        "{missing:?}, regions {:?}, nodes {:?}, bindings {:?}",
        p.regions,
        p.nodes.iter().collect::<Vec<_>>(),
        p.bindings.iter().collect::<Vec<_>>()
    );
    p
}

#[test]
fn each_keeps_handles_and_disambiguates_repeated_keys() {
    let p = compile(EACH);
    let mut s = boot(&p, 1, Default::default()).unwrap();
    let old = s.reader();
    let order = old.child_order(old.node_at(0).unwrap().id);
    assert_eq!(visible(&s), ["a", "b", "c"]);
    s.action(ActionsId(0), &[]).unwrap();
    let next = s.reader();
    let children = next.child_order(next.node_at(0).unwrap().id);
    assert_eq!(visible(&s), ["c", "a", "new"]);
    assert_eq!(children.get(0), order.get(2));
    assert_eq!(children.get(1), order.get(0));
    let cold = compile(&EACH.replace(
        "state rows = [\"a\", \"b\", \"c\"]",
        "state rows = [\"c\", \"a\", \"new\"]",
    ));
    assert_eq!(
        visible(&s),
        visible(&boot(&cold, 2, Default::default()).unwrap())
    );
    s.action(ActionsId(1), &[]).unwrap();
    let repeated = s.reader().child_order(next.node_at(0).unwrap().id);
    assert_eq!(visible(&s), ["a", "a"]);
    assert_eq!(repeated.get(0), order.get(0));
    assert_ne!(repeated.get(0), repeated.get(1));
}
#[test]
fn when_publishes_just_the_selected_arm() {
    let p = compile(WHEN);
    let mut s = boot(&p, 1, Default::default()).unwrap();
    assert_eq!(visible(&s), ["hidden"]);
    s.action(ActionsId(0), &[]).unwrap();
    assert_eq!(visible(&s), ["shown"]);
    let cold = compile(&WHEN.replace("state visible = false", "state visible = true"));
    assert_eq!(
        visible(&s),
        visible(&boot(&cold, 2, Default::default()).unwrap())
    );
}

/// Rows share one evaluated string; the candidate's total is checked before
/// any row is materialized, at boot and in a turn, and a refused turn keeps
/// the published rows.
#[test]
fn rows_showing_one_large_string_are_bounded_together() {
    let big = "x".repeat(1 << 16);
    let source = format!(
        "component App\n  state big = \"{big}\"\n  state n = 10\n  action grow\n    n = 2000\n  view\n    view\n      for item in range(n) key=item\n        text big\n"
    );
    let p = compile(&source);
    let mut s = boot(&p, 1, Default::default()).unwrap();
    assert_eq!(visible(&s).len(), 10);
    let refused = s.action(ActionsId(0), &[]).unwrap_err();
    assert!(
        format!("{refused:?}").contains("ValueTooLarge"),
        "{refused:?}"
    );
    assert_eq!(visible(&s).len(), 10);
    assert_eq!(
        s.slot(exact_plan::SlotsId(1)),
        Some(&exact_plan::Value::Number(10.))
    );
    let cold = compile(&source.replace("state n = 10", "state n = 2000"));
    let refused = boot(&cold, 2, Default::default()).err().unwrap();
    assert!(refused.contains("ValueTooLarge"), "{refused}");
}
