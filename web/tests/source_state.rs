const _: &str = include_str!("../ratchets/src3_items.toml");
const _: &str = include_str!("../ratchets/src3_members.toml");
const _: &str = include_str!("../ratchets/src3_constructors.toml");
use exact_core_engine::{CoreEngine, HostInputs};
use exact_engine_api::*;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::{collections::BTreeMap, io::Write};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .find(|p| p.join("apps/hello/app.json").is_file())
        .unwrap()
        .into()
}

fn publication(name: &str) -> (tempfile::TempDir, exact_op::Envelope) {
    publication_source(
        name,
        &std::fs::read_to_string(root().join(format!("apps/web-fixture/src3-{name}/app.contract")))
            .unwrap(),
        false,
    )
}
fn publication_source(
    name: &str,
    source: &str,
    development: bool,
) -> (tempfile::TempDir, exact_op::Envelope) {
    let temp = tempfile::tempdir().unwrap();
    std::fs::write(temp.path().join("app.contract"), source).unwrap();
    std::fs::copy(
        root().join(format!("apps/web-fixture/src3-{name}/app.json")),
        temp.path().join("app.json"),
    )
    .unwrap();
    let result = exact_static_web::build(&exact_static_web::Build {
        app: temp.path().into(),
        out: temp.path().join("site"),
        development,
        fragment: None,
    });
    (temp, result)
}

struct Mono;
impl StyledPlatform for Mono {
    fn measure(&self, r: &Measurement<'_>) -> Metrics {
        let len: usize = r.runs.iter().map(|run| run.text.len()).sum();
        let size = r.runs[0].style.font_size;
        Metrics {
            width: len as f32 * size / 2.,
            height: size,
            baseline: size * 0.8,
        }
    }
}
fn boot(source: &str) -> CoreEngine {
    let mut engine = CoreEngine::new(
        contract::compile(source).unwrap(),
        1,
        HostInputs {
            viewport: Viewport {
                width: 390.,
                height: 844.,
                font: 17.,
            },
            platform: Box::new(Mono),
            column: exact_kernel::style::metrics::column(),
        },
    )
    .unwrap();
    engine.open("/").unwrap();
    engine
}
fn texts(engine: &mut CoreEngine, ids: &[&str]) -> Value {
    json!(ids
        .iter()
        .map(|id| {
            let text = match engine
                .sync(Question::Find {
                    test_id: (*id).into(),
                })
                .unwrap()
            {
                Answered::Node(Some(node)) => match engine.sync(Question::Text { node }).unwrap() {
                    Answered::Texts(t) => t.join(""),
                    _ => panic!("text"),
                },
                _ => "missing".into(),
            };
            ((*id).to_owned(), text)
        })
        .collect::<BTreeMap<_, _>>())
}
fn press(engine: &mut CoreEngine, id: &str) {
    let Answered::Node(Some(node)) = engine.sync(Question::Find { test_id: id.into() }).unwrap()
    else {
        panic!("button {id}")
    };
    assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
}
const ITEM_IDS: &[&str] = &[
    "ids", "answers", "pending", "failed", "answer-0", "answer-1",
];
fn item_journey(source: &str, steps: &Value) -> Value {
    let mut engine = boot(source);
    let mut work = engine.take_work();
    let mut requests = work.iter().map(|w| w.url.clone()).collect::<Vec<_>>();
    let mut frames = vec![texts(&mut engine, ITEM_IDS)];
    let mut cancelled = vec![];
    for step in steps.as_array().unwrap() {
        if let Some(id) = step["press"].as_str() {
            press(&mut engine, id);
        } else {
            let index = step["reply"].as_u64().unwrap() as usize;
            let verdict = engine.deliver(
                &work[index].capability,
                Reply::Response {
                    status: step["status"].as_u64().unwrap_or(200) as u16,
                    headers: vec![],
                    body: serde_json::to_vec(&step["body"]).unwrap(),
                },
            );
            if step["late"] == true {
                assert_ne!(verdict, Verdict::Accepted);
            } else {
                assert_eq!(verdict, Verdict::Accepted);
            }
        }
        cancelled.extend(engine.take_cancelled());
        let next = engine.take_work();
        requests.extend(next.iter().map(|w| w.url.clone()));
        work.extend(next);
        frames.push(texts(&mut engine, ITEM_IDS));
    }
    json!({"frames":frames,"requests":requests,"cancellations":cancelled.len()})
}
fn steps() -> Value {
    json!([{"reply":1,"body":"B"},{"reply":0,"status":500,"body":"failure"},
      {"press":"remove"},{"press":"restore"},{"press":"remove"},{"press":"restore"},
      {"reply":2,"body":"late","late":true},{"reply":3,"body":"A"}])
}
fn hostless(input: &Value) -> Result<Value, String> {
    let mut child = std::process::Command::new("bun")
        .arg(root().join("web/tests/source-state-page.mjs"))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.to_string().as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into());
    }
    serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())
}
#[test]
#[ignore = "hourly: item resources match runner"]
fn item_resources_match_runner() {
    let source = include_str!("../../apps/web-fixture/src3-items/app.contract");
    let steps = steps();
    let want = item_journey(source, &steps);
    assert_eq!(want["requests"].as_array().unwrap().len(), 4);
    assert_eq!(want["cancellations"], 1);
    let (temp, result) = publication("items");
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    let html = std::fs::read_to_string(temp.path().join("site/index.html")).unwrap();
    let input = json!({"html":html,"steps":steps,"ids":ITEM_IDS});
    assert_eq!(hostless(&input).unwrap(), want);
    document_cost(&result, "src3_items");
    if let Some(path) = std::env::var_os("EXACT_ITEM_RESOURCES_JOURNEY") {
        std::fs::write(path, json!({"input":input,"want":want}).to_string()).unwrap();
    }
    println!(
        "SOURCE_STATE_ITEMS=4 requests (a=3, b=1), 9 frames, 1 cancellation; return starts fresh"
    );
}

