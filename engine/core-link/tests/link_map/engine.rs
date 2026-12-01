//! Engine products link only what their plan selects.
use super::*;

/// Count both projections through the engine entry. Adding the style links to Hello
/// must make the very same checks refuse every added family.
#[test]
#[ignore = "links release engine products"]
fn an_engine_links_only_the_fields_its_plan_selects() {
    let style_fields: &[&[&str]] = &[
        &["exact_core_engine", "border", "paint"],
        &["exact_core", "layout_seam", "read_border"],
        &["exact_core_plan", "computed", "control_ancestors"],
        &["exact_core_plan", "baked", "mount_operands"],
    ];
    let words = &["exact_core_plan", "translate", "first_word"][..];
    let mismatches = |map: &Map, styled: bool| {
        style_fields
            .iter()
            .map(|&path| (path, styled))
            .chain([(words, false)])
            .filter_map(|(path, needed)| {
                let bytes = map.family(path);
                ((bytes != 0) != needed).then_some((path, bytes))
            })
            .collect::<Vec<_>>()
    };
    for (name, styled, routed) in [
        ("adapter_hello", false, false),
        ("adapter_colour", true, false),
        ("adapter_route", false, true),
    ] {
        let map = product_in("exact-core-engine", name, &[]);
        let failed = mismatches(&map, styled);
        assert!(failed.is_empty(), "{name}: {failed:?}");
        assert_eq!(
            map.family(&["exact_location", "declared"]) != 0,
            routed,
            "{name}"
        );
        assert_eq!(column_types(&map), 0, "{name}");
    }
    let seed = product_in("exact-core-engine", "seed_adapter_hello_styles", &[]);
    let failed = mismatches(&seed, false);
    assert_eq!(failed.len(), style_fields.len() + 1, "Hello: {failed:?}");
}

/// The positive control changes only the product selection.
#[test]
#[ignore = "links release products and reads their maps"]
fn list_code_is_absent_from_hello_and_the_styled_product() {
    let check = |name: &str, map: &Map, selected: bool| {
        let bytes = map
            .sections
            .iter()
            .filter(|s| {
                s.of(&["exact_core_plan", "lists"])
                    || s.of(&["exact_core_plan", "state", "list"])
                    || s.of(&["exact_runner", "instance", "collection"])
                    || [
                        "15exact_core_plan5lists",
                        "15exact_core_plan5state4list",
                        "12exact_runner8instance10collection",
                        "13scroll_window",
                        "13report_window",
                        "15window_position",
                        "16rearm_window_end",
                        "4Trap10constraint",
                        "9SizeIndex",
                    ]
                    .iter()
                    .any(|name| s.name.contains(name))
            })
            .map(|s| s.size)
            .sum::<u64>();
        let comparison = map
            .sections
            .iter()
            .filter(|s| {
                ["less", "ordered"].iter().any(|handler| {
                    s.of(&["exact_core_eval", "expressions", handler])
                        || s.name.contains(&format!(
                            "15exact_core_eval11expressions{}{handler}",
                            handler.len()
                        ))
                })
            })
            .map(|s| s.size)
            .sum::<u64>();
        println!(
            "{name}: {} bytes including {comparison} shared comparison bytes (Lt and ordered)",
            bytes + comparison
        );
        if name == "adapter_list" {
            assert!(comparison > 0, "the selected end handler uses Lt");
        }
        assert_eq!(bytes != 0, selected, "{name}: {bytes}");
    };
    for (name, selected) in [
        ("adapter_hello", false),
        ("adapter_colour", false),
        ("seed_adapter_hello_list", true),
        ("adapter_list", true),
    ] {
        check(name, &product_in("exact-core-engine", name, &[]), selected);
    }
    for p in PRODUCTS
        .iter()
        .filter(|p| matches!(p.name, "keyed" | "carried"))
    {
        let name = format!("product_{}", p.name);
        check(&name, &product(&name, &plan(p.contract).encode()), false);
    }
}
