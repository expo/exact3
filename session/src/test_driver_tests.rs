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
fn a_typed_reply_survives_a_real_session_journal_replay() {
    let dir = Dir::fresh().unwrap();
    std::fs::write(dir.0.join("app.contract"), APP).unwrap();
    let script = r#"test "typed reply"
  at "/"
  fail fetch "https://fixture.example/" as decode times 2
  expect tree has "failure"
"#;
    let tests = parse(&dir.0, script).unwrap();
    run(&dir.0, crate::built_carrier(), &tests[0], |client, run| {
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
    })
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
    let tests = parse(&dir.0, script).unwrap();
    for (index, test) in tests.iter().enumerate() {
        run(&dir.0, crate::built_carrier(), test, |_, run| {
            assert!(run.hits.is_empty() && run.assertions.is_empty(), "{run:?}");
            assert_eq!(run.failures.len(), usize::from(index == 0), "{run:?}");
            if index == 0 {
                assert!(run.failures[0].contains("matched no release"), "{run:?}");
            }
            Ok(())
        })
        .unwrap();
    }
}

#[test]
fn a_foreign_capability_leaves_the_session_and_the_armed_failure_unchanged() {
    use exact_engine_api::Engine;
    let dir = Dir::fresh().unwrap();
    std::fs::write(dir.0.join("app.contract"), APP).unwrap();
    let tests = parse(&dir.0, "test \"open\"\n  at \"/\"\n").unwrap();
    run(
        &dir.0,
        crate::built_carrier(),
        &tests[0],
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
    )
    .unwrap();
    run(
        &dir.0,
        crate::built_carrier(),
        &tests[0],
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
    let tests = parse(&dir.0, source).unwrap();
    run(
        &dir.0,
        crate::built_carrier(),
        &tests[0],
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
fn hostless_test_executes_type_step_and_observes_updated_text() {
    let dir = Dir::fresh().unwrap();
    let app = r#"
component App
  state draft = ""
  state submitted = ""
  action edit(value: string)
    draft = value
  action send
    submitted = draft
  view
    column
      input value=draft input=edit aria-label="Composer" testId="composer"
      button press=send testId="send"
        text "Send"
      text submitted testId="out"

test "type and submit updates output"
  type "composer" "hello world"
  tap "send"
  expect text "out" == "hello world"
"#;
    std::fs::write(dir.0.join("app.contract"), app).unwrap();
    let tests = parse(&dir.0, app).unwrap();
    run(&dir.0, crate::built_carrier(), &tests[0], |_, result| {
        assert!(result.failures.is_empty(), "{result:?}");
        assert!(result.assertions.is_empty(), "{result:?}");
        Ok(())
    })
    .unwrap();
}
