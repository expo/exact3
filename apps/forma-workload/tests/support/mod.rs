use exact_core_engine::{CoreEngine, DevStyleSnapshot, HostInputs};
use exact_core_plan::StyleColumn;
use exact_data_seam::{DataError, DataSource, Value};
use exact_engine_api::{
    Calls, Engine, Event, Measurement, Metrics, StyledPlatform, Verdict, Viewport,
};
use exact_engine_carrier::Adapter;
use exact_plan::Plan;
use exact_scene::Acknowledgement;
use exact_schema::PropId;
use std::path::PathBuf;

pub fn apps() -> PathBuf {
    std::env::var_os("FIXTURE_ROOT")
        .map(|root| PathBuf::from(root).join("apps"))
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(".."))
}

pub fn read(app: &str, file: &str) -> String {
    std::fs::read_to_string(apps().join(app).join(file)).unwrap()
}

pub fn manifest(app: &str, file: &str) -> toml::Value {
    toml::from_str(&read(app, file)).unwrap()
}

// These probes omit only separately recorded compiler gaps. They do not
// qualify the original sources or exercise browser presentation and caching.
#[allow(dead_code)]
pub fn web_plan() -> Plan {
    let source = read("web-fixture", "app.contract")
        .replace("use FixtureArticle from \"./article.contract\"", "")
        .replace(" fetchpriority=\"high\"", "");
    let article = read("web-fixture", "article.contract").replace(" loading=\"lazy\"", "");
    let (plan, warnings) = contract::compile_warned(&format!("{source}\n{article}"));
    assert!(warnings.is_empty(), "{warnings:?}");
    plan.unwrap_or_else(|error| panic!("{error}"))
}

/// The plan of a route that names its own entry (`entry_source` in the bar), compiled from
/// that entry with its imports.
#[allow(dead_code)]
pub fn entry_plan(entry: &str) -> Plan {
    let path = apps().join("web-fixture").join(entry);
    contract::compile_path(&path).unwrap_or_else(|e| panic!("{e}"))
}

/// The starter's source without the design's control rows it needs a design for.
#[allow(dead_code)]
pub fn starter_source() -> String {
    read("forma-starter", "app.contract")
        .replace(" aria-label=\"Add an action\"", "")
        .replace(
            " color=\"control.accent\" border-radius=\"control.radius\"",
            "",
        )
}

/// The starter as the accessibility brief leaves it: its icon action has no name before
/// that brief, and a control with no name does not compile (LLP 1172.024 V11).
#[allow(dead_code)]
pub fn starter_plan() -> Plan {
    let source = starter_source().replace(
        "testId=\"starter-icon\"",
        "testId=\"starter-icon\" aria-label=\"Add an action\"",
    );
    contract::compile(&source).unwrap_or_else(|error| panic!("{error}"))
}

pub struct Answers;
impl DataSource for Answers {
    fn query(&mut self, source: &str, _: &[Value]) -> Result<Value, DataError> {
        Ok(match source {
            "arrangementSupport" => Value::record(vec![Value::Bool(false)]),
            "items" => Value::list(vec![Value::record(vec![
                Value::Number(1.0),
                Value::str("Sample item"),
                Value::str("Sample summary"),
                Value::list(vec![Value::str("Sample body")]),
            ])]),
            "imageRows" | "feed" | "keyboardRows" => Value::list(vec![]),
            "document" => Value::record(vec![Value::list(vec![])]),
            other => return Err(DataError::UnknownSource(other.into())),
        })
    }
}

