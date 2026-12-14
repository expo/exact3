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
#[ignore = "moves UIKit focus in release and development, with and without images"]
fn ordinary_uikit_field_delivers_authored_focus_and_blur() -> Result<()> {
    let mut device = Simulator::named(&format!("field-focus-{}", std::process::id()))?;
    let result = (|| -> Result<()> {
        for image in [false, true] {
            let mut source = String::from(
                r#"routes nav:
  home "/"
  notfound

component App:
  state edges = 0
  action enter:
    edges = edges + 1
  action leave:
    edges = edges + 10
  view:
    main display="flex" navigationKey=`${top(nav).id}` width="100%" height="100%":
      for entry in stack(nav) key=entry.id:
        column navigationKey=`${entry.id}` width="100%" height="100%":
          input focus=enter blur=leave aria-label="Edit"
          input aria-label="Other"
          text `Edges: ${edges}`
"#,
            );
            if image {
                source.push_str("          image \"symbol:star\" aria-label=\"Star\"\n");
            }
            let plan = contract::compile(&source).unwrap();
            assert_eq!(exact_apple_tool::selection::native(&plan, "Image"), image);
            let path = field_source("focus", &source);
            for development in [false, true] {
                let product = build::build_app_core_from(
                    Options {
                        simulator: true,
                        development,
                        reference: false,
                    },
                    "phase-field-focus",
                    &path,
                )?;
                let steps = ["Edit", "Edit", "Other", "Edit"].map(|field| json!({"focus":field}));
                let report = walk_steps(&mut device, &product, steps.into(), "")?;
                for (i, value) in [0, 1, 1, 11, 12].into_iter().enumerate() {
                    let step = &report["walk"][i];
                    if step["refusal"] != ""
                        || step["edit"]["focused"] != matches!(i, 1 | 2 | 4)
                        || !visible(step, &format!("Edges: {value}"))
                    {
                        return Err(format!(
                            "focus step {i}, image={image}, development={development}: {step}"
                        )
                        .into());
                    }
                }
                if development {
                    let dropped = walk_steps(
                        &mut device,
                        &product,
                        vec![json!({"focus":"Edit"})],
                        "field-drops-authored-focus",
                    )?;
                    let step = &dropped["walk"][1];
                    if step["edit"]["focused"] != true
                        || step["refusal"] != ""
                        || !visible(step, "Edges: 0")
                    {
                        return Err(format!("focus seed, image={image}: {step}").into());
                    }
                }
            }
        }
        Ok(())
    })();
    let deleted = device.delete();
    result?;
    deleted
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

#[test]
#[ignore = "presents a secure Return that reveals the field during Input"]
fn secure_return_keeps_its_capture_type() -> Result<()> {
    check_rare(Case::SecureReturn)
}

#[test]
#[ignore = "presents Return during a marked UIKit edit"]
fn marked_return_allows_uikit_to_commit() -> Result<()> {
    check_rare(Case::Marked)
}

#[test]
#[ignore = "presents Return and a later edit before UIKit acknowledges Input"]
fn return_and_later_blur_settle_separately() -> Result<()> {
    check_rare(Case::ReturnThenEdit)
}

#[test]
#[ignore = "presents a bound replacement behind an unrelated UIKit acknowledgement"]
fn blur_waits_for_the_replacement_publication() -> Result<()> {
    check_rare(Case::WaitingAssignment)
}

#[test]
#[ignore = "fires a captured UIKit clock after Return posts Change"]
fn a_clock_can_run_the_pending_return_completion() -> Result<()> {
    check_rare(Case::WakeReturn)
}

#[test]
#[ignore = "makes an enabled UIKit editor read-only after Return queues"]
fn pending_return_still_submits_when_the_field_becomes_readonly() -> Result<()> {
    check_rare(Case::PendingReadonly)
}

#[test]
#[ignore = "queues unchanged UIKit Return from an older field generation"]
fn unchanged_return_requires_its_captured_generation() -> Result<()> {
    check_rare(Case::StaleReturn)
}

#[test]
#[ignore = "settles two UIKit fields with and without an outstanding edit"]
fn an_outstanding_edit_leaves_other_fields_free_to_settle() -> Result<()> {
    check_rare(Case::OtherFieldWaits)
}

fn check_rare(case: Case) -> Result<()> {
    super::hourly::catalogue(true)?;
    let mut device = Simulator::named(&format!("completed-field-{}", std::process::id()))?;
    let result = (|| -> Result<()> {
        for development in [true, false] {
            for labels in [1, 8] {
                let two_fields = matches!(case, Case::OtherFieldWaits);
                let cases: &[_] = if two_fields {
                    &[Case::OtherFieldWaits, Case::BothFieldsReady]
                } else {
                    std::slice::from_ref(&case)
                };
                let started = Instant::now();
                let product = publish_fixture(
                    development,
                    labels,
                    true,
                    matches!(case, Case::WakeReturn),
                    two_fields,
                )?;
                for &case in cases {
                    let row = walk(&mut device, &product, case, "")?;
                    check(case, &row, development).map_err(|e| {
                        format!("{case:?}, development={development}, labels={labels}: {e}\n{row}")
                    })?;
                    let steps = row["walk"].as_array().unwrap();
                    eprintln!(
                        "UIKit {case:?}, development={development}, {labels} retained labels: {} runs, {} takes, {} drains, {} ready checks, {:.2}s",
                        work(steps, "input-turn"),
                        work(steps, "publication-attempt"),
                        work(steps, "field-completion"),
                        work(steps, "field-completion-check"),
                        started.elapsed().as_secs_f64()
                    );
                }
            }
        }
        Ok(())
    })();
    let deleted = device.delete();
    result?;
    deleted
}

#[test]
fn generated_completion_variants_compile_without_a_simulator() {
    for (submit, clock, two_fields) in [
        (false, false, false),
        (true, true, false),
        (true, false, true),
    ] {
        contract::compile(&completion_source(1, submit, clock, two_fields)).unwrap();
    }
}

fn completion_source(labels: usize, submit: bool, clock: bool, two_fields: bool) -> String {
    let mut fixture = include_str!("completed.contract").to_owned();
    if !submit {
        let binding = "              submit=submit\n";
        assert_eq!(fixture.matches(binding).count(), 1);
        fixture = fixture.replacen(binding, "", 1);
    }
    if clock {
        let view = "  view:\n";
        assert_eq!(fixture.matches(view).count(), 1);
        fixture = fixture.replacen(
            view,
            concat!(
                "  state ticking = false\n",
                "  state ticks = 0\n",
                "  action arm:\n    ticking = true\n",
                "  action tick:\n    ticks = ticks + 1\n    ticking = false\n",
                "  task wake when ticking:\n    after(30000, tick)\n",
                "  view:\n",
            ),
            1,
        );
        fixture.push_str(concat!(
            "          button press=arm aria-label=\"Arm clock\":\n",
            "            text \"Arm clock\"\n",
            "          text `Clock: ${ticks}`\n",
        ));
    }
    if two_fields {
        let view = "  view:\n";
        assert_eq!(fixture.matches(view).count(), 1);
        fixture = fixture.replacen(
            view,
            concat!(
                "  state other = \"Other start\"\n",
                "  state otherChanged = \"\"\n",
                "  state fieldOrder = \"\"\n",
                "  action editOther(text: string):\n    other = text\n",
                "  action changeOther(text: string):\n    otherChanged = text\n",
                "    fieldOrder = fieldOrder + \"B\"\n",
                "  view:\n",
            ),
            1,
        );
        let increment = "    changes = changes + 1\n";
        assert_eq!(fixture.matches(increment).count(), 1);
        fixture = fixture.replacen(
            increment,
            concat!(
                "    changes = changes + 1\n",
                "    fieldOrder = fieldOrder + \"A\"\n",
            ),
            1,
        );
        fixture.push_str(concat!(
            "          input value=other input=editOther change=changeOther aria-label=\"Other\"\n",
            "          text `Other Input: ${other}`\n",
            "          text `Other Change: ${otherChanged}`\n",
            "          text `Field order: ${fieldOrder}`\n",
        ));
    }
    for label in 0..labels {
        fixture.push_str(&format!("          text \"Retained {label}\"\n"));
    }
    fixture
}

fn publish_fixture(
    development: bool,
    labels: usize,
    submit: bool,
    clock: bool,
    two_fields: bool,
) -> Result<Product> {
    let fixture = completion_source(labels, submit, clock, two_fields);
    build::build_app_from(
        Options {
            simulator: true,
            development,
            reference: false,
        },
        "phase-field-completed",
        &field_source("completed", &fixture),
    )
}

fn field_source(name: &str, fixture: &str) -> std::path::PathBuf {
    let dir = build::product_directory(&format!("{name}-field-fixture"));
    fs::create_dir_all(&dir).unwrap();
    fs::copy(root().join("apps/hello/app.json"), dir.join("app.json")).unwrap();
    let source = dir.join("app.contract");
    fs::write(&source, fixture).unwrap();
    source
}

fn check_products(device: &mut Simulator) -> Result<()> {
    for development in [true, false] {
        for (labels, submit) in [(1, true), (8, true), (1, false), (8, false)] {
            let product = publish_fixture(development, labels, submit, false, false)?;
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
    ReturnThenEdit,
    WaitingAssignment,
    WakeReturn,
    PendingReadonly,
    StaleReturn,
    OtherFieldWaits,
    BothFieldsReady,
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
    SecureReturn,
    StaleGeneration,
}

fn walk(device: &mut Simulator, product: &Product, case: Case, seed: &str) -> Result<Value> {
    use Case::*;
    let steps = if matches!(case, SecureAssignment) {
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
    } else if matches!(case, ReturnThenEdit) {
        vec![
            json!({"press":"Reveal"}),
            json!({"edit":"A", "return-before-ack":"yes", "edit-before-ack":"AB"}),
        ]
    } else if matches!(case, WaitingAssignment) {
        vec![
            json!({"press":"Reveal"}),
            json!({"edit":"Typed"}),
            json!({"press":"Publish", "press-before-ack":"Assign"}),
        ]
    } else if matches!(case, WakeReturn) {
        vec![
            json!({"press":"Reveal"}),
            json!({"press":"Arm clock"}),
            json!({"edit":"Typed"}),
            json!({"keyboard-return":"Edit", "wake-after-return":"yes"}),
            json!({"complete-field":"yes"}),
        ]
    } else if matches!(case, PendingReadonly) {
        vec![
            json!({"press":"Reveal"}),
            json!({"edit":"Typed"}),
            json!({"press":"Publish", "press-before-ack":"Read only", "return-before-waiting-press":"yes"}),
        ]
    } else if matches!(case, StaleReturn) {
        let mut revision = serde_json::to_value(exact_scene::Revision::default()).unwrap();
        let schema: Value =
            serde_json::from_str(include_str!("../../../../scene/tables/scene.json")).unwrap();
        for table in schema["tables"].as_array().unwrap() {
            if table["feature"] == "native" {
                revision[table["rows"].as_str().unwrap()] = json!([]);
            }
        }
        vec![
            json!({"press":"Reveal"}),
            json!({"focus":"Edit"}),
            json!({"keyboard-return":"Edit", "older-return-generation":revision.to_string()}),
            json!({"keyboard-return":"Edit"}),
        ]
    } else if matches!(case, OtherFieldWaits | BothFieldsReady) {
        let mut returns = json!({"keyboard-return":"Edit", "return-other-field":"Other"});
        if matches!(case, OtherFieldWaits) {
            returns["hold-first-field"] = json!("yes");
        } else {
            returns["second-return-buffer"] = json!("AB");
        }
        vec![
            json!({"press":"Reveal"}),
            json!({"edit":"A"}),
            json!({"editor":"Other", "edits":"B"}),
            returns,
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
    } else if matches!(case, SecureReturn) {
        vec![
            json!({"press":"Reveal"}),
            json!({"focus":"Edit"}),
            json!({"press":"Conceal"}),
            json!({"undelivered":"Private Return", "keyboard-return":"Edit"}),
        ]
    } else if matches!(case, Blur) {
        vec![
            json!({"edit":"Secret", "completion-seed": seed}),
            json!({"press":"Reveal"}),
            json!({"edit":"Secret!", "complete-before-ack":"yes", "completion-seed":seed, "field-turns":"yes"}),
        ]
    } else {
        let mut steps = vec![json!({"press":"Reveal"})];
        if matches!(case, Marked) {
            steps.extend([
                json!({"compose-undelivered":"Typed", "replace-composition":"yes", "deliver-marked":"yes"}),
                json!({"compose-undelivered":"Final"}),
                json!({"keyboard-return":"Edit", "commit-default-return":"yes"}),
            ]);
        } else if matches!(case, Assign | Cancel | Retire) {
            steps.extend([
                json!({"compose-undelivered":"Typed", "replace-composition":"yes", "deliver-marked":"yes"}),
                json!({"keyboard-return":"Edit"}),
            ]);
            match case {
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
    walk_steps(device, product, steps, "")
}

fn walk_steps(
    device: &mut Simulator,
    product: &Product,
    mut steps: Vec<Value>,
    seed: &str,
) -> Result<Value> {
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
            "--applier-seed",
            seed,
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

// A secure keyboard can dismiss and reopen within one walk step. Count the
// height transitions at resize time and bound each by one take and one follow-up.
fn within_take_budget(rows: &[Value], turns: u64) -> bool {
    let resizes = work(rows, "field-viewport-resize");
    work(rows, "publication-attempt") <= 2 * (turns + resizes)
}

#[test]
fn only_a_measured_resize_allows_an_extra_take_and_acknowledgement() {
    let fits = |resizes: u64, takes: u64| {
        let step = json!({"work":{"field-viewport-resize":resizes,"publication-attempt":takes}});
        within_take_budget(&[Value::Null, step], 1)
    };
    assert!(fits(0, 2));
    assert!(!fits(0, 3));
    assert!(fits(1, 4));
    assert!(!fits(1, 5));
    assert!(fits(2, 6));
    assert!(!fits(2, 7));
    // A refocus step shows, dismisses and shows the keyboard again.
    assert!(fits(3, 8));
    assert!(!fits(3, 9));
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
            if rows[2]["edit"]["marked"] != true
                || rows[3]["edit"]["marked"] != true
                || !visible(&rows[3], "Change: (0)")
            {
                return Err("the candidate must still be marked at Return");
            }
            if rows[3]["keepsUIKitReturn"] != true {
                return Err("marked Return suppressed UIKit's default");
            }
            if end["edit"]["marked"] != false
                || rows[3]["committedBuffer"] != "Final"
                || !visible(end, "Submits: 0")
            {
                return Err("the UIKit candidate must commit without Submit");
            }
            ("Input: Final (2)", "Change: Final (1)")
        }
        ReturnThenEdit => {
            if rows[1]["returnBeforeAck"] != true
                || rows[1]["secondEditRanBeforeAck"] != true
                || end["edit"]["focused"] != false
            {
                return Err("Return, the later Input and blur must share the held acknowledgement");
            }
            if !visible(end, "Submit: A") || !visible(end, "Submits: 1") {
                return Err("Submit must see the first settled value");
            }
            ("Input: AB (2)", "Change: AB (2)")
        }
        WaitingAssignment => {
            if !visible(&rows[2], "Input: Typed (1)")
                || rows[2]["pressHeldRevision"].as_u64().is_none()
                || rows[2]["pressRanBeforeAck"] != true
                || end["edit"]["focused"] != false
                || end["edit"]["text"] != "Assigned"
                || !visible(end, "Publications: 1")
            {
                return Err(
                    "assignment must wait behind the unrelated publication while the editor blurs",
                );
            }
            if !visible(end, "Change: (0)") {
                return Err("blur settled the editor before the replacement publication was taken");
            }
            ("Input: Assigned (1)", "Change: (0)")
        }
        WakeReturn => {
            if rows[3]["wakeHadPostedCompletion"] != true || rows[3]["wakeAppliedChange"] != true {
                return Err("the captured wake must run and apply Change before the host callback");
            }
            if !visible(end, "Submit: Typed") || !visible(end, "Submits: 1") {
                return Err("the wake ran Change but Return lost Submit");
            }
            ("Input: Typed (1)", "Change: Typed (1)")
        }
        PendingReadonly => {
            if rows[2]["returnBeforeWaitingPress"] != true
                || rows[2]["pressRanBeforeAck"] != true
                || end["edit"]["enabled"] != true
                || end["editReadonly"] != true
                || rows[2]["editGeneration"] != end["editGeneration"]
            {
                return Err("readonly must apply to the enabled owner after its Return");
            }
            if !visible(end, "Change: (0)") {
                return Err("a readonly field delivered a value completion");
            }
            if !visible(end, "Submits: 1") {
                return Err("a queued Return lost Submit when it became readonly");
            }
            ("Input: Typed (1)", "Change: (0)")
        }
        StaleReturn => {
            let returned = rows[2]["returnGeneration"].as_u64();
            let current = rows[3]["editGeneration"].as_u64();
            if !matches!((returned, current), (Some(old), Some(new)) if old < new)
                || rows[2]["keepsUIKitReturn"] != false
                || rows[2]["editNode"] != rows[3]["editNode"]
                || end["edit"]["text"] != "Start"
            {
                return Err("Return must be queued from the older generation of the same editor");
            }
            if !visible(&rows[3], "Submits: 0") {
                return Err("unchanged Return submitted to a newer generation");
            }
            if !visible(end, "Submits: 1") {
                return Err("unchanged Return from the current generation must submit");
            }
            ("Input: Start (0)", "Change: (0)")
        }
        OtherFieldWaits | BothFieldsReady => {
            let held = matches!(case, OtherFieldWaits);
            if !visible(&rows[3], "Input: A (1)")
                || !visible(&rows[3], "Other Input: B")
                || rows[3]["heldFirstFieldEdit"] != held
            {
                return Err("both real Inputs must run before their Returns");
            }
            if !visible(end, "Other Change: B") {
                return Err("the outstanding edit blocked the other field's settlement");
            }
            if held {
                if !visible(end, "Field order: BA") || !visible(end, "Submits: 1") {
                    return Err("both fields must settle once and the held field must wait");
                }
                ("Input: A (1)", "Change: A (1)")
            } else {
                if !visible(end, "Field order: AAB") || !visible(end, "Submits: 2") {
                    return Err("ready settlements must retain their arrival order");
                }
                ("Input: AB (2)", "Change: AB (2)")
            }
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
        SecureReturn => {
            if rows[2]["edit"]["focused"] != true
                || rows[2]["edit"]["secure"] != false
                || rows[3]["edit"]["secure"] != true
                || end["edit"]["secure"] != false
                || !visible(end, "Submits: 1")
            {
                return Err("Return must read the secure editor and Input must reveal it");
            }
            ("Input: Private Return (1)", "Change: Private Return (1)")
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
        && (rows[2]["edit"]["marked"] != true || !visible(end, "Submits: 0"))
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
            WakeReturn | StaleReturn | OtherFieldWaits => 2,
            BothFieldsReady => 3,
            Refocus | ReturnThenEdit | SecureStart | StaleGeneration => 2,
            Assign | Cancel | Retire | WaitingAssignment => 0,
            _ => 1,
        };
        if work(rows, "field-completion") > request_bound {
            return Err("more than one drain per completion request");
        }
        // Each posted turn can take once and follow up once after acknowledgement.
        let turn_bound = match case {
            IdleBlur => 0,
            StaleReturn => 2,
            Revert | Assign | Cancel | Retire | Normalise => 3,
            Blur | Burst | ReadonlyReturn | StaleGeneration | WaitingAssignment => 4,
            ReturnThenEdit | WakeReturn | OtherFieldWaits => 6,
            BothFieldsReady => 9,
            Return | UndeliveredReturn | PlainReturn | Marked | SecureAssignment | Refocus
            | DoubleSubmit | SecureStart | SecureReturn | PendingReadonly => 5,
        };
        if work(rows, "input-turn") > turn_bound {
            return Err("too many turns for the scheduled inputs");
        }
        if !within_take_budget(rows, turn_bound) {
            return Err("too many take attempts for the scheduled turns and viewport");
        }
        if matches!(case, WakeReturn) && work(rows, "field-verdict-reads") != 1 {
            return Err("the wake must read the completion verdict once");
        }
        if matches!(case, OtherFieldWaits | BothFieldsReady)
            && work(rows, "field-completion-check") != 3
        {
            return Err("only the field whose edit settles may be checked again");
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
            | DoubleSubmit | StaleGeneration | SecureReturn | WakeReturn => 1,
            Refocus | PlainReturn | ReturnThenEdit | SecureStart | OtherFieldWaits => 2,
            BothFieldsReady => 3,
            _ => 0,
        };
        if completed.len() != count {
            return Err("incorrect completion turn count");
        }
        if matches!(case, ReturnThenEdit) {
            for (turn, (start, value)) in completed.iter().zip([("Start", "A"), ("A", "AB")]) {
                let observation = &turn["cause"]["Event"]["Observed"];
                if turn["verdict"] != "Accepted"
                    || observation["record"]["value_offset"] != start.len()
                    || observation["value"] != json!(format!("{start}{value}").as_bytes())
                {
                    return Err("each accepted completion must advance the starting text once");
                }
            }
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
                || !end["work"]["publication-attempt"].is_u64()
                || !within_take_budget(&rows[rows.len() - 2..], 2)
            {
                return Err("completion exceeded the host work bound");
            }
            let completion = completed[0];
            let record = &completion["cause"]["Event"]["Observed"]["record"];
            // Dismissing the keyboard can commit a resized viewport between the
            // edit and the drain. Require the precise revision at the drain.
            let edit = rows[2]["completionInFlight"]
                .as_u64()
                .ok_or("missing edit revision")?;
            let settled = end["work"]["field-acknowledged-revision"]
                .as_u64()
                .ok_or("unacknowledged completion")?;
            let resizes = end["work"]["field-viewport-resize"].as_u64().unwrap_or(0);
            if record["revision"] != settled || settled < edit || settled - edit > resizes {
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
        if matches!(case, SecureReturn) {
            let edit = turns.iter().find(|turn| {
                let event = &turn["cause"]["Event"];
                event.get("Text").is_some() || event["Shown"]["input"].get("Text").is_some()
            });
            if edit.is_none_or(|turn| {
                turn["verdict"] != "Accepted" || exposes_text(turn, "Private Return")
            }) {
                return Err("secure Return disclosed or skipped Input");
            }
            if completed[0]["verdict"] != "Accepted"
                || exposes_text(completed[0], "Private Return")
                || completed[0]["cause"]["Event"]["Observed"]["value"] != json!([])
            {
                return Err("secure Return disclosed or skipped Change");
            }
        }
    }
    Ok(())
}
