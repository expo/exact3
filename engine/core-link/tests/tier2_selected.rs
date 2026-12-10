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

#[test]
fn generated_product_emits_immutable_math_table_matching_dynamic_resolve_and_omits_for_hello() {
    use exact_core_layout::math::{eval_table, CalcValue, LengthValue, MathTable};
    use exact_core_plan::{Declaration, StyleValue};

    // P9: hello must emit zero math table and zero `with_math` / `eval_table` references.
    let hello = contract::compile("component App\n  view\n    text \"hello\"\n").unwrap();
    let hello_links = exact_core_link::emit(&hello).unwrap();
    assert!(
        !hello_links.contains("MATH_TABLE") && !hello_links.contains("eval_table"),
        "hello must link zero math table code: {hello_links}"
    );

    // Plan authoring CSS math functions (`min()`, `clamp()`, viewport units, safe-area `env()`).
    let plan = contract::compile(
        "component App\n  view\n    view width=\"min(100px, 50vw)\" padding-left=\"clamp(8px, 4vw, 24px)\" margin-top=\"max(12px, 2vh)\" min-width=\"calc(50% - 10px + 2vw)\"\n      text \"Math\"\n",
    )
    .unwrap();
    let emitted = exact_core_link::emit(&plan).unwrap();
    assert!(
        emitted.contains("math: Some(|d|")
            && emitted.contains("MATH_TABLE")
            && emitted.contains("exact_core_layout::math::eval_table(MATH_TABLE"),
        "generated product must emit static MathTable resolver: {emitted}"
    );
    assert!(
        emitted.contains("Set(Math(1))")
            && emitted.contains("Set(Math(2))")
            && emitted.contains("Set(Math(3))")
            && emitted.contains("Set(Math(4))"),
        "math expressions must be re-indexed densely 1..=k: {emitted}"
    );

    // Collect the dynamic StyleValue::Math IDs for each binding and build the static table.
    let mut dynamic_ids = Vec::new();
    for b in plan.bindings.iter() {
        if b.kind != exact_plan::BindingKind::Style {
            continue;
        }
        let Some(v) = exact_core_plan::literal_value(&plan, &b) else {
            continue;
        };
        if let Some(Declaration::Set(StyleValue::Math(id))) =
            exact_core_link::parse_style(&plan, &b, &v)
        {
            if !dynamic_ids.contains(&id) {
                dynamic_ids.push(id);
            }
        }
    }
    assert_eq!(
        dynamic_ids.len(),
        4,
        "expected 4 distinct math expressions in test plan"
    );

    let (roots, ops) =
        exact_core_link::build_math_table(&dynamic_ids).expect("lower all math expressions");
    let roots_static: &'static [u16] = Box::leak(roots.into_boxed_slice());
    let ops_static: &'static [exact_core_layout::math::MathOp] = Box::leak(ops.into_boxed_slice());
    let table = MathTable {
        roots: roots_static,
        ops: ops_static,
    };

    // Exact parity against dynamic `exact_core_link::resolve_math` across multiple viewports,
    // safe-area insets, and signed/unsigned modes.
    let viewports = [
        [120.0, 400.0],
        [320.0, 640.0],
        [800.0, 900.0],
        [1440.0, 900.0],
    ];
    let safe_areas = [[0.0, 0.0, 0.0, 0.0], [47.0, 0.0, 34.0, 0.0]];
    for (idx, &dyn_id) in dynamic_ids.iter().enumerate() {
        let local_id = (idx + 1) as u32;
        for vp in viewports {
            for safe in safe_areas {
                for signed in [false, true] {
                    let mut dyn_calcs: Vec<CalcValue> = Vec::new();
                    let mut static_calcs: Vec<CalcValue> = Vec::new();
                    let dyn_val =
                        exact_core_link::resolve_math(dyn_id, safe, vp, signed, &mut |c| {
                            let id = exact_core_layout::math::CalcId(dyn_calcs.len() as u32);
                            dyn_calcs.push(c);
                            id
                        });
                    let static_val = eval_table(&table, local_id, safe, vp, signed, &mut |c| {
                        let id = exact_core_layout::math::CalcId(static_calcs.len() as u32);
                        static_calcs.push(c);
                        id
                    });
                    assert_eq!(
                        static_val, dyn_val,
                        "mismatch for expr #{local_id} (dyn={dyn_id}) vp={vp:?} safe={safe:?} signed={signed}"
                    );
                    assert_eq!(
                        static_calcs, dyn_calcs,
                        "interned CalcValue mismatch for expr #{local_id} vp={vp:?}"
                    );
                    // Spot check concrete values on first two expressions:
                    if local_id == 1 && !signed {
                        // min(100px, 50vw)
                        let expected = 100.0f32.min(vp[0] * 0.5);
                        assert_eq!(static_val, Some(LengthValue::Px(expected)));
                    }
                    if local_id == 2 && !signed {
                        // clamp(8px, 4vw, 24px) — evaluated in f64 then narrowed to f32
                        let expected = (f64::from(vp[0]) * 4.0 / 100.0).clamp(8.0, 24.0) as f32;
                        assert_eq!(static_val, Some(LengthValue::Px(expected)));
                    }
                }
            }
        }
    }

    // Seeded W1 refusal: out-of-range id returns None rather than panicking.
    let mut unused = Vec::new();
    assert_eq!(
        eval_table(&table, 0, [0.0; 4], [320.0, 640.0], false, &mut |c| {
            let id = exact_core_layout::math::CalcId(unused.len() as u32);
            unused.push(c);
            id
        }),
        None
    );
    assert_eq!(
        eval_table(&table, 99, [0.0; 4], [320.0, 640.0], false, &mut |c| {
            let id = exact_core_layout::math::CalcId(unused.len() as u32);
            unused.push(c);
            id
        }),
        None
    );
}
