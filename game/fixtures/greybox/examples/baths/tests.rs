use super::*;
use native::{held, Command, Event, Surface};
use serde_json::{json, Value};
use std::time::Duration;

#[test]
fn seeded_file_replacement_survives_a_broken_save() {
    let dir = std::env::temp_dir().join(format!(
        "baths-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("shot.json");
    std::fs::write(&file, "{}").unwrap();
    let (post, events) = mpsc::channel();
    let _watch = watch(file.clone(), read(&file), move |k, v| {
        let _ = post.send(Event::Message(k, v));
    });
    let (mut world, _) = held::run(
        &options(Shot::default()),
        &Command {
            held: true,
            ..Command::default()
        },
    )
    .unwrap();
    let reader = world.reader();
    let mut update = || {
        world
            .apply(events.recv_timeout(Duration::from_secs(3)).unwrap())
            .unwrap();
        world.session.advance(1).unwrap();
        let mut reply = None;
        world
            .read(&reader, &mut |sim, unread| {
                reply = Changes.record(sim, unread)
            })
            .unwrap();
        serde_json::from_str::<Value>(&reply.unwrap()).unwrap()
    };
    let first =
        parse(r#"{"slide_x":-2,"sun":[1,2,-3],"materials":{"planks.bridge":{"preset":"walnut"}}}"#)
            .unwrap();
    edit::write_shot(&file, first).unwrap();
    assert_eq!(decode(&read(&file)).unwrap(), first);
    let accepted = update();
    assert!(accepted["error"].is_null());
    assert_eq!(accepted["settings"], edit::settings(first));
    for bad in [
        "{",
        r#"{"slide_x":1,"walker_x":3}"#,
        r#"{"materials":{"slide":{"roughness":-1}}}"#,
    ] {
        let tmp = file.with_extension("new");
        std::fs::write(&tmp, bad).unwrap();
        std::fs::rename(tmp, &file).unwrap();
        let refused = update();
        assert!(refused["error"].is_string());
        assert_eq!(refused["settings"], accepted["settings"]);
    }
    edit::write_shot(&file, Shot::default()).unwrap();
    let fixed = update();
    assert_eq!(fixed["settings"], edit::settings(Shot::default()));
    assert_eq!(
        fixed["tick"].as_u64().unwrap(),
        accepted["tick"].as_u64().unwrap() + 4
    );
    drop(_watch);
    std::fs::remove_file(file).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn seeded_post_and_flume_cannot_spawn_on_the_player() {
    for (phase, at) in [
        (trip::Mode::Walk, V::new(-1.19, 2.12, -3.24)),
        (trip::Mode::Swim, V::new(-2., 0.54, 1.5)),
    ] {
        let mut player = Trip::default();
        player.mode = phase;
        player.at = at;
        assert!(player.relocate(0.65).is_ok());
        assert!(player.relocate(-2.).is_err());
    }
}

#[test]
fn seeded_editor_compares_the_same_tick() {
    use exact_gpu_device::Capabilities;
    if let Err(e) = pollster::block_on(exact_gpu_wgpu::WgpuDevice::new(Capabilities::default())) {
        eprintln!("unverified on this host: {e}");
        return;
    }
    let shot = parse(include_str!("crossing.json")).unwrap();
    let command = Command {
        held: true,
        ticks: 239,
        size: Some([480., 270.]),
        ..Command::default()
    };
    let mut editor = edit::Editor::open(&options(shot), command).unwrap();
    let mut ask = |v: Value| editor.reply(&v.to_string()).unwrap();
    let mark = ask(json!({"mark":true}));
    let region = json!({"measure":[120,68,240,135]});
    assert_eq!(ask(region.clone())["rms_delta"], 0.0);
    let blocked = ask(json!({"step":1}));
    assert!(ask(region.clone())["rms_delta"].as_f64().unwrap() > 0.);
    let query = json!({"pick":[240,135]});
    assert_eq!(ask(query.clone())["visible_pixels"], 0);
    assert_eq!(ask(json!({"restore":true})), mark);
    for bad in [
        json!({"set":{"slide_x":-2,"walker_x":1}}),
        json!({"step":0}),
        json!({"measure":[0,0,0,1]}),
        json!({"measure":[0,0,480,271]}),
        json!({"measure":[4294967295_u32,1,2,2]}),
        json!({"set":{"slide_x":2},"step":2}),
    ] {
        let refusal = ask(bad);
        assert!(refusal["error"].is_string());
        assert_eq!(refusal["tick"], mark["tick"]);
        assert_eq!(refusal["hash"], mark["hash"]);
    }
    let moved = ask(json!({"set":{"walker_x":5.25}}));
    assert_eq!(moved["tick"], blocked["tick"]);
    assert_eq!(moved["eye"], blocked["eye"]);
    assert_ne!(moved["hash"], blocked["hash"]);
    assert!(ask(query)["visible_pixels"].as_u64().unwrap() > 0);
    assert_eq!(ask(json!({"restore":true})), mark);
    assert_eq!(ask(region.clone())["rms_delta"], 0.0);
    assert_eq!(ask(json!({"step":1})), blocked);
    ask(json!({"mark":true}));
    assert_eq!(ask(region)["mark_tick"], 240);
}

#[test]
fn seeded_measurement_distinguishes_brightness_contrast_and_alpha() {
    let before = [0; 12];
    let after = [76, 12, 34, 255, 0, 0, 0, 255, 255, 255, 255, 255];
    let stats = edit::compare(&before, &after, [3, 1], [1, 0, 2, 1]).unwrap();
    let near = |name: &str, n: f64| assert!((stats[name].as_f64().unwrap() - n).abs() < 0.001);
    near("luma_mean", 127.5);
    near("luma_stddev", 127.5);
    near("rms_delta", 255. / 2f64.sqrt());
    near("clipped_fraction", 0.5);
    near("rgb_rms_delta", 255. / 2f64.sqrt());
    assert_eq!(stats["changed_pixels"], 1);
}

fn preview(shot: Shot) -> Option<edit::Editor> {
    if let Err(reason) = pollster::block_on(exact_gpu_wgpu::WgpuDevice::new(
        exact_gpu_device::Capabilities::default(),
    )) {
        eprintln!("unverified on this host: {reason}");
        return None;
    }
    let command = Command {
        held: true,
        ticks: 240,
        size: Some([960., 540.]),
        ..Command::default()
    };
    let shot = Shot {
        visitors: false,
        travel: V::ZERO,
        ..shot
    };
    Some(edit::Editor::open(&options(shot), command).unwrap())
}

#[test]
fn seeded_window_grid_preserves_contrast_in_motion() {
    let shot = Shot::default();
    let eye = Trip::default().camera(shot, 240).0;
    let Some(mut editor) = preview(Shot { eye, ..shot }) else {
        return;
    };
    let mut pan = |strength: f32| {
        editor
            .reply(&json!({"set":{"smoothing":strength,"focus":[0.08,2.42,-0.78]}}).to_string())
            .unwrap();
        editor.reply(r#"{"mark":true}"#).unwrap();
        editor
            .reply(r#"{"set":{"focus":[0.086,2.42,-0.78]}}"#)
            .unwrap();
        let stats = editor.reply(r#"{"measure":[300,0,650,230]}"#).unwrap();
        let spread = stats["luma_stddev"].as_f64().unwrap();
        let delta = stats["rms_delta"].as_f64().unwrap();
        eprintln!("smoothing {strength}, contrast {spread}, motion {delta}");
        // A flat image cannot pass merely by producing the same colour twice.
        spread > 52. && delta < spread * 0.19
    };
    assert!(!pan(0.));
    assert!(pan(shot.smoothing));
}

#[test]
fn seeded_material_and_light_previews() {
    let Some(mut editor) = preview(Shot::default()) else {
        return;
    };
    // Reuse the GPU and loaded hall. Each case starts from the same frame.
    for check in [
        seeded_light_controls_isolate_the_balconies,
        seeded_bounce_can_be_isolated_at_a_held_tick,
        seeded_occluded_sun_does_not_shine_through_a_brace,
        seeded_pick_distinguishes_a_face_from_its_owner,
        seeded_finishes_change_the_picked_surface_and_survive_reload,
        seeded_preview_reports_colour_and_writes_both_frames,
        seeded_finish_comparison_holds_time_and_keeps_the_edit_checkpoint,
    ] {
        check(&mut editor);
        let restored = editor.reply(r#"{"restore":true}"#).unwrap();
        assert_eq!(restored["tick"], 240);
        assert!(restored["error"].is_null());
    }
    // This case deliberately replaces the initial mark.
    seeded_bounce_replays_without_pixel_noise(&mut editor);
}

fn seeded_light_controls_isolate_the_balconies(editor: &mut edit::Editor) {
    let mut ask = |s: &str| editor.reply(s).unwrap();
    let wall = r#"{"measure":[0,40,240,200]}"#;
    let window = r#"{"measure":[570,40,360,200]}"#;
    let mean = |v: Value| v["luma_mean"].as_f64().unwrap();
    let lit = mean(ask(wall));
    let sky = mean(ask(window));
    ask(r#"{"set":{"balcony_cd":0}}"#);
    let dark = mean(ask(wall));
    let same = mean(ask(window));
    eprintln!("lamps {lit} -> {dark}, windows {sky} -> {same}");
    assert!(lit > dark + 1.);
    assert!((sky - same).abs() < 0.5);
    ask(r#"{"set":{"sun_lux":0}}"#);
    assert!(mean(ask(window)) < sky - 1.);
    ask(r#"{"set":{"sky_fill":0}}"#);
    assert!(mean(ask(wall)) < dark - 5.);
}

#[test]
fn seeded_still_water_and_ripple_motion() {
    let Some(mut editor) = preview(Shot::default()) else {
        return;
    };
    let mut motion = |ripples: f32| {
        editor
            .reply(&json!({"set":{"ripples":ripples}}).to_string())
            .unwrap();
        editor.reply(r#"{"mark":true}"#).unwrap();
        editor.reply(r#"{"step":1}"#).unwrap();
        let stats = editor.reply(r#"{"measure":[765,439,175,91]}"#).unwrap();
        eprintln!("{stats}");
        stats["rms_delta"].as_f64().unwrap()
    };
    assert!(motion(0.) < 0.01);
    assert!((0.5..3.).contains(&motion(0.83)));
}

fn seeded_bounce_can_be_isolated_at_a_held_tick(editor: &mut edit::Editor) {
    let mut ask = |v: Value| editor.reply(&v.to_string()).unwrap();
    let set = |bounce| {
        json!({"set":{
            "bounce":bounce, "visitors":true, "eye":[-6.99,2.11,-3.41],
            "focus":[-7.7,2.12,-4], "lens":0.67
        }})
    };
    let cheek = json!({"measure":[410,230,140,96]});
    let window = json!({"measure":[709,120,95,85]});
    let mean = |v: Value| v["luma_mean"].as_f64().unwrap();
    let off = ask(set(0));
    assert_eq!(off["settings"]["bounce"].as_f64(), Some(0.));
    let dark = mean(ask(cheek.clone()));
    let sky = mean(ask(window.clone()));
    ask(json!({"restore":true}));
    let on = ask(set(1));
    assert_eq!(off["tick"], on["tick"]);
    assert!(mean(ask(cheek)) > dark + 6.);
    assert!((mean(ask(window)) - sky).abs() < 0.5);
    let mut unlit = |gain| {
        ask(json!({"restore":true}));
        ask(json!({"set":{"bounce":gain, "sun_lux":0, "sky_fill":0}}));
        ask(json!({"measure":[0,0,960,540]}))
    };
    assert_eq!(unlit(0), unlit(2));
}

#[test]
fn seeded_brass_and_skin_do_not_share_the_finish_of_wood_and_cloth() {
    let meshes = hall::meshes();
    let mut surfaces = std::collections::BTreeMap::new();
    hall::instances(Shot::default(), 240, |name, i, _| {
        surfaces.insert(name, meshes[i].1);
    });
    assert!(surfaces["slide.brass"].metallic > 0.9 && surfaces["slide"].metallic == 0.);
    assert_ne!(
        surfaces["planks"].pattern,
        surfaces["planks.bridge"].pattern
    );
    for (face, coat) in [
        ("guests.skin", "guests"),
        ("walker.skin", "walker"),
        ("walker.hand.l", "walker.arm.l"),
    ] {
        assert!(surfaces[face].translucency > 0. && surfaces[coat].translucency == 0.);
    }
}

fn seeded_pick_distinguishes_a_face_from_its_owner(editor: &mut edit::Editor) {
    let mut ask = |v: Value| editor.reply(&v.to_string()).unwrap();
    ask(
        json!({"set":{"visitors":true,"eye":[-6.99,2.11,-3.41],"focus":[-7.7,2.12,-4],"lens":0.67}}),
    );
    let cheek = ask(json!({"pick":[440,260],"target":"guests"}));
    let coat = ask(json!({"pick":[380,460],"target":"guests"}));
    assert_eq!(cheek["hit"]["object"], "guests");
    assert_eq!(cheek["material"]["part"], "guests.skin");
    assert_ne!(coat["material"], cheek["material"]);
    assert_eq!(coat["visible_pixels"], cheek["visible_pixels"]);
}

fn seeded_occluded_sun_does_not_shine_through_a_brace(editor: &mut edit::Editor) {
    editor
        .reply(r#"{"set":{"eye":[1.82,2.85,-2.15],"focus":[0.65,2.72,-4.69],"lens":0.9}}"#)
        .unwrap();
    let stats = editor.reply(r#"{"measure":[368,192,32,32]}"#).unwrap();
    assert!(stats["luma_mean"].as_f64().unwrap() < 145., "{stats}");
}

fn seeded_bounce_replays_without_pixel_noise(editor: &mut edit::Editor) {
    let mut ask = |s| editor.reply(s).unwrap();
    let region = r#"{"measure":[0,0,960,540]}"#;
    ask(r#"{"set":{"bounce":0}}"#);
    ask(r#"{"mark":true}"#);
    ask(r#"{"set":{"bounce":1}}"#);
    assert!(ask(region)["rms_delta"].as_f64().unwrap() > 0.5);
    ask(r#"{"mark":true}"#);
    for _ in 0..8 {
        ask(r#"{"step":1}"#);
        ask(r#"{"restore":true}"#);
        assert_eq!(ask(region)["rms_delta"], 0.);
    }
}

fn seeded_finishes_change_the_picked_surface_and_survive_reload(editor: &mut edit::Editor) {
    let mut ask = |v: Value| editor.reply(&v.to_string()).unwrap();
    let catalog = ask(json!({"library":true}));
    assert!(catalog["presets"]["walnut"].is_object());
    assert!(catalog["parts"]["planks.bridge"].is_object());
    let view = ask(json!({"view":"deck"}));
    assert!(view["error"].is_null(), "{view}");
    let query = json!({"pick":[480,338],"target":"planks"});
    let before = ask(query.clone());
    let changed =
        ask(json!({"set":{"materials":{"planks.bridge":{"preset":"walnut","roughness":0.23}}}}));
    let after = ask(query.clone());
    assert_eq!(after["hit"], before["hit"]);
    assert_eq!(after["material"]["roughness"], 0.23);
    assert_eq!(
        after["material"]["tint"],
        catalog["presets"]["walnut"]["tint"]
    );
    assert_eq!(after["material"]["pattern"], "TimberX");
    assert_eq!(
        edit::settings(parse(&changed["settings"].to_string()).unwrap()),
        changed["settings"]
    );
    for bad in [
        json!({"planks.bridge":{"preset":"unknown"}}),
        json!({"bridge":{"roughness":0.4}}),
        json!({"planks":{"roughness":0.1},"planks.bridge":{"tint":[0,1,1.5]}}),
        json!({"planks.bridge":{"roughness":-0.1}}),
        json!({"planks.bridge":{"rough":0.2}}),
    ] {
        let rejected = ask(json!({"set":{"materials":bad}}));
        assert!(rejected["error"].is_string());
        assert_eq!(rejected["hash"], changed["hash"]);
    }
    ask(json!({"set":{"materials":{"planks.bridge":null}}}));
    assert_eq!(ask(query)["material"], before["material"]);
}

fn seeded_finish_comparison_holds_time_and_keeps_the_edit_checkpoint(editor: &mut edit::Editor) {
    let mut ask = |v: Value| editor.reply(&v.to_string()).unwrap();
    let mark = ask(json!({"mark":true}));
    let state = ask(json!({"step":20}));
    let point = ask(json!({"pick":[480,270]}));
    let compare = |material: Value| json!({"compare":{"view":"deck","materials":material}});
    let same = ask(compare(json!({"planks.bridge":null})));
    assert_eq!(same["rms_delta"], 0.);
    let cmd = compare(json!({"planks.bridge":{"preset":"walnut"}}));
    let changed = ask(cmd.clone());
    assert_eq!(changed["tick"], state["tick"].as_u64().unwrap() + 1);
    assert!(changed["rms_delta"].as_f64().unwrap() > 3.);
    assert_eq!(ask(cmd), changed);
    assert_eq!(ask(json!({"pick":[480,270]})), point);
    let error = ask(compare(json!({"planks.bridge":{"clearcoat":2}})));
    assert_eq!(error["hash"], state["hash"]);
    assert!(error["error"].is_string());
    assert_eq!(ask(json!({"restore":true})), mark);
}

#[test]
fn seeded_finish_fields_and_views_keep_their_identity() {
    let mut shot = parse(r#"{"slide_x":-2,"visitors":false}"#).unwrap();
    let catalog = finish::library(shot);
    assert_eq!(
        catalog["parts"].as_object().unwrap().len(),
        hall::PART_COUNT
    );
    assert_eq!(catalog["views"]["flume"]["focus"][0], -2.);
    for view in catalog["views"].as_object().unwrap().values() {
        let reference = patch(edit::settings(shot), view.as_object().unwrap().clone()).unwrap();
        assert_eq!(reference.slide_x, shot.slide_x);
        assert!(!reference.guide);
    }
    let mut changes = json!({});
    for name in hall::parts() {
        changes[name] = json!({"preset":"bronze","emissive":[3.5,2.,0.1],"pattern_scale":3.25,"pattern_strength":0.8,"translucency":0.13});
    }
    finish::patch(&mut shot.materials, &changes).unwrap();
    let text = serde_json::to_string_pretty(&edit::settings(shot)).unwrap();
    assert!(text.len() <= 16384);
    assert_eq!(parse(&text).unwrap(), shot);
    let mut settings = edit::settings(shot);
    settings["materials"]["slide"]["pattern_strength"] = 1.1.into();
    assert!(parse(&settings.to_string()).is_err());
    let m = shot.material("slide").apply(hall::materials()[4]);
    assert_eq!(m.clearcoat, 0.06);
    assert_eq!(m.roughness, 0.39);
    assert_eq!(m.emissive, [3.5, 2., 0.1]);
    assert_eq!(m.translucency, 0.13);
    assert_eq!(m.pattern_scale, 3.25);
    assert_eq!(m.pattern_strength, 0.8);
    assert_eq!(m.pattern, exact_game_3d::SurfacePattern::TimberZ);
    let light = Lighting::twilight();
    let tinted = hall::bounce(&light, &shot).patches;
    let plain = hall::bounce(&light, &Shot::default()).patches;
    assert_eq!(tinted[0], plain[0]);
    assert!(tinted[1].radiance[0] < plain[1].radiance[0] * 0.1);
}

fn seeded_preview_reports_colour_and_writes_both_frames(editor: &mut edit::Editor) {
    let mut ask = |v: Value| editor.reply(&v.to_string()).unwrap();
    let path = std::env::temp_dir().join(format!("finish-{}-pair.png", std::process::id()));
    let report = ask(
        json!({"compare":{"view":"deck","materials":{"planks.bridge":{"pattern_strength":0}},"rect":[320,290,300,185],"png":path}}),
    );
    assert!(
        report["changed_pixels"].as_u64().unwrap() > 1000,
        "{report}"
    );
    assert!(report["rgb_rms_delta"].as_f64().unwrap() > 1.);
    let bytes = std::fs::read(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    assert_eq!(&bytes[16..20], &1920u32.to_be_bytes());
    assert_eq!(&bytes[20..24], &540u32.to_be_bytes());
    let hidden = ask(json!({"compare":{"materials":{"guests":{"preset":"wool"}}}}));
    assert_eq!(hidden["changed_pixels"], 0);
}
