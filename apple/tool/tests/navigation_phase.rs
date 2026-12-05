//! Painted tab roots and URL entry are held to the hostless engine on the simulator.
#[path = "navigation/dismissal.rs"]
mod dismissal;
#[path = "navigation/field_turn.rs"]
mod field_turn;
#[path = "navigation/paint_capture.rs"]
mod paint_capture;
#[path = "navigation/painted_repairs.rs"]
mod painted_repairs;
#[path = "navigation/viewport_work.rs"]
mod viewport_work;
use exact_apple_tool::{
    build::{self, Options, Product},
    root,
    simulator::Simulator,
    Result,
};
use exact_engine_api::*;
use exact_engine_interim::Interim;
use paint_capture::{read_presented_pixels, rgb, Screenshot};
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
};
fn prepare_native() -> Result<()> {
    build::prebuild(true)
}
struct Measure;
impl Platform for Measure {
    fn measure(&self, text: &str, size: f32, width: f32) -> Metrics {
        Metrics {
            width: (text.len() as f32 * size).min(width),
            height: size,
            baseline: size,
        }
    }
}
fn source(name: &str, paint: &str, cover: bool, inner: bool) -> PathBuf {
    source_with(
        include_str!("navigation/tabbed.contract"),
        name,
        paint,
        cover,
        inner,
    )
}

fn fixture_attributes(source: &str, anchor: &str, attributes: &str) -> Option<String> {
    (source.matches(anchor).count() == 1)
        .then(|| source.replacen(anchor, &format!("{anchor} {attributes}"), 1))
}

#[test]
fn fixture_attributes_refuse_absent_and_repeated_anchors() {
    assert_eq!(
        fixture_attributes("column", "column", "width=100").as_deref(),
        Some("column width=100")
    );
    assert!(fixture_attributes("row", "column", "width=100").is_none());
    assert!(fixture_attributes("column\ncolumn", "column", "width=100").is_none());
}

fn source_with(template: &str, name: &str, paint: &str, cover: bool, inner: bool) -> PathBuf {
    let dir = root().join("target/navigation-phase").join(name);
    fs::create_dir_all(&dir).unwrap();
    let anchor = if inner {
        "column flex=1 min-height=0 position=\"relative\""
    } else {
        "main display=\"flex\""
    };
    let mut text = fixture_attributes(template, anchor, paint)
        .expect("the fixture attributes need one anchor");
    if cover {
        text = fixture_attributes(&text, "main display=\"flex\"", "viewport-fit=\"cover\"")
            .expect("the viewport fixture needs one root");
    }
    fs::write(dir.join("app.contract"), text).unwrap();
    fs::copy(root().join("apps/hello/app.json"), dir.join("app.json")).unwrap();
    dir.join("app.contract")
}
fn oracle(source: &Path, cold: &str, steps: &[Value]) -> Vec<Value> {
    // A nonpainting probe reads the router value through the engine, including its selected tab.
    let probe=fs::read_to_string(source).unwrap()+"      text top(nav).name testId=\"oracle-top\" display=\"none\"\n      text nav.tab testId=\"oracle-tab\" display=\"none\"\n";
    let plan = contract::compile_path_source(source, &probe)
        .unwrap()
        .encode();
    let mut engine = Interim::from_plan(
        &plan,
        1,
        Box::new(Measure),
        Viewport {
            width: 390.,
            height: 844.,
            font: 17.,
        },
        exact_engine_interim::Links::ALL,
    )
    .unwrap();
    engine.open(cold).unwrap();
    let mut rows = vec![];

    for step in std::iter::once(&Value::Null).chain(steps) {
        if let Some(url) = step["open"].as_str() {
            engine.open(url).unwrap();
        }
        if let Some(name) = step["press"].as_str() {
            let id = match name {
                "First" => "tab-first".into(),
                "Second" => "tab-second".into(),
                _ => {
                    let (screen, action) = name.split_once(' ').expect("screen and control");
                    format!("{screen}-{action}")
                }
            };
            let Answered::Node(Some(node)) = engine
                .sync(Question::Find {
                    test_id: id.clone(),
                })
                .unwrap()
            else {
                panic!("missing {id}")
            };
            assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
            assert_eq!(engine.run(), Verdict::Accepted);
        }
        let mut read = |id: &str| {
            let Answered::Node(Some(node)) =
                engine.sync(Question::Find { test_id: id.into() }).unwrap()
            else {
                panic!("missing probe {id}")
            };
            let Answered::Texts(texts) = engine.sync(Question::Text { node }).unwrap() else {
                panic!("probe text")
            };
            texts
        };
        let texts = read("oracle-top");
        let selected = if read("oracle-tab") == ["second"] {
            "Second"
        } else {
            "First"
        };
        rows.push(json!({"texts":texts, "selected":selected}));
    }
    rows
}
fn walk(
    device: &mut Simulator,
    product: &Product,
    cold: &str,
    steps: &[Value],
    seed: &str,
) -> Result<Value> {
    walk_capturing(device, product, cold, steps, seed, |_| true)
}

fn walk_capturing(
    device: &mut Simulator,
    product: &Product,
    cold: &str,
    steps: &[Value],
    seed: &str,
    capture_state: impl Fn(usize) -> bool,
) -> Result<Value> {
    walk_with_capture(
        device,
        product,
        cold,
        steps,
        seed,
        &[],
        |device, name, _, index, _| {
            capture_state(index)
                .then(|| device.screenshot(name))
                .transpose()
        },
    )
}

