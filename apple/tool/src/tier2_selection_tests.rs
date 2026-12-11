//! Build-time Tier-1 vs. Tier-2 per-feature predicate tests (`LLP 1186.003` D1, `P9`, `P18`, `W1`).
use crate::selection::{
    format_tier2_promotion_diagnostic, needs_tier2_text, style_refusals, style_refusals_for_tier,
    tier2_text_promotions, Tier2Promotion,
};

#[test]
fn tier1_apps_stay_on_tier1_and_balance_promotes_with_node_and_property() {
    for app in ["hello", "notes", "caltrain"] {
        let plan = contract::compile_path(&crate::root().join(format!("apps/{app}/app.contract")))
            .unwrap();
        assert!(
            tier2_text_promotions(&plan).is_empty(),
            "{app} must stay on Tier 1 (0 B exact-text)"
        );
        assert!(!needs_tier2_text(&plan), "{app}");
    }

    // Static `text-wrap="auto"` stays on Tier 1.
    let auto_plan =
        contract::compile("component App\n  view\n    text \"Auto\" text-wrap=\"auto\"\n").unwrap();
    assert!(tier2_text_promotions(&auto_plan).is_empty());

    // `text-wrap="balance"` promotes to Tier 2 and names the exact node and property.
    let balance_plan = contract::compile(
        "component App\n  view\n    column\n      text \"Heading\" text-wrap=\"balance\" font-family=\"ui-serif\"\n",
    )
    .unwrap();
    let promotions = tier2_text_promotions(&balance_plan);
    assert_eq!(
        promotions,
        vec![Tier2Promotion {
            node: 1,
            property: "text_wrap_style",
            reason: "CSS text-wrap: balance",
        }]
    );
    let diag = format_tier2_promotion_diagnostic(&promotions);
    assert!(
        diag.contains("text_wrap_style") && diag.contains("plan node 1"),
        "{diag}"
    );
    assert!(
        style_refusals_for_tier(&balance_plan, true).is_empty(),
        "Tier 2 must admit text_wrap_style and font_family"
    );
    assert!(
        style_refusals(&balance_plan)
            .iter()
            .any(|(_, name)| *name == "text_wrap_style"),
        "Tier 1 must continue refusing text_wrap_style"
    );
    assert!(
        !style_refusals(&balance_plan)
            .iter()
            .any(|(_, name)| *name == "font_family"),
        "Tier 1 must admit font_family directly without requiring a Tier-2 trigger"
    );
}

#[test]
fn textarea_fixed_overflow_wrap_is_admitted_on_uikit() {
    let plan = contract::compile(
        "component App:\n  view:\n    textarea value=\"Hello\" aria-label=\"Body\"\n",
    )
    .unwrap();
    let refused = style_refusals(&plan);
    assert!(
        !refused.iter().any(|r| r.1 == "overflow_wrap"),
        "textarea fixed overflow_wrap should be admitted: {refused:?}"
    );
}

#[test]
fn tier2_predicate_covers_justify_and_inline_box_edges() {
    let justify =
        contract::compile("component App\n  view\n    text \"Prose\" text-align=\"justify\"\n")
            .unwrap();
    let p = tier2_text_promotions(&justify);
    assert!(
        p.iter().any(|r| r.property == "text_align"),
        "expected justify promotion, got {p:?}"
    );

    let tier2_app =
        contract::compile_path(&crate::root().join("apps/tier2-text/app.contract")).unwrap();
    assert!(needs_tier2_text(&tier2_app));
}

