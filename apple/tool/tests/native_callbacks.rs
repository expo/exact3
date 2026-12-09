use exact_apple_tool::{
    build::{self, Options, Product},
    root, run,
    simulator::Simulator,
    strings, Result,
};
use serde_json::{json, Value};
use std::{fs, path::PathBuf};

const QUEUE_ACTION_STEP: usize = 2;

fn invocation(suite: &str) -> String {
    let stamp = std::time::SystemTime::UNIX_EPOCH
        .elapsed()
        .expect("read the fixture creation time");
    format!("{suite}-{}-{}", std::process::id(), stamp.as_nanos())
}

fn fixture(run: &str, rows: usize, images: bool) -> Result<PathBuf> {
    let dir = root().join(format!("target/native-callbacks/{run}/{rows}-{images}"));
    let mut source = include_str!("navigation/native_callbacks.contract").to_owned();
    if images {
        source += "      image \"symbol:star\" width=16 height=16\n";
    }
    source += &format!("      for i in range({rows}) key=i\n        text `retained ${{i}}`\n");
    let path = write_fixture(dir, &source)?;
    let plan = contract::compile_path(&path).map_err(|e| format!("{e:?}"))?;
    assert_eq!(exact_apple_tool::selection::native(&plan, "Image"), images);
    Ok(path)
}

fn write_fixture(dir: PathBuf, source: &str) -> Result<PathBuf> {
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    fs::write(
        dir.join("app.json"),
        fs::read_to_string(root().join("apps/hello/app.json"))
            .unwrap()
            .replace("  \"contractEdition\": \"slate-1\",\n", ""),
    )
    .map_err(|e| e.to_string())?;
    let path = dir.join("app.contract");
    fs::write(&path, source).map_err(|e| e.to_string())?;
    Ok(path)
}

