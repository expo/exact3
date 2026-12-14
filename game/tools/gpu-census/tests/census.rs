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
    // Each observed set is one mount format's, before any is compared or kept.
    corpus::mounts::check(&ledger.sets, &ledger.pipelines).unwrap();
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
        if dir == "3d" {
            sources.push("impl Particles3D {\n    pub fn glow(mut self) -> Self {\n".into());
        }
        sources
    };
    let refusal = corpus::axes::check(widened).unwrap_err();
    assert!(
        refusal.contains("Sprites::glow is unclassified"),
        "{refusal}"
    );
    assert!(
        refusal.contains("Particles3D::glow is unclassified"),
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
    match native::parity::share() {
        Some(share) => native::parity::run(&share).unwrap(),
        None => {
            native::depth_probe::multisampled_depth_only_draw_resolves_written_samples_on_both_executors();
            native::parity::spread("game_shader_parity").unwrap();
        }
    }
}

/// A module is taken by one process, the pieces join in the census's order whichever
/// process took a module, and their counts sum. The seeds: a line no kind reads, and a run
/// in which no process ran the missing-record seeds.
#[cfg(target_os = "linux")]
#[test]
fn parity_shares_join_in_the_census_s_order() {
    let piece = |lines: &[&str]| lines.iter().map(|l| format!("{l}\n")).collect::<String>();
    let first = piece(&[
        "drawn\t0\ta\tx=1",
        "refusal\t2\tc\tz\tno",
        "drawn\t2\tc\tz=3",
        "accepted\t2\t",
        "seeded\t0\t",
        "refused\t1\tno",
        "class\t2\tequal",
    ]);
    let second = piece(&[
        "refusal\t1\tb\ty\tno",
        "drawn\t1\tb\ty=2",
        "accepted\t1\t",
        "seeded\t1\t",
        "refused\t1\tno",
        "class\t1\tequal",
    ]);
    let [summary, preflight, parity] =
        native::parity::join(&[first.clone(), second.clone()]).unwrap();
    assert_eq!(preflight, "accepted\t3\nrefused\t2\nb\ty\tno\nc\tz\tno\n");
    assert_eq!(parity, "a\tx=1\nb\ty=2\nc\tz=3\n");
    assert_eq!(
        summary,
        r#"preflight accepted 3, refused 2 {"no": 2}; drawn {"equal": 3}; validation warnings {}"#
    );
    let unread = native::parity::join(&[second, piece(&["drawn\tb\ty=2"])]).unwrap_err();
    assert!(unread.contains("no kind reads"), "{unread}");
    let unseeded = native::parity::join(&[first]).unwrap_err();
    assert!(unseeded.contains("never exercised"), "{unseeded}");
    let dir = temporary("parity-takes");
    let shares = [0, 1].map(|index| native::parity::Share::new(index, &dir));
    let taken = [(0, 3), (1, 3), (1, 4), (0, 4)].map(|(share, at)| shares[share].takes(at));
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(taken, [true, false, true, false]);
}

