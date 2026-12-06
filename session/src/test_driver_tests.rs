use super::*;
use crate::api::Range;
use exact_engine_api::{FailureKind, Reply};

const APP: &str = r#"shape Item
  title: string

source load() as shape Item
  url "https://fixture.example/item"

component Request
  resource item = load() as shape Item else empty(title="Loading")
  view
    column
      text item.title testId="status"
      if failed(item)
        text "Could not load the item" testId="failure"
"#;

#[test]
fn verification_replay_opens_the_origin_notes_collection() {
    let dir = Dir::fresh().unwrap();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/origin-notes");
    let app = dir.0.join("app");
    crate::copy_app(&fixture, &app).unwrap();
    let replay = dir.0.join("replay");
    let started = start_replay(
        &replay,
        &app,
        crate::built_carrier(),
        CompileMode::Verification,
    )
    .unwrap();
    let Started::New(handle) = started else {
        panic!("verification must start a fresh session");
    };
    let client = Client::connect(&replay).unwrap();
    assert!(matches!(
        client.call(Op::Open("/".into())).unwrap(),
        Answer::Opened(Ok(_))
    ));
    assert!(find(&client, "add").unwrap().is_some());
    let sources = crate::authored::Sources::read(&app).unwrap();
    let source_revision = sources.publication_contract_revision().unwrap();
    let refusal = client
        .call(Op::MountedAtRevision {
            place: exact_session_host::SourcePosition {
                file: "app.contract".into(),
                line: 18,
                col: Some(7),
            },
            source_revision,
        })
        .unwrap_err();
    assert_eq!(refusal.code, crate::api::Code::EditRefused);
    assert!(refusal
        .message
        .contains("differs from the mounted publication"));
    client.call(Op::Close).unwrap();
    handle.join();
    assert!(app.join(".exact/data").is_dir());
}

#[test]
fn a_typed_reply_survives_a_real_session_journal_replay() {
    let dir = Dir::fresh().unwrap();
    std::fs::write(dir.0.join("app.contract"), APP).unwrap();
    let script = r#"test "typed reply"
  at "/"
  fail fetch "https://fixture.example/" as decode times 2
  expect tree has "failure"
"#;
    let tests = parse(&dir.0, script, CompileMode::Development).unwrap();
    run(
        &dir.0,
        crate::built_carrier(),
        &tests[0],
        CompileMode::Development,
        |client, run| {
            assert!(
                run.failures.is_empty() && run.assertions.is_empty(),
                "{run:?}"
            );
            assert!(matches!(
                run.hits.as_slice(),
                [Hit {
                    reply: Reply::Failed {
                        kind: FailureKind::Decode,
                        ..
                    },
                    ..
                }]
            ));
            let checkpoint = client.checkpoint();
            let record = || call(client, Op::Record(Range::Since(None))).unwrap();
            let Answer::Record(before) = record() else {
                panic!("no journal")
            };
            assert!(before
                .last()
                .unwrap()
                .input
                .to_string()
                .contains("failed Decode"));
            assert!(matches!(
                call(client, Op::Reopen(checkpoint.clone()))?,
                Answer::Url(_)
            ));
            assert_eq!(client.checkpoint(), checkpoint);
            let Answer::Record(after) = record() else {
                panic!("no journal")
            };
            let inputs = |entries: Vec<crate::api::Recorded>| {
                entries
                    .into_iter()
                    .map(|entry| entry.input.to_string())
                    .collect::<Vec<_>>()
            };
            assert_eq!(inputs(before), inputs(after));
            assert!(find(client, "failure")?.is_some());
            Ok(())
        },
    )
    .unwrap();
}

#[test]
fn an_unused_counted_failure_is_reported_and_a_fresh_test_has_no_arm() {
    let dir = Dir::fresh().unwrap();
    std::fs::write(dir.0.join("app.contract"), APP).unwrap();
    let script = r#"test "never released"
  fail fetch "https://elsewhere.example/" times 1
  expect tree missing "failure"

test "ordinary release"
  expect tree missing "failure"
"#;
    let tests = parse(&dir.0, script, CompileMode::Development).unwrap();
    for (index, test) in tests.iter().enumerate() {
        run(
            &dir.0,
            crate::built_carrier(),
            test,
            CompileMode::Development,
            |_, run| {
                assert!(run.hits.is_empty() && run.assertions.is_empty(), "{run:?}");
                assert_eq!(run.failures.len(), usize::from(index == 0), "{run:?}");
                if index == 0 {
                    assert!(run.failures[0].contains("matched no release"), "{run:?}");
                }
                Ok(())
            },
        )
        .unwrap();
    }
}