fn read(device: &mut Simulator, product: &Product, case: &str, seed: &str) -> Result<Value> {
    let steps = match case {
        "request-drop" => vec![
            json!({"show-dialog": "Retry sheet"}),
            json!({"native-capture": "retry"}),
            json!({"native-request-ui": "drop"}),
            json!({"native-request-setup": "publish"}),
            json!({"show-dialog": "Retry sheet"}),
            json!({"native-request-ui": "retry-drop"}),
        ],
        "request-abort" => vec![
            json!({"show-dialog": "Retry sheet"}),
            json!({"native-capture": "retry"}),
            json!({"native-request-setup": "Arm request abort"}),
            json!({"native-request-ui": "abort"}),
            json!({"native-request-setup": "Permit request"}),
            json!({"native-request-ui": "retry-abort"}),
        ],
        "abort" => vec![json!({"native-abort": "yes"})],
        "dialog-cycle" => vec![
            json!({"show-dialog": "Native sheet"}),
            json!({"press": "Close native sheet"}),
            json!({"show-dialog": "Native sheet"}),
            json!({"press": "Close native sheet"}),
            json!({"show-dialog": "Native sheet"}),
            json!({"native-request-setup": "Publish outside sheet"}),
            json!({"press": "Close native sheet"}),
            json!({"show-dialog": "Native sheet"}),
            json!({"native-request-setup": "Publish in sheet"}),
            json!({"press": "Close native sheet"}),
        ],
        "alert-abort" => vec![
            json!({"show-dialog": "Aborting alert"}),
            json!({"alert-action": "Abort alert action"}),
        ],
        "alert-queue" => vec![
            json!({"native-request-setup": "Replace alert action"}),
            json!({"native-request-setup": "Replace alert action", "show-dialog": "Queue alert"}),
            json!({
                "alert-action": "Dismiss queue alert",
                "alert-queue-fill": "15",
                "wait-for-clock": "yes",
            }),
        ],
        "alert-stale-action" => vec![
            json!({"show-dialog": "Queue alert"}),
            json!({"alert-action": "Dismiss queue alert", "alert-replace-action": "yes"}),
        ],
        "retained-controls" => vec![
            json!({"press": "Show detail"}),
            json!({"press": "Publish step"}),
            json!({"back": "yes", "record-native-turns": "yes"}),
        ],
        "repeat-activate" => vec![
            json!({"show-dialog": "Native sheet"}),
            json!({"press": "Close native sheet", "record-native-turns": "yes"}),
            json!({"show-dialog": "Native sheet"}),
            json!({"press": "Close native sheet", "record-native-turns": "yes"}),
        ],
        _ => vec![
            json!({"native-capture": case}),
            json!({"press": "Publish step"}),
            json!({"native-callback": case}),
        ],
    };
    fs::write(
        product.bundle.join("walk.json"),
        serde_json::to_vec(&steps).unwrap(),
    )
    .map_err(|e| e.to_string())?;
    run(
        "/usr/bin/codesign",
        &strings(&["--force", "--sign", "-", product.bundle.to_str().unwrap()]),
    )?;
    device.install(product)?;
    let capture = std::time::SystemTime::UNIX_EPOCH
        .elapsed()
        .unwrap()
        .as_nanos();
    let filename = format!("native-{case}-{seed}-{capture}.json");
    let args = [
        "--tree",
        &filename,
        "--navigation-walk",
        "walk.json",
        "--url",
        if case == "back" { "/detail" } else { "/" },
        "--applier-seed",
        seed,
    ];
    let pid = device.start(product, &args)?;
    let result = (|| -> Result<Value> {
        let documents = device.documents(product)?;
        let mut queue_before = None;
        for (index, step) in steps.iter().enumerate() {
            let checkpoint = format!("{filename}.{index}");
            let observed = device.tree_in(&documents, &checkpoint, pid)?;
            if step.get("alert-queue-fill").is_some() {
                queue_before = Some(observed["sessions"][0].clone());
            }
            let refusal = observed["walk"][index]["refusal"]
                .as_str()
                .unwrap_or("missing refusal field");
            let expected_abort = index > 0 && steps[index - 1]["native-request-ui"] == "abort";
            if (expected_abort && !refusal.contains("CommitRefused"))
                || (!expected_abort && !refusal.is_empty())
            {
                let prior = index.checked_sub(1).map(|i| &observed["walk"][i]);
                return Err(format!(
                    "{case} checkpoint {index}: {refusal}; previous hits {:?}",
                    prior.map(|frame| (&frame["modal"], &frame["hits"]))
                )
                .into());
            }
            fs::write(documents.join(format!("{checkpoint}.advance")), [])
                .map_err(|e| e.to_string())?;
        }
        let mut result = device.tree_in(&documents, &filename, pid)?;
        if let Some(before) = queue_before {
            result["alertQueueBefore"] = before;
        }
        let end = &result["walk"][steps.len()]["refusal"];
        let alert_abort = case == "alert-abort"
            && end
                .as_str()
                .is_some_and(|message| message.contains("CommitRefused"));
        if end != "" && !alert_abort {
            return Err(format!("{case} final checkpoint: {end}").into());
        }
        Ok(result)
    })();
    let stopped = device.stop(pid);
    let result = result?;
    stopped?;
    Ok(result)
}

fn label(frame: &Value, text: &str) -> bool {
    frame["labels"].as_array().is_some_and(|labels| {
        labels
            .iter()
            .any(|label| label["text"] == text && label["shown"] == true)
    })
}

fn alert_close_findings(record: &Value) -> Vec<String> {
    let action = &record["walk"][1];
    let settled = &record["walk"][2];
    let turns = &action["nativeTurns"];
    let mut failures = Vec::new();
    if action["alert"] != true
        || settled["modal"] != false
        || turns[0]["verdict"] != "CommitRefused"
        || turns[0]["cause"]["Event"]["Native"]["kind"] != "Activate"
        || turns[0]["writes"] != json!([])
    {
        failures.push(format!(
            "UIKit must dismiss the alert and record the aborted activation: {turns}; modal={}",
            settled["modal"]
        ));
    }
    if turns.as_array().map(Vec::len) != Some(2)
        || turns[1]["verdict"] != "Accepted"
        || turns[1]["cause"]["Event"]["Native"]["kind"] != "Close"
        || !label(settled, "Callbacks: 1, publications: 0")
    {
        failures.push(format!(
            "UIKit dismissal must deliver one separate Close: {turns}"
        ));
    }
    failures
}

