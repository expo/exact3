use super::*;
#[path = "field_lifetime.rs"]
mod field_lifetime;
#[path = "wake_pair.rs"]
mod wake_pair;
#[path = "../fields/xctest.rs"]
mod xctest;
use xctest::run_field_xctest;

fn shown_label(state: &Value, text: &str) -> bool {
    state["labels"]
        .as_array()
        .unwrap()
        .iter()
        .any(|label| label["shown"] == true && label["text"].as_str() == Some(text))
}

fn echo_source(fields: usize) -> PathBuf {
    let mut fixture = include_str!("field_echo.contract").to_owned();
    for index in 1..fields {
        fixture.push_str(&format!(
            "            input value=retained aria-label=\"Field {index}\"\n"
        ));
    }
    source_with(&fixture, &format!("field-echo-{fields}"), "", false, false)
}

fn echo_product(source: &Path, development: bool) -> Result<Product> {
    build::build_app_from(
        Options {
            simulator: true,
            development,
            reference: false,
        },
        "phase-field-echo",
        source,
    )
}

fn stalled_echo() -> [Value; 5] {
    [
        json!({"probe-field-writes":"yes", "append-text":"j"}),
        json!({"append-text":"a", "type-before-answer":"c", "deliver-held":"yes"}),
        json!({"append-text":"k"}),
        json!({"append-text":"e"}),
        json!({"append-text":"t"}),
    ]
}

fn field_echo_keeps_newer_typing(device: &mut Simulator) -> Result<()> {
    let source = echo_source(1);
    let mut findings = Vec::new();
    for development in [true, false] {
        let product = echo_product(&source, development)?;
        let steps = stalled_echo();
        let seeds: &[&str] = if development {
            &["", "field-writes-own-echo"]
        } else {
            &[""]
        };
        for &seed in seeds {
            let record = walk_capturing(device, &product, "/", &steps, seed, |_| false)?;
            let states = record["walk"].as_array().unwrap();
            assert_eq!(states[1]["beforeEcho"], "jac", "{record}");
            assert_eq!(states[1]["postedBeforeEcho"], 2, "{record}");
            assert_eq!(states[1]["firstAnswerModel"], "Model: ja", "{record}");
            let text = &states[5]["edit"]["text"];
            let writes: Vec<_> = states[1..]
                .iter()
                .map(|state| state["fieldWrites"].as_u64())
                .collect();
            if development {
                let answers: Vec<_> = states[1..]
                    .iter()
                    .map(|state| state["work"]["field-answer"].as_u64())
                    .collect();
                let milliseconds: Vec<_> = states[1..]
                    .iter()
                    .map(|state| &state["milliseconds"])
                    .collect();
                eprintln!("field answers {answers:?}; ms {milliseconds:?}");
                if seed.is_empty() {
                    assert_eq!(
                        answers,
                        [Some(1), Some(2), Some(1), Some(1), Some(1)],
                        "{record}"
                    );
                }
            }
            eprintln!(
                "development={development} seed={seed:?}: editor after echo {}, final editor {text}, field writes {writes:?}",
                states[2]["edit"]["text"]
            );
            if seed.is_empty() {
                if states[1]["firstAnswerEditor"] != "jac"
                    || states[2]["edit"]["text"] != "jac"
                    || text != "jacket"
                    || !shown_label(&states[5], "Model: jacket")
                    || writes != [Some(0); 5]
                {
                    findings.push(format!(
                        "development={development}: a bound echo erased newer typing: {record}"
                    ));
                }
            } else {
                assert_eq!(states[1]["firstAnswerEditor"], "ja", "{record}");
                assert_eq!(text, "jacket", "{record}");
                assert_eq!(writes, [Some(0), Some(2), Some(0), Some(0), Some(0)]);
                eprintln!("{seed} refused at the bound echo");
            }
        }
    }
    assert!(findings.is_empty(), "{}", findings.join("\n"));
    Ok(())
}

fn field_echo_work_follows_delivered_edits(device: &mut Simulator) -> Result<()> {
    let steps = stalled_echo();
    for fields in [8, 64] {
        for development in [true, false] {
            let product = echo_product(&echo_source(fields), development)?;
            let seeds: &[&str] = if development {
                &["", "field-extra-work"]
            } else {
                &[""]
            };
            for &seed in seeds {
                let record = walk_capturing(device, &product, "/", &steps, seed, |_| false)?;
                let states = record["walk"].as_array().unwrap();
                assert_eq!(states[1]["retainedFields"], fields, "{record}");
                assert_eq!(states[1]["postedBeforeEcho"], 2, "{record}");
                assert_eq!(states[2]["edit"]["text"], "jac", "{record}");
                assert_eq!(states[5]["edit"]["text"], "jacket", "{record}");
                assert!(shown_label(&states[5], "Model: jacket"), "{record}");
                assert!(
                    states[1..].iter().all(|s| s["fieldWrites"] == 0),
                    "{record}"
                );
                if development {
                    let count = |name: &str| {
                        states[1..]
                            .iter()
                            .map(|s| s["work"][name].as_u64().unwrap_or(0))
                            .collect::<Vec<_>>()
                    };
                    let answers = count("field-answer");
                    let reads = count("field-read");
                    let turns = count("input-turn");
                    let publications = count("publication-attempt");
                    let millis: Vec<_> = states[1..].iter().map(|s| &s["milliseconds"]).collect();
                    eprintln!("{fields} fields seed={seed:?}: {answers:?} answers, {reads:?} reads, {turns:?} turns, {publications:?} publications, ms {millis:?}");
                    assert_eq!(turns, [1, 2, 1, 1, 1], "{record}");
                    assert!(
                        publications
                            .iter()
                            .zip(&turns)
                            .all(|(takes, turns)| *takes <= 4 * turns),
                        "{record}"
                    );
                    // One deferred field per run, plus at most one follow-up take per run.
                    assert_eq!(
                        answers
                            .iter()
                            .zip(&turns)
                            .all(|(visits, turns)| *visits <= 2 * turns),
                        seed.is_empty(),
                        "{record}"
                    );
                    assert_eq!(
                        reads.iter().all(|&count| count <= 1),
                        seed.is_empty(),
                        "{record}"
                    );
                    if !seed.is_empty() {
                        assert!(
                            reads.iter().all(|&count| count >= fields as u64),
                            "{record}"
                        );
                    }
                }
            }
        }
    }
    Ok(())
}

