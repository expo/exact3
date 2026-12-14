use super::*;

fn boot_components(plan: &Plan) -> Session {
    let mut links = crate::DYNAMIC;
    links.property_mask |= crate::COMPONENTS;
    if crate::tab_panels(plan) != 0 {
        links.regions = Some(crate::TAB_REGIONS);
        links.columns = Some(&crate::TAB_COLUMNS);
    }
    crate::boot_selected(plan, 1, Default::default(), "/", 0., links).unwrap()
}

#[test]
fn a_row_in_a_slot_fill_replays_only_the_changed_leaf_in_its_callers_scope() {
    let source = r#"component App:
  state label = "old"
  action change:
    label = "new"
  view:
    view:
      for name in ["caller"] key=name:
        Wrapper():
          view:
            for k in range(8) key=k:
              text (k == 2 ? `${name} ${label}` : name) testId=`label-${k}`
        Wrapper():
          view
component Wrapper:
  slot
  view:
    view:
      for word in ["wrapper"] key=word:
        children
"#;
    let plan = contract::compile_at_tier(source, contract::ComponentTier::Frames).unwrap();
    assert_eq!(plan.component_defs.len(), 1);
    let mut live = boot_components(&plan);
    let label = live.target("label-2").unwrap();
    assert_eq!(live.reader().get(label).unwrap().text, "caller old");
    let before = live.state.as_ref().unwrap().evaluations;
    live.action(ActionsId(0), &[]).unwrap();
    assert_eq!(live.reader().get(label).unwrap().text, "caller new");
    assert_eq!(live.state.as_ref().unwrap().evaluations - before, 1);
}

#[test]
fn stateless_slot_fills_keep_direct_style_updates_for_keyed_leaves() {
    let source = r##"component App:
  state shown = true
  action toggle:
    shown = !shown
  view:
    view:
      for name in ["caller"] key=name:
        Wrapper():
          view:
            for k in range(8) key=k:
              view background-color=(shown ? "#111111" : "#222222")
        Wrapper():
          view
component Wrapper:
  slot
  view:
    view:
      children
"##;
    let plan = contract::compile_at_tier(source, contract::ComponentTier::Frames).unwrap();
    assert_eq!(plan.component_defs.len(), 1);
    let mut live = boot_components(&plan);
    let field = plan
        .bindings
        .iter()
        .find(|b| b.kind == exact_plan::BindingKind::Style)
        .unwrap()
        .id;
    let choices = |s: &Session| {
        let scene = s.reader();
        (0..scene.len())
            .filter_map(|i| scene.node_at(i)?.properties.style_choice(field))
            .collect::<Vec<_>>()
    };
    let original = choices(&live);
    assert_eq!(original.len(), 8);
    let before = live.state.as_ref().unwrap().evaluations;
    live.action(ActionsId(0), &[]).unwrap();
    let changed = choices(&live);
    assert_eq!(changed.len(), 8);
    assert!(changed.iter().zip(&original).all(|(a, b)| a != b));
    assert_eq!(live.state.as_ref().unwrap().evaluations, before);
}

