use super::{admit, compile, Plan};

#[test]
fn bound_block_display_requires_a_supported_layout_in_every_branch() {
    let source = r#"component App:
  state hidden = false
  state mode = "none"
  action setMode(value: string):
    mode = value
  view:
    view display=(hidden ? "none" : "block"):
      view height=12
      view height=16
"#;
    let refused = |plan: &Plan, mut links: exact_core_plan::Links, case: &str| {
        for flags in [0, exact_core_plan::CONTROLS] {
            links.property_mask |= flags;
            let missing = links.admit(plan).unwrap().missing;
            assert_eq!(
                missing.get("style-binding.computed"),
                Some(&1),
                "{flags} {case}: {missing:?}"
            );
        }
    };
    for candidate in [
        source.replace(r#"(hidden ? "none" : "block")"#, "mode"),
        source.replace(r#"? "none""#, "? mode"),
        source.replace(r#"? "none""#, r#"? "grid""#),
        source.replace(r#"? "none""#, r#"? "unset""#),
        source.replace(r#"? "none""#, r#"? "flex""#),
        source.replace("view display", "view flex-basis=12 display"),
        source.replace("height=12", "height=12 flex-basis=12"),
        source.replace("height=12", r#"width="max-content""#),
        source.replace("view display", r#"view width="fit-content" display"#),
        source.replace("height=12", r#"min-width="50%""#),
        source.replace("height=12", r#"max-height="25%""#),
        source.replace("view display", "main display"),
        source.replace(
            "view height=12",
            r#"list listStyle="none" width=100 margin-top=8"#,
        ),
        source.replace("view height=12", "if hidden:\n        view height=12"),
        source.replace("height=12", r#"position="absolute" align-self="center""#),
    ] {
        refused(&compile(&candidate), exact_core_link::DYNAMIC, &candidate);
    }
    let plan = compile(source);
    assert_eq!(admit(&plan).unwrap().missing, Default::default());
    assert_eq!(exact_core_plan::solvers::<0>(&plan), (false, false));
    let links = exact_core_link::emit(&plan).unwrap();
    assert!(links.contains("driver_block_without_inline"));
    assert!(links.contains("Display::Block"));
    assert!(links.contains("Display::None"));
    const NO_BLOCK: exact_core_plan::StyleUnit = exact_core_plan::StyleUnit {
        block: None,
        ..*exact_core_link::DYNAMIC.styles.unwrap()
    };
    let mut stripped = exact_core_link::DYNAMIC;
    stripped.styles = Some(&NO_BLOCK);
    refused(&plan, stripped, "missing block link");
    for word in ["block", "none"] {
        let mut themed = exact_plan::builder::PlanBuilder::from_plan(plan.clone());
        themed.theme_token(word, "", "flex", 1, &[]);
        refused(&themed.finish().unwrap(), exact_core_link::DYNAMIC, word);
        let mut colour = exact_plan::builder::PlanBuilder::from_plan(plan.clone());
        colour.theme_entry(word, "", "#123456");
        refused(&colour.finish().unwrap(), exact_core_link::DYNAMIC, word);
    }
    let fixed = compile(
        r#"component App:
  state mode = "block"
  view:
    view display=mode
"#,
    );
    let mut unused = exact_plan::builder::PlanBuilder::from_plan(fixed);
    unused.theme_entry("none", "", "#123456");
    assert!(admit(&unused.finish().unwrap()).unwrap().missing.is_empty());
}

#[test]
fn bound_block_display_accepts_explicit_static_flow() {
    let source = r#"component App:
  state hidden = false
  view:
    view display=(hidden ? "none" : "block"):
      view height=12
      text "Panel" height=16
"#;
    for site in ["display=", "height=12", "height=16"] {
        let placed =
            |position| compile(&source.replace(site, &format!("position={position} {site}")));
        let plan = placed(r#""static""#);
        let missing = admit(&plan).unwrap().missing;
        assert!(missing.is_empty(), "{site}: {missing:?}");
        exact_core_link::emit(&plan).unwrap();

        let mut builder = exact_plan::builder::PlanBuilder::from_plan(plan);
        builder.theme_token("static", "", "absolute", 1, &[]);
        for invalid in [
            builder.finish().unwrap(),
            placed(r#""absolute""#),
            placed(r#"(hidden ? "absolute" : "static")"#),
        ] {
            let missing = admit(&invalid).unwrap().missing;
            assert!(
                missing.contains_key("style-binding.computed"),
                "{site}: {missing:?}"
            );
        }
    }
}

#[test]
fn bound_block_display_checks_slot_and_option_alternatives() {
    for fixture in [
        include_str!("../fixtures/display-toggle.contract"),
        include_str!("../fixtures/optional-display.contract"),
    ] {
        let plan = compile(&fixture.replace("flex", "block"));
        let missing = admit(&plan).unwrap().missing;
        assert!(missing.is_empty(), "{missing:?}");
        assert!(exact_core_link::emit(&plan)
            .unwrap()
            .contains("unsupported_blocks"));
    }
    let mut plan =
        compile("component App:\n  state mode = \"block\"\n  view:\n    view display=mode\n");
    plan.slots[0].persist = true;
    let missing = admit(&plan).unwrap().missing;
    assert_eq!(missing.get("style-binding.computed"), Some(&1));
}

#[test]
fn bound_block_display_refuses_a_caller_supplied_alternative() {
    use exact_kernel_style::StyleId;
    use exact_plan::BindingKind;
    let mut plan = compile(
        r#"component App:
  view:
    column:
      Panel(mode="grid", custom=true, wide=false)
      Panel(mode="none", custom=false, wide=true)
component Panel(mode: string, custom: bool, wide: bool):
  view:
    view display="block":
      text (custom ? mode : (wide ? "block" : "none"))
"#,
    );
    let display = plan
        .bindings
        .iter()
        .position(|b| {
            b.kind == BindingKind::Style
                && b.id == StyleId::Display as u16
                && exact_core_plan::literal_value(&plan, &b)
                    == Some(exact_plan::Value::str("block"))
        })
        .unwrap();
    let nested = plan
        .bindings
        .iter()
        .find(|b| b.kind == BindingKind::Prop && b.id == exact_kernel_style::PropId::Text as u16)
        .unwrap()
        .expr;
    // The caller supplies grid even when the prop's stored body says block.
    let mode = plan
        .derives
        .iter()
        .position(|row| plan.str(row.name).ends_with("::mode"))
        .unwrap();
    assert!(plan.derives[mode].unsettled);
    plan.derives[mode].body = plan.bindings.get(display).unwrap().expr;
    plan.bindings.to_mut()[display].expr = nested;
    let wire = Plan::decode(&plan.encode()).unwrap();
    let missing = admit(&wire).unwrap().missing;
    assert_eq!(
        missing.get("style-binding.computed"),
        Some(&1),
        "{missing:?}"
    );
}

#[test]
fn bound_block_display_needs_one_writer_even_with_host_controls() {
    use exact_plan::BindingKind;
    let original = compile(
        r#"component App:
  state hidden = false
  view:
    view display="flex":
      view display=(hidden ? "none" : "block")
"#,
    );
    let literal = original
        .bindings
        .iter()
        .find(|b| {
            b.kind == BindingKind::Style
                && b.id == exact_kernel_style::StyleId::Display as u16
                && exact_core_plan::literal_value(&original, b).is_some()
        })
        .unwrap();
    for first in [false, true] {
        let mut plan = original.clone();
        let mut rows: Vec<_> = plan
            .nodes
            .get(1)
            .unwrap()
            .bindings
            .iter()
            .map(|id| plan.binding(id))
            .collect();
        rows.insert(if first { 0 } else { rows.len() }, literal);
        plan.nodes.to_mut()[1].bindings = exact_plan::BindingsRange {
            start: plan.bindings.len() as u32,
            len: rows.len() as u32,
        };
        plan.bindings.to_mut().extend(rows);
        let wire = Plan::decode(&plan.encode()).unwrap();
        let mut controls = exact_core_link::DYNAMIC;
        controls.property_mask |= exact_core_plan::CONTROLS;
        let missing = controls.admit(&wire).unwrap().missing;
        assert_eq!(
            missing.get("style-binding.computed"),
            Some(&1),
            "{first}: {missing:?}"
        );
    }
}

#[test]
fn bound_block_display_requires_a_guard_available_at_mount() {
    use exact_plan::Opcode;
    let mut plan = compile(
        r#"component App:
  state hidden = false
  view:
    view display=(hidden ? "none" : "block")
"#,
    );
    let binding = plan
        .bindings
        .iter()
        .find(|b| b.id == exact_kernel_style::StyleId::Display as u16)
        .unwrap();
    let start = binding.expr.offset as usize;
    assert_eq!(plan.code(binding.expr)[0], Opcode::LoadSlot as u8);
    plan.code.to_mut()[start..start + 5].copy_from_slice(&[
        Opcode::LoadParam as u8,
        0,
        0,
        Opcode::Not as u8,
        Opcode::Not as u8,
    ]);
    let wire = Plan::decode(&plan.encode()).unwrap();
    let missing = admit(&wire).unwrap().missing;
    assert_eq!(
        missing.get("style-binding.computed"),
        Some(&1),
        "{missing:?}"
    );
}

#[test]
fn bound_block_display_checks_the_guard_in_the_binding_itself() {
    let plan = compile(
        r#"component App:
  state hidden = false
  derive placement = hidden ? "none" : "block"
  view:
    view display=placement
"#,
    );
    assert!(!plan.derives[0].unsettled);
    let missing = admit(&plan).unwrap().missing;
    assert_eq!(
        missing.get("style-binding.computed"),
        Some(&1),
        "{missing:?}"
    );
}

#[test]
fn bound_block_display_slot_must_hold_both_keywords() {
    let plan =
        compile(&include_str!("../fixtures/display-toggle.contract").replace("flex", "block"));
    let mut builder = exact_plan::builder::PlanBuilder::from_plan(plan);
    let only_block = builder.string_enum(&["block".into()]);
    let mut plan = builder.finish().unwrap();
    plan.slots[0].ty = only_block;
    let wire = Plan::decode(&plan.encode()).unwrap();
    let missing = admit(&wire).unwrap().missing;
    assert_eq!(
        missing.get("style-binding.computed"),
        Some(&1),
        "{missing:?}"
    );
}

#[test]
fn bound_block_display_cannot_read_the_route_hold_slot() {
    for (initial, guard) in [
        ("\"block\"", "mode"),
        ("\"block\"", "(mode == \"block\" ? \"block\" : \"none\")"),
        (
            "some(1)",
            "(match mode { case some(n) => \"block\", case none => \"none\" })",
        ),
    ] {
        let mut plan = compile(&format!(
            r#"routes nav:
  home "/" Home:
    when allowed else redirect other
  other "/other" Other
  notfound NotFound

component App:
  state allowed = true
  state mode = {initial}
  view:
    view:
      view display={guard}
      outlet

component Home:
  view:
    text "Home"
component Other:
  view:
    text "Other"
component NotFound:
  view:
    text "Missing"
"#
        ));
        let slot = plan
            .slots
            .iter()
            .position(|s| plan.str(s.name).ends_with("mode"))
            .unwrap();
        let key = "style-binding.computed";
        let missing = admit(&plan).unwrap().missing;
        assert!(!missing.contains_key(key), "{guard}: {missing:?}");
        plan.route_guards[0].hold_slot = Some(exact_plan::SlotsId(slot as u32));
        let wire = Plan::decode(&plan.encode()).unwrap();
        let missing = admit(&wire).unwrap().missing;
        assert_eq!(missing.get(key), Some(&1), "{guard}: {missing:?}");
    }
}

#[test]
fn bound_block_display_excludes_component_children_and_slot_fills() {
    use exact_kernel_style::StyleId;
    use exact_plan::BindingKind;

    let plan = contract::compile_at_tier(
        r#"component App:
  state hidden = false
  view:
    view:
      view display=(hidden ? "none" : "block"):
        text "Fixed"
      view:
        Panel():
          text "First"
        Panel():
          text "Second"
component Panel:
  slot
  view:
    view:
      children
"#,
        contract::ComponentTier::Frames,
    )
    .unwrap();
    let panel = plan
        .nodes
        .iter()
        .find(|node| {
            node.bindings.iter().any(|id| {
                let b = plan.binding(id);
                b.kind == BindingKind::Style && b.id == StyleId::Display as u16
            })
        })
        .unwrap();
    let missing = admit(&plan).unwrap().missing;
    assert!(missing.is_empty(), "{missing:?}");
    for parent in [
        plan.component_uses[0].parent,
        plan.component_slots[0].parent,
    ] {
        let mut wire = plan.clone();
        wire.nodes.to_mut()[parent.unwrap().0 as usize].bindings = panel.bindings;
        let wire = Plan::decode(&wire.encode()).unwrap();
        let missing = admit(&wire).unwrap().missing;
        assert_eq!(
            missing.get("style-binding.computed"),
            Some(&1),
            "{missing:?}"
        );
    }
}

#[test]
fn bound_block_display_excludes_split_placeholders() {
    let source = r#"routes nav:
  inbox "/" split Inbox width=320 minWidth=600:
    thread "/thread" Thread
  notfound NotFound

component App:
  view:
    main:
      outlet

component Inbox:
  state hidden = false
  state marker = "placeholder"
  view:
    view:
      view display=(hidden ? "none" : "block"):
        view height=12

component Thread:
  view:
    text "Thread"
component NotFound:
  view:
    text "Missing"
"#;
    let key = "style-binding.computed";
    let owned = compile(source);
    assert_eq!(admit(&owned).unwrap().missing.get(key), Some(&1));
    // A decoded route can read a root slot even when its panel mounts in an arm.
    let wire = |s: &str| {
        let mut plan = compile(s);
        let hidden = plan
            .slots
            .iter()
            .position(|s| plan.str(s.name).starts_with("hidden"))
            .unwrap();
        plan.slots[hidden].owner = None;
        Plan::decode(&plan.encode()).unwrap()
    };
    let missing = admit(&wire(source)).unwrap().missing;
    assert!(!missing.contains_key(key), "{missing:?}");
    for site in ["display=", "height="] {
        let plan = wire(&source.replace(site, &format!("navigationSplit=marker {site}")));
        let missing = admit(&plan).unwrap().missing;
        assert_eq!(missing.get(key), Some(&1), "{site}: {missing:?}");
    }
}

#[test]
fn bound_block_display_needs_styles_even_with_host_controls() {
    use exact_core_plan::{Links, StyleColumn, CONTROLS};
    const HOST: Links = Links {
        styles: None,
        property_mask: exact_core_link::DYNAMIC.property_mask | CONTROLS,
        ..exact_core_link::DYNAMIC
    };
    let source = r#"component App:
  state hidden = false
  view:
    view display=(hidden ? "none" : "block")
"#;
    let gaps = |source: &str| {
        let plan = compile(source);
        assert!(admit(&plan).unwrap().missing.is_empty());
        HOST.in_column(StyleColumn::Web)
            .admit_linked::<true, { HOST.selection() }>(&plan)
            .unwrap()
            .missing
    };
    let literal = source.replace(r#"(hidden ? "none" : "block")"#, r#""block""#);
    assert!(gaps(&literal).is_empty());
    let without_controls = HOST
        .in_column(StyleColumn::Web)
        .admit_linked::<true, { HOST.selection() & !CONTROLS }>(&compile(&literal))
        .unwrap()
        .missing;
    assert_eq!(without_controls.get("style.unlinked"), Some(&1));
    let grid = r#"component App:
  state wide = false
  view:
    view display="grid" grid-template-columns=(wide ? "1fr 1fr" : "1fr")
"#;
    for candidate in [source, grid] {
        let missing = gaps(candidate);
        assert_eq!(
            missing.get("style-binding.computed"),
            Some(&1),
            "{missing:?}"
        );
    }
}

#[test]
fn bound_block_display_reports_only_the_unsafe_panel() {
    use exact_plan::{BindingKind, BindingsId};
    let plan = compile(
        r#"component App:
  state hide = false
  view:
    view:
      view display=(hide ? "none" : "block"):
        view width=24
      view display=(hide ? "none" : "block"):
        view width="max-content"
"#,
    );
    let panels: Vec<_> = plan
        .bindings
        .iter()
        .enumerate()
        .filter(|(_, b)| {
            b.kind == BindingKind::Style
                && b.id == exact_kernel_style::StyleId::Display as u16
                && b.written
        })
        .map(|(index, _)| BindingsId(index as u32))
        .collect();
    assert_eq!(panels.len(), 2);
    for flags in [0, exact_core_plan::CONTROLS] {
        let mut links = exact_core_link::DYNAMIC;
        links.property_mask |= flags;
        let mut sites = Vec::new();
        let key = "style-binding.computed";
        let admission = links
            .admit_with_binding_sites(&plan, |id, name| {
                if name == key {
                    sites.push(id);
                }
            })
            .unwrap();
        assert_eq!(admission.missing.get(key), Some(&1), "{flags}");
        assert_eq!(sites, [panels[1]], "{flags}");
    }
}

#[test]
fn bound_block_display_cannot_read_a_carried_terminal_keyword() {
    let source = r#"component App:
  state mode = "block"
  action toggle:
    mode = (mode == "block" ? "none" : "block")
  view:
    view display=mode
"#;
    let mut direct = compile(source);
    let mut choice = compile(&source.replace(
        "display=mode",
        r#"display=(mode == "block" ? "block" : "none")"#,
    ));
    assert!(admit(&direct).unwrap().missing.is_empty());
    for surface in ["gui", "", "terminal"] {
        direct.surface = surface.into();
        choice.surface = surface.into();
        let host = exact_core_link::terminal();
        let key = "style-binding.computed";
        assert!(host.admit(&choice).unwrap().missing.is_empty(), "{surface}");
        exact_core_link::emit_terminal(&choice).unwrap();
        for flags in [0, exact_core_plan::CONTROLS] {
            let mut links = host;
            links.property_mask |= flags;
            assert_eq!(
                links.admit(&direct).unwrap().missing.get(key),
                Some(&1),
                "{surface} {flags}"
            );
        }
        assert!(exact_core_link::emit_terminal(&direct)
            .unwrap_err()
            .contains(key));
    }
}
