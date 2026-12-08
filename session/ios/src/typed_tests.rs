use super::*;
use std::collections::BTreeMap;

fn stage_notes(root: &Path) -> PathBuf {
    resident_tests::stage_app(
        &exact_apple_tool::root().join("apps/notes"),
        root.join("app"),
    )
}

fn opened(host: &mut Ios, url: &str) {
    assert!(matches!(
        host.send(Record::Open(url.into())).result.unwrap(),
        Answered::Opened(Ok(_))
    ));
}

fn edit(id: &str, property: &str, value: &str) -> Record {
    Record::SetStyle {
        test_id: id.into(),
        property: property.into(),
        value: value.into(),
    }
}

fn type_before_candidate(host: &mut Ios) {
    opened(host, "/notes/1");
    for text in ["live draft", "latest draft"] {
        let typed = host.send(Record::Type {
            test_id: "title".into(),
            text: text.into(),
        });
        assert!(
            matches!(
                typed.result,
                Ok(Answered::Input {
                    verdict: exact_session_host::Verdict::Accepted,
                    ..
                })
            ),
            "{typed:?}"
        );
    }
    opened(host, "/nowhere");
}

#[test]
#[ignore = "creates and deletes an iOS simulator"]
fn seeded_typed_replay_abort_preserves_the_live_session() {
    let root = std::env::temp_dir().join(format!("ex-ios-style-abort-{}", std::process::id()));
    let app = stage_notes(&root);
    let mut host = Ios::launch("style-abort", &app, &root).unwrap();
    type_before_candidate(&mut host);
    let read = Record::Style {
        test_id: "not-found".into(),
        property: "row_gap".into(),
    };
    let before = host.send(read.clone());
    assert!(matches!(&before.result, Ok(Answered::Style(Some(value))) if value == "8px"));
    let requests = host.send(Record::Requests);
    assert!(matches!(&requests.result, Ok(Answered::Requests(rows)) if !rows.is_empty()));
    let query = |host: &mut Ios, journal: bool| {
        let checkpoint = (host.at, host.journal.len());
        let answer = host.send(Record::Build);
        assert!(matches!(answer.result, Ok(Answered::Build(_))));
        if journal {
            host.journal.push(replay::Entry::journaled_build());
        }
        ((host.at, host.journal.len()) == checkpoint)
            .then(|| serde_json::to_value(answer).unwrap())
            .ok_or("Record::Build advanced the iOS host journal")
    };
    let build = query(&mut host, false).unwrap();
    assert_eq!(
        query(&mut host, true).unwrap_err(),
        "Record::Build advanced the iOS host journal"
    );
    assert_eq!(host.journal.pop(), Some(replay::Entry::journaled_build()));
    eprintln!("journaled build query seed refused");
    let pid = host.pid;
    let records = host.journal.clone();
    let witness = host.lease.with_file_name("witness");
    let delivered = fs::read_to_string(&witness).unwrap();
    assert_eq!(
        delivered, "2",
        "two native typings must reach the old process"
    );
    let invalid = host.send(edit("not-found", "gap", "red"));
    assert_eq!(invalid.result.unwrap_err().id, "session.refused");
    assert_eq!(invalid.at, before.at);
    assert_eq!(
        serde_json::to_value(host.send(Record::Build)).unwrap(),
        build
    );
    host.seed = "abort-after-replayed-input".into();
    let aborted = host.send(edit("not-found", "gap", "16"));
    let error = aborted.result.unwrap_err().message;
    assert!(
        error.contains("replacement replay aborted after accepted input")
            && !error.contains("recovery:"),
        "{error}"
    );
    assert_eq!(aborted.at, before.at);
    assert_eq!(host.pid, pid);
    assert!(host.source.is_none());
    assert_eq!(host.journal, records);
    assert_eq!(
        fs::read_to_string(&witness).unwrap(),
        delivered,
        "an aborted candidate overwrote the previous input witness"
    );
    assert!(!host.lease.with_file_name("witness-1").exists());
    assert_eq!(
        serde_json::to_value(host.send(Record::Build)).unwrap(),
        build
    );

    assert_eq!(
        serde_json::to_value(host.send(read.clone())).unwrap(),
        serde_json::to_value(before).unwrap()
    );
    assert_eq!(
        serde_json::to_value(host.send(Record::Requests)).unwrap(),
        serde_json::to_value(requests).unwrap()
    );
    eprintln!("real refusal and candidate replay abort leave the UIKit gap, revision, journal, PID and nonempty requests unchanged");
    host.seed.clear();
    assert!(matches!(
        host.send(edit("not-found", "gap", "16")).result.unwrap(),
        Answered::StyleSet(exact_session_host::Applied::Replayed)
    ));
    assert!(matches!(host.send(read).result, Ok(Answered::Style(Some(value))) if value == "16px"));
    assert_ne!(host.witness, witness);
    assert_eq!(fs::read_to_string(&host.witness).unwrap(), delivered);
    assert!(!witness.exists());
    assert!(host.send(Record::Close).result.is_ok());
    fs::remove_dir_all(root).unwrap();
}

