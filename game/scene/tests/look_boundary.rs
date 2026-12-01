//! The row declaration fixes which reader can name it.
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::SystemTime,
};

/// A library of one crate beside the test: its file, the hash Cargo put in its name,
/// and when it was written.
struct Library {
    path: PathBuf,
    hash: String,
    written: SystemTime,
}

fn libraries(deps: &Path, name: &str) -> Vec<Library> {
    let prefix = format!("lib{name}-");
    let mut found = Vec::new();
    for entry in fs::read_dir(deps).unwrap() {
        let path = entry.unwrap().path();
        let file = path.file_name().unwrap().to_string_lossy().into_owned();
        if let Some(hash) = file
            .strip_prefix(&prefix)
            .and_then(|rest| rest.strip_suffix(".rlib"))
        {
            let written = path.metadata().unwrap().modified().unwrap();
            let hash = hash.to_string();
            found.push(Library {
                path,
                hash,
                written,
            });
        }
    }
    found
}

/// The cores beside a scene library whose file hash the scene's bytes name, found in
/// one pass over the bytes after each dash.
fn named<'a>(scene: &Library, cores: &'a [Library]) -> Vec<&'a Library> {
    let bytes = fs::read(&scene.path).unwrap();
    let mut seen = vec![false; cores.len()];
    for after in bytes.split(|byte| *byte == b'-').skip(1) {
        for (core, seen) in cores.iter().zip(&mut seen) {
            *seen = *seen || after.starts_with(core.hash.as_bytes());
        }
    }
    let named = cores.iter().zip(seen).filter(|(_, seen)| *seen);
    named.map(|(core, _)| core).collect()
}

/// The `exact_game_core` and `exact_game_scene` the probe compiles against: a scene
/// with the core it was built against, read from the dependency's file hash the
/// scene's metadata records. A whole-workspace build leaves a build script's copy of
/// each beside the test's, so neither library's age says which core a scene needs.
/// Of the scenes whose core is present and that were written no later than the test
/// binary that links one of them, the newest is taken; none, or two equally new, is a
/// refusal that lists what was found. Scenes are read newest first and no further
/// than the answer needs: a build directory many changes share holds dozens of
/// each, and reading them all cost this test twenty seconds there.
fn agreeing(deps: &Path, linked: SystemTime) -> Result<[PathBuf; 2], String> {
    let cores = libraries(deps, "exact_game_core");
    let mut scenes = libraries(deps, "exact_game_scene");
    scenes.sort_by_key(|scene| std::cmp::Reverse(scene.written));
    let mut found = String::new();
    let mut chosen: Option<(SystemTime, [PathBuf; 2])> = None;
    let mut tie = false;
    for scene in &scenes {
        if scene.written > linked {
            found += &format!("\n  scene {}, written after the test", scene.hash);
            continue;
        }
        if chosen.as_ref().is_some_and(|(at, _)| scene.written < *at) {
            found += &format!("\n  scene {}, older and not read", scene.hash);
            continue;
        }
        let named = named(scene, &cores);
        let names: Vec<&str> = named.iter().map(|core| core.hash.as_str()).collect();
        found += &format!("\n  scene {} names core {names:?}", scene.hash);
        if let [core] = named.as_slice() {
            tie = chosen.is_some();
            let pair = [scene.path.clone(), core.path.clone()];
            chosen.get_or_insert((scene.written, pair));
        }
    }
    for core in &cores {
        found += &format!("\n  core {}", core.hash);
    }
    match chosen {
        None => Err(format!(
            "no exact_game_scene in {} names an exact_game_core beside it; \
             rebuild with `cargo test -p exact-game-scene`. Found:{found}",
            deps.display()
        )),
        Some(_) if tie => Err(format!(
            "two agreeing builds of exact_game_scene in {} are equally new; \
             remove the stale one. Found:{found}",
            deps.display()
        )),
        Some((_, pair)) => Ok(pair),
    }
}

