use super::{fs, json, launch_isolated, root, Value};
use std::path::{Path, PathBuf};

#[test]
#[ignore = "keeps UIKit marked text private through Reveal on an owned simulator"]
fn secure_marked_draft_settles_through_the_listener() {
    for reader in ["change", "input"] {
        marked_draft_through_listener(reader);
    }
}

fn marked_draft_through_listener(reader: &str) {
    use crate::Ios;
    use exact_session_host::{Answered, Host, Record, Verdict};

    const SAMPLE: &str = "Marked-7c9f";
    const FINAL: &str = "Committed-Marked-7c9f";
    let out = root().join(format!(
        "target/resident-marked-{reader}-{}",
        std::process::id()
    ));
    let app = secure_editor_fixture(&out, reader);
    let name = format!("marked-draft-{reader}-{}", std::process::id());
    let mut host = launch_isolated(&name, &app, &out).unwrap();
    host.seed = "field-holds-composition".into();
    host.send(Record::Relaunch).result.unwrap();
    assert!(matches!(
        host.send(Record::Open("/".into())).result.unwrap(),
        Answered::Opened(Ok(_))
    ));
    let type_marked = |host: &mut Ios, id: &str, text: &str| {
        let answer = host.send(Record::Type {
            test_id: id.into(),
            text: text.into(),
        });
        assert!(
            matches!(
                answer.result,
                Ok(Answered::Input {
                    verdict: Verdict::Accepted,
                    ..
                })
            ),
            "UIKit did not capture marked text for {id}: {answer:?}"
        );
    };
    let read = |host: &mut Ios, id: &str| {
        let Answered::Texts(texts) = host.send(Record::Texts(id.into())).result.unwrap() else {
            panic!("the listener did not read {id}");
        };
        texts
    };
    type_marked(&mut host, "editor", SAMPLE);
    let pending = if reader == "input" {
        format!("{SAMPLE}:1")
    } else {
        ":0".into()
    };
    assert_eq!(read(&mut host, "model"), [pending.clone()]);
    host.send(Record::Press("reveal".into())).result.unwrap();
    assert_eq!(read(&mut host, "mode"), ["Revealed"]);
    assert_eq!(read(&mut host, "model"), [pending]);
    let expected_turns = if reader == "input" {
        type_marked(&mut host, "editor", FINAL);
        assert_eq!(read(&mut host, "model"), [format!("{FINAL}:2")]);
        2
    } else {
        type_marked(&mut host, "other", "Marked-blur");
        assert_eq!(read(&mut host, "model"), [format!("{SAMPLE}:1")]);
        1
    };

    let line = crate::exchange_line(&mut host.stream, &json!({"texts": "model"})).unwrap();
    let reply: Value = serde_json::from_slice(&line).unwrap();
    let turns: Vec<_> = reply["captureTurns"]
        .as_array()
        .unwrap_or_else(|| panic!("the listener needs a turn record: {}", reply["error"]))
        .iter()
        .filter(|row| row["cause"]["Event"].get("Text").is_some())
        .collect();
    assert_eq!(turns.len(), expected_turns, "{reader} text turns");
    let octets = SAMPLE
        .as_bytes()
        .iter()
        .map(u8::to_string)
        .collect::<Vec<_>>()
        .join(",");
    for (index, turn) in turns.iter().enumerate() {
        assert_eq!(turn["verdict"], "Accepted");
        for part in ["cause", "writes"] {
            let value = turn[part].to_string();
            assert!(
                !value.contains(SAMPLE) && !value.contains(&octets),
                "the {reader} marked draft leaked into accepted turn {}'s {part}",
                index + 1
            );
        }
    }
    eprintln!("resident {reader}: {expected_turns} accepted private text turns");
    host.send(Record::Close).result.unwrap();
}

