mod common;

use common::game::{declared, picture};
use exact_game_asset::catalogue::Catalogue;
use exact_game_asset::{Picture, Rectangle};
use exact_game_asset_bake::{bake, bake_dir, Baked, Inputs, Memo, Seeds};
use exact_game_clips::sample;

const SHEET: &str = r#"{
  "frames":[
    {"filename":"idle","duration":45,"frame":{"x":0,"y":0,"w":2,"h":2},"sourceSize":{"w":8,"h":8},"spriteSourceSize":{"x":2,"y":3,"w":2,"h":2}},
    {"filename":"tuck","duration":45,"frame":{"x":0,"y":0,"w":2,"h":2},"sourceSize":{"w":8,"h":8},"spriteSourceSize":{"x":2,"y":3,"w":2,"h":2}},
    {"filename":"land","duration":90,"frame":{"x":2,"y":0,"w":2,"h":2},"sourceSize":{"w":8,"h":8},"spriteSourceSize":{"x":3,"y":2,"w":2,"h":2}}
  ],
  "meta":{"size":{"w":4,"h":2},"frameTags":[
    {"name":"tuck","from":0,"to":2,"direction":"forward"},
    {"name":"mirror","from":0,"to":2,"direction":"pingpong_reverse"}],
    "slices":[
      {"name":"pivot","keys":[{"frame":0,"bounds":{"x":1,"y":2,"w":7,"h":6},"pivot":{"x":3,"y":5}}]},
      {"name":"hitbox","keys":[{"frame":0,"bounds":{"x":2,"y":3,"w":4,"h":4}},{"frame":1,"bounds":{"x":3,"y":4,"w":2,"h":2}}]},
      {"name":"lift","keys":[{"frame":0,"bounds":{"x":0,"y":7,"w":1,"h":1}},{"frame":1,"bounds":{"x":0,"y":5,"w":1,"h":1}}]}
    ]}}"#;

fn inputs(first: &str, second: &str) -> Inputs {
    let mut files = Vec::new();
    let mut assets = Vec::new();
    for (layer, sheet) in [("coat", first), ("body", second)] {
        let name = format!("{layer}.png");
        files.push((name.clone(), picture(4, 2, u32::from(layer == "coat"))));
        files.push((
            format!("{name}.import"),
            format!("aseprite \"{layer}.json\" timeline \"hero\"\n").into_bytes(),
        ));
        files.push((format!("{layer}.json"), sheet.as_bytes().to_vec()));
        assets.push(declared(&name, 1, &[], 1));
    }
    Inputs {
        root: "assets".into(),
        files,
        declared: assets,
        named: vec![],
        hz: 120,
    }
}

fn at(baked: &Baked, tag: &str, tick: u32) -> (i32, i32, f32, f32) {
    let clip = baked.clips.iter().find(|c| c.name() == tag).unwrap();
    let pose = sample(clip, tick, 0.0);
    (
        pose.get("frame").unwrap(),
        pose.get("cell").unwrap(),
        pose.get("hitbox-width").unwrap(),
        pose.get("lift").unwrap(),
    )
}

