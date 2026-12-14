use super::*;

#[path = "secure_completions.rs"]
mod secure_completions;

const REVEAL_DRAFT: &str = r#"routes nav
  home "/"

component App
  state saved = "Initial"
  state changes = 0
  state returns = 0
  state revealed = false
  state mounted = true
  state disabled = false
  state readOnly = false
  action store(value: string)
    saved = value
    changes = changes + 1
  action submit
    returns = returns + 1
  action reveal
    revealed = true
  action hide
    revealed = false
  action assign
    saved = "Assigned"
  action toggle
    disabled = !disabled
  action mount
    mounted = !mounted
  action lock
    revealed = false
    readOnly = true
  action unlock
    revealed = true
    readOnly = false
  view
    main display="flex" navigationKey=`${top(nav).id}` width="100%" height="100%"
      for entry in stack(nav) key=entry.id
        column navigationKey=`${entry.id}`
          if mounted
            input type=(revealed ? "text" : "password") value=saved change=store submit=submit disabled=disabled readonly=readOnly aria-label="Edit"
          input type="text" value=saved change=store aria-label="Plain"
          input readonly=false aria-label="Other"
          button press=reveal aria-label="Reveal"
            text "Reveal"
          button press=hide aria-label="Hide"
            text "Hide"
          button press=assign aria-label="Assign"
            text "Assign"
          button press=mount aria-label="Mount"
            text "Mount"
          button press=toggle aria-label="Toggle enabled"
            text "Toggle enabled"
          button press=reveal aria-label="Fill queue"
            text "Fill queue"
          button press=lock aria-label="Lock"
            text "Lock"
          button press=unlock aria-label="Unlock"
            text "Unlock"
          text `Model: ${saved} (${changes})`
          text `Returns: ${returns}`
"#;

#[test]
#[ignore = "settles captured text through UIKit in both publications"]
fn secure_field_drafts_keep_their_capture_type() -> Result<()> {
    composition_device("secure-field-drafts", |device| {
        let mut failures = Vec::new();
        composition_products(
            device,
            REVEAL_DRAFT,
            "phase-field-lifetime",
            |device, product, development| {
                for (settle, captured_secure) in [
                    ("blur", true),
                    ("return", true),
                    ("marked", true),
                    ("ordinary", false),
                    ("cancel", false),
                    ("retire", false),
                    ("assign", false),
                ] {
                    if let Err(error) = reveal_draft(
                        device,
                        product,
                        development,
                        settle,
                        captured_secure,
                        DraftSeed::None,
                    ) {
                        failures.push(format!("development={development}, {settle}: {error}"));
                    }
                }
                if development {
                    match reveal_draft(
                        device,
                        product,
                        development,
                        "blur",
                        true,
                        DraftSeed::DropCapture,
                    ) {
                        Err(error) if error.to_string() == "capture policy in turn cause" => {
                            eprintln!("dropping the capture type exposed the turn cause");
                        }
                        other => {
                            failures.push(format!("the seed needs a cause disclosure: {other:?}"))
                        }
                    }
                    match reveal_draft(
                        device,
                        product,
                        development,
                        "return",
                        true,
                        DraftSeed::OmitReturnSettlement,
                    ) {
                        Err(error)
                            if error.to_string()
                                == "Return must save the held text immediately" =>
                        {
                            eprintln!("Return settlement seed failed before blur");
                        }
                        other => failures.push(format!(
                            "the Return settlement seed needs an unsettled draft: {other:?}"
                        )),
                    }
                }
                for live_trait_only in [false, true] {
                    if let Err(error) =
                        ordinary_draft_return(device, product, development, live_trait_only, false)
                    {
                        failures.push(format!("development={development}, ordinary Return liveTraitOnly={live_trait_only}: {error}"));
                        continue;
                    }
                    if development && live_trait_only {
                        match ordinary_draft_return(device, product, true, true, true) {
                            Err(error)
                                if error.to_string()
                                    == "ordinary Return capture policy in cause" =>
                            {
                                eprintln!("Return resampling seed hid the ordinary capture");
                            }
                            other => failures.push(format!(
                                "the Return resampling seed needs private text: {other:?}"
                            )),
                        }
                    }
                }
                if let Err(error) =
                    change_draft_after_assignment(device, product, development, false)
                {
                    failures.push(format!(
                        "development={development}, change-only assignment: {error}"
                    ));
                } else if development {
                    match change_draft_after_assignment(device, product, true, true) {
                        Err(error)
                            if error.to_string().starts_with("completion cause disclosed:") =>
                        {
                            eprintln!("change-only assignment seed: {error}");
                        }
                        other => failures.push(format!(
                            "the change-only assignment seed needs a cause disclosure: {other:?}"
                        )),
                    }
                }
                Ok(())
            },
        )?;
        let input = "change=store submit=submit";
        assert_eq!(REVEAL_DRAFT.matches(input).count(), 1);
        let initial = "state saved = \"Initial\"";
        assert_eq!(REVEAL_DRAFT.matches(initial).count(), 1);
        let input_fixture = REVEAL_DRAFT
            .replacen(input, "input=store submit=submit", 1)
            .replacen(initial, "state saved = \"\"", 1);
        composition_products(
            device,
            &input_fixture,
            "phase-field-lifetime",
            |device, product, development| {
                for size in [1, 8] {
                    if let Err(error) = secure_completions::same_turn_completion(
                        device,
                        product,
                        development,
                        size,
                        false,
                    ) {
                        failures.push(format!(
                            "development={development}, same-turn completion, size={size}: {error}"
                        ));
                    }
                }
                if development {
                    match secure_completions::same_turn_completion(device, product, true, 1, true) {
                        Err(error)
                            if error
                                .to_string()
                                .starts_with("Fresh ordinary edit cause masked:") =>
                        {
                            eprintln!("same-turn capture seed: {error}");
                        }
                        other => failures.push(format!(
                            "the same-turn capture seed needs a masked ordinary cause: {other:?}"
                        )),
                    }
                }
                secure_completions::unmarked_return(device, product, development, &mut failures);
                for size in [1, 8] {
                    if let Err(error) = secure_completions::readonly_composition(
                        device,
                        product,
                        development,
                        size,
                        false,
                    ) {
                        failures.push(format!(
                            "development={development}, readonly composition, size={size}: {error}"
                        ));
                    }
                }
                if development {
                    match secure_completions::readonly_composition(device, product, true, 1, true) {
                        Err(error)
                            if error
                                .to_string()
                                .starts_with("Readonly completion cause disclosed:") =>
                        {
                            eprintln!("readonly capture seed: {error}");
                        }
                        other => failures.push(format!(
                            "the readonly capture seed needs a cause disclosure: {other:?}"
                        )),
                    }
                }
                for case in [
                    CompositionCase::Reveal,
                    CompositionCase::RepeatSecure,
                    CompositionCase::Assignment,
                ] {
                    if let Err(error) =
                        private_composition(device, product, development, case, false)
                    {
                        failures.push(format!(
                            "development={development}, composition {case:?}: {error}"
                        ));
                        continue;
                    }
                    if development {
                        match private_composition(device, product, development, case, true) {
                            Err(error) if error.to_string() == "composition cause disclosed" => {
                                eprintln!("development composition {case:?} seed exposed the completion cause");
                            }
                            other => failures.push(format!(
                                "development composition {case:?} seed needs a cause disclosure: {other:?}"
                            )),
                        }
                    }
                }
                Ok(())
            },
        )?;
        assert!(failures.is_empty(), "{}", failures.join("\n"));
        Ok(())
    })
}