#[test]
#[ignore = "reads why before and after a native replay abort"]
fn why_preserves_the_publication_on_a_replay_abort() {
    use exact_session::{
        api::{Answer as Said, Op, Why},
        client::Client,
        Hosts,
    };

    let root = std::env::temp_dir().join(format!("ex-ios-why-abort-{}", std::process::id()));
    let app = stage_notes(&root);
    let dir = exact_session::default_dir(&app).unwrap();
    let source = app.clone();
    let hosts = Hosts::default().carrier_with_staged_style(
        "ios",
        std::sync::Arc::new(|app, dir| {
            let mut host = Ios::launch_at(app, dir)?;
            host.0.seed = "abort-after-replayed-input".into();
            Ok(Box::new(host))
        }),
    );
    let started = exact_session::start_for(
        Some(&app),
        &dir,
        move || exact_session::core_engine(&source),
        hosts,
    )
    .unwrap();
    assert!(matches!(started, exact_session::Started::New(_)));
    struct Session(PathBuf);
    impl Drop for Session {
        fn drop(&mut self) {
            exact_session::close(&self.0).unwrap();
        }
    }
    let session = Session(dir);
    let client = Client::connect(&session.0).unwrap();
    let send = |record| {
        let Said::Host(answer) = client
            .call(Op::Host {
                host: "ios".into(),
                record: serde_json::to_value(record).unwrap(),
            })
            .unwrap()
        else {
            panic!("expected an iOS host answer");
        };
        serde_json::from_value::<Answer>(answer).unwrap()
    };
    assert!(matches!(
        send(Record::Open("/notes/1".into())).result,
        Ok(Answered::Opened(Ok(_)))
    ));
    assert!(matches!(
        send(Record::Type {
            test_id: "title".into(),
            text: "preserve this draft".into(),
        })
        .result,
        Ok(Answered::Input {
            verdict: exact_session_host::Verdict::Accepted,
            ..
        })
    ));
    assert!(matches!(
        send(Record::Open("/nowhere".into())).result,
        Ok(Answered::Opened(Ok(_)))
    ));
    let why = || {
        let Said::Why(Ok(answer)) = client.call(Op::Why("ios/publication".into())).unwrap() else {
            panic!("expected the live publication after replay");
        };
        let Why::Build(build) = *answer else {
            panic!("expected an iOS build record");
        };
        build
    };
    let checkpoint = || {
        assert!(matches!(send(Record::Url).result, Ok(Answered::Url(_))));
        client.checkpoint()
    };
    let before = (why(), checkpoint());
    let refused = send(edit("not-found", "gap", "16")).result.unwrap_err();
    assert!(
        refused
            .message
            .contains("replacement replay aborted after accepted input"),
        "{refused:?}"
    );
    assert_eq!((why(), checkpoint()), before);
    drop(session);
    fs::remove_dir_all(root).unwrap();
}