fn walk_with_capture(
    device: &mut Simulator,
    product: &Product,
    cold: &str,
    steps: &[Value],
    seed: &str,
    extra_arguments: &[&str],
    capture_frame: impl Fn(&Simulator, &str, &Value, usize, &Path) -> Result<Option<PathBuf>>,
) -> Result<Value> {
    fs::write(
        product.bundle.join("walk.json"),
        serde_json::to_vec(steps).unwrap(),
    )
    .unwrap();
    exact_apple_tool::run(
        "/usr/bin/codesign",
        &exact_apple_tool::strings(&["--force", "--sign", "-", product.bundle.to_str().unwrap()]),
    )?;
    device.install(product)?;
    let capture = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let name = format!("phase-{capture}.json");
    let mut arguments = vec![
        "--tree",
        &name,
        "--navigation-walk",
        "walk.json",
        "--url",
        cold,
        "--applier-seed",
        seed,
    ];
    arguments.extend_from_slice(extra_arguments);
    let pid = device.start(product, &arguments)?;
    let documents = device.documents(product)?;
    let mut shots = Vec::new();
    let mut record = Value::Null;
    for index in 0..=steps.len() {
        let checkpoint = format!("{name}.{index}");
        let final_state = index == steps.len();
        record = device.tree_in(
            &documents,
            if final_state { &name } else { &checkpoint },
            pid,
        )?;
        let states = record["walk"].as_array().unwrap();
        assert_eq!(states.len(), index + 1, "checkpoint {checkpoint}: {record}");
        let state = &states[index];
        let expected_refusal = index
            .checked_sub(1)
            .and_then(|i| steps[i]["expect-refusal"].as_str());
        let refusal = state["refusal"]
            .as_str()
            .expect("checkpoint refusal record");
        let allowed_refusal = index
            .checked_sub(1)
            .and_then(|i| steps[i]["allow-refusal"].as_str());
        if !expected_refusal.map_or(
            refusal.is_empty() || allowed_refusal.is_some_and(|allowed| refusal.contains(allowed)),
            |expected| refusal.contains(expected),
        ) {
            return Err(format!("checkpoint {checkpoint}: {}", state["refusal"]).into());
        }
        let screenshot = format!("phase-{capture}-{index}.png");
        let checkpoint_path = documents.join(&checkpoint);
        match capture_frame(device, &screenshot, &record, index, &checkpoint_path) {
            Ok(Some(path)) => shots.push((index, path)),
            Ok(None) => {}
            Err(error) => {
                device.stop(pid)?;
                return Err(error);
            }
        }
        if !final_state {
            fs::write(documents.join(format!("{checkpoint}.advance")), b"").unwrap();
        }
    }
    let scale = record["scale"].as_f64().unwrap();
    for (state, shot) in shots {
        read_presented_pixels(&shot, scale, &mut record["walk"][state]);
    }
    fs::write(
        root().join("target/skelios/evidence").join(name),
        serde_json::to_vec_pretty(&record).unwrap(),
    )
    .unwrap();
    device.stop(pid)?;
    Ok(record)
}

#[derive(Debug)]
struct Finding {
    state: usize,
    assertion: &'static str,
    detail: String,
}

impl std::fmt::Display for Finding {
    fn fmt(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(
            formatter,
            "state {} {} {}",
            self.state, self.assertion, self.detail
        )
    }
}

fn compare(row: &Value, expected: &[Value]) -> Vec<Finding> {
    let mut failures = vec![];
    let rows = row["walk"].as_array().expect("walk records");
    if rows.len() != expected.len() {
        failures.push(Finding {
            state: rows.len(),
            assertion: "state-count",
            detail: format!("{} states instead of {}", rows.len(), expected.len()),
        });
    }
    for (i, (actual, expected)) in rows.iter().zip(expected).enumerate() {
        let mut fail = |assertion, detail| {
            failures.push(Finding {
                state: i,
                assertion,
                detail,
            })
        };
        let labels = actual["labels"].as_array().unwrap();
        let mut texts: Vec<_> = labels
            .iter()
            .filter(|l| {
                ["first", "second", "detail"].contains(&l["text"].as_str().unwrap_or(""))
                    && l["shown"] == true
                    && l["ink"].as_u64().unwrap() > 0
            })
            .map(|l| l["text"].clone())
            .collect();
        texts.sort_by_key(Value::to_string);
        if json!(texts) != expected["texts"] {
            fail(
                "content",
                format!("{texts:?} expected {}", expected["texts"]),
            );
        }
        let selected: Vec<_> = labels
            .iter()
            .filter(|l| l["selected"] == true)
            .map(|l| l["text"].clone())
            .collect();
        if selected != vec![expected["selected"].clone()] {
            fail(
                "selected",
                format!("{selected:?} expected {}", expected["selected"]),
            );
        }
        if let Some(queries) = actual["queries"].as_object() {
            let mut texts: Vec<_> = queries
                .values()
                .flat_map(|v| v.as_array().unwrap().iter().cloned())
                .collect();
            texts.sort_by_key(Value::to_string);
            if json!(texts) != expected["texts"] {
                fail(
                    "observed-texts",
                    format!("{texts:?} expected {}", expected["texts"]),
                );
            }
        }
        for name in expected["texts"].as_array().unwrap() {
            let label = labels
                .iter()
                .find(|l| l["text"] == *name && l["shown"] == true);
            if let Some(label) = label {
                if let (Some(wanted), Some(actual)) =
                    (expected.get("paint"), label.get("presentedRGB"))
                {
                    let (actual, wanted) = (rgb(actual), rgb(wanted));
                    if !paint_capture::near(actual, wanted) {
                        fail("root-paint", format!("{actual:?} expected {wanted:?}"));
                    }
                }
            }
        }
        if actual["refusal"] != "" {
            fail("refusal", actual["refusal"].to_string());
        }
    }
    failures
}
fn presented_count(state: &Value, presses: usize) -> Option<&Value> {
    let label = format!("Count: {presses}");
    state["labels"].as_array().unwrap().iter().find(|value| {
        value["text"] == label && value["shown"] == true && value["ink"].as_u64().unwrap_or(0) > 0
    })
}

