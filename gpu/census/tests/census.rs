#[path = "../fixtures/bound.rs"]
mod bound;
mod corpus;
mod native;

fn checked_file(path: &str, data: &str) -> Result<(), String> {
    if data.is_empty() {
        return Err("no game shader was accepted".into());
    }
    if std::env::var("EXACT_REFRESH_SHADER_CENSUS").as_deref() == Ok("1") {
        use std::io::Write;
        let temp = format!("{path}.{}.tmp", std::process::id());
        let mut file = std::fs::File::create_new(&temp).map_err(|e| e.to_string())?;
        let result = file
            .write_all(data.as_bytes())
            .and_then(|()| file.sync_all())
            .and_then(|()| std::fs::rename(&temp, path));
        if let Err(e) = result {
            let _ = std::fs::remove_file(temp);
            return Err(e.to_string());
        }
    }
    compare(
        data,
        &std::fs::read_to_string(path).map_err(|e| e.to_string())?,
    )
    .map_err(|e| format!("{path}: {e}"))
}

fn check_ledger(c: &corpus::Census, baked: Option<std::collections::BTreeMap<String, String>>) {
    let file = std::fs::read_to_string("shaders.tsv").unwrap();
    let old: std::collections::BTreeMap<_, _> = file
        .lines()
        .map(|r| {
            let split = r.rmatch_indices('\t').nth(1).unwrap().0;
            (r.split('\t').next().unwrap(), &r[split + 1..])
        })
        .collect();
    let ledger = c.ledgers();
    let mut result = String::new();
    for r in ledger.shaders.lines() {
        let digest = r.split('\t').next().unwrap();
        let status = match &baked {
            Some(b) => b[digest].as_str(),
            None => old.get(digest).copied().unwrap_or("unmeasured\tunmeasured"),
        };
        result.push_str(&format!("{r}\t{status}\n"));
    }
    let checked = [
        checked_file("shaders.tsv", &result),
        checked_file("pipelines.tsv", &ledger.pipelines),
        checked_file("layouts.tsv", &ledger.layouts),
        checked_file("sets.tsv", &ledger.sets),
    ];
    let failures: Vec<_> = checked.into_iter().filter_map(Result::err).collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
#[ignore = "translates every game module and invokes the pinned validator per entry"]
fn game_shader_bakes() {
    let c = corpus::collect();
    let outcomes = native::bake(&c);
    check_ledger(&c, Some(outcomes));
}

fn compare(actual: &str, expected: &str) -> Result<(), String> {
    if actual.is_empty() {
        return Err("no game shader was accepted".into());
    }
    if actual == expected {
        return Ok(());
    }
    let count = |s: &str| s.lines().count();
    let line = actual
        .lines()
        .zip(expected.lines())
        .position(|(a, b)| a != b)
        .unwrap_or(count(actual).min(count(expected)))
        + 1;
    Err(format!(
        "shader ledger differs at line {line} ({} observed, {} recorded); review and refresh",
        count(actual),
        count(expected)
    ))
}

#[test]
#[ignore = "enumerates game producer configurations"]
fn game_shader_ledger() {
    let mut census = corpus::collect();
    check_ledger(&census, None);
    let complete = census.ledger();
    // A widened engine option: one more assembled text, as a further cascade would make.
    let (_, first) = census.0.first_key_value().unwrap();
    let text = format!("{}\n// widened\n", first.text);
    let widened = corpus::Module {
        text: text.clone(),
        renderers: first.renderers.clone(),
        cases: ["solids-4-0-0".to_string()].into(),
        games: Default::default(),
        variants: Default::default(),
    };
    census
        .0
        .insert(exact_gpu_manifest::sha256(text.as_bytes()), widened);
    let refusal = compare(&census.ledger(), &complete).unwrap_err();
    assert!(refusal.contains("ledger differs"), "{refusal}");
    println!("widened engine option: {refusal}");
    census
        .0
        .remove(&exact_gpu_manifest::sha256(text.as_bytes()));
    let (_, lost) = census.0.pop_first().unwrap();
    let missing = census.ledger();
    for (observed, baseline) in [(&missing, &complete), (&complete, &missing)] {
        let refusal = compare(observed, baseline).unwrap_err();
        assert!(refusal.contains("ledger differs"), "{refusal}");
        println!("changed module count: {refusal}");
    }
    assert!(!lost.variants.is_empty());
}

/// Every public method of each renderer type is classified, read from the engine's
/// sources, a macro's impls for each mode included.
#[test]
fn the_method_census_holds_the_engine() {
    corpus::axes::check(corpus::axes::read).unwrap();
}

#[test]
fn seeded_engine_method_fails_the_method_census() {
    let recorded = |dir: &str| {
        let mut source = String::new();
        for (ty, d, methods) in corpus::axes::TYPES {
            if *d == dir {
                source += &format!("impl {ty} {{\n");
                for (m, _) in *methods {
                    source += &format!("    pub fn {m}(self) {{}}\n");
                }
                source += "}\n";
            }
        }
        vec![source]
    };
    corpus::axes::check(recorded).unwrap();
    let widened = |dir: &str| {
        let mut sources = recorded(dir);
        if dir == "2d" {
            sources.push("impl crate::Sprites {\n    pub fn glow(mut self) -> Self {\n".into());
        }
        sources
    };
    let refusal = corpus::axes::check(widened).unwrap_err();
    assert!(
        refusal.contains("Sprites::glow is unclassified"),
        "{refusal}"
    );
    let narrowed = |dir: &str| match dir {
        "post" => vec!["impl Post {\n    pub fn new() -> Self {}\n}\n".into()],
        _ => recorded(dir),
    };
    let refusal = corpus::axes::check(narrowed).unwrap_err();
    assert!(
        refusal.contains("Post::lit is no longer public"),
        "{refusal}"
    );
    assert!(
        refusal.contains("Post::builtins is no longer public"),
        "{refusal}"
    );
}

#[test]
fn seeded_carriage_return_is_refused() {
    let text = "@vertex fn vs() -> @builtin(position) vec4f { return vec4f(1.); }\n";
    corpus::line_ends("case", text).unwrap();
    let refusal = corpus::line_ends("case", &text.replace('\n', "\r\n")).unwrap_err();
    assert!(refusal.contains("LF line ends"), "{refusal}");
}

#[test]
fn seeded_widened_bound_widens_the_sweep() {
    let engine = |last: u32| move |n: u32| (1..=last).contains(&n);
    assert_eq!(bound::accepted_up_to(1, 64, engine(3)), Ok(3));
    assert_eq!(bound::accepted_up_to(1, 64, engine(4)), Ok(4));
    let open = bound::accepted_up_to(1, 64, |_| true).unwrap_err();
    assert!(open.contains("bound the census's sweep"), "{open}");
    let closed = bound::accepted_up_to(1, 64, engine(0)).unwrap_err();
    assert!(closed.contains("the engine refuses 1"), "{closed}");
}

/// The census's declared exceptions, each applied by name in its code.
const AWAITED: [&str; 1] = ["plant_life_art_linux"];

#[test]
fn awaited_record_names_what_the_census_applies() {
    let record = std::fs::read_to_string("awaited.toml").unwrap();
    let mut keys = record
        .lines()
        .filter_map(|l| l.split_once(" = ").map(|(k, _)| k))
        .collect::<Vec<_>>();
    keys.sort();
    assert_eq!(keys, AWAITED);
    let applied = [("fixtures/places.mjs", "plant_life_art_linux")];
    for (file, key) in applied {
        assert!(
            std::fs::read_to_string(file).unwrap().contains(key),
            "{file}: {key}"
        );
    }
}
#[test]
fn seeded_missing_or_extra_module_changes_the_ledger() {
    for (found, expected) in [("a\n", "a\nb\n"), ("a\nb\n", "a\n"), ("b\n", "a\n")] {
        assert!(
            compare(found, expected)
                .unwrap_err()
                .contains("ledger differs")
        );
    }
    assert_eq!(compare("", "").unwrap_err(), "no game shader was accepted");
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires offscreen Vulkan, validation layers and the pinned SPIR-V validator"]
fn game_shader_parity() {
    native::parity::run(&corpus::collect()).unwrap();
}

#[test]
#[ignore = "bakes and verifies the artifact closure of every registered fixture game"]
fn game_shader_bundles() {
    native::bundles::check(&corpus::collect());
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "compiles every repository game's Metal libraries with Xcode's compiler"]
fn game_shader_metal() {
    native::bundles::metal(&corpus::collect());
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "compiles every censused module and vertex-layout pair with Xcode's compiler"]
fn game_shader_metal_pairs() {
    native::metal::compile(&corpus::collect()).unwrap();
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "draws every entry pair on the Metal executor and the reference on this Mac's GPU"]
fn game_shader_metal_parity() {
    native::metal_parity::run(&corpus::collect()).unwrap();
}

fn temporary(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("{name}-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    dir
}

/// Every shader the engine creates has the key of the text it assembles, over every
/// game and fixture the census registers; a stale key is refused.
#[test]
#[ignore = "runs every census guest from text, then with the table from selection to key"]
fn game_shader_keys() {
    let dir = temporary("shader-keys");
    let counts = corpus::keys::check(&dir, None);
    println!(
        "{} creations from {} registrations over {} selections ({} texts)",
        counts.creations, counts.registrations, counts.selections, counts.texts
    );
    let _ = std::fs::remove_dir_all(&dir);
    assert!(counts.failures.is_empty(), "{}", counts.failures.join("\n"));
    // The creation floor includes one model catalogue for each cascade and lamp setting. It
    // was 1,800 while each of a catalogue's 64 sets of picture pools made a text of its own:
    // 63 sets times eight settings, 504 creations, no longer exist (the model text is one
    // text whatever pools a catalogue has, which `selections/solids.rs` holds).
    assert!(
        counts.creations >= 1_296 && counts.selections >= 700,
        "{counts:?}"
    );
    // The seed: a table whose key for one drift selection is another text's.
    let dir = temporary("shader-keys-seeded");
    let seeded = corpus::keys::check(&dir, Some("drift"));
    let _ = std::fs::remove_dir_all(&dir);
    println!("seeded: {}", seeded.failures.join("; "));
    // A key another text's: refused at install, in every build, by the selection.
    let stale =
        |f: &String| f.contains(": refused: sprites [") && f.contains("is keyed for another text");
    assert!(
        seeded.failures.iter().any(|f| f.starts_with("drift: "))
            && seeded.failures.iter().all(stale),
        "{:?}",
        seeded.failures
    );
}

/// Each repository game's bundle as its build makes it, for Metal on a Mac and Vulkan
/// on Linux: the table from its recorded selections, then the manifest `bake_game`
/// writes for its requests. `EXACT_GAME_BUNDLES=<dir>` keeps each as
/// `<dir>/<game>.shaders`, which a native host gives `Start::shaders`.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
#[ignore = "records every game's selections and bakes each game's native bundle"]
fn game_shader_keyed_bundles() {
    let dir = temporary("shader-bundles");
    corpus::keys::record(&dir, false);
    let bundles = corpus::keys::bundles(&dir).unwrap();
    for b in &bundles {
        println!(
            "{}\t{} rows\t{} pairs\t{} bytes\tbaked in {} ms",
            b.game,
            b.rows.0.len(),
            b.pairs.len(),
            b.bytes.len(),
            b.baked.as_millis()
        );
    }
    let keep = std::env::var_os("EXACT_GAME_BUNDLES").map(std::path::PathBuf::from);
    let kept = match &keep {
        Some(d) => corpus::keys::keep(d, &bundles),
        None => {
            let failures = bundles.iter().filter_map(|b| corpus::keys::verify(b).err());
            let failures = failures.collect::<Vec<_>>();
            failures.is_empty().then_some(()).ok_or(failures)
        }
    };
    assert!(kept.is_ok(), "{}", kept.unwrap_err().join("\n"));
    // What binding keys to text costs a keyed install at boot: one SHA-256 over
    // each module's text, for the game whose texts are largest.
    let texts = |b: &corpus::keys::Bundle| {
        let set = b.texts.iter().collect::<std::collections::BTreeSet<_>>();
        set.into_iter().cloned().collect::<Vec<_>>()
    };
    if let Some(b) = bundles
        .iter()
        .max_by_key(|b| texts(b).iter().map(String::len).sum::<usize>())
    {
        let texts = texts(b);
        let start = std::time::Instant::now();
        for _ in 0..100 {
            for t in &texts {
                std::hint::black_box(exact_gpu_manifest::shader_text_key(t));
            }
        }
        println!(
            "binding keys to text for {}: {} texts, {} bytes, {:.1} µs an install",
            b.game,
            texts.len(),
            texts.iter().map(String::len).sum::<usize>(),
            start.elapsed().as_secs_f64() * 1e6 / 100.0
        );
    }
    // Every game installs its own bundle and its first frame is created from it.
    corpus::keys::record_games(&dir, &bundles);
    #[cfg(target_os = "macos")]
    {
        let failures = corpus::keys::installs(&dir, &bundles);
        println!(
            "{} of {} games install their own bundle",
            bundles.len() - failures.len(),
            bundles.len()
        );
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(bundles.len() >= 12, "{} game bundles", bundles.len());
    // The seed: a bundle missing a row its game registers is refused.
    let mut short = bundles.into_iter().find(|b| b.game == "drift").unwrap();
    let first = short.rows.0.keys().next().unwrap().clone();
    let mut rows = short.rows.clone();
    rows.0.remove(&first);
    let manifest = exact_game_render_core::ShaderKeys::decode(&short.bytes)
        .unwrap()
        .1
        .to_vec();
    short.bytes = [rows.encode(), manifest].concat();
    let refusal = corpus::keys::verify(&short).unwrap_err();
    assert!(
        refusal.contains("the bundle's table is not the game's rows"),
        "{refusal}"
    );
}

/// No shader text in a keyed product (LLP 1187 D3): the native Drift window built for
/// release, searched for each line of forty bytes or more of the sprite module the
/// engine assembles for it. The reference product holds them. `EXACT_KEYED_PRODUCT`
/// names a product built for a device that compiles no source, which must hold none;
/// with none named, the window is that product too, since the device chooses text or
/// keys at run time.
#[test]
#[ignore = "builds the native Drift window for release; a keyed product still holds its text"]
fn game_text_in_products() {
    let built = std::process::Command::new("cargo")
        .args([
            "build",
            "--release",
            "--manifest-path",
            "../../game/Cargo.toml",
        ])
        .args(["-p", "exact-game-native", "--example", "drift"])
        .args(["--message-format=json-render-diagnostics"])
        .output()
        .unwrap();
    assert!(built.status.success(), "the window did not build");
    let reference = String::from_utf8(built.stdout)
        .unwrap()
        .lines()
        .filter_map(|l| {
            l.split_once("\"executable\":\"")
                .map(|(_, e)| e.to_string())
        })
        .filter_map(|e| e.split_once('"').map(|(e, _)| e.to_string()))
        .next_back()
        .expect("the window's executable");
    let keyed = std::env::var("EXACT_KEYED_PRODUCT").unwrap_or_else(|_| reference.clone());
    let mut r = exact_game_render_core::Renderer::new(Default::default(), 1, 1);
    r.add(exact_game_2d::Sprites::new(exact_game_2d::Atlas::flat(
        16,
        4,
        &[[255; 4]; 4],
    )));
    let text = r.shaders().remove(0).text;
    let lines = text
        .lines()
        .map(str::trim)
        .filter(|l| l.len() >= 40)
        .collect::<std::collections::BTreeSet<_>>();
    let held = |path: &str| {
        let bytes = std::fs::read(path).unwrap();
        let found = lines
            .iter()
            .filter(|l| bytes.windows(l.len()).any(|w| w == l.as_bytes()))
            .count();
        (found, bytes.len())
    };
    let (ours, size) = held(&reference);
    println!(
        "the reference window ({size} bytes) holds {ours} of {} lines",
        lines.len()
    );
    let (theirs, size) = held(&keyed);
    println!(
        "the keyed product ({size} bytes) holds {theirs} of {} lines",
        lines.len()
    );
    assert!(
        ours * 2 > lines.len(),
        "the reference product's text was not found"
    );
    assert_eq!(theirs, 0, "a keyed product holds its shaders' text");
}

/// One census case as the capture writes it: the games it registers for, and each
/// module's selection and text.
fn bundle_case(dir: &std::path::Path, case: &str, games: &[&str], modules: &[(&str, &str)]) {
    let selection = |name: &str| {
        let mut words = name.split(' ');
        let name = words.next().unwrap().to_string();
        let words = words.map(|w| w.parse().unwrap()).collect();
        Some(exact_game_render_core::Selection { name, words })
    };
    use exact_gpu_device::{ByteRange, Capabilities, Command, Frame, Handle, encode};
    let mut frame = Frame {
        commands: Vec::new(),
        bytes: Vec::new(),
    };
    for (i, (_, text)) in modules.iter().enumerate() {
        let offset = frame.bytes.len() as u32;
        frame.bytes.extend(text.as_bytes());
        let code = ByteRange {
            offset,
            length: text.len() as u32,
        };
        let module = Handle::new(i as u32, 1);
        frame.commands.push(Command::CreateShaderModule(
            module,
            code,
            Capabilities::default(),
        ));
    }
    let recorded = modules
        .iter()
        .map(|(l, _)| selection(l))
        .collect::<Vec<_>>();
    let write = |extension: &str, bytes: &[u8]| {
        std::fs::write(dir.join(format!("{case}.{extension}")), bytes).unwrap()
    };
    write("games", games.join("\n").as_bytes());
    write("selections", &corpus::keys::write_selections(&recorded));
    write("frame", &encode(&frame));
}

const VERTEX: &str = "@vertex fn v() -> @builtin(position) vec4f { return vec4f(0.0); }\n";

/// A selection's name with a space, and the name `-`, read back as written, and
/// told from text with no selection.
#[test]
fn the_selections_record_reads_back_every_name() {
    use exact_game_render_core::Selection;
    let recorded = vec![
        Some(Selection {
            name: "a name with spaces".into(),
            words: vec![1, 2],
        }),
        Some(Selection {
            name: "-".into(),
            words: Vec::new(),
        }),
        None,
    ];
    let bytes = corpus::keys::write_selections(&recorded);
    assert_eq!(corpus::keys::read_selections(&bytes).unwrap(), recorded);
    assert!(corpus::keys::read_selections(&bytes[..bytes.len() - 1]).is_err());
}

/// Two registrations of one game with one selection and different texts are
/// refused, naming both cases.
#[test]
fn the_bundle_step_refuses_one_selection_with_two_keys() {
    let dir = temporary("bundle-two-keys");
    bundle_case(&dir, "a", &["one"], &[("sprites 1 1 0", VERTEX)]);
    let other = format!("{VERTEX}// another text\n");
    bundle_case(&dir, "b", &["one"], &[("sprites 1 1 0", &other)]);
    std::fs::write(dir.join("empty.games"), "").unwrap();
    let gathered = corpus::keys::gather(&dir);
    let _ = std::fs::remove_dir_all(&dir);
    let refusal = gathered.err().unwrap_or_default().join("\n");
    assert!(
        refusal.contains("sprites") && refusal.contains("a") && refusal.contains("b"),
        "one selection with two keys was accepted: {refusal}"
    );
}

/// A game whose capture is missing is refused by name; a game the places classify
/// as empty has a bundle of no rows; the set of games is the classified one.
#[test]
fn the_bundle_step_starts_from_the_classified_games() {
    let dir = temporary("bundle-classified");
    bundle_case(&dir, "a", &["one"], &[("sprites 1 1 0", VERTEX)]);
    std::fs::write(dir.join("b.games"), "two").unwrap();
    std::fs::write(dir.join("empty.games"), "quiet").unwrap();
    let gathered = corpus::keys::gather(&dir);
    let _ = std::fs::remove_dir_all(&dir);
    match gathered {
        Ok(games) => {
            let names = games.keys().map(String::as_str).collect::<Vec<_>>();
            panic!("a missing capture was skipped: games {names:?}");
        }
        Err(failures) => assert!(
            failures
                .iter()
                .any(|f| f.contains("two") && f.contains("b")),
            "{failures:?}"
        ),
    }
    let dir = temporary("bundle-empty");
    bundle_case(&dir, "a", &["one"], &[("sprites 1 1 0", VERTEX)]);
    std::fs::write(dir.join("empty.games"), "quiet").unwrap();
    let games = corpus::keys::gather(&dir);
    let _ = std::fs::remove_dir_all(&dir);
    let games = games.unwrap();
    assert_eq!(games.keys().collect::<Vec<_>>(), ["one", "quiet"]);
    assert!(games["quiet"].0.0.is_empty() && games["quiet"].1.is_empty());
}

/// A refresh whose verification fails leaves the good file on disk as it was.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn a_failed_refresh_keeps_the_good_file() {
    let dir = temporary("bundle-refresh");
    let good = dir.join("one.shaders");
    std::fs::write(&good, b"the good bundle").unwrap();
    let rejected = corpus::keys::Bundle {
        game: "one".into(),
        bytes: b"not a bundle".to_vec(),
        rows: Default::default(),
        pairs: Default::default(),
        baked: Default::default(),
        texts: Vec::new(),
    };
    let kept = corpus::keys::keep(&dir, &[rejected]);
    let on_disk = std::fs::read(&good).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(kept.is_err(), "a bundle that fails verification was kept");
    assert_eq!(on_disk, b"the good bundle", "the good file was replaced");
}
