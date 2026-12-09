use super::*;

fn with_web(name: &'static str, source: &str, check: impl FnOnce(&mut Running, &Path)) {
    let root = std::env::temp_dir().join(format!("ex-reader-{}-{name}", std::process::id()));
    let app = root.join("app");
    std::fs::create_dir_all(&app).unwrap();
    let path = app.join("app.contract");
    std::fs::write(&path, source).unwrap();
    std::fs::write(
        app.join("app.forma"),
        "forma fixture

theme
  note.ink = #1d4ed8  scheme=fixed
",
    )
    .unwrap();
    std::fs::write(
        app.join("app.json"),
        r#"{"name":"Journal","app":{"id":"test.journal","name":"Journal"}}"#,
    )
    .unwrap();
    let hosts = Hosts::default().carrier_with_in_place_style(
        "web",
        Arc::new(|app, dir| Ok(Box::new(exact_session_web::Web::launch_at(app, dir)?))),
    );
    let host_dir = root.join("hosts");
    std::fs::create_dir_all(&host_dir).unwrap();
    let mut running = Running::new(hosts, &host_dir, Some(&app), None);
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        assert!(matches!(
            web(&mut running, Record::Open("/".into())),
            Ok(Answered::Opened(Ok(_)))
        ));
        check(&mut running, &app);
    }));
    let _ = running.record("web", serde_json::to_value(Record::Close).unwrap());
    std::fs::remove_dir_all(root).unwrap();
    if let Err(failure) = outcome {
        std::panic::resume_unwind(failure);
    }
}

fn web(running: &mut Running, event: Record) -> Result<Answered, Box<Diagnostic>> {
    let answer = match running
        .record("web", serde_json::to_value(event).unwrap())
        .unwrap()
    {
        Said::Host(answer) | Said::Edited { host: answer, .. } => answer,
        other => panic!("expected a host answer: {other:?}"),
    };
    serde_json::from_value::<Answer>(answer).unwrap().result
}

const PASSWORD: &str = r#"component App
  state value = ""
  action edit(text: string)
    value = text
  view
    column
      input type="password" value=value input=edit testId="pin" aria-label="PIN"
"#;

#[test]
fn reader_a4_web_text_reads_retain_the_bound_value() {
    with_web("reads", PASSWORD, |running, _| {
        assert!(matches!(
            web(running, typing("pin", "0731")),
            Ok(Answered::Input {
                verdict: Verdict::Accepted,
                ..
            })
        ));
        for id in ["pin", ""] {
            let result = web(running, Record::Texts(id.into()));
            eprintln!("A4 {id:?}: {result:?}");
            assert!(
                matches!(result, Ok(Answered::Texts(texts)) if texts.iter().any(|text| text.contains("0731")))
            );
        }
        assert!(format!("{:?}", running.held["web"].reads).contains("0731"));
    });
}

#[test]
fn reader_a5_web_checkpoint_retains_the_request_body() {
    let source = format!(
        r#"shape Reply
  value: string
source submit(value: string) as shape Reply
  url "https://fixture.example/pin"
  method "POST"
  body json
{}"#,
        PASSWORD
            .replace(
                "  action edit",
                "  mutation sent as shape Reply\n  action edit"
            )
            .replace(
                "    value = text",
                "    value = text\n    send sent = submit(text)"
            )
    );
    with_web("request", &source, |running, _| {
        assert!(matches!(
            web(running, typing("pin", "0731")),
            Ok(Answered::Input {
                verdict: Verdict::Accepted,
                ..
            })
        ));
        let held = &running.held["web"];
        let body = &held.observation(held.journal.len()).1[0].body;
        assert!(String::from_utf8_lossy(body).contains("0731"));
    });
}

#[test]
fn reader_b4_a_publication_reset_starts_a_reopenable_history() {
    let source = PASSWORD.replace("  view", "  state selected = true\n  view")
        + "      text \"Title\" color=(selected ? \"note.ink\" : \"black\") testId=\"title\"\n"
        + "      text (value == \"\" ? \"Fresh\" : \"Typed\") testId=\"status\"\n";
    with_web("reset", &source, |running, _| {
        assert!(matches!(
            web(running, typing("pin", "0731")),
            Ok(Answered::Input {
                verdict: Verdict::Accepted,
                ..
            })
        ));
        let prior = running.checkpoint("web");
        let response = web(
            running,
            Record::SetToken {
                name: "note.ink".into(),
                value: "#b91c1c".into(),
                range: None,
            },
        );
        assert!(
            matches!(
                response,
                Ok(Answered::TokenSet(exact_session_host::Applied::Reopen))
            ),
            "{response:?}"
        );
        let checkpoint = running.checkpoint("web");
        assert_ne!(checkpoint, prior);
        assert!(matches!(
            web(running, Record::Texts("status".into())),
            Ok(Answered::Texts(texts)) if texts == ["Fresh"]
        ));
        assert!(matches!(
            web(running, typing("pin", "5290")),
            Ok(Answered::Input {
                verdict: Verdict::Accepted,
                ..
            })
        ));
        let after = running.checkpoint("web");
        let barrier = running.reopen("web", &after).unwrap_err();
        assert!(
            barrier.message.contains("event 3 is secure field input"),
            "{barrier:?}"
        );
        assert_eq!(running.checkpoint("web"), after);

        let replay = running.reopen("web", &checkpoint);
        assert!(
            matches!(replay, Ok(Said::Url(ref url)) if url == "/"),
            "{replay:?}"
        );
        assert!(matches!(
            web(running, Record::Texts("status".into())),
            Ok(Answered::Texts(texts)) if texts == ["Fresh"]
        ));
        assert!(matches!(
            web(running, Record::Style {
                test_id: "title".into(),
                property: "text_color".into(),
            }),
            Ok(Answered::Style(Some(color))) if color == "#b91c1cff"
        ));
        let earlier = running.reopen("web", &prior).unwrap_err();
        assert!(
            earlier.message.contains("predates the saved edit"),
            "{earlier:?}"
        );
    });
}

