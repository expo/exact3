//! Constant SVG conditions retain the regions that own expanded child state.
use contract_syntax::{inline::Owner, Node};

fn source(body: &str) -> String {
    format!(
        "component App\n  view\n    Icon(name=\"cart\")\n\ncomponent Icon\n  props\n    name: string\n  view\n    svg width=24 height=24 viewBox=\"0 0 24 24\"\n{body}\ncomponent Dot\n  state ink = \"red\"\n  view\n    circle cx=12 cy=12 r=8 fill=ink\n"
    )
}

fn cases() -> [(&'static str, usize, usize); 8] {
    [
        ("      if true\n        Dot()\n      else\n        Dot()\n", 1, 2),
        ("      if true\n        Dot()\n", 1, 1),
        ("      if name == \"cart\"\n        Dot()\n", 1, 1),
        ("      if name == \"search\"\n        Dot()\n", 1, 1),
        ("      if name == \"cart\"\n        Dot()\n      if name == \"search\"\n        Dot()\n", 2, 2),
        ("      if true\n        if true\n          Dot()\n", 2, 1),
        ("      if false\n        circle r=1\n      else\n        Dot()\n", 1, 1),
        ("      if true\n        circle r=1\n      else\n        g\n          if false\n            Dot()\n", 2, 1),
    ]
}

#[test]
fn constant_svg_conditions_keep_state_owners_in_every_arm() {
    let mut failures = Vec::new();
    for (body, regions, slots) in cases() {
        let file = contract_syntax::parse(&source(body)).unwrap();
        for mapped in [false, true] {
            let checked =
                contract_types::check_all(&file, mapped, contract_lower::tags::style, None)
                    .unwrap();
            let analysis = contract_analyze::check(&checked).unwrap();
            match contract_lower::lower_all(
                &checked,
                &analysis,
                None,
                mapped,
                contract_lower::Profile::Web,
                None,
            ) {
                Ok((plan, _)) => {
                    assert_eq!(plan.regions.len(), regions, "{body}");
                    assert_eq!(plan.slots.len(), slots, "{body}");
                    for slot in &plan.slots {
                        let arm = slot.owner.expect("child state keeps its arm");
                        assert!((arm.0 as usize) < plan.arms.len());
                    }
                    assert_eq!(
                        checked
                            .expanded
                            .owners
                            .iter()
                            .filter(|o| matches!(o, Owner::Arm { .. }))
                            .count(),
                        slots
                    );
                }
                Err(errors) => failures.push(format!("{body}{errors:?}")),
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn removing_the_owner_region_is_refused_for_missing_child_state_region() {
    let file = contract_syntax::parse(&source(cases()[1].0)).unwrap();
    let mut checked = contract_types::check(&file, contract_lower::tags::style).unwrap();
    let analysis = contract_analyze::check(&checked).unwrap();
    let Node::Element { children, .. } = &mut checked.expanded.root.view[0] else {
        panic!("svg")
    };
    let Node::When { then, .. } = children.remove(0) else {
        panic!("condition")
    };
    *children = then;
    let error = contract_lower::lower(&checked, &analysis, None).unwrap_err();
    assert_eq!(error.id, "lower-row-slot");
    assert!(
        error
            .message
            .contains("names a region that was not lowered"),
        "{error}"
    );
}

// Each syntax kind generates its arm and records why its region may disappear.
// No wildcard: a new kind needs an explicit folding decision here.
fn arm_for(kind: &Node) -> (&'static str, usize, &'static str) {
    match kind {
        Node::Element { .. } => ("circle r=1", 0, "folded: a plain shape has no arm scope"),
        Node::Use { .. } => ("Dot()", 1, "kept: expansion lifts the component's state"),
        Node::Children { .. } => (
            "Wrap()\n  Dot()",
            1,
            "kept: slot expansion lifts its fill's state",
        ),
        Node::When { .. } => ("if true\n  Dot()", 2, "kept: a descendant arm owns state"),
        Node::Each { .. } => (
            "for x in [1] key=x\n  circle r=x",
            2,
            "kept: a list introduces an item frame",
        ),
        Node::Match { .. } => (
            "match some(1)\n  case some(x)\n    circle r=x\n  case none\n    circle r=1",
            2,
            "kept: a match introduces a binding frame",
        ),
        Node::MatchArms { .. } => (
            "match some(1)\n  case some(x)\n    circle r=x\n  case none\n    circle r=1",
            2,
            "kept: multi-arm match introduces arm frames",
        ),
        Node::Let { .. } => (
            "let r = 1\ncircle r=r",
            2,
            "kept: view let introduces a binding",
        ),
        Node::WithStyle { .. } => (
            "with style(color=\"red\")\n  circle r=1",
            2,
            "kept: with style introduces an inherited style frame",
        ),
        Node::Empty(_) | Node::Hole(_) | Node::Section { .. } | Node::Slot { .. } => {
            ("circle r=1", 0, "normalized away before lowering")
        }
    }
}

#[test]
fn syntax_node_kinds_generate_folded_and_kept_svg_arms() {
    let kinds = contract_syntax::parse("component Kinds\n  view\n    circle r=1\n    Dot()\n    children\n    if true\n      circle r=1\n    for x in [1] key=x\n      circle r=x\n    match some(1)\n      case some(x)\n        circle r=x\n      case none\n        circle r=1\n").unwrap();
    let mut accepted = 0;
    for kind in &kinds.components[0].view {
        let (arm, expected, reason) = arm_for(kind);
        for condition in ["true", "false"] {
            let body = format!(
                "      if {condition}\n{}\n",
                arm.lines()
                    .map(|line| format!("        {line}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            );
            let source =
                source(&body) + "\ncomponent Wrap\n  slot\n  view\n    g\n      children\n";
            let file = contract_syntax::parse(&source).unwrap();
            let checked = contract_types::check(&file, contract_lower::tags::style).unwrap();
            let analysis = contract_analyze::check(&checked).unwrap();
            let plan = contract_lower::lower(&checked, &analysis, None)
                .unwrap_or_else(|error| panic!("{reason}: {error}"));
            assert_eq!(
                plan.regions.len(),
                expected,
                "{reason}, condition={condition}"
            );
            accepted += 1;
        }
        eprintln!("{reason}");
    }
    assert_eq!(accepted, 12);
}

#[test]
fn a_literal_condition_in_the_root_keeps_its_child_state_region() {
    let file = contract_syntax::parse("component App\n  view\n    svg width=24 height=24 viewBox=\"0 0 24 24\"\n      if true\n        Dot()\n\ncomponent Dot\n  state ink = \"red\"\n  view\n    circle cx=12 cy=12 r=8 fill=ink\n").unwrap();
    let checked = contract_types::check(&file, contract_lower::tags::style).unwrap();
    let analysis = contract_analyze::check(&checked).unwrap();
    let plan = contract_lower::lower(&checked, &analysis, None).unwrap();
    assert_eq!(plan.regions.len(), 1);
    assert!(plan.slots[0].owner.is_some());
}
