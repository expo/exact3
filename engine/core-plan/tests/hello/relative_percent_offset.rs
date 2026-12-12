use super::{admit, compile, Plan};
use exact_plan::{BindingKind, BindingsId, BindingsRange, NodesId};
use exact_schema::StyleId;

const SOURCE: &str = r#"component App:
  state tall = false
  view:
    view height=(tall ? 80 : 40):
      view position="relative" top=(tall ? "50%" : "25%") height=8
"#;

#[test]
fn requires_a_definite_immediate_parent_height() {
    let missing = |source: &str| admit(&compile(source)).unwrap().missing;
    for candidate in [
        SOURCE.replace("height=(tall ? 80 : 40)", ""),
        SOURCE.replace("80 : 40", r#""auto" : "40px""#),
        SOURCE.replace("80 : 40", r#""50%" : "40px""#),
        SOURCE.replace("80 : 40", r#""80px" : "40.1px""#),
        SOURCE.replace("view height=", "view position=\"relative\" height="),
        SOURCE.replace("view height=", "view popover=\"auto\" height="),
        SOURCE.replace("view height=", "dl height="),
        SOURCE.replace("view position", "view:\n        view position"),
        SOURCE.replace("view height=", "view display=\"grid\" height="),
        SOURCE.replace(
            "view height=",
            "view display=(tall ? \"flex\" : \"block\") height=",
        ),
        SOURCE
            .replace(
                "    view height=",
                "    column:\n      view flex-basis=\"50%\" height=",
            )
            .replace("      view position", "        view position"),
        SOURCE.replace("(tall ? 80 : 40)", "(tall ? 80 : 40) + 1"),
    ] {
        let gaps = missing(&candidate);
        assert_eq!(
            gaps.get("layout.positioned-percent-block-offset"),
            Some(&1),
            "{candidate}: {gaps:?}"
        );
    }
    for height in ["80 : 40", r#""80px" : "0px""#, r#""80px" : "40.015625px""#] {
        let gaps = missing(&SOURCE.replace("80 : 40", height));
        assert!(gaps.is_empty(), "{height}: {gaps:?}");
    }
    for control in [
        SOURCE.replace("(tall ? 80 : 40)", "40"),
        SOURCE.replace(r#"position="relative""#, r#"position="static""#),
        SOURCE.replace(r#""50%" : "25%""#, "20 : 10"),
    ] {
        let admission = admit(&compile(&control)).unwrap();
        assert!(
            admission.missing.is_empty(),
            "{control}: {:?}",
            admission.missing
        );
        assert!(
            !exact_core_plan::needs_offset_bases(&admission.used),
            "{control}"
        );
    }
    let without = exact_core_plan::Links {
        property_mask: exact_core_link::DYNAMIC.property_mask & !exact_core_plan::OFFSET_BASES,
        ..exact_core_link::DYNAMIC
    };
    assert_eq!(
        without
            .admit(&compile(SOURCE))
            .unwrap()
            .missing
            .get("layout.positioned-percent-block-offset"),
        Some(&1)
    );
}

fn style(plan: &Plan, node: NodesId, property: StyleId) -> BindingsId {
    plan.node(node)
        .bindings
        .iter()
        .find(|&id| {
            let b = plan.binding(id);
            b.kind == BindingKind::Style && b.id == property as u16
        })
        .unwrap()
}

// Contract folds duplicate declarations. Supply both in wire order.
fn append(plan: &mut Plan, node: NodesId, extra: BindingsId) -> usize {
    let mut bindings: Vec<_> = plan
        .node(node)
        .bindings
        .iter()
        .map(|id| plan.binding(id))
        .collect();
    bindings.push(plan.binding(extra));
    let start = plan.bindings.len();
    plan.nodes.to_mut()[node.0 as usize].bindings = BindingsRange {
        start: start as u32,
        len: bindings.len() as u32,
    };
    plan.bindings.to_mut().extend(bindings);
    start
}

#[test]
fn requires_one_authored_nonnegative_height() {
    let refused = |p: &Plan| {
        let a = admit(&Plan::decode(&p.encode()).unwrap()).unwrap();
        assert_eq!(
            a.missing.get("layout.positioned-percent-block-offset"),
            Some(&1)
        );
    };
    let mut plan = compile(SOURCE);
    let height = style(&plan, NodesId(0), StyleId::Height);
    plan.bindings.to_mut()[height.0 as usize].written = false;
    refused(&plan);
    plan.bindings.to_mut()[height.0 as usize].written = true;
    append(&mut plan, NodesId(0), height);
    refused(&plan);

    let mut negative = compile(&SOURCE.replace("80 : 40", r#""80px" : "40px""#));
    let at = negative.strings.iter().position(|s| s == "40px").unwrap();
    negative.strings.set(at, "-1px");
    refused(&negative);
}

#[test]
fn theme_entries_cannot_supply_the_layout_keywords() {
    use exact_plan::builder::PlanBuilder;
    let links = exact_core_plan::Links {
        theme: Some(exact_core_plan::FULL_THEME),
        ..exact_core_link::dynamic(exact_core_plan::StyleColumn::Web)
    };
    let source = SOURCE.replace("view height=", r#"view display="block" height="#);
    let check = |name, value| {
        let mut builder = PlanBuilder::from_plan(compile(&source));
        builder.theme_token(name, "", value, 0, &[]);
        let a = links.admit(&builder.finish().unwrap()).unwrap();
        (
            exact_core_plan::needs_offset_bases(&a.used),
            a.missing
                .get("layout.positioned-percent-block-offset")
                .copied(),
        )
    };
    assert_eq!(
        [
            check("block", "flex"),
            check("relative", "static"),
            check("ink", "#123456")
        ],
        [(false, Some(1)), (false, None), (true, None)]
    );
}

#[test]
fn uses_the_last_position() {
    let mut plan = compile(&format!("{SOURCE}      view position=\"static\"\n"));
    let position = style(&plan, NodesId(2), StyleId::PositionType);
    let start = append(&mut plan, NodesId(1), position);
    let selected = |p: &Plan| {
        let a = admit(&Plan::decode(&p.encode()).unwrap()).unwrap();
        assert!(a.missing.is_empty(), "{:?}", a.missing);
        exact_core_plan::needs_offset_bases(&a.used)
    };
    assert!(!selected(&plan));
    plan.bindings.to_mut()[start..].rotate_right(1);
    assert!(selected(&plan));
}
