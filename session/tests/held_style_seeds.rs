mod support;

use serde_json::{json, Value};
use support::{exact, Scratch, Seed};

const SOURCE: &str = include_str!("held-style.contract");

#[derive(Clone, Copy, Debug)]
enum Case {
    Unselected,
    Unmounted,
    Expectation,
    Place,
    Selection,
}

fn check(case: Case, seed: Option<Seed>) -> Result<(), String> {
    let scratch = Scratch::new(&format!("held-style-{case:?}"));
    let app = scratch.0.join("app");
    std::fs::create_dir(&app).unwrap();
    let source = app.join("app.contract");
    std::fs::write(&source, SOURCE).unwrap();
    if let Some(seed) = seed {
        let backend = scratch.0.join("session");
        let front = exact_session::default_dir(&app).unwrap();
        let make = exact_session::core_engine_for(&app, &backend);
        exact_session::start_for(Some(&app), &backend, make, Default::default()).unwrap();
        support::proxy(&front, &backend, seed);
    }
    let run = |words: &[&str]| exact(&app, words).unwrap();
    let ok = |words: &[&str]| {
        let reply = run(words);
        assert_eq!(reply["verdict"], "pass", "{words:?}: {reply}");
        reply["result"].clone()
    };
    ok(&["open", "/"]);
    let checkpoint = match case {
        Case::Unselected => ok(&["show"])["checkpoint"].clone(),
        _ => {
            let selected = ok(&["select", "pane-left"]);
            if matches!(case, Case::Unmounted) {
                let away = ok(&["open", "/away"]);
                assert_eq!(ok(&["show"])["selection"]["reason"], "not_mounted");
                away["checkpoint"].clone()
            } else {
                selected["checkpoint"].clone()
            }
        }
    };
    let edit = match case {
        Case::Expectation => run(&[
            "set-style",
            "--property",
            "padding",
            "--expect",
            "12.00",
            "--value",
            "160",
        ]),
        _ => run(&["set-style", "--property", "padding", "--value", "160"]),
    };
    assert_eq!(
        edit["receipt"]["input"]["target"],
        Value::Null,
        "the request must be targetless"
    );
    if matches!(case, Case::Expectation) {
        assert_eq!(edit["receipt"]["input"]["args"]["expect"], "12.00");
    }
    let saved = std::fs::read_to_string(&source).unwrap();
    let refusal = match case {
        Case::Unselected | Case::Unmounted => Some("session.no-selection"),
        Case::Expectation => Some("session.expectation"),
        Case::Place | Case::Selection => None,
    };
    if let Some(id) = refusal {
        assert_eq!(saved, SOURCE);
        if edit["findings"][0]["id"] != id {
            return Err(format!(
                "expected {id}, got {}",
                edit["verdict"].as_str().unwrap()
            ));
        }
        assert_eq!(edit["result"]["checkpoint"], checkpoint);
        return Ok(());
    }
    assert_eq!(edit["verdict"], "pass", "{edit}");
    let cut = SOURCE.find("gap=6 padding=12").unwrap() + "gap=6 padding=".len();
    let end = cut + "12".len();
    let mut expected = SOURCE.to_owned();
    expected.replace_range(cut..end, "160");
    assert_eq!(saved, expected);
    match case {
        Case::Place => {
            let place = &edit["result"]["place"];
            if *place != json!({"file":"app.contract","start":cut,"end":end,"was":"12"}) {
                return Err(format!("expected the pre-edit place, got {place}"));
            }
        }
        Case::Selection => {
            let shown = ok(&["show"]);
            if shown["selection"]["node"]["test_id"] != "pane-left" {
                return Err(format!(
                    "expected the retained selection, got {}",
                    shown["selection"]
                ));
            }
            assert_eq!(shown["checkpoint"], edit["result"]["checkpoint"]);
        }
        _ => unreachable!(),
    }
    Ok(())
}

#[test]
fn seeded_held_style_observations_keep_the_original_request() {
    let mut failures = Vec::new();
    for (case, seed, expected) in [
        (
            Case::Unselected,
            Seed::AcceptsRefusedHeldStyle,
            "expected session.no-selection, got pass",
        ),
        (
            Case::Unmounted,
            Seed::AcceptsRefusedHeldStyle,
            "expected session.no-selection, got pass",
        ),
        (
            Case::Expectation,
            Seed::AcceptsRefusedHeldStyle,
            "expected session.expectation, got pass",
        ),
        (
            Case::Place,
            Seed::MovesHeldStyleReceipt,
            "expected the pre-edit place",
        ),
        (
            Case::Selection,
            Seed::DropsHeldStyleSelection,
            "expected the retained selection",
        ),
    ] {
        check(case, None).unwrap();
        match check(case, Some(seed)) {
            Err(error) if error.starts_with(expected) => eprintln!("{case:?}: {error}"),
            outcome => failures.push(format!(
                "{case:?}: seed should fail with {expected:?}, got {outcome:?}"
            )),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
