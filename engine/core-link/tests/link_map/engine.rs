//! Engine products link only what their plan selects.
use super::*;

#[test]
#[ignore = "links release engine products"]
fn a_bound_scroll_view_without_lists_omits_cell_padding() {
    let scroll = product_in("exact-core-products", "adapter_bound_scroll", &[]);
    let list = product_in("exact-core-products", "adapter_list", &[]);
    let ports = &["exact_core_plan", "sites", "horizontal_ports"];
    let padding = &["exact_core_plan", "lists", "cells", "pads_rows"];
    assert_ne!(scroll.family(ports), 0);
    assert_ne!(list.family(padding), 0);
    assert_eq!(list.family(ports), 0);
    assert_eq!(scroll.family(padding), 0);
}

/// Count both projections through the engine entry. Adding the style links to Hello
/// must make the very same checks refuse every added family. The named text styles are
/// held by the product whose plan names one and by Hello with their link added, and by
/// no other.
#[test]
#[ignore = "links release engine products"]
fn an_engine_links_only_the_fields_its_plan_selects() {
    let style_fields: &[&[&str]] = &[
        &["exact_core_engine", "border", "paint"],
        &["exact_core", "layout_seam", "read_border"],
        &["exact_core_plan", "computed", "control_ancestors"],
        &["exact_core_plan", "baked", "mount_operands"],
        &["exact_core_plan", "code", "domain"],
    ];
    let words = &["exact_core_plan", "translate", "first_word"][..];
    let grid_guard = &["exact_core_plan", "style_selection", "grid_guard_in_scope"][..];
    let choice = &["exact_core_plan", "code", "string_choice"][..];
    let block = &["exact_core_plan", "style_selection", "unsupported_blocks"][..];
    let option = &["exact_core_plan", "code", "domain", "optional_display"][..];
    let token = &["exact_core_plan", "theme", "any_token"][..];
    let seed = product_in("exact-core-products", "seed_adapter_hello_styles", &[]);
    assert_ne!(offset_bytes(&seed), 0, "missing seeded offset proof");
    for item in ["covers", "record"] {
        assert!(
            seed.sections
                .iter()
                .any(|s| s.names_item("OffsetBases") && s.names_item(item)),
            "missing seeded OffsetBases::{item}"
        );
    }
    // A boolean block panel shares the string choice with grid templates.
    for path in style_fields
        .iter()
        .copied()
        .chain([words, choice, block, token])
    {
        assert_ne!(seed.family(path), 0, "seed lacks {path:?}");
    }
    for path in [grid_guard, option] {
        assert_eq!(seed.family(path), 0, "seed retains {path:?}");
    }
    assert_ne!(named_styles(&seed), 0, "Hello: the named text styles");
    let matched = product_in("exact-core-products", "adapter_block_option", &[]);
    for path in [block, option] {
        assert_ne!(matched.family(path), 0, "option panel lacks {path:?}");
    }
    // The product that names a text style has scalar styles: it is held to the named
    // family, and not to the fields a styled product selects.
    let mut named_counts = Vec::new();
    for (name, styled, routed, named) in [
        ("adapter_hello", Some(false), false, false),
        ("adapter_colour", Some(true), false, false),
        ("adapter_route", Some(false), true, false),
        ("adapter_named", None, false, true),
    ] {
        let map = product_in("exact-core-products", name, &[]);
        assert_eq!(map.family(&["exact_core_plan", "visibility"]), 0, "{name}");
        assert_eq!(
            offset_bytes(&map),
            0,
            "{name} holds the relative offset proof"
        );
        for path in [block, option, grid_guard, choice, words] {
            assert_eq!(map.family(path), 0, "{name} retains {path:?}");
        }
        if name == "adapter_colour" {
            assert_eq!(map.family(token), 0, "{name} has no themed display");
        }
        if let Some(styled) = styled {
            for path in style_fields {
                assert_eq!(map.family(path) != 0, styled, "{name}: {path:?}");
            }
        }
        for item in [
            "bound_overflows",
            "horizontal_ports",
            "horizontal_port",
            "scrolls_right",
            "frame_height",
        ] {
            assert_eq!(
                map.family(&["exact_core_plan", "sites", item]),
                0,
                "{name} links {item}"
            );
        }
        assert_eq!(
            map.family(&["exact_location", "declared"]) != 0,
            routed,
            "{name}"
        );
        assert_eq!(column_types(&map), 0, "{name}");
        assert_eq!(
            map.family(&["exact_core_plan", "lists", "fallback_eager"]),
            0,
            "{name} has no virtual list"
        );
        assert_eq!(
            map.family(&["exact_core_plan", "state", "root_font"]),
            0,
            "{name}"
        );
        let bytes = named_styles(&map);
        println!("{name}: {bytes} bytes of the named text styles");
        named_counts.push((name, bytes, named));
        if named {
            let lacks = lacking(&map);
            assert!(lacks.is_empty(), "{name} lacks {lacks:?}");
        }
    }
    for (name, bytes, named) in named_counts {
        assert_eq!(bytes != 0, named, "{name}: {bytes}");
    }
    // The seeded product selects property words but has no regional descriptions.
    for item in ["conditional_scope", "mount"] {
        assert_eq!(seed.family(&["exact_core_plan", "tags", item]), 0, "{item}");
    }
}

