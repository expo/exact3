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
        include!("fixtures/body.expr"),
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
        include!("fixtures/body.expr")
    )
    .err()
    .unwrap()
    .contains("unlinked Contract body"));
}

/// A direct-slot alias and a literal text take paths that do not run the
/// evaluator; each still refuses a body the product did not link.
#[test]
fn an_alias_and_a_literal_absent_from_the_links_are_refused() {
    let fixture = include_str!("fixtures/state.contract");
    let alias = fixture.replace("  action refresh", "  derive copy = n\n  action refresh");
    let literal = fixture.replace(
        "  view\n    text label\n",
        "  view\n    view\n      text label\n      text \"literal\"\n",
    );
    for source in [alias, literal] {
        let p = contract::compile(&source).unwrap();
        assert!(exact_core_plan::admit(&p).unwrap().missing.is_empty());
        exact_core_plan::boot(&p, 1, Default::default()).unwrap();
        let refused = exact_core_plan::boot_selected(
            &p,
            7,
            Default::default(),
            "/",
            0.,
            include!("fixtures/body.expr"),
        )
        .err()
        .unwrap();
        assert!(refused.contains("unlinked Contract body"), "{refused}");
    }
}

/// The release example that boots the state-only fixture links no keyed
/// region code: no panic location of `engine/core-regions` is in it, while
/// the session's own (the control) is. `cargo test --release` builds it.
#[test]
fn the_state_only_example_links_no_region_code() {
    if cfg!(debug_assertions) {
        return;
    }
    let deps = std::env::current_exe().unwrap();
    let exe = deps
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("examples/selected_state");
    let bytes = std::fs::read(&exe).unwrap_or_else(|e| panic!("{}: {e}", exe.display()));
    let has = |text: &str| bytes.windows(text.len()).any(|w| w == text.as_bytes());
    assert!(
        has("engine/core-plan/src/state.rs"),
        "the control is linked"
    );
    assert!(
        !has("engine/core-regions/src/"),
        "keyed region code is linked"
    );
}
