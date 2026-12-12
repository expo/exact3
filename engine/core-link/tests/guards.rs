//! The admission table's `guards` block: the guard that chooses between the two closed
//! values of a `display` may call `top`, which is how a panel is shown by its route's top
//! entry. A product holds the block only where its plan has such a guard, the dynamic
//! loader holds it, and a call the block does not name is refused as it was.
use exact_core_plan::{Links, StyleColumn, StyleUnit};
use exact_plan::Plan;

/// The panel's declaration in the product fixture.
const PANEL: &str = "display=(e.id == top(nav).id ? \"flex\" : \"none\")";

/// The fixture's page with `declaration` on each panel in place of [`PANEL`].
fn page(declaration: &str) -> Plan {
    let source = include_str!("fixtures/products/panel.contract");
    assert_eq!(source.matches(PANEL).count(), 1);
    let source = source.replace(PANEL, declaration);
    let plan = contract::compile(&source).unwrap_or_else(|e| panic!("{declaration}: {e:?}"));
    Plan::decode(&plan.encode()).unwrap()
}

/// A plan without regions whose one box is shown or hidden by the route's top entry.
fn plain(shown: &str, hidden: &str) -> Plan {
    let source = format!(
        "routes nav:\n  home \"/\"\n  cart \"/cart\"\n  notfound\ncomponent App:\n  view:\n    column display=(top(nav).name == \"home\" ? \"{shown}\" : \"{hidden}\"):\n      text \"home\"\n"
    );
    let plan = contract::compile(&source).unwrap_or_else(|e| panic!("{shown} {hidden}: {e:?}"));
    Plan::decode(&plan.encode()).unwrap()
}

/// The plan with each `unset` a word that no `display` is, which the compiler refuses.
fn reworded(plan: &Plan) -> Plan {
    let mut bytes = plan.encode();
    let words: Vec<_> = (bytes.windows(5).enumerate())
        .filter_map(|(at, word)| (word == b"unset").then_some(at))
        .collect();
    assert!(!words.is_empty(), "the plan holds the word");
    for at in words {
        bytes[at..at + 5].copy_from_slice(b"bogus");
    }
    Plan::decode(&bytes).unwrap()
}

/// The keys that refuse `plan` under the dynamic loader's links.
fn refused(plan: &Plan) -> Vec<String> {
    let admission = exact_core_link::admit(plan).unwrap();
    admission.missing.keys().cloned().collect()
}

/// The two keys of a computed style on a kept row.
const COMPUTED: [&str; 2] = ["regions.style-binding.computed", "style-binding.computed"];

/// The dynamic loader admits a panel shown by its route's top entry, whole. Each seed is
/// that page with a guard calling an unsupported function, the block's call guarding
/// an unsupported style, or a reachable word outside the bound-display domain.
#[test]
fn a_panel_shown_by_its_route_is_admitted_and_each_other_call_is_refused() {
    assert_eq!(refused(&page(PANEL)), [""; 0]);
    let nested =
        "display=(e.id == top(nav).id ? \"flex\" : (e.name == \"cart\" ? \"none\" : \"flex\"))";
    assert!(refused(&page(nested)).is_empty());
    let seeds = [
        "display=(e.name.includes(\"home\") ? \"flex\" : \"none\")",
        "overflow-x=(e.id == top(nav).id ? \"hidden\" : \"visible\")",
    ];
    for seed in seeds {
        assert_eq!(refused(&page(seed)), COMPUTED, "{seed}");
    }
    // Dynamic loader admits open/guarded layout styles such as width.
    assert!(refused(&page("width=(e.id == top(nav).id ? 10 : 20)")).is_empty());
    // The two words are a flex box shown and a box hidden: the same guard choosing a
    // grid is refused by its value, as a bound grid is under any guard.
    for grid in [
        "display=(e.id == top(nav).id ? \"grid\" : \"none\")",
        "display=(e.id == top(nav).id ? \"flex\" : (e.name == \"cart\" ? \"none\" : \"grid\"))",
    ] {
        assert_eq!(refused(&page(grid)), COMPUTED[1..], "{grid}");
    }
    // So is one that unsets `display`, and one that is no word of it, on a kept row and on
    // a plan without regions, where an invalid value is else an admitted diagnostic.
    for words in [["unset", "none"], ["flex", "unset"]] {
        let [shown, hidden] = words;
        let seed = format!("display=(e.id == top(nav).id ? \"{shown}\" : \"{hidden}\")");
        for (kept, plain) in [
            (page(&seed), plain(shown, hidden)),
            (reworded(&page(&seed)), reworded(&plain(shown, hidden))),
        ] {
            assert!(refused(&kept).contains(&COMPUTED[1].to_owned()), "{seed}");
            assert_eq!(refused(&plain), COMPUTED[1..], "{words:?}");
        }
    }
    assert_eq!(refused(&plain("flex", "none")), [""; 0]);
    // The selection is the plan's: the generator finds the guard in the admitted page and
    // in no seed.
    for admitted in [PANEL, nested] {
        assert_eq!(
            exact_core_plan::guard_calls(&page(admitted)),
            exact_core_plan::GUARD_CALLS
        );
    }
    for seed in seeds {
        assert_eq!(exact_core_plan::guard_calls(&page(seed)), 0, "{seed}");
    }
}