#[test]
fn a_local_write_in_an_independent_component_row_renders_only_its_leaf() {
    let source = r#"component App:
  state extra = false
  view:
    column:
      for group in ["one"] key=group:
        Panel()
        if extra:
          Panel()
component Panel:
  view:
    view:
      for i in range(8) key=i:
        Leaf(id=`leaf-${i}`)
component Leaf(id: string):
  state clicks = 0
  action bump:
    clicks = clicks + 1
  view:
    button testId=id press=bump:
      text `${clicks}`
"#;
    let tabbed = source
        .replace(
            "    column:",
            r#"    column navigationKey="none" navigationBack="back" position="relative":"#,
        )
        .replace(
            "component Panel:",
            r#"        column position="static" role="tabpanel" id="panel" height=0:
          view height=0
component Panel:
  state word = "leaf"
  derive prefix = `${word}-`"#,
        )
        .replace("`leaf-${i}`", "`${prefix}${i}`");
    let captured = |s: &str| {
        s.replace("Panel()", r#"Panel(kind="leaf")"#)
            .replace(
                "component Panel:",
                "component Panel(kind: string):\n  state local = true",
            )
            .replace("`leaf-${i}`", "`${kind}-${i}`")
            .replace("`${word}-`", "`${kind}-`")
    };
    let framed = captured(source);
    let framed_tabs = captured(&tabbed);
    let wrapped = |s: &str| {
        s.replace(r#"Panel(kind="leaf")"#, "Outer()")
            .replacen("Outer()", "Outer():\n          view height=1", 1)
            .replace(
                "component Panel(kind: string):",
                r#"component Outer:
  slot
  view:
    column:
      children
      Panel(kind="leaf")
      if false:
        Panel(kind="other")
component Panel(kind: string):"#,
            )
    };
    let nested = wrapped(&framed);
    let nested_tabs = wrapped(&framed_tabs);
    for (source, panels, props) in [
        (source, 0, 0),
        (tabbed.as_str(), 1, 0),
        (framed.as_str(), 0, 1),
        (framed_tabs.as_str(), 1, 1),
        (nested.as_str(), 0, 1),
        (nested_tabs.as_str(), 1, 1),
    ] {
        // A second child prevents the inner region from owning the whole row.
        let seed = source.replace("      for i in", "      view height=0\n      for i in");
        for (source, independent) in [(source, true), (seed.as_str(), false)] {
            for size in [8, 64] {
                let contract = source.replace("range(8)", &format!("range({size})"));
                let plan =
                    contract::compile_at_tier(&contract, contract::ComponentTier::Frames).unwrap();
                assert_eq!(crate::tab_panels(&plan), panels);
                let panel = plan
                    .component_uses
                    .iter()
                    .find(|u| plan.str(plan.component_def(u.def).name) == "Panel")
                    .unwrap()
                    .def;
                if source.contains("component Outer:") {
                    assert!(plan
                        .component_use_frames
                        .iter()
                        .any(|f| f.slot_arm.is_some()));
                }
                assert_eq!(plan.component_def(panel).props.len, props);
                if props > 0 {
                    assert!(plan.def_frame(panel).is_some());
                }
                let mut live = boot_components(&plan);
                let leaf = live.target("leaf-2").unwrap();
                let other = live.target(&format!("leaf-{}", size - 1)).unwrap();
                let label = live.reader().child_order(leaf).get(0).unwrap();
                let unchanged = live.reader().child_order(other).get(0).unwrap();
                let before = live.state.as_ref().unwrap().evaluations;
                live.dispatch(leaf, EventKind::Press, None).unwrap();
                assert_eq!(live.reader().get(label).unwrap().text, "1");
                assert_eq!(live.reader().get(unchanged).unwrap().text, "0");
                let rendered = live.state.as_ref().unwrap().evaluations - before;
                assert_eq!(
                    rendered == 2,
                    independent,
                    "{size} leaves, {panels} panels, {rendered} nodes rendered"
                );
            }
        }
    }
}

#[test]
fn a_dormant_fill_allocates_no_frames_in_a_sibling_loop() {
    let source = r#"component App:
  state count = 1
  state show = false
  action grow:
    count = 64
  action reveal:
    show = true
  view:
    column:
      for i in range(count) key=i:
        text `row-${i}` testId=`row-${i}`
      if show:
        for word in ["caller"] key=word:
          if word.length > 0:
            Wrapper():
              text word testId="fill"
            Wrapper()
component Wrapper:
  slot
  view:
    view:
      children
"#;
    let work = |source: &str, reveal| {
        let plan = contract::compile_at_tier(source, contract::ComponentTier::Frames).unwrap();
        assert_eq!(plan.component_uses.len(), 2);
        assert_eq!(crate::tab_panels(&plan) != 0, source.contains("tabpanel"));
        assert_eq!(
            plan.component_use_frames
                .iter()
                .any(|f| f.slot_arm.is_some()),
            reveal
        );
        let mut live = boot_components(&plan);
        let n = super::work_tests::allocations(|| {
            live.action(ActionsId(0), &[]).unwrap();
        });
        assert!(live.target("row-63").is_some());
        assert!(live.target("fill").is_none());
        if reveal {
            live.action(ActionsId(1), &[]).unwrap();
            let fill = live.target("fill").unwrap();
            assert_eq!(live.reader().get(fill).unwrap().text, "caller");
        }
        n
    };
    let tabbed = source
        .replace(
            "    column:",
            r#"    column navigationKey="none" navigationBack="back" position="relative":"#,
        )
        .replace(
            "      if show:",
            "      column position=\"static\" role=\"tabpanel\" id=\"panel\" height=0:\n        view height=0\n      if show:",
        );
    for source in [source, tabbed.as_str()] {
        let bare = source.replace(
            "Wrapper():\n              text word testId=\"fill\"",
            "Wrapper()",
        );
        assert_eq!(work(source, true), work(&bare, false));
    }
}
