use super::*;
use crate::{Solids, SurfacePattern};

#[test]
fn finishes_preserve_the_surface_pattern_and_inherited_light() {
    let m = Material::new([1.; 3])
        .pattern(SurfacePattern::TimberZ, 2., 0.55)
        .emissive([5.; 3]);
    assert_eq!(Override::default().apply(m), m);
    let mut solids = Solids::new();
    for (i, &(name, finish)) in FINISHES.iter().enumerate() {
        assert!(!FINISHES[..i].iter().any(|(key, _)| *key == name));
        let drawn = finish.apply(m);
        assert_eq!(drawn.pattern, m.pattern);
        assert_eq!(drawn.pattern_scale, m.pattern_scale);
        assert_eq!(drawn.pattern_strength, m.pattern_strength);
        assert_eq!(drawn.emissive, m.emissive);
        solids.material(drawn);
    }
}

#[test]
#[should_panic(expected = "clearcoat")]
fn seeded_nonfinite_coat_is_refused() {
    let broken = Override {
        clearcoat: Some(f32::NAN),
        ..Override::default()
    };
    Solids::new().material(broken.apply(Material::new([1.; 3])));
}
