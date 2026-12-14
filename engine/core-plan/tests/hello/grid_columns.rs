use super::{admit, compile, Plan};

fn assert_refused_with_controls(plan: &Plan) {
    let refused = exact_core_link::boot_at_with_facts(
        plan,
        1,
        Default::default(),
        "/",
        0.0,
        exact_core_plan::StyleColumn::Web,
        None,
    )
    .err();
    assert!(
        refused
            .as_deref()
            .is_some_and(|s| s.contains("style-binding.computed")),
        "{refused:?}"
    );
}

#[test]
fn grid_column_choices_require_every_template() {
    let mut plan = compile(include_str!("../fixtures/grid-columns.contract"));
    let missing = admit(&plan).unwrap().missing;
    assert!(missing.is_empty(), "{missing:?}");
    plan.derives[0].unsettled = true;
    let missing = admit(&plan).unwrap().missing;
    assert_eq!(
        missing.get("style-binding.computed"),
        Some(&1),
        "{missing:?}"
    );
    for value in [
        r#"(right ? "[start] 1fr" : "40px 120px")"#,
        r#"(right ? "repeat(4097, 1fr)" : "40px 120px")"#,
        r#"(right ? input : "40px 120px")"#,
    ] {
        let source = format!(
            r#"component App:
  state right = false
  state input = "1fr"
  view:
    view display="grid" grid-template-columns={value}
"#
        );
        let missing = admit(&compile(&source)).unwrap().missing;
        assert_eq!(
            missing.get("style-binding.computed"),
            Some(&1),
            "{value}: {missing:?}"
        );
    }
}

#[test]
fn grid_column_choices_refuse_a_derive_guard() {
    use exact_plan::Opcode;
    let mut plan = compile(include_str!("../fixtures/grid-columns.contract"));
    let binding = plan
        .bindings
        .iter()
        .find(|b| {
            exact_core_plan::grid_templates::<true>(&plan, b).count() == 2
                && plan.code(b.expr)[0] == Opcode::LoadSlot as u8
        })
        .unwrap();
    let start = binding.expr.offset as usize;
    plan.code.to_mut()[start] = Opcode::LoadDerive as u8;
    let wire = Plan::decode(&plan.encode()).unwrap();
    let missing = admit(&wire).unwrap().missing;
    assert_eq!(
        missing.get("style-binding.computed"),
        Some(&1),
        "{missing:?}"
    );
}

#[test]
fn grid_column_choices_require_the_guard_in_scope() {
    let mut plan = compile(
        r#"component App:
  state right = false
  derive columns = right ? "1fr" : "2fr"
  view:
    view:
      if true:
        view display="grid" grid-template-columns=(right ? "1fr" : "2fr")
      view display="grid" grid-template-columns=(right ? "1fr" : "2fr")
      view display="grid" grid-template-columns=columns
"#,
    );
    assert!(admit(&plan).unwrap().missing.is_empty());
    assert!(exact_core_link::emit(&plan)
        .unwrap()
        .contains("grid_guard_in_scope::<false>"));
    plan.slots[0].owner = Some(plan.regions[0].arms.iter().next().unwrap());
    let wire = Plan::decode(&plan.encode()).unwrap();
    let missing = admit(&wire).unwrap().missing;
    // Only the direct binding in the owning arm can read the slot.
    assert_eq!(
        missing.get("style-binding.computed"),
        Some(&2),
        "{missing:?}"
    );
}

#[test]
fn grid_column_choices_read_an_initialized_slot() {
    let mut plan = compile(include_str!("../fixtures/grid-columns.contract"));
    plan.slots[0].late = true;
    let wire = Plan::decode(&plan.encode()).unwrap();
    let missing = admit(&wire).unwrap().missing;
    assert_eq!(
        missing.get("style-binding.computed"),
        Some(&1),
        "{missing:?}"
    );
}

