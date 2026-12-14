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
        SOURCE
            .replace(
                "view height=",
                "column:\n      if tall:\n        view height=",
            )
            .replace("      view position", "          view position"),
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
    const WITHOUT: exact_core_plan::Links = exact_core_plan::Links {
        styles: Some(&exact_core_plan::StyleUnit {
            offsets: None,
            ..*exact_core_link::DYNAMIC.styles.unwrap()
        }),
        ..exact_core_link::DYNAMIC
    };
    assert_eq!(
        WITHOUT
            .admit(&compile(SOURCE))
            .unwrap()
            .missing
            .get("layout.positioned-percent-block-offset"),
        Some(&1)
    );
}

#[test]
fn top_layer_children_cannot_use_the_root_height() {
    for child in [
        r#"view popover="auto""#,
        r#"view popover=(tall ? some("auto") : none)"#,
        r#"dialog id="confirm""#,
    ] {
        let source = SOURCE.replace("view position", &format!("{child} position"));
        let a = admit(&compile(&source)).unwrap();
        assert_eq!(
            a.missing.get("layout.positioned-percent-block-offset"),
            Some(&1),
            "{child}: {:?}",
            a.missing
        );
        assert!(!exact_core_plan::needs_offset_bases(&a.used));
    }
}

#[test]
fn the_offset_and_parent_must_share_the_root_layout_space() {
    use exact_plan::builder::PlanBuilder;
    for index in [0, 1] {
        let mut plan = compile(SOURCE);
        plan.nodes.to_mut()[index].surface = Some(exact_plan::SurfacesId(0));
        let mut builder = PlanBuilder::from_plan(plan);
        builder.surface("canvas", &[]);
        check_wire_refusal(&builder.finish().unwrap());
    }

    for prop in [
        r#"navigationKey="a""#,
        "navigationSplit=120",
        r#"-exact-safe-area-ignore="top""#,
    ] {
        for attr in ["height", "position"] {
            let source = SOURCE.replace(&format!("view {attr}="), &format!("view {prop} {attr}="));
            check_wire_refusal(&compile(&source));
        }
    }
}

#[test]
fn themed_insets_cannot_fix_the_childs_position() {
    use exact_plan::builder::PlanBuilder;
    for edge in ["top", "bottom"] {
        for (word, token) in [
            ("25%", "25%"),
            ("box.shift", "box.shift"),
            ("calc(box.shift)", "box.shift"),
        ] {
            let mut plan = compile(&SOURCE.replace("top=", &format!("{edge}=")));
            let index = plan.strings.iter().position(|s| s == "25%").unwrap();
            plan.strings.set(index, word);
            let mut builder = PlanBuilder::from_plan(plan);
            builder.theme_token(token, "", "50%", 1, &[]);
            let p = builder.finish().unwrap();
            check_wire_refusal(&p);
            assert!(exact_core_link::emit(&p)
                .unwrap_err()
                .contains("layout.positioned-percent-block-offset"));
        }
    }
}

#[test]
fn standalone_style_links_cannot_assume_a_host_spacing_scale() {
    for (inset, selected) in [("25%", true), ("space.xl", false)] {
        let plan = compile(&SOURCE.replace("25%", inset));
        let styles = exact_core_link::linked_styles(&plan).unwrap();
        assert_eq!(
            styles.contains("Some(&exact_core_plan::OFFSET_BASES)"),
            selected
        );
        assert_eq!(exact_core_link::emit(&plan).is_ok(), selected);
    }
}

#[test]
fn the_height_must_survive_both_style_and_layout_conversion() {
    for values in [
        "80 : 40.000001",
        r#""80px" : "40.000001px""#,
        r#""80px" : "262144.015625px""#,
    ] {
        check_wire_refusal(&compile(&SOURCE.replace("80 : 40", values)));
    }
}

