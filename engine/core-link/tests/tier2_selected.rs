//! Per-plan Tier-2 driver selection and shared Tier-2 promotion checks (`LLP 1236.000` D1).

#[test]
fn emit_tier2_selects_per_plan_solver_driver_and_shared_predicate_matches() {
    // Block-only Tier-2 plan must select `driver_block_tier2` (NOT `driver_all_tier2`).
    let block_tier2 = contract::compile(
        "component App\n  view\n    text \"Balanced headline\" text-wrap=\"balance\"\n",
    )
    .unwrap();
    assert!(exact_core_link::needs_tier2_text(&block_tier2));
    let block_links = exact_core_link::emit_tier2(&block_tier2).unwrap();
    assert!(
        block_links.contains("exact_core_layout::driver_block_tier2"),
        "{block_links}"
    );
    assert!(
        !block_links.contains("driver_all_tier2"),
        "block-only Tier-2 plan must not link flex/grid/buttons: {block_links}"
    );
    assert!(
        block_links.contains("exact_core_layout::with_typography"),
        "text-wrap: balance selects typography link: {block_links}"
    );

    // Grid Tier-2 plan selects `driver_grid_tier2` + `templates::install(driver, rows)` (no factory!).
    let grid_tier2 = contract::compile(
        "component App\n  view\n    view display=\"grid\" grid-template-columns=\"120px 1fr\"\n      text \"Left\" text-wrap=\"balance\"\n      text \"Right\"\n",
    )
    .unwrap();
    assert!(exact_core_link::needs_tier2_text(&grid_tier2));
    let grid_links = exact_core_link::emit_tier2(&grid_tier2).unwrap();
    assert!(
        grid_links.contains("exact_core_layout::driver_grid_tier2"),
        "{grid_links}"
    );
    assert!(
        grid_links.contains("configure: |p, driver|"),
        "{grid_links}"
    );
    assert!(
        grid_links.contains("templates::install(driver, rows)"),
        "{grid_links}"
    );

    // Bound `text-wrap=(bal ? "balance" : "auto")` compiles, admits, and emits cleanly.
    let bound_wrap = contract::compile(
        "component App\n  state bal = true\n  view\n    text \"Headline\" text-wrap=(bal ? \"balance\" : \"auto\")\n",
    )
    .unwrap();
    assert!(exact_core_link::needs_tier2_text(&bound_wrap));
    let bound_links = exact_core_link::emit_tier2(&bound_wrap).unwrap();
    assert!(bound_links.contains("driver_block_tier2"), "{bound_links}");
    assert!(bound_links.contains("Keyword(1)"), "{bound_links}");
    assert!(bound_links.contains("Keyword(0)"), "{bound_links}");

    // Tier-1 emit stays untouched (`driver_block_without_inline`, zero `driver_*_tier2`).
    let plain = contract::compile("component App\n  view\n    text \"hello\"\n").unwrap();
    assert!(!exact_core_link::needs_tier2_text(&plain));
    let plain_links = exact_core_link::emit(&plain).unwrap();
    assert!(plain_links.contains("driver_block_without_inline"));
    assert!(!plain_links.contains("_tier2"));
}