#[test]
fn queue_report_refuses_reordered_turns_and_wrong_targets() {
    for seeded in [false, true] {
        for images in [false, true] {
            let fill = if images {
                json!({"Press": {"node": 12}})
            } else {
                json!({"Shown": {
                    "revision": 8, "generation": 1, "input": {"Press": {"node": 12}}
                }})
            };
            let native = |kind, node, generation| {
                json!({"verdict": "Accepted", "cause": {"Event": {"Native": {
                    "kind": kind, "target": {"node": node, "generation": generation, "revision": 8}
                }}}})
            };
            let mut turns = vec![json!({"verdict": "Accepted", "cause": {"Event": fill}}); 15];
            turns.push(native("Activate", 25, 2));
            if !seeded {
                turns.push(native("Close", 24, 4));
            }
            let callbacks = if seeded { 1 } else { 2 };
            let sample = json!({
                "alertQueueBefore": {"generation": 1, "revision": 8, "nodes": [
                    {"node": 12, "class": "SceneButton", "generation": 1},
                    {"node": 25, "class": "SceneButton", "generation": 2},
                    {"node": 24, "class": "UIView", "generation": 4},
                ]},
                "walk": [{}, {}, {
                    "alert": true, "alertQueueFill": 15, "alertActivateQueued": true,
                    "alertPostError": if seeded { "QueueFull" } else { "" },
                    "nativeTurns": turns,
                    "labels": [{"text": "Fill queue", "node": 12}, {"text": "Dismiss queue alert", "node": 25}],
                    "dialogCoverage": [{"node": 24, "controller": true}]
                }, {
                    "modal": false, "dialogCoverage": [],
                    "labels": [{"shown": true, "text": format!("Callbacks: {callbacks}, publications: 0")}]
                }]
            });
            assert!(alert_queue_findings(&sample, seeded, images).is_empty());
            for (turn, target) in [("Activate", 15), ("Close", 16)] {
                if seeded && turn == "Close" {
                    continue;
                }
                let mut stale = sample.clone();
                stale["walk"][QUEUE_ACTION_STEP]["nativeTurns"][target]["cause"]["Event"]
                    ["Native"]["target"]["generation"] = 1.into();
                assert!(
                    !alert_queue_findings(&stale, seeded, images).is_empty(),
                    "accepted a stale {turn} generation matching the session generation"
                );
            }
            let mut reordered = sample.clone();
            reordered["walk"][QUEUE_ACTION_STEP]["nativeTurns"]
                .as_array_mut()
                .unwrap()
                .swap(14, 15);
            assert!(
                !alert_queue_findings(&reordered, seeded, images).is_empty(),
                "accepted Activate ahead of a queued press"
            );
            let mut wrong_target = sample;
            wrong_target["walk"][QUEUE_ACTION_STEP]["nativeTurns"][15]["cause"]["Event"]
                ["Native"]["target"]["node"] = 26.into();
            assert!(
                !alert_queue_findings(&wrong_target, seeded, images).is_empty(),
                "accepted the wrong alert action"
            );
        }
    }
}

fn queue_order_matches(record: &Value, seeded: bool, images: bool) -> bool {
    let action = &record["walk"][QUEUE_ACTION_STEP];
    let [presses @ .., activate] = action["nativeTurns"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[])
    else {
        return false;
    };
    let (presses, activate, close) = if seeded {
        (presses, activate, None)
    } else {
        let [presses @ .., activation] = presses else {
            return false;
        };
        (presses, activation, Some(activate))
    };
    let before = &record["alertQueueBefore"];
    let Some(nodes) = before["nodes"].as_array() else {
        return false;
    };
    let target = |id: &Value| nodes.iter().find(|node| node["node"] == *id);
    let button = |name: &str| -> Option<&Value> {
        action["labels"].as_array()?.iter().find_map(|label| {
            if label["text"] != name {
                return None;
            }
            target(&label["node"]).filter(|node| node["class"] == "SceneButton")
        })
    };
    let (Some(fill), Some(dismiss), Some(generation), Some(revision)) = (
        button("Fill queue"),
        button("Dismiss queue alert"),
        before["generation"].as_u64(),
        before["revision"].as_u64(),
    ) else {
        return false;
    };
    let press = json!({"Press": {"node": fill["node"]}});
    let event = if images {
        press
    } else {
        json!({"Shown": {"revision": revision, "generation": generation, "input": press}})
    };
    let native = |turn: &Value, kind: &str, node: &Value| {
        let Some(node_generation) = node["generation"].as_u64() else {
            return false;
        };
        let event = &turn["cause"]["Event"]["Native"];
        turn["verdict"] == "Accepted"
            && event["kind"] == kind
            && event["target"]
                == json!({
                    "node": node["node"], "generation": node_generation, "revision": revision
                })
    };
    if presses.len() != 15
        || dismiss["generation"] == generation
        || !presses
            .iter()
            .all(|press| press["verdict"] == "Accepted" && press["cause"]["Event"] == event)
        || !native(activate, "Activate", dismiss)
    {
        return false;
    }
    close.is_none_or(|close| {
        let (Some(presented), Some(settled)) = (
            action["dialogCoverage"].as_array(),
            record["walk"][QUEUE_ACTION_STEP + 1]["dialogCoverage"].as_array(),
        ) else {
            return false;
        };
        let retired: Vec<_> = presented
            .iter()
            .filter(|dialog| {
                dialog["controller"] == true
                    && settled.iter().all(|kept| kept["node"] != dialog["node"])
            })
            .collect();
        matches!(retired.as_slice(), [dialog] if target(&dialog["node"]).is_some_and(|node| native(close, "Close", node)))
    })
}