pub(super) fn exited_listener_refuses_build_and_reads(host: &mut Ios) {
    assert!(matches!(
        host.send(Record::Build).result,
        Ok(Answered::Build(_))
    ));
    let pid = host.pid;
    let journal = host.journal.clone();
    let at = host.at;
    host.device.as_mut().unwrap().stop(pid).unwrap();

    let failed = host.send(Record::Url).result.unwrap_err();
    eprintln!("read after app exit: {}", failed.message);
    let unavailable = host.send(Record::Build).result;
    assert!(
        matches!(&unavailable, Err(error) if error.id == ids::SESSION_WHY_UNANSWERED.name),
        "why answered for an exited app: {unavailable:?}"
    );
    let read = host.send(Record::Url).result.unwrap_err();
    assert!(read.message.contains("host is closed"), "{read:?}");
    assert!(host.stream.is_none());
    assert_eq!(host.pid, pid, "a read relaunched the host");
    assert_eq!((host.at, &host.journal), (at, &journal));
}

#[test]
#[ignore = "terminates its app on a real iOS simulator and reads the carrier"]
fn an_exited_ios_listener_refuses_why_and_the_next_read() {
    let root = std::env::temp_dir().join(format!("ex-ios-read-exit-{}", std::process::id()));
    let app = stage_notes(&root);
    let mut host = Ios::launch("read-exit", &app, &root).unwrap();
    opened(&mut host, "/notes/1");
    exited_listener_refuses_build_and_reads(&mut host);
    assert!(host.send(Record::Close).result.is_ok());
    fs::remove_dir_all(root).unwrap();
}

#[test]
#[ignore = "disconnects a previously recorded process while its replacement is replaying"]
fn seeded_typed_replay_does_not_restore_an_unreachable_handle() {
    let root = std::env::temp_dir().join(format!("ex-ios-replay-exit-{}", std::process::id()));
    let app = stage_notes(&root);
    let mut host = Ios::launch("replay-exit", &app, &root).unwrap();
    type_before_candidate(&mut host);
    host.seed = "abort-with-exited-app".into();
    let aborted = host.send(edit("not-found", "gap", "16"));
    let error = &aborted.result.unwrap_err().message;
    assert!(
        error.contains("replacement replay aborted after accepted input"),
        "{error}"
    );
    assert_eq!(host.pid, 0, "recovery restored an exited PID");
    assert!(
        host.stream.is_none(),
        "recovery restored a disconnected stream"
    );
    assert_eq!(aborted.at, Revisions::default());
    assert!(host.send(Record::Url).result.is_err());
    host.seed.clear();
    assert!(host.send(Record::Relaunch).result.is_ok());
    opened(&mut host, "/nowhere");
    assert!(host.send(Record::Close).result.is_ok());
    fs::remove_dir_all(root).unwrap();
}

fn visibility_work_findings(work: &BTreeMap<String, u64>, rows: u64) -> Vec<String> {
    // The cold publication has the row labels, the edited label and the column.
    // Visibility visits each node at most once and memoizes ancestor reads.
    let limit = rows + 2;
    ["hidden-read", "hidden-visit"]
        .into_iter()
        .filter_map(|kind| match work.get(kind) {
            None => Some(format!("{kind} is missing")),
            Some(&actual) if actual > limit => {
                Some(format!("{kind} counted {actual}, limit {limit}"))
            }
            Some(_) => None,
        })
        .collect()
}

#[test]
fn visibility_work_refuses_missing_and_excess_counters() {
    for rows in [8, 64] {
        let limit = rows + 2;
        let work = BTreeMap::from([
            ("hidden-read".into(), limit),
            ("hidden-visit".into(), limit),
        ]);
        assert!(visibility_work_findings(&work, rows).is_empty());
        for kind in ["hidden-read", "hidden-visit"] {
            let mut seeded = work.clone();
            seeded.remove(kind);
            let missing = visibility_work_findings(&seeded, rows);
            seeded.insert(kind.into(), limit + 1);
            let excess = visibility_work_findings(&seeded, rows);
            assert_eq!(
                [missing, excess],
                [
                    vec![format!("{kind} is missing")],
                    vec![format!("{kind} counted {}, limit {limit}", limit + 1)],
                ],
                "{rows} rows"
            );
        }
    }
}

