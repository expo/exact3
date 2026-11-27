use exact_apple_tool::{
    build::{self, Options, Product},
    root, run,
    simulator::Simulator,
    strings, Result,
};
use serde_json::{json, Value};
use std::{fs, time::Instant};

#[test]
fn completed_value_fixture_compiles() {
    let plan = contract::compile(include_str!("completed.contract")).unwrap();
    assert!(!exact_apple_tool::selection::native(&plan, "Image"));
    assert!(!exact_apple_tool::selection::native(&plan, "Svg"));
}

#[test]
#[ignore = "presents edited and settled values in release and development UIKit"]
fn both_readers_settle_at_the_acknowledged_revision() -> Result<()> {
    super::hourly::catalogue(true)?;
    let mut device = Simulator::named(&format!("completed-field-{}", std::process::id()))?;
    let result = check_products(&mut device);
    let deleted = device.delete();
    result?;
    deleted
}

fn publish_fixture(development: bool, labels: usize, submit: bool) -> Result<Product> {
    let dir = build::product_directory("completed-field-fixture");
    fs::create_dir_all(&dir).unwrap();
    fs::copy(root().join("apps/hello/app.json"), dir.join("app.json")).unwrap();
    let source = dir.join("app.contract");
    let mut fixture = include_str!("completed.contract").to_owned();
    if !submit {
        let binding = " submit=submit";
        assert_eq!(fixture.matches(binding).count(), 1);
        fixture = fixture.replacen(binding, "", 1);
    }
    for label in 0..labels {
        fixture.push_str(&format!("          text \"Retained {label}\"\n"));
    }
    fs::write(&source, fixture).unwrap();
    build::build_app_from(
        Options {
            simulator: true,
            development,
            reference: false,
        },
        "phase-field-completed",
        &source,
    )
}