#[test]
fn a_foreign_capability_leaves_the_session_and_the_armed_failure_unchanged() {
    use exact_engine_api::Engine;
    let dir = Dir::fresh().unwrap();
    std::fs::write(dir.0.join("app.contract"), APP).unwrap();
    let tests = parse(
        &dir.0,
        "test \"open\"\n  at \"/\"\n",
        CompileMode::Development,
    )
    .unwrap();
    run(
        &dir.0,
        crate::built_carrier(),
        &tests[0],
        CompileMode::Development,
        |client, result| {
            assert!(result.failures.is_empty());
            let [work] = client.take_work().try_into().unwrap();
            let before = client.checkpoint();
            let faults = Faults::default();
            let mut table = faults.lock();
            assert!(table.arm(&Failure::Fetch(FailureKind::Timeout).step(work.url.clone())));
            assert!(table.deliver(&work.url, false, |reply| {
                let mut foreign = work.capability.clone();
                foreign.session += 1;
                let verdict = call(
                    client,
                    Op::Answer {
                        capability: foreign,
                        reply,
                    },
                )?;
                assert!(matches!(verdict, Answer::Verdict(Verdict::WrongSession)));
                Err("wrong session".into())
            }));
            assert_eq!(client.checkpoint(), before);
            assert_eq!(table.unmet().len(), 1);
            assert!(table.hits.is_empty());
            Ok(())
        },
    )
    .unwrap();
}

#[test]
fn an_aborted_test_reports_its_unused_failure() {
    let dir = Dir::fresh().unwrap();
    std::fs::write(dir.0.join("app.contract"), APP).unwrap();
    let tests = parse(
        &dir.0,
        r#"test "abort"
  fail fetch "https://elsewhere.example/" as timeout times 1
  tap "missing"
  expect tree has "failure"
"#,
        CompileMode::Development,
    )
    .unwrap();
    run(
        &dir.0,
        crate::built_carrier(),
        &tests[0],
        CompileMode::Development,
        |client, result| {
            assert_eq!(result.failures.len(), 2, "{result:?}");
            assert!(
                result.failures[0].contains("matched no release"),
                "{result:?}"
            );
            assert!(
                result.failures[1].contains("no control \"missing\""),
                "{result:?}"
            );
            assert!(
                result.hits.is_empty() && result.assertions.is_empty(),
                "{result:?}"
            );
            let Answer::Record(turns) = call(client, Op::Record(Range::Since(None)))? else {
                return Err("the session did not return its test record".into());
            };
            assert_eq!(turns.len(), 1, "{turns:?}");
            Ok(())
        },
    )
    .unwrap();
}

#[test]
fn a_spent_reply_uses_up_the_fault_arm_when_its_commit_is_refused() {
    let dir = Dir::fresh().unwrap();
    let source = include_str!("../tests/refused-reply.contract");
    std::fs::write(dir.0.join("app.contract"), source).unwrap();
    let tests = parse(&dir.0, source, CompileMode::Development).unwrap();
    run(
        &dir.0,
        crate::built_carrier(),
        &tests[0],
        CompileMode::Development,
        |client, result| {
            assert!(result.failures.is_empty(), "{result:?}");
            assert_eq!(result.hits.len(), 1, "{result:?}");
            let Answer::Record(before) = call(client, Op::Record(Range::Since(None)))? else {
                return Err("the session did not return its test record".into());
            };
            let checkpoint = client.checkpoint();
            assert!(
                before
                    .last()
                    .unwrap()
                    .commit
                    .to_string()
                    .contains("NonFiniteValue"),
                "{before:?}"
            );
            call(client, Op::Reopen(checkpoint))?;
            let Answer::Record(after) = call(client, Op::Record(Range::Since(None)))? else {
                return Err("the session did not replay its test record".into());
            };
            assert_eq!(before.last().unwrap().commit, after.last().unwrap().commit);
            Ok(())
        },
    )
    .unwrap();
}

#[test]
fn the_failure_test_session_omits_callers_in_verification_mode() {
    let dir = Dir::fresh().unwrap();
    let app = format!(
        "{}\ncomponent Badge\n  props\n    id: string\n  view\n    text id testId=id\n",
        APP.replace(
            "      text item.title testId=\"status\"",
            "      Badge(id=\"a\")\n      Badge(id=\"b\")\n      text item.title testId=\"status\"",
        ),
    );
    std::fs::write(dir.0.join("app.contract"), app).unwrap();
    let source = r#"test "failed request"
  at "/"
  fail fetch "https://fixture.example/" as decode times 1
  expect tree has "failure"
"#;
    let mode = CompileMode::Verification;
    let tests = parse(&dir.0, source, mode).unwrap();
    let check = |mode, expected_callers| {
        run(
            &dir.0,
            crate::built_carrier(),
            &tests[0],
            mode,
            |client, result| {
                assert!(
                    result.failures.is_empty() && result.assertions.is_empty(),
                    "{result:?}"
                );
                assert_eq!(result.hits.len(), 1);
                let mut callers = 0;
                let mut sites = Vec::new();
                for id in ["a", "b"] {
                    let Answer::PublishedSite(Ok((_, site, _))) =
                        call(client, Op::PublishedSite(id.into()))?
                    else {
                        return Err("the badge has no declaration".into());
                    };
                    callers += usize::from(site.instance.is_some());
                    sites.push(site.source);
                }
                assert_eq!(sites[0], sites[1], "the badges share one declaration");
                assert_eq!(callers, expected_callers);
                Ok(())
            },
        )
        .unwrap();
    };
    check(CompileMode::Development, 2);
    check(mode, 0);
}