fn secure_editor_fixture(out: &Path, reader: &str) -> PathBuf {
    let app = out.join("app");
    fs::create_dir_all(&app).unwrap();
    fs::write(
        app.join("app.json"),
        fs::read_to_string(root().join("apps/hello/app.json"))
            .unwrap()
            .replace("  \"contractEdition\": \"slate-1\",\n", ""),
    )
    .unwrap();
    let source = r#"component App
  state saved = ""
  state changes = 0
  state revealed = false
  action store(value: string)
    saved = value
    changes = changes + 1
  action reveal
    revealed = true
  view
    column
      input type=(revealed ? "text" : "password") value=saved READER=store testId="editor" aria-label="Editor"
      button "Reveal" press=reveal testId="reveal"
      input readonly=false testId="other" aria-label="Other"
      text `${saved}:${changes}` testId="model"
      text (revealed ? "Revealed" : "Secure") testId="mode"
"#;
    assert_eq!(source.matches("READER").count(), 1);
    fs::write(
        app.join("app.contract"),
        source.replacen("READER", reader, 1),
    )
    .unwrap();
    app
}

#[test]
#[ignore = "awaited privacy check for a held draft and a live composition after Reveal"]
fn revealed_held_capture_masks_listener_replies() {
    use exact_session_host::{Answered, Host, Record, Verdict};

    let mut findings = Vec::new();
    for (reader, sample) in [
        ("change", "Held-reply-431f"),
        ("input", "Marked-reply-431f"),
    ] {
        let name = format!("held-reply-{reader}-{}", std::process::id());
        let out = root().join("target").join(&name);
        let app = secure_editor_fixture(&out, reader);
        let mut host = launch_isolated(&name, &app, &out).unwrap();
        if reader == "input" {
            host.seed = "field-holds-composition".into();
            host.send(Record::Relaunch).result.unwrap();
        }
        assert!(matches!(
            host.send(Record::Open("/".into())).result.unwrap(),
            Answered::Opened(Ok(_))
        ));
        let edit = |host: &mut crate::Ios, text: String| {
            assert!(matches!(
                host.send(Record::Type {
                    test_id: "editor".into(),
                    text
                })
                .result
                .unwrap(),
                Answered::Input {
                    verdict: Verdict::Accepted,
                    ..
                }
            ));
        };
        edit(&mut host, sample.into());
        host.send(Record::Press("reveal".into())).result.unwrap();
        assert!(matches!(
            host.send(Record::Texts("mode".into())).result.unwrap(),
            Answered::Texts(texts) if texts == ["Revealed"]
        ));
        edit(&mut host, format!("{sample}x"));
        let Answered::Texts(texts) = host.send(Record::Texts("editor".into())).result.unwrap()
        else {
            panic!("the listener needs a Texts reply");
        };
        if texts != ["•••"] {
            findings.push(format!("{reader}: Texts must mask the held editor"));
        }
        let Answered::ReplayDrafts(drafts) = host.exchange(&Record::ReplayDrafts).unwrap() else {
            panic!("the listener needs a ReplayDrafts reply");
        };
        if drafts
            .fields
            .values()
            .filter(|value| value.starts_with('\0'))
            .count()
            != 1
            || drafts.fields.values().any(|value| value.contains(sample))
        {
            findings.push(format!(
                "{reader}: ReplayDrafts must return an opaque witness"
            ));
        }
        host.send(Record::Close).result.unwrap();
    }
    assert!(findings.is_empty(), "{}", findings.join("\n"));
}