/// The pair this test binary's probes compile against, chosen once.
fn pair() -> [PathBuf; 2] {
    static PAIR: std::sync::OnceLock<Result<[PathBuf; 2], String>> = std::sync::OnceLock::new();
    let chosen = PAIR.get_or_init(|| {
        let test = std::env::current_exe().unwrap();
        let linked = test.metadata().unwrap().modified().unwrap();
        agreeing(test.parent().unwrap(), linked)
    });
    chosen.clone().unwrap_or_else(|refusal| panic!("{refusal}"))
}

fn compile(body: &str, role: &str) -> (bool, String) {
    let deps = std::env::current_exe().unwrap();
    let deps = deps.parent().unwrap().to_path_buf();
    let pair = pair();
    let source = deps.join(format!(
        "look_boundary_{}.rs",
        std::thread::current().name().unwrap()
    ));
    fs::write(
        &source,
        format!(
            r#"
use exact_game_core::*;
#[derive(Clone, Copy, Data)]
struct Lighting {{ sun: f32 }}
authored! {{ Listed {{ params: [], tables: [{table}], looks: [{look}] }} }}
{body}
"#,
            table = if role == "table" { "Lighting" } else { "" },
            look = if role == "look" { "Lighting" } else { "" }
        ),
    )
    .unwrap();
    let mut command = Command::new("rustc");
    command
        .args(["--crate-type=lib", "--edition=2021", "--emit=metadata"])
        .arg(&source)
        .arg("--out-dir")
        .arg(&deps)
        .arg("-L")
        .arg(format!("dependency={}", deps.display()));
    for (name, library) in ["exact_game_scene", "exact_game_core"].iter().zip(pair) {
        command
            .arg("--extern")
            .arg(format!("{name}={}", library.display()));
    }
    let output = command.output().unwrap();
    fs::remove_file(source).unwrap();
    (
        output.status.success(),
        String::from_utf8(output.stderr).unwrap(),
    )
}

#[test]
fn only_table_rows_compile_in_tables_and_neither_world_reader_reaches_looks() {
    let body = "fn read(t: exact_game_scene::Tables) { let _ = t.get::<Lighting>(\"clear\"); }";
    let (ok, error) = compile(body, "table");
    assert!(ok, "{error}");
    let (ok, error) = compile(body, "look");
    assert!(!ok && error.contains("TableKind"), "{error}");
    for handle in ["World", "Read"] {
        let body =
            format!("fn read(w: &{handle}) {{ let _ = w.look_row::<Lighting>(\"clear\"); }}");
        let (ok, error) = compile(&body, "look");
        assert!(
            !ok && error.contains("no method named `look_row`"),
            "{error}"
        );
    }
    let body = "fn read(out: &Out, view: &ViewTick) { let _ = out.look_row::<Lighting>(\"clear\"); let _ = view.look_row::<Lighting>(\"clear\"); }";
    let (ok, error) = compile(body, "look");
    assert!(ok, "{error}");
    let (ok, error) = compile(body, "table");
    assert!(!ok && error.contains("authoring::LookRow"), "{error}");
}

#[test]
fn a_part_is_not_saved() {
    for body in [
        "fn arguments<G: Game<Args = LookPart>>() {} fn saved<T: Data>() {} fn probe() { saved::<LookPart>(); }",
        "#[derive(Clone, Data)] struct Saved { #[data(owned)] part: LookPart }",
        "#[derive(Clone, Data)] struct Held { #[data(owned)] part: LookPart } components! { resources: [Held], }",
    ] {
        let (ok, error) = compile(body, "look");
        assert!(!ok, "a tick boundary compiled: {body}");
        assert!(error.contains("LookPart") || error.contains("TableKind"), "{error}");
    }
}

#[test]
fn a_handwritten_listing_cannot_change_a_look_role() {
    let body = "struct Other; impl authoring::Authored for Other { fn list(to: &mut impl authoring::Listing) { to.rows::<Lighting>(); } }";
    let (ok, error) = compile(body, "look");
    assert!(!ok, "a handwritten look-as-table listing compiled");
    assert!(error.contains("TableKind"), "{error}");
}

#[test]
fn a_baked_provider_exposes_no_row_bytes_to_a_tick() {
    let body = "use authoring::Authored; fn tick() { let _ = Listed::bake().unwrap().rows; }";
    let (ok, error) = compile(body, "look");
    assert!(!ok && error.contains("private"), "{error}");
}

