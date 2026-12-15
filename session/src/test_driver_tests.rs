use super::*;
use crate::api::Range;
use exact_engine_api::{FailureKind, Reply};

const APP: &str = r#"type Item = {
  title: string,
}

source load() -> Item:
  url "https://fixture.example/item"

component Request:
  resource item = load() as shape Item else empty(title="Loading")
  view:
    column:
      text item.title testId="status"
      if failed(item):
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
fn standalone_tests_mount_static_native_styles() {
    let dir = Dir::fresh().unwrap();
    std::fs::write(
        dir.0.join("Badge.contract"),
        br##"component Badge:
  view:
    column rotate="45deg" background-image="linear-gradient(#112233, #445566)":
      text "Pending" testId="label"

test "read the badge":
  expect text "label" == "Pending"
"##,
    )
    .unwrap();
    let outcome = exact_test(&dir.0, "Badge.contract");
    assert_eq!(outcome.text, "1 tests, 0 failed", "{:?}", outcome.findings);
}

#[test]
fn collection_tests_mount_selectable_text() {
    let dir = Dir::fresh().unwrap();
    std::fs::write(
        dir.0.join("app.json"),
        r#"{"app":{"id":"dev.exact.notes","name":"Notes"}}"#,
    )
    .unwrap();
    std::fs::write(
        dir.0.join("app.contract"),
        r#"type Note = { id: string, title: string }
collection notes: Note key id origin:
  order (id)
component Notes:
  view:
    column:
      text "Notes" user-select="text" testId="heading"
      list virtualized=true height=200 estimated-item-height=40:
        for n in notes:
          text n.title
"#,
    )
    .unwrap();
    std::fs::write(
        dir.0.join("app.test.contract"),
        r#"test "read the heading":
  expect text "heading" == "Notes"
"#,
    )
    .unwrap();
    let outcome = exact_test(&dir.0, "app.test.contract");
    assert_eq!(outcome.text, "1 tests, 0 failed", "{:?}", outcome.findings);
}

#[test]
fn shared_fetch_responses_reach_each_fresh_session() {
    let dir = Dir::fresh().unwrap();
    std::fs::write(dir.0.join("app.contract"), APP).unwrap();
    let source = r#"answer fetch "https://fixture.example/" with 500
answer fetch "https://fixture.example/item" method POST with 404
answer fetch "https://fixture.example/item" method GET with 200 {"title":"Saved meal"}
test "shared":
  clock data
  expect request GET "https://fixture.example/item"
  expect no requests
  expect text "status" == "Saved meal"
test "override":
  answer fetch "https://fixture.example/item" method GET with 200 {"title":"Breakfast"}
  expect text "status" == "Breakfast"
test "fresh":
  expect text "status" == "Saved meal"
"#;
    let mode = CompileMode::Development;
    let tests = parse(&dir.0, source, mode).unwrap();
    assert_eq!(tests.len(), 3);
    for test in tests {
        run(&dir.0, crate::built_carrier(), &test, mode, |_, result| {
            assert!(
                result.failures.is_empty() && result.assertions.is_empty(),
                "{result:?}"
            );
            assert!(matches!(
                result.hits.as_slice(),
                [Hit {
                    reply: Reply::Response { status: 200, .. },
                    ..
                }]
            ));
            Ok(())
        })
        .unwrap();
    }
}

