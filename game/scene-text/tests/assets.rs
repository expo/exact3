//! A handle-typed value in a scene or a table is written as its path (LLP
//! 1183.006 B2, amending LLP 1183.004 §9): the checker writes the path's hash,
//! eight bytes, and lists each handle with its file and line; the bake refuses
//! one that names no file, at that line, with the nearest path.

use exact_game_asset::{Picture, Sound};
use exact_game_asset_bake::{bake, Inputs, Memo, Named, Seeds};
use exact_game_core::data::fnv1a;
#[cfg(debug_assertions)]
use exact_game_core::data::{decode, encode};
#[cfg(debug_assertions)]
use exact_game_scene::{Bundle, Scenes};
use exact_game_scene_text::{check, Desc};

mod shown {
    use exact_game_asset::{Picture, Sound};
    use exact_game_core::*;
    #[derive(Clone, Copy, Debug, PartialEq, Data)]
    pub struct Shown {
        pub picture: Picture,
        pub cry: Sound,
    }
    components! { saved: [Shown], }
    pub struct G;
    impl Game for G {
        type Args = ();
        fn registration() -> Registration {
            Registration::new().list(list())
        }
        fn setup(_: &mut World, _: &()) {}
        fn tick(_: &mut World, _: &Input, _: &()) {}
    }
}

fn desc() -> Desc {
    let d = exact_game_core::authoring::describe::<shown::G, ()>().expect("described");
    Desc::read(&d.export()).expect("it reads")
}

const SCENE: &str = "scene camp\n  entity keeper\n    Shown { picture: \"art/keeper.png\", cry: \"sfx/cry.wav\" }\n";

#[test]
fn a_handle_is_written_as_its_paths_hash_and_listed_with_its_line() {
    let v = check(&desc(), &[("camp.scene".into(), SCENE.into())]);
    assert!(v.diagnostics.is_empty(), "{}", v.report());
    let listed: Vec<_> = v
        .assets
        .iter()
        .map(|h| (h.path.as_str(), h.kind, h.pos.line))
        .collect();
    assert_eq!(listed, [("art/keeper.png", 1, 3), ("sfx/cry.wav", 2, 3)]);
    let row = &v.parts[0].entities[0].components[0].1.bytes;
    let want = [
        Picture::named("art/keeper.png").0,
        Sound::named("sfx/cry.wav").0,
    ];
    assert_eq!(row[..], want.map(u64::to_le_bytes).concat());
    assert_eq!(want[0], fnv1a(b"art/keeper.png"));
}

#[test]
fn a_handle_written_as_a_number_is_refused() {
    let text = SCENE.replace("\"art/keeper.png\"", "5");
    let v = check(&desc(), &[("camp.scene".into(), text)]);
    assert_eq!(v.diagnostics.len(), 1, "{}", v.report());
    assert_eq!(v.diagnostics[0].fault.id, "K-value-kind");
}

#[test]
fn a_handle_that_names_no_file_is_refused_at_its_line() {
    let v = check(&desc(), &[("content/camp.scene".into(), SCENE.into())]);
    let named = (v.assets.iter())
        .map(|h| Named {
            path: h.path.clone(),
            kind: [
                exact_game_asset::Kind::Picture,
                exact_game_asset::Kind::Sound,
            ][h.kind as usize - 1],
            file: h.file.clone(),
            line: h.pos.line,
        })
        .collect();
    let keeper = b"not read: the refusal comes first".to_vec();
    let files = vec![
        ("art/keeper.png".into(), keeper),
        ("sfx/cries.wav".into(), Vec::new()),
    ];
    let inputs = Inputs {
        root: "assets".into(),
        files,
        declared: Vec::new(),
        named,
        hz: 60,
    };
    let refused = bake(&inputs, &Memo::default(), Seeds::default())
        .err()
        .expect("refused");
    assert_eq!(refused.len(), 1, "{refused:?}");
    let r = &refused[0];
    let got = (
        r.fault.id,
        r.file.as_str(),
        r.line,
        r.fault.nearest.as_deref(),
    );
    assert_eq!(
        got,
        ("A-missing", "content/camp.scene", 3, Some("sfx/cries.wav"))
    );
}