fn field_keyboard_trials(device: &Simulator, return_only: bool) -> Result<()> {
    for development in [true, false] {
        if !return_only {
            device.install(&echo_product(&echo_source(1), development)?)?;
            continue;
        }
        let source = source_with(
            include_str!("field_lifetime.contract"),
            "keyboard-return",
            "",
            false,
            false,
        );
        device.install(&build::build_app_from(
            Options {
                simulator: true,
                development,
                reference: false,
            },
            "phase-field-lifetime",
            &source,
        )?)?;
    }
    run_field_xctest(
        device,
        if return_only {
            "testKeyboardReturn"
        } else {
            "testTypingBurst"
        },
    )
}

#[test]
#[ignore = "drives the deployed UIKit editor and authored Return handler through XCTest"]
fn native_keyboard_return_reaches_the_authored_submit() -> Result<()> {
    prepare_native()?;
    let mut device = Simulator::named(&format!("keyboard-return-{}", std::process::id()))?;
    let result = field_keyboard_trials(&device, true);
    let deleted = device.delete();
    result?;
    deleted
}

#[test]
#[ignore = "checks fifty native typing bursts in each UIKit product through XCTest"]
fn native_keyboard_bursts_keep_the_full_text() -> Result<()> {
    prepare_native()?;
    let device = Simulator::named(&format!("keyboard-burst-{}", std::process::id()))?;
    field_keyboard_trials(&device, false)
}

#[test]
#[ignore = "checks the UIKit Return delegate against displayed field admission"]
fn return_follows_buffered_text_and_preserves_platform_defaults() -> Result<()> {
    prepare_native()?;
    let mut device = Simulator::named(&format!("field-return-{}", std::process::id()))?;
    let result = return_admission(&mut device);
    let deleted = device.delete();
    result?;
    deleted
}

fn return_admission(device: &mut Simulator) -> Result<()> {
    for (fields, development) in [8, 64]
        .into_iter()
        .flat_map(|fields| [(fields, true), (fields, false)])
    {
        let mut fixture = include_str!("field_return.contract").to_owned();
        for index in 4..fields {
            fixture.push_str(&format!(
                "          input value=\"Retained\" aria-label=\"Retained {index}\"\n"
            ));
        }
        let source = source_with(
            &fixture,
            &format!("field-return-{fields}"),
            "",
            false,
            false,
        );
        let product = build::build_app_from(
            Options {
                simulator: true,
                development,
                reference: false,
            },
            "phase-field-return",
            &source,
        )?;
        let steps = [
            json!({"keyboard-return":"Disabled", "probe-field-writes":"yes"}),
            json!({"keyboard-return":"No handler"}),
            json!({"focus":"Edit", "undelivered":"buffered", "keyboard-return":"Edit"}),
            json!({"editor":"Unbound", "edit":"offered"}),
            json!({"keyboard-return":"Unbound"}),
            json!({"editor":"Unbound", "undelivered":"later", "keyboard-return":"Unbound"}),
        ];
        for &seed in if development {
            &["", "field-drops-submit", "field-repeats-submit"][..]
        } else {
            &[""][..]
        } {
            let record = walk_capturing(device, &product, "/", &steps, seed, |_| false)?;
            let states = record["walk"].as_array().unwrap();
            assert_eq!(states[1]["retainedFields"], fields, "{record}");
            for i in 0..2 {
                assert_eq!(
                    states[i]["keepsUIKitReturn"], true,
                    "default at {i}: {record}"
                );
                assert!(shown_label(&states[i + 1], "Submitted:"), "{record}");
                if development {
                    assert_eq!(states[i + 1]["work"]["input-turn"].as_u64().unwrap_or(0), 0);
                }
            }
            let last = &states[3];
            let turns = &last["work"]["input-turn"];
            eprintln!("{fields} fields development={development} seed={seed:?}: {turns} Return turns, {} ms", last["milliseconds"]);
            assert_eq!(states[2]["keepsUIKitReturn"], false, "{record}");
            assert_eq!(
                shown_label(last, "Submitted: buffered"),
                seed.is_empty(),
                "{record}"
            );
            if seed.is_empty() {
                assert!(shown_label(last, "Model:"), "{record}");
                assert_eq!(last["edit"]["text"], "", "{record}");
                assert!(shown_label(&states[5], "Unbound: offered (1)"), "{record}");
                assert!(shown_label(&states[6], "Unbound: later (2)"), "{record}");
                if development {
                    assert_eq!(turns, 2);
                }
            } else if seed == "field-drops-submit" {
                assert!(shown_label(last, "Model: buffered"), "{record}");
                assert_eq!(turns, 1);
            } else {
                assert!(shown_label(last, "Submitted:"), "{record}");
                assert_eq!(turns, 3);
            }
        }
    }
    Ok(())
}

fn field_echo_walks(device: &mut Simulator) -> Result<()> {
    field_echo_keeps_newer_typing(device)?;
    field_echo_work_follows_delivered_edits(device)?;
    field_lifetime::field_echo_keeps_program_writes_and_lifetime(device)?;
    field_lifetime::field_answer_identity(device)?;
    field_lifetime::field_refocus_keeps_a_newer_edit(device)
}

#[test]
#[ignore = "checks bound echoes in development and release UIKit products"]
fn field_echoes_keep_native_input_and_bound_state() -> Result<()> {
    prepare_native()?;
    let mut device = Simulator::named(&format!("field-echo-{}", std::process::id()))?;
    field_echo_walks(&mut device)?;
    device.delete()
}

