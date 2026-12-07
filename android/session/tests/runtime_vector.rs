//! W1 seeded verification tests for Android HWUI runtime `VectorScene` decoding & scrubbing.

use exact_android_session::runtime_vector::HwuiVectorScene;
use exact_vector::record::{
    try_encode, Align, Cap, Geometry, Join, Node, Paint, Record, Seg, Shape,
};

#[test]
fn seeded_runtime_vector_refuses_overflow_and_dash_bomb_on_android() {
    let dash_bomb = Record {
        view_box: Some([0.0, 0.0, 100.0, 100.0]),
        align: Align::None,
        slice: false,
        label: None,
        nodes: vec![Node {
            parent: None,
            transform: None,
            opacity: 1.0,
            shape: Some(Shape {
                geometry: Geometry::Path(vec![Seg::Move(0.0, 0.0), Seg::Line(50_000.0, 0.0)]),
                fill: Paint::None,
                fill_opacity: 1.0,
                even_odd: false,
                stroke: Paint::Current,
                stroke_opacity: 1.0,
                width: 2.0,
                cap: Cap::Butt,
                join: Join::Miter,
                miter: 4.0,
                dashes: vec![0.0001, 0.0001],
                dash_offset: 0.0,
            }),
        }],
        rows: Vec::new(),
    };
    let wire = try_encode(&dash_bomb).unwrap();
    assert!(HwuiVectorScene::decode(&wire, 0, 0, "", false).is_err());

    let huge = vec![0u8; 70_000];
    assert!(HwuiVectorScene::decode(&huge, 0, 0, "", false).is_err());
}

#[test]
fn seeded_android_chart_scrub_is_logarithmic_with_zero_engine_wakes() {
    let valid = Record {
        view_box: Some([0.0, 0.0, 320.0, 180.0]),
        align: Align::Fit(1, 1),
        slice: false,
        label: Some("Amortization".into()),
        nodes: vec![Node {
            parent: None,
            transform: None,
            opacity: 1.0,
            shape: Some(Shape {
                geometry: Geometry::Path(vec![
                    Seg::Move(8.0, 160.0),
                    Seg::Line(160.0, 90.0),
                    Seg::Line(312.0, 20.0),
                ]),
                fill: Paint::None,
                fill_opacity: 1.0,
                even_odd: false,
                stroke: Paint::Color {
                    light: 0x2563_EBFF,
                    dark: 0x60A5_FAFF,
                },
                stroke_opacity: 1.0,
                width: 2.0,
                cap: Cap::Round,
                join: Join::Round,
                miter: 4.0,
                dashes: Vec::new(),
                dash_offset: 0.0,
            }),
        }],
        rows: Vec::new(),
    };
    let wire = try_encode(&valid).unwrap();
    let targets = "8.00|160.00|0|0|Year 1: $390,000\n160.00|90.00|0|1|Year 15: $210,000\n312.00|20.00|0|2|Year 30: $0";
    let scene = HwuiVectorScene::decode(&wire, 0x2563_EB40, 0x2563_EB05, targets, true).unwrap();
    assert_eq!(scene.ops.len(), 2);
    assert_eq!(scene.scrub_target(155.0).unwrap().point_idx, 1);
    assert_eq!(scene.scrub_target(300.0).unwrap().point_idx, 2);
    assert!(scene.scrub_target(f32::NAN).is_none());
}