/// A WAV of one channel at 8,000 Hz, sixteen bits, of `samples`.
fn wav(samples: &[i16]) -> Vec<u8> {
    let data: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
    let mut fmt = vec![1, 0, 1, 0];
    fmt.extend(8_000u32.to_le_bytes());
    fmt.extend(16_000u32.to_le_bytes());
    fmt.extend([2, 0, 16, 0]);
    let mut body = b"WAVE".to_vec();
    for (id, chunk) in [(b"fmt ", &fmt), (b"data", &data)] {
        body.extend(id);
        body.extend((chunk.len() as u32).to_le_bytes());
        body.extend(chunk);
    }
    [&b"RIFF"[..], &(body.len() as u32).to_le_bytes(), &body].concat()
}

/// A game's files in a scratch directory: its description, its content and
/// its assets; and where the command writes.
struct Dirs {
    root: std::path::PathBuf,
}

impl Dirs {
    fn new(tag: &str) -> Dirs {
        let root = std::env::temp_dir().join(format!("scene-check-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["content", "assets/art", "assets/sfx", "out"] {
            std::fs::create_dir_all(root.join(d)).expect("a scratch directory");
        }
        let d = exact_game_core::authoring::describe::<shown::G, ()>().expect("described");
        std::fs::write(root.join("description"), d.export()).unwrap();
        let keeper = include_bytes!("../../asset-bake/tests/files/rgba8.png");
        std::fs::write(root.join("assets/art/keeper.png"), keeper).unwrap();
        std::fs::write(root.join("assets/sfx/cry.wav"), wav(&[1, -1, 2])).unwrap();
        Dirs { root }
    }

    fn put(&self, path: &str, bytes: &[u8]) {
        std::fs::write(self.root.join(path), bytes).unwrap();
    }

    fn args(&self) -> Vec<String> {
        let at = |p: &str| self.root.join(p).display().to_string();
        let args = [
            at("description"),
            at("content"),
            "--bake".into(),
            at("out/bundle"),
        ];
        [
            &args[..],
            &["--assets".into(), at("assets"), at("out/assets")],
        ]
        .concat()
    }

    #[cfg(debug_assertions)]
    fn scene_args(&self, content: &str, out: &str) -> Vec<String> {
        let at = |p: &str| self.root.join(p).display().to_string();
        vec![at("description"), at(content), "--bake".into(), at(out)]
    }

    #[cfg(debug_assertions)]
    fn combined_args(&self, content: &str, out: &str) -> Vec<String> {
        let at = |p: &str| self.root.join(p).display().to_string();
        vec![
            at("description"),
            at(content),
            "--bake".into(),
            at(out),
            "--assets".into(),
            at("assets"),
            at("out"),
        ]
    }

    /// Every file the command wrote, by its path under `out`.
    fn written(&self) -> Vec<(String, Vec<u8>)> {
        fn walk(dir: &std::path::Path, prefix: &str, out: &mut Vec<(String, Vec<u8>)>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let name = format!("{prefix}{}", e.file_name().to_string_lossy());
                match e.path().is_dir() {
                    true => walk(&e.path(), &format!("{name}/"), out),
                    false => out.push((name, std::fs::read(e.path()).unwrap())),
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.root.join("out"), "", &mut out);
        out.sort();
        out
    }
}

impl Drop for Dirs {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn a_page_without_assets_cannot_publish_a_file_handle() {
    let dirs = Dirs::new("no-assets");
    let mut args = dirs.args()[..4].to_vec();
    dirs.put("content/camp.scene", SCENE.as_bytes());
    args.push("--no-assets".into());
    assert_eq!(exact_game_scene_text::command(&args), 1);
    assert!(dirs.written().is_empty());
    dirs.put("content/camp.scene", b"");
    assert_eq!(exact_game_scene_text::command(&args), 0);
}

/// Runs the command once to write its outputs, then once more after one pass
/// is made to refuse and the other is given something new to write: the exit
/// code, and whether the first run's outputs are as they were.
fn second_run_refused(
    scene_refuses: bool,
    seed: Option<exact_game_scene_text::Seed>,
) -> (u8, bool) {
    let dirs = Dirs::new(&format!("{scene_refuses}-{}", seed.is_some()));
    dirs.put("content/camp.scene", SCENE.as_bytes());
    assert_eq!(exact_game_scene_text::command(&dirs.args()), 0);
    let before = dirs.written();
    assert!(before.len() > 4, "{} files", before.len());
    let (scene, keeper): (String, &[u8]) = match scene_refuses {
        // The scene refuses; the assets would write a repainted keeper.
        true => (
            SCENE.replace("\"sfx/cry.wav\"", "5"),
            include_bytes!("../../asset-bake/tests/files/greyalpha8.png"),
        ),
        // The scene names a picture that is not there, and would write a new bundle.
        false => (SCENE.replace("keeper.png", "keeper2.png"), &[]),
    };
    dirs.put("content/camp.scene", scene.as_bytes());
    if !keeper.is_empty() {
        dirs.put("assets/art/keeper.png", keeper);
    }
    let args = dirs.args();
    let code = match seed {
        None => exact_game_scene_text::command(&args),
        #[cfg(debug_assertions)]
        Some(seed) => exact_game_scene_text::command_seeded(&args, seed),
        #[cfg(not(debug_assertions))]
        Some(_) => unreachable!("a seed is planted in a development build alone"),
    };
    (code, dirs.written() == before)
}

#[test]
fn the_command_writes_nothing_unless_both_passes_pass() {
    for scene_refuses in [false, true] {
        let got = second_run_refused(scene_refuses, None);
        assert_eq!(got, (1, true), "the scene refuses: {scene_refuses}");
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_each_pass_written_as_it_passes_is_refused() {
    let seed = exact_game_scene_text::Seed::WrittenBeforeChecked;
    for scene_refuses in [false, true] {
        let got = second_run_refused(scene_refuses, Some(seed));
        assert_eq!(got, (1, false), "the scene refuses: {scene_refuses}");
    }
}

#[cfg(debug_assertions)]
#[test]
fn a_directory_entry_error_refuses_the_command() {
    let dirs = Dirs::new("entry-error");
    dirs.put("content/camp.scene", SCENE.as_bytes());
    let code = exact_game_scene_text::command_seeded(
        &dirs.args(),
        exact_game_scene_text::Seed::DirectoryEntryError,
    );
    assert_eq!(code, 2);
}

#[cfg(debug_assertions)]
#[test]
fn an_interrupted_bundle_write_leaves_the_previous_pair() {
    let dirs = Dirs::new("bundle-interrupted");
    dirs.put("content/camp.scene", SCENE.as_bytes());
    let args = dirs.scene_args("content", "out/bundle");
    assert_eq!(exact_game_scene_text::command(&args), 0);
    let read_pair = || {
        [
            std::fs::read(dirs.root.join("out/bundle")).unwrap(),
            std::fs::read(dirs.root.join("out/bundle.keys")).unwrap(),
        ]
    };
    let before = read_pair();
    dirs.put(
        "content/camp.scene",
        SCENE
            .replace("entity keeper", "entity keeper_after")
            .as_bytes(),
    );
    let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        exact_game_scene_text::command_between(&args, &mut |_| panic!("interrupted"))
    }));
    assert!(stopped.is_err());
    assert_eq!(read_pair(), before);
}

#[cfg(debug_assertions)]
#[test]
fn key_texts_name_only_the_bundle_they_were_baked_with() {
    let dirs = Dirs::new("bundle-key-identity");
    for (content, out, entity) in [
        ("content-a", "out/a", "keeper_a"),
        ("content-b", "out/b", "keeper_b"),
    ] {
        std::fs::create_dir_all(dirs.root.join(content)).unwrap();
        dirs.put(
            &format!("{content}/camp.scene"),
            SCENE.replace("keeper", entity).as_bytes(),
        );
        let args = dirs.scene_args(content, out);
        assert_eq!(exact_game_scene_text::command(&args), 0);
    }
    let read = |name: &str| {
        let bytes = std::fs::read(dirs.root.join(format!("out/{name}"))).unwrap();
        let bundle = decode::<Bundle>(&bytes).expect("the published bundle loads");
        let keys = std::fs::read(dirs.root.join(format!("out/{name}.keys"))).unwrap();
        (Scenes::new(bundle), keys)
    };
    let (a, a_keys) = read("a");
    let (b, b_keys) = read("b");
    let old = encode(&vec![String::from("keeper_a")]).len();
    println!("key texts: {old} bytes before, {} after", a_keys.len());
    assert_eq!(a_keys.len(), old + 8);
    assert!(a.name_keys(&a_keys));
    assert!(b.name_keys(&b_keys));
    let (b, _) = read("b");
    assert!(
        !b.name_keys(&a_keys),
        "keys from another bake were accepted"
    );
    let (b, _) = read("b");
    assert!(
        b.name_keys_unchecked(&a_keys),
        "the comparison seed did not accept another bake's keys"
    );
}

#[cfg(debug_assertions)]
#[test]
fn every_bundle_publication_boundary_loads_one_safe_pair() {
    for stop in 0..4 {
        let dirs = Dirs::new(&format!("bundle-boundary-{stop}"));
        for (content, out, entity) in [
            ("content-a", "out/a", "keeper_a"),
            ("content-b", "out/b", "keeper_b"),
        ] {
            std::fs::create_dir_all(dirs.root.join(content)).unwrap();
            dirs.put(
                &format!("{content}/camp.scene"),
                SCENE.replace("keeper", entity).as_bytes(),
            );
            assert_eq!(
                exact_game_scene_text::command(&dirs.scene_args(content, out)),
                0
            );
        }
        let pair = |name: &str| {
            [
                std::fs::read(dirs.root.join(format!("out/{name}"))).unwrap(),
                std::fs::read(dirs.root.join(format!("out/{name}.keys"))).unwrap(),
            ]
        };
        let (old, new) = (pair("a"), pair("b"));
        assert_eq!(
            exact_game_scene_text::command(&dirs.scene_args("content-a", "out/bundle")),
            0
        );
        let args = dirs.scene_args("content-b", "out/bundle");
        let mut boundary = 0;
        let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            exact_game_scene_text::command_between(&args, &mut |_| {
                if boundary == stop {
                    panic!("interrupted at publication boundary {stop}");
                }
                boundary += 1;
            })
        }));
        assert!(stopped.is_err(), "boundary {stop} was not reached");
        assert!(
            dirs.root.join("out/.bundle.staging").is_dir(),
            "boundary {stop} left no private staging directory"
        );
        let found = pair("bundle");
        let expected = match stop {
            0 | 1 => old.clone(),
            2 => [new[0].clone(), old[1].clone()],
            3 => new.clone(),
            _ => unreachable!(),
        };
        assert_eq!(found, expected, "boundary {stop}");
        let bundle = decode::<Bundle>(&found[0]).expect("the visible bundle loads");
        let scenes = Scenes::new(bundle);
        assert_eq!(scenes.name_keys(&found[1]), stop != 2, "boundary {stop}");
        if stop == 2 {
            let bundle = decode::<Bundle>(&found[0]).unwrap();
            assert!(Scenes::new(bundle).name_keys_unchecked(&found[1]));
        }
    }
}