#[test]
fn reader_a3_board_keeps_accepted_input_and_reports_refused_input() {
    use exact_studio::api::{Input, Op as BoardOp, Scenario};
    let source = PASSWORD
        .replace("  action edit", "  state divisor = 1\n  action edit")
        .replace(
            "    value = text",
            "    value = text\n    divisor = 1 / (text == \"0731\" ? 0 : 1)",
        );
    for accepted in [true, false] {
        let app =
            std::env::temp_dir().join(format!("ex-reader-board-{}-{accepted}", std::process::id()));
        std::fs::create_dir_all(&app).unwrap();
        let path = app.join("app.contract");
        std::fs::write(&path, if accepted { PASSWORD } else { &source }).unwrap();
        let engine = exact_core_engine::CoreEngine::from_app(&path, 7).unwrap();
        let make = crate::OverlayMaker(move |overlays: &contract::CompileOverlays| {
            exact_core_engine::CoreEngine::from_app_in(&mut overlays.to_ctx(), &path, 7)
        });
        let mut state = crate::state::State::new(engine, Box::new(make), Some(&app), String::new());
        state.board_config = Some((
            app.join(".exact/board"),
            Hosts::default().carrier("engine", Arc::new(|app, dir| launch_engine(app, dir))),
        ));
        let run = |state: &mut _, op| {
            let Said::Studio(result) = crate::state::State::studio(state, op, None).unwrap() else {
                panic!("expected a board answer");
            };
            result
        };
        let scenario = "pin".to_owned();
        run(
            &mut state,
            BoardOp::Declare(vec![Scenario {
                name: scenario.clone(),
                host: "engine".into(),
                url: "/".into(),
                prefix: vec![],
                fixture: vec![],
                reads: vec![],
                cached: None,
            }]),
        )
        .unwrap();
        run(&mut state, BoardOp::Select(scenario.clone())).unwrap();
        let outcome = run(
            &mut state,
            BoardOp::Input {
                scenario,
                input: Input::Type {
                    test_id: "pin".into(),
                    text: "0731".into(),
                },
            },
        );
        if accepted {
            outcome.unwrap();
            assert!(format!("{:?}", state.between.last().unwrap().1.call()).contains("0731"));
            assert!(state.replay_board(state.between.len()).unwrap().is_some());
        } else {
            let refusal = outcome.unwrap_err();
            assert!(refusal.message.contains("0731"), "{refusal:?}");
        }
        drop(state);
        std::fs::remove_dir_all(app).unwrap();
    }
}

#[test]
fn an_engine_replay_disposition_refusal_preserves_the_running_session() {
    use crate::{api::Op, client::Client};
    use exact_engine_api::{Answered as Asked, Event, Question};

    let root = tempfile::tempdir().unwrap();
    let app = root.path().join("app");
    std::fs::create_dir(&app).unwrap();
    std::fs::write(
        app.join("app.contract"),
        r#"component App
  state clear = false
  state shown = ""
  action reveal
    clear = true
  action edit(value: string)
    shown = clear ? value : "Masked"
  action plain(value: string)
    shown = value
  view
    column
      button press=reveal testId="reveal"
        text "Reveal"
      input type=(clear ? "text" : "password") value="" input=edit testId="pin" aria-label="PIN"
      input value=shown input=plain testId="plain" aria-label="Notes"
      text shown testId="shown"
"#,
    )
    .unwrap();
    let registry = Hosts::default().carrier("engine", Arc::new(launch_engine));
    let hosts = root.path().join("hosts");
    let mut running = Running::new(registry, &hosts, Some(&app), None);
    let send = |running: &mut Running, record| {
        let Said::Host(value) = running
            .record("engine", serde_json::to_value(record).unwrap())
            .unwrap()
        else {
            panic!("expected an engine record");
        };
        serde_json::from_value::<Answer>(value)
            .unwrap()
            .result
            .unwrap()
    };
    assert!(matches!(
        send(&mut running, Record::Open("/".into())),
        Answered::Opened(Ok(_))
    ));
    let live = Client::connect(&crate::default_dir(&hosts.join("engine/app")).unwrap()).unwrap();
    let Said::Answered(Asked::Node(Some(node))) = live
        .call(Op::Sync(Question::Find {
            test_id: "reveal".into(),
        }))
        .unwrap()
    else {
        panic!("reveal is mounted");
    };
    assert!(matches!(
        live.call(Op::Input(Event::Press { node })),
        Ok(Said::Verdict(Verdict::Accepted))
    ));
    for (id, value) in [("pin", SAMPLE), ("plain", "Following")] {
        assert!(matches!(
            send(&mut running, typing(id, value)),
            Answered::Input {
                verdict: Verdict::Accepted,
                ..
            }
        ));
    }
    let checkpoint = running.checkpoint("engine");
    let refusal = running.reopen("engine", &checkpoint).unwrap_err();
    assert_eq!(refusal.code, Code::NotReproduced);
    assert!(refusal
        .message
        .contains("event 1 changed journal disposition from Keep to SecureType"));
    assert_eq!(running.checkpoint("engine"), checkpoint);
    assert!(matches!(
        send(&mut running, Record::Texts("shown".into())),
        Answered::Texts(value) if value == ["Following"]
    ));
    assert!(matches!(live.call(Op::Url), Ok(Said::Url(url)) if url == "/"));
}