#[test]
#[ignore = "checks UIKit edits, app writes, delayed answers and XCTest typing bursts"]
fn field_turns_touch_only_changed_values() -> Result<()> {
    prepare_native()?;
    let parent = root().join("target/native-field-turn");
    fs::create_dir_all(&parent).unwrap();
    let source = parent.join("field-turn.contract");
    let mut device = Simulator::named(&format!("field-turn-{}", std::process::id()))?;
    let result = (|| -> Result<()> {
        let mut findings = Vec::new();
        for (tabs, count, development) in [true, false].into_iter().flat_map(|tabs| {
            [(8, true), (64, true), (8, false), (64, false)]
                .map(|(count, development)| (tabs, count, development))
        }) {
            let mut contract = "routes nav\n  tab home \"/\"\n".to_owned();
            if tabs {
                contract.push_str("  tab away \"/away\"\n");
            }
            contract.push_str("  notfound\n");
            contract.push_str(include_str!("field_turn.contract"));
            if tabs {
                contract.push_str(concat!(
                    "              image \"symbol:sf/star.fill\" width=16 height=16\n",
                    "              list virtualized=true width=96 height=40 estimated-item-height=44\n",
                    "                for row in [1, 2] key=row\n",
                    "                  text `Row ${row}` height=44\n",
                ));
            }
            for index in 1..count {
                contract.push_str(&format!(
                    "              input value=\"Retained\" aria-label=\"Field {index}\"\n"
                ));
            }
            fs::write(&source, contract).unwrap();
            let plan = contract::compile_path(&source).unwrap();
            assert_eq!(exact_apple_tool::selection::native_hints(&plan), tabs);
            assert_eq!(exact_apple_tool::selection::native(&plan, "Image"), tabs);
            assert_eq!(exact_apple_tool::selection::reports(&plan), tabs);
            assert_eq!(exact_apple_tool::selection::required_inputs(&plan), tabs);
            let product = build::build_app_from(
                Options {
                    simulator: true,
                    development,
                    reference: false,
                },
                "phase-field-turn",
                &source,
            )?;
            let steps = [
                json!({"undelivered":"Dictated", "press":"Other"}),
                json!({"undelivered":"Filled", "press":"Other"}),
                json!({"undelivered":"Corrected", "press":"Other"}),
                json!({"press":"Replace"}),
                json!({"edit":"Rejected"}),
                json!({"edit":"mixed", "rewrite-reference":"MIXED"}),
                json!({"compose-undelivered":"marked", "press":"Replace"}),
                json!({"unmark":"yes"}),
                json!({"press":"Other"}),
                json!({"edits":"a", "buffer-before-ack":"ab"}),
                json!({"edits":"ab"}),
                json!({"compose-undelivered":"marked", "press":"Disable editor"}),
                json!({"commit-marked":"yes"}),
                json!({"undelivered":"Pending"}),
                json!({"open":"/#invalid", "expect-refusal":"fragment"}),
            ];
            let seeds: &[&str] = match (tabs, development, count) {
                (true, true, 8) => &[
                    "",
                    "field-extra-work",
                    "field-erases-undelivered",
                    "field-skips-bound-change",
                    "field-drops-postponed",
                    "field-keeps-rejected",
                ],
                (_, true, _) => &["", "field-extra-work"],
                (_, false, _) => &[""],
            };
            for &seed in seeds {
                let record = walk_capturing(&mut device, &product, "/", &steps, seed, |_| false)?;
                let states = record["walk"].as_array().unwrap();
                let text: Vec<_> = states
                    .iter()
                    .map(|state| state["edit"]["text"].as_str())
                    .collect();
                let counts = |key: &str| {
                    states[1..]
                        .iter()
                        .map(|s| s["work"][key].as_u64().unwrap_or(0))
                        .collect::<Vec<_>>()
                };
                let reads = counts("field-read");
                let writes = counts("field-write");
                let edit_reads = counts("field-edit-read");
                let settles = counts("field-settle");
                let turns = counts("input-turn");
                let publications = counts("publication-attempt");
                let times: Vec<_> = states[1..].iter().map(|s| &s["milliseconds"]).collect();
                eprintln!("{count} fields tabs={tabs} development={development} seed={seed:?}: {text:?}; reads {reads:?}; edit reads {edit_reads:?}; writes {writes:?}; dirty visits {settles:?}; turns {turns:?}; publication attempts {publications:?}; ms {times:?}");
                if !seed.is_empty() {
                    let rejected = match seed {
                        "field-extra-work" => {
                            reads[..3].iter().all(|&reads| reads >= count as u64)
                                && text[1] == Some("Dictated")
                        }
                        "field-erases-undelivered" => text[1] == Some("Start"),
                        "field-skips-bound-change" => text[4] == Some("Corrected"),
                        "field-drops-postponed" => {
                            states[7]["edit"]["marked"] == true
                                && states[8]["edit"]["marked"] == false
                                && text[8] == text[7]
                        }
                        "field-keeps-rejected" => text[5] == Some("Rejected"),
                        _ => unreachable!(),
                    };
                    if rejected {
                        eprintln!("{seed} refused in the {count}-field walk");
                    } else {
                        findings.push(format!("{seed} escaped the {count}-field walk"));
                    }
                    continue;
                }
                for (index, tick) in [0, 1, 2, 3, 3, 3, 3, 3, 3, 4, 4, 4, 4, 4, 4, 4]
                    .into_iter()
                    .enumerate()
                {
                    if !shown_label(&states[index], &format!("Tick: {tick}")) {
                        findings.push(format!("{count} fields development={development}: checkpoint {index} did not render tick {tick}"));
                    }
                }
                if states[1..4]
                    .iter()
                    .any(|state| !shown_label(state, "Model: Start"))
                {
                    findings
                        .push("undelivered UIKit text changed the unchanged model value".into());
                }
                if !shown_label(&states[6], "Model: MIXED") {
                    findings.push(format!("{count} fields development={development}: UIKit replacement did not reach the model"));
                }
                let expected = [
                    "Start",
                    "Dictated",
                    "Filled",
                    "Corrected",
                    "App",
                    "App",
                    "MIXED",
                ];
                if text[..7].iter().copied().ne(expected.into_iter().map(Some))
                    || states[7]["edit"]["marked"] != true
                    || text[7] == Some("After composition")
                    || states[8]["edit"]["marked"] != false
                    || text[8..10] != [Some("After composition"); 2]
                    || states[9]["ackBeforeBuffer"] != true
                    || states[9]["textBeforeBuffer"] != "a"
                    || !shown_label(&states[10], "Model: a")
                    || !shown_label(&states[11], "Model: ab")
                    || text[10..12] != [Some("ab"); 2]
                    || states[12]["edit"]["marked"] != true
                    || states[12]["edit"]["enabled"] != false
                    || !states[12]["committedBuffer"]
                        .as_str()
                        .is_some_and(|text| text.contains("marked"))
                    || states[13]["edit"]["marked"] != false
                    || text[13] != Some("ab")
                    || !shown_label(&states[13], "Model: ab")
                    || text[14..] != [Some("Pending"); 2]
                {
                    findings.push(format!("{count} fields development={development}: wrong settled editor text {text:?}"));
                }
                if states[5]["rewriteSelection"].as_array().map(Vec::len) != Some(2)
                    || states[6]["edit"]["selection"] != states[5]["rewriteSelection"]
                {
                    findings.push(format!(
                        "{count} fields development={development}: rewrite caret {:?}",
                        states[6]["edit"]
                    ));
                }
                if development {
                    // One turn per delivered input. Each turn may take a revision and check once
                    // after its acknowledgement. Allow two further takes for UIKit viewport changes.
                    let turn_limit = [1, 1, 1, 1, 1, 1, 1, 0, 1, 1, 1, 1, 0, 0, 0];
                    let publication_limits = turns.iter().map(|turns| 2 * turns + 2);
                    if turns[..6] != turn_limit[..6]
                        || turns
                            .iter()
                            .zip(turn_limit)
                            .any(|(&actual, limit)| actual > limit)
                        || publications
                            .iter()
                            .zip(publication_limits)
                            .any(|(&actual, limit)| actual > limit)
                    {
                        findings.push(format!("{count} fields exceeded the turn or publication bounds: {turns:?}, {publications:?}"));
                    }
                }
                if development {
                    // A changed publication and idle settlement each read at most once per field.
                    // The postponed assignment reads its marked buffer once.
                    let read_limit = [0, 0, 0, 1, 1, 2, 1, 1, 0, 5, 2, 0, 1, 0, 0];
                    let write_limit = [0, 0, 0, 1, 1, 1, 0, 1, 0, 0, 0, 0, 1, 0, 0];
                    let settle_limit = [0, 0, 0, 0, 1, 1, 2, 1, 0, 4, 1, 0, 1, 0, 0];
                    for (key, measured, limit) in [
                        ("reads", reads, read_limit),
                        (
                            "edit reads",
                            edit_reads,
                            [0, 0, 0, 0, 1, 1, 0, 0, 0, 1, 1, 0, 1, 0, 0],
                        ),
                        ("writes", writes, write_limit),
                        ("dirty visits", settles, settle_limit),
                    ] {
                        if measured
                            .iter()
                            .zip(limit)
                            .any(|(&read, limit)| read > limit)
                        {
                            findings.push(format!(
                                "{count} fields exceeded {key}: {measured:?}, limit {limit:?}"
                            ));
                        }
                    }
                }
            }
        }
        assert!(findings.is_empty(), "{}", findings.join("\n"));
        field_echo_walks(&mut device)?;
        field_lifetime::marked_edit_walks(&mut device)?;
        field_lifetime::image_field_queue_walk(&mut device)?;
        return_admission(&mut device)?;
        field_lifetime::change_only_field_keeps_return_baseline(&mut device)?;
        field_keyboard_trials(&device, false)?;
        field_keyboard_trials(&device, true)
    })();
    let deleted = device.delete();
    result?;
    deleted
}