/// The model reading's set (gpu/vulkan/README.md, `android-reading models`): every module's
/// recorded pipelines timed on this host's Vulkan driver, the rules' choice in this sitting,
/// and how the `reading.tsv` records stand in it, each held to be one module of its kind
/// or of its game's launch. The times are one sitting's and modules of nearly equal time
/// trade places in another, so the sitting's choice is not held to the record: the record
/// is the choice of the sitting that wrote it, kept so that every reading reads the same
/// modules, and `EXACT_REFRESH_SHADER_CENSUS=1` replaces it with this sitting's. No unit
/// runs the sitting: without `EXACT_MODEL_READING_SET` nothing is timed. Its value is `1`,
/// or the games, with commas between, whose launches join those the record names.
#[cfg(target_os = "linux")]
#[test]
fn game_model_reading_set() {
    let Ok(asked) = std::env::var("EXACT_MODEL_READING_SET") else {
        println!("EXACT_MODEL_READING_SET is unset; nothing timed");
        return;
    };
    let c = corpus::collect();
    let record = std::fs::read_to_string(native::reading::SET).unwrap();
    let mut games = native::reading::REQUIRED_GAMES.to_vec();
    for game in native::reading::games(&record) {
        if !games.contains(&game) {
            games.push(game);
        }
    }
    for game in asked.split(',').filter(|game| !["", "1"].contains(game)) {
        if !games.contains(&game) {
            games.push(game);
        }
    }
    let (chosen, times) = native::reading::choose(&c, &games).unwrap();
    print!("the rules' choice in this sitting:\n{chosen}");
    if std::env::var("EXACT_REFRESH_SHADER_CENSUS").as_deref() == Ok("1") {
        std::fs::write(native::reading::SET, &chosen).unwrap();
    }
    let recorded = std::fs::read_to_string(native::reading::SET).unwrap();
    let standing = native::reading::standing(&c, &times, &recorded).unwrap();
    print!("the record in this sitting, each with its place among its kind:\n{standing}");
}

/// Checks the model reading's membership and bakes its fixtures when
/// `EXACT_MODEL_READING` names an output directory.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn game_model_reading_fixtures() {
    let set = std::fs::read_to_string(native::reading::SET).unwrap();
    let dir = std::env::var_os("EXACT_MODEL_READING");
    let written =
        native::reading::fixtures(&set, dir.as_deref().map(std::path::Path::new)).unwrap();
    let without_ordinary = set
        .lines()
        .filter(|row| !row.starts_with("ordinary0\t"))
        .collect::<Vec<_>>()
        .join("\n");
    let refusal = native::reading::fixtures(&without_ordinary, None).unwrap_err();
    assert!(
        refusal.contains("ordinary0: expected one fixture, found 0"),
        "{refusal}"
    );
    let ordinary = set
        .lines()
        .find(|row| row.starts_with("ordinary0\t"))
        .unwrap();
    let duplicate = format!("{}\n{ordinary}", set.trim_end());
    let refusal = native::reading::fixtures(&duplicate, None).unwrap_err();
    assert!(
        refusal.contains("ordinary0: expected one fixture, found 2"),
        "{refusal}"
    );
    let without_plant_life = set
        .lines()
        .filter(|row| row.split('\t').nth(4) != Some("native-plant-life"))
        .collect::<Vec<_>>();
    assert_eq!(set.lines().count() - without_plant_life.len(), 4);
    let refusal = native::reading::fixtures(&without_plant_life.join("\n"), None).unwrap_err();
    assert!(
        refusal.contains(
            "native-plant-life: its launch creates 4 modules by the census and the set records 0"
        ),
        "{refusal}"
    );
    let unmeasured = set
        .lines()
        .map(|row| {
            let mut fields = row.split('\t').collect::<Vec<_>>();
            if fields[0] == "native-plant-life-particles3d" {
                fields[3] = "unmeasured";
            }
            fields.join("\t")
        })
        .collect::<Vec<_>>()
        .join("\n");
    let refusal = native::reading::fixtures(&unmeasured, None).unwrap_err();
    assert_eq!(
        refusal,
        "reading.tsv: native-plant-life-particles3d: unmeasured is no shader creation time"
    );
    for row in written {
        println!("{row}");
    }
}