#[test]
fn data_wait_does_not_advance_the_virtual_clock() {
    let dir = Dir::fresh().unwrap();
    std::fs::write(
        dir.0.join("app.contract"),
        r#"component App:
  state phase = "ready"
  action finish:
    phase = "done"
  task later mount:
    after(100, finish)
  view:
    text phase testId="phase"
"#,
    )
    .unwrap();
    std::fs::write(
        dir.0.join("app.test.contract"),
        r#"test "wait without firing the timer":
  clock data
  clock +99
  expect text "phase" == "ready"
  clock +1
  expect text "phase" == "done"
"#,
    )
    .unwrap();
    let outcome = exact_test(&dir.0, "app.test.contract");
    assert!(outcome.findings.is_empty(), "{:?}", outcome.findings);
    assert_eq!(outcome.text, "1 tests, 0 failed");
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
    let suite = crate::startup::SuitePlan::new();
    for (index, test) in tests.iter().enumerate() {
        run_case(
            &dir.0,
            crate::built_carrier(),
            test,
            CompileMode::Development,
            Some(&suite),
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
        // An edit between cases belongs to the next invocation, not this suite.
        std::fs::write(dir.0.join("app.contract"), "invalid").unwrap();
    }
    assert!(CompileMode::Development.engine(&dir.0).is_err());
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
            assert!(table.deliver(&work.url, Some(&work.method), |reply| {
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

/// A component file run standalone (LLP 1191 S4b): `Card` owns a resource
/// and a mutation, has no outer `App`, and carries its own tests.
const CARD: &str = r#"type Item = {
  id: string,
  title: string,
}

source item(id: string) -> Item:
  url "https://cards.example/items/{id}"

source rename(id: string, title: string) -> Item:
  url "https://cards.example/items/{id}"
  method "PATCH"
  body json

component Card:
  state id = "a"
  resource shown = item(id) as shape Item else empty(id="", title="Loading")
  mutation saved as shape Item refreshes shown
  action save:
    send saved = rename(id, "Renamed")
  view:
    column:
      text shown.title testId="title"
      text `${failed(shown)}` testId="load-failed"
      text `${failed(saved)}` testId="save-failed"
      button press=save testId="save":
        text "Save"

test "the card shows its stand-in before its reply":
  at "/"
  before data
  expect text "title" == "Loading"

test "the card's own load and save each take their reply":
  fail fetch "https://cards.example/"
  at "/"
  expect text "load-failed" == "true"
  expect text "save-failed" == "false"
  tap "save"
  expect text "save-failed" == "true"
"#;

/// An app beside the component, whose own test would fail if it ran: the
/// component file, not the app, is what a standalone test mounts.
const BESIDE: &str = "component App\n  view\n    text \"app\" testId=\"title\"\n";

fn request(cwd: &Path, file: &str) -> exact_op::Request {
    exact_op::Request {
        verb: "test",
        host: None,
        target: Some(file.into()),
        flags: Default::default(),
        args: Default::default(),
        argv: vec![],
        cwd: cwd.into(),
    }
}

fn exact_test(cwd: &Path, file: &str) -> exact_op::Outcome {
    crate::cli::authored_test(&request(cwd, file))
}

fn card_app(card: &str) -> Dir {
    let dir = Dir::fresh().unwrap();
    std::fs::write(dir.0.join("app.contract"), BESIDE).unwrap();
    std::fs::create_dir(dir.0.join("components")).unwrap();
    std::fs::write(dir.0.join("components/Card.contract"), card).unwrap();
    dir
}

/// The failures of each test the outcome reports, by name.
fn failures(outcome: &exact_op::Outcome) -> Vec<(String, Vec<String>)> {
    let rows = outcome.result["tests"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    (rows.iter())
        .map(|row| {
            let failed = row["failures"].as_array().unwrap().iter();
            let failed = failed.map(|f| f.as_str().unwrap().to_owned());
            (row["name"].as_str().unwrap().to_owned(), failed.collect())
        })
        .collect()
}

#[test]
fn a_component_file_runs_its_own_tests_standalone() {
    let dir = card_app(CARD);
    let outcome = exact_test(&dir.0, "components/Card.contract");
    assert!(outcome.findings.is_empty(), "{:?}", outcome.findings);
    let ran = failures(&outcome);
    assert_eq!(ran.len(), 2, "{ran:?}");
    assert!(ran.iter().all(|(_, f)| f.is_empty()), "{ran:?}");
    assert_eq!(outcome.text, "2 tests, 0 failed");
    // The load, the save, and the reload a failed save reconciles: each
    // asked and each answered, on tickets in that order.
    let injected = outcome.result["tests"][1]["injected"].as_array().unwrap();
    let tickets: Vec<u64> = injected
        .iter()
        .map(|i| i["ticket"].as_u64().unwrap())
        .collect();
    assert_eq!(tickets, [1, 2, 3], "{injected:?}");
    // With no app beside it, the component still runs.
    std::fs::remove_file(dir.0.join("app.contract")).unwrap();
    let alone = exact_test(&dir.0, "components/Card.contract");
    assert_eq!(alone.text, "2 tests, 0 failed", "{:?}", alone.findings);
}

/// Seeds: a failing assertion fails with its counterexample, and a file
/// that cannot run (a root that takes props, no test, no such file) is
/// refused before any session starts, never passed.
#[test]
fn seeded_standalone_component_failures_and_refusals_are_reported() {
    let anchor = "expect text \"title\" == \"Loading\"";
    assert_eq!(CARD.matches(anchor).count(), 1, "the seed's anchor");
    let wrong = CARD.replace(anchor, "expect text \"title\" == \"Renamed\"");
    let outcome = exact_test(&card_app(&wrong).0, "components/Card.contract");
    let ran = failures(&outcome);
    let want = "expected text \"title\" to be \"Renamed\", got Some(\"Loading\")";
    assert_eq!(ran[0].1, [want], "{ran:?}");
    assert_eq!(outcome.text, "2 tests, 1 failed");
    assert!(outcome.findings[0].message.contains(want));

    let missing_id = CARD.replace(anchor, "expect text \"nonexistent\" == \"Loading\"");
    let missing_outcome = exact_test(&card_app(&missing_id).0, "components/Card.contract");
    let missing_ran = failures(&missing_outcome);
    assert_eq!(
        missing_ran[0].1,
        ["expected text \"nonexistent\" to be \"Loading\", but no node has testId \"nonexistent\""]
    );

    let props = "  state id = \"a\"\n";
    assert_eq!(CARD.matches(props).count(), 1, "the seed's anchor");
    let with_props = CARD.replace(props, "  props\n    id: string\n");
    let missing = CARD.split("\ntest ").next().unwrap().to_owned();
    let shape = "item(id) as shape Item else";
    assert_eq!(CARD.matches(shape).count(), 1, "the seed's anchor");
    let unknown = CARD.replace(shape, "item(id) as shape Missing else");
    let url = "source item(id: string) -> Item:\n  url \"https://cards.example/items/{id}\"\n";
    assert_eq!(CARD.matches(url).count(), 1, "the seed's anchor");
    let module = CARD.replace(url, "");
    for (card, file, says) in [
        (unknown.as_str(), "components/Card.contract", "`Missing`"),
        (
            module.as_str(),
            "components/Card.contract",
            "`Card` asks `item`, which only an app's data module answers",
        ),
        (
            with_props.as_str(),
            "components/Card.contract",
            "`Card` takes props (`id`)",
        ),
        (
            missing.as_str(),
            "components/Card.contract",
            "declare at least one test",
        ),
        (
            CARD,
            "components/Gone.contract",
            "components/Gone.contract: ",
        ),
    ] {
        let outcome = exact_test(&card_app(card).0, file);
        assert!(outcome.result.is_null(), "{file}: {:?}", outcome.result);
        let message = &outcome.findings[0].message;
        assert!(message.contains(says), "{says:?}: {message}");
    }
}

/// With no app around it, a named file that cannot run is refused for its
/// own cause, never as a directory with no app: a root that takes props, a
/// file that does not parse, and a missing file. The same component without
/// the defect runs there. Seed, run by hand: looking for the app before the
/// file is classified refuses each as `session.no-app`.
#[test]
fn seeded_standalone_refusals_outside_an_app_name_their_own_cause() {
    let props = "  state id = \"a\"\n";
    let with_props = CARD.replace(props, "  props:\n    id: string\n");
    let view = "  view:\n    column:\n";
    assert_eq!(CARD.matches(view).count(), 1, "the seed's anchor");
    let broken = CARD.replace(view, "  view:\n    column(\n");
    for (card, file, says) in [
        (
            with_props.as_str(),
            "components/Card.contract",
            "`Card` takes props (`id`)",
        ),
        (
            broken.as_str(),
            "components/Card.contract",
            "components/Card.contract: ",
        ),
        (
            CARD,
            "components/Gone.contract",
            "components/Gone.contract: ",
        ),
    ] {
        let dir = card_app(card);
        std::fs::remove_file(dir.0.join("app.contract")).unwrap();
        let outcome = exact_test(&dir.0, file);
        assert!(outcome.result.is_null(), "{file}: {:?}", outcome.result);
        let finding = &outcome.findings[0];
        assert_eq!(
            finding.id,
            exact_diag::ids::SESSION_REFUSED.name,
            "{says}: {finding:?}"
        );
        assert!(
            finding.message.contains(says),
            "{says:?}: {}",
            finding.message
        );
    }
    let dir = card_app(CARD);
    std::fs::remove_file(dir.0.join("app.contract")).unwrap();
    let ran = exact_test(&dir.0, "components/Card.contract");
    assert_eq!(ran.text, "2 tests, 0 failed", "{:?}", ran.findings);
    // `exact test` naming no file, with no app, is a directory with no app.
    let outcome = crate::cli::authored_test(&exact_op::Request {
        target: None,
        ..request(&dir.0, "")
    });
    assert_eq!(outcome.findings[0].id, exact_diag::ids::SESSION_NO_APP.name);
}

/// A component inside an app compiles within that app, alone as through
/// it: `use Item from "../shared/Types.contract"` resolves standalone.
#[test]
fn a_component_file_imports_from_its_app_when_run_standalone() {
    let shape = "type Item = {\n  id: string,\n  title: string,\n}\n\n";
    assert_eq!(CARD.matches(shape).count(), 1, "the shape moved");
    let card = CARD.replace(shape, "use Item from \"../shared/Types.contract\"\n\n");
    let dir = card_app(&card);
    std::fs::create_dir(dir.0.join("shared")).unwrap();
    std::fs::write(dir.0.join("shared/Types.contract"), shape).unwrap();
    let outcome = exact_test(&dir.0, "components/Card.contract");
    assert_eq!(outcome.text, "2 tests, 0 failed", "{:?}", outcome.findings);
    // From inside `components/`, the same file and the same app.
    let inside = exact_test(&dir.0.join("components"), "Card.contract");
    assert_eq!(inside.text, "2 tests, 0 failed", "{:?}", inside.findings);
    // With no app around it, its own directory bounds it, and the import
    // that leaves it is refused by name.
    std::fs::remove_file(dir.0.join("app.contract")).unwrap();
    let alone = exact_test(&dir.0, "components/Card.contract");
    assert!(alone.result.is_null(), "{:?}", alone.result);
    assert_eq!(alone.findings[0].id, exact_diag::ids::SESSION_REFUSED.name);
    let leaves = "`../shared/Types.contract` leaves the app directory";
    assert!(
        alone.findings[0].message.contains(leaves),
        "{:?}",
        alone.findings
    );
}

#[test]
fn hostless_test_runs_type_and_request_assertions_on_notes() {
    let notes = Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/notes");
    let outcome = exact_test(&notes, "app.test.contract");
    assert!(
        outcome.findings.is_empty(),
        "apps/notes tests must pass under exact test: {:?}",
        outcome.findings
    );
    assert_eq!(outcome.text, "3 tests, 0 failed");
}

#[test]
fn hostless_test_drives_select_range_dialog_modal_route_svg_role_and_app_ts() {
    let dir = Dir::fresh().unwrap();
    std::fs::write(
        dir.0.join("app.json"),
        r#"{"app":{"id":"dev.exact.wave9","name":"Wave 9"}}"#,
    )
    .unwrap();
    std::fs::write(
        dir.0.join("app.ts"),
        r#"export function doubleVal(n: number): { doubled: number; label: string } {
  return { doubled: n * 2, label: "x2=" + (n * 2) };
}
"#,
    )
    .unwrap();
    std::fs::write(
        dir.0.join("app.contract"),
        r#"routes nav:
  home "/" render=build
  detail "/detail" render=build

type Calc = {
  doubled: number,
  label: string,
}

component App:
  state city = "sf"
  state level = 2
  state cleared = false
  resource calc = doubleVal(level) as shape Calc else empty(doubled=0, label="empty")

  action setCity(v: string):
    city = v
  action setLevel(v: number):
    level = v
  action showConfirm:
    showModal("confirm")
  action doClear:
    cleared = true
  action openDetail:
    nav = push(nav, "detail")

  view:
    main:
      for e in stack(nav) key=e.id:
        if e.name == "home":
          column navigationKey=`${e.id}`:
            svg viewBox="0 0 24 24" width=24 height=24 role="img" aria-label="Icon":
              circle cx=12 cy=12 r=8
            select value=city change=setCity aria-label="City" testId="city":
              option value="sf" "San Francisco"
              option value="ny" "New York"
            text city testId="city-out"
            input type="range" value=level min=0 max=10 input=setLevel aria-label="Level" testId="level"
            text calc.label testId="calc-out"
            button press=showConfirm testId="open-action-modal":
              text "Show"
            button commandfor="confirm" command="show-modal" testId="open-cmd-modal":
              text "Cmd Show"
            button press=openDetail testId="go-detail":
              text "Detail"
            text (cleared ? "cleared" : "active") testId="cleared-out"
            dialog id="confirm" role="alertdialog" aria-label="Confirm":
              text "Confirm reset?"
              button commandfor="confirm" command="close" testId="cancel-clear":
                text "Cancel"
              button commandfor="confirm" command="close" press=doClear testId="confirm-clear":
                text "Confirm"
        else:
          column navigationKey=`${e.id}` navigationPresentation="modal":
            text "Detail sheet" testId="detail-out"
"#,
    )
    .unwrap();
    std::fs::write(
        dir.0.join("app.test.contract"),
        r#"test "drives select, range, app.ts, dialog, svg role=img, and modal route":
  at "/"
  expect text "city-out" == "sf"
  expect text "calc-out" == "x2=4"
  type "city" "ny"
  expect text "city-out" == "ny"
  type "level" "7"
  expect text "calc-out" == "x2=14"
  tap "open-action-modal"
  tap "open-cmd-modal"
  tap "confirm-clear"
  expect text "cleared-out" == "cleared"
  tap "go-detail"
  expect text "detail-out" == "Detail sheet"
"#,
    )
    .unwrap();
    let outcome = exact_test(&dir.0, "app.test.contract");
    assert!(
        outcome.findings.is_empty(),
        "select/range/dialog/svg/modal/app.ts test must pass under exact test: {:?}",
        outcome.findings
    );
    assert_eq!(outcome.text, "1 tests, 0 failed");
}

#[test]
fn hostless_test_suggests_near_match_testid_and_explains_missing_request_body() {
    let dir = Dir::fresh().unwrap();
    std::fs::write(
        dir.0.join("app.json"),
        r#"{"app":{"id":"dev.exact.r8-hints","name":"Hints"}}"#,
    )
    .unwrap();
    std::fs::write(
        dir.0.join("app.contract"),
        r#"type Item = {
  id: string,
}

source save(id: string) -> Item:
  url "http://127.0.0.1:43210/items/{id}"
  method "PATCH"
  body json

component App:
  mutation saved as shape Item
  action go:
    send saved = save("1")
  view:
    main:
      text "Hello" testId="Detail-name"
      button press=go testId="save-btn":
        text "Save"
"#,
    )
    .unwrap();
    std::fs::write(
        dir.0.join("app.test.contract"),
        r#"test "case typo suggests real testId":
  at "/"
  expect text "detail-name" == "Hello"

test "missing request body explains JSON body":
  at "/"
  tap "save-btn"
  expect request PATCH "http://127.0.0.1:43210/items/1"
"#,
    )
    .unwrap();
    let outcome = exact_test(&dir.0, "app.test.contract");
    assert_eq!(outcome.text, "2 tests, 2 failed");
    assert!(
        outcome
            .findings
            .iter()
            .any(|f| f.message.contains(r#"(did you mean "Detail-name"?)"#)),
        "expected near-match testId hint: {:?}",
        outcome.findings
    );
    assert!(
        outcome.findings.iter().any(|f| f
            .message
            .contains("request carried a JSON body; include the expected body after the URL")),
        "expected request body hint: {:?}",
        outcome.findings
    );
}

#[test]
fn layout_assertions_read_the_published_scene_after_a_resize() {
    let dir = Dir::fresh().unwrap();
    std::fs::write(
        dir.0.join("app.contract"),
        r#"component App:
  state bounds = ""
  action read:
    let card = frame("card")
    bounds = `${card.x},${card.y} ${card.width}x${card.height} in ${measure("page").width}`
  view:
    column id="page" testId="root":
      column margin-left=12 padding-top=4 testId="outer":
        column id="card" width=80 height=32 testId="meal":
          text "Meal" testId="title"
      button "Read" testId="read" press=read
      text bounds testId="bounds"
"#,
    )
    .unwrap();
    let script = r#"size 320x480
test "nested boxes and resize":
  tap "read"
  expect text "bounds" == "12,4 80x32 in 320"
  expect layout "root" width == 320
  expect layout "meal" width == 80
  expect layout "meal" x == 12
  expect layout "meal" centerY == layout "meal" y + 16
  expect layout "meal" left == layout "outer" left
  expect layout "meal" top == layout "outer" top + 4
  expect layout "meal" centerX == layout "outer" left + 40
  expect layout "meal" height >= 32.25 within 0.25
  expect layout "meal" height == 32.2 within 0.2
  resize 500x600
  tap "read"
  expect text "bounds" == "12,4 80x32 in 500"
  expect layout "root" right == 500
  expect layout "meal" bottom <= layout "outer" top + 36
test "wrong width":
  expect layout "meal" width == 81
test "missing node":
  expect layout "missing" width == 0
test "a small positive offset still matters":
  expect layout "meal" right == layout "meal" right + 0.0000000000000001
test "a container supplies no text baseline":
  expect layout "outer" baseline == 0
"#;
    let mode = CompileMode::Development;
    let tests = parse(&dir.0, script, mode).unwrap();
    for (test, expected) in tests.iter().zip([
        None,
        Some("80"),
        Some("missing"),
        Some("measured 0"),
        Some("baseline"),
    ]) {
        run(&dir.0, crate::built_carrier(), test, mode, |_, result| {
            assert!(result.failures.is_empty(), "{result:?}");
            if let Some(expected) = expected {
                assert_eq!(result.assertions.len(), 1, "{result:?}");
                assert!(result.assertions[0].contains(expected), "{result:?}");
            } else {
                assert!(result.assertions.is_empty(), "{result:?}");
            }
            Ok(())
        })
        .unwrap();
    }
}

/// LLP 1172.008.001 D2: `expect wakelock` reads the session's committed wake result.
#[test]
fn expect_wakelock_reads_the_committed_wake_result() {
    let dir = Dir::fresh().unwrap();
    std::fs::write(
        dir.0.join("app.contract"),
        r#"component Player:
  state playing = false
  state shown = true
  action play:
    playing = !playing
  action hide:
    shown = !shown
  view:
    column:
      button "Play" press=play testId="play"
      button "Hide" press=hide testId="hide"
      column display=(shown ? "flex" : "none"):
        column wakelock=(playing ? "screen" : "none"):
          text "video"

test "held while displayed":
  expect wakelock released
  tap "play"
  expect wakelock held
  tap "hide"
  expect wakelock released
  tap "hide"
  expect wakelock held
  tap "play"
  expect wakelock released
"#,
    )
    .unwrap();
    let outcome = exact_test(&dir.0, "app.contract");
    assert_eq!(outcome.text, "1 tests, 0 failed", "{:?}", outcome.findings);
    // The seeded expectation: the assertion fails when the result disagrees.
    std::fs::write(
        dir.0.join("app.test.contract"),
        "test \"wrong\":\n  expect wakelock held\n",
    )
    .unwrap();
    let outcome = exact_test(&dir.0, "app.test.contract");
    assert_eq!(outcome.text, "1 tests, 1 failed", "{:?}", outcome.findings);
    assert!(
        format!("{:?}", outcome.findings).contains("expected wakelock held"),
        "{:?}",
        outcome.findings
    );
}