#[test]
#[ignore = "compares seven painted tab layouts in both publications and appearances"]
fn painted_tab_roots_match_the_hostless_engine() -> Result<()> {
    prepare_native()?;
    let mut device = Simulator::named(&format!("phase-paint-{}", std::process::id()))?;
    let variants = [
        ("plain", ["transparent"; 2], false, false),
        ("paint", ["#e7f1ff", "#29394d"], false, false),
        ("cover", ["transparent"; 2], true, false),
        ("both", ["#e7f1ff", "#29394d"], true, false),
        ("inner", ["#dbebff", "#372f61"], false, true),
        ("inner-cover", ["#dbebff", "#372f61"], true, true),
        ("golden", ["#ffe0aa", "#4d371a"], false, false),
    ];
    let changed = ["#f2cced", "#31445d"];
    let steps = [
        json!({"press":"first inside"}),
        json!({"press":"first paint"}),
        json!({"press":"first inside"}),
        json!({"press":"Second"}),
    ];
    let mut failures = Vec::new();
    for (name, fill, cover, inner) in variants {
        let paint = format!(
            "background-color=(painted ? \"light-dark({},{})\" : \"light-dark({},{})\") color=\"light-dark(#182533,#f7f4fa)\"",
            changed[0], changed[1], fill[0], fill[1]
        );
        let source = source_with(
            include_str!("navigation/painted_tabs.contract"),
            name,
            &paint,
            cover,
            inner,
        );
        let oracle = oracle(&source, "/", &steps);
        for development in [true, false] {
            let product = build::build_app_from(
                Options {
                    simulator: true,
                    development,
                    reference: false,
                },
                &format!("phase-matrix-{name}"),
                &source,
            )?;
            for (scheme, style) in ["light", "dark"].into_iter().enumerate() {
                set_appearance(&device, style)?;
                let mut expected = oracle.clone();
                for (index, state) in expected.iter_mut().enumerate() {
                    let fill = if index >= 2 {
                        changed[scheme]
                    } else {
                        fill[scheme]
                    };
                    if fill != "transparent" {
                        state["paint"] = json!([1, 3, 5].map(|start| {
                            u8::from_str_radix(&fill[start..start + 2], 16).unwrap()
                        }));
                    }
                }
                let ready = |state: &Value, index, scale, shot: &Screenshot| {
                    paint_capture::root_paint_is_ready(state, &expected[index], scale, shot)
                };
                let row = paint_capture::walk(&mut device, &product, &steps, None, ready)?;
                let states = row["walk"].as_array().unwrap();
                let viewport = &row["sessions"][0]["viewport"];
                for (i, state) in states.iter().enumerate() {
                    let visible = expected[i].get("paint").is_some();
                    let stack = &state["stack"];
                    let expected_parent = if visible { "SceneBox" } else { "SessionView" };
                    let presses = [0, 1, 1, 2, 2][i];
                    let count = presented_count(state, presses);
                    let context = format!("{name} {style} development={development} state {i}");
                    for (name, actual, expected) in [
                        ("parent", &stack["parent"], &json!(expected_parent)),
                        ("frame", &stack["frame"], viewport),
                        ("backing", &stack["backing"], &json!(u64::from(!visible))),
                    ] {
                        if actual != expected {
                            failures.push(format!(
                                "{context} {name}: actual {actual}, expected {expected}"
                            ));
                        }
                    }
                    if let Some(count) = count {
                        let frame = count["frame"].as_array().unwrap();
                        let at = [
                            frame[0].as_f64().unwrap() + 8.,
                            frame[1].as_f64().unwrap() + frame[3].as_f64().unwrap() + 8.,
                        ];
                        let shot =
                            Screenshot::open(Path::new(state["screenshot"].as_str().unwrap()));
                        let scale = row["scale"].as_f64().unwrap();
                        let rgb = shot.pixel((at[0] * scale) as usize, (at[1] * scale) as usize);
                        if !rgb
                            .into_iter()
                            .zip([26, 171, 113])
                            .all(|(a, b)| a.abs_diff(b) <= 20)
                        {
                            failures.push(format!("{context} inside paint: actual {rgb:?}, expected [26, 171, 113] within 20"));
                        }
                    } else {
                        failures.push(format!(
                            "{context} presented count label: actual none, expected Count: {presses}"
                        ));
                    }
                    if development && (1..=3).contains(&i) {
                        let reads = state["work"]["root-ancestors"].as_u64().unwrap_or(0);
                        let moves = state["work"]["navigation-insert"].as_u64().unwrap_or(0);
                        let changes_paint = i == 2;
                        let expected_moves =
                            u64::from(changes_paint && states[0]["stack"]["backing"] == 1);
                        let expected_reads = 4 * u64::from(changes_paint);
                        if (reads, moves) != (expected_reads, expected_moves) {
                            failures.push(format!("{context} ancestry reads/moves {reads}/{moves}, expected {expected_reads}/{expected_moves}"));
                        }
                    }
                }
                let errors = compare(&row, &expected);
                failures.extend(
                    errors
                        .into_iter()
                        .map(|e| format!("{name} {style} development={development}: {e}")),
                );
                if style == "light" && name == "plain" {
                    let delayed =
                        paint_capture::walk(&mut device, &product, &steps[..2], Some(2), ready)?;
                    failures.extend(compare(&delayed, &expected[..3]).into_iter().map(|error| {
                        format!("delayed tab paint development={development}: {error}")
                    }));
                }
                if development && style == "light" && name == "cover" {
                    let hidden_bar = "measure-caltrain-home-hidden-bar";
                    let seed = walk(&mut device, &product, "/", &[], hidden_bar)?;
                    let actual = &seed["walk"][0]["stack"]["frame"];
                    let expected = &seed["sessions"][0]["viewport"];
                    assert!(
                        (0..3).all(|axis| actual[axis] == expected[axis])
                            && actual[3].as_f64().unwrap() < expected[3].as_f64().unwrap(),
                        "hidden bar seed: frame {actual}, expected shorter than {expected}"
                    );
                    eprintln!("hidden bar seed: frame {actual}, expected {expected}");
                }
                if development && style == "light" && (name == "both" || name == "golden") {
                    let (seed, reason) = if name == "golden" {
                        ("root-paint-dropped", "root-paint")
                    } else {
                        ("root-paint-in-front", "presented count label")
                    };
                    let seeded = walk(&mut device, &product, "/", &[], seed)?;
                    assert_eq!(
                        seeded["walk"][0]["stack"]["backing"],
                        states[0]["stack"]["backing"]
                    );
                    let refused = compare(&seeded, &expected[..1]);
                    assert!(
                        if name == "both" {
                            presented_count(&seeded["walk"][0], 0).is_none()
                        } else {
                            refused.iter().any(|f| f.assertion == reason)
                        },
                        "{seed}: expected to refuse {reason}, findings {refused:?}"
                    );
                    eprintln!("{seed}: refused for {reason} with the same transparent backing");
                }
            }
        }
    }
    if let Some(first) = failures.first() {
        for failure in &failures[1..] {
            eprintln!("{failure}");
        }
        panic!(
            "painted_tab_roots_match_the_hostless_engine: {first} ({} mismatches)",
            failures.len()
        );
    }
    device.delete()
}