#[test]
fn grid_column_choices_compare_strings_in_either_order() {
    for guard in [
        r#"mode == "wide""#,
        r#"mode != "wide""#,
        r#""wide" == mode"#,
        r#""wide" != mode"#,
    ] {
        let mut plan = compile(&format!(
            r#"component App:
  state mode = "wide"
  state other = false
  view:
    view display="grid" grid-template-columns=({guard} ? "1fr" : "2fr")
"#
        ));
        let missing = admit(&plan).unwrap().missing;
        assert!(missing.is_empty(), "{guard}: {missing:?}");
        plan.slots[0].ty = plan.slots[1].ty;
        let wire = Plan::decode(&plan.encode()).unwrap();
        let missing = admit(&wire).unwrap().missing;
        assert_eq!(
            missing.get("style-binding.computed"),
            Some(&1),
            "{guard}: {missing:?}"
        );
    }
}

#[test]
fn grid_column_choices_check_the_derive_type() {
    let plan = compile(include_str!("../fixtures/grid-columns.contract"));
    let mut builder = exact_plan::builder::PlanBuilder::from_plan(plan);
    let first = builder.string_enum(&["40px 120px".into()]);
    let second = builder.string_enum(&["100px 60px".into()]);
    let mut plan = builder.finish().unwrap();
    for ty in [plan.slots[0].ty, first, second] {
        plan.derives[0].ty = ty;
        let wire = Plan::decode(&plan.encode()).unwrap();
        let missing = admit(&wire).unwrap().missing;
        assert_eq!(
            missing.get("style-binding.computed"),
            Some(&1),
            "{missing:?}"
        );
    }
}

#[test]
fn grid_column_choices_cannot_bypass_the_decision_with_a_prop() {
    use exact_kernel_style::StyleId;
    use exact_plan::BindingKind;
    let mut plan = compile(
        r#"component App:
  view:
    column:
      Tracks(columns="3fr", custom=true, wide=false)
      Tracks(columns="2fr", custom=false, wide=true)
component Tracks(columns: string, custom: bool, wide: bool):
  view:
    view display="grid" grid-template-columns="1fr":
      text (custom ? columns : (wide ? "1fr" : "2fr"))
"#,
    );
    let grid = plan
        .bindings
        .iter()
        .position(|b| b.kind == BindingKind::Style && b.id == StyleId::GridTemplateColumns as u16)
        .unwrap();
    let nested = plan
        .bindings
        .iter()
        .find(|b| b.kind == BindingKind::Prop)
        .unwrap()
        .expr;
    // Make the prop body repeat a known template even though the caller supplies 3fr.
    let columns = plan
        .derives
        .iter()
        .position(|row| plan.str(row.name).ends_with("::columns"))
        .unwrap();
    assert!(plan.derives[columns].unsettled);
    plan.derives[columns].body = plan.bindings.get(grid).unwrap().expr;
    plan.bindings.to_mut()[grid].expr = nested;
    let wire = Plan::decode(&plan.encode()).unwrap();
    let missing = admit(&wire).unwrap().missing;
    assert_eq!(
        missing.get("style-binding.computed"),
        Some(&1),
        "{missing:?}"
    );
}

#[test]
fn grid_column_choices_need_linked_literal_results() {
    use exact_core_link::DYNAMIC;
    let p = compile(
        r#"component App:
  state mode = "wide"
  view:
    view display="grid" grid-template-columns=(mode == "wide" ? "1fr 1fr" : "1fr")
"#,
    );
    assert!(admit(&p).unwrap().missing.is_empty());
    let words: Vec<_> = p
        .bindings
        .iter()
        .flat_map(|b| exact_core_plan::grid_templates::<true>(&p, &b))
        .map(|(_, word)| word)
        .collect();
    assert_eq!(words, ["1fr 1fr", "1fr"]);
    const NO_GRID: exact_core_plan::StyleUnit = exact_core_plan::StyleUnit {
        grid: None,
        ..*DYNAMIC.styles.unwrap()
    };
    let mut links = DYNAMIC;
    links.styles = Some(&NO_GRID);
    let unlinked = links.admit(&p).unwrap().missing;

    let mut shadowed = exact_plan::builder::PlanBuilder::from_plan(p);
    shadowed.theme_token("1fr", "", "20px", 1, &[]);
    let themed = admit(&shadowed.finish().unwrap()).unwrap().missing;
    let key = "style-binding.computed";
    assert_eq!((unlinked.get(key), themed.get(key)), (Some(&1), Some(&1)));
}

