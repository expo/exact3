use super::*;

fn black_floor(g: Grade) -> f32 {
    (((0.0 - 0.5) * g.contrast + 0.5) + g.lift) * g.gain
}

fn check_look(name: &str, look: LookPreset) -> Result<(), String> {
    let floor = black_floor(look.grade);
    if !floor.is_finite() || floor < 0.0 {
        return Err(format!(
            "{name}: grade sends zero radiance to negative {floor:.4}"
        ));
    }
    if look.tone_map.curve != ToneCurve::Filmic {
        return Err(format!("{name}: expected filmic tone map"));
    }
    if let Some(bloom) = look.bloom {
        if !(0.5..=2.0).contains(&bloom.threshold) || bloom.intensity <= 0.0 {
            return Err(format!("{name}: invalid bloom settings {bloom:?}"));
        }
    }
    if let Some(ao) = look.ao {
        if !(4..=16).contains(&ao.samples) || ao.intensity <= 0.0 {
            return Err(format!("{name}: invalid AO settings {ao:?}"));
        }
    }
    Ok(())
}

#[test]
fn look_presets_keep_non_negative_black_floor_and_valid_effects() {
    let presets = [
        ("daylight", LookPreset::daylight(-15.0)),
        ("golden_hour", LookPreset::golden_hour(-14.7)),
        ("twilight", LookPreset::twilight(-12.6)),
        ("night", LookPreset::night(-9.5)),
    ];
    for (name, preset) in presets {
        check_look(name, preset).unwrap_or_else(|e| panic!("{e}"));
    }
    assert!(LookPreset::daylight(-15.0).without_ao().ao.is_none());
    assert!(LookPreset::daylight(-15.0)
        .contact_shadows(ContactShadows::sun([-0.4, -0.8, -0.4]))
        .contact_shadows
        .is_some());
    assert!(LookPreset::daylight(-15.0)
        .contact_shadows(ContactShadows::sun([-0.4, -0.8, -0.4]))
        .without_contact_shadows()
        .contact_shadows
        .is_none());
    assert!(LookPreset::daylight(-15.0).without_bloom().bloom.is_none());
    assert_eq!(
        LookPreset::daylight(-15.0)
            .without_vignette()
            .vignette
            .strength,
        0.0
    );
}

#[test]
fn seeded_uncompensated_contrast_crushes_black_below_zero() {
    let mut broken = LookPreset::daylight(-15.0);
    broken.grade.lift = 0.0;
    let err = check_look("seeded_black_crush", broken).unwrap_err();
    assert!(err.contains("negative"), "{err}");
}

#[test]
fn seeded_linear_bloom_threshold_is_refused() {
    let mut broken = LookPreset::golden_hour(-14.7);
    broken.bloom = Some(Bloom {
        threshold: 0.05,
        intensity: 0.4,
        radius: 2.0,
    });
    let err = check_look("seeded_bloom", broken).unwrap_err();
    assert!(err.contains("invalid bloom"), "{err}");
}
