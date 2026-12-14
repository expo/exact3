use super::{admit, compile};

#[test]
fn eager_percentage_height_needs_an_exact_block_basis() {
    let missing = |parent: &str, child: &str| {
        let source = format!(
            r#"component App:
  state full = true
  view:
    list listStyle="none" height=48 width=120:
      view {parent}:
        view {child}
"#
        );
        admit(&compile(&source)).unwrap().missing
    };
    let fill = r#"height="100%""#;
    for (height, child) in [
        ("height=64", fill),
        ("height=64", r#"height="50%""#),
        ("height=100", r#"height="10%""#),
        ("height=100", r#"height="70%""#),
        ("height=10000", r#"height="45.67%""#),
        (
            r#"height=(full ? 40 : 80)"#,
            r#"height=(full ? "12.5%" : "150%")"#,
        ),
        ("height=64", r#"height=(full ? "100%" : "16px")"#),
        (r#"height="40.015625px""#, r#"height="100.0%""#),
        (
            "height=(full ? 64 : 32)",
            r#"height=(full ? "0%" : "100%")"#,
        ),
    ] {
        let gaps = missing(height, child);
        assert!(gaps.is_empty(), "{height} {child}: {gaps:?}");
    }
    for (parent, child) in [
        ("", fill),
        (r#"height="auto""#, r#"height="0%""#),
        (r#"height=64 display="flex""#, fill),
        (r#"height=(full ? "64px" : "auto")"#, fill),
        ("height=64.01", fill),
        (
            r#"height=(full ? "64px" : "64.015625px")"#,
            r#"height="50%""#,
        ),
        ("height=156.25", r#"height="131072.01%""#),
        ("height=33554430", r#"height="150%""#),
        ("height=64", r#"height=(full ? "100%" : "16.01px")"#),
        ("height=64 max-height=32", fill),
        (r#"height=64 box-sizing="border-box" padding-top=1"#, fill),
        (
            r#"height=64 box-sizing="border-box" border-top-style="solid""#,
            fill,
        ),
        (r#"height=64 border-bottom-style="solid""#, fill),
        ("height=64", r#"min-height="100%""#),
        ("height=64", r#"max-height="100%""#),
        ("height=64", r#"position="absolute" height="100%""#),
        ("height=64", r#"popover="auto" height="100%""#),
        ("height=64", r#"height="calc(100% - 1px)""#),
        (
            r#"height="40.015625px""#,
            r#"height=(full ? "100%" : "50%")"#,
        ),
    ] {
        let gaps = missing(parent, child);
        assert_eq!(
            gaps.get("list.row-percentage-height"),
            Some(&1),
            "{parent} {child}: {gaps:?}"
        );
    }
}

#[test]
fn eager_percentage_height_requires_block_flow_around_the_parent() {
    let source = r#"component App:
  view:
    list listStyle="none" height=48 width=120:
      view height="100%"
"#;
    assert!(admit(&compile(source)).unwrap().missing.is_empty());
    for parent in ["column height=32", "section"] {
        let wrapped = format!(
            r#"component App:
  view:
    {parent}:
      list listStyle="none" height=48 width=120:
        view height="100%"
"#
        );
        let gaps = admit(&compile(&wrapped)).unwrap().missing;
        assert_eq!(
            gaps.get("list.row-percentage-height"),
            Some(&1),
            "{parent}: {gaps:?}"
        );
    }
    let nested = source.replace("view height", r#"list listStyle="none" height"#);
    let gaps = admit(&compile(&nested)).unwrap().missing;
    assert_eq!(gaps.get("list.row-percentage-height"), Some(&1), "{gaps:?}");
}

#[test]
fn eager_percentage_height_requires_unthemed_values() {
    let plan = compile(
        r#"component App:
  view:
    list listStyle="none" height=48 width=120:
      view display="block" height="40.015625px":
        view position="relative" height="100%"
"#,
    );
    assert!(admit(&plan).unwrap().missing.is_empty());
    let mut links = exact_core_link::dynamic(exact_core_plan::StyleColumn::Web);
    links.theme = Some(exact_core_plan::FULL_THEME);
    for (name, replacement) in [
        ("100%", "50%"),
        ("40.015625px", "50%"),
        ("block", "flex"),
        ("relative", "absolute"),
    ] {
        let mut builder = exact_plan::builder::PlanBuilder::from_plan(plan.clone());
        builder.theme_token(name, "", replacement, 1, &[]);
        let shadowed = builder.finish().unwrap();
        let gaps = links.admit(&shadowed).unwrap().missing;
        assert_eq!(
            gaps.get("list.row-percentage-height"),
            Some(&1),
            "{name}: {gaps:?}"
        );
    }
}

#[test]
fn eager_percentage_height_checks_implied_and_themed_limits() {
    use exact_kernel_style::StyleId;
    use exact_plan::{BindingKind, Plan};
    let mut links = exact_core_link::dynamic(exact_core_plan::StyleColumn::Web);
    links.theme = Some(exact_core_plan::FULL_THEME);
    for (limit, key, height) in [
        ("max-height", StyleId::MaxHeight, "100%"),
        ("min-height", StyleId::MinHeight, "0%"),
    ] {
        let source = format!(
            r#"component App:
  view:
    list listStyle="none" height=48 width=120:
      view height="40.015625px":
        view height="{height}" {limit}="40px"
"#
        );
        let plan = compile(&source);
        assert!(links.admit(&plan).unwrap().missing.is_empty());
        let mut builder = exact_plan::builder::PlanBuilder::from_plan(plan);
        builder.theme_token("40px", "", "50%", 1, &[]);
        let themed = builder.finish().unwrap();
        let mut implied = compile(&source.replace("40px", "50%"));
        let index = implied
            .bindings
            .iter()
            .position(|b| b.kind == BindingKind::Style && b.id == key as u16)
            .unwrap();
        implied.bindings.to_mut()[index].written = false;
        let mut duplicate = implied.clone();
        duplicate.bindings.to_mut()[index].id = StyleId::Height as u16;
        for (case, p) in [
            ("duplicate", duplicate),
            ("implied", implied),
            ("themed", themed),
        ] {
            let wire = Plan::decode(&p.encode()).unwrap();
            let gaps = links.admit(&wire).unwrap().missing;
            assert_eq!(
                gaps.get("list.row-percentage-height"),
                Some(&1),
                "{case} {limit}: {gaps:?}"
            );
        }
    }
}

#[test]
fn eager_percentage_height_needs_a_known_layout_parent_in_a_slot() {
    let plan = contract::compile_at_tier(
        r#"component App:
  view:
    view:
      Wrapper():
        list listStyle="none" height=64 width=120:
          view height="100%"
      Wrapper():
        view height=16
component Wrapper:
  slot
  view:
    column height=32:
      children
"#,
        contract::ComponentTier::Frames,
    )
    .unwrap();
    let wire = exact_plan::Plan::decode(&plan.encode()).unwrap();
    assert!(wire
        .component_use_frames
        .iter()
        .any(|f| f.slot_arm.is_some()));
    let gaps = admit(&wire).unwrap().missing;
    assert_eq!(gaps.get("list.row-percentage-height"), Some(&1), "{gaps:?}");
}

#[test]
fn eager_percentage_height_cannot_use_a_virtual_window_as_its_basis() {
    let source = r#"component App:
  view:
    list listStyle="none" width=120 height=80:
      list listStyle="none" width=120 height=48 virtualized=true estimated-item-height=24:
        for i in range(4) key=i:
          view height="100%"
"#;
    let fixed = source.replace(r#""100%""#, "24");
    let control = admit(&compile(&fixed)).unwrap().missing;
    assert!(control.is_empty(), "{control:?}");
    let standalone = source.replace(r#"list listStyle="none" width=120 height=80"#, "view");
    let gaps = admit(&compile(&standalone)).unwrap().missing;
    assert!(gaps.is_empty(), "{gaps:?}");
    let gaps = admit(&compile(source)).unwrap().missing;
    assert_eq!(gaps.get("list.row-percentage-height"), Some(&1), "{gaps:?}");
}

#[test]
fn eager_percentage_height_needs_a_basis_outside_host_placement() {
    for property in [
        r#"-exact-safe-area-ignore="container top""#,
        r#"navigationKey="1""#,
        r#"navigationSplit="placeholder""#,
    ] {
        let source = format!(
            r#"component App:
  view:
    view:
      list listStyle="none" {property} width=120 height=48:
        view height="100%"
"#
        );
        let gaps = admit(&compile(&source)).unwrap().missing;
        assert_eq!(
            gaps.get("list.row-percentage-height"),
            Some(&1),
            "{property}: {gaps:?}"
        );
    }
}

#[test]
fn eager_percentage_height_needs_valid_css_in_every_assignment() {
    for (initial, parent, child, invalid) in [
        ("64px", "basis", r#""0%""#, "1.px"),
        ("100%", "64", "basis", "1.px"),
        ("100%", "64", "basis", "100.%"),
        ("100%", "64", "basis", "100.000000000000001%"),
    ] {
        let source = format!(
            r#"component App:
  state basis = "{initial}"
  action change:
    basis = "{invalid}"
  view:
    view:
      button "Change" press=change
      list listStyle="none" height=48 width=120:
        view height={parent}:
          view height={child}
"#
        );
        let control = source.replace(invalid, "1px");
        let accepted = admit(&compile(&control)).unwrap().missing;
        assert!(accepted.is_empty(), "{control}: {accepted:?}");
        let gaps = admit(&compile(&source)).unwrap().missing;
        assert_eq!(
            gaps.get("list.row-percentage-height"),
            Some(&1),
            "{source}: {gaps:?}"
        );
    }
}

#[test]
fn eager_percentage_height_cannot_trust_a_component_prop_body() {
    use exact_kernel_style::{NodeType, StyleId};
    use exact_plan::{BindingKind, Plan};
    let mut plan = compile(
        r#"component App:
  view:
    view:
      Panel(size="50%", custom=true, wide=false)
      Panel(size="0%", custom=false, wide=true)
component Panel(size: string, custom: bool, wide: bool):
  view:
    view height=48 width=120:
      view height="40.015625px":
        view height="100%"
      text (custom ? size : (wide ? "100%" : "0%"))
"#,
    );
    // Decoded component bodies can contain a list even when the compiler inlines it.
    let port = plan
        .nodes
        .iter()
        .position(|node| node.arm.is_some() && node.parent.is_none())
        .unwrap();
    plan.nodes.to_mut()[port].node_type = NodeType::List as u8;
    let size = plan
        .derives
        .iter()
        .position(|row| plan.str(row.name).ends_with("::size"))
        .unwrap();
    assert!(plan.derives[size].unsettled);
    let height = plan
        .bindings
        .iter()
        .rposition(|b| b.kind == BindingKind::Style && b.id == StyleId::Height as u16)
        .unwrap();
    let control = Plan::decode(&plan.encode()).unwrap();
    assert!(admit(&control).unwrap().missing.is_empty());
    // The caller supplies 50% where the stored prop body promises 100%.
    plan.derives[size].body = plan.bindings.get(height).unwrap().expr;
    plan.bindings.to_mut()[height].expr = plan
        .bindings
        .iter()
        .find(|b| b.kind == BindingKind::Prop && b.id == exact_kernel_style::PropId::Text as u16)
        .unwrap()
        .expr;
    let wire = Plan::decode(&plan.encode()).unwrap();
    let gaps = admit(&wire).unwrap().missing;
    assert_eq!(gaps.get("list.row-percentage-height"), Some(&1), "{gaps:?}");
}

#[test]
fn eager_percentage_height_cannot_read_a_component_carrier_as_a_match() {
    use exact_kernel_style::{NodeType, StyleId};
    use exact_plan::{BindingKind, Opcode, Plan, RegionKind};
    let mut plan = compile(
        r#"component App:
  state full = true
  view:
    view:
      Panel(on=true)
      Panel(on=false)
component Panel(on: bool):
  view:
    view height=48 width=120:
      view height="40.015625px":
        view height=(on ? "100%" : "0%")
"#,
    );
    let arm = plan.component_defs[0].arm;
    let carrier = plan.arm(arm).region;
    let port = plan
        .nodes
        .iter()
        .position(|n| n.arm == Some(arm) && n.parent.is_none())
        .unwrap();
    plan.nodes.to_mut()[port].node_type = NodeType::List as u8;
    plan.regions[carrier.0 as usize].kind = RegionKind::Match;
    let expr = plan
        .bindings
        .iter()
        .find(|b| {
            b.kind == BindingKind::Style
                && b.id == StyleId::Height as u16
                && plan.code(b.expr)[0] == Opcode::LoadDerive as u8
        })
        .unwrap()
        .expr;
    let start = expr.offset as usize;
    plan.code.to_mut()[start..start + 5].copy_from_slice(&[Opcode::LoadSlot as u8, 0, 0, 0, 0]);
    let control = Plan::decode(&plan.encode()).unwrap();
    assert!(admit(&control).unwrap().missing.is_empty());
    super::boot(
        &control,
        1,
        Default::default(),
        exact_core_plan::StyleColumn::Web,
    )
    .unwrap();
    plan.code.to_mut()[start..start + 5].copy_from_slice(&[
        Opcode::LoadBound as u8,
        0,
        0,
        Opcode::Not as u8,
        Opcode::Not as u8,
    ]);
    let wire = Plan::decode(&plan.encode()).unwrap();
    let gaps = admit(&wire).unwrap().missing;
    let session = super::boot(
        &wire,
        1,
        Default::default(),
        exact_core_plan::StyleColumn::Web,
    );
    let error = session.err().unwrap();
    assert_eq!(
        gaps.get("list.row-percentage-height"),
        Some(&1),
        "{gaps:?}, {error}"
    );
    assert!(error.contains("list.row-percentage-height"), "{error}");
}

#[test]
fn eager_percentage_height_cannot_trust_restored_state() {
    for (parent, child, initial) in [("basis", r#""100%""#, "64px"), ("64", "basis", "100%")] {
        let mut plan = compile(&format!(
            r#"component App:
  state basis = "{initial}"
  view:
    list listStyle="none" height=48 width=120:
      view height={parent}:
        view height={child}
"#
        ));
        assert!(admit(&plan).unwrap().missing.is_empty());
        plan.slots[0].persist = true;
        let wire = exact_plan::Plan::decode(&plan.encode()).unwrap();
        let gaps = admit(&wire).unwrap().missing;
        assert_eq!(gaps.get("list.row-percentage-height"), Some(&1), "{gaps:?}");
    }
}

#[test]
fn eager_percentage_height_checks_the_guard_at_each_site() {
    const LINKS: exact_core_plan::Links = exact_core_plan::Links {
        property_mask: exact_core_link::DYNAMIC.property_mask & !exact_core_plan::COMPONENTS,
        ..exact_core_link::DYNAMIC
    };
    let links = LINKS.in_column(exact_core_plan::StyleColumn::Web);
    for (basis, height) in [
        ("(full ? 64 : 32)", r#""100%""#),
        ("64", r#"(full ? "100%" : "0%")"#),
    ] {
        let mut plan = compile(&format!(
            r#"component App:
  state full = true
  view:
    view:
      list listStyle="none" height=48 width=120:
        view height={basis}:
          view height={height}
      if true:
        text "Sibling"
"#
        ));
        assert!(admit(&plan).unwrap().missing.is_empty());
        let sibling = plan.regions[0].arms.iter().next().unwrap();
        for (owner, late) in [(Some(sibling), false), (None, true)] {
            plan.slots[0].owner = owner;
            plan.slots[0].late = late;
            let wire = exact_plan::Plan::decode(&plan.encode()).unwrap();
            let gaps = admit(&wire).unwrap().missing;
            let selected = links
                .admit_linked::<true, { LINKS.selection() }>(&wire)
                .unwrap();
            assert_eq!(selected.missing, gaps);
            assert_eq!(
                gaps.get("list.row-percentage-height"),
                Some(&1),
                "{basis} {height} {owner:?} {late}: {gaps:?}"
            );
        }
    }
}

#[test]
fn eager_percentage_height_reads_only_the_enclosing_item() {
    use exact_kernel_style::StyleId;
    use exact_plan::{BindingKind, Opcode, Plan};
    let mut plan = compile(
        r#"component App:
  view:
    list listStyle="none" height=48 width=120:
      for i in range(2) key=i:
        view height=(i > 0 ? "100%" : "16px")
"#,
    );
    assert!(admit(&plan).unwrap().missing.is_empty());
    super::boot(
        &plan,
        1,
        Default::default(),
        exact_core_plan::StyleColumn::Web,
    )
    .unwrap();
    let expr = plan
        .bindings
        .iter()
        .find(|b| {
            b.kind == BindingKind::Style
                && b.id == StyleId::Height as u16
                && plan.code(b.expr)[0] == Opcode::LoadItem as u8
        })
        .unwrap()
        .expr;
    plan.code.to_mut()[expr.offset as usize + 1] = 1;
    let wire = Plan::decode(&plan.encode()).unwrap();
    let gaps = admit(&wire).unwrap().missing;
    assert_eq!(gaps.get("list.row-percentage-height"), Some(&1), "{gaps:?}");
}