#[test]
#[ignore = "reads secure field replies through an owned UIKit simulator"]
fn secure_platform_reply_cells() {
    use crate::Ios;
    use exact_session_host::{Answered, Host, Record};

    fn field_reply(answer: &Answered) -> Option<String> {
        match answer {
            Answered::Texts(_) | Answered::ReplayDrafts(_) => {
                Some(serde_json::to_string(answer).unwrap())
            }
            Answered::State(_)
            | Answered::Build(_)
            | Answered::StyleTrace(_)
            | Answered::Opened(_)
            | Answered::Input { .. }
            | Answered::Scrolled { .. }
            | Answered::Clocked { .. }
            | Answered::Url(_)
            | Answered::Requests(_)
            | Answered::Cancelled(_)
            | Answered::Replied(_)
            | Answered::ReplyCommitRefused { .. }
            | Answered::ReplyRefused { .. }
            | Answered::Inspected { .. }
            | Answered::PublishedSite { .. }
            | Answered::SelectionRead(_)
            | Answered::SelectionStale(_)
            | Answered::Mounted(_)
            | Answered::Located(_)
            | Answered::TokenSet(_)
            | Answered::StyleSet(_)
            | Answered::Style(_)
            | Answered::Revisions
            | Answered::Relaunched
            | Answered::Closed => None,
        }
    }

    const SECRET: &str = "sample-private-value";
    let out = root().join(format!("target/resident-privacy-{}", std::process::id()));
    let app = out.join("app");
    fs::create_dir_all(&app).unwrap();
    fs::write(
        app.join("app.json"),
        fs::read_to_string(root().join("apps/hello/app.json"))
            .unwrap()
            .replace("  \"contractEdition\": \"slate-1\",\n", ""),
    )
    .unwrap();
    fs::write(
        app.join("app.contract"),
        r#"component App
  state saved = ""
  state revealed = false
  action store(value: string)
    saved = value
  action reveal
    revealed = true
  view
    column
      input type=(revealed ? "text" : "password") value=saved input=store testId="editor" aria-label="Editor"
      button "Reveal" press=reveal testId="reveal"
      text (revealed ? "Revealed" : "Secure") testId="mode"
"#,
    )
    .unwrap();
    let mut host = launch_isolated("secure-platform-replies", &app, &out).unwrap();
    let mut checked = 0;
    for seed in ["", "queues-reveal-before-capture", "unmasks-captured-field"] {
        let queued = seed == "queues-reveal-before-capture";
        let exposes = seed == "unmasks-captured-field";
        if !seed.is_empty() {
            host.seed = seed.into();
            host.send(Record::Relaunch).result.unwrap();
        }
        assert!(matches!(
            host.send(Record::Open("/".into())).result,
            Ok(Answered::Opened(Ok(_)))
        ));
        let mode = |host: &mut Ios, expected: &str| {
            assert!(matches!(
                host.send(Record::Texts("mode".into())).result,
                Ok(Answered::Texts(texts)) if texts == [expected]
            ));
        };
        mode(&mut host, "Secure");
        let journal_start = host.journal.len();
        assert!(matches!(
            host.send(Record::Type {
                test_id: "editor".into(),
                text: SECRET.into(),
            })
            .result,
            Ok(Answered::Input {
                verdict: exact_engine_api::Verdict::Accepted,
                ..
            })
        ));
        assert!(matches!(
            &host.journal[journal_start..],
            [crate::replay::Entry::SecureType]
        ));
        assert!(!format!("{:?}", host.journal).contains(SECRET));

        let mut leaks = Vec::new();
        let mut cells = Vec::new();
        let mut secure_witness = None;
        let stages: &[_] = if queued {
            &["queued Reveal"]
        } else {
            &["secure", "revealed"]
        };
        for &stage in stages {
            if stage == "revealed" {
                host.send(Record::Press("reveal".into())).result.unwrap();
            }
            mode(
                &mut host,
                if stage == "secure" {
                    "Secure"
                } else {
                    "Revealed"
                },
            );
            let mut record = |name, value: String| {
                let cell = format!("{stage}/{name}");
                let leaked = value.contains(SECRET);
                println!("{cell} {}", if leaked { "LEAK" } else { "clear" });
                if leaked {
                    leaks.push(cell.clone());
                }
                cells.push(cell);
            };
            for (surface, id) in [("texts", "editor"), ("screen", "")] {
                let reply = host.send(Record::Texts(id.into())).result.unwrap();
                record(surface, field_reply(&reply).expect("a field text reply"));
            }
            host.send(Record::Revisions).result.unwrap();
            assert!(
                host.presentation.is_array(),
                "the ordinary reply omitted its platform nodes"
            );
            record("platformNodes", host.presentation.to_string());
            let drafts = host.exchange(&Record::ReplayDrafts).unwrap();
            record(
                "replayDrafts",
                field_reply(&drafts).expect("a draft witness reply"),
            );
            let Answered::ReplayDrafts(drafts) = drafts else {
                panic!("no drafts reply")
            };
            assert_eq!(drafts.fields.len(), 1);
            let witness = drafts.fields.into_values().next().unwrap();
            if !exposes {
                assert!(witness.starts_with('\0'));
            }
            if let Some(earlier) = secure_witness.replace(witness.clone()) {
                assert_eq!(earlier, witness, "Reveal must preserve draft equality");
            }
        }
        if exposes {
            assert_eq!(leaks, cells, "the seed must expose every captured reply");
        } else {
            assert!(
                leaks.is_empty(),
                "{}/{} cells leak: {leaks:?}",
                leaks.len(),
                cells.len()
            );
            checked += cells.len();
        }
        if seed.is_empty() {
            let at = host.at;
            let journal = host.journal.clone();
            let product = host
                .replacement(&host.private_source(), None, None, None)
                .unwrap();
            let refusal = host
                .with_candidate(product, |candidate, _| {
                    candidate.play(&journal, |_, _, _| Ok(()))
                })
                .unwrap_err();
            assert!(refusal
                .message
                .contains("secure field input and cannot be replayed"));
            assert_eq!(host.journal, journal);
            assert_eq!(host.at, at);
        }
    }
    println!("0/{checked} UIKit capture cells leak");
}