/// A directory of stand-in libraries: each is its crate, its hash, the dependency
/// hash its metadata names, and when it was written, in seconds from a fixed time.
fn directory(case: &str, libraries: &[(&str, &str, &str, u64)]) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("look-boundary-{case}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    for (name, hash, names, at) in libraries {
        let path = dir.join(format!("lib{name}-{hash}.rlib"));
        fs::write(&path, format!("rust metadata -{names} end")).unwrap();
        let file = fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(at_seconds(*at)).unwrap();
    }
    dir
}

fn at_seconds(seconds: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_800_000_000 + seconds)
}

const A: &str = "aaaaaaaaaaaaaaaa";
const B: &str = "bbbbbbbbbbbbbbbb";
const S: &str = "5555555555555555";
const T: &str = "7777777777777777";

#[test]
fn a_scene_is_paired_with_the_core_it_names_and_not_the_newest() {
    let dir = directory(
        "pair",
        &[
            ("exact_game_core", A, "", 10),
            ("exact_game_scene", S, A, 20),
            ("exact_game_core", B, "", 30),
            ("exact_game_scene", T, B, 40),
        ],
    );
    let pair = agreeing(&dir, at_seconds(35)).unwrap();
    assert_eq!(pair[0], dir.join(format!("libexact_game_scene-{S}.rlib")));
    assert_eq!(pair[1], dir.join(format!("libexact_game_core-{A}.rlib")));
}

/// The seed: the rule this replaced, each library the newest of its name, takes a core
/// the chosen scene was not built against in the same directory.
#[test]
fn seeded_the_newest_core_by_age_is_not_the_one_the_scene_names() {
    let dir = directory(
        "age",
        &[
            ("exact_game_core", A, "", 10),
            ("exact_game_scene", S, A, 20),
            ("exact_game_core", B, "", 30),
        ],
    );
    let newest = libraries(&dir, "exact_game_core")
        .into_iter()
        .max_by_key(|core| core.written)
        .unwrap();
    assert_ne!(newest.path, agreeing(&dir, at_seconds(40)).unwrap()[1]);
}

#[test]
fn seeded_a_directory_in_which_no_pair_agrees_is_refused() {
    let dir = directory(
        "none",
        &[
            ("exact_game_core", A, "", 10),
            ("exact_game_scene", S, B, 20),
            ("exact_game_scene", T, A, 50),
        ],
    );
    let refusal = agreeing(&dir, at_seconds(40)).unwrap_err();
    assert!(refusal.contains("no exact_game_scene"), "{refusal}");
    assert!(
        refusal.contains(&format!("scene {S} names core []")),
        "{refusal}"
    );
    assert!(refusal.contains("written after the test"), "{refusal}");
}

/// A build directory many changes share holds dozens of scenes. The walk reads the
/// newest that agrees and none older: the older ones here are directories, which a
/// read fails on.
#[test]
fn only_the_scenes_the_answer_needs_are_read() {
    let dir = directory(
        "many",
        &[
            ("exact_game_core", A, "", 10),
            ("exact_game_scene", S, A, 90),
        ],
    );
    for n in 0..40u64 {
        let old = dir.join(format!("libexact_game_scene-{n:016x}.rlib"));
        fs::create_dir(&old).unwrap();
        let opened = fs::File::open(&old).unwrap();
        opened.set_modified(at_seconds(20 + n)).unwrap();
    }
    let pair = agreeing(&dir, at_seconds(100)).unwrap();
    assert_eq!(pair[0], dir.join(format!("libexact_game_scene-{S}.rlib")));
    assert_eq!(pair[1], dir.join(format!("libexact_game_core-{A}.rlib")));
}

#[test]
fn seeded_two_equally_new_agreeing_scenes_are_refused() {
    let dir = directory(
        "tie",
        &[
            ("exact_game_core", A, "", 10),
            ("exact_game_core", B, "", 10),
            ("exact_game_scene", S, A, 20),
            ("exact_game_scene", T, B, 20),
        ],
    );
    let refusal = agreeing(&dir, at_seconds(40)).unwrap_err();
    assert!(refusal.contains("equally new"), "{refusal}");
}