#[test]
fn trimmed_layers_share_timing_pivots_and_gameplay_windows() {
    let input = inputs(SHEET, SHEET);
    let fresh = bake(&input, &Memo::default(), Seeds::default()).unwrap();
    let warm = bake(&input, &fresh.memo, Seeds::default()).unwrap();
    assert_eq!(warm.catalogue, fresh.catalogue);
    assert_eq!(warm.records, fresh.records);
    assert_eq!(warm.clips, fresh.clips);
    assert_eq!(warm.work.decoded, 0);
    assert_eq!(
        fresh
            .clips
            .iter()
            .find(|c| c.name() == "hero/tuck")
            .unwrap()
            .length(),
        22
    );
    let catalogue = Catalogue::read(&fresh.catalogue).unwrap();
    for (tick, frame) in [(0, 0), (4, 0), (5, 1), (10, 1), (11, 2), (21, 2)] {
        let (index, cell, width, lift) = at(&fresh, "hero/tuck", tick);
        assert_eq!(index, frame);
        assert_eq!((width, lift), if frame == 0 { (4., 0.) } else { (2., 2.) });
        for layer in ["body", "coat"] {
            let path = format!("{layer}.png");
            let entry = catalogue.find(Picture::named(&path).0).unwrap();
            let name = ["idle", "tuck", "land"][frame as usize];
            let named = Rectangle::named(&format!("{path}#{name}"));
            let rect = catalogue.frame(&entry, cell as u32).unwrap();
            assert_eq!(rect, catalogue.frame(&entry, named.frame()).unwrap());
            assert_eq!(rect.pivot, if frame == 2 { [1, 5] } else { [2, 4] });
        }
    }
    let reverse: Vec<_> = [0, 11, 16, 22]
        .map(|tick| at(&warm, "hero/mirror", tick).0)
        .into();
    assert_eq!(reverse, [2, 1, 0, 1]);
    let changed = SHEET.replacen("\"duration\":45", "\"duration\":90", 1);
    let retimed = bake(&inputs(&changed, &changed), &fresh.memo, Seeds::default()).unwrap();
    assert_eq!(retimed.records, fresh.records);
    assert_eq!(at(&retimed, "hero/tuck", 10), at(&fresh, "hero/tuck", 4));
    assert_eq!(at(&retimed, "hero/tuck", 11), at(&fresh, "hero/tuck", 5));
}

#[test]
fn bad_sidecars_name_the_file_and_frame_or_tag() {
    for (bad, need) in [
        (SHEET.replace("\"to\":2", "\"to\":3"), "tuck"),
        (
            SHEET.replacen("\"x\":2,\"y\":0", "\"x\":5,\"y\":0", 1),
            "land",
        ),
        (
            SHEET.replacen("\"duration\":45", "\"duration\":1", 1),
            "idle",
        ),
        (
            SHEET.replace("\"filename\":\"tuck\"", "\"filename\":\"other\""),
            "frame 1",
        ),
    ] {
        let errors = bake(&inputs(SHEET, &bad), &Memo::default(), Seeds::default())
            .err()
            .unwrap();
        assert!(
            errors
                .iter()
                .any(|e| e.file.ends_with(".json") && e.fault.message.contains(need)),
            "{errors:?}"
        );
    }
}

#[test]
fn disk_bake_keeps_gameplay_clips_across_outfit_changes() {
    let art = SHEET
        .replace(r#""hitbox""#, r#""art-hitbox""#)
        .replace(r#""lift""#, r#""art-lift""#);
    let input = inputs(&art, SHEET);
    let dir = std::env::temp_dir().join(format!("aseprite-outfit-{}", std::process::id()));
    let assets = dir.join("assets");
    let out = dir.join("out");
    std::fs::create_dir_all(&assets).unwrap();
    for (path, bytes) in &input.files {
        std::fs::write(assets.join(path), bytes).unwrap();
    }
    let publish = || {
        bake_dir(
            &assets,
            &out,
            input.declared.clone(),
            vec![],
            input.hz,
            Seeds::default(),
        )
        .unwrap()
    };
    let first = publish();
    let clips = std::fs::read(out.join("model-clips")).unwrap();
    assert_eq!(clips, exact_game_core::data::encode(&first.baked.clips));
    assert_eq!(at(&first.baked, "hero/tuck", 5).2, 2.);
    let second = publish();
    assert_eq!(first.baked.catalogue, second.baked.catalogue);
    assert_eq!(second.baked.work.decoded, 0);
    assert_eq!(clips, std::fs::read(out.join("model-clips")).unwrap());
    std::fs::write(assets.join("coat.png"), picture(4, 2, 7)).unwrap();
    let swapped = publish();
    assert_ne!(swapped.baked.records, first.baked.records);
    assert_eq!(clips, std::fs::read(out.join("model-clips")).unwrap());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn seeded_subtick_duration_names_the_collapsed_boundary() {
    let short = SHEET.replacen(r#""duration":45"#, r#""duration":1"#, 1);
    let errors = bake(&inputs(&short, &short), &Memo::default(), Seeds::default())
        .err()
        .unwrap();
    assert!(
        errors.iter().any(|e| e.file.ends_with(".json")
            && ["tag", "frame", "idle", "boundary"]
                .iter()
                .all(|word| e.fault.message.contains(word))),
        "{errors:?}"
    );
}