struct Mono;
impl StyledPlatform for Mono {
    fn measure(&self, r: &Measurement<'_>) -> Metrics {
        let text: String = r.runs.iter().map(|run| run.text.as_ref()).collect();
        let size = r.runs.first().map_or(16.0, |run| run.style.font_size);
        let width = match r.width {
            exact_scene::text::AxisOffer::Definite(w) => w,
            exact_scene::text::AxisOffer::MinContent => 0.0,
            exact_scene::text::AxisOffer::MaxContent => f32::INFINITY,
        };
        let advance = size * 0.5;
        let per_line = ((width / advance).floor() as usize).max(1);
        let (mut widest, mut lines) = (0usize, 0usize);
        for line in text.split('\n') {
            let chars = line.chars().count();
            widest = widest.max(chars.min(per_line));
            lines += chars.max(1).div_ceil(per_line);
        }
        Metrics::new(
            (advance * widest as f32).min(width),
            size * 1.25 * lines as f32,
            size * 0.75,
        )
    }
}

pub fn drain_calls(engine: &mut CoreEngine) {
    let mut adapter = Adapter(Answers);
    loop {
        let calls = engine.take_calls();
        if calls.is_empty() {
            break;
        }
        for call in calls {
            let reply = adapter.answer(&call.source, &call.args);
            let verdict = engine.deliver(&call.capability, reply);
            assert!(
                matches!(verdict, Verdict::Accepted | Verdict::Cancelled),
                "unexpected deliver verdict: {verdict:?}"
            );
        }
        let _ = engine.run();
    }
}

pub fn present(engine: &mut CoreEngine) {
    if let Some(rev) = engine.take_revision().unwrap() {
        let _ = engine.acknowledge(Acknowledgement {
            session: rev.header.session,
            generation: rev.header.generation,
            revision: rev.header.revision,
        });
    }
}

pub fn boot(plan: Plan, url: &str) -> CoreEngine {
    // Encoding and decoding holds the check to the plan the executor receives.
    let plan = Plan::decode(&plan.encode()).unwrap();
    let plan = contract::bake(plan, Answers).unwrap();
    let mut engine = CoreEngine::new(
        plan,
        1,
        HostInputs {
            viewport: Viewport {
                width: 1000.0,
                height: 800.0,
                font: 16.0,
            },
            platform: Box::new(Mono),
            column: StyleColumn::Web,
        },
    )
    .unwrap();
    engine.open(url).unwrap();
    drain_calls(&mut engine);
    present(&mut engine);
    engine
}

pub fn snap(engine: &CoreEngine) -> DevStyleSnapshot {
    engine.style_snapshot().unwrap()
}

#[allow(dead_code)]
pub fn press(engine: &mut CoreEngine, target: &str) {
    let node = snap(engine)
        .find_by_test_id(target)
        .unwrap_or_else(|| panic!("target {target} not found"));
    assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    drain_calls(engine);
    present(engine);
}

#[allow(dead_code)]
pub fn type_text(engine: &mut CoreEngine, target: &str, value: &str) {
    let node = snap(engine)
        .find_by_test_id(target)
        .unwrap_or_else(|| panic!("target {target} not found"));
    assert_eq!(
        engine.post(Event::Text {
            node,
            text: value.into(),
        }),
        Verdict::Queued
    );
    assert_eq!(engine.run(), Verdict::Accepted);
    drain_calls(engine);
    present(engine);
}

#[allow(dead_code)]
pub fn advance(engine: &mut CoreEngine, by_ms: f64) {
    assert_eq!(
        engine.post(Event::Clock { by_ms: Some(by_ms) }),
        Verdict::Queued
    );
    assert_eq!(engine.run(), Verdict::Accepted);
    drain_calls(engine);
    present(engine);
}

pub fn view(s: &DevStyleSnapshot, target: &str) -> u32 {
    let keys = s.kernel().find_by_test_id(target);
    assert_eq!(keys.len(), 1, "target {target}: {} matches", keys.len());
    s.kernel().node_by_key(keys[0]).unwrap().id
}

pub fn text(s: &DevStyleSnapshot, target: &str) -> String {
    s.kernel()
        .node(view(s, target))
        .unwrap()
        .props
        .str(PropId::Text)
        .unwrap()
        .into()
}