fn offset_bytes(map: &Map) -> u64 {
    map.sections
        .iter()
        .filter(|s| {
            s.names_item("OffsetBases")
                || s.names_item("offset_input")
                || s.names_item("offset_values")
                || s.names_item("definite_root_height")
        })
        .map(|s| s.size)
        .sum()
}

/// The work of a named text style, by an item each part is known by: the name lookup,
/// the reader with its rows, a mark in the set of named boxes with its growth and its
/// journal entry, the undo of a mark and the walk at a change of body. The product that
/// names a style holds every one, so the count that reads zero elsewhere is a count of
/// each.
const NAMED_WORK: [&str; 6] = ["id", "start", "ROWS", "mark", "toggle", "restyle"];

fn lacking(map: &Map) -> Vec<&'static str> {
    let held = |item: &&str| {
        let mut of = map.sections.iter().filter(|s| names_a_named_style(s));
        of.any(|s| s.names_item(item))
    };
    NAMED_WORK.into_iter().filter(|i| !held(i)).collect()
}

/// A symbol is counted where its path is the module's and where it only names an item of
/// it: a generic made for the set, which the path gives to the allocator. It is counted
/// too where it reaches the module by a back-reference alone, as the compiler's own name
/// for the release of a pair of a style value and the set does.
#[test]
fn the_named_styles_count_every_symbol_that_names_their_module() {
    let section = |name: &str| Section {
        path: symbol_path(name).unwrap(),
        object: "exact_core".into(),
        name: format!("__R{name}"),
        size: 1,
    };
    for (symbol, counted) in resolved::BACK_REFERENCED {
        let read = section(&symbol[2..]);
        assert_eq!(names_a_named_style(&read), counted, "{symbol}");
    }
    let named = "NtNtCs1_10exact_core8style_ir5named";
    for (symbol, counted) in [
        (format!("NvNv{named}2id"), true),
        (format!("NvMs_{named}NtB4_4Held6toggle"), true),
        (format!("Nv{named}4ROWS"), true),
        (
            format!(
                "INvNtCs2_4core3ptr13drop_in_placeINtNtCs3_5alloc5boxed3BoxNt{named}4HeldEEB1_"
            ),
            true,
        ),
        (
            "NvNtNtCs1_10exact_core8style_ir5range9font_size".to_owned(),
            false,
        ),
        (
            "NvMs_NtCs1_10exact_core11layout_seamNtB4_10LayoutSeam7restyle".to_owned(),
            false,
        ),
    ] {
        assert_eq!(names_a_named_style(&section(&symbol)), counted, "{symbol}");
    }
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
        check(
            name,
            &product_in("exact-core-products", name, &[]),
            selected,
        );
    }
    for p in PRODUCTS
        .iter()
        .filter(|p| matches!(p.name, "keyed" | "carried"))
    {
        let name = format!("product_{}", p.name);
        check(&name, &product(&name, &plan(p.contract).encode()), false);
    }
}