fn change_draft_after_assignment(
    device: &mut Simulator,
    product: &Product,
    development: bool,
    drop_capture: bool,
) -> Result<()> {
    const MARKED: &str = "marked-change-7c9f";
    const FINAL: &str = "marked-change-7c9fx";
    let mut steps = vec![
        json!({"focus":"Edit"}),
        json!({"compose-undelivered":MARKED, "deliver-marked":"yes", "field-turns":"yes"}),
        json!({"press":"Assign"}),
        json!({"press":"Reveal"}),
    ];
    if drop_capture {
        steps.push(json!({"drop-composition-capture":"yes"}));
    }
    steps.extend([
        json!({"compose-undelivered":FINAL, "deliver-marked":"yes", "field-turns":"yes"}),
        json!({"focus":"Other", "field-turns":"yes"}),
    ]);
    let record = walk_capturing(device, product, "/", &steps, "", |_| false)?;
    let states = record["walk"].as_array().unwrap();
    let candidate = &states[states.len() - 2];
    let completed = states.last().unwrap();
    if states[2]["edit"]["secure"] != true
        || states[2]["edit"]["marked"] != true
        || states[3]["edit"]["marked"] != true
        || states[3]["edit"]["text"] != MARKED
        || !shown_label(&states[3], "Model: Assigned (0)")
        || states[4]["edit"]["secure"] != false
        || states[4]["edit"]["focused"] != true
        || states[4]["editNode"] != states[2]["editNode"]
        || states[4]["editGeneration"] != states[2]["editGeneration"]
        || candidate["edit"]["text"] != FINAL
        || !shown_label(candidate, "Model: Assigned (0)")
        || !shown_label(completed, &format!("Model: {FINAL} (1)"))
    {
        return Err(
            format!("assignment and Reveal must hold the candidate until blur: {record}").into(),
        );
    }
    if development {
        assert!(!candidate["fieldTurns"]
            .as_array()
            .unwrap()
            .iter()
            .any(is_text_turn));
        let turns: Vec<_> = completed["fieldTurns"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|turn| is_text_turn(turn))
            .collect();
        let [turn] = turns.as_slice() else {
            return Err(format!("blur must accept one text turn, got {}", turns.len()).into());
        };
        assert_eq!(turn["verdict"], "Accepted");
        for part in ["cause", "writes"] {
            if contains_text(&turn[part], MARKED) {
                return Err(format!("completion {part} disclosed: {}", turn[part]).into());
            }
        }
    }
    eprintln!("development={development}, change-only assignment: one text edit on blur");
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CompositionCase {
    Reveal,
    RepeatSecure,
    Assignment,
}

fn private_composition(
    device: &mut Simulator,
    product: &Product,
    development: bool,
    case: CompositionCase,
    drop_capture: bool,
) -> Result<()> {
    const MARKED: &str = "marked-input-7c9f";
    let repeat_secure = case == CompositionCase::RepeatSecure;
    let assignment = case == CompositionCase::Assignment;
    let final_text = if assignment {
        "marked-input-7c9fx"
    } else {
        "marked-input-7c9f-committed"
    };
    let mut steps = vec![json!({"focus":"Edit"})];
    if repeat_secure {
        steps.push(json!({"press":"Reveal"}));
    }
    steps.push(json!({"compose-undelivered":MARKED, "deliver-marked":"yes", "field-turns":"yes"}));
    let initially_marked = steps.len();
    if repeat_secure {
        steps.extend([
            json!({"press":"Hide"}),
            json!({"compose-undelivered":MARKED, "deliver-marked":"yes", "field-turns":"yes"}),
        ]);
    }
    let securely_marked = steps.len();
    if assignment {
        steps.push(json!({"press":"Assign"}));
    }
    let before_reveal = steps.len();
    steps.extend([
        json!({"press":"Reveal"}),
        json!({"compose-undelivered":final_text}),
        json!({"commit-marked":"yes", "field-turns":"yes"}),
    ]);
    if drop_capture {
        let clear = if assignment {
            before_reveal
        } else {
            steps.len() - 1
        };
        steps[clear]["drop-composition-capture"] = json!("yes");
    }
    let record = walk_capturing(device, product, "/", &steps, "", |_| false)?;
    let states = record["walk"].as_array().unwrap();
    let completed = states.last().unwrap();
    if states[initially_marked]["edit"]["secure"] != !repeat_secure
        || states[initially_marked]["edit"]["marked"] != true
        || !shown_label(&states[initially_marked], &format!("Model: {MARKED} (1)"))
        || states[securely_marked]["edit"]["secure"] != true
        || states[securely_marked]["edit"]["marked"] != true
        || states[securely_marked]["edit"]["text"] != MARKED
        || states[before_reveal]["edit"]["marked"] != true
        || states[before_reveal]["edit"]["text"] != MARKED
        || states[before_reveal + 1]["edit"]["secure"] != false
        || states[before_reveal + 1]["editNode"] != states[initially_marked]["editNode"]
        || states[before_reveal + 1]["editGeneration"] != states[initially_marked]["editGeneration"]
        || !shown_label(
            &states[before_reveal + 2],
            &if assignment {
                "Model: Assigned (1)".into()
            } else {
                format!("Model: {MARKED} (1)")
            },
        )
        || states[states.len() - 2]["committedBuffer"] != final_text
        || completed["edit"]["marked"] != false
        || !shown_label(completed, &format!("Model: {final_text} (2)"))
    {
        return Err(format!(
            "composition must deliver one marked input and a different completion: {record}"
        )
        .into());
    }
    if development {
        let turns = completed["fieldTurns"].as_array().unwrap();
        let edits: Vec<_> = turns.iter().filter(|turn| is_text_turn(turn)).collect();
        let [marked, completion] = edits.as_slice() else {
            return Err(format!("composition expected two text turns, got {}", edits.len()).into());
        };
        for (turn, when) in [(marked, "marked"), (completion, "composition")] {
            assert_eq!(turn["verdict"], "Accepted");
            for part in ["cause", "writes"] {
                let visible = repeat_secure && when == "marked";
                if contains_text(&turn[part], MARKED) != visible {
                    let observation = if visible { "missing" } else { "disclosed" };
                    return Err(format!("{when} {part} {observation}").into());
                }
            }
        }
    }
    eprintln!("development={development} composition {case:?}: marked input and changed completion accepted");
    Ok(())
}

fn is_text_turn(row: &Value) -> bool {
    let event = &row["cause"]["Event"];
    event.get("Text").is_some() || event["Shown"]["input"].get("Text").is_some()
}

fn contains_text(part: &Value, sample: &str) -> bool {
    let text = part.to_string();
    let octets = sample
        .as_bytes()
        .iter()
        .map(u8::to_string)
        .collect::<Vec<_>>()
        .join(",");
    text.contains(sample) || text.contains(&octets)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DraftSeed {
    None,
    DropCapture,
    OmitReturnSettlement,
}

fn reveal_draft(
    device: &mut Simulator,
    product: &Product,
    development: bool,
    settle: &str,
    captured_secure: bool,
    seed: DraftSeed,
) -> Result<()> {
    const HELD: &str = "held-input-7c9f";
    const EXTENDED: &str = "held-input-7c9f-continued";
    const FRESH: &str = "fresh-input-04ea";
    let focus = json!({"focus":"Edit"});
    let reveal = json!({"press":"Reveal", "field-turns":"yes"});
    let blur = json!({"focus":"Other", "field-turns":"yes"});
    let mut steps = vec![focus.clone()];
    if settle == "ordinary" {
        steps.push(reveal.clone());
    } else if settle == "marked" {
        steps
            .push(json!({"compose-undelivered":HELD, "deliver-marked":"yes", "field-turns":"yes"}));
        steps.push(reveal.clone());
        steps.push(json!({"commit-marked":"yes"}));
    } else {
        steps.push(json!({"edit":HELD}));
        steps.push(reveal);
        if settle == "blur" {
            steps.push(json!({"edit":EXTENDED}));
        }
    }
    let expected = match settle {
        "return" => {
            let mut done = json!({"keyboard-return":"Edit", "field-turns":"yes"});
            if seed == DraftSeed::OmitReturnSettlement {
                done["omit-return-settlement"] = json!("yes");
            }
            steps.push(done);
            steps.push(blur.clone());
            format!("Model: {HELD} (1)")
        }
        "cancel" => {
            steps.push(json!({"press":"Toggle enabled"}));
            steps.push(blur.clone());
            steps.push(json!({"press":"Toggle enabled", "field-turns":"yes"}));
            "Model: Initial (0)".into()
        }
        "assign" => {
            steps.push(json!({"press":"Assign"}));
            steps.push(blur.clone());
            "Model: Assigned (0)".into()
        }
        "retire" => {
            steps.push(json!({"press":"Mount"}));
            steps.push(json!({"press":"Mount", "field-turns":"yes"}));
            "Model: Initial (0)".into()
        }
        "ordinary" => "Model: Initial (0)".into(),
        _ => {
            let mut finish = blur.clone();
            if seed == DraftSeed::DropCapture {
                finish["drop-draft-capture"] = json!("yes");
            }
            steps.push(finish);
            let value = if settle == "blur" { EXTENDED } else { HELD };
            format!("Model: {value} (1)")
        }
    };
    let settled = steps.len();
    steps.extend([focus, json!({"edit":FRESH}), blur.clone()]);
    steps.extend([
        json!({"focus":"Plain"}),
        json!({"editor":"Plain", "edit":"always-ordinary-9afa"}),
        blur,
    ]);
    let record = walk_capturing(device, product, "/", &steps, "", |_| false)?;
    let states = record["walk"].as_array().unwrap();
    let check = |holds, message: &str| -> Result<()> {
        if holds {
            Ok(())
        } else {
            Err(message.to_owned().into())
        }
    };
    let reveal_at = if settle == "ordinary" { 2 } else { 3 };
    check(states[1]["edit"]["secure"] == true, "capture starts secure")?;
    check(
        states[reveal_at]["edit"]["secure"] == false
            && states[reveal_at]["edit"]["focused"] == true
            && states[reveal_at]["editNode"] == states[1]["editNode"]
            && states[reveal_at]["editGeneration"] == states[1]["editGeneration"],
        "Reveal preserves the focused editor",
    )?;
    if settle == "marked" {
        check(
            states[2]["edit"]["marked"] == true && states[2]["edit"]["secure"] == true,
            "UIKit held marked text",
        )?;
        if development {
            check(
                !states[2]["fieldTurns"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(is_text_turn),
                "change-only composition waits for settlement",
            )?;
        }
    }
    if settle == "return" {
        check(
            shown_label(&states[settled - 1], &expected),
            "Return must save the held text immediately",
        )?;
        check(
            shown_label(&states[settled - 1], "Returns: 1")
                && shown_label(&states[settled], "Returns: 1"),
            "Return must run its submit action exactly once",
        )?;
        if development {
            for state in &states[settled - 1..=settled] {
                let edits: Vec<_> = state["fieldTurns"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|turn| is_text_turn(turn))
                    .collect();
                check(
                    edits.len() == 1 && edits[0]["verdict"] == "Accepted",
                    "Return accepts one edit and blur adds none",
                )?;
            }
        }
    }
    check(shown_label(&states[settled], &expected), "held settlement")?;
    let changes = if captured_secure { 3 } else { 2 };
    check(
        shown_label(
            &states[settled + 3],
            &format!("Model: {FRESH} ({})", changes - 1),
        ),
        "fresh settlement",
    )?;
    let last = states.last().unwrap();
    check(
        shown_label(last, &format!("Model: always-ordinary-9afa ({changes})")),
        "ordinary field settlement",
    )?;
    if development {
        let rows = last["fieldTurns"].as_array().unwrap();
        let text_turns: Vec<_> = rows.iter().filter(|row| is_text_turn(row)).collect();
        check(
            text_turns.len() == changes,
            "exactly one turn for each settled edit",
        )?;
        for (index, turn) in text_turns.into_iter().enumerate() {
            check(turn["verdict"] == "Accepted", "accepted edit")?;
            let sample = match index {
                0 if captured_secure && settle == "blur" => EXTENDED,
                0 if captured_secure => HELD,
                _ if index + 1 == changes => "always-ordinary-9afa",
                _ => FRESH,
            };
            let ordinary = index != 0 || !captured_secure;
            for part in ["cause", "writes"] {
                let matches_policy = contains_text(&turn[part], sample) == ordinary;
                let original_is_private = settle == "ordinary" || !contains_text(&turn[part], HELD);
                if !matches_policy || !original_is_private {
                    eprintln!(
                        "{settle} edit {}: {part} {}, accepted cause {}",
                        index + 1,
                        turn[part],
                        turn["cause"]
                    );
                    return Err(format!("capture policy in turn {part}").into());
                }
            }
            if settle == "marked" && index == 0 {
                eprintln!("change-only marked settlement cause: {}", turn["cause"]);
            }
        }
    }
    eprintln!("development={development}, {settle}: {changes} accepted text edits");
    Ok(())
}

fn ordinary_draft_return(
    device: &mut Simulator,
    product: &Product,
    development: bool,
    live_trait_only: bool,
    resample: bool,
) -> Result<()> {
    const DRAFT: &str = "ordinary-return-80ea";
    let make_secure = if live_trait_only {
        json!({"secure-editor-trait":"yes", "field-turns":"yes"})
    } else {
        json!({"press":"Hide", "field-turns":"yes"})
    };
    let mut done = json!({"keyboard-return":"Edit", "field-turns":"yes"});
    if resample {
        done["resample-held-capture"] = json!("yes");
    }
    let steps = [
        json!({"focus":"Edit"}),
        json!({"press":"Reveal"}),
        json!({"edit":DRAFT}),
        make_secure,
        done,
        json!({"focus":"Other", "field-turns":"yes"}),
    ];
    let record = walk_capturing(device, product, "/", &steps, "", |_| false)?;
    let states = record["walk"].as_array().unwrap();
    assert_eq!(states[3]["edit"]["secure"], false);
    assert_eq!(states[4]["edit"]["secure"], true);
    assert_eq!(states[4]["edit"]["text"], DRAFT);
    assert_eq!(states[4]["editGeneration"], states[3]["editGeneration"]);
    assert!(shown_label(&states[4], "Model: Initial (0)"));
    for state in &states[5..] {
        assert!(shown_label(state, &format!("Model: {DRAFT} (1)")));
        assert!(shown_label(state, "Returns: 1"));
    }
    if development {
        assert!(!states[4]["fieldTurns"]
            .as_array()
            .unwrap()
            .iter()
            .any(is_text_turn));
        for state in &states[5..] {
            let edits: Vec<_> = state["fieldTurns"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|turn| is_text_turn(turn))
                .collect();
            let [turn] = edits.as_slice() else {
                return Err("ordinary Return must accept one edit".into());
            };
            assert_eq!(turn["verdict"], "Accepted");
            for part in ["cause", "writes"] {
                if contains_text(&turn[part], DRAFT) != live_trait_only {
                    return Err(format!("ordinary Return capture policy in {part}").into());
                }
            }
        }
    }
    eprintln!("development={development} liveTraitOnly={live_trait_only}: ordinary draft returned once, with no change on blur");
    Ok(())
}

const COMPOSITION: &str = r#"routes nav
  home "/"

component App
  state value = ""
  state inputs = 0
  state submitted = ""
  state returns = 0
  action edit(v: string)
    inputs = inputs + 1
    value = v
  action assign
    value = "Assigned"
  action submit
    returns = returns + 1
    submitted = value
  view
    main display="flex" navigationKey=`${top(nav).id}` width="100%" height="100%"
      for e in stack(nav) key=e.id
        column navigationKey=`${e.id}` width="100%" height="100%"
          input value=value input=edit submit=submit aria-label="Edit"
          button press=assign aria-label="Assign" width=96 height=44
            text "Assign"
          text `Model: ${value} (${inputs})` width=240 height=32
          text `Submit: ${submitted} (${returns})` width=240 height=32
"#;

fn composition_products(
    device: &mut Simulator,
    fixture: &str,
    name: &str,
    mut check: impl FnMut(&mut Simulator, &Product, bool) -> Result<()>,
) -> Result<()> {
    let source = source_with(fixture, name, "", false, false);
    for development in [true, false] {
        let product = build::build_app_from(
            Options {
                simulator: true,
                development,
                reference: false,
            },
            name,
            &source,
        )?;
        check(device, &product, development)?;
    }
    Ok(())
}

fn composition_device(name: &str, check: impl FnOnce(&mut Simulator) -> Result<()>) -> Result<()> {
    prepare_native()?;
    let mut device = Simulator::named(&format!("{name}-{}", std::process::id()))?;
    let result = check(&mut device);
    let deleted = device.delete();
    result.and(deleted)
}

#[test]
#[ignore = "orders a UIKit composition, a held assignment and a newer editor observation"]
fn postponed_assignment_follows_the_buffered_candidate() -> Result<()> {
    composition_device("field-composition", check_postponed_assignment)
}

fn check_postponed_assignment(device: &mut Simulator) -> Result<()> {
    let mut failures = Vec::new();
    composition_products(
        device,
        COMPOSITION,
        "phase-field-composition",
        |device, product, development| {
            for (newer, seed) in [(false, ""), (true, ""), (false, "field-drops-postponed")] {
                if !development && !seed.is_empty() {
                    continue;
                }
                let mut steps = vec![
                    json!({"compose-undelivered":"か", "deliver-marked":"yes", "probe-field-writes":"yes"}),
                    json!({"compose-undelivered":"き"}),
                    json!({"press":"Assign"}),
                ];
                if newer {
                    steps.push(json!({"compose-undelivered":"く", "deliver-marked":"yes"}));
                }
                steps.push(json!({"unmark":"yes"}));
                let record = walk_capturing(device, product, "/", &steps, seed, |_| false)?;
                let states = record["walk"].as_array().unwrap();
                assert_eq!(states[1]["edit"]["text"], "か", "{record}");
                assert!(shown_label(&states[1], "Model: か (1)"), "{record}");
                assert_eq!(states[2]["edit"]["text"], "き", "{record}");
                assert_eq!(states[3]["edit"]["text"], "き", "{record}");
                assert_eq!(states[3]["edit"]["marked"], true, "{record}");
                assert!(shown_label(&states[3], "Model: Assigned (1)"), "{record}");
                let (before, end) = (&states[states.len() - 2], states.last().unwrap());
                let writes =
                    end["fieldWrites"].as_u64().unwrap() - before["fieldWrites"].as_u64().unwrap();
                let (text, model) = if newer {
                    ("く", "Model: く (2)")
                } else {
                    ("Assigned", "Model: Assigned (1)")
                };
                let agrees = end["edit"]["marked"] == false
                    && end["edit"]["text"] == text
                    && shown_label(end, model)
                    && writes == u64::from(!newer);
                eprintln!("development={development} newer={newer} seed={seed:?}: editor {}, writes {writes}", end["edit"]["text"]);
                if !seed.is_empty() {
                    assert!(
                        !agrees
                            && end["edit"]["text"] == "き"
                            && writes == 0
                            && shown_label(end, model),
                        "{end}"
                    );
                } else if !agrees {
                    failures.push(format!("development={development} newer={newer}: expected {text}, {model} and {} writes, saw {end}", u64::from(!newer)));
                }
            }
            Ok(())
        },
    )?;
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    Ok(())
}

#[test]
#[ignore = "delivers UIKit Return in the same callback turn as unmark"]
fn return_between_unmark_and_settlement_delivers_once() -> Result<()> {
    composition_device("field-composition-return", check_composition_return)
}

fn check_composition_return(device: &mut Simulator) -> Result<()> {
    let mut failures = Vec::new();
    composition_products(
        device,
        COMPOSITION,
        "phase-field-composition-return",
        |device, product, development| {
            let steps = [
                json!({"compose-undelivered":"か", "deliver-marked":"yes"}),
                json!({"press":"Assign"}),
                json!({"unmark":"yes", "keyboard-return":"Edit"}),
            ];
            let variants: &[&str] = if development {
                &["", "field-replays-composition-on-return"]
            } else {
                &[""]
            };
            for &seed in variants {
                let record = walk_capturing(device, product, "/", &steps, seed, |_| false)?;
                let states = record["walk"].as_array().unwrap();
                assert_eq!(states[1]["edit"]["marked"], true, "{record}");
                assert!(shown_label(&states[1], "Model: か (1)"), "{record}");
                assert_eq!(states[2]["edit"]["text"], "か", "{record}");
                assert_eq!(states[2]["edit"]["marked"], true, "{record}");
                assert!(shown_label(&states[2], "Model: Assigned (1)"), "{record}");
                let end = &states[3];
                assert_eq!(states[2]["keepsUIKitReturn"], false, "{record}");
                assert_eq!(end["edit"]["marked"], false, "{record}");
                // UIKit calls Return in the unmark turn. Submit reads the assignment already committed by the app.
                let agrees = end["edit"]["text"] == "Assigned"
                    && shown_label(end, "Model: Assigned (1)")
                    && shown_label(end, "Submit: Assigned (1)");
                eprintln!(
                    "development={development} seed={seed:?}: editor {}, {}",
                    end["edit"]["text"], end["labels"]
                );
                if !seed.is_empty() {
                    assert!(
                        !agrees
                            && end["edit"]["text"] == "か"
                            && shown_label(end, "Model: か (2)")
                            && shown_label(end, "Submit: か (1)"),
                        "{record}"
                    );
                } else if !agrees {
                    failures.push(format!("development={development}: expected one input, one submit and Assigned in the editor, saw {end}"));
                }
            }
            Ok(())
        },
    )?;
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    Ok(())
}

#[test]
#[ignore = "replays the last UIKit composition notification on a change-only editor"]
fn committing_a_superseded_marked_draft_keeps_the_assignment() -> Result<()> {
    composition_device("field-draft-commit", check_draft_commit)
}

fn check_draft_commit(device: &mut Simulator) -> Result<()> {
    let fixture = r#"routes nav
  home "/"

component App
  state value = ""
  state changes = 0
  action change(v: string)
    changes = changes + 1
    value = v
  action assign
    value = "Assigned"
  view
    main display="flex" navigationKey=`${top(nav).id}` width="100%" height="100%"
      for e in stack(nav) key=e.id
        column navigationKey=`${e.id}` width="100%" height="100%"
          input value=value change=change aria-label="Edit"
          input aria-label="Other"
          button press=assign aria-label="Assign" width=96 height=44
            text "Assign"
          text `Model: ${value} (${changes})` width=240 height=32
"#;
    let mut failures = Vec::new();
    composition_products(
        device,
        fixture,
        "phase-field-draft-commit",
        |device, product, development| {
            for (newer, seed) in [
                (false, ""),
                (true, ""),
                (false, "field-repeats-composition-end"),
            ] {
                if !development && !seed.is_empty() {
                    continue;
                }
                let mut steps = vec![
                    json!({"compose-undelivered":"か", "deliver-marked":"yes"}),
                    json!({"press":"Assign"}),
                ];
                if newer {
                    steps.push(json!({"compose-undelivered":"く", "deliver-marked":"yes"}));
                }
                steps.extend([json!({"commit-marked":"yes"}), json!({"focus":"Other"})]);
                let record = walk_capturing(device, product, "/", &steps, seed, |_| false)?;
                let states = record["walk"].as_array().unwrap();
                assert_eq!(states[1]["edit"]["text"], "か", "{record}");
                assert_eq!(states[1]["edit"]["marked"], true, "{record}");
                assert!(shown_label(&states[1], "Model: (0)"), "{record}");
                assert_eq!(states[2]["edit"]["text"], "か", "{record}");
                assert_eq!(states[2]["edit"]["marked"], true, "{record}");
                assert!(shown_label(&states[2], "Model: Assigned (0)"), "{record}");
                let [.., marked, commit, blur] = states.as_slice() else {
                    unreachable!()
                };
                let (candidate, text, model) = if newer {
                    ("く", "く", "Model: く (1)")
                } else {
                    ("か", "Assigned", "Model: Assigned (0)")
                };
                assert_eq!(marked["committedBuffer"], candidate, "{record}");
                assert_eq!(commit["edit"]["marked"], false, "{record}");
                assert_eq!(blur["edit"]["focused"], false, "{record}");
                let agrees = commit["edit"]["text"] == text
                    && blur["edit"]["text"] == text
                    && shown_label(blur, model);
                eprintln!(
                    "development={development} newer={newer} seed={seed:?}: commit {}, blur {}, {}",
                    commit["edit"]["text"], blur["edit"]["text"], blur["labels"]
                );
                if !seed.is_empty() {
                    assert!(
                        !agrees
                            && commit["edit"]["text"] == "か"
                            && shown_label(blur, "Model: か (1)"),
                        "{record}"
                    );
                } else if !agrees {
                    failures.push(format!("development={development} newer={newer}: expected {text} at commit and blur and {model}, saw {commit} and {blur}"));
                }
            }
            Ok(())
        },
    )?;
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    Ok(())
}

#[test]
#[ignore = "runs Return, edit, revert and blur through both UIKit builds"]
fn a_change_only_field_keeps_its_return_value_as_the_next_baseline() -> Result<()> {
    prepare_native()?;
    let mut device = Simulator::named("field-change-return")?;
    let result = change_only_field_keeps_return_baseline(&mut device);
    let deleted = device.delete();
    result?;
    deleted
}

pub(super) fn change_only_field_keeps_return_baseline(device: &mut Simulator) -> Result<()> {
    let source = source_with(
        include_str!("field_change_return.contract"),
        "field-change-return",
        "",
        false,
        false,
    );
    let steps = [
        json!({"edit":"value"}),
        json!({"keyboard-return":"Edit"}),
        json!({"edit":"valuex"}),
        json!({"edit":"value"}),
        json!({"focus":"Other"}),
    ];
    for development in [true, false] {
        let product = build::build_app_from(
            Options {
                simulator: true,
                development,
                reference: false,
            },
            "phase-field-change-return",
            &source,
        )?;
        for seed in if development {
            &["", "field-forgets-return-value"][..]
        } else {
            &[""][..]
        } {
            let record = walk_capturing(device, &product, "/", &steps, seed, |_| false)?;
            let states = record["walk"].as_array().unwrap();
            assert_eq!(states[1]["keepsUIKitReturn"], false, "{record}");
            assert_eq!(states[2]["edit"]["focused"], true, "{record}");
            assert!(shown_label(&states[2], "Change: value (1)"), "{record}");
            let last = &states[5];
            assert_eq!(last["edit"]["focused"], false, "{record}");
            assert!(shown_label(last, "Returns: 1"), "{record}");
            let expected = if seed.is_empty() {
                "Change: value (1)"
            } else {
                "Change: value (2)"
            };
            assert!(shown_label(last, expected), "{expected}: {record}");
            eprintln!("development={development} seed={seed:?}: {expected}");
        }
    }
    Ok(())
}

#[test]
#[ignore = "checks the relative order of native text and field answers in both publications"]
fn controlled_field_answer_identity() -> Result<()> {
    prepare_native()?;
    let mut device = Simulator::named(&format!("field-answers-{}", std::process::id()))?;
    let result = field_answer_identity(&mut device);
    let deleted = device.delete();
    result?;
    deleted
}

pub(super) fn field_answer_identity(device: &mut Simulator) -> Result<()> {
    let source = source_with(
        include_str!("field_lifetime.contract"),
        "field-answers",
        "",
        false,
        false,
    );
    let mut failures = Vec::new();
    for development in [true, false] {
        let product = build::build_app_from(
            Options {
                simulator: true,
                development,
                reference: false,
            },
            "phase-field-lifetime",
            &source,
        )?;
        let steps = [
            json!({"focus":"Edit", "edits":"mixed,mixedx", "buffer-before-ack":"mixedxq"}),
            json!({"press":"Submit"}),
            json!({"edits":"Draft earlier,Draft later", "press":"Earlier"}),
        ];
        let record = walk_capturing(device, &product, "/", &steps, "", |_| false)?;
        let states = record["walk"].as_array().unwrap();
        if states[0]["ackBeforeBuffer"] != true
            || states[0]["textBeforeBuffer"] != "mixedx"
            || states[0]["modelBeforeBuffer"] != "Model: MIXED"
            || states[1]["edit"]["text"] != "mixedx"
            || !shown_label(&states[1], "Model: mixedx")
        {
            failures.push(format!(
                "development={development}: the older answer must leave the newer post visible, then replace the undelivered suffix: {record}"
            ));
        }
        if states[3]["edit"]["text"] != "Draft earlier"
            || !shown_label(&states[3], "Model: Draft earlier")
        {
            failures.push(format!(
                "development={development}: a program write equal to an older delivered text must reach the editor: {record}"
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    Ok(())
}

#[test]
#[ignore = "counts settled marked edits on a UIKit editor"]
fn marked_field_edits_retire_when_their_posts_drain() -> Result<()> {
    prepare_native()?;
    let mut device = Simulator::named(&format!("marked-edits-{}", std::process::id()))?;
    marked_edit_walks(&mut device)?;
    device.delete()
}

pub(super) fn marked_edit_walks(device: &mut Simulator) -> Result<()> {
    check_postponed_assignment(device)?;
    check_composition_return(device)?;
    check_draft_commit(device)?;
    let source = source_with(
        include_str!("field_lifetime.contract"),
        "marked-edits",
        "",
        false,
        false,
    );
    let mut findings = Vec::new();
    for development in [true, false] {
        let product = build::build_app_from(
            Options {
                simulator: true,
                development,
                reference: false,
            },
            "phase-field-lifetime",
            &source,
        )?;
        for edits in [25, 200] {
            // Becoming first responder can resize the viewport before any text is posted.
            let mut steps = vec![json!({"focus": "Edit"})];
            steps.extend((1..=edits).map(|edit| {
                json!({"compose-undelivered": format!("Candidate {edit}"), "deliver-marked": "yes"})
            }));
            steps.extend([json!({"press": "Assign"}), json!({"unmark": "yes"})]);
            let seed = "field-extra-work";
            let variants: &[&str] = if development && edits == 200 {
                &["", seed]
            } else {
                &[""]
            };
            for &variant in variants {
                let record = walk_capturing(device, &product, "/", &steps, variant, |_| false)?;
                let states = &record["walk"].as_array().unwrap()[1..];
                assert_eq!(states[0]["edit"]["focused"], true);
                for (step, state) in states[1..=edits].iter().enumerate() {
                    assert_eq!(state["edit"]["text"], format!("Candidate {}", step + 1));
                    assert_eq!(state["edit"]["marked"], true, "edit {}", step + 1);
                    assert!(shown_label(state, "Model:"), "edit {}", step + 1);
                    if development {
                        assert_eq!(state["work"]["input-turn"], 1, "edit {}", step + 1);
                        let visits = state["work"]["field-answer"].as_u64().unwrap_or(0);
                        assert_eq!(visits == 1, variant.is_empty(), "edit {}", step + 1);
                        for (count, limit) in [("field-settle", 1), ("publication-attempt", 4)] {
                            let work = state["work"][count].as_u64().unwrap_or(0);
                            assert!(work <= limit, "edit {}: {count} is {work}", step + 1);
                        }
                    }
                }
                let assignment = &states[edits + 1];
                assert_eq!(assignment["edit"]["text"], format!("Candidate {edits}"));
                assert_eq!(assignment["edit"]["marked"], true);
                assert!(shown_label(assignment, "Model: Assigned"));
                assert_eq!(states[edits + 2]["edit"]["text"], "Assigned");
                assert_eq!(states[edits + 2]["edit"]["marked"], false);
                if development {
                    let answers = assignment["work"]["field-answer"].as_u64().unwrap_or(0);
                    if variant.is_empty() {
                        assert_eq!(assignment["work"]["field-read"], 1, "{edits} marked edits");
                        assert_eq!(
                            states[edits + 2]["work"]["field-write"],
                            1,
                            "{edits} marked edits"
                        );
                    }
                    let elapsed: f64 = states[1..=edits]
                        .iter()
                        .map(|state| state["milliseconds"].as_f64().unwrap())
                        .sum();
                    eprintln!("{edits} marked edits seed={variant:?}: {answers} entries for assignment, {elapsed:.2} ms across edits");
                    if variant.is_empty() && answers != 0 {
                        findings.push(format!(
                            "{edits} marked edits leave {answers} queue questions on a postponed assignment"
                        ));
                    } else if variant == seed {
                        assert!(answers > 1, "the seed revisits the answer");
                    }
                }
            }
        }
    }
    assert!(findings.is_empty(), "{}", findings.join("\n"));
    Ok(())
}

pub(super) fn field_refocus_keeps_a_newer_edit(device: &mut Simulator) -> Result<()> {
    let source = echo_source(1);
    let mut steps = stalled_echo();
    steps[1]["refocus-before-answer"] = json!("yes");
    let mut findings = Vec::new();
    for development in [true, false] {
        let product = echo_product(&source, development)?;
        let seeds: &[&str] = if development {
            &["", "field-forgets-pending-on-blur"]
        } else {
            &[""]
        };
        for seed in seeds {
            let record = walk_capturing(device, &product, "/", &steps, seed, |_| false)?;
            let states = record["walk"].as_array().unwrap();
            assert_eq!(states[1]["postedBeforeEcho"], 2, "{record}");
            assert_eq!(states[1]["beforeEcho"], "jac", "{record}");
            assert_eq!(states[2]["edit"]["focused"], true, "{record}");
            assert_eq!(states[1]["firstAnswerModel"], "Model: ja", "{record}");
            let after = &states[1]["firstAnswerEditor"];
            let writes = &states[2]["fieldWrites"];
            let final_text = &states[5]["edit"]["text"];
            eprintln!("development={development} seed={seed:?}: after={after} writes={writes} final={final_text}");
            if seed.is_empty() {
                if after != "jac"
                    || writes != 0
                    || final_text != "jacket"
                    || !shown_label(&states[5], "Model: jacket")
                {
                    findings.push(format!(
                        "development={development}: a refocused editor lost newer typing"
                    ));
                }
            } else {
                assert_eq!(after, "ja", "{record}");
                assert_eq!(writes, 2, "{record}");
                assert_eq!(final_text, "jacket", "{record}");
                assert!(shown_label(&states[5], "Model: jacket"), "{record}");
            }
        }
    }
    assert!(findings.is_empty(), "{}", findings.join("\n"));
    Ok(())
}

pub(super) fn field_echo_keeps_program_writes_and_lifetime(device: &mut Simulator) -> Result<()> {
    let source = source_with(
        include_str!("field_lifetime.contract"),
        "field-lifetime",
        "",
        false,
        false,
    );
    for development in [true, false] {
        let product = build::build_app_from(
            Options {
                simulator: true,
                development,
                reference: false,
            },
            "phase-field-lifetime",
            &source,
        )?;
        let steps = [
            json!({"probe-field-writes":"yes", "edit":"mixed"}),
            json!({"append-text":"x"}),
            json!({"press":"Submit"}),
            json!({"press":"Assign"}),
            json!({"press":"Submit"}),
            json!({"append-text":"j"}),
            json!({"append-text":"a", "type-before-answer":"c", "blur-before-answer":"yes"}),
            json!({"append-text":"k"}),
            json!({"press":"Submit"}),
            json!({"append-text":"j"}),
            json!({"append-text":"a", "type-before-answer":"c", "leave-before-answer":"/away"}),
            json!({"open":"/"}),
            json!({"edit":"After remount"}),
            json!({"edit-secure-field":"sample-private-edit"}),
        ];
        let record = walk_capturing(device, &product, "/", &steps, "", |_| false)?;
        let states = record["walk"].as_array().unwrap();
        let check_value = |index: usize, expected: &str| {
            assert_eq!(
                states[index]["edit"]["text"], expected,
                "step {index}: {record}"
            );
            let model = format!("Model: {expected}");
            assert!(
                shown_label(&states[index], model.trim_end()),
                "step {index}: {record}"
            );
        };
        check_value(1, "MIXED");
        check_value(2, "MIXEDx");
        assert_eq!(states[2]["fieldWrites"], 0, "{record}");
        check_value(3, "");
        check_value(4, "Assigned");
        assert_eq!(states[4]["edit"]["focused"], true, "{record}");
        assert_eq!(states[6]["postedBeforeEcho"], 1, "{record}");
        check_value(7, "ja");
        assert_eq!(states[7]["edit"]["focused"], false, "{record}");
        assert_eq!(states[7]["fieldWrites"], 1, "{record}");
        check_value(8, "jak");
        assert_eq!(states[10]["postedBeforeEcho"], 1, "{record}");
        assert!(states[11]["edit"].is_null(), "{record}");
        assert!(shown_label(&states[11], "Model: j"), "{record}");
        check_value(12, "j");
        assert!(states[12]["fieldWrites"].is_null(), "{record}");
        check_value(13, "After remount");
        assert!(shown_label(&states[14], "Private length: 19"), "{record}");
        assert!(!record.to_string().contains("sample-private-edit"));
        if development {
            assert_eq!(states[14]["secureCapture"], true, "secure turn leaked");
        }
        eprintln!("development={development}: uppercase and continued edit, submit clear, focused assignment, pending blur, retired edit and secure capture passed");

        let queued = [
            json!({"probe-field-writes":"yes", "append-text":"j"}),
            json!({"append-text":"a", "type-before-answer":"c", "deliver-held":"yes"}),
            json!({"append-text":"k"}),
        ];
        let record = walk_capturing(device, &product, "/", &queued, "", |_| false)?;
        let states = record["walk"].as_array().unwrap();
        assert_eq!(states[1]["postedBeforeEcho"], 2, "{record}");
        assert_eq!(states[2]["edit"]["text"], "jac", "{record}");
        assert!(shown_label(&states[2], "Model: jac"), "{record}");
        assert_eq!(states[2]["fieldWrites"], 0, "{record}");
        assert_eq!(states[3]["edit"]["text"], "jack", "{record}");
        assert!(shown_label(&states[3], "Model: jack"), "{record}");
        eprintln!("development={development}: two queued edit answers wrote no text");
    }
    Ok(())
}

pub(super) fn image_field_queue_walk(device: &mut Simulator) -> Result<()> {
    let source = source_with(
        include_str!("image_field.contract"),
        "image-field",
        "",
        false,
        false,
    );
    let mut findings = Vec::new();
    for development in [true, false] {
        let product = build::build_image_field_probe(
            Options {
                simulator: true,
                development,
                reference: false,
            },
            "phase-image-field",
            &source,
        )?;
        let steps = [
            json!({"image-field-turn": "post"}),
            json!({"image-field-turn": "next"}),
        ];
        for seed in ["", "image-field-engine-only"] {
            let record = walk_capturing(device, &product, "/", &steps, seed, |_| false)?;
            let states = record["walk"].as_array().unwrap();
            let (first, second) = (&states[0]["imageFieldTurn"], &states[1]["imageFieldTurn"]);
            let passes = first == &json!({"queued": true, "editor": "ab"})
                && shown_label(&states[1], "Model: a")
                && second == &json!({"queued": false, "editor": "ab"})
                && shown_label(&states[2], "Model: ab");
            eprintln!("image field development={development} seed={seed:?}: {first} then {second}");
            if seed.is_empty() && !passes {
                findings.push(format!("the first take must keep the parked ab: {record}"));
            }
            if !seed.is_empty() {
                assert_eq!(first, &json!({"queued": false, "editor": "a"}), "{record}");
                assert!(!passes);
            }
        }
    }
    assert!(findings.is_empty(), "{}", findings.join("\n"));
    Ok(())
}