#[cfg(debug_assertions)]
#[test]
fn a_next_bake_removes_a_killed_bakes_staging_file() {
    let dirs = Dirs::new("bundle-leftover");
    dirs.put("content/camp.scene", SCENE.as_bytes());
    let args = dirs.scene_args("content", "out/bundle");
    assert_eq!(exact_game_scene_text::command(&args), 0);
    dirs.put(
        "content/camp.scene",
        SCENE
            .replace("entity keeper", "entity keeper_after")
            .as_bytes(),
    );
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        exact_game_scene_text::command_between(&args, &mut |_| panic!("killed"))
    }));
    let staging = dirs.root.join("out/.bundle.staging");
    assert!(staging.is_dir());
    assert_eq!(std::fs::read_dir(&staging).unwrap().count(), 1);
    assert_eq!(exact_game_scene_text::command(&args), 0);
    assert!(!staging.exists());
}

#[cfg(debug_assertions)]
#[test]
fn seeded_direct_bundle_write_is_refused() {
    let dirs = Dirs::new("bundle-interrupted-seeded");
    dirs.put("content/camp.scene", SCENE.as_bytes());
    let args = dirs.scene_args("content", "out/bundle");
    assert_eq!(exact_game_scene_text::command(&args), 0);
    let before = std::fs::read(dirs.root.join("out/bundle")).unwrap();
    let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        exact_game_scene_text::command_seeded_between(
            &args,
            exact_game_scene_text::Seed::DirectBundleWrite,
            &mut |_| panic!("interrupted"),
        )
    }));
    assert!(stopped.is_err());
    assert_ne!(std::fs::read(dirs.root.join("out/bundle")).unwrap(), before);
}