fn document_cost(result: &exact_op::Envelope, name: &str) {
    let document = result.result["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["file"] == "index.html")
        .unwrap();
    println!("SOURCE_STATE_BYTES={name}: {document}");
    if name == "src3_items"
        && std::env::var("EXACT_RECORD_ITEM_RESOURCE_BYTES").as_deref() == Ok("1")
    {
        let path = root().join("web/ratchets/src3_items.toml");
        let row = std::fs::read_to_string(&path).unwrap();
        let (declaration, _) = row.split_once("\nraw = ").expect("src3_items raw byte row");
        std::fs::write(
            path,
            format!(
                "{declaration}\nraw = {}\nbrotli = {}\n",
                document["raw"].as_u64().unwrap(),
                document["brotli"].as_u64().unwrap()
            ),
        )
        .unwrap();
        return;
    }
    let limits: toml::Value = crate::recorded::ratchets();
    for key in ["raw", "brotli"] {
        assert!(
            document[key].as_u64().unwrap() <= limits[name][key].as_integer().unwrap() as u64,
            "{name}: {document}"
        );
    }
}
#[test]
fn item_resource_helper_bytes_stay_under_their_rows() {
    let helper = include_str!("../src/sources-keyed.js");
    let mut compressed = vec![];
    {
        let mut writer = brotli::CompressorWriter::new(&mut compressed, 4096, 11, 22);
        writer.write_all(helper.as_bytes()).unwrap();
    }
    let limits: toml::Value = crate::recorded::ratchets();
    for (key, seen) in [("raw", helper.len()), ("brotli", compressed.len())] {
        assert!(seen <= limits["src3_members"][key].as_integer().unwrap() as usize);
    }
    println!(
        "SOURCE_STATE_HELPER=members {} raw, {} Brotli",
        helper.len(),
        compressed.len()
    );
}

#[test]
#[ignore = "hourly: seeded item resources comparison refuses identity and lifetime defects"]
fn seeded_item_resource_comparison_refuses_identity_and_lifetime_defects() {
    let source = include_str!("../../apps/web-fixture/src3-items/app.contract");
    let steps = steps();
    let want = item_journey(source, &steps);
    let (temp, result) = publication("items");
    assert_eq!(result.exit_code, 0);
    let html = std::fs::read_to_string(temp.path().join("site/index.html")).unwrap();
    for (name, from, to) in [
        (
            "late reply reaches returned row",
            "if(entry.status!=='Pending')return entry.status;",
            "if(entry.status!=='Pending'&&entry.status!=='Cancelled')return entry.status;",
        ),
        (
            "shared request",
            "const key=resourceKey(keyValue);",
            "const key='shared';",
        ),
        (
            "retry restarts other",
            "f.members=order;",
            "if(order.length!==old.length)for(const index of order)resources[index].signature=undefined;f.members=order;",
        ),
    ] {
        assert_eq!(html.matches(from).count(), 1, "{name}");
        let seen = hostless(&json!({"html":html.replace(from,to),"steps":steps,"ids":ITEM_IDS}));
        assert!(seen.as_ref() != Ok(&want), "seed {name}");
        println!("SOURCE_STATE_SEED_REFUSED={name}");
    }
}

#[test]
#[ignore = "hourly: item resources refresh duplicates and single key share the row mechanism"]
fn item_resources_refresh_duplicates_and_single_key_share_the_row_mechanism() {
    let original = include_str!("../../apps/web-fixture/src3-items/app.contract");
    let schedules = [
        json!([{"reply":0,"body":"A"},{"reply":1,"body":"B"},{"press":"refresh"},{"reply":3,"body":"fresh B"},{"reply":2,"body":"fresh A"}]),
        json!([{"press":"restore"},{"reply":0,"body":"A"},{"reply":1,"body":"B"},{"press":"remove"},{"press":"restore"},{"reply":2,"body":"new A"}]),
    ];
    let mut accepted = 0;
    for source in [
        original.to_owned(),
        original.replace(
            "  resource answers",
            "  resource singleton = read(\"one\") as shape string\n  resource answers",
        ),
    ] {
        // The extra one-key family owns an independent request before the two item requests.
        for steps in &schedules {
            let steps = if source != original {
                let mut s = steps.clone();
                for step in s.as_array_mut().unwrap() {
                    if let Some(i) = step["reply"].as_u64() {
                        step["reply"] = json!(i + 1);
                    }
                }
                s
            } else {
                steps.clone()
            };
            let want = item_journey(&source, &steps);
            let (temp, result) = publication_source("items", &source, false);
            assert_eq!(result.exit_code, 0, "{:?}", result.findings);
            let html = std::fs::read_to_string(temp.path().join("site/index.html")).unwrap();
            assert_eq!(
                hostless(&json!({"html":html,"steps":steps,"ids":ITEM_IDS})).unwrap(),
                want
            );
            accepted += 1;
        }
    }
    assert_eq!(
        accepted, 4,
        "every generated schedule is admitted and compared"
    );
}

#[test]
#[ignore = "hourly: item resources generated scalar keys all reach the comparison"]
fn item_resources_generated_scalar_keys_all_reach_the_comparison() {
    let original = include_str!("../../apps/web-fixture/src3-items/app.contract");
    let mut accepted = 0;
    for kind in exact_plan::TypeKind::ALL {
        let (ty, a, b) = match kind {
            exact_plan::TypeKind::String => ("string", "\"a\"", "\"b\""),
            exact_plan::TypeKind::Number => ("number", "1", "2"),
            exact_plan::TypeKind::Bool => ("bool", "true", "false"),
            exact_plan::TypeKind::Unit
            | exact_plan::TypeKind::Int
            | exact_plan::TypeKind::Float
            | exact_plan::TypeKind::Option
            | exact_plan::TypeKind::List
            | exact_plan::TypeKind::Record => continue, // Only legacy scalar values are item keys in this runner fixture.
        };
        let source = original
            .replace("read(id: string)", &format!("read(id: {ty})"))
            .replace("\"a\"", a)
            .replace("\"b\"", b)
            .replace("ids.join(\",\")", "ids.map(id => `${id}`).join(\",\")");
        let steps = steps();
        let want = item_journey(&source, &steps);
        let (temp, result) = publication_source("items", &source, false);
        assert_eq!(result.exit_code, 0, "{kind:?}: {:?}", result.findings);
        let html = std::fs::read_to_string(temp.path().join("site/index.html")).unwrap();
        assert_eq!(
            hostless(&json!({"html":html,"steps":steps,"ids":ITEM_IDS})).unwrap(),
            want,
            "{kind:?}"
        );
        accepted += 1;
    }
    assert_eq!(
        accepted, 3,
        "all runner key kinds are admitted and compared"
    );
}

#[test]
#[ignore = "hourly: item resources keep keys while arguments and membership change"]
fn item_resources_keep_keys_while_arguments_and_membership_change() {
    let source = r#"shape Item
  id: string
  query: string
  live: bool
source read(id: string) as shape string
  url "https://items.example/read/{id}"
component App
  state ids = [Item(id="a", query="first", live=true), Item(id="b", query="other", live=true)]
  resource answers = read(id.query) for id in ids.filter(id => id.live) key=id.id as shape string
  action change
    ids = [Item(id="a", query="changed", live=true), Item(id="b", query="other", live=true)]
  action close
    ids = [Item(id="a", query="changed", live=false), Item(id="b", query="other", live=true)]
  action open
    ids = [Item(id="a", query="changed", live=true), Item(id="b", query="other", live=true)]
  view
    column
      text answers.join(",") testId="answers"
      text `${pending(answers)}` testId="pending"
      text `${failed(answers)}` testId="failed"
      button press=change testId="change"
        text "Change"
      button press=close testId="close"
        text "Close"
      button press=open testId="open"
        text "Open"
"#;
    let steps = json!([{"reply":1,"body":"B"},{"reply":0,"body":"A"},{"press":"change"},{"press":"close"},{"press":"open"},{"reply":2,"body":"late","late":true},{"reply":3,"body":"new A"}]);
    let want = item_journey(source, &steps);
    let (temp, result) = publication_source("items", source, false);
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    let html = std::fs::read_to_string(temp.path().join("site/index.html")).unwrap();
    assert_eq!(
        hostless(&json!({"html":html,"steps":steps,"ids":ITEM_IDS})).unwrap(),
        want
    );
}

const CONSTRUCTOR_IDS: &[&str] = &["draft", "selected"];
fn constructor_case(source: &str) -> (Value, Value) {
    let mut engines = [boot(source), boot(source)];
    let mut frames = vec![json!(engines
        .iter_mut()
        .map(|e| texts(e, CONSTRUCTOR_IDS))
        .collect::<Vec<_>>())];
    let steps = json!([{"press":"change","copy":0},{"press":"change","copy":1}]);
    for step in steps.as_array().unwrap() {
        press(
            &mut engines[step["copy"].as_u64().unwrap() as usize],
            "change",
        );
        frames.push(json!(engines
            .iter_mut()
            .map(|e| texts(e, CONSTRUCTOR_IDS))
            .collect::<Vec<_>>()));
    }
    let (temp, result) = publication_source("constructors", source, false);
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    document_cost(&result, "src3_constructors");
    let html = std::fs::read_to_string(temp.path().join("site/index.html")).unwrap();
    let anchor = "function applyWrite(";
    assert_eq!(html.matches(anchor).count(), 1);
    let html = html.replace(
        anchor,
        "(globalThis.states??=[]).push(read());function applyWrite(",
    );
    (
        json!({"html":html,"steps":steps,"copies":2,"inspect":true,"ids":CONSTRUCTOR_IDS}),
        json!({"frames":frames,"requests":[],"cancellations":0,"aliased":false}),
    )
}
#[test]
#[ignore = "hourly: constructor state matches independent runner instances"]
fn constructor_state_matches_independent_runner_instances() {
    let source = include_str!("../../apps/web-fixture/src3-constructors/app.contract");
    let (input, want) = constructor_case(source);
    assert_eq!(hostless(&input).unwrap(), want);
    if let Some(path) = std::env::var_os("EXACT_CONSTRUCTOR_STATE_JOURNEY") {
        std::fs::write(path, json!({"input":input,"want":want}).to_string()).unwrap();
    }
    println!("SOURCE_STATE_CONSTRUCTORS=2 instances, 3 paired frames, 12 text observations, no shared initializer objects");
}
#[test]
fn seeded_constructor_initializers_cannot_share_mutable_objects() {
    let source = include_str!("../../apps/web-fixture/src3-constructors/app.contract");
    let (input, want) = constructor_case(source);
    for slot in 0..2 {
        let mut seeded = input.clone();
        let html = input["html"].as_str().unwrap();
        let anchor = format!("let s{slot}=");
        assert_eq!(html.matches(&anchor).count(), 1);
        let value = html
            .split_once(&anchor)
            .unwrap()
            .1
            .split_once(';')
            .unwrap()
            .0;
        seeded["html"] = json!(html.replace(
            &format!("{anchor}{value};"),
            &format!("{anchor}(globalThis.sharedInitializer{slot}??=({value}));")
        ));
        let seen = hostless(&seeded).unwrap();
        assert_ne!(seen, want, "shared constructor {slot}");
        assert_eq!(seen["aliased"], true);
    }
    println!(
        "SOURCE_STATE_SEEDS=shared record and payload-option initializers refused across two instances"
    );
}

const INIT_IDS: &[&str] = &[
    "summary", "copied", "value-1", "copied-1", "value-2", "copied-2",
];
fn initializer_steps() -> Value {
    json!([{"reply":0,"body":[{"id":1,"title":"A"},{"id":2,"title":"B"}]},
      {"press":"edit-1"},{"press":"reload"},
      {"reply":1,"body":[{"id":1,"title":"C"},{"id":2,"title":"B"}]},
      {"press":"toggle"},{"press":"toggle"}])
}
fn initializer_engine(source: &str, steps: &Value) -> Value {
    let mut engine = boot(source);
    let mut work = engine.take_work();
    let mut frames = vec![texts(&mut engine, INIT_IDS)];
    for step in steps.as_array().unwrap() {
        if let Some(id) = step["press"].as_str() {
            press(&mut engine, id);
        } else {
            let index = step["reply"].as_u64().unwrap() as usize;
            assert_eq!(
                engine.deliver(
                    &work[index].capability,
                    Reply::Response {
                        status: 200,
                        headers: vec![],
                        body: serde_json::to_vec(&step["body"]).unwrap(),
                    }
                ),
                Verdict::Accepted
            );
        }
        work.extend(engine.take_work());
        frames.push(texts(&mut engine, INIT_IDS));
    }
    json!(frames)
}
#[test]
#[ignore = "hourly: initializer activation order retention and retirement match engine"]
fn initializer_activation_order_retention_and_retirement_match_engine() {
    let source = include_str!("../../apps/web-fixture/state-inputs/app.contract");
    let steps = initializer_steps();
    let expected = initializer_engine(source, &steps);
    let (temp, result) = publication_source("constructors", source, false);
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    let html = std::fs::read_to_string(temp.path().join("site/index.html")).unwrap();
    let actual = hostless(&json!({"html":html,"steps":steps,"ids":INIT_IDS})).unwrap();
    assert_eq!(
        actual["frames"], expected,
        "initializer transitions must follow the runner"
    );
    assert_eq!(actual["requests"].as_array().unwrap().len(), 2);
    for (name, from, to) in [
        (
            "initializer loses its row input",
            "{value:init?init():read()[slot]}",
            "{value:read()[slot]}",
        ),
        (
            "retired row state is kept",
            "scopeRetire(acceptedScope,routeSeen);",
            "",
        ),
    ] {
        assert_eq!(html.matches(from).count(), 1, "seed anchor {name}");
        let seeded = hostless(&json!({"html":html.replace(from,to),"steps":steps,"ids":INIT_IDS}));
        assert!(
            seeded.as_ref().is_err() || seeded.unwrap()["frames"] != expected,
            "{name} must fail the same comparison"
        );
    }
    if let Some(path) = std::env::var_os("EXACT_INITIALIZERS_EXPECTED") {
        std::fs::write(path, serde_json::to_vec(&expected).unwrap()).unwrap();
    }
}

#[test]
#[ignore = "hourly: dialog commands release only after the runner accepts"]
fn dialog_commands_release_only_after_the_runner_accepts() {
    let source = include_str!("../../apps/web-fixture/dialog-command/app.contract");
    let plan = contract::compile(source).unwrap();
    let mut runner = exact_runner::Runner::boot(
        plan,
        (),
        exact_kernel::Kernel::with_monospace(),
        Default::default(),
        "/",
    )
    .unwrap();
    let mut expected_effects = vec![0];
    let mut expected_counts = vec!["0".to_string()];
    let mut effects = 0;
    for id in ["refuse", "reveal"] {
        let key = runner.kernel().find_first_by_test_id(id).unwrap();
        let node = runner.kernel().node_by_key(key).unwrap().id;
        let result = runner.dispatch(node, exact_runner::Event::Press);
        assert_eq!(result.is_ok(), id == "reveal");
        effects += runner.take_commands().len();
        expected_effects.push(effects);
        let key = runner.kernel().find_first_by_test_id("count").unwrap();
        expected_counts.push(
            runner
                .kernel()
                .node_by_key(key)
                .unwrap()
                .props
                .str(exact_kernel::PropId::Text)
                .unwrap()
                .to_string(),
        );
    }
    let (temp, result) = publication_source("constructors", source, false);
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    let html = std::fs::read_to_string(temp.path().join("site/index.html")).unwrap();
    let steps = json!([{"press":"refuse"},{"press":"reveal"}]);
    let run = |html: &str| {
        hostless(&json!({"html":html,"steps":steps,"ids":["count"],"inspectCommands":true}))
    };
    let actual = run(&html).unwrap();
    assert_eq!(actual["effects"], json!(expected_effects));
    assert_eq!(
        actual["frames"],
        json!(expected_counts
            .iter()
            .map(|count| json!({"count":count}))
            .collect::<Vec<_>>())
    );
    let start = "press:e=>{e.stopPropagation();turn(()=>{";
    let from = format!("{start}dialogCommands.push(\"confirm\");");
    assert_eq!(html.matches(&from).count(), 1, "the refusing handler");
    let replacement = format!("{start}r.querySelectorAll('[id]')[0].showModal();");
    let seeded = run(&html.replace(&from, &replacement)).unwrap();
    assert_eq!(seeded["frames"], actual["frames"]);
    assert_eq!(seeded["effects"][1], 1, "the refusing handler opens early");
}