fn check_products(device: &mut Simulator) -> Result<()> {
    for development in [false, true] {
        for (labels, submit) in [(1, true), (8, true), (1, false), (8, false)] {
            let product = publish_fixture(development, labels, submit)?;
            let start = Instant::now();
            let cases = if !submit {
                &[Case::PlainReturn, Case::StaleGeneration][..]
            } else {
                &[
                    Case::Blur,
                    Case::Burst,
                    Case::Return,
                    Case::UndeliveredReturn,
                    Case::Revert,
                    Case::Marked,
                    Case::Assign,
                    Case::Cancel,
                    Case::Retire,
                    Case::SecureAssignment,
                    Case::Normalise,
                    Case::Refocus,
                    Case::DoubleSubmit,
                    Case::ReadonlyReturn,
                    Case::IdleBlur,
                    Case::SecureStart,
                ][..]
            };
            for &case in cases {
                let started = Instant::now();
                let row = walk(device, &product, case, "")?;
                check(case, &row, development).map_err(|e| {
                    format!("{case:?}, development={development}, labels={labels}: {e}\n{row}")
                })?;
                if development {
                    let steps = row["walk"].as_array().unwrap();
                    eprintln!(
                        "UIKit {case:?}, {labels} retained labels: {} runs, {} takes, {} drains, {:.2}s",
                        work(steps, "input-turn"),
                        work(steps, "publication-attempt"),
                        work(steps, "field-completion"),
                        started.elapsed().as_secs_f64()
                    );
                }
                if matches!(case, Case::Blur) {
                    let final_step = row["walk"].as_array().unwrap().last().unwrap();
                    eprintln!(
                        "UIKit blur development={development}, {labels} retained labels: {} ms, {}",
                        final_step["milliseconds"], final_step["work"]
                    );
                }
            }
            eprintln!("UIKit completed field development={development}, submit={submit}, {labels} retained labels: {} schedules, {:?}",
                      cases.len(), start.elapsed());
            if submit && labels == 1 {
                for seed in ["omit", "capture", "each-edit"] {
                    if seed == "capture" && !development {
                        continue;
                    }
                    let row = walk(device, &product, Case::Blur, seed)?;
                    let reason = check(Case::Blur, &row, development)
                        .expect_err("the seeded field delivery must fail");
                    let expected = match seed {
                        "capture" => {
                            assert_eq!(row["walk"][2]["completionCaptureSeed"], true);
                            "capture disclosed"
                        }
                        "each-edit" => "Change ran before blur",
                        _ => "missing Change: Secret!",
                    };
                    assert_eq!(reason, expected, "seed {seed}: {row}");
                    eprintln!("UIKit completed field {seed} seed refused at {reason}");
                }
                if development {
                    let row = walk(device, &product, Case::SecureAssignment, "capture")?;
                    assert_eq!(row["walk"][6]["completionCaptureSeed"], true);
                    assert_eq!(
                        check(Case::SecureAssignment, &row, development),
                        Err("secure composition disclosed by Change")
                    );
                    eprintln!("secure composition capture seed refused at Change disclosure");
                }
            }
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug)]
enum Case {
    Blur,
    Burst,
    Return,
    UndeliveredReturn,
    PlainReturn,
    Revert,
    Marked,
    Assign,
    Cancel,
    Retire,
    SecureAssignment,
    Normalise,
    Refocus,
    DoubleSubmit,
    ReadonlyReturn,
    IdleBlur,
    SecureStart,
    StaleGeneration,
}

fn walk(device: &mut Simulator, product: &Product, case: Case, seed: &str) -> Result<Value> {
    use Case::*;
    let mut steps = if matches!(case, SecureAssignment) {
        vec![
            json!({"focus":"Edit"}),
            json!({"compose-undelivered":"Marked", "replace-composition":"yes", "deliver-marked":"yes"}),
            json!({"press":"Assign"}),
            json!({"press":"Reveal"}),
            json!({"compose-undelivered":"Final candidate"}),
            json!({"commit-marked":"yes"}),
            json!({"complete-field":"yes", "completion-seed": seed}),
        ]
    } else if matches!(case, Normalise) {
        vec![
            json!({"press":"Reveal"}),
            json!({"edit":"First", "complete-before-ack":"yes", "edit-before-ack":"Raw"}),
        ]
    } else if matches!(case, Refocus) {
        vec![
            json!({"press":"Reveal"}),
            json!({"edit":"First", "complete-before-ack":"yes", "refocus-before-ack":"yes"}),
            json!({"edit":"Second"}),
            json!({"complete-field":"yes"}),
        ]
    } else if matches!(case, IdleBlur) {
        vec![json!({"focus":"Edit"}), json!({"complete-field":"yes"})]
    } else if matches!(case, SecureStart) {
        vec![
            json!({"focus":"Edit"}),
            json!({"press":"Reveal"}),
            json!({"edit":"First revealed"}),
            json!({"complete-field":"yes"}),
            json!({"edit":"Second revealed"}),
            json!({"complete-field":"yes"}),
        ]
    } else if matches!(case, Blur) {
        vec![
            json!({"edit":"Secret", "completion-seed": seed}),
            json!({"press":"Reveal"}),
            json!({"edit":"Secret!", "complete-before-ack":"yes", "completion-seed":seed, "field-turns":"yes"}),
        ]
    } else {
        let mut steps = vec![json!({"press":"Reveal"})];
        if matches!(case, Marked | Assign | Cancel | Retire) {
            steps.extend([
                json!({"compose-undelivered":"Typed", "replace-composition":"yes", "deliver-marked":"yes"}),
                json!({"keyboard-return":"Edit"}),
            ]);
            match case {
                Marked => steps.push(json!({"compose-undelivered":"Final", "commit-marked":"yes", "reconcile-selection":"yes"})),
                Assign | Cancel => steps.extend([
                    json!({"press": if matches!(case, Assign) { "Assign" } else { "Disable" }}),
                    json!({"unmark":"yes", "reconcile-selection":"yes", "complete-field":"yes"}),
                ]),
                Retire => steps.push(json!({"press":"Remove"})),
                _ => unreachable!(),
            }
        } else if matches!(case, Burst) {
            steps.extend([
                json!({"focus":"Edit"}),
                json!({"edits":"A,AB"}),
                json!({"complete-field":"yes"}),
            ]);
        } else {
            steps.push(json!({"edit":"Typed"}));
            steps.extend(match case {
                Return => vec![
                    json!({"keyboard-return":"Edit"}),
                    json!({"keyboard-return":"Edit"}),
                    json!({"complete-field":"yes", "field-turns":"yes"}),
                ],
                PlainReturn => vec![
                    json!({"keyboard-return":"Edit"}),
                    json!({"keyboard-return":"Edit"}),
                    json!({"edit":"More"}),
                    json!({"complete-field":"yes"}),
                ],
                UndeliveredReturn => vec![json!({"undelivered":"Final", "keyboard-return":"Edit"})],
                DoubleSubmit => vec![json!({"keyboard-return":"Edit", "repeat-return":"yes"})],
                ReadonlyReturn => vec![
                    json!({"press":"Read only"}),
                    json!({"keyboard-return":"Edit"}),
                ],
                StaleGeneration => vec![
                    json!({"expire-field-draft":"yes", "keyboard-return":"Edit"}),
                    json!({"edit":"Current"}),
                    json!({"complete-field":"yes"}),
                ],
                Revert => vec![
                    json!({"edit":"Start"}),
                    json!({"complete-field":"yes", "field-turns":"yes"}),
                ],
                _ => unreachable!(),
            });
        }
        steps
    };
    for step in &mut steps {
        step["field-turns"] = json!("yes");
    }
    fs::write(
        product.bundle.join("walk.json"),
        serde_json::to_vec(&steps).unwrap(),
    )
    .unwrap();
    run(
        "codesign",
        &strings(&["--force", "--sign", "-", product.bundle.to_str().unwrap()]),
    )?;
    device.install(product)?;
    let filename = format!(
        "completed-{}.json",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let pid = device.start(
        product,
        &[
            "--tree",
            &filename,
            "--navigation-walk",
            "walk.json",
            "--url",
            "/",
        ],
    )?;
    let result = (|| {
        let documents = device.documents(product)?;
        for index in 0..steps.len() {
            let checkpoint = format!("{filename}.{index}");
            let report = device.tree_in(&documents, &checkpoint, pid)?;
            assert_eq!(report["walk"].as_array().unwrap().len(), index + 1);
            fs::write(documents.join(format!("{checkpoint}.advance")), b"").unwrap();
        }
        device.tree_in(&documents, &filename, pid)
    })();
    device.stop(pid)?;
    result
}

fn visible(row: &Value, label: &str) -> bool {
    row["labels"]
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["shown"] == true && item["text"] == label)
}

fn work(rows: &[Value], counter: &str) -> u64 {
    rows.iter()
        .skip(1)
        .map(|row| row["work"][counter].as_u64().unwrap_or(0))
        .sum()
}

fn exposes_text(turn: &Value, sample: &str) -> bool {
    let bytes = sample
        .bytes()
        .map(|byte| byte.to_string())
        .collect::<Vec<_>>()
        .join(",");
    ["cause", "writes"].iter().any(|key| {
        let text = turn[*key].to_string();
        text.contains(sample) || text.contains(&bytes)
    })
}

fn check(case: Case, report: &Value, development: bool) -> std::result::Result<(), &'static str> {
    use Case::*;
    let rows = report["walk"].as_array().unwrap();
    let end = rows.last().unwrap();
    if rows.iter().any(|row| row["refusal"] != "") {
        return Err("unexpected refusal");
    }
    if !visible(&rows[0], "Input: Start (0)") || !visible(&rows[0], "Change: (0)") {
        return Err("cold field disagrees");
    }
    let (input, change) = match case {
        Blur => {
            if !visible(&rows[2], "Change: (0)") {
                return Err("Change ran before blur");
            }
            if !visible(&rows[2], "Input: Secret (1)") {
                return Err("Input must precede Change");
            }
            if rows[2]["completionInFlight"].as_u64().is_none() {
                return Err("blur did not occur between take and acknowledgement");
            }
            ("Input: Secret! (2)", "Change: Secret! (1)")
        }
        Burst => ("Input: AB (2)", "Change: AB (1)"),
        Return => {
            if !visible(&rows[3], "Submit: Typed") {
                return Err("Submit did not follow Change");
            }
            ("Input: Typed (1)", "Change: Typed (1)")
        }
        PlainReturn => {
            if rows[2]["keepsUIKitReturn"] != true || rows[3]["keepsUIKitReturn"] != true {
                return Err("Return without Submit changed UIKit's default");
            }
            if !visible(&rows[3], "Change: Typed (1)")
                || !visible(&rows[4], "Change: Typed (1)")
                || !visible(&rows[5], "Change: Typed (1)")
                || !visible(end, "Submits: 0")
            {
                return Err("Return must settle once before the next edit");
            }
            ("Input: More (2)", "Change: More (2)")
        }
        UndeliveredReturn => {
            if !visible(end, "Submit: Final") {
                return Err("Submit did not see the last editor value");
            }
            ("Input: Final (2)", "Change: Final (1)")
        }
        Revert => ("Input: Start (2)", "Change: (0)"),
        Marked => {
            if rows[2]["edit"]["marked"] != true || !visible(&rows[3], "Change: (0)") {
                return Err("marked Return completed prematurely");
            }
            if !visible(end, "Submit: Final") {
                return Err("marked Return did not finish");
            }
            ("Input: Final (2)", "Change: Final (1)")
        }
        Assign => ("Input: Assigned (1)", "Change: (0)"),
        Cancel | Retire => ("Input: Typed (1)", "Change: (0)"),
        SecureAssignment => {
            if rows[2]["edit"]["secure"] != true
                || rows[3]["edit"]["marked"] != true
                || rows[4]["edit"]["secure"] != false
                || rows[5]["edit"]["marked"] != true
                || rows[5]["committedBuffer"] != "Final candidate"
                || !visible(&rows[3], "Input: Assigned (1)")
            {
                return Err("assignment and reveal need a live marked range");
            }
            ("Input: Final candidate (2)", "Change: Final candidate (1)")
        }
        Normalise => {
            if rows[1]["completionInFlight"].as_u64().is_none()
                || rows[1]["secondEditRanBeforeAck"] != true
                || end["edit"]["text"] != "Normalised"
            {
                return Err("both edits must run before the held acknowledgement and publish the replacement");
            }
            if !visible(end, "Change: (0)") {
                return Err("Change used the editor text before the authoritative assignment");
            }
            ("Input: Normalised (2)", "Change: (0)")
        }
        Refocus => {
            if rows[1]["completionInFlight"].as_u64().is_none()
                || rows[1]["refocusedBeforeAck"] != true
                || rows[2]["edit"]["focused"] != true
            {
                return Err("the same editor must refocus before the first acknowledgement");
            }
            if !visible(&rows[2], "Change: First (1)") {
                return Err("refocus erased the earlier blur");
            }
            if rows[2]["refocusedDraftRetained"] != true {
                return Err("the earlier blur cleared the refocused draft");
            }
            ("Input: Second (2)", "Change: Second (2)")
        }
        DoubleSubmit => {
            if !visible(end, "Submits: 2") || !visible(end, "Submit: Typed") {
                return Err("two Returns must deliver two Submits after Change");
            }
            ("Input: Typed (1)", "Change: Typed (1)")
        }
        ReadonlyReturn => {
            if rows[3]["edit"]["focused"] != true
                || rows[3]["edit"]["enabled"] != true
                || rows[3]["editReadonly"] != true
            {
                return Err("Return needs an enabled readonly editor that stayed focused");
            }
            if !visible(end, "Submits: 1") {
                return Err("readonly Return consumed Submit");
            }
            ("Input: Typed (1)", "Change: (0)")
        }
        IdleBlur => {
            if rows[1]["edit"]["focused"] != true || end["edit"]["focused"] != false {
                return Err("quiet blur needs a real focus and resign transition");
            }
            ("Input: Start (0)", "Change: (0)")
        }
        SecureStart => {
            if rows[1]["edit"]["focused"] != true
                || rows[1]["edit"]["secure"] != true
                || rows[2]["edit"]["focused"] != true
                || rows[2]["edit"]["secure"] != false
                || !visible(&rows[2], "Input: Start (0)")
                || !visible(&rows[4], "Change: First revealed (1)")
            {
                return Err("secure starting text must be read before the first revealed edit");
            }
            ("Input: Second revealed (2)", "Change: Second revealed (2)")
        }
        StaleGeneration => {
            if rows[2]["staleDraftGeneration"].as_u64().is_none()
                || rows[2]["staleDraftGeneration"] == rows[2]["editGeneration"]
                || rows[3]["edit"]["focused"] != true
                || !visible(&rows[3], "Change: (0)")
            {
                return Err("a stale draft must be refused while the same editor stays focused");
            }
            if !visible(end, "Change: Current (1)") {
                return Err("the next edit kept the stale owner");
            }
            ("Input: Current (2)", "Change: Current (1)")
        }
    };
    if matches!(case, Assign | Cancel | Retire)
        && (rows[2]["edit"]["marked"] != true || !visible(end, "Submit:"))
    {
        return Err("an interrupted marked Return was delivered");
    }
    if !visible(end, input) {
        return Err("incorrect Input count or value");
    }
    if !visible(end, change) {
        return Err(if matches!(case, Blur) {
            "missing Change: Secret!"
        } else {
            "incorrect Change count or value"
        });
    }
    if development {
        let request_bound = match case {
            Return | PlainReturn => 3,
            Refocus | SecureStart | StaleGeneration => 2,
            Assign | Cancel | Retire => 0,
            _ => 1,
        };
        if work(rows, "field-completion") > request_bound {
            return Err("more than one drain per completion request");
        }
        // Each posted turn can take once and follow up once after acknowledgement.
        let turn_bound = match case {
            IdleBlur => 0,
            Revert | Assign | Cancel | Retire | Normalise => 3,
            Blur | Burst | ReadonlyReturn | StaleGeneration => 4,
            Return | UndeliveredReturn | PlainReturn | Marked | SecureAssignment | Refocus
            | DoubleSubmit | SecureStart => 5,
        };
        if work(rows, "input-turn") > turn_bound {
            return Err("too many turns for the scheduled inputs");
        }
        if work(rows, "publication-attempt") > 2 * turn_bound + 2 {
            return Err("too many take attempts for the scheduled turns and viewport");
        }
        let turns = end["fieldTurns"].as_array().unwrap();
        let completed: Vec<_> = turns
            .iter()
            .filter(|turn| {
                let record = &turn["cause"]["Event"]["Observed"]["record"];
                record["phase"] == exact_scene::Phase::Completed as u32
                    && record["kind"] == exact_scene::Observed::Value as u32
            })
            .collect();
        let count = match case {
            Blur | Burst | Return | UndeliveredReturn | Marked | SecureAssignment
            | DoubleSubmit | StaleGeneration => 1,
            Refocus | PlainReturn | SecureStart => 2,
            _ => 0,
        };
        if completed.len() != count {
            return Err("incorrect completion turn count");
        }
        if matches!(case, StaleGeneration)
            && completed[0]["cause"]["Event"]["Observed"]["record"]["node_generation"]
                != end["editGeneration"]
        {
            return Err("the fresh completion must name the current generation");
        }
        if matches!(case, Blur) {
            if end["work"]["field-completion"] != 1
                || end["work"]["input-turn"] != 2
                || !end["work"]["publication-attempt"]
                    .as_u64()
                    .is_some_and(|count| count <= 4)
            {
                return Err("completion exceeded the host work bound");
            }
            let completion = completed[0];
            let record = &completion["cause"]["Event"]["Observed"]["record"];
            if record["revision"] != rows[2]["completionInFlight"] {
                return Err("incorrect completion revision");
            }
            let value = &completion["cause"]["Event"]["Observed"]["value"];
            if !value.as_array().is_some_and(Vec::is_empty)
                || completion["writes"].to_string().contains("Secret!")
            {
                return Err("capture disclosed");
            }
            if completion["verdict"] != "Accepted" {
                return Err("completion was not accepted");
            }
        }
        if matches!(case, SecureAssignment | SecureStart) {
            let edits: Vec<_> = turns
                .iter()
                .filter(|turn| {
                    let event = &turn["cause"]["Event"];
                    event.get("Text").is_some() || event["Shown"]["input"].get("Text").is_some()
                })
                .collect();
            if edits.len() != 2 || edits[1]["verdict"] != "Accepted" {
                return Err("secure composition did not deliver Input");
            }
            if matches!(case, SecureAssignment) {
                if exposes_text(edits[1], "Final candidate") {
                    return Err("secure composition disclosed by Input");
                }
                if exposes_text(completed[0], "Final candidate") {
                    return Err("secure composition disclosed by Change");
                }
            } else if !exposes_text(edits[0], "First revealed")
                || exposes_text(completed[0], "First revealed")
                || !completed[0]["cause"]["Event"]["Observed"]["value"]
                    .as_array()
                    .is_some_and(Vec::is_empty)
                || !exposes_text(completed[1], "Second revealed")
            {
                return Err("the capture must distinguish a secure start from a revealed start");
            }
        }
        if matches!(case, DoubleSubmit) {
            let ordered: Vec<_> = turns
                .iter()
                .filter(|turn| turn["cause"]["Event"].get("Submit").is_some())
                .collect();
            let [first, second] = ordered.as_slice() else {
                return Err("expected two Submit turns");
            };
            if first["verdict"] != "Accepted"
                || second["verdict"] != "Accepted"
                || !(completed[0]["index"].as_u64() < first["index"].as_u64()
                    && first["index"].as_u64() < second["index"].as_u64())
            {
                return Err("Submit turns must follow Change in Return order");
            }
        }
    }
    Ok(())
}
