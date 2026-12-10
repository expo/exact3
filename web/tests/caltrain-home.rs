#[path = "caltrain-home/drawing_regressions.rs"]
mod drawing_regressions;
#[path = "caltrain-home/home_data.rs"]
mod home_data;
#[path = "caltrain-home/home_parity.rs"]
mod home_parity;
#[path = "caltrain-home/map-body.rs"]
mod map_body;
#[path = "../../apps/caltrain/data/src/lib.rs"]
mod timetable;

#[path = "support/core_engine.rs"]
mod core_engine;
use core_engine::{ControlValue, TestEvent as Event, TestRunner as Runner};
use exact_kernel_style::style_tree::StyleTree;
use exact_kernel_style::PropId;
use serde_json::{json, Value};

#[path = "support/script_bytes.rs"]
mod script_bytes;
use std::{fs, path::Path};

const ROOT: &str = env!("CARGO_MANIFEST_DIR");
const BOARDS: [&str; 2] = ["board-north", "board-south"];
type Home = Runner<timetable::Caltrain>;

fn node<D: exact_data_seam::DataSource>(runner: &Runner<D>, name: &str) -> u32 {
    let kernel = runner.kernel();
    kernel
        .node_by_key(kernel.find_by_test_id(name)[0])
        .unwrap()
        .id
}

fn texts(runner: &Home, name: &str) -> Vec<String> {
    fn visit(kernel: &StyleTree, id: u32, out: &mut Vec<String>) {
        let node = kernel.node(id).unwrap();
        if let Some(text) = node.props.str(PropId::Text) {
            if !text.trim().is_empty() {
                out.push(text.into());
            }
        }
        for child in node.children() {
            visit(kernel, child, out);
        }
    }
    let mut out = vec![];
    visit(runner.kernel(), node(runner, name), &mut out);
    out
}

fn map_commands(runner: &mut Home, width: f64, height: f64, scale: f64) -> Value {
    use exact_canvas::{list, Context2d, Frame};
    use exact_data_seam::DataSource;
    let plan = runner.plan();
    let surface = plan
        .surfaces
        .iter()
        .find(|s| plan.str(s.name) == "map")
        .expect("caltrain map surface");
    let snap = runner.snapshot();
    let args: Vec<_> = surface
        .args
        .iter()
        .map(|id| snap.eval_root(plan.surface_arg(id).expr).unwrap())
        .collect();
    let ctx = Context2d::new();
    let frame = Frame {
        width,
        height,
        scale,
        ..Frame::default()
    };
    timetable::Caltrain
        .draw_2d("map", &args, &ctx, &frame)
        .unwrap();
    let mut commands = Vec::new();
    for bytes in ctx.take_lists() {
        commands.extend(list::records(&bytes).unwrap().iter().map(
            |record| json!({"op":record.op.name(),"args":record.operands().collect::<Vec<_>>()}),
        ));
    }
    assert!(!commands.is_empty(), "headless runner draws the line map");
    json!(commands)
}

#[test]
fn typed_map_body_matches_the_native_door() {
    use exact_canvas::{list, Context2d, Frame};
    use exact_data_seam::DataSource;
    use exact_plan::Value as PlanValue;

    let stations = [
        "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p",
    ];
    let departures = [1000.0, 600_000.0];
    let mut compared = 0;
    for n in [0, 2, 16] {
        let stations = &stations[..n];
        let line = PlanValue::list(
            stations
                .iter()
                .map(|id| {
                    PlanValue::record(vec![
                        PlanValue::str(id),
                        PlanValue::str(id),
                        PlanValue::Number(1.0),
                        PlanValue::Number(0.0),
                    ])
                })
                .collect(),
        );
        let board = PlanValue::list(
            departures
                .iter()
                .map(|at| {
                    PlanValue::record(vec![
                        PlanValue::str("train"),
                        PlanValue::Number(1.0),
                        PlanValue::str("Local"),
                        PlanValue::str("North"),
                        PlanValue::Number(*at),
                    ])
                })
                .collect(),
        );
        for (selected, now, em, scale, [width, height]) in [
            ("a", 0.0, 16.0, 1.0, [350.0, 240.0]),
            ("b", 1001.0, 24.0, 2.0, [390.0, 360.0]),
            ("a", 600_001.0, 16.0, 1.0, [390.0, 160.0]),
            ("absent", 0.0, 16.0, 2.0, [540.0, 160.0]),
        ] {
            let ctx = Context2d::new();
            let frame = Frame {
                width,
                height,
                scale,
                ..Frame::default()
            };
            let args = [
                line.clone(),
                PlanValue::str(selected),
                board.clone(),
                PlanValue::Number(now),
                PlanValue::Number(em),
            ];
            assert_eq!(
                timetable::Caltrain.draw_2d("map", &args, &ctx, &frame),
                Ok(false)
            );

            let mut native = vec![];
            let mut rgba = 0;
            for bytes in ctx.take_lists() {
                for record in list::records(&bytes).unwrap() {
                    let ops: [f64; 4] = record.operands().collect::<Vec<_>>().try_into().unwrap();
                    match record.op {
                        list::Op::ClearRect => native.push((ops, 0, false)),
                        list::Op::FillRect => native.push((ops, rgba, true)),
                        list::Op::FillColor => {
                            let [r, g, b, a] = ops;
                            rgba =
                                u32::from_be_bytes([r as u8, g as u8, b as u8, (a * 255.0) as u8]);
                        }
                        other => panic!("expected rectangle command, got {}", other.name()),
                    }
                }
            }
            let mut typed = vec![];
            map_body::draw(
                stations.iter().copied(),
                selected,
                departures.iter().copied(),
                now,
                em,
                [width, height],
                |rect, color, fill| typed.push((rect, color, fill)),
            );
            assert_eq!(
                typed, native,
                "stations {n}, selected {selected}, clock {now}"
            );
            compared += 1;
        }
    }
    assert_eq!(compared, 12);
}

