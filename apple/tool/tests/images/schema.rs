use exact_scene_images::*;
use serde_json::{json, Value};
fn tables() -> Tables {
    let mut t = Tables {
        roots: vec![1],
        items: vec![Item {
            node: Node::new(1, 1, Kind::Image as u32, 0, 0., 0., 80., 80.),
            children: vec![],
        }],
        ..Tables::default()
    };
    t.sides
        .images
        .insert(1, (ImageSource::new(1, 2), "star.fill".into()));
    t.sides
        .labels
        .insert(1, (Label::new(1), "Favourite".into()));
    t
}
pub fn cases() -> Vec<Value> {
    // Identity is exercised by retirement/replacement; arena ranges are produced from strings.
    let ImageSource {
        node: _,
        kind: _,
        source_offset: _,
        source_count: _,
    } = ImageSource::default();
    let ImageStyle {
        node: _,
        fit: _,
        extend: _,
        tint: _,
        light: _,
        dark: _,
        symbol_ink: _,
        symbol_rendering: _,
        palette_count: _,
        palette_1_light: _,
        palette_1_dark: _,
        palette_1_role: _,
        palette_2_light: _,
        palette_2_dark: _,
        palette_2_role: _,
        palette_3_light: _,
        palette_3_dark: _,
        palette_3_role: _,
    } = ImageStyle::default();
    let mut states = vec![tables()];
    for field in [
        "kind",
        "source",
        "fit",
        "extend",
        "tint",
        "light",
        "dark",
        "label",
        "symbol_ink",
        "symbol_rendering",
        "palette_count",
        "palette_1_light",
        "palette_1_dark",
        "palette_1_role",
        "palette_2_light",
        "palette_2_dark",
        "palette_2_role",
        "palette_3_light",
        "palette_3_dark",
        "palette_3_role",
    ] {
        for action in ["set", "change", "remove"] {
            let mut t = tables();
            let style =
                ImageStyle::for_image(1, 2, 0, Some([0xff0000ff, 0x00ff00ff]), 0, 0, &[]).unwrap();
            t.sides.imagery.insert(1, (style, String::new()));
            let change = action == "change";
            let remove = action == "remove";
            match field {
                "kind" => {
                    let row = t.sides.images.get_mut(&1).unwrap();
                    row.0.kind = if change { 1 } else { 2 };
                    row.1 = if change {
                        "assets/sample.png"
                    } else {
                        "heart.fill"
                    }
                    .into();
                    if remove {
                        t.sides.images.remove(&1);
                    }
                }
                "source" => {
                    t.sides.images.get_mut(&1).unwrap().1 =
                        if change { "heart.fill" } else { "star" }.into();
                    if remove {
                        t.sides.images.remove(&1);
                    }
                }
                "label" => {
                    if remove {
                        t.sides.labels.clear();
                        t.sides.roles.insert(
                            1,
                            (Authored::new(1, Role::None as u32, 0, 0), String::new()),
                        );
                    } else {
                        t.sides.labels.get_mut(&1).unwrap().1 =
                            if change { "Changed" } else { "Set" }.into();
                    }
                }
                _ => {
                    let row = &mut t.sides.imagery.get_mut(&1).unwrap().0;
                    match field {
                        "symbol_ink" => row.symbol_ink = if change { 2 } else { 1 },
                        "symbol_rendering" => row.symbol_rendering = if change { 2 } else { 1 },
                        "palette_count" => row.palette_count = if change { 2 } else { 1 },
                        "palette_1_light" => row.palette_1_light = if change { 2 } else { 1 },
                        "palette_1_dark" => row.palette_1_dark = if change { 2 } else { 1 },
                        "palette_1_role" => row.palette_1_role = if change { 2 } else { 1 },
                        "palette_2_light" => row.palette_2_light = if change { 2 } else { 1 },
                        "palette_2_dark" => row.palette_2_dark = if change { 2 } else { 1 },
                        "palette_2_role" => row.palette_2_role = if change { 2 } else { 1 },
                        "palette_3_light" => row.palette_3_light = if change { 2 } else { 1 },
                        "palette_3_dark" => row.palette_3_dark = if change { 2 } else { 1 },
                        "palette_3_role" => row.palette_3_role = if change { 2 } else { 1 },
                        "extend" => row.extend = if change { 10 } else { 1 },
                        "fit" => row.fit = if change { 4 } else { 3 },
                        "tint" => row.tint = if change { 0 } else { 1 },
                        "light" => row.light = if change { 0x0000ffff } else { 0x00ff00ff },
                        "dark" => row.dark = if change { 0x0000ffff } else { 0xff0000ff },
                        _ => unreachable!(),
                    };
                    if remove {
                        t.sides.imagery.clear();
                    }
                }
            }
            states.push(t);
        }
    }
    let mut producer = Producer::new(1, 1).unwrap();
    let mut cases = Vec::new();
    for (index, t) in states.into_iter().enumerate() {
        let Some(revision) = producer.next(t).unwrap() else {
            continue;
        };
        producer
            .acknowledge(&Acknowledgement::new(1, revision.header.revision, 1))
            .unwrap();
        cases.push(json!({"name":format!("image-schema-{index}"),"revision":revision}));
    }
    cases
}
#[test]
fn image_schema_cases_accept_their_generated_rows_through_the_c_consumer() {
    let cases = cases();
    assert!(cases.len() >= 22);
    unsafe {
        let held = exact_apple_images::snapshot::exact_snapshot_create();
        let mut accepted = 0;
        let mut expected = Snapshot::default();
        for case in cases {
            let bytes = serde_json::to_vec(&case["revision"]).unwrap();
            let r =
                exact_apple_images::snapshot::exact_revision_fixture(bytes.as_ptr(), bytes.len());
            assert!(!r.is_null());
            assert!(
                exact_apple_images::snapshot::exact_snapshot_apply(held, r),
                "{}",
                case["name"]
            );
            let revision: Revision = serde_json::from_value(case["revision"].clone()).unwrap();
            expected.apply(&revision).unwrap();
            let mut length = 0;
            let actual = exact_apple_images::exact_images_snapshot_source(held, 1, &mut length);
            let actual = std::str::from_utf8(std::slice::from_raw_parts(actual, length)).unwrap();
            assert_eq!(
                actual,
                expected
                    .row::<ImageSource>(1)
                    .map_or("", |(_, s)| s.as_str()),
                "{}",
                case["name"]
            );
            let actual =
                exact_apple_images::snapshot::exact_snapshot_row(held, Table::ImageStyle as u32, 1);
            assert_eq!(
                actual.cast::<ImageStyle>().as_ref(),
                expected.row::<ImageStyle>(1).map(|(r, _)| r)
            );
            exact_apple_images::revision::exact_revision_release(r);
            accepted += 1;
        }
        assert!(
            accepted >= 22,
            "every generated image case must be accepted"
        );
        exact_apple_images::snapshot::exact_snapshot_free(held);
    }
}
