use super::*;
use exact_engine_api::*;
use exact_engine_interim::Interim;
use exact_loader::{faults::Faults, Loaded};
use exact_scene::{Host, Snapshot, Target, Tier};
use std::collections::BTreeMap;

// No text-entry prerequisite and no source-editing interface.
const STEPS: &[usize] = &[0, 1, 2, 3, 4, 5, 6, 7, 15, 17];
const IDS: &[&str] = &[
    "list", "row-1", "row-2", "title-1", "title-2", "title", "save", "error",
];
struct Measured;
impl Platform for Measured {
    fn measure(&self, text: &str, size: f32, width: f32) -> Metrics {
        Metrics {
            width: (text.len() as f32 * size).min(width),
            height: size,
            baseline: size,
        }
    }
}
fn engine(plan: &[u8]) -> Loaded<Interim> {
    Loaded::new(
        Interim::from_plan(
            plan,
            1,
            Box::new(Measured),
            Viewport {
                width: 390.,
                height: 844.,
                font: 17.,
            },
            exact_engine_interim::Links::ALL,
        )
        .unwrap(),
        Faults::default(),
        1_048_576,
    )
}
fn find(e: &mut impl Engine, id: &str) -> Option<u32> {
    match e.sync(Question::Find { test_id: id.into() }).unwrap() {
        Answered::Node(n) => n,
        _ => panic!("Find returns a node"),
    }
}
pub(super) fn prepare() -> Result<(Vec<Value>, Vec<u8>)> {
    let app = root().join("apps/notes");
    let table: toml::Value =
        toml::from_str(&fs::read_to_string(app.join("slice.toml")).unwrap()).unwrap();
    let rows = table["step"].as_array().unwrap();
    let selected: Vec<_> = STEPS.iter().map(|&i| rows[i].clone()).collect();
    let dir = root().join(format!(
        "target/skelios/notes-oracle-{}",
        std::process::id()
    ));
    fs::create_dir_all(dir.join("data")).unwrap();
    for entry in fs::read_dir(app.join("data")).unwrap() {
        let f = entry.unwrap();
        fs::copy(f.path(), dir.join("data").join(f.file_name())).unwrap();
    }
    fs::write(
        dir.join("slice.toml"),
        toml::to_string(&toml::Value::Table(
            [("step".into(), toml::Value::Array(selected.clone()))]
                .into_iter()
                .collect(),
        ))
        .unwrap(),
    )
    .unwrap();
    let plan = contract::compile_path_mapped(&app.join("app.contract"))
        .unwrap()
        .0
        .encode();
    let report = exact_engine_slice::run(&mut engine(&plan), &dir).unwrap();
    fs::remove_dir_all(dir).unwrap();
    assert!(report.failures().is_empty(), "{:?}", report.failures());
    let mut steps: Vec<Value> = selected
        .iter()
        .map(|s| serde_json::to_value(s).unwrap())
        .collect();
    for step in &mut steps {
        if let Some(body) = step["reply"]["body"].as_str() {
            step["reply"]["bytes"] = json!(fs::read_to_string(app.join(body)).unwrap());
        }
    }
    steps.push(json!({"name": "ordinary quiet after open"}));
    Ok((steps, plan))
}
fn oracle(steps: &[Value], plan: &[u8]) -> Vec<Value> {
    let mut engine = engine(plan);
    let mut held = Snapshot::default();
    let mut labels = BTreeMap::new();
    let mut records = vec![];
    for step in steps {
        if let Some(url) = step["open"].as_str() {
            let _ = engine.open(url);
        }
        if let Some(inputs) = step["events"].as_array() {
            for input in inputs {
                let event = if let Some(id) = input["press"].as_str() {
                    let node = find(&mut engine, id).unwrap();
                    let n = held.item(node).unwrap().node;
                    let t = Target::new(held.header.revision, node, n.generation);
                    Event::Shown {
                        revision: t.revision,
                        generation: t.generation,
                        input: Box::new(Event::Press { node }),
                    }
                } else {
                    Event::Back
                };
                assert_eq!(engine.post(event), Verdict::Queued);
                assert_eq!(engine.run(), Verdict::Accepted);
            }
        }
        let mut delivery = None;
        if let Some(reply) = step.get("reply") {
            let token = labels.get(reply["to"].as_str().unwrap()).unwrap();
            delivery = Some(format!(
                "{:?}",
                engine.deliver(
                    token,
                    Reply::Response {
                        status: 200,
                        headers: vec![],
                        body: reply["bytes"].as_str().unwrap().as_bytes().to_vec(),
                    },
                )
            ));
        }
        for (work, expected) in engine
            .take_work()
            .into_iter()
            .zip(step["work"].as_array().cloned().unwrap_or_default())
        {
            labels.insert(
                expected["label"].as_str().unwrap().to_string(),
                work.capability,
            );
        }
        let mut cancelled: Vec<_> = engine
            .take_cancelled()
            .into_iter()
            .map(|token| {
                labels
                    .iter()
                    .find(|(_, held)| held.info().ticket == token)
                    .unwrap()
                    .0
                    .clone()
            })
            .collect();
        cancelled.sort();
        if let Some(r) = engine.take_revision().unwrap() {
            held.apply(&r).unwrap();
            engine.acknowledge(Acknowledgement::new(
                r.header.session,
                r.header.revision,
                r.header.generation,
            ));
        }
        let mut texts = serde_json::Map::new();
        for &id in IDS {
            if let Some(node) = find(&mut engine, id) {
                if let Answered::Texts(t) = engine.sync(Question::Text { node }).unwrap() {
                    texts.insert(id.into(), json!(t));
                }
            }
        }
        let objects: Vec<_> = held
            .tables()
            .items
            .iter()
            .filter(|i| held.tier(i.node.node, Host::Uikit) == Some(Tier::View))
            .map(|i| i.node.node)
            .collect();
        let mut objects = objects;
        objects.sort();
        let backs = engine
            .turns(0)
            .iter()
            .filter(|t| matches!(t.cause, Cause::Event(Event::Back)))
            .count();
        records.push(json!({"refused":step["verdict"]=="Refused","delivery":delivery,"cancelled":cancelled,"name":step["name"],"texts":texts,"url":engine.url(),"objects":objects,"backs":backs}));
    }
    records
}
fn compare(record: &Value, expected: &[Value]) -> Check {
    compare_mode(record, expected, true)
}
fn compare_mode(record: &Value, expected: &[Value], exact_object_ids: bool) -> Check {
    let rows = record["notes"]
        .as_array()
        .ok_or_else(|| format!("no notes UIKit observations: {record}"))?;
    check(
        rows.len() == expected.len(),
        &format!(
            "incomplete notes observations: {} of {}, {}",
            rows.len(),
            expected.len(),
            record["error"]
        ),
    )?;
    if ["wrong-base", "accepts-wrong-base"]
        .iter()
        .any(|s| record["seed"] == *s)
    {
        check(
            rows.last().unwrap()["refusedChanges"].as_u64().unwrap_or(0) > 0,
            "corrupted revision bypassed the ordinary apply refusal",
        )?;
    }
    let mut failures = Vec::new();
    let mut check = |condition: bool, message: &str| -> Check {
        if !condition {
            failures.push(message.to_string());
        }
        Ok(())
    };
    for (row, oracle) in rows.iter().zip(expected) {
        if let Err(error) = note_checks(row) {
            check(
                false,
                &format!("presentation comparison: {error}: {}", row["checks"]),
            )?;
        }
        for field in ["name", "texts", "url", "delivery", "cancelled"] {
            check(
                row[field] == oracle[field],
                &format!(
                    "{} {field}: UIKit {} differs from engine {}",
                    row["name"], row[field], oracle[field]
                ),
            )?;
        }
        if exact_object_ids {
            check(
                row["objects"] == oracle["objects"],
                &format!(
                    "{} objects: UIKit {} differs from engine {}",
                    row["name"], row["objects"], oracle["objects"]
                ),
            )?;
        } else {
            let ui_len = row["objects"].as_array().map(Vec::len);
            let engine_len = oracle["objects"].as_array().map(Vec::len);
            check(
                ui_len == engine_len,
                &format!(
                    "{} objects count: UIKit {} differs from engine {}",
                    row["name"], row["objects"], oracle["objects"]
                ),
            )?;
        }
        check(
            row["accessibility"] == row["expectedAccessibility"],
            &format!("UIKit accessibility differs: {row}"),
        )?;
        let refused = oracle["refused"] == true;
        check(
            row["refusal"]
                .as_str()
                .is_some_and(|s| s.is_empty() != refused),
            &format!("engine refusal differs from step: {}", row["refusal"]),
        )?;
        check(
            row["presenterFailure"] == "",
            &format!("presenter failed: {}", row["presenterFailure"]),
        )?;
        if let Some(trace) = row["trace"].as_array() {
            for pair in trace.chunks_exact(2) {
                check(pair[0]["url"] == pair[1]["url"], "Back ran before didShow")?;
            }
        }
        let turns = row["turns"].as_array().ok_or("missing engine turns")?;
        let backs = turns
            .iter()
            .filter(|t| t["cause"]["Event"] == "Back")
            .count();
        check(
            json!(backs) == oracle["backs"],
            "Back must be posted exactly once per completed pop",
        )?;
        if let Err(error) = shown_presses(row) {
            check(false, &error)?;
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n"))
    }
}
#[test]
#[ignore = "creates and deletes its own simulator"]
fn notes() -> Result<()> {
    notes_with(false)
}
#[test]
#[ignore = "creates and deletes its own simulator"]
fn notes_control() -> Result<()> {
    notes_with(true)
}
fn notes_with(control_only: bool) -> Result<()> {
    let directory = root().join("target/skelios");
    fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
    let lock = fs::File::options()
        .create(true)
        .append(true)
        .open(directory.join("byte-build.lock"))
        .map_err(|error| error.to_string())?;
    lock.lock().map_err(|error| error.to_string())?;
    let (steps, plan) = prepare()?;
    let expected = oracle(&steps, &plan);
    crate::hourly::catalogue(false)?;
    {
        build::build_app(
            Options {
                reference: false,
                simulator: false,
                development: false,
            },
            "notes",
        )?;
    }
    crate::hourly::catalogue(true)?;
    let product = build::build_app(
        Options {
            reference: false,
            simulator: true,
            development: true,
        },
        "notes",
    )?;
    fs::write(
        product.bundle.join("steps.json"),
        serde_json::to_vec(&steps).unwrap(),
    )
    .unwrap();
    // Bundle resources are covered by the ad-hoc signature.
    exact_apple_tool::run(
        "/usr/bin/codesign",
        &exact_apple_tool::strings(&["--force", "--sign", "-", product.bundle.to_str().unwrap()]),
    )?;
    let mut device = Simulator::create()?;
    device.install(&product)?;
    drop(lock);
    let mut failures = Vec::new();
    for seed in [
        "",
        "wrong-base",
        "accepts-wrong-base",
        "drops-refusal",
        "never-acknowledges",
        "back-at-start",
        "touching-labels",
        "under-bar",
        "hidden-ancestor",
        "presenter-failure",
        "window-overlay",
        "keeps-failure",
        "missing-back-item",
        "wrong-navigation-title",
        "wrong-stack-order",
        "extra-controller-after-pop",
        "hides-back-button",
        "back-hidden",
        "back-inaccessible",
        "back-unhittable",
        "answers-moving-bar",
    ]
    .into_iter()
    .filter(|seed| !control_only || seed.is_empty())
    {
        let name = format!(
            "notes-{}.json",
            if seed.is_empty() { "control" } else { seed }
        );
        let (record, pid) =
            device.launch(&product, &name, &["--notes-suite", "--applier-seed", seed])?;
        pixel_evidence(&device, &product, &name)?;
        device.stop(pid)?;
        let result = compare_mode(&record, &expected, false);
        if seed.is_empty() || seed == "wrong-base" {
            for (i, row) in record["notes"].as_array().into_iter().flatten().enumerate() {
                eprintln!("{seed:?} step {} {}: {}", i + 1, row["name"], row["checks"]);
            }
        }
        eprintln!(
            "seed {seed:?}: {}",
            result
                .as_ref()
                .err()
                .map(|e| e.chars().take(1500).collect::<String>())
                .unwrap_or_else(|| "pass".into())
        );
        let fragment = match seed {
            "touching-labels" => Some("point press hits"),
            "under-bar" => Some("window frame"),
            "hidden-ancestor" => Some("UIKit accessibility differs"),
            "missing-back-item" => Some("back item"),
            "wrong-navigation-title" => Some("fresh mount differs"),
            "wrong-stack-order" => Some("stack entries"),
            "extra-controller-after-pop" => Some("stack entries"),
            "hides-back-button" => Some("fresh mount differs"),
            "back-hidden" | "back-inaccessible" => Some("accessible Back"),
            "back-unhittable" => Some("not hittable"),
            _ => None,
        };
        // From iOS 27 the bar's Back still fades after a pop's didShow (iOS 26.5 settles before the reading).
        let system = record["system"].as_str().unwrap_or("");
        let fades = system
            .split('.')
            .next()
            .and_then(|m| m.parse::<u32>().ok())
            .is_some_and(|m| m >= 27);
        let fragment = match seed {
            "answers-moving-bar" if fades => Some("fresh window accessibility differs"),
            "answers-moving-bar" => {
                if system.is_empty() {
                    failures
                        .push("notes record has no system version; record it with the seed".into());
                }
                eprintln!("seed answers-moving-bar: unqualified on iOS {system:?}, whose bar settles before the reading");
                continue;
            }
            _ => fragment,
        };
        if let Some(fragment) = fragment {
            if result.as_ref().err().is_none_or(|e| !e.contains(fragment)) {
                failures.push(format!("seed {seed} did not fail {fragment}"));
            }
        }
        let should_pass = seed.is_empty() || seed == "wrong-base";
        if should_pass {
            if let Err(error) = &result {
                failures.push(format!(
                    "control: {}",
                    error.chars().take(240).collect::<String>()
                ));
            }
        }
        if !should_pass && result.is_ok() {
            failures.push(format!("seed {seed} escaped acceptance"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    Ok(())
}

#[test]
fn engine_refusals_and_presenter_failures_are_checked_independently() {
    let expected = vec![json!({"name":"quiet", "texts":{}, "url":"/", "objects":[], "backs":0})];
    let mut record = json!({"notes":[{"name":"quiet", "texts":{}, "url":"/", "objects":[],
        "checks":[], "accessibility":[], "expectedAccessibility":[], "turns":[],
        "refusal":"", "presenterFailure":""}]});
    assert!(compare(&record, &expected).is_ok());
    record["notes"][0]["presenterFailure"] = json!("seeded presenter failure");
    assert!(compare(&record, &expected)
        .unwrap_err()
        .contains("presenter failed"));
    record["notes"][0]["presenterFailure"] = json!("");
    record["notes"][0]["refusal"] = json!("seeded engine refusal");
    assert!(compare(&record, &expected)
        .unwrap_err()
        .contains("engine refusal"));
    let mut expected = expected;
    expected[0]["refused"] = json!(true);
    assert!(compare(&record, &expected).is_ok());
    record["notes"][0]["presenterFailure"] = json!("seeded presenter failure");
    assert!(compare(&record, &expected)
        .unwrap_err()
        .contains("presenter failed"));
}

include!("press.rs");

fn note_checks(row: &Value) -> Check {
    let name = format!(
        "notes/{}",
        row["name"].as_str().ok_or("missing notes name")?
    );
    let errors:Vec<_>=row["checks"].as_array().ok_or("missing notes comparison")?.iter().map(|e| {
        let text=e.as_str().unwrap();let observation=text.split(':').next().unwrap();
        json!({"step":row.get("step").cloned().unwrap_or(json!(0)),"observation":observation,"diagnostic":text})
    }).collect();
    let failures = super::fixtures::products::qualify(
        &[json!({"name":name})],
        &[json!({"name":name,"failures":errors})],
    );
    check(failures.is_empty(), &failures.join("\n"))
}
pub(crate) fn case_names() -> Vec<String> {
    let table: toml::Value =
        toml::from_str(include_str!("../../../../apps/notes/slice.toml")).unwrap();
    let mut names: Vec<_> = STEPS
        .iter()
        .map(|&i| table["step"][i]["name"].as_str().unwrap().to_string())
        .collect();
    names.push("ordinary quiet after open".into());
    names
}
#[test]
fn notes_delivery_and_cancellation_mutations_are_refused() {
    let mut expected = vec![
        json!({"name":"quiet","texts":{},"url":"/","objects":[],"backs":0,"delivery":"Cancelled","cancelled":["detail"]}),
    ];
    let mut record = json!({"notes":[{"name":"quiet","texts":{},"url":"/","objects":[],"checks":[],"accessibility":[],"expectedAccessibility":[],"turns":[],"refusal":"","presenterFailure":"","delivery":"Cancelled","cancelled":["detail"]}]});
    assert!(compare(&record, &expected).is_ok());
    record["notes"][0]["delivery"] = json!("Consumed");
    assert!(compare(&record, &expected).is_err());
    record["notes"][0]["delivery"] = json!("Cancelled");
    record["notes"][0]["cancelled"] = json!([]);
    assert!(compare(&record, &expected).is_err());
    record["notes"][0]["cancelled"] = json!(["other"]);
    assert!(compare(&record, &expected).is_err());
    expected[0]["cancelled"] = json!(["other"]);
    assert!(compare(&record, &expected).is_ok());
}

#[path = "wire.rs"]
mod wire;

#[test]
#[ignore = "builds Notes on the incremental core and runs the simulator notes suite"]
fn notes_on_the_core_passes_the_notes_suite() -> Result<()> {
    let (steps, plan) = prepare()?;
    let expected = oracle(&steps, &plan);
    let product = build::build_app_core(
        Options {
            reference: false,
            simulator: true,
            development: true,
        },
        "notes",
    )?;
    fs::write(
        product.bundle.join("steps.json"),
        serde_json::to_vec(&steps).unwrap(),
    )
    .unwrap();
    exact_apple_tool::run(
        "/usr/bin/codesign",
        &exact_apple_tool::strings(&["--force", "--sign", "-", product.bundle.to_str().unwrap()]),
    )?;
    let mut device = Simulator::create()?;
    device.install(&product)?;
    let (record, pid) = device.launch(
        &product,
        "notes-core-control.json",
        &["--notes-suite", "--applier-seed", ""],
    )?;
    pixel_evidence(&device, &product, "notes-core-control.json")?;
    device.stop(pid)?;
    let result = compare_mode(&record, &expected, false);
    for (i, row) in record["notes"].as_array().into_iter().flatten().enumerate() {
        eprintln!("core step {} {}: {}", i + 1, row["name"], row["checks"]);
    }
    if let Err(error) = result {
        panic!("notes on the core failed: {error}");
    }
    Ok(())
}