#[test]
fn grid_column_choices_read_the_callers_frame_in_a_slot_fill() {
    let plan = contract::compile_at_tier(
        r#"component App:
  view:
    column:
      for item in range(2) key=item:
        Panel()
        Panel()
component Panel:
  state wide = true
  view:
    Wrapper():
      view display="grid" grid-template-columns=(wide ? "1fr" : "2fr")
component Wrapper:
  slot
  view:
    view:
      children
"#,
        contract::ComponentTier::Frames,
    )
    .unwrap();
    let mut wire = Plan::decode(&plan.encode()).unwrap();
    let fill = wire
        .component_use_frames
        .iter()
        .find_map(|row| row.slot_arm)
        .unwrap();
    assert_ne!(wire.slots[0].owner, Some(fill));
    assert!(wire.slots[0].owner.is_some());
    let original = admit(&wire).unwrap().missing;
    assert!(original.is_empty(), "{original:?}");
    assert!(exact_core_link::emit(&wire)
        .unwrap()
        .contains("grid_guard_in_scope::<true>"));
    super::boot(
        &wire,
        1,
        Default::default(),
        exact_core_plan::StyleColumn::Web,
    )
    .unwrap();
    // A second use renders the same fill without Panel's instance.
    let mut shared = wire.clone();
    let mut frame = shared
        .component_use_frames
        .iter()
        .find(|f| f.slot_arm == Some(fill))
        .unwrap()
        .clone();
    let mut caller = shared.component_use(frame.use_id).clone();
    caller.parent = Some(exact_plan::NodesId(0));
    caller.arm = None;
    caller.order = 1;
    frame.use_id = exact_plan::ComponentUsesId(shared.component_uses.len() as u32);
    shared.component_uses.push(caller);
    shared.component_use_frames.push(frame);
    let shared = Plan::decode(&shared.encode()).unwrap();
    let missing = admit(&shared).unwrap().missing;
    assert_eq!(
        missing.get("style-binding.computed"),
        Some(&1),
        "{missing:?}"
    );

    assert_refused_with_controls(&shared);
    wire.slots[0].owner = Some(fill);
    let changed = admit(&Plan::decode(&wire.encode()).unwrap())
        .unwrap()
        .missing;
    assert_eq!(
        changed.get("style-binding.computed"),
        Some(&1),
        "{changed:?}"
    );
}

#[test]
fn grid_column_choices_need_a_frame_for_component_state() {
    let mut plan = contract::compile_at_tier(
        r#"component App:
  view:
    column:
      Panel()
      Panel()
component Panel:
  state wide = true
  view:
    view display="grid" grid-template-columns=(wide ? "1fr" : "2fr")
"#,
        contract::ComponentTier::Frames,
    )
    .unwrap();
    assert!(admit(&plan).unwrap().missing.is_empty());
    assert!(plan.slots[0].owner.is_some());
    plan.component_def_frames.clear();
    plan.component_use_frames.clear();
    let wire = Plan::decode(&plan.encode()).unwrap();
    let missing = admit(&wire).unwrap().missing;
    assert_eq!(
        missing.get("style-binding.computed"),
        Some(&1),
        "{missing:?}"
    );
}

#[test]
fn grid_column_choices_have_one_writer_even_with_host_controls() {
    check_one_writer(
        include_str!("../fixtures/grid-columns.contract"),
        exact_kernel_style::StyleId::GridTemplateColumns,
    );
}