#[test]
#[ignore = "compares queued UIKit input and field settlement in development and release"]
fn field_queue_settles_editor() -> Result<()> {
    prepare_native()?;
    let source = source_with(
        include_str!("field_queue.contract"),
        "field-queue",
        "",
        false,
        false,
    );
    let mut device = Simulator::named(&format!("field-queue-{}", std::process::id()))?;
    let result = (|| -> Result<()> {
        let mut findings = Vec::new();
        for development in [true, false] {
            let product = build::build_app_from(
                Options {
                    simulator: true,
                    development,
                    reference: false,
                },
                "phase-field-queue",
                &source,
            )?;
            for (case, steps, value) in [
                ("a", vec![json!({"edits":"ignored,ab"})], "ab"),
                (
                    "b",
                    vec![
                        json!({"compose-undelivered":"marked", "press":"Assign"}),
                        json!({"candidate":"candidate"}),
                    ],
                    "hellocandidate",
                ),
                (
                    "c",
                    vec![
                        json!({"compose":"marked", "deliver-marked":"yes"}),
                        json!({"candidate":"candidate"}),
                    ],
                    "hellocandidate",
                ),
                (
                    "d",
                    vec![
                        json!({"focus":"Edit"}),
                        json!({"fill":"16", "edit":"Refused", "allow-refusal":"QueueFull"}),
                    ],
                    "hello",
                ),
                (
                    "e",
                    vec![
                        json!({"press":"Arm clock"}),
                        json!({"edit":"hello!", "wake-before-edit":"now"}),
                    ],
                    "hello!",
                ),
                (
                    "edit-before-clock",
                    vec![
                        json!({"press":"Arm clock"}),
                        json!({"edit":"hello!", "wake":"now"}),
                        json!({"wake":"now"}),
                    ],
                    "CANCEL",
                ),
                (
                    "real-clock",
                    vec![json!({"press":"Arm live clock", "observe-wake-pair":"yes"})],
                    "CANCEL",
                ),
                (
                    "f",
                    vec![json!({"animated-edits":"17", "allow-refusal":"QueueFull"})],
                    "Moving 17",
                ),
            ] {
                let result = walk_capturing(&mut device, &product, "/", &steps, "", |_| false);
                let record = match result {
                    Ok(record) => record,
                    Err(error) => {
                        findings.push(format!("{case} development={development}: {error}"));
                        continue;
                    }
                };
                let state = &record["walk"][steps.len()];
                let prior = &record["walk"][steps.len() - 1];
                let extra = match case {
                    "b" | "c" => {
                        prior["edit"]["marked"] == true && state["edit"]["marked"] == false
                    }
                    "d" => {
                        // Each queued fill keeps the same enabled target as the publication advances.
                        shown_label(state, "Fills: 16")
                            && prior["fillTarget"]["button"] == true
                            && prior["fillTarget"]["accepted"] == 16
                            && prior["afterRefusedEdit"] == "Refused"
                            && prior["editRefusal"]
                                .as_str()
                                .is_some_and(|s| s.contains("QueueFull"))
                    }
                    "e" => shown_label(state, "Order: Clock, edit"),
                    "edit-before-clock" => {
                        prior["edit"]["text"] == "hello!"
                            && shown_label(prior, "Order: Edit")
                            && shown_label(state, "Order: Edit, clock")
                    }
                    "real-clock" => {
                        wake_pair::check_wake_pair(&record, &mut findings);
                        shown_label(state, "Order: Clock")
                    }
                    "f" => {
                        prior["editsDuringBar"].as_u64().unwrap_or(0) > 0
                            && prior["barRefusal"].is_null()
                    }
                    _ => true,
                };
                let correct = shown_label(state, &format!("Model: {value}"))
                    && state["edit"]["text"] == value
                    && state["mirroredEdit"] == value
                    && extra;
                eprintln!("case {case} development={development} correct={correct}; editor {}, model/mirror {}, ms {}; previous {}, labels {}",
                    state["edit"]["text"], state["mirroredEdit"], state["milliseconds"],
                    json!({"marked":prior["edit"]["marked"],"refused":prior["editRefusal"],"afterRefused":prior["afterRefusedEdit"],"moving":prior["editsDuringBar"],"barRefusal":prior["barRefusal"],"fillTarget":prior["fillTarget"]}),
                    state["labels"].as_array().unwrap().iter().filter_map(|entry| entry["text"].as_str()).collect::<Vec<_>>().join(", "));
                if !correct {
                    findings.push(format!("{case} development={development}: expected settled editor and model {value}"));
                }
                if development && case == "d" {
                    let label = walk_capturing(
                        &mut device,
                        &product,
                        "/",
                        &steps,
                        "field-fills-label",
                        |_| false,
                    )?;
                    let prior = &label["walk"][steps.len() - 1];
                    assert_eq!(prior["fillTarget"]["accepted"], 16, "{label}");
                    assert_eq!(prior["fillTarget"]["button"], false, "{label}");
                    assert!(
                        shown_label(&label["walk"][steps.len()], "Fills: 0"),
                        "{label}"
                    );
                    eprintln!("field-fills-label refused: 16 accepted posts targeted the label and ran no fill action");
                }
                let seed = match case {
                    "a" => Some(("field-skips-bound-change", "hello", "ab")),
                    "b" => Some(("field-writes-during-selection", "Assigned", "Assigned")),
                    "d" => Some(("field-keeps-rejected", "Refused", "hello")),
                    _ => None,
                };
                if let Some((seed, stale, model)) = seed.filter(|_| development) {
                    let seeded =
                        walk_capturing(&mut device, &product, "/", &steps, seed, |_| false)?;
                    if case == "b" {
                        assert_eq!(seeded["walk"][1]["edit"]["marked"], true);
                    }
                    let lost = &seeded["walk"][steps.len()];
                    assert_eq!(lost["edit"]["text"], stale, "{seeded}");
                    assert!(shown_label(lost, &format!("Model: {model}")), "{seeded}");
                    eprintln!(
                        "case {case}: {seed} refused with editor {stale:?} and model {model:?}"
                    );
                }
            }
        }
        for value in ["ab", "hellocandidate", "CANCEL"] {
            let template = include_str!("field_queue.contract");
            let anchor = "state value = \"hello\"";
            assert_eq!(template.matches(anchor).count(), 1);
            let fixture = template.replacen(anchor, &format!("state value = {value:?}"), 1);
            let source = source_with(&fixture, "field-cold", "", false, false);
            let product = build::build_app_from(
                Options {
                    simulator: true,
                    development: false,
                    reference: false,
                },
                "phase-field-cold",
                &source,
            )?;
            let record = walk_capturing(&mut device, &product, "/", &[], "", |_| false)?;
            let state = &record["walk"][0];
            assert_eq!(state["edit"]["text"], value, "{record}");
            assert_eq!(state["mirroredEdit"], value, "{record}");
            assert!(shown_label(state, &format!("Model: {value}")), "{record}");
            eprintln!("cold release editor and model show {value}");
        }
        assert!(findings.is_empty(), "{}", findings.join("\n"));
        Ok(())
    })();
    let deleted = device.delete();
    result?;
    deleted
}

