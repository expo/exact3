use exact_engine_api::host_seams::web_runtime::{WebDom, WebRunner};
use exact_engine_api::host_seams::{DataError, DataSource, Value, Viewport};
use exact_plan::Plan;
use exact_scene_schema::PropId;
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

pub fn boot(plan: Plan, url: &str) -> WebRunner<Answers> {
    // Encoding and decoding holds the check to the plan the executor receives.
    let plan = Plan::decode(&plan.encode()).unwrap();
    let plan = contract::bake(plan, Answers).unwrap();
    WebRunner::boot(
        plan,
        Answers,
        WebDom::with_monospace(),
        Viewport::sized(1000.0, 800.0),
        url,
    )
    .unwrap()
}

pub fn view(r: &WebRunner<Answers>, target: &str) -> u32 {
    let keys = r.kernel().find_by_test_id(target);
    assert_eq!(keys.len(), 1, "target {target}: {} matches", keys.len());
    r.kernel().node_by_key(keys[0]).unwrap().id
}

pub fn text(r: &WebRunner<Answers>, target: &str) -> String {
    r.kernel()
        .node(view(r, target))
        .unwrap()
        .props
        .str(PropId::Text)
        .unwrap()
        .into()
}