#[test]
#[ignore = "awaited: a refused open after secure typing keeps the accepted iOS session usable"]
fn refused_open_after_secure_typing_keeps_the_live_session() {
    use crate::Ios;
    use exact_session_host::{Answered, Host, Record, Verdict};

    let out = root().join(format!(
        "target/resident-secure-open-{}",
        std::process::id()
    ));
    let app = out.join("app");
    fs::create_dir_all(&app).unwrap();
    fs::write(
        app.join("app.json"),
        fs::read_to_string(root().join("apps/hello/app.json"))
            .unwrap()
            .replace("  \"contractEdition\": \"slate-1\",\n", ""),
    )
    .unwrap();
    fs::write(
        app.join("app.contract"),
        r#"routes nav
  home "/"
  invalid "/invalid"
component App
  state saved = ""
  action store(value: string)
    saved = value
  view
    main navigationBack="back" width="100%" height="100%"
      for e in stack(nav) key=e.id
        column navigationKey=`${e.id}` navigationScroll="content" navigationBar="none" width="100%" height="100%"
          if e.name == "home"
            scroll id="content" flex=1
              input type="password" value=saved input=store testId="editor" aria-label="Editor"
          else
            scroll id="content" height=100
            scroll id="content" height=100
"#,
    )
    .unwrap();
    let mut host = Ios::launch("secure-open", &app, &out).unwrap();
    assert!(matches!(
        host.send(Record::Open("/".into())).result,
        Ok(Answered::Opened(Ok(_)))
    ));
    assert!(matches!(
        host.send(Record::Type {
            test_id: "editor".into(),
            text: "sample-private-value".into(),
        })
        .result,
        Ok(Answered::Input {
            verdict: Verdict::Accepted,
            ..
        })
    ));
    assert!(matches!(
        host.journal.last(),
        Some(crate::replay::Entry::SecureType)
    ));
    let refusal = host
        .send(Record::Open("/invalid".into()))
        .result
        .unwrap_err();
    assert!(
        refusal
            .message
            .contains("navigationScroll `content` names 2 nodes"),
        "{refusal:?}"
    );
    let current = host.send(Record::Url);
    assert!(
        matches!(&current.result, Ok(Answered::Url(url)) if url == "/"),
        "the accepted session is unusable after the refused open: {current:?}; {refusal:?}"
    );
}
