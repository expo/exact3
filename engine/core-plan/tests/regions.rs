use exact_core_link::{admit, boot};
use exact_plan::{ActionsId, Plan};
const EACH: &str = include_str!("fixtures/each.contract");
const WHEN: &str = include_str!("fixtures/when.contract");

fn visible(s: &exact_core_plan::Session) -> Vec<String> {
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
    let mut s = boot(&p, 1, Default::default(), exact_core_plan::StyleColumn::Web).unwrap();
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
        visible(
            &boot(
                &cold,
                2,
                Default::default(),
                exact_core_plan::StyleColumn::Web
            )
            .unwrap()
        )
    );
    s.action(ActionsId(1), &[]).unwrap();
    let repeated = s.reader().child_order(next.node_at(0).unwrap().id);
    assert_eq!(visible(&s), ["a", "a"]);
    assert_eq!(repeated.get(0), order.get(0));
    assert_ne!(repeated.get(0), repeated.get(1));
}
#[test]
fn scroll_contains_the_retained_keyed_rows() {
    let p = compile(&EACH.replace("    view\n", "    scroll height=100\n"));
    let mut s = boot(&p, 1, Default::default(), exact_core_plan::StyleColumn::Web).unwrap();
    let root = s.reader().node_at(0).unwrap().id;
    let first = s.reader().child_order(root).get(0);
    s.action(ActionsId(0), &[]).unwrap();
    assert_eq!(visible(&s), ["c", "a", "new"]);
    assert_eq!(s.reader().child_order(root).get(1), first);
}

