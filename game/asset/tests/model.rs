mod models;

use exact_game_asset::model::ModelRecord;
#[cfg(debug_assertions)]
use exact_game_asset::Refused;
use exact_game_asset::{assets, Asset, Kind, Model};

assets! { pub TRIANGLE: Model = "models/triangle.glb"; }

#[test]
fn a_rigid_triangle_opens_without_copying_its_geometry() {
    let bytes = models::triangle();
    let model = ModelRecord::read(&bytes).expect("a valid rigid model opens");
    assert_eq!(model.vertices(), &bytes[40..148]);
    assert_eq!(model.indices(), &bytes[148..160]);
    #[cfg(debug_assertions)]
    println!("model-reader-verdicts={:016x}", models::verdicts());
}

#[test]
fn a_model_declaration_names_the_model_kind() {
    assert_eq!(TRIANGLE, Model::named("models/triangle.glb"));
    assert_eq!(Model::KIND, Kind::Model);
}

#[test]
fn a_writer_and_reader_agree_on_each_section() {
    let bytes = models::triangle();
    let r = ModelRecord::read(&bytes).unwrap();
    let material = r.material(0).unwrap();
    assert_eq!(
        (material.normal_scale, material.occlusion_strength),
        (1.0, 1.0)
    );
    let out = exact_game_asset::model::write(
        r.vertices(),
        &[0, 1, 2],
        &[r.part(0).unwrap()],
        &[material],
        &[r.node(0).unwrap()],
        &[],
    )
    .unwrap();
    assert_eq!(out, bytes);
    assert!(r.part(u32::MAX).is_none());
    assert!(r.material(u32::MAX).is_none());
    assert!(r.node(u32::MAX).is_none());
    assert!(r.picture(u32::MAX).is_none());
}

#[test]
#[cfg(debug_assertions)]
fn each_truncation_and_each_false_range_is_refused() {
    let bytes = models::triangle();
    for end in 0..bytes.len() {
        assert!(
            ModelRecord::read(&bytes[..end]).is_err(),
            "truncation {end}"
        );
    }
    for (at, value, refused) in [
        (8, u32::MAX, Refused::Length),
        (148, 3, Refused::Index),
        (164, 4, Refused::Length),
        (172, 2, Refused::Length),
        (176, 1, Refused::Index),
        (196, 0, Refused::Rect),
        (40, f32::NAN.to_bits(), Refused::Field),
        (60, 0, Refused::Field),
        (256, 0, Refused::Place),
        (248, 3, Refused::Field),
        (252, 2, Refused::Field),
        (296, 1.0f32.to_bits(), Refused::Field),
        (312, 0, Refused::Order),
    ] {
        let mut bad = bytes.clone();
        models::word(&mut bad, at, value);
        assert_eq!(ModelRecord::read(&bad).unwrap_err(), refused, "word {at}");
    }
}

#[test]
fn zero_normal_scale_and_occlusion_strength_are_explicit_factors() {
    let bytes = models::triangle();
    let r = ModelRecord::read(&bytes).unwrap();
    let mut material = r.material(0).unwrap();
    material.normal_scale = 0.0;
    material.occlusion_strength = 0.0;
    let out = exact_game_asset::model::write(
        r.vertices(),
        &[0, 1, 2],
        &[r.part(0).unwrap()],
        &[material],
        &[r.node(0).unwrap()],
        &[],
    )
    .unwrap();
    assert_eq!(out.len(), bytes.len());
    let m = ModelRecord::read(&out).unwrap().material(0).unwrap();
    assert_eq!((m.normal_scale, m.occlusion_strength), (0.0, 0.0));
    #[cfg(debug_assertions)]
    for (at, value) in [(296, f32::NAN), (300, -0.1), (300, 1.1)] {
        let mut bad = out.clone();
        models::word(&mut bad, at, value.to_bits());
        assert_eq!(ModelRecord::read(&bad).unwrap_err(), Refused::Field);
    }
}
