use exact_plan::{ActionsId, Plan, SlotsId, Value};
#[test]
fn selected_bodies_boot_and_refuse_a_foreign_body() {
    let p = contract::compile(include_str!("fixtures/state.contract")).unwrap();
    let bytes = p.encode();
    let p = Plan::decode(&bytes).unwrap();
    let links = exact_core_link::emit(&p).unwrap();
    if let Some(path) = std::env::var_os("EXACT_CORE_LINK_OUTPUT") {
        let dir = std::path::Path::new(&path);
        assert!(dir.is_dir());
        std::fs::write(dir.join("body.expr"), &links).unwrap();
        std::fs::write(dir.join("state.plan"), bytes).unwrap();
    }
    assert!(links.contains("calls::to_string"));
    assert_eq!(links, include_str!("fixtures/body.expr"));
    let mut linked = exact_core_plan::boot_selected(
        &p,
        7,
        Default::default(),
        "/",
        0.,
        include!("fixtures/body.expr").in_column(exact_core_plan::StyleColumn::Web),
    )
    .unwrap();
    linked.action(ActionsId(0), &[]).unwrap();
    assert_eq!(linked.slot(SlotsId(1)), Some(&Value::str("3")));
    assert_eq!(linked.reader().node_at(0).unwrap().text, "3");
    let other =
        contract::compile("component App\n  state n = 7\n  view\n    text n.toString()\n").unwrap();
    assert!(exact_core_plan::boot_selected(
        &other,
        7,
        Default::default(),
        "/",
        0.,
        include!("fixtures/body.expr").in_column(exact_core_plan::StyleColumn::Web)
    )
    .err()
    .unwrap()
    .contains("evaluator.body-unlinked"));
}

#[test]
fn unselected_data_refuses_a_plan_with_sources_before_boot() {
    let plan = contract::compile(include_str!("fixtures/products/source.contract")).unwrap();
    let result = exact_core_plan::boot_product::<false>(
        &plan,
        7,
        Default::default(),
        "/",
        0.,
        include!("fixtures/body.expr").in_column(exact_core_plan::StyleColumn::Web),
    );
    assert!(result
        .err()
        .is_some_and(|e| e.contains("resources.unlinked")));
}

#[test]
fn a_product_without_sources_reads_an_unissued_mutation() {
    let plan = contract::compile(
        "component App\n  mutation saved as shape string\n  view\n    text `${pending(saved)} ${failed(saved)}`\n",
    )
    .unwrap();
    let linked = exact_core_plan::boot_product::<false>(
        &plan,
        7,
        Default::default(),
        "/",
        0.,
        exact_core_link::DYNAMIC.in_column(exact_core_plan::StyleColumn::Web),
    )
    .unwrap();
    assert_eq!(linked.reader().node_at(0).unwrap().text, "false false");
}

/// A direct-slot alias and a literal text take paths that do not run the
/// evaluator; each still refuses a body the product did not link.
#[test]
fn an_alias_and_a_literal_absent_from_the_links_are_refused() {
    let fixture = include_str!("fixtures/state.contract");
    assert_eq!(fixture.matches("  action refresh").count(), 1);
    assert_eq!(fixture.matches("  view\n    text label\n").count(), 1);
    let alias = fixture.replace("  action refresh", "  derive copy = n\n  action refresh");
    let literal = fixture.replace(
        "  view\n    text label\n",
        "  view\n    view\n      text label\n      text \"literal\"\n",
    );
    for source in [alias, literal] {
        let p = contract::compile(&source).unwrap();
        assert!(exact_core_link::admit(&p).unwrap().missing.is_empty());
        exact_core_link::boot(&p, 1, Default::default()).unwrap();
        let mut links = include!("fixtures/body.expr");
        links.layout = exact_core_plan::needs_layout(&p)
            .then_some(exact_core_layout::driver_all_without_inline);
        let refused = exact_core_plan::boot_selected(
            &p,
            7,
            Default::default(),
            "/",
            0.,
            links.in_column(exact_core_plan::StyleColumn::Web),
        )
        .err()
        .unwrap();
        assert!(refused.contains("evaluator.body-unlinked"), "{refused}");
    }
}