fn set_appearance(device: &Simulator, style: &str) -> Result<()> {
    exact_apple_tool::sdk_tool(
        "xcrun",
        &exact_apple_tool::strings(&["simctl", "ui", &device.id, "appearance", style]),
    )?;
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Checkpoint {
    flavour: String,
    from: String,
    to: String,
    state: usize,
    assertion: String,
}

fn finish(case: &str, failures: &[Checkpoint]) {
    let mut observed = failures.to_vec();
    observed.sort();
    assert!(observed.is_empty(), "{case}: {observed:#?}");
    eprintln!("{case}: {} mismatches", observed.len());
}

fn retired_outlet_did_show_posts_no_back(
    device: &mut Simulator,
    product: &Product,
    development: bool,
) -> Result<()> {
    let steps = [
        json!({"remember-navigation": "yes"}),
        json!({"open": "/second"}),
        json!({"open": "/detail"}),
        json!({"retired-pop": "yes"}),
    ];
    let check = |row: &Value| {
        row["turns"] == 0
            && row["publications"] == 0
            && row["url"] == "/detail"
            && (!development || row["posts"] == 0)
    };
    let control = walk_capturing(device, product, "/detail", &steps, "", |_| false)?;
    let observed = &control["walk"][3]["retiredPop"];
    assert!(check(observed), "retired outlet posted Back: {observed}");
    eprintln!("retired outlet didShow development={development}: {observed}");
    if development {
        let seeded = walk_capturing(
            device,
            product,
            "/detail",
            &steps,
            "ignores-pop-outlet",
            |_| false,
        )?;
        let observed = &seeded["walk"][3]["retiredPop"];
        assert!(
            !check(observed) && observed["posts"] == 1,
            "outlet identity seed: {observed}"
        );
        eprintln!("ignores-pop-outlet refused: retired outlet posted Back: {observed}");
    }
    Ok(())
}

#[test]
#[ignore = "compares three cold URLs and six live ordered pairs on an owned simulator"]
fn live_and_cold_tab_urls_match_the_hostless_engine() -> Result<()> {
    prepare_native()?;
    let outlets = fixture_attributes(
        include_str!("navigation/tabbed.contract"),
        "column role=\"tabpanel\"",
        "navigationBack=\"back\"",
    )
    .expect("the outlet witness needs one tab panel template");
    let source = source_with(&outlets, "urls", "", false, false);
    let mut device = Simulator::named(&format!("phase-url-{}", std::process::id()))?;
    let result = (|| -> Result<()> {
        let mut failures = vec![];
        for development in [true, false] {
            let product = build::build_app_from(
                Options {
                    simulator: true,
                    development,
                    reference: false,
                },
                "phase-urls",
                &source,
            )?;
            retired_outlet_did_show_posts_no_back(&mut device, &product, development)?;
            for cold in ["/", "/second", "/detail"] {
                let targets = ["/", "/second", "/detail"]
                    .into_iter()
                    .filter(|u| *u != cold);
                for target in std::iter::once(None).chain(targets.map(Some)) {
                    let steps: Vec<_> = target.map(|u| json!({"open":u})).into_iter().collect();
                    let target = target.unwrap_or(cold);
                    let expected = oracle(&source, cold, &steps);
                    let row = walk(&mut device, &product, cold, &steps, "")?;
                    let errors = compare(&row, &expected);
                    eprintln!(
                        "{cold} -> {target} development={development}: {} failures",
                        errors.len()
                    );
                    for error in errors {
                        let flavour = if development {
                            "development"
                        } else {
                            "release"
                        };
                        eprintln!("{flavour} {cold} -> {target}: {error}");
                        failures.push(Checkpoint {
                            flavour: flavour.into(),
                            from: cold.into(),
                            to: target.into(),
                            state: error.state,
                            assertion: error.assertion.into(),
                        });
                    }
                }
            }
        }
        finish("live-url-first", &failures);
        select_tabs_without_native_hints(&mut device)?;
        Ok(())
    })();
    let deleted = device.delete();
    result?;
    deleted
}

fn select_tabs_without_native_hints(device: &mut Simulator) -> Result<()> {
    let source = source_with(
        include_str!("navigation/tab_roots.contract"),
        "tab-roots",
        "",
        false,
        false,
    );
    let steps = [json!({"open":"/second"}), json!({"open":"/"})];
    for development in [true, false] {
        let product = build::build_app_from(
            Options {
                simulator: true,
                development,
                reference: false,
            },
            "phase-tab-roots",
            &source,
        )?;
        let result = walk(device, &product, "/", &steps, "")?;
        let visible: Vec<_> = result["walk"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
                row["labels"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(|label| {
                        let text = label["text"].as_str()?;
                        (label["shown"] == true && ["first", "second"].contains(&text))
                            .then_some(text)
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        assert_eq!(
            visible,
            [vec!["first"], vec!["second"], vec!["first"]],
            "development={development}"
        );
    }
    eprintln!("tab roots without hints: 6/6 presented checkpoints");
    Ok(())
}

fn root_chrome(row: &Value, frame: &Value) -> Result<()> {
    let stack = &row["stack"];
    if stack["barHidden"] != true || &stack["contentFrame"] != frame || !frame.is_array() {
        return Err(format!(
            "root chrome or content frame differs: hidden={}, frame={}, expected {frame}",
            stack["barHidden"], stack["contentFrame"]
        )
        .into());
    }
    Ok(())
}

#[test]
#[ignore = "reads navigation bars and content frames in both simulator publications"]
fn auto_chrome_matches_at_each_tab_root() -> Result<()> {
    let source = source_with(
        include_str!("../../../scene/tests/navigation/auto_tab_roots.contract"),
        "auto-tab-roots",
        "",
        false,
        false,
    );
    prepare_native()?;
    let mut device = Simulator::named(&format!("phase-auto-{}", std::process::id()))?;
    let mut findings = Vec::new();
    for development in [true, false] {
        let product = build::build_app_from(
            Options {
                simulator: true,
                development,
                reference: false,
            },
            "phase-auto-tab-roots",
            &source,
        )?;
        let live = walk_capturing(
            &mut device,
            &product,
            "/",
            &[json!({"open":"/second"})],
            "",
            |_| false,
        )?;
        let cold = walk_capturing(&mut device, &product, "/second", &[], "", |_| false)?;
        let frame = &live["walk"][0]["stack"]["contentFrame"];
        for row in [&live["walk"][0], &live["walk"][1], &cold["walk"][0]] {
            if let Err(why) = root_chrome(row, frame) {
                findings.push(format!("development={development}: {why}"));
            }
        }
        if development {
            let seed = walk_capturing(&mut device, &product, "/", &[], "chrome-bar", |_| false)?;
            let why = root_chrome(&seed["walk"][0], frame).expect_err("chrome-bar seed");
            assert!(why.to_string().contains("root chrome"), "{why}");
            eprintln!("chrome-bar seed refused: {why}");
        }
    }
    assert!(findings.is_empty(), "{}", findings.join("\n"));
    eprintln!("auto chrome: 6/6 presented checkpoints");
    device.delete()
}

fn check_dialog(row: &Value, expected: [bool; 5], dialogs: usize) -> Result<()> {
    let states = row["walk"].as_array().unwrap();
    let actual: Vec<_> = states
        .iter()
        .map(|state| state["modal"].as_bool().expect("UIKit modal observation"))
        .collect();
    if actual != expected {
        return Err(format!("UIKit modal states {actual:?}, expected {expected:?}").into());
    }
    let departed = states[3]["dialogCoverage"].as_array().unwrap();
    if departed.len() != dialogs
        || departed
            .iter()
            .filter(|dialog| dialog["inert"] == true && dialog["controller"] == false)
            .count()
            != 2
    {
        return Err(
            format!("the departed visit's dialog must remain in the scene: {departed:?}").into(),
        );
    }
    Ok(())
}

fn check_dialog_count(state: &Value, [sheet, alert, session]: [u64; 3]) -> Result<()> {
    let label = state["labels"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|label| label["text"].as_str())
        .find(|text| text.starts_with("Closes: "));
    let expected = format!("Closes: {sheet}, {alert}, {session}, cancels: 0");
    if label != Some(expected.as_str()) {
        return Err(format!("dialog events {label:?}, expected {expected}").into());
    }
    Ok(())
}

fn dialog_retirement_work(state: &Value) -> u64 {
    state["work"]["dialog-retirement"].as_u64().unwrap_or(0)
}

#[test]
#[ignore = "reads visit and session sheet presentation during live tab navigation"]
fn visit_dialog_follows_its_tab_and_session_dialog_stays_presented() -> Result<()> {
    prepare_native()?;
    let mut device = Simulator::named(&format!("phase-dialog-{}", std::process::id()))?;
    let mut findings = Vec::new();
    for (development, dialogs) in [(true, 8), (true, 64), (false, 8)] {
        let mut fixture = include_str!("navigation/visit_dialog.contract").to_owned();
        for index in 3..dialogs {
            fixture.push_str(&format!("      dialog id=\"retained-{index}\" width=320 height=280\n        text \"Retained\"\n"));
        }
        let source = source_with(&fixture, "visit-dialog", "", false, false);
        let product = build::build_app_from(
            Options {
                simulator: true,
                development,
                reference: false,
            },
            "phase-visit-dialog",
            &source,
        )?;
        for (control, stays, alert) in [
            ("Open visit sheet", false, false),
            ("Open visit alert", false, true),
            ("Open session sheet", true, false),
        ] {
            let steps = [
                json!({"press":control}),
                json!({"open":"/#invalid", "expect-refusal":"fragment"}),
                json!({"open":"/second"}),
                json!({"open":"/"}),
            ];
            let expected = [false, true, true, stays, stays];
            let actual = walk_capturing(&mut device, &product, "/", &steps, "", |_| false)?;
            assert_eq!(actual["walk"][1]["alert"], alert, "{control}");
            for (index, row) in actual["walk"].as_array().unwrap().iter().enumerate() {
                if let Err(why) = check_dialog_count(row, [0; 3]) {
                    findings.push(format!(
                        "development={development}, {control}, checkpoint {index}: {why}"
                    ));
                }
                let expected_work = if index == 3 { 2 } else { 0 };
                let work = dialog_retirement_work(row);
                if development && work != expected_work {
                    findings.push(format!("{dialogs} dialogs, {control}, checkpoint {index}: {work} retirement checks, expected {expected_work}"));
                }
            }
            if let Err(why) = check_dialog(&actual, expected, dialogs) {
                findings.push(format!("development={development}, {control}: {why}"));
            }
            if development && dialogs == 8 && control == "Open visit sheet" {
                let seed = walk_capturing(
                    &mut device,
                    &product,
                    "/",
                    &steps,
                    "keeps-inactive-dialog",
                    |_| false,
                )?;
                let why =
                    check_dialog(&seed, expected, dialogs).expect_err("keeps-inactive-dialog seed");
                assert!(
                    why.to_string().contains("[false, true, true, true, true]"),
                    "{why}"
                );
                eprintln!("keeps-inactive-dialog refused: {why}");
            }
        }
        if development {
            let seed = walk_capturing(
                &mut device,
                &product,
                "/",
                &[json!({"open":"/second"})],
                "dialog-retirement-extra-work",
                |_| false,
            )?;
            let work = dialog_retirement_work(&seed["walk"][1]);
            assert!(
                work > 2,
                "dialog-retirement-extra-work escaped: {work} checks"
            );
            eprintln!(
                "dialog-retirement-extra-work refused at {dialogs} dialogs: {work} checks exceed 2"
            );
        }
        for (journey, steps) in [
            (
                "unopened",
                vec![json!({"open":"/second"}), json!({"open":"/"})],
            ),
            (
                "removed",
                vec![
                    json!({"press":"Open visit sheet"}),
                    json!({"open":"/second/detail"}),
                    json!({"open":"/"}),
                ],
            ),
        ] {
            let actual = walk_capturing(&mut device, &product, "/", &steps, "", |_| false)?;
            if journey == "removed" {
                assert_eq!(
                    actual["walk"][1]["modal"], true,
                    "sheet was open before removal"
                );
                assert_eq!(
                    actual["walk"][2]["dialogCoverage"].as_array().map(Vec::len),
                    Some(dialogs - 1)
                );
            }
            let last = &actual["walk"][steps.len()];
            if let Err(why) = check_dialog_count(last, [0; 3]) {
                findings.push(format!("development={development}, {journey}: {why}"));
            }
            assert_eq!(last["modal"], false, "{journey}");
        }
        let cold = walk_capturing(&mut device, &product, "/second/detail", &[], "", |_| false)?;
        assert_eq!(cold["walk"][0]["modal"], false);
        check_dialog_count(&cold["walk"][0], [0; 3])?;
        for url in ["/", "/second"] {
            let cold = walk_capturing(&mut device, &product, url, &[], "", |_| false)?;
            assert_eq!(cold["walk"][0]["modal"], false, "{url}");
            check_dialog_count(&cold["walk"][0], [0; 3])?;
        }
        let first = &cold["walk"][0];
        let shown: Vec<_> = first["labels"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|row| {
                let text = row["text"].as_str()?;
                (row["shown"] == true && ["first", "second", "secondDetail"].contains(&text))
                    .then_some(text)
            })
            .collect();
        assert_eq!(shown, ["secondDetail"], "development={development}");
        assert_eq!(
            first["stack"]["entryBackings"].as_array().map(Vec::len),
            Some(2)
        );
    }
    assert!(findings.is_empty(), "{}", findings.join("\n"));
    eprintln!("visit and session dialogs: 75/75 presented checkpoints in development and release");
    device.delete()
}

fn check_sibling_hits(walk: &Value) -> Result<()> {
    let states = walk["walk"].as_array().unwrap();
    let hits: Vec<_> = states
        .iter()
        .map(|state| state["hits"]["Route"].as_str())
        .collect();
    let expected = [Some("Route"), Some("Route"), Some("Sibling"), Some("Route")];
    if hits != expected {
        return Err(format!("outlet sibling hit order {hits:?}, expected {expected:?}").into());
    }
    assert!(
        states[0]["stack"]["navigationFrame"].is_array(),
        "navigation view is absent"
    );
    for state in &states[1..] {
        assert_eq!(
            state["stack"]["navigationFrame"],
            states[0]["stack"]["navigationFrame"]
        );
        assert_eq!(state["work"]["navigation-insert"].as_u64().unwrap_or(0), 0);
        assert_eq!(state["work"]["navigation-remove"].as_u64().unwrap_or(0), 0);
    }
    Ok(())
}

#[test]
#[ignore = "checks hit order around a stationary navigation view on UIKit"]
fn two_sibling_reorders_preserve_a_stationary_navigation_view() -> Result<()> {
    prepare_native()?;
    let source = source_with(
        include_str!("navigation/stationary_siblings.contract"),
        "stationary-siblings",
        "",
        false,
        false,
    );
    let mut device = Simulator::named(&format!("phase-siblings-{}", std::process::id()))?;
    let steps = [
        json!({"press":"Move"}),
        json!({"press":"Move"}),
        json!({"press":"Move"}),
    ];
    let mut findings = Vec::new();
    for development in [true, false] {
        let product = build::build_app_from(
            Options {
                simulator: true,
                development,
                reference: false,
            },
            "phase-stationary-siblings",
            &source,
        )?;
        let row = walk_capturing(&mut device, &product, "/", &steps, "", |_| false)?;
        if let Err(why) = check_sibling_hits(&row) {
            findings.push(format!("development={development}: {why}"));
        }
        if development {
            let seed = walk_capturing(
                &mut device,
                &product,
                "/",
                &steps,
                "skips-sibling-outlet-order",
                |_| false,
            )?;
            let why = check_sibling_hits(&seed).expect_err("stationary outlet seed");
            assert!(
                why.to_string().contains("outlet sibling hit order"),
                "{why}"
            );
            eprintln!("skips-sibling-outlet-order refused: {why}");
        }
    }
    assert!(findings.is_empty(), "{}", findings.join("\n"));
    eprintln!("stationary siblings: 8/8 presented checkpoints");
    device.delete()
}

#[test]
#[ignore = "compiles development and release route-free viewport products with the iOS SDK"]
fn route_free_viewport_products_compile() -> Result<()> {
    prepare_native()?;
    let source = source_with(
        include_str!("navigation/route_free_viewport.contract"),
        "route-free-viewport",
        "",
        false,
        false,
    );
    for development in [true, false] {
        let product = build::build_app_from(
            Options {
                simulator: true,
                development,
                reference: false,
            },
            "phase-route-free-viewport",
            &source,
        )?;
        assert!(product.executable.is_file());
    }
    eprintln!("route-free viewport: 2/2 products compile");
    Ok(())
}

fn law_source(tabs: usize, screens: usize) -> PathBuf {
    let dir = root().join(format!("target/navigation-phase/law-{tabs}-{screens}"));
    fs::create_dir_all(&dir).unwrap();
    let mut text = String::from("routes nav\n");
    for tab in 0..tabs {
        text += &format!(
            "  tab t{tab} \"{}\"\n",
            if tab == 0 {
                "/".to_string()
            } else {
                format!("/t{tab}")
            }
        );
        for screen in 1..screens {
            text += &format!(
                "{}d{tab}_{screen} \"/t{tab}/d{screen}\"\n",
                "  ".repeat(screen + 1)
            );
        }
    }
    let fixture = include_str!("navigation/tabbed.contract");
    let component = fixture.split_once("component App").unwrap().1;
    text += &format!("component App{component}");
    for (from, to) in [
        ("panel-first", "panel-t0"),
        ("panel-second", "panel-t1"),
        ("nav.tab == \"first\"", "nav.tab == \"t0\""),
        ("nav.tab == \"second\"", "nav.tab == \"t1\""),
        ("pick(\"first\")", "pick(\"t0\")"),
        ("pick(\"second\")", "pick(\"t1\")"),
    ] {
        assert_eq!(text.matches(from).count(), 1, "tab fixture anchor {from}");
        text = text.replacen(from, to, 1);
    }
    fs::write(dir.join("app.contract"), text).unwrap();
    fs::copy(root().join("apps/hello/app.json"), dir.join("app.json")).unwrap();
    dir.join("app.contract")
}
fn counts(row: &Value) -> [u64; 4] {
    let work = |name| row["work"][name].as_u64().unwrap_or(0);
    [
        work("parented") + work("navigation-insert") + work("navigation-stack") + work("ordered"),
        work("removed") + work("navigation-remove"),
        work("visibility"),
        work("created") + work("framed") + work("gates") + work("updated") + work("chrome"),
    ]
}

fn work_misses(counts: [u64; 4], depth: usize) -> Vec<&'static str> {
    let s = depth as u64;
    [
        "parenting-bound",
        "retirement-bound",
        "visibility-bound",
        "update-bound",
    ]
    .into_iter()
    .zip(
        counts
            .into_iter()
            .zip([16 * s + 16, 2 * s, 8 * s + 4, 6 * s + 8]),
    )
    .filter_map(|(name, (count, limit))| (count > limit).then_some(name))
    .collect()
}

#[test]
#[ignore = "counts UIKit work across retained tab sizes and compares development and release screens"]
fn tab_selection_touches_only_the_departed_and_entered_tabs() -> Result<()> {
    prepare_native()?;
    let mut device = Simulator::named(&format!("phase-law-{}", std::process::id()))?;
    let mut failures = Vec::new();
    let mut readings = Vec::new();
    let mut two_tabs = std::collections::BTreeMap::new();
    let mut accepted = 0;
    for (tabs, depth) in [(2, 1), (8, 1), (2, 8), (8, 8)] {
        let source = law_source(tabs, depth);
        let url = |tab| {
            if tab == 0 {
                "/".into()
            } else {
                format!("/t{tab}")
            }
        };
        let top = |tab| {
            if depth == 1 {
                url(tab)
            } else {
                format!("/t{tab}/d{}", depth - 1)
            }
        };
        let mut steps = Vec::new();
        let mut ready = Vec::new();
        for tab in 0..tabs {
            if tab != 0 {
                steps.push(json!({"open":url(tab)}));
            }
            for screen in 1..depth {
                steps.push(json!({"open":format!("/t{tab}/d{screen}")}));
            }
            ready.push(steps.len());
        }
        steps.extend([json!({"press":"First"}), json!({"press":"Second"})]);
        for development in [true, false] {
            let product = build::build_app_from(
                Options {
                    simulator: true,
                    development,
                    reference: false,
                },
                "phase-law",
                &source,
            )?;
            let flavour = if development {
                "development"
            } else {
                "release"
            };
            let seeds = if development {
                &["", "tab-visits-all"][..]
            } else {
                &[""]
            };
            for seed in seeds {
                let row = walk_capturing(&mut device, &product, "/", &steps, seed, |state| {
                    state >= steps.len() - 1
                })?;
                let states = row["walk"].as_array().unwrap();
                assert_eq!(
                    states.len(),
                    steps.len() + 1,
                    "every generated input was accepted"
                );
                accepted += steps.len();
                for &state in &ready {
                    assert_eq!(
                        states[state]["stack"]["entryBackings"]
                            .as_array()
                            .map(Vec::len),
                        Some(depth),
                        "{flavour} T={tabs} S={depth}: warm state {state}"
                    );
                }
                let last = steps.len();
                for (state, from, to, button) in
                    [(last - 1, tabs - 1, 0, "First"), (last, 0, 1, "Second")]
                {
                    let checkpoint = |assertion: &str| Checkpoint {
                        flavour: flavour.into(),
                        from: top(from),
                        to: top(to),
                        state,
                        assertion: assertion.into(),
                    };
                    let label = if depth == 1 {
                        format!("t{to}")
                    } else {
                        format!("d{to}_{}", depth - 1)
                    };
                    let labels = states[state]["labels"].as_array().unwrap();
                    let shown: Vec<_> = labels
                        .iter()
                        .filter_map(|v| {
                            let text = v["text"].as_str()?;
                            (matches!(text.as_bytes(), [b't' | b'd', b'0'..=b'9', ..])
                                && v["shown"] == true
                                && v["ink"].as_u64().unwrap_or(0) > 0)
                                .then_some(text)
                        })
                        .collect();
                    if shown != [label.as_str()] {
                        failures.push(checkpoint("presented-screen"));
                    }
                    if !labels
                        .iter()
                        .any(|v| v["text"] == button && v["selected"] == true)
                    {
                        failures.push(checkpoint("selected-tab"));
                    }
                    if !development {
                        continue;
                    }
                    let measured = counts(&states[state]);
                    let misses = work_misses(measured, depth);
                    let ms = &states[state]["milliseconds"];
                    readings.push(json!({"tabs":tabs,"depth":depth,"state":state,"seed":seed,"counts":measured,"ms":ms,"misses":misses}));
                    eprintln!("law T={tabs} S={depth}, {from}->{to}, seed={seed:?}: {measured:?}, {ms} ms; {misses:?}");
                    if seed.is_empty() {
                        failures.extend(misses.into_iter().map(checkpoint));
                        if state == last && tabs == 2 {
                            two_tabs.insert(depth, measured);
                        }
                        if state == last && tabs == 8 && measured != two_tabs[&depth] {
                            failures.push(checkpoint("retained-tab-work"));
                        }
                    } else {
                        assert!(
                            misses.contains(&"update-bound"),
                            "all-tabs update seed escaped T={tabs} S={depth}: {measured:?}"
                        );
                    }
                }
            }
        }
    }
    assert_eq!(accepted, 282);
    eprintln!("tab-selection-law: {accepted} accepted inputs");
    fs::write(
        root().join("target/navigation-phase/law.json"),
        serde_json::to_vec_pretty(&readings).unwrap(),
    )
    .unwrap();
    let deleted = device.delete();
    finish("tab-selection-law", &failures);
    deleted
}
#[test]
fn fixture_oracle_accepts_every_declared_navigation_state() {
    let source = source("oracle", "", false, false);
    for (url, text, tab) in [
        ("/", "first", "First"),
        ("/second", "second", "Second"),
        ("/detail", "detail", "First"),
    ] {
        assert_eq!(
            oracle(&source, url, &[]),
            vec![json!({"texts":[text],"selected":tab})]
        );
    }
}
#[test]
fn cost_fixtures_accept_every_generated_route() {
    let mut accepted = 0;
    for (tabs, screens) in [(2, 1), (8, 1), (2, 8), (8, 8)] {
        let source = law_source(tabs, screens);
        for tab in 0..tabs {
            let url = if screens == 1 {
                if tab == 0 {
                    "/".to_string()
                } else {
                    format!("/t{tab}")
                }
            } else {
                format!("/t{tab}/d{}", screens - 1)
            };
            let expected = if screens == 1 {
                format!("t{tab}")
            } else {
                format!("d{tab}_{}", screens - 1)
            };
            let rows = oracle(&source, &url, &[]);
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0]["texts"], json!([expected]), "{url}");
            accepted += 1;
        }
    }
    assert_eq!(accepted, 20);
}

#[test]
#[ignore = "presents nested dialogs and fills the queue from a secure field on UIKit"]
fn nested_dialog_retirements_deliver_each_close_once() -> Result<()> {
    prepare_native()?;
    let source = source_with(
        include_str!("navigation/visit_dialog.contract"),
        "nested-retirement",
        "",
        false,
        false,
    );
    let mut device = Simulator::named(&format!("nested-retirement-{}", std::process::id()))?;
    let result = (|| -> Result<()> {
        let mut findings = Vec::new();
        for development in [true, false] {
            let product = build::build_app_from(
                Options {
                    simulator: true,
                    development,
                    reference: false,
                },
                "phase-nested-retirement",
                &source,
            )?;
            for (steps, closes, depth) in [
                (
                    vec![
                        json!({"press":"Open visit sheet"}),
                        json!({"show-dialog":"Visit alert"}),
                        json!({"open":"/second"}),
                        json!({"open":"/"}),
                    ],
                    [0; 3],
                    2,
                ),
                (
                    vec![
                        json!({"press":"Open visit sheet"}),
                        json!({"retire":"/second"}),
                        json!({"open":"/"}),
                    ],
                    [0; 3],
                    1,
                ),
            ] {
                let record = walk_capturing(&mut device, &product, "/", &steps, "", |_| false)?;
                assert_eq!(record["walk"][depth]["modalDepth"], depth);
                assert_eq!(record["walk"][depth + 1]["modalDepth"], 0);
                if depth == 1 {
                    let prior = &record["walk"][1];
                    assert!(prior["retirementRefusal"].is_null(), "{prior}");
                    assert_eq!(prior["fullAtRetirement"], true, "{prior}");
                }
                for index in depth + 1..=steps.len() {
                    if let Err(error) = check_dialog_count(&record["walk"][index], closes) {
                        findings.push(format!("development={development} depth={depth}: {error}"));
                    }
                }
            }
            let steps = [
                json!({"press":"Open visit sheet"}),
                json!({"edit":"Draft"}),
                json!({"reopen-sheet":"Draft"}),
            ];
            let check_reopen = |record: &Value| -> Result<()> {
                let prior = &record["walk"][2];
                let final_state = &record["walk"][3];
                assert_eq!(prior["edit"]["text"], "Draft", "{record}");
                if !prior["retirementRefusal"].is_null() {
                    return Err(format!("retirement showed {}", prior["retirementRefusal"]).into());
                }
                assert_eq!(prior["fullAtRetirement"], true, "{prior}");
                assert_eq!(prior["sameSheet"], true, "{record}");
                assert_eq!(prior["fullAtReopen"], true, "{record}");
                assert_eq!(prior["reopened"], true, "{record}");
                check_dialog_count(final_state, [0; 3])?;
                assert_eq!(final_state["modalDepth"], 1, "{record}");
                assert_eq!(final_state["edit"]["text"], "Draft", "{record}");
                Ok(())
            };
            let reopened = walk_capturing(&mut device, &product, "/", &steps, "", |_| false)?;
            check_reopen(&reopened)?;
            eprintln!("development={development}: full-queue retirement posted no close or label and the reopened sheet kept Draft");
            if development {
                let old = walk_capturing(
                    &mut device,
                    &product,
                    "/",
                    &steps,
                    "dialog-retries-refused-retirement",
                    |_| false,
                )?;
                let error =
                    check_reopen(&old).expect_err("an old deferred close reached the new sheet");
                assert!(error.to_string().contains("Closes: 1, 0, 0"), "{error}");
                assert_eq!(old["walk"][3]["edit"]["text"], "", "{old}");
                eprintln!("dialog-retries-refused-retirement refused: {error}");
                let old = walk_capturing(
                    &mut device,
                    &product,
                    "/",
                    &steps,
                    "dialog-labels-retirement-refusal",
                    |_| false,
                )?;
                let error = check_reopen(&old).expect_err("a retirement refusal showed a label");
                assert!(
                    error.to_string().contains("retirement showed")
                        && error.to_string().contains("QueueFull"),
                    "{error}"
                );
                eprintln!("dialog-labels-retirement-refusal refused: {error}");
            }
            let disposed = walk_capturing(
                &mut device,
                &product,
                "/",
                &[
                    json!({"press":"Open visit sheet"}),
                    json!({"dispose-secure-field":"yes"}),
                ],
                "",
                |_| false,
            )?;
            assert_eq!(disposed["walk"][1]["disposedField"], true);
        }
        assert!(findings.is_empty(), "{}", findings.join("\n"));
        Ok(())
    })();
    let deleted = device.delete();
    result?;
    deleted
}

#[test]
#[ignore = "closes a presented UIKit controller while its node has a different projected generation"]
fn dialog_close_delivers_to_the_presented_generation() -> Result<()> {
    prepare_native()?;
    let source = source_with(
        include_str!("navigation/visit_dialog.contract"),
        "dialog-generation",
        "",
        false,
        false,
    );
    let mut revision = serde_json::to_value(exact_scene::Revision::default()).unwrap();
    let schema: Value =
        serde_json::from_str(include_str!("../../../scene/tables/scene.json")).unwrap();
    let plan = contract::compile_path(&source).unwrap();
    let images = exact_apple_tool::selection::native(&plan, "Image");
    for table in schema["tables"].as_array().unwrap() {
        if table["feature"] == "native" || images && table["feature"] == "images" {
            let rows = table["rows"].as_str().unwrap();
            revision[rows] = json!([]);
        }
    }
    let mut device = Simulator::named(&format!("dialog-generation-{}", std::process::id()))?;
    let result = (|| -> Result<()> {
        for development in [true, false] {
            let product = build::build_app_from(
                Options {
                    simulator: true,
                    development,
                    reference: false,
                },
                "phase-dialog-generation",
                &source,
            )?;
            let steps = [
                json!({"press":"Open visit sheet"}),
                json!({"replace-dialog-generation":revision.to_string()}),
            ];
            if development {
                let seeded = walk_capturing(
                    &mut device,
                    &product,
                    "/",
                    &steps,
                    "dialog-reuses-current-generation",
                    |_| false,
                )?;
                let error = check_dialog_count(&seeded["walk"][2], [1, 0, 0])
                    .expect_err("the replacement generation must refuse the old close");
                assert!(error.to_string().contains("Closes: 0, 0, 0"), "{error}");
                eprintln!("dialog-reuses-current-generation refused: {error}");
            }
            let record = walk_capturing(&mut device, &product, "/", &steps, "", |_| false)?;
            assert_eq!(record["walk"][1]["modalDepth"], 1);
            assert_eq!(record["walk"][2]["modalDepth"], 0);
            check_dialog_count(&record["walk"][2], [1, 0, 0])?;
        }
        Ok(())
    })();
    let deleted = device.delete();
    result?;
    deleted
}

#[path = "../../../session/ios/tests/support/shard_list.rs"]
mod shard_list;

#[test]
fn ignored_painted_navigation_shards_cover_the_harness() {
    let command = "cargo test -p exact-apple-tool --test navigation_phase";
    let covered_elsewhere = [
        "field_turn::field_echoes_keep_native_input_and_bound_state",
        "field_turn::field_lifetime::a_change_only_field_keeps_its_return_value_as_the_next_baseline",
        "field_turn::field_lifetime::committing_a_superseded_marked_draft_keeps_the_assignment",
        "field_turn::field_lifetime::controlled_field_answer_identity",
        "field_turn::field_lifetime::marked_field_edits_retire_when_their_posts_drain",
        "field_turn::field_lifetime::postponed_assignment_follows_the_buffered_candidate",
        "field_turn::field_lifetime::return_between_unmark_and_settlement_delivers_once",
        "field_turn::native_keyboard_bursts_keep_the_full_text",
        "field_turn::native_keyboard_return_reaches_the_authored_submit",
        "field_turn::return_follows_buffered_text_and_preserves_platform_defaults",
        "viewport_work::viewport_cover_reads_follow_placed_outlets",
    ];
    shard_list::assert_ignored_shards(&root(), command, &covered_elsewhere);
}