#[test]
fn eager_keyed_width_requires_a_positive_minimum_on_the_row_itself() {
    let source = r#"component App:
  state wide = true
  view:
    row:
      list listStyle="none" height=40:
        for i in range(3) key=i:
          view min-width=120 height=24
"#;
    let missing = |source: &str| {
        let plan = contract::compile(source).unwrap();
        admit(&Plan::decode(&plan.encode()).unwrap())
            .unwrap()
            .missing
    };
    let minimum = "min-width=120";
    let reject = |candidate: &str| {
        let gaps = missing(candidate);
        assert_eq!(
            gaps.get("list.eager-cross-size"),
            Some(&1),
            "{candidate}: {gaps:?}"
        );
    };
    for replacement in [
        "",
        "min-width=0",
        "min-width=0.01",
        "width=120 max-width=0",
        "min-width=(wide ? 120 : 0)",
        r#"min-width=120 display="none""#,
        r#"min-width=120 position="absolute""#,
        "min-width=120 margin-left=-120",
    ] {
        reject(&source.replace(minimum, replacement));
    }
    reject(&source.replace("height=40", r#"height=40 display="flex""#));
    for replacement in [
        "view:\n            view min-width=120 height=24",
        "view min-width=120 height=24\n          view height=24",
        "view min-width=120 height=24\n        view height=24",
        "view min-width=120 height=24\n          if wide:\n            view height=24",
    ] {
        reject(&source.replace("view min-width=120 height=24", replacement));
    }
    for width in ["120", r#""0.015625px""#, "(wide ? 120 : 80)"] {
        let gaps = missing(&source.replace(minimum, &format!("min-width={width}")));
        assert!(gaps.is_empty(), "{width}: {gaps:?}");
    }
}

#[test]
fn virtualized_list_distinguishes_a_sibling_of_the_loop_from_a_second_row_root() {
    let mut window = compile(
        r#"component App:
  view:
    list virtualized=true height=40 width=120:
      for i in range(3) key=i:
        view height=24:
          view height=12
"#,
    );
    // Move the inner view in the wire plan. The compiler rejects both source forms.
    let port = window.regions.iter().next().unwrap().parent;
    window.nodes.to_mut().last_mut().unwrap().parent = None;
    assert!(admit(&window)
        .unwrap()
        .missing
        .contains_key("list.row-root"));
    let child = window.nodes.to_mut().last_mut().unwrap();
    child.parent = port;
    child.arm = None;
    assert!(admit(&window)
        .unwrap()
        .missing
        .contains_key("list.window-content"));
}

#[test]
fn eager_keyed_width_excludes_component_siblings() {
    // The compiler inlines direct list children. Exercise a wire plan with separate uses.
    let source = r#"component App:
  view:
    row:
      view height=40:
        for i in range(3) key=i:
          view min-width=120 height=24
          Extra(n=i)
          Extra(n=i)

component Extra(n: number):
  view:
    text `item ${n}`
"#;
    let mut plan = contract::compile(source).unwrap();
    assert_eq!(plan.component_uses.len(), 2);
    let parent = plan
        .regions
        .iter()
        .find(|r| r.kind == exact_plan::RegionKind::Each)
        .unwrap()
        .parent
        .unwrap();
    plan.nodes.to_mut()[parent.0 as usize].node_type = exact_schema::NodeType::List as u8;
    let plan = Plan::decode(&plan.encode()).unwrap();
    assert_eq!(
        admit(&plan).unwrap().missing.get("list.eager-cross-size"),
        Some(&1)
    );
}

#[test]
fn when_publishes_just_the_selected_arm() {
    let p = compile(WHEN);
    let mut s = boot(&p, 1, Default::default(), exact_core_plan::StyleColumn::Web).unwrap();
    assert_eq!(visible(&s), ["hidden"]);
    s.action(ActionsId(0), &[]).unwrap();
    assert_eq!(visible(&s), ["shown"]);
    let cold = compile(&WHEN.replace("state visible = false", "state visible = true"));
    assert_eq!(
        visible(&s),
        visible(
            &boot(
                &cold,
                2,
                Default::default(),
                exact_core_plan::StyleColumn::Web
            )
            .unwrap()
        )
    );
}

#[test]
fn nested_keyed_arms_share_the_parent_in_document_order() {
    let source = include_str!("fixtures/nested.contract");
    let p = compile(source);
    let mut s = boot(&p, 1, Default::default(), exact_core_plan::StyleColumn::Web).unwrap();
    assert_eq!(
        visible(&s),
        ["start", "a", "a", "detail", "b", "b", "detail", "shown", "end"]
    );
    let old = s.reader();
    let parent = old.node_at(0).unwrap().id;
    let before = old.child_order(parent);
    s.action(ActionsId(0), &[]).unwrap();
    let after = s.reader().child_order(parent);
    assert_eq!(
        visible(&s),
        ["start", "b", "b", "detail", "a", "a", "detail", "shown", "end"]
    );
    for (new, old) in [
        (0, 0),
        (1, 4),
        (2, 5),
        (3, 6),
        (4, 1),
        (5, 2),
        (6, 3),
        (7, 7),
        (8, 8),
    ] {
        assert_eq!(after.get(new), before.get(old));
    }
    s.action(ActionsId(1), &[]).unwrap();
    assert_eq!(visible(&s), ["start", "b", "a", "end"]);
    let cold = compile(
        &source
            .replace("[\"a\", \"b\"]", "[\"b\", \"a\"]")
            .replace("visible = true", "visible = false"),
    );
    assert_eq!(
        visible(&s),
        visible(
            &boot(
                &cold,
                2,
                Default::default(),
                exact_core_plan::StyleColumn::Web
            )
            .unwrap()
        )
    );
}

#[test]
fn an_at_read_derive_uses_its_own_row_frame_after_reorder() {
    use exact_plan::{Code, DerivesRow, Opcode, TypeKind, TypesId};
    let mut p = compile(EACH);
    let row = p.nodes.iter().find(|n| n.arm.is_some()).unwrap();
    let binding = row
        .bindings
        .iter()
        .find(|b| p.code(p.binding(*b).expr)[0] == Opcode::LoadItem as u8)
        .unwrap();
    let expr = p.binding(binding).expr;
    let ty = TypesId(
        p.types
            .iter()
            .position(|r| r.kind == TypeKind::String)
            .unwrap() as u32,
    );
    p.derives.push(DerivesRow {
        name: p.slots[0].name,
        ty,
        body: expr,
        owner: row.arm,
        unsettled: true,
    });
    let read = Code {
        offset: p.code.len() as u32,
        len: 6,
    };
    p.code
        .to_mut()
        .extend([Opcode::LoadDerive as u8, 0, 0, 0, 0, Opcode::Return as u8]);
    p.bindings.to_mut()[binding.0 as usize].expr = read;
    let p = Plan::decode(&p.encode()).unwrap();
    let mut s = boot(&p, 1, Default::default(), exact_core_plan::StyleColumn::Web).unwrap();
    assert_eq!(visible(&s), ["a", "b", "c"]);
    assert!(s.derive(exact_plan::DerivesId(0)).is_none());
    s.action(ActionsId(0), &[]).unwrap();
    assert_eq!(visible(&s), ["c", "a", "new"]);
    // A computed reader can invoke the same row twice in one expression.
    let mut computed = p.clone();
    let mut wire = vec![Opcode::LoadDerive as u8, 0, 0, 0, 0];
    wire.extend_from_within(..);
    wire.extend([Opcode::Concat as u8, Opcode::Return as u8]);
    computed.bindings.to_mut()[binding.0 as usize].expr = Code {
        offset: computed.code.len() as u32,
        len: wire.len() as u32,
    };
    computed.code.to_mut().extend(wire);
    let mut s = boot(
        &computed,
        2,
        Default::default(),
        exact_core_plan::StyleColumn::Web,
    )
    .unwrap();
    assert_eq!(visible(&s), ["aa", "bb", "cc"]);
    s.action(ActionsId(0), &[]).unwrap();
    assert_eq!(visible(&s), ["cc", "aa", "newnew"]);
    let mut bad = p.clone();
    bad.derives[0].owner = None;
    assert!(!admit(&bad).unwrap().missing.is_empty());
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
    let mut s = boot(&p, 1, Default::default(), exact_core_plan::StyleColumn::Web).unwrap();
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
    let refused = boot(
        &cold,
        2,
        Default::default(),
        exact_core_plan::StyleColumn::Web,
    )
    .err()
    .unwrap();
    assert!(refused.contains("ValueTooLarge"), "{refused}");
}

#[test]
fn a_nested_row_reads_a_derive_at_its_declared_depth() {
    use exact_plan::{Code, DerivesRow, Opcode, TypeKind, TypesId};
    let p = compile(
        r#"component App
  state rows = ["a", "b"]
  view
    view
      for outer in rows key=outer
        text outer
        for inner in ["x"] key=inner
          text inner
"#,
    );
    let mut p = p.clone();
    let mut rows = p
        .nodes
        .iter()
        .filter(|n| n.arm.is_some())
        .map(|n| {
            let binding = n
                .bindings
                .iter()
                .find(|id| p.code(p.binding(*id).expr)[0] == Opcode::LoadItem as u8)
                .unwrap();
            (n.arm.unwrap(), binding)
        })
        .collect::<Vec<_>>();
    rows.sort_by_key(|(arm, _)| arm.0);
    let [(outer, original), (inner, target)] = rows[..] else {
        panic!("two authored bindings")
    };
    let ty = TypesId(
        p.types
            .iter()
            .position(|t| t.kind == TypeKind::String)
            .unwrap() as u32,
    );
    p.derives.push(DerivesRow {
        name: p.slots[0].name,
        ty,
        body: p.binding(original).expr,
        owner: Some(outer),
        unsettled: true,
    });
    p.bindings.to_mut()[target.0 as usize].expr = Code {
        offset: p.code.len() as u32,
        len: 6,
    };
    p.code
        .to_mut()
        .extend([Opcode::LoadDerive as u8, 0, 0, 0, 0, Opcode::Return as u8]);
    let render = |plan: &Plan| {
        visible(
            &boot(
                plan,
                13,
                Default::default(),
                exact_core_plan::StyleColumn::Web,
            )
            .unwrap(),
        )
    };
    assert_eq!(render(&p), ["a", "a", "b", "b"]);
    p.derives[0].owner = Some(inner);
    assert_eq!(
        render(&p),
        ["a", "x", "b", "x"],
        "the inner-owner seed must change the displayed text"
    );
}

#[test]
fn regions_under_separate_containers_keep_their_order_and_parent() {
    let source = r#"component App
  state rows = ["old"]
  action change
    rows = ["next","last"]
  view
    view
      text "before"
      view testId="left"
        for x in rows key=x
          text x
      text "middle"
      view testId="right"
        for x in rows key=x
          text x
      text "after"
"#;
    let p = compile(source);
    let mut s = boot(
        &p,
        17,
        Default::default(),
        exact_core_plan::StyleColumn::Web,
    )
    .unwrap();
    let left = s.target("left").unwrap();
    let right = s.target("right").unwrap();
    let children = |s: &exact_core_plan::Session, id| {
        let reader = s.reader();
        reader
            .texts(Some(id), |i| s.role(i).is_some_and(|r| r.0))
            .unwrap()
    };
    for id in [left, right] {
        assert_eq!(children(&s, id), ["old"]);
    }
    s.action(ActionsId(0), &[]).unwrap();
    for id in [left, right] {
        assert_eq!(children(&s, id), ["next", "last"]);
    }
    let whole = children(&s, s.reader().node_at(0).unwrap().id);
    assert_eq!(
        whole,
        ["before", "next", "last", "middle", "next", "last", "after"]
    );
    let cold = compile(&source.replace("rows = [\"old\"]", "rows = [\"next\",\"last\"]"));
    let rebuilt = boot(
        &cold,
        18,
        Default::default(),
        exact_core_plan::StyleColumn::Web,
    )
    .unwrap();
    assert_eq!(
        whole,
        children(&rebuilt, rebuilt.reader().node_at(0).unwrap().id)
    );
}

#[test]
fn each_with_index_updates_incrementally_on_reorder() {
    let source = r#"component App
  state rows = ["a", "b", "c", "d"]
  action reorder
    rows = ["c", "b", "a", "d"]
  action splice
    rows = ["x", "c", "a", "d"]
  view
    view
      for item, i in rows key=item
        text `${i}:${item}` testId="row"
"#;
    let p = compile(source);
    let mut s = boot(
        &p,
        19,
        Default::default(),
        exact_core_plan::StyleColumn::Web,
    )
    .unwrap();
    let parent = s.reader().node_at(0).unwrap().id;
    let handles = |s: &exact_core_plan::Session| -> Vec<_> {
        let r = s.reader();
        let order = r.child_order(parent);
        (0..order.len()).map(|i| order.get(i).unwrap()).collect()
    };
    let before = handles(&s);
    assert_eq!(visible(&s), ["0:a", "1:b", "2:c", "3:d"]);

    s.action(ActionsId(0), &[]).unwrap();
    let after = handles(&s);
    assert_eq!(visible(&s), ["0:c", "1:b", "2:a", "3:d"]);
    // Incremental reorder preserves every surviving row's handle in its new slot.
    assert_eq!(after[0], before[2]);
    assert_eq!(after[1], before[1]);
    assert_eq!(after[2], before[0]);
    assert_eq!(after[3], before[3]);

    // Insert + remove shifting indices also preserves surviving handles and matches cold boot.
    s.action(ActionsId(1), &[]).unwrap();
    let spliced = handles(&s);
    assert_eq!(visible(&s), ["0:x", "1:c", "2:a", "3:d"]);
    assert_ne!(spliced[0], before[0]);
    assert_eq!(spliced[1], before[2]);
    assert_eq!(spliced[2], before[0]);
    assert_eq!(spliced[3], before[3]);

    let cold = compile(&source.replace(
        "state rows = [\"a\", \"b\", \"c\", \"d\"]",
        "state rows = [\"x\", \"c\", \"a\", \"d\"]",
    ));
    let rebuilt = boot(
        &cold,
        20,
        Default::default(),
        exact_core_plan::StyleColumn::Web,
    )
    .unwrap();
    assert_eq!(visible(&s), visible(&rebuilt));
}