fn trace() -> Value {
    let plan =
        contract::compile_path(&Path::new(ROOT).join("../apps/caltrain/app.contract")).unwrap();
    let boot = || Runner::boot(plan.clone(), timetable::Caltrain, Default::default(), "/").unwrap();
    let boards = |runner: &Home| BOARDS.map(|name| texts(runner, name));
    let (next_departure, following_departure) = {
        let mut runner = boot();
        runner.advance(1_680_000.0).unwrap();
        assert_eq!(boards(&runner)[0][1], "0");
        let departure = map_commands(&mut runner, 350.0, 240.0, 1.0);
        runner.advance(1_681_000.0).unwrap();
        (departure, map_commands(&mut runner, 350.0, 240.0, 1.0))
    };
    assert_ne!(next_departure, following_departure);
    let mut runner = boot();
    let initial = boards(&runner);
    let initial_map = map_commands(&mut runner, 350.0, 240.0, 1.0);
    runner.advance(720_000.0).unwrap();
    let on_time = boards(&runner);
    assert_eq!(on_time[1][1], "0");
    runner.advance(721_000.0).unwrap();
    let after = boards(&runner);
    assert!(!after[1].contains(&on_time[1][2]));
    let press = |runner: &mut Home, name| {
        runner.dispatch(node(runner, name), Event::Press).unwrap();
    };
    press(&mut runner, "change-station");
    press(&mut runner, "station-paloalto");
    let selected = boards(&runner);
    press(&mut runner, "change-station");
    runner
        .dispatch(node(&runner, "station-sf"), Event::Hover(true))
        .unwrap();
    let hovered = texts(&runner, "station-hot-sf");
    runner
        .dispatch(node(&runner, "station-sf"), Event::Hover(false))
        .unwrap();
    assert!(!runner.kernel().find_by_test_id("row-sf").is_empty());
    runner
        .dispatch(
            node(&runner, "station-search"),
            Event::Input(ControlValue::Text("sAn".into())),
        )
        .unwrap();
    let search = texts(&runner, "stations-screen");
    json!({"map":{"initial":initial_map,"departure":next_departure,"following":following_departure},"initial": initial, "onTime": on_time, "after": after, "selected": selected, "search": search, "hovered": hovered})
}

fn stage(app: &Path, fixture: &Path) {
    let repo = Path::new(ROOT).parent().unwrap();
    let source = app.join("data/src");
    fs::create_dir_all(&source).unwrap();
    fs::create_dir_all(app.join("assets")).unwrap();
    for file in ["app.contract", "app.json"] {
        fs::copy(fixture.join(file), app.join(file)).unwrap();
    }
    fs::copy(
        repo.join("apps/caltrain/assets/caltrain.png"),
        app.join("assets/caltrain.png"),
    )
    .unwrap();
    home_data::HomeAnswers::read().write_crate_source(&source.join("lib.rs"));
    fs::write(
        app.join("Cargo.toml"),
        format!(
            r#"
[workspace]
[package]
name = "caltrain-home-logic"
version = "0.0.0"
edition = "2021"
[lib]
path = "module.rs"
crate-type = ["cdylib"]
[dependencies]
caltrain-home-data = {{ path = "data" }}
exact-logic-abi = {{ path = {:?} }}
"#,
            repo.join("logic/abi")
        ),
    )
    .unwrap();
    fs::write(
        app.join("data/Cargo.toml"),
        format!(
            r#"
[package]
name = "caltrain-home-data"
version = "0.0.0"
edition = "2021"
[dependencies]
exact-data-seam = {{ path = {:?} }}
"#,
            repo.join("data/seam")
        ),
    )
    .unwrap();
    fs::write(
        app.join("module.rs"),
        "exact_logic_abi::export!(caltrain_home_data::HomeAnswers, caltrain_home_data::HomeAnswers);\n",
    )
    .unwrap();
}