#[cfg(debug_assertions)]
fn concurrent_bundle_publication(
    tag: &str,
    seed: Option<exact_game_scene_text::Seed>,
) -> ((u8, u8), bool) {
    use std::sync::mpsc::sync_channel;

    let dirs = Dirs::new(tag);
    for (dir, entity) in [("content-a", "keeper_a"), ("content-b", "keeper_b")] {
        std::fs::create_dir_all(dirs.root.join(dir)).unwrap();
        dirs.put(
            &format!("{dir}/camp.scene"),
            SCENE.replace("keeper", entity).as_bytes(),
        );
    }
    let a_alone = dirs.scene_args("content-a", "out/a");
    let b_alone = dirs.scene_args("content-b", "out/b");
    assert_eq!(exact_game_scene_text::command(&a_alone), 0);
    assert_eq!(exact_game_scene_text::command(&b_alone), 0);
    let pair = |name: &str| {
        [
            std::fs::read(dirs.root.join(format!("out/{name}"))).unwrap(),
            std::fs::read(dirs.root.join(format!("out/{name}.keys"))).unwrap(),
        ]
    };
    let complete = [pair("a"), pair("b")];
    let a = dirs.scene_args("content-a", "out/bundle");
    let b = dirs.scene_args("content-b", "out/bundle");
    let (opened, at_open) = sync_channel(0);
    let (resume, resumed) = sync_channel(0);
    let first = std::thread::spawn(move || {
        let mut paused = false;
        let mut between = |path: &std::path::Path| {
            if !paused && path.to_string_lossy().ends_with(".keys") {
                paused = true;
                opened.send(()).unwrap();
                resumed.recv().unwrap();
            }
        };
        match seed {
            Some(seed) => exact_game_scene_text::command_seeded_between(&a, seed, &mut between),
            None => exact_game_scene_text::command_between(&a, &mut between),
        }
    });
    at_open.recv().unwrap();
    let second = match seed {
        Some(seed) => exact_game_scene_text::command_seeded(&b, seed),
        None => exact_game_scene_text::command(&b),
    };
    resume.send(()).unwrap();
    let first = first.join().unwrap();
    let after = pair("bundle");
    ((first, second), complete.contains(&after))
}