pub(super) fn check_one_writer(source: &str, style: exact_kernel_style::StyleId) {
    let original = compile(source);
    let selected = |b: &exact_plan::BindingsRow| {
        b.kind == exact_plan::BindingKind::Style && b.id == style as u16 && b.written
    };
    let literal = original
        .bindings
        .iter()
        .find(|b| selected(b) && exact_core_plan::literal_value(&original, b).is_some())
        .unwrap();
    let (index, node) = original
        .nodes
        .iter()
        .enumerate()
        .find(|(_, n)| {
            n.bindings.iter().any(|id| {
                let b = original.binding(id);
                selected(&b) && exact_core_plan::literal_value(&original, &b).is_none()
            })
        })
        .unwrap();
    for first in [false, true] {
        let mut plan = original.clone();
        let mut rows: Vec<_> = node.bindings.iter().map(|id| plan.binding(id)).collect();
        rows.insert(if first { 0 } else { rows.len() }, literal);
        plan.nodes.to_mut()[index].bindings = exact_plan::BindingsRange {
            start: plan.bindings.len() as u32,
            len: rows.len() as u32,
        };
        plan.bindings.to_mut().extend(rows);
        let wire = Plan::decode(&plan.encode()).unwrap();
        let mut links = exact_core_link::DYNAMIC;
        links.property_mask |= exact_core_plan::CONTROLS;
        for reader in [exact_core_link::DYNAMIC, links] {
            let key = "style-binding.duplicate-computed";
            let mut sites = Vec::new();
            let missing = reader
                .admit_with_binding_sites(&wire, |id, reason| {
                    if reason == key {
                        sites.push(id);
                    }
                })
                .unwrap()
                .missing;
            assert_eq!(missing.get(key), Some(&1), "{first}: {missing:?}");
            assert_eq!(sites.len(), 1);
            let writer = wire.binding(sites[0]);
            assert!(selected(&writer));
            assert!(exact_core_plan::literal_value(&wire, &writer).is_none());
        }
    }
}

#[test]
fn grid_column_links_cover_unattached_binding_rows() {
    let mut plan = compile(include_str!("../fixtures/grid-columns.contract"));
    for node in plan.nodes.to_mut() {
        node.bindings.len = 0;
    }
    let wire = Plan::decode(&plan.encode()).unwrap();
    assert!(admit(&wire).unwrap().missing.is_empty());
    assert_eq!(exact_core_plan::grid_style_links(&wire), (true, true));
}

#[test]
fn grid_column_choices_need_automatic_placement() {
    for (placement, count) in [
        (r#"grid-column="span 2""#, 4097),
        (r#"grid-row="span 2""#, 1),
    ] {
        let children = format!("      view {placement} height=1\n").repeat(count);
        let source = format!(
            "component App:\n  state wide = true\n  view:\n    view display=\"grid\" grid-template-columns=(wide ? \"repeat(4, 1fr)\" : \"repeat(2, 1fr)\"):\n{children}"
        );
        let plan = compile(&source);
        let missing = admit(&plan).unwrap().missing;
        assert_eq!(
            missing.get("style-binding.computed"),
            Some(&1),
            "{missing:?}"
        );
        if count == 1 {
            assert_refused_with_controls(&plan);
        }
    }
}

#[test]
fn grid_column_choices_bound_rows_by_the_fewest_columns() {
    let children = "      view height=1\n".repeat(exact_core::layout_seam::GRID_TRACK_LIMIT + 1);
    for (yes, no, refused) in [
        ("1fr", "1fr 1fr 1fr", true),
        ("1fr 1fr 1fr", "1fr", true),
        ("repeat(2, 1fr)", "1fr 1fr 1fr", false),
    ] {
        let source = format!(
            "component App:\n  state wide = false\n  view:\n    view display=\"grid\" grid-template-columns=(wide ? \"{yes}\" : \"{no}\"):\n{children}"
        );
        let missing = admit(&compile(&source)).unwrap().missing;
        if refused {
            assert_eq!(
                missing.get("layout.grid-track-limit"),
                Some(&1),
                "{missing:?}"
            );
        } else {
            assert!(missing.is_empty(), "{missing:?}");
        }
    }
}