/// The dynamic loader's links as a product whose plan has no such guard is given them:
/// the block's bit unset, and each link that reads a guard the one that admits no call.
const WITHOUT: Links = Links {
    property_mask: exact_core_plan::PROPERTY_WORDS
        | exact_core_plan::LISTS
        | exact_core_plan::UNREAD_ROWS,
    styles: Some(&StyleUnit {
        bind: Some(exact_core_plan::bind_style),
        baked: Some(exact_core_plan::baked::prepare),
        ..*match exact_core_link::DYNAMIC.styles {
            Some(unit) => unit,
            None => panic!("the dynamic loader links the styles"),
        }
    }),
    regions: Some(exact_core_plan::tab_regions_with::<
        { exact_core_plan::UNREAD_ROWS },
    >()),
    ..exact_core_link::DYNAMIC
};

/// Links that do not select the block refuse the panel by the keys of a computed style,
/// before anything is mounted, and admit the page whose panels are always shown.
#[test]
fn links_without_the_block_refuse_the_guard_by_its_keys() {
    let links = WITHOUT.in_column(StyleColumn::Web);
    let admission = links
        .admit_linked::<true, { WITHOUT.selection() }>(&page(PANEL))
        .unwrap();
    assert_eq!(admission.missing.keys().collect::<Vec<_>>(), COMPUTED);
    let shown = links
        .admit_linked::<true, { WITHOUT.selection() }>(&page("display=\"flex\""))
        .unwrap();
    assert!(shown.missing.is_empty(), "{:?}", shown.missing);
}