/// Every plan selects the narrowest LLP 1186 driver it needs (block, flex, buttons, grid)
/// without linking the inline text shaper, and lays out identically to `driver_all_without_inline`.
/// A plan whose only solver is grid selects grid alone, and a display bound to an
/// expression selects the solvers its alternatives name.
#[test]
fn plans_select_the_narrowest_delegated_driver_without_inline() {
    type Driver = exact_core::layout_seam::LayoutDriverFactory;
    let shipped: [(&str, &str, Driver); 5] = [
        (
            include_str!("fixtures/products/flex.contract"),
            "exact_core_layout::driver_flex_without_inline",
            exact_core_layout::driver_flex_without_inline,
        ),
        (
            include_str!("fixtures/products/grid.contract"),
            "exact_core_layout::driver_grid_without_inline",
            exact_core_layout::driver_grid_without_inline,
        ),
        (
            include_str!("fixtures/products/scroll.contract"),
            "exact_core_layout::driver_block_without_inline",
            exact_core_layout::driver_block_without_inline,
        ),
        (
            include_str!("fixtures/products/style.contract"),
            "exact_core_layout::driver_block_without_inline",
            exact_core_layout::driver_block_without_inline,
        ),
        // A text marked as a grid is a measured leaf: its display names no solver.
        (
            include_str!("fixtures/products/textgrid.contract"),
            "exact_core_layout::driver_block_without_inline",
            exact_core_layout::driver_block_without_inline,
        ),
    ];
    for (source, expected, driver) in shipped {
        let p = contract::compile(source).unwrap();
        let p = Plan::decode(&p.encode()).unwrap();
        let links = exact_core_link::emit(&p).unwrap();
        assert!(links.contains(expected), "{source}: {links}");
        let frames = |layout: Driver| {
            let mut links = exact_core_link::DYNAMIC;
            links.layout = Some(layout);
            let session = exact_core_plan::boot_selected(
                &p,
                7,
                Default::default(),
                "/",
                0.,
                links.in_column(exact_core_plan::StyleColumn::Web),
            )
            .ok()?;
            let reader = session.reader();
            let frames = (0..).map_while(|at| reader.node_at(at));
            Some(
                frames
                    .map(|n| format!("{:?}", n.layout))
                    .collect::<Vec<_>>(),
            )
        };
        let full = frames(exact_core_layout::driver_all_without_inline).unwrap();
        assert!(
            full.iter().any(|f| f != "None"),
            "{source} lays nothing out"
        );
        assert_eq!(frames(driver), Some(full.clone()), "{expected}");
        if !expected.ends_with("driver_block_without_inline") {
            // Seed: the block driver alone refuses the flex or grid container.
            assert_ne!(
                frames(exact_core_layout::driver_block_without_inline),
                Some(full)
            );
        }
    }
}

/// A display bound to a slot whose values are `flex` and `none` names the flex solver
/// and no other. Admission refuses the binding today (`style-binding.computed`), so no
/// product is built from it; the selection is read directly.
#[test]
fn a_display_bound_to_an_expression_selects_the_solvers_its_forms_name() {
    let p = contract::compile(include_str!("fixtures/choice.contract")).unwrap();
    let p = Plan::decode(&p.encode()).unwrap();
    let forms = exact_core_plan::display_forms(&p).unwrap();
    assert_eq!(forms.into_iter().collect::<Vec<_>>(), ["flex", "none"]);
    assert_eq!(
        exact_core_link::layout_link(&p),
        "Some(exact_core_layout::driver_flex_without_inline)"
    );
    let refused = exact_core_link::emit(&p).unwrap_err();
    assert!(refused.contains("style-binding.computed"), "{refused}");
}

