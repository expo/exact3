//! Shared hostless oracle and fixture helpers for `navigation_phase.rs`.
use exact_apple_tool::{build, root, Result};
use exact_core_engine::CoreEngine;
use exact_engine_api::*;
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub(crate) fn prepare_native() -> Result<()> {
    build::prebuild(true)
}

pub(crate) struct Measure;

impl Platform for Measure {
    fn measure(&self, text: &str, size: f32, width: f32) -> Metrics {
        Metrics {
            width: (text.len() as f32 * size).min(width),
            height: size,
            baseline: size,
        }
    }
}

pub(crate) fn source(name: &str, paint: &str, cover: bool, inner: bool) -> PathBuf {
    source_with(include_str!("tabbed.contract"), name, paint, cover, inner)
}

pub(crate) fn fixture_attributes(source: &str, anchor: &str, attributes: &str) -> Option<String> {
    (source.matches(anchor).count() == 1)
        .then(|| source.replacen(anchor, &format!("{anchor} {attributes}"), 1))
}

pub(crate) fn source_with(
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
    fs::copy(root().join("apps/hello/app.json"), dir.join("app.json")).unwrap();
    dir.join("app.contract")
}

pub(crate) fn oracle(source: &Path, cold: &str, steps: &[Value]) -> Vec<Value> {
    // A nonpainting probe reads the router value through the engine, including its selected tab.
    let probe = fs::read_to_string(source).unwrap()
        + "      text top(nav).name testId=\"oracle-top\" display=\"none\"\n      text nav.tab testId=\"oracle-tab\" display=\"none\"\n";
    let plan = contract::compile_path_source(source, &probe)
        .unwrap()
        .encode();
    let mut engine = CoreEngine::from_plan_plain(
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