fn alert_queue_findings(record: &Value, seeded: bool, images: bool) -> Vec<String> {
    let action = &record["walk"][QUEUE_ACTION_STEP];
    let settled = &record["walk"][QUEUE_ACTION_STEP + 1];
    let expected_label = if seeded {
        "Callbacks: 1, publications: 0"
    } else {
        "Callbacks: 2, publications: 0"
    };
    eprintln!(
        "one free slot, seeded={seeded}: filled {}, post {:?}, modal {}, {expected_label}",
        action["alertQueueFill"], action["alertPostError"], settled["modal"],
    );
    if action["alert"] != true
        || action["alertQueueFill"] != 15
        || action["alertActivateQueued"] != true
        || !queue_order_matches(record, seeded, images)
        || settled["modal"] != false
        || !label(settled, expected_label)
        || seeded
            != action["alertPostError"]
                .as_str()
                .is_some_and(|message| message.contains("QueueFull"))
    {
        vec![format!("one free slot, seeded={seeded}: {record}")]
    } else {
        vec![]
    }
}

fn stale_alert_findings(record: &Value) -> Vec<String> {
    let action = &record["walk"][1];
    let settled = &record["walk"][2];
    let witness = &action["alertReplacement"];
    let turns = action["nativeTurns"].as_array().unwrap();
    let close = &action["nativeTurns"][1]["cause"]["Event"]["Native"];
    let first = &action["nativeTurns"][0]["cause"]["Event"];
    eprintln!("stale alert action: {witness}; turns {turns:?}");
    if action["alert"] != true
        || witness["activateQueued"] != true
        || witness["actionReplaced"] != true
        || witness["dialogRetained"] != true
        || !witness["replacementRevision"]
            .as_u64()
            .zip(witness["captureRevision"].as_u64())
            .is_some_and(|(replacement, captured)| replacement > captured)
        || turns.len() != 2
        || !(first["Press"].is_object() || first["Shown"]["input"]["Press"].is_object())
        || turns[0]["verdict"] != "Accepted"
        || turns[1]["verdict"] != "Accepted"
        || close["kind"] != "Close"
        || close["target"]["node"] != witness["dialog"]
        || close["target"]["generation"] != witness["dialogGeneration"]
        || settled["modal"] != false
        || !label(settled, "Callbacks: 1, publications: 0")
        || !settled["dialogCoverage"]
            .as_array()
            .is_some_and(|rows| rows.iter().all(|row| row["node"] != witness["dialog"]))
    {
        vec![format!(
            "the stale alert action must drop while its dialog closes: {witness}, {turns:?}"
        )]
    } else {
        vec![]
    }
}