#[test]
fn apps_shop_auto_promotes_to_tier2_without_stress_lab_while_hello_and_notes_stay_tier1() {
    use crate::build::core_product_tier2_plan_check;

    let shop_plan = contract::compile_path(&crate::root().join("apps/shop/app.contract")).unwrap();
    let promotions = tier2_text_promotions(&shop_plan);
    assert!(
        !promotions.is_empty(),
        "apps/shop must auto-promote to Tier 2 via text-wrap=balance"
    );
    assert!(
        promotions.iter().all(|p| p.property == "text_wrap_style"),
        "apps/shop promotions should be text_wrap_style: {promotions:?}"
    );
    assert!(needs_tier2_text(&shop_plan));
    let refusals = style_refusals_for_tier(&shop_plan, true);
    assert!(
        refusals.is_empty(),
        "Tier 2 must admit all apps/shop styles, got {refusals:?}"
    );

    let (is_tier2, stress_lab, uses_vectors_tier2_headers, links_swift, swift_sources) =
        core_product_tier2_plan_check(&shop_plan);
    assert!(is_tier2, "apps/shop must promote Selected to Own::Tier2");
    assert!(
        !stress_lab,
        "auto-promoted apps/shop must keep stress_lab == false"
    );
    assert!(
        uses_vectors_tier2_headers,
        "apps/shop (vectors + images + Tier-2) must select TIER2_VECTORS_HEADERS"
    );
    assert!(
        links_swift.contains("GlyphTextView.self"),
        "apps/shop Links.swift must include GlyphTextView"
    );
    assert!(
        swift_sources
            .iter()
            .any(|p| p.ends_with("apple/swift/GlyphTextView.swift")),
        "apps/shop sources must include GlyphTextView.swift"
    );
    assert!(
        !swift_sources
            .iter()
            .any(|p| p.ends_with("Tier2StressLab.swift")),
        "apps/shop sources must omit Tier2StressLab.swift"
    );
    assert!(
        !links_swift.contains("Tier2StressLabView"),
        "apps/shop Links.swift must omit Tier2StressLabView"
    );

    for app in ["hello", "notes"] {
        let plan = contract::compile_path(&crate::root().join(format!("apps/{app}/app.contract")))
            .unwrap();
        assert!(
            !needs_tier2_text(&plan),
            "{app} must stay Tier-1 (0 B exact-text)"
        );
        let (tier2, stress, _, links, sources) = core_product_tier2_plan_check(&plan);
        assert!(!tier2 && !stress, "{app} must stay Tier-1");
        assert!(
            !links.contains("GlyphTextView"),
            "{app} Links.swift must not mention GlyphTextView"
        );
        assert!(
            !sources
                .iter()
                .any(|p| p.ends_with("GlyphTextView.swift") || p.ends_with("Tier2StressLab.swift")),
            "{app} must link 0 Tier-2 Swift sources"
        );
    }
}

#[test]
fn seeded_tier2_predicate_refuses_dropped_balance_promotion() {
    let plan =
        contract::compile("component App\n  view\n    text \"Balanced\" text-wrap=\"balance\"\n")
            .unwrap();
    let real = tier2_text_promotions(&plan);
    assert!(!real.is_empty());
    // Seeded mutant: filtering out `text_wrap_style` must drop promotion so our
    // check refuses the mutant.
    let seeded: Vec<_> = real
        .into_iter()
        .filter(|p| p.property != "text_wrap_style")
        .collect();
    assert!(
        seeded.is_empty(),
        "seeded predicate without text_wrap_style must fail to promote"
    );
}

#[test]
#[ignore = "requires macOS Xcode + iOS Simulator SDK; builds auto-promoted apps/tier2-text .app"]
fn auto_promoted_tier2_builds_without_stress_lab() {
    let sim = crate::build::Options {
        simulator: true,
        development: false,
        reference: false,
    };
    let product = crate::build::build_app_core(sim, "tier2-text")
        .expect("auto-promoted build_app_core(tier2-text) must succeed");
    let bin = std::fs::read(product.bundle.join("Hello")).expect("read binary");
    assert!(
        bin.windows(b"GlyphTextView".len())
            .any(|w| w == b"GlyphTextView"),
        "auto-promoted Tier-2 binary must link GlyphTextView"
    );
    assert!(
        !bin.windows(b"Tier2StressLabView".len())
            .any(|w| w == b"Tier2StressLabView"),
        "auto-promoted shipping Tier-2 binary must omit Tier2StressLabView"
    );
    println!(
        "AUTO_PROMOTE_APP={} ID={} ({} bytes)",
        product.bundle.display(),
        product.identifier,
        bin.len()
    );
}

#[test]
fn select_is_admitted_and_unpresented_form_controls_are_refused_at_build_time() {
    let select_plan = contract::compile(
        "component App:\n  state sort = \"a\"\n  action setSort(v: string):\n    sort = v\n  view:\n    select value=sort change=setSort aria-label=\"Sort\":\n      option \"A\" value=\"a\"\n      option \"B\" value=\"b\"\n",
    )
    .unwrap();
    use crate::selection::{kind_refusals, native};
    assert!(native(&select_plan, "Select"));
    assert!(!native(&select_plan, "Button"));
    assert!(exact_core_link::plan_uses_select(&select_plan));
    assert!(kind_refusals(&select_plan, false).is_empty());

    let checkbox_plan = contract::compile(
        "component App:\n  state on = false\n  action toggle(v: bool):\n    on = v\n  view:\n    input type=\"checkbox\" checked=on change=toggle aria-label=\"Agree\"\n",
    )
    .unwrap();
    assert!(native(&checkbox_plan, "Checkbox"));
    assert!(!native(&checkbox_plan, "Button"));
    let refusals = kind_refusals(&checkbox_plan, false);
    assert!(
        refusals.iter().any(|r| r.contains("Checkbox")),
        "unpresented Checkbox must fail closed at build time (P13): {refusals:?}"
    );
}
