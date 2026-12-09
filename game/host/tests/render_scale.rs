use exact_game_host::{project_world_anchor, Level, RenderScale, ViewFacts};

#[test]
fn full_scale_is_bit_identical_and_quantized_tiers_preserve_points() {
    let phone = ViewFacts {
        points: [390.0, 844.0],
        scale: 2.0,
        safe: [47.0, 0.0, 34.0, 0.0],
    };
    let (full_facts, full_px) = RenderScale::Full.scale_view_facts(phone).unwrap();
    assert_eq!(full_facts, phone);
    assert_eq!(full_px, [780, 1688]);

    let (med_facts, med_px) = RenderScale::Medium.scale_view_facts(phone).unwrap();
    assert_eq!(med_facts.points, phone.points);
    assert_eq!(med_facts.safe, phone.safe);
    assert_eq!(med_facts.pixels().unwrap(), med_px);
    assert_eq!(med_px, [585, 1266]);
    assert!(med_px[0] < full_px[0] && med_px[1] < full_px[1]);

    let identity = [
        1.0, 0.0, 0.0, 0.0, //
        0.0, 1.0, 0.0, 0.0, //
        0.0, 0.0, 1.0, 0.0, //
        0.0, 0.0, 0.0, 1.0,
    ];
    let anchor_full = project_world_anchor(1, [0.25, -0.5, 0.5], identity, full_facts.points);
    let anchor_med = project_world_anchor(1, [0.25, -0.5, 0.5], identity, med_facts.points);
    assert_eq!(anchor_full, anchor_med);

    assert_eq!(RenderScale::from_thermal(Level::Nominal), RenderScale::Full);
    assert_eq!(RenderScale::from_thermal(Level::Fair), RenderScale::High);
    assert_eq!(
        RenderScale::from_thermal(Level::Serious),
        RenderScale::Medium
    );
    assert_eq!(RenderScale::from_thermal(Level::Critical), RenderScale::Min);
}

#[test]
fn seeded_invalid_render_scale_factors_are_refused() {
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0.0, -0.5, 1.01] {
        assert!(
            RenderScale::from_factor(bad).is_err(),
            "factor {bad:?} must be refused"
        );
    }
    assert_eq!(RenderScale::from_factor(1.0).unwrap(), RenderScale::Full);
    assert_eq!(RenderScale::from_factor(0.75).unwrap(), RenderScale::Medium);
    assert_eq!(RenderScale::from_factor(0.50).unwrap(), RenderScale::Min);
}