#[cfg(debug_assertions)]
#[test]
fn concurrent_bundle_publication_leaves_one_complete_pair() {
    assert_eq!(
        concurrent_bundle_publication("bundle-concurrent", None),
        ((0, 2), true)
    );
}

#[cfg(debug_assertions)]
#[test]
fn seeded_unlocked_bundle_publication_is_refused() {
    let seed = exact_game_scene_text::Seed::BundleUnlocked;
    let (codes, _) = concurrent_bundle_publication("bundle-concurrent-seeded", Some(seed));
    assert_eq!(codes, (0, 0));
}

#[test]
fn an_asset_lock_refusal_leaves_the_previous_scene_outputs() {
    let dirs = Dirs::new("asset-lock");
    dirs.put("content/camp.scene", SCENE.as_bytes());
    let args = dirs.args();
    assert_eq!(exact_game_scene_text::command(&args), 0);
    let before = [
        std::fs::read(dirs.root.join("out/bundle")).unwrap(),
        std::fs::read(dirs.root.join("out/bundle.keys")).unwrap(),
    ];
    dirs.put(
        "content/camp.scene",
        SCENE
            .replace("entity keeper", "entity keeper_after")
            .as_bytes(),
    );
    let lock = std::fs::File::create(dirs.root.join("out/assets/.lock")).unwrap();
    lock.try_lock().unwrap();
    assert_eq!(exact_game_scene_text::command(&args), 2);
    let after = [
        std::fs::read(dirs.root.join("out/bundle")).unwrap(),
        std::fs::read(dirs.root.join("out/bundle.keys")).unwrap(),
    ];
    assert_eq!(after, before);
}