fn stage_drawer(app: &Path, fixture: &Path, trials: &[(&str, &str)]) {
    let repo = Path::new(ROOT).parent().unwrap();
    let crate_dir = app.join("drawer");
    let assets = app.join("drawers");
    fs::create_dir_all(&crate_dir).unwrap();
    fs::create_dir_all(&assets).unwrap();
    fs::copy(fixture.join("drawer.rs"), crate_dir.join("lib.rs")).unwrap();
    fs::copy(fixture.join("map-body.rs"), crate_dir.join("map-body.rs")).unwrap();
    let layout =
        exact_static_web::drawing_layout::Layout::from_contract(&app.join("app.contract"), "map")
            .unwrap();
    fs::write(crate_dir.join("layout.rs"), layout.rust()).unwrap();
    fs::write(
        crate_dir.join("Cargo.toml"),
        r#"
[workspace]
[package]
name = "caltrain-map"
version = "0.0.0"
edition = "2021"
[lib]
path = "lib.rs"
crate-type = ["cdylib"]
[features]
spin-trial = []
stale-output-trial = []
trap-trial = []
layout-id-trial = []
[profile.release]
opt-level = "z"
lto = "fat"
codegen-units = 1
panic = "abort"
"#,
    )
    .unwrap();
    let output = std::process::Command::new("rustc")
        .args(["--print", "sysroot"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let sysroot = String::from_utf8(output.stdout).unwrap();
    let cargo_home = std::env::var_os("CARGO_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::PathBuf::from(std::env::var_os("HOME").unwrap()).join(".cargo")
        });
    let flags = [
        format!("--remap-path-prefix={}=exact", repo.display()),
        format!("--remap-path-prefix={}=drawer", crate_dir.display()),
        format!("--remap-path-prefix={}=cargo", cargo_home.display()),
        format!("--remap-path-prefix={}=rust", sysroot.trim()),
        "-Clink-arg=-zstack-size=65536".into(),
        "-Clink-arg=--initial-memory=1179648".into(),
        "-Clink-arg=--max-memory=1179648".into(),
        "-Clink-arg=--export=__heap_base".into(),
    ]
    .join("\x1f");
    let target = repo
        .join("target/caltrain-drawers")
        .join(app.file_name().unwrap());
    let host = std::process::Command::new("rustc")
        .arg("-vV")
        .output()
        .unwrap();
    let host = String::from_utf8(host.stdout).unwrap();
    let triple = host
        .lines()
        .find_map(|line| line.strip_prefix("host: "))
        .unwrap();
    let strip = Path::new(sysroot.trim())
        .join("lib/rustlib")
        .join(triple)
        .join("bin/llvm-strip");
    let wasm = target.join("wasm32-unknown-unknown/release/caltrain_map.wasm");
    let variants = std::iter::once((None, assets.join("map.wasm"))).chain(
        trials
            .iter()
            .map(|(feature, file)| (Some(*feature), app.parent().unwrap().join(file))),
    );
    for (feature, destination) in variants {
        let mut build = std::process::Command::new(env!("CARGO"));
        build.args(["build", "--release", "--target", "wasm32-unknown-unknown"]);
        if let Some(feature) = feature {
            build.args(["--features", feature]);
        }
        assert!(
            build
                .current_dir(&crate_dir)
                .env("CARGO_TARGET_DIR", &target)
                .env("CARGO_INCREMENTAL", "0")
                .env("CARGO_ENCODED_RUSTFLAGS", &flags)
                .status()
                .unwrap()
                .success(),
            "compile the isolated Caltrain drawer"
        );
        if feature.is_none() {
            if let Some(destination) = std::env::var_os("EXACT_CALTRAIN_DRAWER_SYMBOLS") {
                fs::copy(&wasm, destination).unwrap();
            }
        }
        assert!(
            std::process::Command::new(&strip)
                .arg("--strip-all")
                .arg("--keep-section=exact.drawer.layout")
                .arg("-o")
                .arg(destination)
                .arg(&wasm)
                .status()
                .unwrap_or_else(|error| {
                    panic!(
                        "Cannot run the pinned llvm-strip: {error}. Run rustup component add llvm-tools"
                    )
                })
                .success(),
            "strip the drawer; install the pinned toolchain's llvm-tools component"
        );
    }
}

fn document_failures(files: &[Value], limits: &toml::Table) -> Vec<String> {
    let mut failures = vec![];
    for (path, ceiling) in limits {
        let Some(file) = files.iter().find(|file| file["file"] == *path) else {
            failures.push(format!("{path} is missing"));
            continue;
        };
        for unit in ["raw", "brotli"] {
            let actual = file[unit].as_u64().unwrap();
            let limit = ceiling[unit].as_integer().unwrap() as u64;
            if actual > limit {
                failures.push(format!("{path} {unit}: {actual} exceeds {limit} B"));
            }
        }
    }
    for file in files {
        let path = file["file"].as_str().unwrap();
        if path.ends_with(".html") && !limits.contains_key(path) {
            failures.push(format!("{path} has no ceiling"));
        }
    }
    failures
}

fn drawing_byte_failures(
    module: i64,
    module_limit: i64,
    home_raw_growth: i64,
    home_raw_limit: i64,
) -> Vec<String> {
    let mut failures = vec![];
    for (subject, actual, limit) in [
        ("drawer Brotli", module, module_limit),
        ("Home raw growth", home_raw_growth, home_raw_limit),
    ] {
        if actual > limit {
            failures.push(format!("{subject}: {actual} exceeds {limit} B"));
        }
    }
    failures
}

fn artifact_brotli(files: &[Value], path: &str) -> i64 {
    files
        .iter()
        .find(|row| row["file"] == path)
        .unwrap_or_else(|| panic!("missing {path}"))["brotli"]
        .as_i64()
        .unwrap()
}

fn home_raw_growth(home: &[u8], control: &[u8]) -> i64 {
    home.len() as i64 - control.len() as i64
}

fn control_publications(app: &Path, work: &Path) -> [(Vec<u8>, i64); 2] {
    let entry = app.join("app.contract");
    let original = fs::read_to_string(&entry).unwrap();
    let surface = "canvas surface=allStations.map(selectedId, northBoard, nowMs, tv ? 24 : 16)";
    assert_eq!(original.matches(surface).count(), 1);
    fs::write(&entry, original.replacen(surface, "view", 1)).unwrap();
    let controls = [("release", false), ("development", true)].map(|(mode, development)| {
        let out = work.join(format!("control-{mode}"));
        let result = exact_static_web::build(&exact_static_web::Build {
            app: app.into(),
            out: out.clone(),
            development,
            fragment: None,
        });
        (out, result)
    });
    fs::write(entry, original).unwrap();
    controls.map(|(out, result)| {
        assert_eq!(result.exit_code, 0, "{:?}", result.findings);
        let files = result.result["files"].as_array().unwrap();
        assert!(files
            .iter()
            .all(|row| !row["file"].as_str().unwrap().starts_with("drawers/")));
        (
            fs::read(out.join("index.html")).unwrap(),
            artifact_brotli(files, "index.html"),
        )
    })
}

#[test]
fn seeded_drawer_ceiling_refuses_one_more_brotli_byte() {
    let limits: toml::Table = toml::from_str(include_str!("caltrain-home/bytes.toml")).unwrap();
    let ceiling = limits["drawer"]["brotli"].as_integer().unwrap();
    assert!(drawing_byte_failures(2048, ceiling, 0, 0).is_empty());
    assert_eq!(
        drawing_byte_failures(2049, ceiling, -1, 0),
        ["drawer Brotli: 2049 exceeds 2048 B"]
    );
}

fn check_home_growth_seeds(mode: &str, home: &[u8], control: &[u8]) {
    // Seed at the measured boundary so a smaller publication still tests the refusal.
    let baseline = home_raw_growth(home, control);
    let check = |home: &[u8], control: &[u8]| {
        drawing_byte_failures(0, 0, home_raw_growth(home, control), baseline)
    };
    let drawer: &[u8; 30] = b"<!--drawer-only growth seed-->";
    let failures = check(&[home, drawer].concat(), control);
    assert_eq!(
        failures,
        [format!(
            "Home raw growth: {} exceeds {baseline} B",
            baseline + 30
        )]
    );
    println!("{mode} 30 B drawer seed: {}", failures[0]);

    let shared = format!("<!--{:107}-->", "shared context");
    assert_eq!(shared.len(), 114);
    let shared = shared.as_bytes();
    assert!(check(&[home, shared].concat(), &[control, shared].concat()).is_empty());
    println!("{mode} 114 B shared seed: Home raw growth stays at {baseline} B");
}

#[test]
#[ignore = "requires exact-web-bake and EXACT_CALTRAIN_SITE for the browser publication"]
fn home_publication_and_runner_trace() {
    let fixture = Path::new(ROOT).join("tests/caltrain-home");
    let work = std::path::PathBuf::from(std::env::var_os("EXACT_CALTRAIN_SITE").unwrap());
    fs::create_dir_all(&work).unwrap();
    let app = work.join("app");
    stage(&app, &fixture);
    home_data::reordered_publication_is_refused(&app, &work);
    stage_drawer(&app, &fixture, &[("spin-trial", "spin.wasm")]);
    fs::write(
        work.join("runner.json"),
        serde_json::to_vec(&trace()).unwrap(),
    )
    .unwrap();
    let limits: toml::Table = toml::from_str(include_str!("caltrain-home/bytes.toml")).unwrap();
    let module_limit = limits["drawer"]["brotli"].as_integer().unwrap();
    let mut failures = vec![];
    let controls = control_publications(&app, &work);
    for ((mode, development), (control, control_brotli)) in
        [("release", false), ("development", true)]
            .into_iter()
            .zip(controls)
    {
        let home_raw_limit = limits["drawer"]["home_raw"][mode].as_integer().unwrap();
        for (mode, trial, build) in [
            (
                mode.to_owned(),
                false,
                exact_static_web::build as fn(&exact_static_web::Build) -> _,
            ),
            (
                format!("page-{mode}"),
                true,
                exact_static_web::build_with_page_drawer_for_lab,
            ),
        ] {
            let result = build(&exact_static_web::Build {
                app: app.clone(),
                out: work.join(&mode),
                development,
                fragment: None,
            });
            if result.exit_code != 0 {
                failures.push(format!("{mode}: {:?}", result.findings));
                continue;
            }
            let files = result.result["files"].as_array().unwrap();
            println!("{mode}: {}", result.result["files"]);
            let module = files
                .iter()
                .filter(|row| {
                    row["file"]
                        .as_str()
                        .is_some_and(|path| path.starts_with("drawers/") && path.ends_with(".wasm"))
                })
                .collect::<Vec<_>>();
            if let [module] = module.as_slice() {
                let home = fs::read(work.join(&mode).join("index.html")).unwrap();
                let raw_growth = home_raw_growth(&home, &control);
                let brotli = artifact_brotli(files, "index.html");
                let brotli_growth = brotli - control_brotli;
                let brotli_reading = format!(
                    "Home Brotli difference: {brotli_growth} B ({brotli} - {control_brotli})"
                );
                println!("{mode} Home raw growth: {raw_growth} B, {brotli_reading}");
                let size = drawing_byte_failures(
                    module["brotli"].as_i64().unwrap(),
                    module_limit,
                    raw_growth,
                    home_raw_limit,
                );
                let findings = size
                    .into_iter()
                    .map(|finding| format!("{mode}: {finding} ({brotli_reading})"));
                if trial {
                    for finding in findings {
                        println!("trial {finding}");
                    }
                } else {
                    failures.extend(findings);
                    check_home_growth_seeds(&mode, &home, &control);
                }
            } else {
                failures.push(format!(
                    "{mode}: expected one drawer artifact, found {}",
                    module.len()
                ));
            }
            if !trial && !development {
                let mut scripts = limits
                    .get("release-scripts")
                    .and_then(toml::Value::as_table)
                    .cloned()
                    .unwrap_or_default();
                for file in files
                    .iter()
                    .filter_map(|file| file["file"].as_str())
                    .filter(|file| file.ends_with(".html"))
                {
                    let sizes = script_bytes::inline_script_sizes(&work.join(&mode).join(file));
                    if let Some(ceiling) = scripts.remove(file) {
                        let ceiling: Vec<u64> = ceiling.try_into().unwrap();
                        failures.extend(script_bytes::script_failures(file, &sizes, &ceiling));
                    } else if !sizes.is_empty() {
                        failures.push(format!("{file}: release scripts {sizes:?} have no ceiling"));
                    }
                }
                failures.extend(
                    scripts
                        .keys()
                        .map(|file| format!("{file}: script ceiling has no publication")),
                );
            }
            if !trial {
                failures.extend(
                    document_failures(files, limits[&mode].as_table().unwrap())
                        .into_iter()
                        .map(|finding| format!("{mode}: {finding}")),
                );
            }
        }
    }
    selected_station_publications(&work, &app);
    drawing_samples(&work, &app, &fixture);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn selected_station_publications(work: &Path, app: &Path) {
    let entry = app.join("app.contract");
    let original = fs::read_to_string(&entry).unwrap();
    let selected = [
        (
            "state stationId = none",
            "state stationId = some(\"paloalto\")",
        ),
        (
            "state nowMs = seededEpoch",
            "state nowMs = seededEpoch + 1681000",
        ),
    ]
    .into_iter()
    .fold(original.clone(), |text, (before, after)| {
        assert_eq!(text.matches(before).count(), 1);
        text.replacen(before, after, 1)
    });
    fs::write(&entry, selected).unwrap();
    let mut failures = Vec::new();
    for (mode, development) in [("release", false), ("development", true)] {
        let result = exact_static_web::build(&exact_static_web::Build {
            app: app.into(),
            out: work.join(format!("selected-{mode}")),
            development,
            fragment: None,
        });
        if result.exit_code != 0 {
            failures.push(format!("{mode}: {:?}", result.findings));
        }
    }
    fs::write(entry, original).unwrap();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn drawing_samples(work: &Path, staged: &Path, fixture: &Path) {
    let app = work.join("drawing-app");
    fs::create_dir_all(app.join("drawers")).unwrap();
    fs::copy(
        staged.join("drawers/map.wasm"),
        app.join("drawers/map.wasm"),
    )
    .unwrap();
    let mut manifest: Value =
        serde_json::from_slice(&fs::read(staged.join("app.json")).unwrap()).unwrap();
    for key in ["rust", "icons"] {
        manifest.as_object_mut().unwrap().remove(key);
    }
    fs::write(app.join("app.json"), serde_json::to_vec(&manifest).unwrap()).unwrap();
    let source = fs::read_to_string(fixture.join("drawing.contract")).unwrap();
    assert_eq!(source.matches("range(8)").count(), 1);
    let mut failures = Vec::new();
    for rows in [8, 64] {
        fs::write(
            app.join("app.contract"),
            source.replacen("range(8)", &format!("range({rows})"), 1),
        )
        .unwrap();
        for (mode, development) in [("release", false), ("development", true)] {
            let cases = [
                (
                    format!("drawing-{mode}-{rows}"),
                    exact_static_web::build as fn(&exact_static_web::Build) -> _,
                ),
                (
                    format!("drawing-page-{mode}-{rows}"),
                    exact_static_web::build_with_page_drawer_for_lab,
                ),
            ];
            for (name, build) in cases.into_iter().take(if rows == 8 { 2 } else { 1 }) {
                let result = build(&exact_static_web::Build {
                    app: app.clone(),
                    out: work.join(&name),
                    development,
                    fragment: None,
                });
                if result.exit_code != 0 {
                    failures.push(format!("{name}: {:?}", result.findings));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn home_document_ceiling_refuses_one_byte_of_growth() {
    let limits: toml::Table = toml::from_str("[\"index.html\"]\nraw = 8\nbrotli = 4").unwrap();
    for (raw, brotli, expected) in [
        (8, 4, vec![]),
        (7, 3, vec![]),
        (
            9,
            5,
            vec![
                "index.html raw: 9 exceeds 8 B",
                "index.html brotli: 5 exceeds 4 B",
            ],
        ),
    ] {
        assert_eq!(
            document_failures(
                &[json!({"file": "index.html", "raw": raw, "brotli": brotli})],
                &limits
            ),
            expected
        );
    }
}

fn sample_publications(name: &str, source: impl Fn(usize) -> String) {
    let work = std::path::PathBuf::from(std::env::var_os("EXACT_CALTRAIN_SITE").unwrap());
    let app = work.join(format!("{name}-app"));
    fs::create_dir_all(&app).unwrap();
    fs::write(
        app.join("app.json"),
        r#"{"name":"Sample","app":{"id":"org.exact.sample","name":"Sample","origin":"https://sample.example"}}"#,
    )
    .unwrap();
    let mut failures = vec![];
    for rows in [8, 64] {
        fs::write(app.join("app.contract"), source(rows)).unwrap();
        for (mode, development) in [("release", false), ("development", true)] {
            let result = exact_static_web::build(&exact_static_web::Build {
                app: app.clone(),
                out: work.join(format!("{name}-{mode}-{rows}")),
                development,
                fragment: None,
            });
            if result.exit_code != 0 {
                failures.push(format!("{mode}/{rows}: {:?}", result.findings));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
#[ignore = "publishes clock sample documents for the browser cost check"]
fn timer_clock_sample_publications() {
    sample_publications("clock", |rows| {
        format!(
            r#"component App:
  state elapsed = 0
  state delta = 0
  action tick:
    elapsed = performanceNow()
    delta = performanceNow() - performanceNow()
  task ticker mount:
    every(1000, tick)
  view:
    column:
      text elapsed.toString() testId="elapsed"
      text delta.toString() testId="delta"
      for i in range({rows}) key=i:
        text "Retained" testId="retained"
"#
        )
    });
}

#[test]
#[ignore = "publishes scheme sample documents for browser transaction and cost checks"]
fn scheme_sample_publications() {
    let sample = |rows, viewport: bool| {
        let shape = if viewport {
            "type Window = {\n  width: number,\n}\n"
        } else {
            ""
        };
        let resource = if viewport {
            "  resource viewport = exactViewport() as shape Window\n"
        } else {
            ""
        };
        let view = if viewport {
            "      text viewport.width.toString() testId=\"width\"\n"
        } else {
            ""
        };
        format!(
            r#"{shape}component App:
{resource}  state result = 0
  state divisor = 0
  action refuse:
    setScheme("dark")
    result = 1 / divisor
  action dark:
    setScheme("dark")
  action system:
    setScheme("system")
  view:
    column:
{view}      text result.toString() testId="result"
      button press=refuse testId="refuse":
        text "Refuse"
      button press=dark testId="dark":
        text "Dark"
      button press=system testId="system":
        text "System"
      for i in range({rows}) key=i:
        text "Retained" testId="retained"
"#
        )
    };
    sample_publications("scheme", |rows| sample(rows, false));
    sample_publications("scheme-viewport", |rows| sample(rows, true));
}

#[test]
#[ignore = "publishes hover sample documents for browser delivery and cost checks"]
fn hover_sample_publications() {
    let source = include_str!("caltrain-home/hover.contract");
    let anchor = "range(8)";
    assert_eq!(source.matches(anchor).count(), 1);
    sample_publications("hover", |rows| {
        source.replacen(anchor, &format!("range({rows})"), 1)
    });
}

#[test]
#[ignore = "publishes attachment sample documents for the retirement cost check"]
fn attachment_sample_publications() {
    sample_publications("attachment", |rows| {
        format!(
            r#"component App:
  state shown = true
  state amount = 0
  state divisor = 0
  state last = ""
  state hovered = false
  action retire:
    shown = false
  action refuse:
    shown = false
    amount = 1 / divisor
  action key(value: string):
    last = value
  action hover(over: bool):
    hovered = over
  view:
    column:
      head description="Attachment sample"
      text "/*control.after-patch*/" testId="literal"
      text last testId="last"
      text hovered.toString() testId="hovered"
      text amount.toString()
      button press=retire testId="retire":
        text "Retire"
      button press=refuse testId="refuse":
        text "Refuse"
      if shown:
        column testId="retiring":
          input keydown=key aria-label="Key log input" testId="key"
          button hover=hover testId="hover":
            text "Hover"
      for i in range({rows}) key=i:
        text "Retained" testId="retained"
"#
        )
    });
}

fn root_color_sample(rows: usize, initial: &str, new_payload: &str) -> String {
    format!(
        r#"component App:
  state sky = {initial}
  state count = 0
  derive canvasColor = match sky {{ case some(c) => c, case none => "-exact-grouped-background" }}
  action toggle:
    sky = match sky {{ case some(c) => none, case none => some({new_payload}) }}
  action tick:
    count = count + 1
  task ticker mount:
    every(60000, tick)
  view:
    main background-color=canvasColor testId="root-color":
      button press=toggle testId="toggle":
        text "Toggle"
      button press=tick testId="tick":
        text count.toString()
      for i in range({rows}) key=i:
        text "Retained" testId="retained"
"#
    )
}

#[test]
#[ignore = "publishes enabled and disabled root backgrounds for the browser check"]
fn root_color_sample_publications() {
    sample_publications("style", |rows| {
        root_color_sample(rows, r##"some("#05081a")"##, r##""#05081a""##)
    });
    sample_publications("style-plain", |rows| {
        root_color_sample(rows, "none", r##""#05081a""##)
    });
}

#[test]
fn root_color_refuses_a_second_payload_in_the_same_slot() {
    let work = tempfile::tempdir().unwrap();
    let app = work.path();
    fs::write(
        app.join("app.json"),
        r#"{"name":"Sample","app":{"id":"org.exact.sample","name":"Sample","origin":"https://sample.example"}}"#,
    ).unwrap();
    fs::write(
        app.join("app.contract"),
        root_color_sample(8, r##"some("#05081a")"##, r##""#881101""##),
    )
    .unwrap();
    let result = exact_static_web::build(&exact_static_web::Build {
        app: app.into(),
        out: app.join("site"),
        development: false,
        fragment: None,
    });
    assert_ne!(
        result.exit_code, 0,
        "the limited proof must refuse independently written payloads"
    );
    assert!(
        result.findings.iter().any(|finding| finding
            .message
            .contains("value needs finite constant alternatives")),
        "{:?}",
        result.findings
    );
    assert!(!app.join("site").exists());
}

#[test]
#[ignore = "publishes both timer actions across a deferred route navigation"]
fn clock_route_sample_publications() {
    sample_publications("clock-route", |rows| {
        format!(
            r#"routes nav:
  home "/" render=build:
    detail "/detail" render=request
  notfound render=build
component App:
  state elapsed = 0
  action tick:
    elapsed = performanceNow()
  task ticker mount:
    every(1000, tick)
  view:
    main:
      if top(nav).name == "home":
        link href="/detail" testId="link":
          text "Detail"
      else:
        text "Detail page" testId="detail"
      text elapsed.toString() testId="elapsed"
      for i in range({rows}) key=i:
        text "Retained" testId="retained"
"#
        )
    });
}

#[test]
#[ignore = "publishes a routed viewport with an authored title for the browser check"]
fn authored_metadata_attachment_publication() {
    let work = std::path::PathBuf::from(std::env::var_os("EXACT_CALTRAIN_SITE").unwrap());
    let app = work.join("metadata-app");
    fs::create_dir_all(&app).unwrap();
    fs::write(
        app.join("app.json"),
        r#"{"name":"function routeGates(){for(const [index,row]of resources.entries()){","app":{"id":"org.exact.metadata","name":"Metadata"}}"#,
    )
    .unwrap();
    fs::write(
        app.join("app.contract"),
        include_str!("root-head.contract").replacen(
            "component App:\n",
            "type Window = { width: number }\ncomponent App:\n  resource viewport = exactViewport() as shape Window\n",
            1,
        ).replacen(
            "text \"Change\"",
            "text viewport.width.toString()",
            1,
        ),
    )
    .unwrap();
    for (mode, development) in [("release", false), ("development", true)] {
        let result = exact_static_web::build(&exact_static_web::Build {
            app: app.clone(),
            out: work.join(format!("metadata-{mode}")),
            development,
            fragment: None,
        });
        assert_eq!(result.exit_code, 0, "{mode}: {:?}", result.findings);
    }
}

#[test]
#[ignore = "publishes scheme effects with a timer and a resource"]
fn scheme_late_refusal_publications() {
    sample_publications("scheme-late", |rows| {
        format!(
            r#"type Reply = {{ value: string }}
source sample() -> Reply[]:
  url "https://sample.example/value"
component App:
  state timing = false
  state requesting = false
  state beats = 0
  state focused = 0
  resource reply = sample() when requesting as shape Reply[] else empty()
  action startTimer:
    setScheme("dark")
    timing = true
  action startDialog:
    setScheme("dark")
    timing = true
    showModal("scheme-dialog")
  action focusDialog:
    focused = focused + 1
  action startRequest:
    setScheme("dark")
    requesting = true
  action tick:
    beats = beats + 1
  task ticker when timing:
    after(30, tick)
  view:
    column:
      button press=startTimer testId="timer":
        text "Start timer"
      button press=startRequest testId="request":
        text "Start request"
      button press=startDialog testId="open-dialog":
        text "Open dialog"
      dialog id="scheme-dialog":
        input focus=focusDialog autofocus=true aria-label="Dialog input" testId="dialog-input"
      text focused.toString() testId="focused"
      text beats.toString() testId="beats"
      text reply.length.toString() testId="reply"
      for i in range({rows}) key=i:
        text "Retained" testId="retained"
"#
        )
    });
}

#[test]
#[ignore = "publishes a scheme action and a sibling route under an app path"]
fn scheme_scope_publications() {
    sample_publications("scheme-scope", |_| {
        r#"routes nav:
  home "/app" render=build:
    detail "/app/detail" render=request
  notfound render=build
component App:
  action follow(url: string):
    nav = go(nav, url)
  action dark:
    setScheme("dark")
  view:
    main navigate=follow navigationKey=`${top(nav).id}`:
      if top(nav).name == "home":
        button press=dark testId="dark":
          text "Dark"
        link href="/app/detail" testId="detail":
          text "Detail"
      else:
        text "Detail page"
"#
        .into()
    });
    sample_publications("scheme-only", |_| {
        r#"component App:
  action dark:
    setScheme("dark")
  action system:
    setScheme("system")
  view:
    main:
      button press=dark testId="dark":
        text "Dark"
      button press=system testId="system":
        text "System"
"#
        .into()
    });
}

#[test]
#[ignore = "publishes removable single-handler inputs with and without hover"]
fn retired_input_publications() {
    let source = |rows, hover| {
        format!(
            r#"component App:
  state showing = true
  state query = ""
  action removeRow:
    showing = false
  action inputText(value: string):
    query = value
  action ignore(over: bool):
    query = query
  action tick:
    query = query
  task timer when showing == false:
    after(1000, tick)
  view:
    main:
{hover}      button press=removeRow testId="remove":
        text "Remove"
      text query testId="query"
      if showing:
        input value=query input=inputText aria-label="Search" testId="input"
      column testId="text-root" gap=(showing ? 1 : 2):
        input value=query input=inputText aria-label="Search two" testId="text-input"
      for i in range({rows}) key=i:
        text "Retained" testId="retained"
"#
        )
    };
    sample_publications("retired-input", |rows| {
        source(
            rows,
            "      button hover=ignore testId=\"hover\":\n        text \"Hover\"\n",
        )
    });
    sample_publications("contained-input", |rows| source(rows, ""));
    sample_publications("retired-shape", |rows| {
        format!(
            r#"component App:
  state showing = true
  state count = ""
  state hovered = false
  action retire:
    showing = false
  action press(by: string):
    count = count + by
  action hover(over: bool):
    hovered = over
  view:
    main:
      button hover=hover testId="hover":
        text "Hover"
      button press=retire testId="remove":
        text "Remove"
      text count testId="count"
      text hovered.toString() testId="hovered"
      if showing:
        column:
          button press=press("A") testId="shaped-first":
            text count
        column:
          button press=press("B") testId="shaped-second":
            text count
      for i in range({rows}) key=i:
        text "Retained" testId="retained"
"#
        )
    });
}

#[test]
#[ignore = "publishes retained hover targets across deferred handoff"]
fn hover_route_publications() {
    let route = |rows| {
        format!(
            r#"routes nav:
  home "/" render=build:
    detail "/detail" render=request
  notfound render=build
component App:
  state showing = true
  state hot = ""
  state count = 0
  state pressed = false
  action follow(url: string):
    nav = go(nav, url)
  action pressSecond:
    pressed = true
  action retire:
    showing = false
  action restore:
    showing = true
  action moved(id: string, over: bool):
    count = count + 1
    hot = over ? id : ""
  view:
    main navigate=follow navigationKey=`${{top(nav).id}}`:
      button hover=moved("first") testId="first":
        text "First"
      text hot testId="hot"
      text count.toString() testId="count"
      text pressed.toString() testId="pressed"
      if top(nav).name == "home":
        link href="/detail" testId="link":
          text "Detail"
      else:
        button press=retire testId="retire":
          text "Remove"
        button press=restore testId="restore":
          text "Restore"
        if showing:
          button press=pressSecond hover=moved("second") testId="second":
            text "Second"
      for i in range({rows}) key=i:
        text "Retained" testId="retained"
"#
        )
    };
    sample_publications("hover-route", route);
    sample_publications("hover-cold", |rows| {
        let authored = route(rows);
        let hover = r#"button hover=moved("first")"#;
        assert_eq!(authored.matches(hover).count(), 1);
        authored.replacen(hover, "button press=pressSecond", 1)
    });
}

#[test]
#[ignore = "publishes a timer whose route is reached after mount"]
fn detail_clock_publications() {
    sample_publications("clock-detail", |rows| {
        format!(
            r#"routes nav:
  home "/" render=build:
    detail "/detail" render=request
  notfound render=build
component App:
  state elapsed = 0
  state count = 0
  action tick:
    elapsed = performanceNow()
  action increment:
    count = count + 1
  task ticker when top(nav).name == "detail":
    every(1000, tick)
  view:
    main:
      if top(nav).name == "home":
        button press=increment testId="count":
          text count.toString()
        link href="/detail" testId="link":
          text "Detail"
      else:
        text "Detail page" testId="detail"
      text elapsed.toString() testId="elapsed"
      for i in range({rows}) key=i:
        text "Retained" testId="retained"
"#
        )
    });
}

#[test]
fn root_color_publishes_the_option_from_document_state() {
    check_document_root_color("c", "#05081aff");
}

#[test]
fn root_color_publishes_literal_arms_for_an_option_in_document_state() {
    check_document_root_color(r#""black""#, "#000000ff");
}

fn check_document_root_color(some_arm: &str, color: &str) {
    let work = tempfile::tempdir().unwrap();
    fs::write(
        work.path().join("app.json"),
        r#"{"name":"Visit color","app":{"id":"org.exact.visit-color","name":"Visit color"}}"#,
    )
    .unwrap();
    fs::write(
        work.path().join("app.contract"),
        r##"routes nav:
  home "/" render=build:
    detail "/detail" render=build
  notfound render=build
component App:
  state sky = some("#05081a")
  derive canvas = match sky { case some(c) => c, case none => "white" }
  action toggle:
    sky = match sky { case some(c) => none, case none => some("#05081a") }
  view:
    main background-color=canvas:
      text canvas
      button press=toggle:
        text "Toggle"
"##
        .replace("=> c,", &format!("=> {some_arm},")),
    )
    .unwrap();
    for development in [false, true] {
        let out = work.path().join(if development {
            "development"
        } else {
            "release"
        });
        let result = exact_static_web::build(&exact_static_web::Build {
            app: work.path().into(),
            out: out.clone(),
            development,
            fragment: None,
        });
        assert_eq!(result.exit_code, 0, "{:?}", result.findings);
        let html = fs::read_to_string(out.join("index.html")).unwrap();
        assert!(html.contains(&format!("style=\"background-color:{color};\"")));
        assert!(html.contains("background-color:#ffffffff;"));
        assert!(!html.contains("visitState:"));
        assert!(!html.contains("function keptCopy()"));
    }
}

#[test]
#[ignore = "publishes authored text that resembles continuation assembly code"]
fn authored_continuation_publications() {
    sample_publications("continuation-text", |_| {
        r#"routes nav:
  home "/" render=build:
    detail "/detail" render=request
  notfound render=build
component App:
  state label = "routeInput(destination,owner); document.currentScript.remove(); adopt(r,view());turn(()=>{});"
  action follow(url: string):
    nav = go(nav, url)
  action dark:
    setScheme("dark")
  view:
    main navigate=follow navigationKey=`${top(nav).id}`:
      text label testId="literal"
      if top(nav).name == "home":
        button press=dark testId="dark":
          text "Dark"
        link href="/detail" testId="link":
          text "Detail"
      else:
        text "Detail page" testId="detail"
"#.into()
    });
    sample_publications("instance-key-text", |rows| {
        format!(
            r#"routes nav:
  tab home "/" render=build:
    detail "/detail" render=request
  tab other "/other" render=build
  notfound render=build
component App:
  state label = "Before"
  action follow(url: string):
    nav = go(nav, url)
  action writeLabel:
    label = "}})([v,...items]))"
  view:
    main navigate=follow navigationKey=`${{top(nav).id}}`:
      text "}})([v,...items]))" testId="literal"
      text label testId="written"
      button press=writeLabel testId="write":
        text "Write"
      for i in range({rows}) key=i:
        text "Retained" testId="retained"
"#
        )
    });
}

#[test]
#[ignore = "publishes removed focus and hover targets for a browser history traversal"]
fn retired_visit_publications() {
    sample_publications("retired-visit", |rows| {
        format!(
            r#"routes nav:
  home "/" render=build:
    middle "/middle" render=build:
      detail "/detail" render=build
  notfound render=build
component App:
  state entered = false
  action follow(url: string):
    nav = go(nav, url)
  action middle:
    nav = push(nav, "/middle")
  action detail:
    nav = push(nav, "/detail")
  action previous:
    nav = back(nav)
  action hover(inside: bool):
    if inside:
      entered = true
    else:
      nav = back(nav)
  view:
    main navigate=follow navigationKey=`${{top(nav).id}}`:
      text top(nav).name testId="route"
      if top(nav).name == "home":
        button press=middle testId="middle":
          text "Middle"
      if top(nav).name == "middle":
        button press=detail testId="detail":
          text "Detail"
      if top(nav).name == "detail":
        input blur=previous aria-label="Go back on blur" testId="blur"
        button hover=hover testId="hover":
          text "Go back on leave"
        text entered.toString() testId="entered"
      for i in range({rows}) key=i:
        text "Retained" testId="retained"
"#
        )
    });
}