/// The rule chooses the two dearest lit modules and the two others at the middle of their
/// order, and refuses a corpus with one lit module. A fragment is the lit model's when its
/// calls reach `model_texel`, and a name that only ends or begins with a function's is no
/// call of it.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn the_model_reading_s_rule_chooses_the_dearest_lit_modules_and_the_middle_of_the_others() {
    let lit = [(0, true, 5.), (1, true, 9.), (2, true, 7.)];
    let others = [3., 1., 100., 2., 4.].map(|ms| (ms as usize + 10, false, ms));
    let times = [&lit[..], &others[..]].concat();
    let chosen = native::reading::rule(&times).unwrap();
    let places = chosen.iter().map(|(name, at, _)| (name.as_str(), *at));
    let expected = [
        ("lit0", 1),
        ("lit1", 2),
        ("ordinary0", 12),
        ("ordinary1", 13),
    ];
    assert_eq!(places.collect::<Vec<_>>(), expected);
    let refusal = native::reading::rule(&times[2..]).unwrap_err();
    assert!(
        refusal.starts_with("1 lit modules and 5 others"),
        "{refusal}"
    );
    // A module's place among its kind, the dearest first: the middle lit one, and the
    // other that only three are dearer than.
    let place = |at| native::reading::place(&times, at);
    assert_eq!(
        [place(2), place(12), place(99)],
        [Some((7., 2, 3)), Some((2., 4, 5)), None]
    );
    let text = "fn model_texel(a: f32) -> f32 { return a; }\n\
        fn shade() -> f32 { return model_texel(1.0); }\n\
        @fragment\nfn lit() -> f32 { return shade(); }\n\
        fn a_model_texel(a: f32) -> f32 { return a; }\n\
        @fragment\nfn sky() -> f32 { return a_model_texel(1.0) + model_texel_2; }\n";
    let reaches = |from| native::reading::reaches(text, from, "model_texel");
    assert_eq!(
        ["lit", "shade", "sky", "absent"].map(reaches),
        [true, true, false, false]
    );
}