#[test]
#[ignore = "pops and repeats a native activation across UIKit publications"]
fn native_controls_remain_live_across_publications() -> Result<()> {
    build::prebuild(true)?;
    let run = invocation("retained-controls");
    let source = write_fixture(
        root().join(format!("target/native-callbacks/{run}/routes")),
        include_str!("navigation/retained_controls.contract"),
    )?;
    let dialogs = fixture(&run, 8, false)?;
    let mut device = Simulator::named(&run)?;
    let result = (|| -> Result<()> {
        let mut failures = Vec::new();
        for development in [true, false] {
            let product = build::build_app_from(
                Options {
                    simulator: true,
                    development,
                    reference: false,
                },
                &format!("phase-urls-{run}"),
                &source,
            )?;
            let record = read(&mut device, &product, "retained-controls", "control")?;
            let frames = &record["walk"];
            let pop = &frames[2]["nativeTurns"];
            if pop.as_array().map(Vec::len) != Some(1)
                || pop[0]["cause"]["Event"] != "Back"
                || pop[0]["verdict"] != "Accepted"
                || pop[0]["url"] != "/"
                || !label(&frames[2], "Detail route")
                || !label(&frames[2], "Publications: 1")
                || !label(&frames[3], "Home route")
            {
                failures.push(format!(
                    "development={development}: published detail did not pop to first: {pop}"
                ));
            }
            let product = build::build_app_from(
                Options {
                    simulator: true,
                    development,
                    reference: false,
                },
                &format!("native-callbacks-{run}"),
                &dialogs,
            )?;
            let repeated = read(&mut device, &product, "repeat-activate", "control")?;
            let frames = &repeated["walk"];
            let mut targets = Vec::new();
            for (step, settled) in [
                (1, "Callbacks: 1, publications: 0"),
                (3, "Callbacks: 2, publications: 0"),
            ] {
                let turns = &frames[step]["nativeTurns"];
                let event = &turns[0]["cause"]["Event"]["Native"];
                if turns.as_array().map(Vec::len) != Some(2)
                    || event["kind"] != "Activate"
                    || turns[0]["verdict"] != "Accepted"
                    || turns[1]["cause"]["Event"]["Native"]["kind"] != "Close"
                    || turns[1]["verdict"] != "Accepted"
                    || frames[step + 1]["modal"] != false
                    || !label(&frames[step + 1], settled)
                {
                    failures.push(format!("development={development}, step {step}: activation and Close did not settle: {turns}"));
                }
                targets.push(&event["target"]);
            }
            let (first, second) = (targets[0], targets[1]);
            if first["node"].is_null()
                || first["node"] != second["node"]
                || first["generation"].is_null()
                || first["generation"] != second["generation"]
                || !first["revision"]
                    .as_u64()
                    .zip(second["revision"].as_u64())
                    .is_some_and(|(a, b)| a < b)
            {
                failures.push(format!("development={development}: repeated activation requires one control across two revisions: {first} and {second}"));
            }
            eprintln!(
                "development={development}: Back {pop}; Activate targets {first} and {second}"
            );
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
        Ok(())
    })();
    let deleted = device.delete();
    result?;
    deleted
}

#[test]
#[ignore = "exercises UIKit dialog close on development and release simulator products"]
fn native_dialogs_close_after_dismissal_and_publication() -> Result<()> {
    build::prebuild(true)?;
    let run = invocation("native-dialogs");
    let mut device = Simulator::named(&run)?;
    let result = (|| -> Result<()> {
        let mut failures = Vec::new();
        for rows in [8, 64] {
            for images in [false, true] {
                let source = fixture(&run, rows, images)?;
                for development in [true, false] {
                    let product = build::build_app_from(
                        Options {
                            simulator: true,
                            development,
                            reference: false,
                        },
                        &format!("native-callbacks-{run}"),
                        &source,
                    )?;
                    let context =
                        format!("{rows} retained, images={images}, development={development}");
                    let started = std::time::Instant::now();
                    let record = read(&mut device, &product, "alert-queue", "control")?;
                    failures.extend(
                        alert_queue_findings(&record, false, images)
                            .into_iter()
                            .map(|why| format!("{context}: {why}")),
                    );
                    if development && rows == 8 && !images {
                        let record = read(
                            &mut device,
                            &product,
                            "alert-queue",
                            "alert-drops-full-close",
                        )?;
                        failures.extend(alert_queue_findings(&record, true, images));
                    }
                    let record = read(&mut device, &product, "alert-stale-action", "control")?;
                    failures.extend(stale_alert_findings(&record));
                    let record = read(&mut device, &product, "alert-abort", "control")?;
                    eprintln!(
                        "{context}: alert turns {}, walk {:?}",
                        record["walk"][1]["nativeTurns"],
                        started.elapsed()
                    );
                    failures.extend(
                        alert_close_findings(&record)
                            .into_iter()
                            .map(|why| format!("{context}: {why}")),
                    );
                    let record = read(&mut device, &product, "dialog-cycle", "control")?;
                    for (index, modal, state, content) in [
                        (
                            1,
                            true,
                            "Callbacks: 0, publications: 0",
                            Some("Sheet content: 0"),
                        ),
                        (2, false, "Callbacks: 1, publications: 0", None),
                        (4, false, "Callbacks: 2, publications: 0", None),
                        (
                            6,
                            true,
                            "Callbacks: 2, publications: 1",
                            Some("Sheet content: 0"),
                        ),
                        (7, false, "Callbacks: 3, publications: 1", None),
                        (
                            9,
                            true,
                            "Callbacks: 3, publications: 1",
                            Some("Sheet content: 1"),
                        ),
                        (10, false, "Callbacks: 4, publications: 1", None),
                    ] {
                        let frame = &record["walk"][index];
                        if frame["modal"] != modal
                            || !label(frame, state)
                            || content.is_some_and(|text| !label(frame, text))
                        {
                            failures.push(format!("{context}, sheet checkpoint {index}: {frame}"));
                        }
                    }
                    let request = read(&mut device, &product, "request-abort", "control")?;
                    failures.extend(
                        request_retry_findings("request-abort", &request)
                            .into_iter()
                            .map(|why| format!("{context}: {why}")),
                    );
                    if development && rows == 8 {
                        let seed = read(&mut device, &product, "alert-abort", "alert-skips-close")?;
                        let findings = alert_close_findings(&seed);
                        if findings.len() == 1
                            && findings[0]
                                .starts_with("UIKit dismissal must deliver one separate Close:")
                        {
                            eprintln!("alert-skips-close refused: {}", findings[0]);
                        } else {
                            failures.push(format!("{context}: alert-skips-close did not fail at delivery: {findings:?}"));
                        }
                    }
                }
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
        Ok(())
    })();
    let deleted = device.delete();
    result?;
    deleted
}

fn request_retry_findings(case: &str, record: &Value) -> Vec<String> {
    let (first, retry, first_turns) = if case == "request-drop" {
        (2, 5, 0)
    } else {
        (3, 5, 1)
    };
    let mut failures = Vec::new();
    for (index, turns, publications, presented) in
        [(first, first_turns, 0, true), (retry, 2, 2, false)]
    {
        let sample = &record["walk"][index]["nativeRequest"];
        eprintln!("{case} attempt {index}: {sample}");
        if sample["pending"] != false {
            failures.push(format!(
                "{case} attempt {index} kept its pending request: {sample}"
            ));
        }
        if sample["queued"] != true
            || sample["turns"] != turns
            || sample["publications"] != publications
            || sample["presentedBefore"] != true
            || sample["presented"] != presented
            || sample["priorDecision"] != 73
        {
            failures.push(format!(
                "{case} attempt {index} settled incorrectly: {sample}"
            ));
        }
    }
    let labels = &record["walk"][retry + 1]["labels"];
    if !labels.as_array().is_some_and(|labels| {
        labels
            .iter()
            .any(|label| label["text"] == "Callbacks: 2, publications: 0")
    }) {
        failures.push(format!(
            "{case}: accepted Cancel and Close must each run once: {labels}"
        ));
    }
    failures
}

fn findings(case: &str, record: &Value) -> Vec<String> {
    let step = &record["walk"][2];
    let Some(samples) = step["nativeCallbacks"].as_array() else {
        return vec![format!("missing native witness: {record}")];
    };
    if samples.len() != 4 {
        return vec![format!("expected four comparisons: {samples:?}")];
    }
    let mut failures = Vec::new();
    for (i, comparison) in ["identity", "revision", "generation", "previous"]
        .into_iter()
        .enumerate()
    {
        let sample = &samples[i];
        let admitted = comparison == "previous";
        let wanted_turns = u64::from(admitted);
        let wanted_url = match (case, admitted) {
            ("back", false) => "/detail",
            ("tab", true) => "/second",
            _ => "/",
        };
        let state = if admitted {
            sample["decision"] == 43
                && sample["error"] == ""
                && sample["allowed"] == 0
                && record["walk"][3]["labels"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|label| label["text"] == "Callbacks: 1, publications: 1")
        } else {
            sample["prior"] == sample["decision"]
                && sample["priorAllowed"] == sample["allowed"]
                && sample["error"] == "unknown native event; regenerate the scene table"
        };
        eprintln!(
            "{case} {comparison}: {} turns, {} publications in {} ms",
            sample["turns"], sample["publications"], sample["milliseconds"]
        );
        if sample["comparison"] != comparison
            || sample["accepted"] != true
            || sample["runAccepted"] != true
            || sample["ran"] != admitted
            || sample["turns"] != wanted_turns
            || sample["publications"] != wanted_turns
            || sample["url"] != wanted_url
            || sample["refusal"] != ""
            || !state
        {
            failures.push(format!("{case} {comparison} comparison: {sample}"));
        }
    }
    failures
}

#[test]
#[ignore = "runs captured native callbacks through development and release UIKit products"]
fn native_callbacks_match_their_publication() -> Result<()> {
    let only = match std::env::var("EXACT_TEST_NATIVE_CALLBACK_CASE") {
        Ok(case) if case == "tab" || case == "back" => Some(case),
        Err(std::env::VarError::NotPresent) => None,
        _ => {
            return Err(
                "set EXACT_TEST_NATIVE_CALLBACK_CASE to tab or back, or omit it for every case"
                    .into(),
            )
        }
    };
    build::prebuild(true)?;
    let run = invocation("native-callbacks");
    let mut device = Simulator::named(&run)?;
    let result = (|| -> Result<()> {
        let mut failures = Vec::new();
        for rows in [8, 64] {
            for images in [false, true]
                .into_iter()
                .filter(|images| only.as_deref() != Some("tab") || !images)
            {
                let source = fixture(&run, rows, images)?;
                for development in [true, false] {
                    eprintln!("{rows} retained, images={images}, development={development}");
                    let product = build::build_app_from(
                        Options {
                            simulator: true,
                            development,
                            reference: false,
                        },
                        &format!("native-callbacks-{run}"),
                        &source,
                    )?;
                    let single = [only.as_deref().unwrap_or_default()];
                    let cases: &[&str] = if only.is_some() {
                        &single
                    } else {
                        &["tab", "back", "activate", "close", "request"]
                    };
                    for &case in cases {
                        let observed =
                            findings(case, &read(&mut device, &product, case, "control")?);
                        eprintln!(
                            "{case}: {} native callback comparison failures",
                            observed.len()
                        );
                        failures.extend(observed);
                    }
                    if only.is_some() {
                        continue;
                    }
                    for case in ["request-drop", "request-abort"] {
                        let request = read(&mut device, &product, case, "control")?;
                        failures.extend(request_retry_findings(case, &request));
                        if development && rows == 8 {
                            let seed = "dialog-keeps-stale-request";
                            let request = read(&mut device, &product, case, seed)?;
                            let observed = request_retry_findings(case, &request);
                            if let Some(why) = observed
                                .iter()
                                .find(|why| why.contains("kept its pending request"))
                            {
                                eprintln!("{seed} refused: {why}");
                            } else {
                                failures.push(format!("{seed} escaped {case}: {observed:?}"));
                            }
                        }
                    }
                    let abort = read(&mut device, &product, "abort", "control")?;
                    let sample = &abort["walk"][0]["nativeAbort"];
                    let state = &abort["walk"][1];
                    eprintln!("native abort: {sample}");
                    if sample["runAccepted"] != false
                        || sample["turns"] != 1
                        || sample["publications"] != 0
                        || sample["prior"] != sample["decision"]
                        || !sample["error"]
                            .as_str()
                            .is_some_and(|error| error.contains("CommitRefused"))
                        || !state["labels"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|label| label["text"] == "Callbacks: 0, publications: 0")
                    {
                        failures.push(format!("native abort: {sample}; {state}"));
                    }
                    if development && rows == 8 {
                        for comparison in ["identity", "revision", "generation", "previous"] {
                            let seed = format!("native-ignores-{comparison}");
                            let record = read(&mut device, &product, "activate", &seed)?;
                            let rows = findings("activate", &record);
                            let reason = format!("activate {comparison} comparison:");
                            if let Some(refusal) = rows.iter().find(|row| row.starts_with(&reason))
                            {
                                eprintln!("{seed} refused: {refusal}");
                            } else {
                                failures.push(format!("{seed} escaped: {record}"));
                            }
                        }
                    }
                }
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
        Ok(())
    })();
    let deleted = device.delete();
    result?;
    deleted
}

#[path = "../../../session/ios/tests/support/shard_list.rs"]
mod shard_list;

#[test]
fn every_ignored_native_callback_is_scheduled() {
    shard_list::assert_ignored_shards(
        &root(),
        "cargo test -p exact-apple-tool --test native_callbacks",
        &[],
    );
}