#[test]
#[ignore = "holds an iOS edit across acknowledgement and commits a disabled composition"]
fn field_settle_respects_delivered_text() -> Result<()> {
    prepare_native()?;
    let source = source_with(
        include_str!("field_queue.contract"),
        "field-delivered",
        "",
        false,
        false,
    );
    let mut device = Simulator::named(&format!("field-delivered-{}", std::process::id()))?;
    let result = (|| -> Result<()> {
        let mut failures = Vec::new();
        for development in [true, false] {
            let product = build::build_app_from(
                Options {
                    simulator: true,
                    development,
                    reference: false,
                },
                "phase-field-delivered",
                &source,
            )?;
            let newer = [
                json!({"edits":"a", "buffer-before-ack":"ab"}),
                json!({"edits":"ab"}),
            ];
            let disabled = [
                json!({"compose-undelivered":"marked", "press":"Disable editor"}),
                json!({"commit-marked":"yes"}),
            ];
            let composition = [
                json!({"compose":"marked"}),
                json!({"unmark":"yes", "undelivered":"newer", "press":"Arm clock"}),
                json!({"edits":"newer"}),
            ];
            for (name, steps, seeds) in [
                ("newer", &newer[..], ["field-erases-newer", ""]),
                ("disabled", &disabled, ["field-ignores-disabled", ""]),
                ("composition", &composition, ["field-erases-newer", ""]),
            ] {
                for seed in seeds {
                    if !seed.is_empty() && !development {
                        continue;
                    }
                    let record =
                        walk_capturing(&mut device, &product, "/", steps, seed, |_| false)?;
                    let before = &record["walk"][0];
                    let during = &record["walk"][1];
                    let after = &record["walk"][2];
                    let (setup, text, expected, seeded) = match name {
                        "newer" => (
                            before["ackBeforeBuffer"] == true
                                && before["textBeforeBuffer"] == "a"
                                && shown_label(during, "Model: a")
                                && shown_label(after, "Model: ab"),
                            &during["edit"]["text"],
                            "ab",
                            "a",
                        ),
                        "disabled" => (
                            during["edit"]["marked"] == true
                                && during["edit"]["enabled"] == false
                                && during["committedBuffer"] == "hellomarked"
                                && after["edit"]["marked"] == false
                                && shown_label(after, "Model: hello"),
                            &after["edit"]["text"],
                            "hello",
                            "hellomarked",
                        ),
                        _ => (
                            during["edit"]["marked"] == true
                                && shown_label(during, "Model: hellomarked")
                                && after["edit"]["marked"] == false
                                && shown_label(after, "Model: hellomarked")
                                && shown_label(&record["walk"][3], "Model: newer"),
                            &after["edit"]["text"],
                            "newer",
                            "hellomarked",
                        ),
                    };
                    eprintln!("{name} development={development} seed={seed:?}: setup={setup}; editor={text}");
                    if !setup || text != if seed.is_empty() { expected } else { seeded } {
                        failures.push(format!(
                            "{name} development={development} seed={seed:?}: {record}"
                        ));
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

#[test]
#[ignore = "compares UIKit text and exact publications in both iOS builds"]
fn field_publication_keeps_canonical_equivalent_text() -> Result<()> {
    prepare_native()?;
    let source = source_with(
        include_str!("field_queue.contract"),
        "field-canonical",
        "",
        false,
        false,
    );
    let mut device = Simulator::named(&format!("field-canonical-{}", std::process::id()))?;
    let result = (|| -> Result<()> {
        let mut failures = Vec::new();
        let (decomposed, composed) = ("e\u{301}", "\u{e9}");
        let steps = [
            json!({"undelivered":decomposed, "press":"Publish accent"}),
            json!({"undelivered":"Pending", "press":"Publish accent"}),
        ];
        for development in [true, false] {
            let product = build::build_app_from(
                Options {
                    simulator: true,
                    development,
                    reference: false,
                },
                "phase-field-canonical",
                &source,
            )?;
            for seed in ["", "field-compares-live-bytes"] {
                if !seed.is_empty() && !development {
                    continue;
                }
                let record = walk_capturing(&mut device, &product, "/", &steps, seed, |_| false)?;
                let first = &record["walk"][1];
                let second = &record["walk"][2];
                let expected = if seed.is_empty() {
                    decomposed
                } else {
                    composed
                };
                eprintln!(
                    "canonical development={development} seed={seed:?}: first {:?}, second {:?}, writes {}",
                    first["edit"]["text"].as_str(),
                    second["edit"]["text"].as_str(),
                    first["work"]["field-write"],
                );
                if !shown_label(first, &format!("Model: {composed}"))
                    || first["edit"]["text"] != expected
                    || !shown_label(second, &format!("Model: {decomposed}"))
                    || second["edit"]["text"] != decomposed
                    || (development
                        && first["work"]["field-write"] != if seed.is_empty() { 1 } else { 2 })
                {
                    failures.push(format!("development={development} seed={seed:?}: {record}"));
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

fn a_retired_list_report_leaves_the_screen_visible() -> Result<()> {
    prepare_native()?;
    let source = source_with(
        include_str!("../../../images/tests/scroll/app.contract"),
        "scroll-batch",
        "",
        false,
        false,
    );
    let mut device = Simulator::named(&format!("scroll-batch-{}", std::process::id()))?;
    let result = (|| -> Result<()> {
        for development in [true, false] {
            let product = build::build_app_from(
                Options {
                    simulator: true,
                    development,
                    reference: false,
                },
                "scroll-batch",
                &source,
            )?;
            for (batch, sent, edges) in [
                ("edges", 2, "First: 1 Second: 0"),
                ("queued", 1, "First: 0 Second: 0"),
            ] {
                let record = walk_capturing(
                    &mut device,
                    &product,
                    "/",
                    &[json!({"scroll-batch":batch})],
                    "",
                    |_| false,
                )?;
                let before = &record["walk"][0];
                let after = &record["walk"][1];
                assert_eq!(before["batchSent"], sent, "{before}");
                assert_eq!(before["batchRemaining"], 1, "{before}");
                assert!(shown_label(before, "First: 0 Second: 0"), "{before}");
                assert_eq!(after["refusal"], "", "{after}");
                assert!(shown_label(after, edges), "{after}");
                eprintln!("batch={batch}, development={development}: posted {sent}, {edges}, one list remains");
            }
        }
        Ok(())
    })();
    let deleted = device.delete();
    result?;
    deleted
}

fn rebound_field_delivers_its_generation_in_release() -> Result<()> {
    prepare_native()?;
    let source = source_with(
        include_str!("field_generation.contract"),
        "field-generation",
        "",
        false,
        false,
    );
    let steps = [
        json!({"press":"Toggle editor"}),
        json!({"press":"Toggle editor"}),
        json!({"field-generation":"rebound"}),
    ];
    let mut device = Simulator::named(&format!("field-generation-{}", std::process::id()))?;
    let result = (|| -> Result<()> {
        for development in [false, true] {
            let product = build::build_app_from(
                Options {
                    simulator: true,
                    development,
                    reference: false,
                },
                "phase-field-generation",
                &source,
            )?;
            for seed in ["", "field-target-generation-zero"]
                .into_iter()
                .filter(|seed| development || seed.is_empty())
            {
                let record = walk_capturing(&mut device, &product, "/", &steps, seed, |_| false)?;
                let walk = record["walk"].as_array().unwrap();
                assert_eq!(walk[0]["editGeneration"], 1, "{record}");
                assert!(walk[1]["editGeneration"].is_null(), "{record}");
                let generation = walk[2]["editGeneration"]
                    .as_u64()
                    .expect("recreated field generation");
                assert!(
                    generation > 1,
                    "the edit must target a reused field: {record}"
                );
                let final_state = &walk[3];
                assert_eq!(final_state["editGeneration"], generation, "{record}");
                assert_eq!(final_state["refusal"], "", "{record}");
                let value = if seed.is_empty() { "rebound" } else { "ready" };
                assert_eq!(final_state["edit"]["text"], value, "{record}");
                assert!(
                    shown_label(final_state, &format!("Model: {value}")),
                    "{record}"
                );
                if development {
                    assert_eq!(final_state["work"]["field-edit-read"], 1, "{record}");
                    assert_eq!(final_state["work"]["input-turn"], 1, "{record}");
                    let turns = final_state["editTurns"].as_array().unwrap().as_slice();
                    if seed.is_empty() {
                        let [turn] = turns else {
                            panic!("expected one engine edit turn: {record}");
                        };
                        let shown = &turn["cause"]["Event"]["Shown"];
                        assert_eq!(shown["input"]["Text"]["text"], "rebound", "{turn}");
                        assert_eq!(shown["generation"], generation, "{turn}");
                        assert_eq!(turn["verdict"], "Accepted", "{turn}");
                        assert_eq!(turn["writes"].as_array().unwrap().len(), 1, "{turn}");
                    } else {
                        assert!(
                            turns.is_empty(),
                            "the stale edit appended a turn: {turns:?}"
                        );
                    }
                }
                eprintln!("rebound generation {generation}, development={development}, seed={seed:?}: {value}");
            }
        }
        Ok(())
    })();
    let deleted = device.delete();
    result?;
    deleted
}

fn scroll_keeps_its_callback_identity() -> Result<()> {
    prepare_native()?;
    let mut device = Simulator::named(&format!("scroll-identity-{}", std::process::id()))?;
    let result = (|| -> Result<()> {
        for (development, images) in [(true, false), (false, false), (true, true), (false, true)] {
            let name = if images {
                "scroll-identity-image"
            } else {
                "scroll-identity-core"
            };
            let source = source_with(&rotation_source(64, images), name, "", false, false);
            let product = build::build_app_from(
                Options {
                    simulator: true,
                    development,
                    reference: false,
                },
                name,
                &source,
            )?;
            for (change, seed) in [
                ("publish", ""),
                ("replace", ""),
                ("in-flight", ""),
                ("publish", "scroll-restamps-target"),
                ("replace", "scroll-ignores-replaced-view"),
                ("in-flight", "rotation-cancels-scroll-observer"),
                ("in-flight", "reports-reset-offset"),
            ] {
                if (!development && !seed.is_empty()) || (images && change == "replace") {
                    continue;
                }
                let steps = [json!({"scroll-identity":change})];
                let record = walk_capturing(&mut device, &product, "/", &steps, seed, |_| false)?;
                let before = &record["walk"][0];
                let after = &record["walk"][1];
                assert_eq!(after["refusal"], "", "{record}");
                assert_eq!(before["retainedReports"], 0, "{record}");
                let accepted = if change == "replace" {
                    before["identitySent"] == 0 && shown_label(after, "Edges: 0")
                } else if change == "in-flight" {
                    assert_eq!(before["capturedBeforeAck"], true, "{record}");
                    assert_eq!(
                        before["scrollRevision"], before["laterRevision"],
                        "{record}"
                    );
                    let accepted_turn = |turn: &Value| {
                        let target = &turn["cause"]["Event"]["Observed"]["record"];
                        target["revision"] == before["scrollRevision"]
                            && target["session"] == before["scrollSession"]
                            && target["node"] == before["scrollNode"]
                            && target["node_generation"] == before["scrollGeneration"]
                            && turn["verdict"] == "Accepted"
                            && turn["writes"]
                                .as_array()
                                .is_some_and(|writes| writes.len() == 1)
                    };
                    match seed {
                        "rotation-cancels-scroll-observer" => {
                            assert_eq!(before["identitySent"], 0, "{record}");
                            assert!(shown_label(after, "Edges: 0"), "{record}");
                        }
                        "reports-reset-offset" => assert_eq!(before["identitySent"], 2, "{record}"),
                        _ => {}
                    }
                    before["identitySent"] == 1
                        && (!development
                            || before["identityTurns"].as_array().is_some_and(
                                |turns| matches!(turns.as_slice(), [turn] if accepted_turn(turn)),
                            ))
                        && shown_label(after, "Edges: 1")
                } else {
                    assert!(
                        before["laterRevision"].as_u64() > before["scrollRevision"].as_u64(),
                        "{before}"
                    );
                    let target_matches = !development
                        || before["identityTurns"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|turn| {
                                let target = &turn["cause"]["Event"]["Observed"]["record"];
                                target["revision"] == before["scrollRevision"]
                                    && target["session"] == before["scrollSession"]
                                    && target["node"] == before["scrollNode"]
                                    && target["node_generation"] == before["scrollGeneration"]
                                    && turn["verdict"] == "Dropped"
                                    && turn["writes"].as_array().is_some_and(Vec::is_empty)
                            });
                    before["identitySent"] == 1 && target_matches && shown_label(after, "Edges: 0")
                };
                eprintln!("{change}, image={images}, development={development}, seed={seed:?}: {} reports, callback revision {}, later revision {}", before["identitySent"], before["scrollRevision"], before["laterRevision"]);
                assert_eq!(accepted, seed.is_empty(), "{record}");
            }
        }
        Ok(())
    })();
    let deleted = device.delete();
    result?;
    deleted
}

fn rotation_source(rows: usize, images: bool) -> String {
    let template = include_str!("field_rotation.contract");
    let image = concat!(
        r#"            image "symbol:star" width=16 height=16"#,
        "\n"
    );
    assert_eq!(template.matches("range(8)").count(), 1);
    assert_eq!(template.matches(image).count(), 1);
    let source = template.replacen("range(8)", &format!("range({rows})"), 1);
    if images {
        source
    } else {
        source.replacen(image, "", 1)
    }
}

fn vector_rotation_source(rows: usize) -> String {
    let source = rotation_source(rows, true);
    let image = "            image \"symbol:star\" width=16 height=16\n";
    let svg = concat!(
        "            svg width=16 height=16 viewBox=\"0 0 16 16\" fill=\"blue\"\n",
        "              circle cx=8 cy=8 r=6\n",
    );
    assert_eq!(source.matches(image).count(), 1);
    source.replacen(image, svg, 1)
}

#[test]
fn rotation_route_selects_its_authored_publisher() {
    for images in [true, false] {
        let plan = contract::compile(&rotation_source(8, images)).unwrap();
        assert!(exact_apple_tool::selection::reports(&plan));
        assert_eq!(
            exact_apple_tool::selection::native(&plan, "Image"),
            images,
            "the scrolled route selects the image companion with the authored image"
        );
    }
    let vector = contract::compile(&vector_rotation_source(8)).unwrap();
    assert!(exact_apple_tool::selection::reports(&vector));
    assert!(exact_apple_tool::selection::native(&vector, "Svg"));
    assert!(!exact_apple_tool::selection::native(&vector, "Image"));
}

fn check_scroll_entry(
    product: &Product,
    publisher: &str,
    development: bool,
) -> std::result::Result<(), String> {
    // These symbols come from the linked executable before the build strips it.
    let path = product.bundle.parent().unwrap().join("symbols.txt");
    let symbols = fs::read_to_string(&path).map_err(|e| e.to_string())?;
    let defines = |name| {
        symbols
            .lines()
            .any(|line| line.split_whitespace().next_back() == Some(name) && line.contains(" T "))
    };
    let image = defines("_exact_images_clock_shown_scrolled");
    let core = defines("_exact_clock_shown_scrolled");
    let companion = publisher != "core";
    if (image, core) != (companion, !companion || development) {
        return Err(format!(
            "linked scroll entries differ from the expected publisher: image={image}, core={core}, development={development}"
        ));
    }
    let map = fs::read(path.with_file_name("link.map")).map_err(|e| e.to_string())?;
    let vector_archive = String::from_utf8_lossy(&map).lines().any(|line| {
        line.starts_with('[')
            && line.contains("/rust-vectors")
            && line.contains("/libexact_apple_image_reports.a(")
    });
    if vector_archive != (publisher == "vector") {
        return Err(format!(
            "the {publisher} product has vector scroll archive: {vector_archive}"
        ));
    }
    Ok(())
}

#[test]
#[ignore = "rotates a UIKit window and scrolls its landscape list"]
fn rotated_viewport_precedes_scroll_report() -> Result<()> {
    prepare_native()?;
    let mut device = Simulator::named(&format!("phase-rotation-{}", std::process::id()))?;
    let result = (|| -> Result<()> {
        for (rows, development, publisher) in [
            (8, true, "image"),
            (64, true, "image"),
            (8, false, "image"),
            (64, false, "image"),
            (8, true, "core"),
            (64, true, "core"),
            (8, false, "core"),
            (64, false, "core"),
            (8, true, "vector"),
            (64, true, "vector"),
            (8, false, "vector"),
            (64, false, "vector"),
        ] {
            let contract = if publisher == "vector" {
                vector_rotation_source(rows)
            } else {
                rotation_source(rows, publisher == "image")
            };
            let source = source_with(
                &contract,
                &format!("rotation-{publisher}-{rows}"),
                "",
                false,
                false,
            );
            let seeds: &[&str] = if development && rows == 8 && publisher == "image" {
                &[
                    "rotation-cancels-scroll-observer",
                    "",
                    "uses-core-scroll-target",
                    "reports-reset-offset",
                    "scroll-republishes-after-ack",
                ]
            } else {
                &[""]
            };
            for &seed in seeds {
                // UIKit remembers the requested geometry for the bundle it just rotated.
                let name = if seed.is_empty() {
                    format!("phase-rotation-{publisher}-{rows}")
                } else {
                    format!("phase-rotation-{publisher}-{rows}-{seed}")
                };
                let product = build::build_app_from(
                    Options {
                        simulator: true,
                        development,
                        reference: false,
                    },
                    &name,
                    &source,
                )?;
                check_scroll_entry(&product, publisher, development)?;
                if publisher == "core" {
                    let why = check_scroll_entry(&product, "image", development).unwrap_err();
                    assert!(why.contains("image=false, core=true"), "{why}");
                    eprintln!("core-only product refused as a companion: {why}");
                }
                if publisher == "image" {
                    let why = check_scroll_entry(&product, "vector", development).unwrap_err();
                    assert!(why.contains("vector scroll archive: false"), "{why}");
                }
                let plist = product.bundle.join("Info.plist");
                exact_apple_tool::run(
                    "/usr/bin/plutil",
                    &exact_apple_tool::strings(&[
                        "-insert",
                        "UISupportedInterfaceOrientations",
                        "-json",
                        r#"["UIInterfaceOrientationPortrait","UIInterfaceOrientationLandscapeRight"]"#,
                        plist.to_str().unwrap(),
                    ]),
                )?;
                let mut step = json!({"edits":"rotating", "rotate":"yes"});
                if seed == "rotation-cancels-scroll-observer" {
                    step["expect-refusal"] =
                        json!("walk did not post the scroll before the deadline");
                }
                let record = walk_capturing(&mut device, &product, "/", &[step], seed, |_| false)?;
                if seed == "rotation-cancels-scroll-observer" {
                    eprintln!(
                        "cancelled observer refused: {}",
                        record["walk"][1]["refusal"]
                    );
                    continue;
                }
                let start = &record["walk"][0];
                let portrait = &start["portraitViewport"];
                let report = &start["rotationReport"];
                let landscape = &report["viewport"];
                let end = &record["walk"][1];
                let wrong_entry = seed == "uses-core-scroll-target";
                let excess = seed == "reports-reset-offset";
                let republished = seed == "scroll-republishes-after-ack";
                eprintln!(
                    "{publisher}: rows={rows}, development={development}, seed={seed:?}: portrait {portrait} at {}, report {report}, final scroll {}, turns {}",
                    start["portraitRevision"], end["scroll"], start["rotationTurns"]
                );
                assert_eq!(report["edgesBefore"], "Edges: 0", "{report}");
                assert!(portrait[0].as_f64().unwrap() < portrait[1].as_f64().unwrap());
                assert!(landscape[0].as_f64().unwrap() > landscape[1].as_f64().unwrap());
                assert!(
                    report["revision"].as_u64().unwrap()
                        > start["portraitRevision"].as_u64().unwrap()
                );
                assert_eq!(report["callbackRevision"], report["revision"], "{report}");
                assert_eq!(
                    report["vectors"],
                    usize::from(publisher == "vector"),
                    "{report}"
                );
                let first_take = start["afterFirstTake"]
                    .as_u64()
                    .expect("first take witness");
                let last_take = report["after"].as_u64().unwrap();
                if republished {
                    assert!(last_take > first_take, "{record}");
                    assert_eq!(report["sent"], 1, "{report}");
                    assert!(shown_label(end, "Edges: 1"), "{record}");
                    eprintln!("second-publication seed refused: first take {first_take}, final revision {last_take}");
                    continue;
                }
                assert_eq!(last_take, first_take, "the follow-up published: {record}");
                if excess {
                    assert_eq!(report["sent"], 2, "{report}");
                    eprintln!("excess-report seed refused: two reports after one scroll");
                } else {
                    assert_eq!(report["sent"], 1, "{report}");
                }
                for axis in 0..2 {
                    let published = report["port"][axis].as_f64().unwrap();
                    let drawn = report["scrollBounds"][axis].as_f64().unwrap();
                    assert!((published - drawn).abs() < 1.0, "{report}");
                    assert!((published - end["scroll"][axis + 2].as_f64().unwrap()).abs() < 1.0);
                }
                let offset = report["offset"].as_f64().unwrap();
                assert!(offset > 0.0 && (offset - report["maximum"].as_f64().unwrap()).abs() < 1.0);
                assert!(
                    (offset - report["settledOffset"].as_f64().unwrap()).abs() < 1.0,
                    "{report}"
                );
                assert!(shown_label(end, "Model: rotating"), "{record}");
                assert_eq!(end["refusal"], "", "{record}");
                if development {
                    // The flush attempts publication once and a presented change schedules one follow-up.
                    let published =
                        report["after"].as_u64().unwrap() > report["revision"].as_u64().unwrap();
                    assert_eq!(report["takes"], if published { 2 } else { 1 }, "{report}");
                    let turns = start["rotationTurns"].as_array().unwrap();
                    let scrolls: Vec<_> = turns
                        .iter()
                        .filter(|turn| {
                            turn["cause"]["Event"]["Observed"]["record"]["kind"]
                                == exact_scene::Observed::Scroll as u32
                        })
                        .collect();
                    assert_eq!(scrolls.len(), 1 + usize::from(excess), "{turns:?}");
                    let turn = scrolls.last().unwrap();
                    let verdict = if wrong_entry { "Dropped" } else { "Accepted" };
                    assert_eq!(turn["verdict"], verdict, "{turn}");
                    let observed = &turn["cause"]["Event"]["Observed"];
                    let target = &observed["record"];
                    assert_eq!(target["session"], report["session"]);
                    assert_eq!(target["revision"], report["revision"]);
                    assert_eq!(target["node"], report["node"]);
                    assert_eq!(target["node_generation"], report["generation"]);
                    let bytes: Vec<_> = observed["value"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|byte| u8::try_from(byte.as_u64().unwrap()).unwrap())
                        .collect();
                    assert_eq!(target["value_count"], bytes.len());
                    let (delivered, maximum) = std::str::from_utf8(&bytes)
                        .unwrap()
                        .split_once('/')
                        .unwrap();
                    for (value, expected) in [
                        (delivered, offset),
                        (maximum, report["maximum"].as_f64().unwrap()),
                    ] {
                        assert!(
                            (value.parse::<f64>().unwrap() - expected).abs() < 0.001,
                            "{observed}"
                        );
                    }
                    if !excess {
                        assert_eq!(turns.len(), 1, "{turns:?}");
                    }
                }
                let edges = if wrong_entry { "Edges: 0" } else { "Edges: 1" };
                assert!(shown_label(end, edges), "{record}");
            }
        }
        Ok(())
    })();
    let deleted = device.delete();
    result?;
    deleted?;
    scroll_keeps_its_callback_identity()?;
    a_retired_list_report_leaves_the_screen_visible()?;
    rebound_field_delivers_its_generation_in_release()
}