/// Unlinked layout (`layout: None`) refuses any plan with nodes.
#[test]
fn unlinked_layout_refuses_any_plan_with_nodes() {
    let p = contract::compile(include_str!("fixtures/products/style.contract")).unwrap();
    let p = Plan::decode(&p.encode()).unwrap();
    let links = exact_core_plan::Links {
        layout: None,
        ..exact_core_link::DYNAMIC
    };
    let missing = links.admit(&p).unwrap().missing;
    assert_eq!(
        missing.get("layout.container-unlinked"),
        Some(&1),
        "{missing:?}"
    );
}

/// Kept rows are selected by a keyed region alone.
#[test]
fn only_a_keyed_plan_selects_kept_rows() {
    let cases = [
        (
            "branch",
            include_str!("fixtures/products/branch.contract"),
            include_str!("fixtures/products/branch.expr"),
            false,
        ),
        (
            "keyed",
            include_str!("fixtures/products/keyed.contract"),
            include_str!("fixtures/products/keyed.expr"),
            true,
        ),
        (
            "textgrid",
            include_str!("fixtures/products/textgrid.contract"),
            include_str!("fixtures/products/textgrid.expr"),
            false,
        ),
    ];
    for (name, source, fixture, keyed) in cases {
        let p = contract::compile(source).unwrap();
        let links = exact_core_link::emit(&p).unwrap();
        if let Some(dir) = std::env::var_os("EXACT_CORE_LINK_OUTPUT") {
            std::fs::write(
                std::path::Path::new(&dir).join(format!("{name}.expr")),
                &links,
            )
            .unwrap();
        }
        assert_eq!(links, fixture, "{name}: regenerate the fixture");
        assert_eq!(links.contains("KEYED_REGIONS"), keyed, "{name}: {links}");
    }
    let branch = contract::compile(cases[0].1).unwrap();
    let links = include!("fixtures/products/branch.expr");
    assert!(links.regions.is_some_and(|r| r.kept.is_none()));
    let mut s = exact_core_plan::boot_selected(
        &branch,
        7,
        Default::default(),
        "/",
        0.,
        links.in_column(exact_core_plan::StyleColumn::Web),
    )
    .unwrap();
    assert_eq!(s.reader().node_at(1).unwrap().text, "shown");
    s.action(ActionsId(0), &[]).unwrap();
    assert!(s.reader().node_at(1).is_none());
    let keyed = contract::compile(cases[1].1).unwrap();
    let links = include!("fixtures/products/keyed.expr");
    assert!(links.regions.is_some_and(|r| r.kept.is_some()));
    let mut s = exact_core_plan::boot_selected(
        &keyed,
        7,
        Default::default(),
        "/",
        0.,
        links.in_column(exact_core_plan::StyleColumn::Web),
    )
    .unwrap();
    s.action(ActionsId(0), &[]).unwrap();
    let reader = s.reader();
    assert!((0..4).any(|i| reader.node_at(i).is_some_and(|n| n.text == "c")));
}

