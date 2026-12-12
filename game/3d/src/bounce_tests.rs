use super::*;

#[test]
fn seeded_patch_units_and_layout() {
    let mut light = DiffuseBounce::default();
    assert_eq!(light.encode(), [0; 128]);
    light.patches[3] = BouncePatch {
        centre: Vec3::new(-1., 2., -3.),
        half_size: [4., 8.],
        radiance: [5., 6., 7.],
    };
    let data = light.encode();
    let words: Vec<_> = data[96..]
        .as_chunks::<4>()
        .0
        .iter()
        .copied()
        .map(f32::from_le_bytes)
        .collect();
    assert_eq!(words, [-1., 2., -3., 4., 5., 6., 7., 8.]);
    for bad in [-1., f32::INFINITY, f32::NAN] {
        let mut broken = light;
        broken.patches[2].half_size[1] = bad;
        assert!(std::panic::catch_unwind(|| broken.encode()).is_err());
        broken = light;
        broken.patches[0].radiance[2] = bad;
        assert!(std::panic::catch_unwind(|| broken.encode()).is_err());
    }
    light.patches[1].centre.x = f32::INFINITY;
    assert!(std::panic::catch_unwind(|| light.encode()).is_err());
}

#[cfg(not(exact_baked_shaders))]
#[test]
fn model_occlusion_scales_both_indirect_terms() {
    for suffix in [";", " * m[5].w;"] {
        let mut text = format!("c += ambient * l[4].w{suffix}");
        add_bounce(&mut text, 3);
        assert!(text.ends_with(&format!("lit_bounce(in.world, n, 3u)){suffix}")));
    }
}
