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
            .any(|(_, name)| *name == "font_family"),
        "Tier 1 must continue refusing font_family"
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