#[test]
fn an_impossible_scene_destination_refuses_before_assets_are_published() {
    let dirs = Dirs::new("scene-destination");
    dirs.put("content/camp.scene", SCENE.as_bytes());
    assert_eq!(exact_game_scene_text::command(&dirs.args()), 0);
    let assets = || {
        dirs.written()
            .into_iter()
            .filter(|(name, _)| name.starts_with("assets/"))
            .collect::<Vec<_>>()
    };
    let before = assets();
    dirs.put(
        "assets/art/keeper.png",
        include_bytes!("../../asset-bake/tests/files/greyalpha8.png"),
    );
    std::fs::create_dir(dirs.root.join("out/cannot-replace")).unwrap();
    let at = |path: &str| dirs.root.join(path).display().to_string();
    let args = vec![
        at("description"),
        at("content"),
        "--bake".into(),
        at("out/cannot-replace"),
        "--assets".into(),
        at("assets"),
        at("out/assets"),
    ];
    assert_eq!(exact_game_scene_text::command(&args), 2);
    assert_eq!(assets(), before, "asset outputs changed before refusal");
}

#[cfg(debug_assertions)]
#[test]
fn seeded_assets_published_before_scene_staging_are_refused() {
    let dirs = Dirs::new("scene-destination-seeded");
    dirs.put("content/camp.scene", SCENE.as_bytes());
    assert_eq!(exact_game_scene_text::command(&dirs.args()), 0);
    let assets = || {
        dirs.written()
            .into_iter()
            .filter(|(name, _)| name.starts_with("assets/"))
            .collect::<Vec<_>>()
    };
    let before = assets();
    dirs.put(
        "assets/art/keeper.png",
        include_bytes!("../../asset-bake/tests/files/greyalpha8.png"),
    );
    std::fs::create_dir(dirs.root.join("out/cannot-replace")).unwrap();
    let at = |path: &str| dirs.root.join(path).display().to_string();
    let args = vec![
        at("description"),
        at("content"),
        "--bake".into(),
        at("out/cannot-replace"),
        "--assets".into(),
        at("assets"),
        at("out/assets"),
    ];
    let seed = exact_game_scene_text::Seed::AssetsBeforeSceneStage;
    assert_eq!(exact_game_scene_text::command_seeded(&args, seed), 2);
    assert_ne!(
        assets(),
        before,
        "the mutation did not publish assets first"
    );
}