#[test]
fn empty_panel_guards_require_the_selected_calls_on_kept_rows() {
    for (guard, trim, empty) in [
        (r#"e.name.trim() == """#, true, false),
        ("e.name.isEmpty()", false, true),
        ("e.name.trim().isEmpty()", true, true),
    ] {
        let kept = page(&format!(r#"display=({guard} ? "none" : "flex")"#));
        let emitted = exact_core_link::emit(&kept).unwrap();
        assert!(emitted.contains("bind_guarded_style"));
        assert_eq!(emitted.contains("calls::trim"), trim, "{guard}");
        assert_eq!(emitted.contains("calls::is_empty"), empty, "{guard}");
    }
    let plan = page(r#"display=(e.name.trim().isEmpty() ? "none" : "flex")"#);
    let missing = WITHOUT
        .in_column(StyleColumn::Web)
        .admit_linked::<true, { WITHOUT.selection() }>(&plan)
        .unwrap()
        .missing;
    assert_eq!(missing.keys().collect::<Vec<_>>(), COMPUTED);
    let unsupported = page(r#"display=(e.name.trim().endsWith("e") ? "none" : "flex")"#);
    assert_eq!(refused(&unsupported), COMPUTED);
}

/// The product generator selects the block only for a plan whose guard calls: the links
/// it emits hold the block's bit in their mask and in their region link, and name the
/// binder and the baked values that admit the call; a plan whose `display` is a literal,
/// or is bound to a slot, is given none of the three.
#[test]
fn the_generator_selects_the_block_only_for_a_plan_whose_guard_calls() {
    let mask = |links: &str| {
        let mask = links
            .lines()
            .find_map(|line| line.trim().strip_prefix("property_mask: "))
            .and_then(|mask| mask.trim_end_matches(',').parse::<u32>().ok());
        mask.unwrap_or_else(|| panic!("{links}"))
    };
    let block = exact_core_plan::GUARD_CALLS;
    let selected = [
        "exact_core_plan::bind_guarded_style".to_owned(),
        "exact_core_plan::baked::prepare_guarded".to_owned(),
        format!("_with::<{block}>()"),
    ];
    let links = exact_core_link::emit(&page(PANEL)).unwrap();
    assert_eq!(mask(&links) & block, block);
    for name in &selected {
        assert!(links.contains(name), "{name}: {links}");
    }
    let choice = contract::compile(include_str!("fixtures/choice.contract")).unwrap();
    let choice = Plan::decode(&choice.encode()).unwrap();
    for plan in [page("display=\"flex\""), choice] {
        let links = exact_core_link::emit(&plan).unwrap();
        assert_eq!(mask(&links) & block, 0, "{links}");
        for name in &selected {
            assert!(!links.contains(name), "{name}: {links}");
        }
    }
}

/// The product of the panel page: its emitted links are the fixture's, they boot its plan
/// with the home panel shown and the cart's hidden, and after the route's other tab is
/// selected the two are exchanged. They refuse a guard that calls another function, and an entry
/// compiled without the block refuses the panel whatever its links say.
#[test]
fn a_product_shows_the_panel_its_route_selects() {
    const LINKS: Links = include!("fixtures/products/panel.expr");
    const SELECT: u32 = LINKS.selection();
    let plan = page(PANEL);
    let emitted = exact_core_link::emit(&plan).unwrap();
    if let Some(dir) = std::env::var_os("EXACT_CORE_LINK_OUTPUT") {
        std::fs::write(std::path::Path::new(&dir).join("panel.expr"), &emitted).unwrap();
    }
    assert_eq!(emitted, include_str!("fixtures/products/panel.expr"));
    assert_eq!(
        SELECT & exact_core_plan::GUARD_CALLS,
        exact_core_plan::GUARD_CALLS
    );
    let links = LINKS.in_column(StyleColumn::Web);
    let mut session =
        exact_core_plan::boot_linked::<false, SELECT>(&plan, 7, Default::default(), "/", 0., links)
            .unwrap();
    // A panel's text has its lines' height where its panel is shown, and none where hidden.
    let laid_out = |session: &exact_core_plan::Session<false, SELECT>| {
        let reader = session.reader();
        let mut panels = Vec::new();
        for node in (0..).map_while(|at| reader.node_at(at)) {
            for name in ["home", "cart"] {
                if node.text == name {
                    let frame = node.layout.expect("each panel's text is laid out");
                    panels.push((name, frame.rect.height != 0));
                }
            }
        }
        panels
    };
    assert_eq!(laid_out(&session), [("cart", false), ("home", true)]);
    session
        .action(exact_plan::ActionsId(0), &[])
        .expect("the cart tab is selected");
    assert_eq!(laid_out(&session), [("cart", true), ("home", false)]);
    let foreign = page("display=(e.name.includes(\"home\") ? \"flex\" : \"none\")");
    let refused = links.admit_linked::<false, SELECT>(&foreign).unwrap();
    assert!(
        refused.missing.contains_key("style-binding.computed"),
        "{:?}",
        refused.missing
    );
    // The entry's own selection: these links, with both solvers, in an entry compiled
    // without the block. With one solver an unknown display would be refused for want of
    // the other, and the binding's own refusal would not be seen.
    static BOTH: exact_core_plan::Product = exact_core_plan::Product {
        grid: true,
        ..*LINKS.product.expect("a product's links")
    };
    assert!(BOTH.flex && BOTH.grid);
    let both = Links {
        product: Some(&BOTH),
        layout: Some(exact_core_layout::driver_all_without_inline),
        ..links
    };
    let admitted = both.admit_linked::<false, SELECT>(&plan).unwrap();
    assert!(admitted.missing.is_empty(), "{:?}", admitted.missing);
    let refused = both
        .admit_linked::<false, { SELECT & !exact_core_plan::GUARD_CALLS }>(&plan)
        .unwrap();
    assert_eq!(refused.missing.keys().collect::<Vec<_>>(), COMPUTED[1..]);
}