/// The carried columns' link is named by a plan that sets a carried property and by no
/// other: every product fixture without one emits none, and a product built without the
/// link refuses the plan before boot.
#[test]
fn only_a_plan_with_a_carried_property_selects_the_columns() {
    let carried = include_str!("fixtures/products/carried.contract");
    let p = contract::compile(carried).unwrap();
    let links = exact_core_link::emit(&p).unwrap();
    if let Some(dir) = std::env::var_os("EXACT_CORE_LINK_OUTPUT") {
        std::fs::write(std::path::Path::new(&dir).join("carried.expr"), &links).unwrap();
    }
    assert_eq!(
        links,
        include_str!("fixtures/products/carried.expr"),
        "regenerate the fixture"
    );
    assert!(links.contains("columns: Some(&exact_core_plan::COLUMNS)"));
    for (name, source) in [
        ("state", include_str!("fixtures/state.contract")),
        ("colour", include_str!("fixtures/colour.contract")),
        ("branch", include_str!("fixtures/products/branch.contract")),
        ("fetch", include_str!("fixtures/products/fetch.contract")),
        ("field", include_str!("fixtures/products/field.contract")),
        ("flex", include_str!("fixtures/products/flex.contract")),
        ("grid", include_str!("fixtures/products/grid.contract")),
        ("keyed", include_str!("fixtures/products/keyed.contract")),
        ("link", include_str!("fixtures/products/link.contract")),
        ("scroll", include_str!("fixtures/products/scroll.contract")),
        ("source", include_str!("fixtures/products/source.contract")),
        ("style", include_str!("fixtures/products/style.contract")),
        (
            "textgrid",
            include_str!("fixtures/products/textgrid.contract"),
        ),
    ] {
        let plan = contract::compile(source).unwrap();
        let emitted = exact_core_link::emit(&plan).unwrap();
        assert!(emitted.contains("columns: None"), "{name}: {emitted}");
    }
    // The product's own links boot the plan and hold the bound column.
    let links =
        include!("fixtures/products/carried.expr").in_column(exact_core_plan::StyleColumn::Web);
    let mut s = exact_core_plan::boot_selected(&p, 7, Default::default(), "/", 0., links).unwrap();
    let held = |s: &exact_core_plan::Session<'_>| {
        let node = s.reader().node_at(1).unwrap();
        format!("{:?}", node.properties.carried().unwrap().rows())
    };
    let before = held(&s);
    s.action(ActionsId(0), &[]).unwrap();
    assert_ne!(held(&s), before);
    // Without the link the plan is refused by its key.
    let unlinked = exact_core_plan::Links {
        columns: None,
        ..links
    };
    let missing: Vec<_> = unlinked.admit(&p).unwrap().missing.into_keys().collect();
    assert_eq!(
        missing,
        ["prop.accessibilityBusy", "prop.accessibilityKeyShortcuts"]
    );
    assert!(exact_core_plan::boot_selected(&p, 7, Default::default(), "/", 0., unlinked).is_err());
}

/// A navigation tab's panel in a plan that sets no carried property is admitted as it was
/// before the columns: the product is emitted with no column link, boots and mounts the
/// panel. The same panel beside a carried property is refused by its key, at admission
/// and at emission.
#[test]
fn a_tab_panel_without_a_carried_property_is_emitted_and_mounts() {
    let panel = |carried: &str| {
        let source = format!("component App\n  view\n    view navigationKey=\"k\" navigationBack=\"back\"\n      view role=\"tabpanel\"{carried}\n        text \"panel\"\n");
        contract::compile(&source).unwrap()
    };
    let plain = panel("");
    assert!(!exact_core_plan::needs_columns(&plain));
    let missing = exact_core_link::admit(&plain).unwrap().missing;
    assert!(missing.is_empty(), "{missing:?}");
    let links = exact_core_link::emit(&plain).unwrap();
    assert!(links.contains("columns: None"), "{links}");
    let links = exact_core_plan::Links {
        columns: None,
        ..exact_core_link::DYNAMIC.in_column(exact_core_plan::StyleColumn::Web)
    };
    let s = exact_core_plan::boot_selected(&plain, 7, Default::default(), "/", 0., links).unwrap();
    let reader = s.reader();
    assert!((0..reader.len()).any(|i| reader.node_at(i).is_some_and(|n| n.text == "panel")));
    let carried = panel(" aria-busy=true");
    assert!(exact_core_plan::needs_columns(&carried));
    let missing = exact_core_link::admit(&carried).unwrap().missing;
    let keys: Vec<_> = missing.keys().map(String::as_str).collect();
    assert_eq!(keys, ["navigation.tab-panel"]);
    assert!(exact_core_link::emit(&carried).is_err());
}