#[test]
#[ignore = "counts UIKit publication and binding work on real iOS simulators"]
fn typed_replay_work_reports_awaited_binding_bound() {
    let root = std::env::temp_dir().join(format!("ex-ios-style-work-{}", std::process::id()));
    let app = root.join("app");
    fs::create_dir_all(&app).unwrap();
    fs::write(
        app.join("app.json"),
        r#"{"name":"Typed edit work","app":{"id":"typed-edit-work","name":"Typed edit work"}}"#,
    )
    .unwrap();
    let mut binding_work = Vec::new();
    let mut failures = Vec::new();
    for count in [8, 64] {
        let items = (0..count)
            .map(|i| i.to_string())
            .collect::<Vec<_>>()
            .join(", ");
        let text = format!(
            "component App\n  state items = [{items}]\n  view\n    column\n      text \"Edit\" testId=\"edited\" opacity=1\n      for item in items key=item\n        text `Row ${{item}}`\n"
        );
        fs::write(app.join("app.contract"), text).unwrap();
        let mut host =
            Ios::launch("style-work", &app, &root.join(format!("host-{count}"))).unwrap();
        opened(&mut host, "/");
        for (seed, value, records, open_attempts) in [
            ("count-style-replay", "0.5", 8, 1),
            ("count-style-replay-extra", "0.25", 9, 2),
        ] {
            host.edit_work.clear();
            host.seed = seed.into();
            let start = Instant::now();
            let edit = host.send(edit("edited", "opacity", value));
            let elapsed = start.elapsed();
            assert!(matches!(edit.result.unwrap(), Answered::StyleSet(_)));
            let work = host.edit_work.clone();
            let style = host
                .send(Record::Style {
                    test_id: "edited".into(),
                    property: "opacity".into(),
                })
                .result
                .unwrap();
            assert!(matches!(style, Answered::Style(Some(actual)) if actual == value));
            eprintln!(
                "{count} rows, {seed}: {work:?}, {:.3} ms",
                elapsed.as_secs_f64() * 1000.
            );
            assert_eq!(
                work.get("viewport-takes"),
                work.get("publication-attempt"),
                "{count} rows, {seed}: the resident viewport and publication count the same take"
            );
            assert_eq!(work["records"], records);
            for kind in [
                "publications",
                "publication-attempts",
                "builds",
                "installs",
                "starts",
                "retirements",
            ] {
                assert_eq!(work[kind], 1, "{kind}");
            }
            for kind in [
                "created",
                "framed",
                "parented",
                "publication-attempt",
                "updated",
            ] {
                assert!(work[kind] > 0, "{kind}");
            }
            assert_eq!(work["open-publication-attempts"], open_attempts);
            failures.extend(
                visibility_work_findings(&work, count)
                    .into_iter()
                    .map(|finding| format!("{count} rows, {seed}: {finding}")),
            );
            let mut exceeded = Vec::new();
            let mut unbounded = Vec::new();
            for (kind, actual) in &work {
                let limit = match kind.as_str() {
                    "records" => 8,
                    "requests-bytes" => 2048,
                    "replies-bytes" => 8192 + 2048 * count,
                    // This journal contains one cold open, whose whole frame has no retry.
                    "open-publication-attempts" => 1,
                    // Poll before and after each of eight records, once at open and once
                    // after acknowledging its frame. Both counters measure the same poll.
                    "publication-attempt" => 2 * 8 + 2,
                    "viewport-takes" | "hidden-read" | "hidden-visit" => continue,
                    "publications"
                    | "publication-attempts"
                    | "builds"
                    | "installs"
                    | "starts"
                    | "retirements" => 1,
                    "ordered" => 3 * (count + 1),
                    "created" | "framed" | "gates" | "parented" | "removed" | "root-ancestors"
                    | "updated" | "visibility" => count + 2,
                    // A scope attempt starts the scope pass for a publication. This plan
                    // has no scopes, fields, input events, navigation chrome or dialogs.
                    "scope-attempt"
                    | "scope-read"
                    | "scope-visit"
                    | "scope-paint"
                    | "colour-scope"
                    | "field-read"
                    | "field-write"
                    | "field-settle"
                    | "field-edit-read"
                    | "input-turn"
                    | "chrome"
                    | "dialog-retirement"
                    | "dialog-retirement-deferred"
                    | "dialog-retirement-post"
                    | "navigation-stack"
                    | "navigation-insert"
                    | "navigation-remove" => 0,
                    _ => {
                        unbounded.push((kind.as_str(), *actual));
                        continue;
                    }
                };
                if *actual > limit {
                    exceeded.push((kind.as_str(), *actual, limit));
                }
            }
            if !unbounded.is_empty() {
                failures.push(format!(
                    "{count} rows, {seed}: unbounded work kinds {unbounded:?}"
                ));
            }
            let expected: &[_] = if records == 8 {
                binding_work.push((count, work["updated"]));
                &[]
            } else {
                // Reopening the same URL adds polls, an open attempt and a wire record.
                &[
                    "open-publication-attempts",
                    "publication-attempt",
                    "records",
                ]
            };
            let exceeded_kinds: Vec<_> = exceeded.iter().map(|(kind, _, _)| *kind).collect();
            if exceeded_kinds != expected {
                failures.push(format!(
                    "{count} rows, {seed}: exceeded (counter, actual, limit) {exceeded:?}, expected only {expected:?}"
                ));
            } else if records != 8 {
                eprintln!("{count} rows: refused excess replay work {exceeded:?}");
            }
        }
        assert!(host.send(Record::Close).result.is_ok());
    }
    fs::remove_dir_all(root).unwrap();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!(
        binding_work,
        [(8, 10), (64, 66)],
        "the awaited one-binding limit is still exceeded by replay"
    );
}
#[test]
#[ignore = "replays accepted replies on a real simulator"]
fn seeded_replay_refuses_changed_reply_request_url_and_work() {
    use exact_session_host::{Completion, Verdict};

    let root = std::env::temp_dir().join(format!("ex-ios-replay-match-{}", std::process::id()));
    let app = stage_notes(&root);
    let mut host = Ios::launch("replay-match", &app, &root).unwrap();
    let prepare = |host: &mut Ios| {
        opened(host, "/notes/1");
        let Some(issued) = pending(host)
            .into_iter()
            .find(|work| work.url.ends_with("/notes"))
        else {
            panic!("the notes request is necessary for a replayed reply");
        };
        let completed = host.send(Record::Reply {
            capability: issued.capability,
            reply: Completion::Response {
                status: 200,
                headers: vec![],
                body: fs::read(app.join("data/notes.json")).unwrap(),
            },
        });
        assert!(matches!(
            completed.result,
            Ok(Answered::Replied(Verdict::Accepted))
        ));
        assert!(
            !pending(host).is_empty(),
            "the final outstanding work must be nonempty"
        );
    };
    prepare(&mut host);
    let mut failures = Vec::new();
    for (seed, why) in [
        ("replay-reply-cancelled", "Cancelled"),
        ("replay-reply-consumed", "Consumed"),
        ("replay-reply-owner-gone", "OwnerGone"),
        ("replay-other-request", "recorded request"),
        ("replay-other-url", "final URL"),
        ("replay-missing-work", "outstanding work"),
    ] {
        let before = host.send(Record::Url);
        let pid = host.pid;
        let work = pending(&mut host);
        host.seed = seed.into();
        let edited = host.send(edit("not-found", "gap", "16"));
        eprintln!("{seed}: {:?}", edited.result);
        let admitted = edited.result.is_ok();
        let reason = edited
            .result
            .as_ref()
            .err()
            .map(|error| error.message.as_str());
        if !matches!(reason, Some(message) if message.contains(why)) {
            failures.push(format!("{seed}: {:?}", edited.result));
        }
        if admitted {
            host.seed.clear();
            host.send(Record::Relaunch).result.unwrap();
            prepare(&mut host);
        } else {
            assert_eq!(host.pid, pid);
            assert_eq!(pending(&mut host), work);
            assert_eq!(
                serde_json::to_value(host.send(Record::Url)).unwrap(),
                serde_json::to_value(before).unwrap()
            );
        }
    }
    host.seed.clear();
    assert!(matches!(
        host.send(edit("not-found", "gap", "16")).result,
        Ok(Answered::StyleSet(_))
    ));
    opened(&mut host, "/nowhere");
    assert!(matches!(
        host.send(Record::Style { test_id: "not-found".into(), property: "row_gap".into() }).result,
        Ok(Answered::Style(Some(value))) if value == "16px"
    ));
    assert!(host.send(Record::Close).result.is_ok());
    fs::remove_dir_all(root).unwrap();
    assert!(
        failures.is_empty(),
        "accepted replay mutations: {failures:?}"
    );
}

