use super::paint_capture::read_presented_pixels;
use exact_apple_tool::{
    build::{self, Product},
    root,
    simulator::Simulator,
    Result,
};
use exact_engine_api::*;
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub(super) fn prepare_native() -> Result<()> {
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

pub(super) fn source(name: &str, paint: &str, cover: bool, inner: bool) -> PathBuf {
    source_with(include_str!("tabbed.contract"), name, paint, cover, inner)
}

pub(super) fn fixture_attributes(source: &str, anchor: &str, attributes: &str) -> Option<String> {
    (source.matches(anchor).count() == 1)
        .then(|| source.replacen(anchor, &format!("{anchor} {attributes}"), 1))
}

pub(super) fn source_with(
    template: &str,
    name: &str,
    paint: &str,
    cover: bool,
    inner: bool,
) -> PathBuf {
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
    fs::write(
        dir.join("app.json"),
        fs::read_to_string(root().join("apps/hello/app.json"))
            .unwrap()
            .replace("  \"contractEdition\": \"slate-1\",\n", ""),
    )
    .unwrap();
    dir.join("app.contract")
}

pub(super) fn oracle(source: &Path, cold: &str, steps: &[Value]) -> Vec<Value> {
    // A nonpainting probe reads the router value through the engine, including its selected tab.
    let probe = fs::read_to_string(source).unwrap()
        + "      text top(nav).name testId=\"oracle-top\" display=\"none\"\n      text nav.tab testId=\"oracle-tab\" display=\"none\"\n";
    let plan = contract::compile_path_source(source, &probe)
        .unwrap()
        .encode();
    let mut engine = exact_apple_session::core_engine(
        &plan,
        1,
        Box::new(Measure),
        Viewport {
            width: 390.,
            height: 844.,
            font: 17.,
        },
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

pub(super) fn walk(
    device: &mut Simulator,
    product: &Product,
    cold: &str,
    steps: &[Value],
    seed: &str,
) -> Result<Value> {
    walk_capturing(device, product, cold, steps, seed, |_| true)
}

pub(super) fn walk_capturing(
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

pub(super) fn walk_with_capture(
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