#[test]
fn data_roots_follow_the_instructions_the_plan_can_run() {
    let inputs = [
        (
            "source",
            include_str!("fixtures/products/source.contract"),
            "READS",
        ),
        (
            "fetch",
            include_str!("fixtures/products/fetch.contract"),
            "READS",
        ),
        (
            "send",
            include_str!("fixtures/products/send.contract"),
            "CALL_SENDS",
        ),
    ];
    for (name, source, root) in inputs.into_iter().chain([(
        "queued",
        include_str!("fixtures/products/queued.contract"),
        "SCHEDULED_HTTP_SENDS",
    )]) {
        let p = contract::compile(source).unwrap();
        let links = exact_core_link::emit(&p).unwrap();
        assert!(links.contains(&format!("data: Some(exact_core_plan::{root})")));
        if let Some(dir) = std::env::var_os("EXACT_CORE_LINK_OUTPUT") {
            std::fs::write(
                std::path::Path::new(&dir).join(format!("{name}.expr")),
                links,
            )
            .unwrap();
        }
    }
    let source = format!(
        "source read(n: number) as shape number\n  url \"https://source.example/answer\"\n\n{}",
        inputs[2].1
    );
    let http = exact_core_link::emit(&contract::compile(&source).unwrap()).unwrap();
    assert!(http.contains("data: Some(exact_core_plan::HTTP_SENDS)"));
}

#[test]
fn an_incompatible_data_link_refuses_a_send_before_the_action_can_run() {
    let plain = include_str!("fixtures/products/send.contract");
    let queued = include_str!("fixtures/products/queued.contract");
    for (source, link, key) in [
        (plain, exact_core_plan::READS, "send.unlinked"),
        (plain, exact_core_plan::HTTP_SENDS, "send.call-unlinked"),
        (
            queued,
            exact_core_plan::HTTP_SENDS,
            "send.schedule-unlinked",
        ),
    ] {
        let plan = contract::compile(source).unwrap();
        let links = exact_core_plan::Links {
            data: Some(link),
            ..exact_core_link::DYNAMIC.in_column(exact_core_plan::StyleColumn::Web)
        };
        let result = exact_core_plan::boot_selected(&plan, 7, Default::default(), "/", 0., links);
        assert!(
            result.err().as_deref().is_some_and(|s| s.contains(key)),
            "{key}"
        );
    }
}

#[test]
fn a_send_refuses_a_mismatched_wire_signature() {
    let plan = contract::compile(include_str!("fixtures/products/send.contract")).unwrap();
    let wrong = plan.slots[0].ty;
    assert_ne!(plan.sources[0].ty, wrong);
    for change_result in [true, false] {
        let mut p = plan.clone();
        if change_result {
            p.sources[0].ty = wrong;
        } else {
            p.sources[0].params.len = 0;
        }
        p.validate().unwrap();
        let missing = exact_core_link::admit(&p).unwrap().missing;
        assert_eq!(missing.get("send.signature"), Some(&1), "{missing:?}");
    }
}

#[test]
fn a_reader_of_a_mutation_failure_selects_its_reply_diagnostic() {
    let source = include_str!("../../../apps/web-fixture/requests/app.contract");
    let plan = contract::compile(source).unwrap();
    let mut links = exact_core_link::DYNAMIC.in_column(exact_core_plan::StyleColumn::Web);
    assert!(links.admit(&plan).unwrap().missing.is_empty());
    assert!(exact_core_link::emit(&plan)
        .unwrap()
        .contains("exact_core_fetch::FAILURE_RECORDS"));
    links.fetches = Some(exact_core_fetch::FETCHES);
    assert!(links
        .admit(&plan)
        .unwrap()
        .missing
        .contains_key("fetches.failure-unlinked"));
}

#[test]
fn a_member_request_selects_its_reconciler() {
    let source = include_str!("../../../apps/web-fixture/src3-items/app.contract");
    let plan = contract::compile(source).unwrap();
    let mut links = exact_core_link::DYNAMIC.in_column(exact_core_plan::StyleColumn::Web);
    assert!(links.admit(&plan).unwrap().missing.is_empty());
    assert!(exact_core_link::emit(&plan)
        .unwrap()
        .contains(".with_members()"));
    links.data = Some(exact_core_plan::READS);
    assert!(links
        .admit(&plan)
        .unwrap()
        .missing
        .contains_key("resources.members-unlinked"));
}