fn pending(host: &mut Ios) -> Vec<exact_session_host::Work<exact_session_host::CapabilityInfo>> {
    let Answered::Requests(work) = host.send(Record::Requests).result.unwrap() else {
        panic!("expected requests");
    };
    work
}

pub(super) fn replay_answer(answer: Answered, seed: &str) -> Answered {
    use exact_session_host::Verdict;
    match (seed, answer) {
        ("replay-reply-cancelled", Answered::Replied(_)) => Answered::Replied(Verdict::Cancelled),
        ("replay-reply-consumed", Answered::Replied(_)) => Answered::Replied(Verdict::Consumed),
        ("replay-reply-owner-gone", Answered::Replied(_)) => Answered::Replied(Verdict::OwnerGone),
        ("replay-other-request", Answered::Requests(mut work)) => {
            for row in &mut work {
                row.headers
                    .push(("Replay-Seed".into(), "different-request".into()));
            }
            Answered::Requests(work)
        }
        (_, answer) => answer,
    }
}

pub(super) fn perturb_candidate(host: &mut Ios) -> Result<(), Box<Diagnostic>> {
    use exact_session_host::{Completion, Verdict};
    match host.seed.as_str() {
        "replay-other-url" => {
            let answer = host.exchange(&Record::Open("/changed".into()))?;
            assert!(matches!(answer, Answered::Opened(Ok(_))));
        }
        "replay-missing-work" => {
            let Answered::Requests(work) = host.exchange(&Record::Requests)? else {
                panic!("seed needs outstanding work");
            };
            let capability = work
                .first()
                .expect("seed needs a request")
                .capability
                .clone();
            let answer = host.exchange(&Record::Reply {
                capability,
                reply: Completion::Response {
                    status: 200,
                    headers: vec![],
                    body: br#"{"id":1,"title":"changed"}"#.to_vec(),
                },
            })?;
            assert!(matches!(answer, Answered::Replied(Verdict::Accepted)));
        }
        _ => {}
    }
    Ok(())
}