#[test]
fn the_guard_must_start_with_a_boolean() {
    use exact_plan::Opcode;
    let mut plan = compile(SOURCE);
    let height = style(&plan, NodesId(1), StyleId::Height);
    plan.slots[0].init = plan.binding(height).expr;
    check_wire_refusal(&plan);

    for init in [
        &[Opcode::None as u8, Opcode::Return as u8][..],
        &[
            Opcode::Bool as u8,
            0,
            Opcode::Bool as u8,
            1,
            Opcode::Return as u8,
        ],
    ] {
        plan.slots[0].init = exact_plan::Code {
            offset: plan.code.len() as u32,
            len: init.len() as u32,
        };
        plan.code.to_mut().extend_from_slice(init);
        check_wire_refusal(&plan);
    }
}

#[test]
fn region_children_slot_aliases_and_mixed_length_types_stay_unproven() {
    for source in [
        SOURCE.replace(
            "      view position",
            "      if tall:\n        view position",
        ),
        SOURCE
            .replace(
                "  view:",
                "  state value = 40\n  derive size = value\n  view:",
            )
            .replace("(tall ? 80 : 40)", "size"),
        SOURCE.replace("80 : 40", r#"80 : "40px""#),
        SOURCE.replace(r#""50%" : "25%""#, r#""50%" : 20"#),
    ] {
        check_wire_refusal(&compile(&source));
    }
}

#[test]
fn both_lengths_must_survive_design_refresh() {
    for height in ["40PX", "40px ", "0"] {
        check_wire_refusal(&compile(
            &SOURCE.replace("80 : 40", &format!(r#""80px" : "{height}""#)),
        ));
    }
    for inset in ["25% ", "-25%", "1em", "25PX", "calc(25% + 5px)", "UNSET"] {
        check_wire_refusal(&compile(&SOURCE.replace("25%", inset)));
    }
}

#[test]
fn both_vertical_insets_must_survive_refresh_and_terminal_carry() {
    let choice = r#"(tall ? "50%" : "25%")"#;
    for (edge, other) in [("top", "bottom"), ("bottom", "top")] {
        let percent = format!("{edge}={choice}");
        for first in [true, false] {
            let with = |value: &str| {
                let side = format!("{other}={value}");
                let attrs = if first {
                    format!("{percent} {side}")
                } else {
                    format!("{side} {percent}")
                };
                SOURCE.replace(&format!("top={choice}"), &attrs)
            };
            check_wire_refusal(&compile(&with(r#"(tall ? "8px" : "40PX")"#)));
            for word in [
                "box.shift",
                " box.shift ",
                " 8px ",
                "calc(box.shift)",
                "calc(5px + 3px)",
            ] {
                let mut plan = compile(&with(r#""8px""#));
                let at = plan.strings.iter().position(|s| s == "8px").unwrap();
                plan.strings.set(at, word);
                let mut builder = exact_plan::builder::PlanBuilder::from_plan(plan);
                builder.theme_token("box.shift", "", "17px", 1, &[]);
                check_wire_refusal(&builder.finish().unwrap());
            }
            for value in ["8", r#"(tall ? "8px" : "40px")"#, choice] {
                let plan = compile(&with(value));
                let a = exact_core_link::terminal().admit(&plan).unwrap();
                assert!(a.missing.is_empty(), "{value}: {:?}", a.missing);
                assert_eq!(a.used.get("layout.computed-offset-basis"), Some(&1));
                assert!(exact_core_link::emit(&plan).is_ok());
                assert!(exact_core_link::emit_terminal(&plan).is_ok());
            }
            let direct = compile(&with("gap").replace(
                "  view:",
                "  state gap = 0\n  action moveMark:\n    gap = 8\n  view:",
            ));
            assert!(admit(&direct).unwrap().missing.is_empty());
            let a = exact_core_link::terminal().admit(&direct).unwrap();
            let key = "layout.positioned-percent-block-offset";
            assert_eq!(a.missing.get(key), Some(&1));
            assert!(!exact_core_plan::needs_offset_bases(&a.used));
            assert!(exact_core_link::emit_terminal(&direct)
                .unwrap_err()
                .contains(key));
        }
    }
}

#[test]
fn terminal_siblings_share_one_height_but_cannot_rely_on_carried_lengths() {
    let mut p = compile(&format!(
        "{SOURCE}      view position=\"relative\" bottom=(tall ? \"50%\" : \"25%\") height=8\n"
    ));
    for surface in ["gui", "", "terminal"] {
        p.surface = surface.into();
        let a = exact_core_link::terminal().admit(&p).unwrap();
        assert!(a.missing.is_empty(), "{:?}", a.missing);
        assert_eq!(a.used.get("layout.computed-offset-basis"), Some(&1));
        assert!(exact_core_link::emit_terminal(&p).is_ok());
        for (choice, init) in [
            ("(tall ? 80 : 40)", "40"),
            (r#"(tall ? "50%" : "25%")"#, r#""25%""#),
        ] {
            let mut direct = compile(
                &SOURCE
                    .replace("  view:", &format!("  state length = {init}\n  view:"))
                    .replace(choice, "length"),
            );
            direct.surface = surface.into();
            let a = exact_core_link::terminal().admit(&direct).unwrap();
            let key = "layout.positioned-percent-block-offset";
            assert_eq!(a.missing.get(key), Some(&1), "{surface}, {choice}");
            assert!(!exact_core_plan::needs_offset_bases(&a.used));
            assert!(exact_core_link::emit_terminal(&direct)
                .unwrap_err()
                .contains(key));
        }
    }
}

#[test]
fn the_height_and_inset_must_read_available_state() {
    for (derive, height) in [
        ("", "(tall ? 80 : 40)"),
        ("  derive size = tall ? 80 : 40\n", "size"),
    ] {
        let source = format!(
            r#"component App:
  state tall = false
  state far = false
{derive}  view:
    view height={height}:
      view position="relative" top=(far ? "50%" : "25%") height=8
      if true:
        view height=1
"#
        );
        let plan = compile(&source);
        assert!(admit(&plan).unwrap().missing.is_empty());
        if !derive.is_empty() {
            let mut owned = plan.clone();
            owned.derives[0].unsettled = true;
            owned.derives[0].owner = Some(plan.regions[0].arms.iter().next().unwrap());
            check_wire_refusal(&owned);
        }
        for slot in [0, 1] {
            let mut owned = plan.clone();
            owned.slots[slot].owner = Some(plan.regions[0].arms.iter().next().unwrap());
            let mut late = plan.clone();
            late.slots[slot].late = true;
            for mutated in [owned, late] {
                let wire = Plan::decode(&mutated.encode()).unwrap();
                let a = admit(&wire).unwrap();
                assert_eq!(
                    a.missing.get("layout.positioned-percent-block-offset"),
                    Some(&1),
                    "{height}, slot {slot}: {:?}",
                    a.missing
                );
                assert!(!exact_core_plan::needs_offset_bases(&a.used));
            }
        }
    }
}

#[test]
fn a_root_height_slot_needs_only_fixed_writes() {
    let source = SOURCE
        .replace(
            "  view:",
            "  state h = 40\n  action grow:\n    h = 80\n  view:",
        )
        .replace("height=(tall ? 80 : 40)", "height=h");
    let a = admit(&compile(&source)).unwrap();
    assert!(a.missing.is_empty() && exact_core_plan::needs_offset_bases(&a.used));
    let mut persisted = compile(&source);
    persisted.slots[1].persist = true;
    check_wire_refusal(&persisted);
    let open = source.replace("h = 80", "h = h + 1");
    let a = admit(&compile(&open)).unwrap();
    assert_eq!(
        a.missing.get("layout.positioned-percent-block-offset"),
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
fn the_child_needs_one_written_position() {
    let mut plan = compile(SOURCE);
    let position = style(&plan, NodesId(1), StyleId::PositionType);
    plan.bindings.to_mut()[position.0 as usize].written = false;
    check_wire_refusal(&plan);

    let mut plan = compile(&format!("{SOURCE}      view position=\"static\"\n"));
    let position = style(&plan, NodesId(2), StyleId::PositionType);
    let start = append(&mut plan, NodesId(1), position);
    let a = admit(&Plan::decode(&plan.encode()).unwrap()).unwrap();
    assert!(a.missing.is_empty());
    assert!(!exact_core_plan::needs_offset_bases(&a.used));
    plan.bindings.to_mut()[start..].rotate_right(1);
    check_wire_refusal(&plan);
}

#[test]
fn a_theme_slice_cannot_change_the_height_basis() {
    use exact_plan::builder::PlanBuilder;
    let links = exact_core_plan::Links {
        theme: Some(exact_core_plan::FULL_THEME),
        ..exact_core_link::dynamic(exact_core_plan::StyleColumn::Web)
    };
    let source = SOURCE.replace("80 : 40", r#""80px" : "40px""#);
    for (name, alternative, accepted) in [
        ("other", "80px", true),
        ("80px", "80px", false),
        ("box.h", "calc(box.h)", false),
        ("box.h", "min(box.h, 80px)", false),
    ] {
        let mut plan = compile(&source);
        let at = plan.strings.iter().position(|s| s == "80px").unwrap();
        plan.strings.set(at, alternative);
        let mut builder = PlanBuilder::from_plan(plan);
        builder.axis("mode", &["a", "b"]);
        builder.theme_token(name, "", "80px", 1, &["80px", "50%"]);
        let plan = Plan::decode(&builder.finish().unwrap().encode()).unwrap();
        let a = links.admit(&plan).unwrap();
        assert_eq!(
            exact_core_plan::needs_offset_bases(&a.used),
            accepted,
            "{alternative}"
        );
        assert_eq!(
            a.missing.get("layout.positioned-percent-block-offset"),
            (!accepted).then_some(&1)
        );
    }
}

fn check_wire_refusal(plan: &Plan) {
    let plan = Plan::decode(&plan.encode()).unwrap();
    let mut links = exact_core_link::dynamic(exact_core_plan::StyleColumn::Web);
    for controls in [0, exact_core_plan::CONTROLS] {
        links.property_mask |= controls;
        let a = links.admit(&plan).unwrap();
        assert_eq!(
            a.missing.get("layout.positioned-percent-block-offset"),
            Some(&1),
            "{:?}",
            a.missing
        );
        assert!(!exact_core_plan::needs_offset_bases(&a.used));
    }
}

#[test]
fn a_child_cannot_switch_to_a_dialog() {
    let source = format!("{SOURCE}      view top=(tall ? \"20%\" : \"10%\")\n");
    let mut plan = compile(&source);
    for (from, to) in [("20%", "dialog"), ("10%", "section")] {
        let offset = plan.strings.iter().position(|s| s == from).unwrap();
        plan.strings.set(offset, to);
    }
    let tag = style(&plan, NodesId(2), StyleId::Top);
    let row = &mut plan.bindings.to_mut()[tag.0 as usize];
    row.kind = BindingKind::Prop;
    row.id = exact_schema::PropId::SemanticTag as u16;
    append(&mut plan, NodesId(1), tag);
    check_wire_refusal(&plan);
}

#[test]
fn a_computed_inset_needs_a_single_writer() {
    for (edge, key) in [("top", StyleId::Top), ("bottom", StyleId::Bottom)] {
        let source = format!(
            "{}      view {edge}=(other ? \"20%\" : \"10%\")\n",
            SOURCE
                .replace("  view:", "  state other = false\n  view:")
                .replace("top=", &format!("{edge}="))
        );
        let mut plan = compile(&source);
        let second = style(&plan, NodesId(2), key);
        let start = append(&mut plan, NodesId(1), second);
        check_wire_refusal(&plan);
        plan.bindings.to_mut()[start..].rotate_right(1);
        check_wire_refusal(&plan);
    }
}

#[test]
fn unbound_locals_cannot_guard_the_height_or_inset() {
    use exact_plan::Opcode;
    for (node, property) in [(NodesId(0), StyleId::Height), (NodesId(1), StyleId::Top)] {
        let mut plan = compile(SOURCE);
        let b = style(&plan, node, property);
        let at = plan.binding(b).expr.offset as usize;
        assert_eq!(plan.code[at], Opcode::LoadSlot as u8);
        plan.code.to_mut()[at..at + 5].copy_from_slice(&[
            Opcode::LoadLocal as u8,
            0,
            0,
            Opcode::Not as u8,
            Opcode::Not as u8,
        ]);
        check_wire_refusal(&plan);
    }
}

#[test]
fn both_arms_must_fit_the_derive_type() {
    use exact_plan::builder::PlanBuilder;
    for (left, right, original) in [
        ("80px", "40px", "(tall ? 80 : 40)"),
        ("50%", "25%", r#"(tall ? "50%" : "25%")"#),
    ] {
        let source = SOURCE.replace(original, "size").replace(
            "  view:",
            &format!("  derive size = tall ? \"{left}\" : \"{right}\"\n  view:"),
        );
        let mut builder = PlanBuilder::from_plan(compile(&source));
        let both = builder.string_enum(&[left.into(), right.into()]);
        let only = [
            builder.string_enum(&[left.into()]),
            builder.string_enum(&[right.into()]),
        ];
        let mut plan = builder.finish().unwrap();
        plan.derives[0].ty = both;
        let a = admit(&Plan::decode(&plan.encode()).unwrap()).unwrap();
        assert!(
            a.missing.is_empty() && exact_core_plan::needs_offset_bases(&a.used),
            "{:?}",
            a.missing
        );
        for ty in only {
            plan.derives[0].ty = ty;
            check_wire_refusal(&plan);
        }
    }
}

#[test]
fn a_route_guard_cannot_write_the_height() {
    use exact_plan::{builder::PlanBuilder, RoutesId, SlotsId};
    let source = r#"routes nav:
  tab home "/"
  tab cart "/cart"
  notfound

component App:
  state tall = false
  state h = 40
  action grow:
    h = 80
  view:
    view height=h:
      view position="relative" top=(tall ? "50%" : "25%") height=8
"#;
    let plan = compile(source);
    let height = style(&plan, NodesId(0), StyleId::Height);
    let h = SlotsId(
        exact_core_plan::direct(
            plan.code(plan.binding(height).expr),
            exact_plan::Opcode::LoadSlot,
        )
        .unwrap(),
    );
    let predicate = plan
        .slots
        .iter()
        .find(|s| plan.type_(s.ty).kind == exact_plan::TypeKind::Bool)
        .unwrap()
        .init;
    let mut builder = PlanBuilder::from_plan(plan);
    builder.route_guard(RoutesId(0), predicate, RoutesId(1), "");
    let mut plan = builder.finish().unwrap();
    let a = admit(&plan).unwrap();
    assert!(
        a.missing.is_empty() && exact_core_plan::needs_offset_bases(&a.used),
        "{:?}",
        a.missing
    );
    plan.route_guards[0].hold_slot = Some(h);
    check_wire_refusal(&plan);
}

#[test]
fn a_direct_height_must_fit_its_declared_type() {
    use exact_plan::builder::PlanBuilder;
    let source = SOURCE
        .replace(
            "  view:",
            "  state h = \"40px\"\n  action grow:\n    h = \"80px\"\n  view:",
        )
        .replace("height=(tall ? 80 : 40)", "height=h");
    let mut builder = PlanBuilder::from_plan(compile(&source));
    let both = builder.string_enum(&["40px".into(), "80px".into()]);
    let incompatible = [
        builder.primitive(exact_plan::TypeKind::Number),
        builder.string_enum(&["80px".into()]),
        builder.string_enum(&["40px".into()]),
    ];
    let mut plan = builder.finish().unwrap();
    plan.slots[1].ty = both;
    let a = admit(&Plan::decode(&plan.encode()).unwrap()).unwrap();
    assert!(
        a.missing.is_empty() && exact_core_plan::needs_offset_bases(&a.used),
        "{:?}",
        a.missing
    );
    for ty in incompatible {
        plan.slots[1].ty = ty;
        check_wire_refusal(&plan);
    }
}