/// A model reading's rows are held to the recorded ledgers: the pipelines a process created
/// are the census's for its module by count and place, every create was accepted, each row
/// parses in its form, and each module of the set was read on both executors. A game's
/// modules are every module the census names the game for, each read with the game's name
/// on its rows, and each of their pipelines is one the game's launch asks for. Each seed is
/// refused. `EXACT_MODEL_READING_ROWS` names what a reading printed, which is then held to
/// this tree's ledgers.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn a_model_reading_s_rows_are_held_to_the_census() {
    use native::reading::{REQUIRED_GAMES, Recorded, SET};
    // The game `g` launches the sprites, which the first rule also chose, and the post.
    let recorded = Recorded {
        set: "lit0\tsolids\tcase-a\t9.0\nlit1\tsolids\tcase-d\t8.0\n\
            ordinary0\tsprites\tcase-b\t1.0\nordinary1\tpost\tcase-e\t2.0\n\
            g-sprites\tsprites\tcase-b\t1.0\tg\ng-post\tpost\tcase-c\t2.0\tg\n",
        shaders: "aaaaaaaa00\t1\tsolids\tgame+case-a\t-\tsources x\tpipelines s1+s2\t-\n\
            bbbbbbbb00\t1\tsprites\tcase-b\tg\tsources x\tpipelines s3\td4~l@g\n\
            cccccccc00\t1\tpost\tcase-c\tg+h\tsources x\tpipelines s4\td5~l@h,d5~m@g+h\n\
            dddddddd00\t1\tsolids\tcase-d\t-\tsources x\tpipelines s5\t-\n\
            eeeeeeee00\t1\tpost\tcase-e\t-\tsources x\tpipelines s6\t-\n",
        sets: "layouts\tl\tx\npipelines\tRgba8Unorm\ts1\tl=d2 d1\n\
            pipelines\tRgba8Unorm\ts2\tl=d3,m=d1\npipelines\tRgba8Unorm\ts3\tl=d4\n\
            pipelines\tRgba8Unorm\ts4\tl=d5\npipelines\tRgba8Unorm\ts5\tl=d6\n\
            pipelines\tRgba8Unorm\ts6\tl=d7\n",
        preflight: "accepted\t7\nrefused\t0\n",
        required_games: &["g"],
    };
    let process = |executor: &str, module: &str, class: &str, ids: &[&str], game: &str| {
        let of = format!("1\t{executor}\t{module}");
        let mut rows = format!("# model\t{executor}\tadapter\tdriver\thead\n");
        for (place, id) in ids.iter().enumerate() {
            rows += &format!("model\tpipeline\t{of}\t{place}\t{id}\t{class}\t1.500{game}\n");
        }
        for draw in ["first", "second"] {
            rows += &format!(
                "model\tdraw\t{of}\t{}\t{class}\t{draw}\t0.100\t0.200{game}\n",
                ids[0]
            );
        }
        let n = ids.len();
        rows + &format!("model\tsum\t{of}\t{class}\t{n}\t{n}\t3.000\t1.500\t0.200\t0.200{game}\n")
    };
    let on = |executor: &str| {
        let lit = process(executor, "0\taaaaaaaa", "lit", &["d1", "d2", "d3"], "");
        let ordinary = process(executor, "1\tbbbbbbbb", "ordinary", &["d4"], "");
        let sprites = process(executor, "1\tbbbbbbbb", "ordinary", &["d4"], "\tg");
        lit + &ordinary
            + &sprites
            + &process(executor, "2\tcccccccc", "ordinary", &["d5"], "\tg")
            + &process(executor, "3\tdddddddd", "lit", &["d6"], "")
            + &process(executor, "4\teeeeeeee", "ordinary", &["d7"], "")
    };
    let good = on("vulkan") + &on("reference");
    assert_eq!(recorded.held(&good), Ok((12, 16)));
    let less = |gone: &dyn Fn(&str) -> bool| {
        let kept = good.lines().filter(|l| !gone(l));
        kept.map(|l| format!("{l}\n")).collect::<String>()
    };
    let without = |part: &str| less(&|l| l.contains(part));
    let seeds = [
        // A pipeline the census records is not created, and one is created out of place.
        (
            good.replacen(
                "model\tpipeline\t1\tvulkan\t0\taaaaaaaa\t2\td3\tlit\t1.500\n",
                "",
                1,
            ),
            "2 pipelines created",
        ),
        (
            good.replacen("\t0\td1\t", "\t0\td2\t", 1)
                .replacen("\t1\td2\t", "\t1\td1\t", 1),
            "the census records 3",
        ),
        (
            good.replacen("\td4\tordinary\t1.500", "\td5\tordinary\t1.500", 1),
            "the census records 1",
        ),
        // A create is refused.
        (
            good.replacen("lit\t1.500", "lit\trefused: command 3: no", 1),
            "pipeline 0 was not accepted",
        ),
        // A row in no form: a field short, no time, no kind.
        (
            good.replacen("\tsecond\t0.100\t0.200", "\tsecond\t0.100", 1),
            "a row of another length",
        ),
        (good.replacen("\t3.000\t", "\tsoon\t", 1), "soon is no time"),
        (
            good.replacen("model\tsum", "model\ttotal", 1),
            "a row of no kind",
        ),
        // A module read on one executor, a module of the set unread, a process unnamed.
        (on("vulkan"), "no rows on the reference"),
        (
            good.replace("\t1\tbbbbbbbb\t", "\t0\tbbbbbbbb\t"),
            "a row of another module",
        ),
        (without("bbbbbbbb"), "the set is"),
        (
            good.replacen("# model\tvulkan\tadapter\tdriver\thead\n", "", 1),
            "11 comment rows",
        ),
        // A game's module: a row that names no game, one that names another, a module of
        // the launch unread, and one read for the game on one executor alone.
        (
            good.replacen("d5\tordinary\t1.500\tg\n", "d5\tordinary\t1.500\n", 1),
            "a module outside the set",
        ),
        (
            good.replacen("0.200\t0.200\tg\n", "0.200\t0.200\th\n", 1),
            "a module outside the set",
        ),
        (without("cccccccc"), "the set is"),
        (
            less(&|l| l.contains("reference\t1\tbbbbbbbb") && l.ends_with("\tg")),
            "module 1 g: no rows on the reference",
        ),
    ];
    for (rows, refusal) in &seeds {
        let refused = recorded.held(rows).unwrap_err();
        assert!(refused.contains(refusal), "{refusal}: {refused}");
    }
    // A pipeline preflight refused is no pipeline a reading creates.
    let preflight = "accepted\t6\nrefused\t1\naaaaaaaa\td2\tno\n";
    let refused = Recorded {
        preflight,
        ..recorded
    }
    .held(&good)
    .unwrap_err();
    assert!(refused.contains("the census records 2"), "{refused}");
    // A record of a game's launch: one that leaves a module of the launch out, one that
    // names a module the launch does not create, and one whose module records a pipeline
    // the launch does not ask for.
    let records = [
        (
            recorded.set.replace("g-post\tpost\tcase-c\t2.0\tg\n", ""),
            recorded.shaders.to_string(),
            "g: its launch creates 2 modules by the census and the set records 1",
        ),
        (
            recorded
                .set
                .replace("g-post\tpost\tcase-c", "g-post\tsolids\tcase-a"),
            recorded.shaders.to_string(),
            "g's launch creates no module of solids from case-a",
        ),
        (
            recorded.set.to_string(),
            recorded.shaders.replace("d5~m@g+h", "d5~m@h"),
            "g's launch does not ask for pipeline d5",
        ),
    ];
    for (set, shaders, refusal) in &records {
        let seeded = Recorded {
            set,
            shaders,
            ..recorded
        };
        let refused = seeded.held(&good).unwrap_err();
        assert!(refused.contains(refusal), "{refusal}: {refused}");
    }
    let Some(rows) = std::env::var_os("EXACT_MODEL_READING_ROWS") else {
        return;
    };
    let read = |path: &std::ffi::OsStr| {
        std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    };
    let ledgers = [SET, "shaders.tsv", "sets.tsv", "preflight.tsv"].map(|file| read(file.as_ref()));
    let [set, shaders, sets, preflight] = ledgers.each_ref().map(String::as_str);
    let recorded = Recorded {
        set,
        shaders,
        sets,
        preflight,
        required_games: REQUIRED_GAMES,
    };
    let (processes, pipelines) = recorded.held(&read(&rows)).unwrap();
    println!(
        "{processes} processes created {pipelines} pipelines: each module's are the census's by count and place, every create was accepted, and every row parses"
    );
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
    if let Err(failures) = corpus::keys::keep(&dir, &bundles) {
        panic!("{}", failures.join("\n"));
    }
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
    // Each game's launch prepares its mount's pipeline sets for it and no other pipeline.
    let failures = corpus::keys::launches(&dir, &bundles, &corpus::captured(&dir));
    assert!(failures.is_empty(), "{}", failures.join("\n"));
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
    assert!(bundles.len() >= 12, "{} game bundles", bundles.len());
    if let Some(output) = keep {
        #[cfg(target_os = "macos")]
        let pin = {
            let wharf = bundles
                .iter()
                .find(|b| b.game == "native-wharf-metal")
                .unwrap();
            let (_, manifest) = exact_game_render_core::ShaderKeys::decode(&wharf.bytes).unwrap();
            corpus::hex(&exact_gpu_manifest::sha256(manifest))
        };
        if let Err(failures) = corpus::keys::keep(&output, &bundles) {
            panic!("{}", failures.join("\n"));
        }
        #[cfg(target_os = "macos")]
        println!("EXACT_WHARF_METAL_MANIFEST_SHA256={pin}");
    }
    let _ = std::fs::remove_dir_all(&dir);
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
        .args(["build", "--release", "--manifest-path", "../../Cargo.toml"])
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
    let mut truncated = corpus::keys::write_selections(&[Some(Selection {
        name: String::new(),
        words: Vec::new(),
    })]);
    // This word count would wrap its byte length to zero on a 32-bit host.
    *truncated.last_chunk_mut::<4>().unwrap() = (1_u32 << 30).to_le_bytes();
    assert!(corpus::keys::read_selections(&truncated).is_err());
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