#[test]
#[ignore = "observes an unsent value in a real UIKit field"]
fn seeded_unrecorded_field_value_refuses_replacement() {
    let root = std::env::temp_dir().join(format!("ex-ios-unsent-field-{}", std::process::id()));
    let app = stage_notes(&root);
    let mut host = Ios::launch("unsent-field", &app, &root).unwrap();
    host.stop().unwrap();
    fs::remove_file(&host.socket).unwrap();
    host.start_with("scene-texts").unwrap();
    opened(&mut host, "/notes/1");

    let read = Record::Texts("title".into());
    let seeded = host.send(read.clone());
    assert!(seeded.result.unwrap_err().message.contains("platform-tree"));
    assert!(host
        .presentation
        .to_string()
        .contains("platform text sentinel"));
    let before = host.at;
    let pid = host.pid;
    let journal = host.journal.clone();
    let refused = host.send(edit("not-found", "gap", "16"));
    assert!(
        matches!(&refused.result, Err(error) if error.message.contains("unrecorded field value")),
        "{refused:?}"
    );
    assert_eq!(host.pid, pid);
    assert_eq!(host.journal, journal);
    assert_eq!(refused.at, before);
    assert!(host.source.is_none());
    let held = host.exchange(&Record::ReplayDrafts).unwrap();
    assert!(
        matches!(&held, Answered::ReplayDrafts(drafts) if drafts.fields.values().any(|value| value == "platform text sentinel")),
        "{held:?}"
    );

    let unmanaged = host
        .exchange(&Record::Type {
            test_id: "title".into(),
            text: "unrecorded input".into(),
        })
        .unwrap();
    assert!(matches!(
        unmanaged,
        Answered::Input {
            verdict: exact_session_host::Verdict::Accepted,
            ..
        }
    ));
    let refused = host.send(edit("not-found", "gap", "16"));
    assert!(
        matches!(&refused.result, Err(error) if error.message.contains("unrecorded field value")),
        "{refused:?}"
    );
    assert_eq!(host.pid, pid);
    assert_eq!(host.journal, journal);
    let held = host.exchange(&Record::ReplayDrafts).unwrap();
    assert!(
        matches!(&held, Answered::ReplayDrafts(drafts) if drafts.fields.values().any(|value| value == "unrecorded input")),
        "{held:?}"
    );

    let typed = host.send(Record::Type {
        test_id: "title".into(),
        text: "journaled draft".into(),
    });
    assert!(matches!(
        typed.result,
        Ok(Answered::Input {
            verdict: exact_session_host::Verdict::Accepted,
            ..
        })
    ));
    host.seed.clear();
    assert!(matches!(
        host.send(edit("not-found", "gap", "16")).result,
        Ok(Answered::StyleSet(_))
    ));
    let held = host.exchange(&Record::ReplayDrafts).unwrap();
    assert!(
        matches!(&held, Answered::ReplayDrafts(drafts) if drafts.fields.values().any(|value| value == "journaled draft")),
        "{held:?}"
    );
    host.send(Record::Close).result.unwrap();
    fs::remove_dir_all(root).unwrap();
}