#[cfg(debug_assertions)]
fn combined_bake_stages_its_own_scene(
    tag: &str,
    seed: Option<exact_game_scene_text::Seed>,
) -> (u8, bool, bool) {
    let dirs = Dirs::new(tag);
    dirs.put("content/camp.scene", SCENE.as_bytes());
    let scene_only = dirs.scene_args("content", "out/scene");
    assert_eq!(exact_game_scene_text::command(&scene_only), 0);
    let before = std::fs::read(dirs.root.join("out/scene")).unwrap();
    dirs.put(
        "content/camp.scene",
        SCENE
            .replace("entity keeper", "entity keeper_after")
            .as_bytes(),
    );
    dirs.put(
        "assets/art/keeper.png",
        include_bytes!("../../asset-bake/tests/files/greyalpha8.png"),
    );
    let args = dirs.combined_args("content", "out/scene");
    let code = match seed {
        Some(seed) => exact_game_scene_text::command_seeded(&args, seed),
        None => exact_game_scene_text::command(&args),
    };
    (
        code,
        std::fs::read(dirs.root.join("out/scene")).unwrap() != before,
        dirs.root.join("out/catalogue").is_file(),
    )
}

#[cfg(debug_assertions)]
#[test]
fn a_combined_bake_keeps_its_own_staged_scene() {
    assert_eq!(
        combined_bake_stages_its_own_scene("combined-private-stage", None),
        (0, true, true)
    );
}

#[cfg(debug_assertions)]
#[test]
fn seeded_staging_beside_the_destination_is_refused() {
    let seed = exact_game_scene_text::Seed::StageBesideDestination;
    assert_eq!(
        combined_bake_stages_its_own_scene("combined-beside-seed", Some(seed)),
        (2, false, true)
    );
}

#[cfg(debug_assertions)]
fn overlapping_bundle_names(tag: &str, seeded: bool) -> ((u8, u8), bool) {
    use std::sync::mpsc::sync_channel;

    let dirs = Dirs::new(tag);
    for (content, entity) in [
        ("content-level", "keeper_level"),
        ("content-preview", "keeper_preview"),
    ] {
        std::fs::create_dir_all(dirs.root.join(content)).unwrap();
        dirs.put(
            &format!("{content}/camp.scene"),
            SCENE.replace("keeper", entity).as_bytes(),
        );
    }
    let preview = dirs.scene_args("content-preview", "out/level.preview");
    let level = dirs.scene_args("content-level", "out/level");
    let (staged, at_staged) = sync_channel(0);
    let (resume, resumed) = sync_channel(0);
    let first = std::thread::spawn(move || {
        let mut paused = false;
        let mut between = |path: &std::path::Path| {
            if !paused && path.to_string_lossy().ends_with(".keys") {
                paused = true;
                staged.send(()).unwrap();
                resumed.recv().unwrap();
            }
        };
        match seeded {
            true => exact_game_scene_text::command_seeded_between(
                &preview,
                exact_game_scene_text::Seed::StageBesideDestination,
                &mut between,
            ),
            false => exact_game_scene_text::command_between(&preview, &mut between),
        }
    });
    at_staged.recv().unwrap();
    let second = match seeded {
        true => exact_game_scene_text::command_seeded(
            &level,
            exact_game_scene_text::Seed::BroadStagingCleanup,
        ),
        false => exact_game_scene_text::command(&level),
    };
    resume.send(()).unwrap();
    let first = first.join().unwrap();
    let both = dirs.root.join("out/level").is_file()
        && dirs.root.join("out/level.keys").is_file()
        && dirs.root.join("out/level.preview").is_file()
        && dirs.root.join("out/level.preview.keys").is_file();
    ((first, second), both)
}

#[cfg(debug_assertions)]
#[test]
fn one_bundle_does_not_remove_anothers_staging() {
    assert_eq!(
        overlapping_bundle_names("overlapping-private-stages", false),
        ((0, 0), true)
    );
}

#[cfg(debug_assertions)]
#[test]
fn seeded_broad_staging_cleanup_is_refused() {
    assert_eq!(
        overlapping_bundle_names("overlapping-broad-seed", true),
        ((2, 0), false)
    );
}