#[test]
#[ignore = "reads horizontal and vertical geometry from a real UIKit scene"]
fn seeded_horizontal_children_do_not_supply_a_vertical_gap() {
    let root = std::env::temp_dir().join(format!("ex-ios-gap-axis-{}", std::process::id()));
    let app = root.join("app");
    fs::create_dir_all(&app).unwrap();
    fs::write(
        app.join("app.json"),
        r#"{"name":"Gap axes","app":{"id":"gap-axes","name":"Gap axes"}}"#,
    )
    .unwrap();
    fs::write(app.join("app.contract"), "component App\n  view\n    column\n      row testId=\"across\" gap=8\n        text \"First\"\n        text \"Second\"\n      column testId=\"down\" gap=8\n        text \"First\"\n        text \"Second\"\n").unwrap();
    let mut host = Ios::launch("gap-axis", &app, &root.join("host")).unwrap();
    opened(&mut host, "/");
    let mut read = |id: &str| {
        let Answered::Style(value) = host
            .send(Record::Style {
                test_id: id.into(),
                property: "row_gap".into(),
            })
            .result
            .unwrap()
        else {
            panic!("expected the platform's gap observation");
        };
        value
    };
    assert_eq!(read("down").as_deref(), Some("8px"));
    assert_eq!(
        read("across"),
        None,
        "overlapping vertical geometry cannot isolate a vertical gap"
    );
    host.send(Record::Close).result.unwrap();
    fs::remove_dir_all(root).unwrap();
}
