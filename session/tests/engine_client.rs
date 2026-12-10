//! What crosses the transport as the engine's own records: a delivery names the capability
//! it answers, a published revision arrives whole, and a reopen hands an engine client the
//! work still outstanding.
mod support;

use exact_engine_api::{Answered, Engine, Event, Question, Verdict};
use exact_session::api::{Answer, Code, Op, Range, Why};
use exact_session::client::Client;
use support::{app, list, Scratch, Stub};

/// The notes app's engine under the session identity `id`.
fn notes(id: u64) -> Result<exact_core_engine::CoreEngine, String> {
    exact_core_engine::CoreEngine::from_app(&app().join("app.contract"), id)
}

const WHY_APP: &str = r#"
type Item = {
  title: string,
}

source load() -> Item:
  url "https://fixture.example/item"

component App:
  state count = 0
  state reference = "1@1"
  resource item = load() as shape Item else empty()
  action increment:
    count = count + 1
  action rename(value: string):
    reference = value
  view:
    column:
      text item.title testId=reference
      input value=reference input=rename testId="reference" aria-label="Reference"
      text "Mounted" testId="list/1@2"
      button press=increment opacity=0.8 testId="increment":
        text "Increment"
      if count > 0:
        text "Qualified spelling" testId=`session/${reference}`
      if count > 100:
        text "High" testId="high"
"#;

fn why_session(scratch: &Scratch) -> std::path::PathBuf {
    let path = scratch.0.join("app.contract");
    std::fs::write(&path, WHY_APP).unwrap();
    scratch.start_with("session", move || {
        exact_core_engine::CoreEngine::from_app(&path, 7)
    })
}

fn abandon_first_release(client: &mut Client) -> exact_engine_api::CapabilityInfo {
    assert!(matches!(client.call(Op::Url), Ok(Answer::Url(_))));
    let checkpoint = client.checkpoint();
    client.open("/").unwrap();
    let old = client.take_work().remove(0).capability;
    assert_eq!(old.ticket, 1);
    assert!(matches!(
        client.call(Op::Reopen(checkpoint)),
        Ok(Answer::Url(_))
    ));
    client.open("/").unwrap();
    let current = client.take_work().remove(0).capability;
    assert_eq!(current.ticket, old.ticket);
    assert_ne!(current.generation, old.generation);
    old
}

fn mount_release_spelling(
    client: &mut Client,
    release: &exact_engine_api::CapabilityInfo,
) -> String {
    let label = format!("{}@{}", release.ticket, release.generation);
    let Answered::Node(Some(node)) = client
        .sync(Question::Find {
            test_id: "reference".into(),
        })
        .unwrap()
    else {
        panic!("the reference field is mounted")
    };
    assert_eq!(
        client.post(Event::Text {
            node,
            text: label.clone()
        }),
        Verdict::Queued
    );
    assert_eq!(client.run(), Verdict::Accepted);
    label
}

#[test]
fn why_finds_a_mounted_test_id_before_a_generation_reference() {
    let scratch = Scratch::new("why-generation-id");
    let dir = why_session(&scratch);
    let mut client = Client::connect(&dir).unwrap();
    assert!(matches!(client.call(Op::Url), Ok(Answer::Url(_))));
    let before_open = client.checkpoint();
    client.open("/").unwrap();
    let old = client.take_work().remove(0).capability;
    assert_eq!(old.ticket, 1);
    let mounted = |client: &mut Client, subject: &str| {
        let why = client.call(Op::Why(subject.into())).unwrap();
        assert!(
            matches!(&why, Answer::Why(Ok(why)) if matches!(why.as_ref(), Why::Node(node) if node.subject == subject)),
            "{subject}: {why:?}"
        );
    };
    mounted(&mut client, "list/1@2");
    mounted(&mut client, "1@1");
    assert!(matches!(
        client.call(Op::Reopen(before_open)),
        Ok(Answer::Url(_))
    ));
    client.open("/").unwrap();
    let label = mount_release_spelling(&mut client, &old);
    mounted(&mut client, &label);
    let why = client.call(Op::Why(format!("session/{label}"))).unwrap();
    assert!(
        matches!(&why, Answer::Why(Ok(why)) if matches!(why.as_ref(), Why::Request(request) if request.ticket == old.ticket)),
        "{why:?}"
    );
    let foreign = client.call(Op::Why(format!("other/{label}"))).unwrap();
    assert!(
        matches!(&foreign, Answer::Why(Err(message)) if message.contains("ask `why` in that session")),
        "{foreign:?}"
    );
}

#[test]
fn why_spellings_leave_a_posted_press_for_run() {
    let mut failures = vec![];
    for (i, (subject, kind)) in [
        ("1@1", "node"),
        ("increment", "node"),
        ("node", "node"),
        ("count", "state"),
        ("1", "request"),
        ("session/1", "request"),
        ("session/1@1", "request"),
        ("high", "absent"),
        ("increment", "style"),
        ("node", "style"),
    ]
    .into_iter()
    .enumerate()
    {
        let scratch = Scratch::new(&format!("why-queued-{i}"));
        let dir = why_session(&scratch);
        let mut writer = Client::connect(&dir).unwrap();
        let reader = Client::connect(&dir).unwrap();
        let old = abandon_first_release(&mut writer);
        let Answered::Node(Some(node)) = writer
            .sync(Question::Find {
                test_id: "increment".into(),
            })
            .unwrap()
        else {
            panic!("the press target is mounted");
        };
        let numbered = format!("node {node}");
        let abandoned = format!("session/{}@{}", old.ticket, old.generation);
        let subject = match subject {
            "node" => &numbered,
            "session/1@1" => &abandoned,
            subject => subject,
        };
        let check = (|| -> Result<(), String> {
            let op = if kind == "style" {
                Op::StyleTrace {
                    target: subject.into(),
                    property: "opacity".into(),
                }
            } else {
                Op::Why(subject.into())
            };
            let read = || reader.call(op.clone()).map_err(|e| e.message);
            let record = |client: &Client| {
                client
                    .call(Op::Record(Range::Since(None)))
                    .map_err(|e| e.message)
            };
            let before = read()?;
            let (actual, text) = match before {
                Answer::Why(Ok(why)) => {
                    let kind = match why.as_ref() {
                        Why::Node(_) => "node",
                        Why::State(_) => "state",
                        Why::Request(_) => "request",
                        Why::ProvenanceExpired(_) => "provenance_expired",
                        Why::Absent(_) => "absent",
                        Why::Build(_) => "build",
                    };
                    (kind, why.to_string())
                }
                Answer::StyleTrace(Ok(trace)) => ("style", format!("{trace:?}")),
                answer => return Err(format!("expected a {kind} answer, got {answer:?}")),
            };
            assert_eq!(actual, kind, "{subject}: {text}");
            let Answer::Record(turns) = record(&writer)? else {
                panic!("expected the turn record")
            };
            let checkpoint = writer.checkpoint();
            assert_eq!(writer.post(Event::Press { node }), Verdict::Queued);
            assert_eq!(writer.checkpoint(), checkpoint);
            let after = read()?;
            let still = match after {
                Answer::Why(Ok(why)) => why.to_string(),
                Answer::StyleTrace(Ok(trace)) => format!("{trace:?}"),
                answer => return Err(format!("read after Post answered {answer:?}")),
            };
            let Answer::Record(unchanged) = record(&writer)? else {
                panic!("expected the turn record")
            };
            if reader.checkpoint() != checkpoint
                || writer.checkpoint() != checkpoint
                || unchanged != turns
                || still != text
            {
                return Err("read changed the answer, checkpoint or turns".into());
            }
            assert_eq!(writer.run(), Verdict::Accepted);
            let Answer::Record(after) = record(&writer)? else {
                panic!("expected the turn record")
            };
            assert_eq!(after.len(), turns.len() + 1);
            assert_eq!(after.last().unwrap().writes[0].new, "1");
            assert_ne!(writer.checkpoint(), checkpoint);
            assert_eq!(writer.run(), Verdict::Idle);
            Ok(())
        })();
        if let Err(reason) = check {
            failures.push(format!("{kind} {subject}: {reason}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn why_reaches_an_abandoned_request_without_a_source_map() {
    use exact_core_engine::{CoreEngine, HostInputs};
    use exact_engine_api::{Metrics, DEFAULT_VIEWPORT};

    struct Fixed;
    impl exact_scene::text::StyledPlatform for Fixed {
        fn measure(&self, request: &exact_scene::text::Measurement<'_>) -> Metrics {
            let size = request.runs.first().map_or(16., |r| r.style.font_size);
            Metrics {
                width: 40.,
                height: size,
                baseline: size,
            }
        }
    }

    let scratch = Scratch::new("why-without-source-map");
    let plan = contract::compile(WHY_APP).unwrap().encode();
    let dir = scratch.start_with("session", move || {
        let decoded = exact_plan::Plan::decode(&plan).map_err(|e| format!("{e:?}"))?;
        CoreEngine::new_origin(
            decoded,
            7,
            HostInputs {
                viewport: DEFAULT_VIEWPORT,
                platform: Box::new(Fixed),
                column: exact_core_plan::StyleColumn::Web,
            },
            false,
        )
    });
    let mut client = Client::connect(&dir).unwrap();
    let old = abandon_first_release(&mut client);
    let label = mount_release_spelling(&mut client, &old);
    assert!(matches!(
        client.sync(Question::Find {
            test_id: label.clone()
        }),
        Ok(Answered::Node(Some(_)))
    ));
    let answer = client.call(Op::Why(label)).unwrap();
    assert!(
        matches!(&answer, Answer::Why(Ok(why)) if matches!(why.as_ref(), Why::Request(request) if request.ticket == 1)),
        "{answer:?}"
    );
}

#[test]
fn why_node_names_a_reachable_abandoned_request_reference() {
    let scratch = Scratch::new("why-abandoned-reference");
    let dir = why_session(&scratch);
    let mut client = Client::connect(&dir).unwrap();
    let read = |client: &Client, subject: &str| {
        let answer = client.call(Op::Why(subject.into())).unwrap();
        let Answer::Why(Ok(why)) = answer else {
            panic!("{subject}: {answer:?}");
        };
        why
    };
    client.open("/").unwrap();
    let before = read(&client, "1@1");
    assert!(matches!(before.as_ref(), Why::Node(_)));
    assert!(!before.to_string().contains("abandoned request"));

    let restored = Scratch::new("why-abandoned-reference-restore");
    let mut client = Client::connect(&why_session(&restored)).unwrap();
    let old = abandon_first_release(&mut client);
    let label = mount_release_spelling(&mut client, &old);
    let check = |client: &Client, subject: &str, reference: &str| {
        let why = read(client, subject);
        assert!(matches!(why.as_ref(), Why::Node(_)));
        let line = format!("  an abandoned request has this spelling. Ask `why {reference}`");
        assert_eq!(why.to_string().lines().last(), Some(line.as_str()));
        let archive = read(client, reference);
        assert!(matches!(archive.as_ref(), Why::Request(r) if r.ticket == 1));
        assert!(archive
            .to_string()
            .contains(&format!("abandoned generation {}", old.generation)));
    };
    check(&client, &label, &format!("session/{label}"));
    let Answered::Node(Some(node)) = client
        .sync(Question::Find {
            test_id: "increment".into(),
        })
        .unwrap()
    else {
        panic!("the press target is mounted");
    };
    assert_eq!(client.post(Event::Press { node }), Verdict::Queued);
    assert_eq!(client.run(), Verdict::Accepted);
    let escaped = format!("session/0{label}");
    check(&client, &label, &escaped);
    check(&client, &format!("session/{label}"), &escaped);
}

#[test]
fn a_standalone_start_refuses_an_answer_held_across_a_restore() {
    let scratch = Scratch::new("standalone-restore");
    let mut client = scratch.session();
    assert!(matches!(client.call(Op::Url), Ok(Answer::Url(_))));
    let empty = client.checkpoint();
    client.open("/").unwrap();
    let old = client.take_work().remove(0).capability;
    assert!(matches!(client.call(Op::Reopen(empty)), Ok(Answer::Url(_))));
    client.open("/").unwrap();
    let current = client.take_work().remove(0).capability;
    assert_eq!(old.ticket, current.ticket);
    assert_eq!(client.deliver(&old, list()), Verdict::StaleGeneration);
    assert_eq!(client.deliver(&current, list()), Verdict::Accepted);
}

#[test]
fn a_named_engine_host_reopen_accepts_the_records_in_its_prefix() {
    use exact_session_host::{Answer as HostAnswer, Answered, Record};
    use exact_session_host_engine::Interim;

    let scratch = Scratch::new("named-reply");
    let app = app();
    let dir = scratch.0.join("session");
    let hosts = exact_session::Hosts::default().carrier(
        "engine",
        std::sync::Arc::new(|app, dir| Ok(Box::new(Interim::launch(app, dir)?))),
    );
    let make = exact_session::core_engine_for(&app, &dir);
    exact_session::start_for(Some(&app), &dir, make, hosts).unwrap();
    let client = Client::connect(&dir).unwrap();
    let hosted = |record| {
        let op = Op::Host {
            host: "engine".into(),
            record: serde_json::to_value(record).unwrap(),
        };
        let Answer::Host(answer) = client.call(op).unwrap() else {
            panic!("host response")
        };
        serde_json::from_value::<HostAnswer>(answer)
            .unwrap()
            .result
            .unwrap()
    };
    assert!(matches!(
        hosted(Record::Open("/".into())),
        Answered::Opened(Ok(_))
    ));
    let Answered::Requests(mut work) = hosted(Record::Requests) else {
        panic!("host requests")
    };
    let work = work.remove(0);
    let checkpoint = client.checkpoint();
    assert!(matches!(
        hosted(Record::Reply {
            capability: work.capability.clone(),
            reply: list()
        }),
        Answered::Replied(Verdict::Accepted)
    ));
    assert!(matches!(
        client.call(Op::ReopenHost {
            host: "engine".into(),
            checkpoint
        }),
        Ok(Answer::Url(_))
    ));
    assert!(
        matches!(hosted(Record::Requests), Answered::Requests(current) if current == [work.clone()])
    );
    assert!(matches!(
        hosted(Record::Reply {
            capability: work.capability,
            reply: list()
        }),
        Answered::Replied(Verdict::Accepted)
    ));
    exact_session::close(&dir).unwrap();
}

#[test]
fn a_capability_delivered_through_another_session_is_refused() {
    let scratch = Scratch::new("identity");
    let a = Client::connect(&scratch.start_with("a", || notes(3)));
    let b = Client::connect(&scratch.start_with("b", || notes(5)));
    let (mut a, mut b) = (a.unwrap(), b.unwrap());
    assert_eq!((a.open("/"), b.open("/")), (Ok("/".into()), Ok("/".into())));
    let (of_a, of_b) = (
        a.take_work()[0].capability.clone(),
        b.take_work()[0].capability.clone(),
    );
    assert_eq!(of_a.ticket, of_b.ticket);
    assert_eq!(b.deliver(&of_a, list()), Verdict::WrongSession);
    assert_eq!(b.deliver(&of_b, list()), Verdict::Accepted);
}

#[test]
fn a_published_revision_reaches_an_engine_client_whole() {
    let scratch = Scratch::new("revision");
    let dir = scratch.start_with("s", || Stub::new(Some(support::revision())));
    let mut client = Client::connect(&dir).unwrap();
    let taken = client
        .take_revision()
        .expect("taken")
        .expect("one was published");
    assert_eq!(taken, support::revision());
    assert!(client.take_revision().expect("taken").is_none());
}

#[test]
fn after_a_reopen_an_engine_client_takes_the_work_still_outstanding() {
    let scratch = Scratch::new("retake");
    let mut client = scratch.session();
    client.open("/").unwrap();
    let released = client.take_work();
    let checkpoint = client.checkpoint();
    assert_eq!(
        client.deliver(&released[0].capability, list()),
        Verdict::Accepted
    );
    assert!(client.take_work().is_empty());
    let reopened = client.call(Op::Reopen(checkpoint));
    assert!(matches!(reopened, Ok(Answer::Url(_))), "{reopened:?}");
    assert_eq!(client.take_work(), released);
}

/// The app now asks another URL for the same list: the replay's turn records are the
/// journal's, and the work its first turn releases is not.
#[test]
fn a_reopen_whose_replay_releases_other_work_is_refused() {
    let scratch = Scratch::new("rework");
    let copy = scratch.0.join("app");
    support::copy_app(&copy);
    let served = copy.clone();
    let dir = scratch.start_with("s", move || exact_session::core_engine(&served));
    let mut client = Client::connect(&dir).unwrap();
    client.open("/").unwrap();
    let checkpoint = client.checkpoint();
    let contract = copy.join("app.contract");
    let text = std::fs::read_to_string(&contract).unwrap();
    let (was, now) = ("/notes\"", "/notes?all=1\"");
    assert_eq!(text.matches(was).count(), 1);
    std::fs::write(&contract, text.replace(was, now)).unwrap();
    let reopened = client.call(Op::Reopen(checkpoint.clone()));
    let (code, message) = reopened
        .map(drop)
        .map_err(|r| (r.code, r.message))
        .unwrap_err();
    assert_eq!(code, Code::NotReproduced);
    assert!(message.starts_with("request 1 replays as"), "{message}");
    assert_eq!(client.checkpoint(), checkpoint, "the engine was kept");
}

#[test]
fn resize_and_acknowledgement_round_trip_through_the_engine_client() {
    use exact_engine_api::{Acknowledgement, Viewport};
    let scratch = Scratch::new("hostseam");
    let mut client = scratch.session();
    client.open("/").unwrap();
    let r = client.take_revision().unwrap().unwrap();
    let ack = Acknowledgement::new(r.header.session, r.header.revision, r.header.generation);
    assert_eq!(
        client.resize(Viewport {
            width: 320.,
            height: 568.,
            font: 17.
        }),
        Verdict::Accepted
    );
    assert!(client.take_revision().unwrap().is_none());
    assert_eq!(client.acknowledge(ack), Verdict::Accepted);
    let resized = client.take_revision().unwrap().unwrap();
    assert_eq!(resized.header.base, r.header.revision);
    let mut snapshot = exact_scene::Snapshot::default();
    snapshot.apply(&r).unwrap();
    snapshot.apply(&resized).unwrap();
    let tables = snapshot.tables();
    assert!(tables
        .roots
        .iter()
        .all(|n| snapshot.item(*n).unwrap().node.width == 320.));
    assert_eq!(client.acknowledge(ack), Verdict::Accepted);
    assert!(client.take_revision().unwrap().is_none());
    assert_eq!(
        client.resize(Viewport {
            width: 0.,
            height: 568.,
            font: 17.
        }),
        Verdict::AppRefused
    );
    assert!(client.refusals().is_empty());
}

#[test]
fn a_shown_input_replays_with_its_resize_and_presentation_context() {
    use exact_engine_api::{Acknowledgement, Answered, Event, Question, Viewport};
    let scratch = Scratch::new("shown-replay");
    let mut client = scratch.session();
    client.open("/").unwrap();
    let work = client.take_work();
    assert_eq!(
        client.deliver(&work[0].capability, list()),
        Verdict::Accepted
    );
    assert_eq!(
        client.resize(Viewport {
            width: 320.,
            height: 568.,
            font: 17.
        }),
        Verdict::Accepted
    );
    let r = client.take_revision().unwrap().unwrap();
    let Answered::Node(Some(node)) = client
        .sync(Question::Find {
            test_id: "row-1".into(),
        })
        .unwrap()
    else {
        panic!()
    };
    let generation = r.nodes.iter().find(|n| n.node == node).unwrap().generation;
    let shown = Event::Shown {
        revision: r.header.revision,
        generation,
        input: Box::new(Event::Press { node }),
    };
    assert_eq!(
        client.acknowledge(Acknowledgement::new(
            r.header.session,
            r.header.revision,
            r.header.generation
        )),
        Verdict::Accepted
    );
    client.post(shown);
    assert_eq!(client.run(), Verdict::Accepted);
    let checkpoint = client.checkpoint();
    assert!(matches!(
        client.call(Op::Reopen(checkpoint)),
        Ok(Answer::Url(_))
    ));
    let r = client.take_revision().unwrap().unwrap();
    assert_eq!(r.header.whole, 0);
    assert_eq!(r.header.base, 1);
    assert_eq!(
        r.nodes
            .iter()
            .find(|n| n.node == r.children[0])
            .unwrap()
            .width,
        320.
    );
}

#[test]
fn checkpoint_stops_before_later_resize_and_take() {
    use exact_engine_api::{Acknowledgement, Viewport};
    let scratch = Scratch::new("presentation-cursor");
    let mut client = scratch.session();
    client.open("/").unwrap();
    let checkpoint = client.checkpoint();
    client.resize(Viewport {
        width: 320.,
        height: 568.,
        font: 21.,
    });
    let resized = client.checkpoint();
    assert_ne!(resized, checkpoint);
    client.take_revision().unwrap().unwrap();
    assert_ne!(client.checkpoint(), resized);
    assert!(matches!(
        client.call(Op::Reopen(checkpoint.clone())),
        Ok(Answer::Url(_))
    ));
    assert_eq!(client.checkpoint(), checkpoint);
    let r = client
        .take_revision()
        .unwrap()
        .expect("nothing was in flight at capture");
    assert!(r.nodes.iter().any(|n| n.width == 390.));
    assert_eq!(
        client.acknowledge(Acknowledgement::new(
            r.header.session,
            r.header.revision,
            r.header.generation
        )),
        Verdict::Accepted
    );
}

#[test]
fn checkpoint_after_resize_excludes_a_later_take() {
    use exact_engine_api::Viewport;
    let scratch = Scratch::new("resize-cursor");
    let mut client = scratch.session();
    client.open("/").unwrap();
    client.resize(Viewport {
        width: 320.,
        height: 568.,
        font: 21.,
    });
    let checkpoint = client.checkpoint();
    client.take_revision().unwrap().unwrap();
    assert!(matches!(
        client.call(Op::Reopen(checkpoint)),
        Ok(Answer::Url(_))
    ));
    let r = client
        .take_revision()
        .unwrap()
        .expect("take occurred after capture");
    assert!(r.nodes.iter().any(|n| n.width == 320.));
}

#[test]
fn refusal_recovery_replays_at_its_presentation_cursor() {
    use exact_engine_api::Acknowledgement;
    let scratch = Scratch::new("refusal-replay");
    let mut client = scratch.session();
    client.open("/").unwrap();
    let first = client.take_revision().unwrap().unwrap();
    let ack = Acknowledgement::new(
        first.header.session,
        first.header.revision,
        first.header.generation,
    );
    let before = client.checkpoint();
    assert_eq!(client.refuse(ack), Verdict::Accepted);
    let recovered = client.take_revision().unwrap().unwrap();
    assert_eq!(recovered.header.whole, 1);
    assert!(recovered.header.revision > first.header.revision);
    let after = client.checkpoint();
    assert!(matches!(client.call(Op::Reopen(after)), Ok(Answer::Url(_))));
    assert_eq!(client.refuse(ack), Verdict::OutOfOrder);
    assert!(matches!(
        client.call(Op::Reopen(before)),
        Ok(Answer::Url(_))
    ));
    assert_eq!(client.refuse(ack), Verdict::Accepted);
    assert_eq!(client.take_revision().unwrap().unwrap(), recovered);
}

/// The checkpoint precedes the press, so repeating the press releases different work.
#[test]
fn an_answer_cannot_cross_the_restore_that_abandoned_its_release() {
    let scratch = Scratch::new("abandoned-release");
    let app = scratch.0.join("app");
    std::fs::create_dir(&app).unwrap();
    std::fs::write(
        app.join("app.contract"),
        r#"
type Item = {
  title: string,
}

source load(id: string) -> Item:
  url "https://fixture.example/{id}"

component Results:
  state key = ""
  state moved = 0
  resource item = load(key) when key != "" as shape Item else empty()
  action release:
    key = "item"
  action move:
    moved = moved + 1
  view:
    column:
      button press=release testId="release":
        text "Release"
      button press=move testId="move":
        text "Move"
      text "restore"
      text item.title testId="item"
      text `${moved}`
"#,
    )
    .unwrap();
    let dir = scratch.0.join("session");
    let make = exact_session::core_engine_for(&app, &dir);
    exact_session::start_for(Some(&app), &dir, make, Default::default()).unwrap();
    let mut client = Client::connect(&dir).unwrap();
    let press = |client: &mut Client, test_id: &str| {
        use exact_engine_api::{Answered, Event, Question};
        let Ok(Answered::Node(Some(node))) = client.sync(Question::Find {
            test_id: test_id.into(),
        }) else {
            panic!("missing button {test_id}");
        };
        assert!(matches!(
            client.call(Op::Input(Event::Press { node })),
            Ok(Answer::Verdict(Verdict::Accepted))
        ));
    };
    let reply = |title| exact_engine_api::Reply::Response {
        status: 200,
        headers: vec![],
        body: serde_json::to_vec(&serde_json::json!({"title": title})).unwrap(),
    };
    client.open("/").unwrap();
    let start = client.checkpoint();
    press(&mut client, "release");
    let old = client.take_work().remove(0).capability;
    press(&mut client, "move");
    assert!(matches!(
        client.call(Op::Reopen(start.clone())),
        Ok(Answer::Url(_))
    ));
    press(&mut client, "move");
    let second_restore = client.checkpoint();
    assert_ne!(start, second_restore);
    press(&mut client, "release");
    let new = client.take_work().remove(0).capability;
    assert_eq!(old.ticket, new.ticket);
    let checkpoint = client.checkpoint();
    let outstanding = client.outstanding();
    let before = client.call(Op::Screen).unwrap();
    assert!(format!("{before:?}").contains("restore"));
    let turns = client.turns(0);
    let first = client.deliver(&old, reply("Earlier reply"));
    let second = client.deliver(&old, reply("Earlier reply"));
    let after = client.call(Op::Screen).unwrap();
    let stayed = client.checkpoint() == checkpoint;
    let same_turns = client.turns(0) == turns;
    let same_work = client.outstanding() == outstanding;
    let effects = client.take_work();
    let cancelled = client.take_cancelled();
    assert!(matches!(
        client.call(Op::Reopen(checkpoint)),
        Ok(Answer::Url(_))
    ));
    assert_eq!(
        client.take_work(),
        outstanding,
        "the restore retains the release"
    );
    let current = client.deliver(&new, reply("Current reply"));
    let duplicate = client.deliver(&new, reply("Current reply"));
    eprintln!("old {first:?}, old again {second:?}, new {current:?}, new again {duplicate:?}");
    assert_eq!(
        (first, second),
        (Verdict::StaleGeneration, Verdict::StaleGeneration)
    );
    assert_eq!(format!("{before:?}"), format!("{after:?}"));
    assert!(stayed && same_turns && same_work && effects.is_empty() && cancelled.is_empty());
    assert_eq!((current, duplicate), (Verdict::Accepted, Verdict::Consumed));
    assert!(format!("{:?}", client.call(Op::Screen).unwrap()).contains("Current reply"));

    let spent = client.checkpoint();
    assert!(matches!(
        client.call(Op::Reopen(spent.clone())),
        Ok(Answer::Url(_))
    ));
    assert_eq!(client.deliver(&new, reply("Duplicate")), Verdict::Consumed);

    let before_refusal = client.checkpoint();
    let source = app.join("app.contract");
    let original = std::fs::read(&source).unwrap();
    std::fs::write(&source, "invalid source").unwrap();
    let refused = client.call(Op::Reopen(second_restore.clone())).unwrap_err();
    std::fs::write(&source, original).unwrap();
    assert_eq!(refused.code, Code::NotReproduced);
    assert_eq!(client.checkpoint(), before_refusal);
    let subject = format!("{}@{}", new.ticket, new.generation);
    assert!(matches!(
        client.call(Op::Why(subject)),
        Ok(Answer::Why(Err(_)))
    ));
    assert_eq!(client.deliver(&new, reply("Duplicate")), Verdict::Consumed);

    assert!(matches!(
        client.call(Op::Reopen(second_restore.clone())),
        Ok(Answer::Url(_))
    ));
    assert_eq!(
        client.deliver(&new, reply("Abandoned")),
        Verdict::StaleGeneration
    );
    press(&mut client, "release");
    let newest = client.take_work().remove(0).capability;
    assert_eq!(newest.ticket, old.ticket);
    for (held, at) in [(&old, start), (&new, second_restore.clone())] {
        assert_eq!(
            client.deliver(held, reply("Abandoned")),
            Verdict::StaleGeneration
        );
        let subject = format!("{}@{}", held.ticket, held.generation);
        let Ok(Answer::Why(Ok(why))) = client.call(Op::Why(subject)) else {
            panic!("missing the abandoned release's explanation");
        };
        let text = why.to_string();
        assert!(
            text.contains(&format!(
                "restore to {at} abandoned generation {}",
                held.generation
            )),
            "{text}"
        );
    }
    let Ok(Answer::Why(Ok(why))) = client.call(Op::Why(old.ticket.to_string())) else {
        panic!("missing the latest abandoned release's explanation");
    };
    assert!(why.to_string().contains(&second_restore));
    assert_eq!(client.deliver(&newest, reply("Newest")), Verdict::Accepted);
}

#[test]
fn source_and_design_edit_replay_keep_the_capability_of_a_retained_release() {
    use exact_engine_api::Question;

    let scratch = Scratch::new("release-edit");
    let app = scratch.0.join("app");
    support::copy_app(&app);
    let dir = scratch.0.join("session");
    let make = exact_session::core_engine_for(&app, &dir);
    exact_session::start_for(Some(&app), &dir, make, Default::default()).unwrap();
    let mut client = Client::connect(&dir).unwrap();
    assert!(matches!(client.call(Op::Url), Ok(Answer::Url(_))));
    let empty = client.checkpoint();
    client.open("/").unwrap();
    assert_eq!(client.take_work().len(), 1);
    assert!(matches!(client.call(Op::Reopen(empty)), Ok(Answer::Url(_))));
    client.open("/").unwrap();
    let opened = client.checkpoint();
    let work = client.take_work();
    let edit = client.call(Op::SetStyle {
        test_id: "not-found".into(),
        property: "gap".into(),
        value: "9".into(),
    });
    assert!(matches!(edit, Ok(Answer::StyleSet(Ok(_)))), "{edit:?}");
    assert_eq!(client.outstanding(), work);
    let token = client.sync(Question::SetToken {
        name: "note.ink".into(),
        value: "#b91c1c".into(),
    });
    assert!(token.is_ok(), "{token:?}");
    let edited = client.checkpoint();
    assert_ne!(opened, edited);
    assert!(matches!(
        client.call(Op::Reopen(edited)),
        Ok(Answer::Url(_))
    ));
    assert_eq!(client.outstanding(), work);
    assert!(matches!(
        client.call(Op::Reopen(opened)),
        Ok(Answer::Url(_))
    ));
    assert_eq!(client.take_work(), work);
    assert_eq!(
        client.deliver(&work[0].capability, list()),
        Verdict::Accepted
    );
}

#[test]
fn seeded_hosted_writes_refuse_a_moved_declaration_before_sending() {
    use exact_session_host::{
        About, Answer as HostAnswer, Answered, Host, Record, Revisions, StagedStyle, StyleAccepted,
    };
    use exact_session_host_engine::Interim;
    use std::{
        fs,
        sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        },
    };

    struct DigestHost {
        host: Interim,
        about: About,
        original: String,
        sent: Arc<AtomicUsize>,
    }
    impl Host for DigestHost {
        fn about(&self) -> &About {
            &self.about
        }
        fn send(&mut self, record: Record) -> HostAnswer {
            self.host.send(record)
        }
    }
    impl StagedStyle for DigestHost {
        fn staged_style(
            &mut self,
            record: Record,
            source_digest: &str,
            commit: Box<dyn FnOnce() -> Result<(), String> + '_>,
        ) -> Result<StyleAccepted, (Revisions, Box<exact_session_host::Diagnostic>)> {
            self.sent.fetch_add(1, Ordering::Relaxed);
            assert_eq!(
                source_digest, self.original,
                "the imported file is the launch preimage byte for byte"
            );
            let answer = self.host.send(record);
            let applied = match answer.result {
                Ok(Answered::StyleSet(applied)) => applied,
                Err(error) => return Err((answer.at, error)),
                other => panic!("{other:?}"),
            };
            commit().unwrap();
            Ok(StyleAccepted {
                at: answer.at,
                applied,
                url: "/".into(),
                work: vec![],
            })
        }
    }

    let original = "component Badge\n  view\n    text \"A\" testId=\"x\" opacity=1\n";
    let moved = "use Badge from \"./badge.contract\"\ncomponent App\n  view\n    Badge()\n";
    let mut failures = vec![];
    for name in ["engine", "staged"] {
        let scratch = Scratch::new(&format!("writer-moved-{name}"));
        let app = scratch.0.join("app");
        fs::create_dir(&app).unwrap();
        let path = app.join("app.contract");
        fs::write(&path, original).unwrap();
        let dir = scratch.0.join("session");
        let sent = Arc::new(AtomicUsize::new(0));
        let counted = sent.clone();
        let hosts = exact_session::Hosts::default()
            .carrier(
                "engine",
                Arc::new(|app, dir| Ok(Box::new(Interim::launch(app, dir)?))),
            )
            .carrier_with_staged_style(
                "staged",
                Arc::new(move |app, dir| {
                    let host = Interim::launch(app, dir)?;
                    let about = About {
                        host: "staged".into(),
                        ..host.about().clone()
                    };
                    let original = exact_session_host::revision_of(&[], original.as_bytes());
                    Ok(Box::new(DigestHost {
                        host,
                        about,
                        original,
                        sent: counted.clone(),
                    }))
                }),
            );
        let make = exact_session::core_engine_for(&app, &dir);
        exact_session::start_for(Some(&app), &dir, make, hosts).unwrap();
        let client = Client::connect(&dir).unwrap();
        let hosted = |record| {
            client
                .call(Op::Host {
                    host: name.into(),
                    record: serde_json::to_value(record).unwrap(),
                })
                .unwrap()
        };
        let Answer::Host(opened) = hosted(Record::Open("/".into())) else {
            panic!("open host");
        };
        let opened: HostAnswer = serde_json::from_value(opened).unwrap();
        assert!(
            matches!(opened.result, Ok(Answered::Opened(Ok(_)))),
            "{opened:?}"
        );
        let before = client.checkpoint();
        fs::write(app.join("badge.contract"), original).unwrap();
        fs::write(&path, moved).unwrap();
        let rejected = hosted(Record::SetStyle {
            test_id: "x".into(),
            property: "opacity".into(),
            value: "0.5".into(),
        });
        if !(matches!(&rejected, Answer::Host(answer)
                if serde_json::from_value::<HostAnswer>(answer.clone()).unwrap().result
                    .is_err_and(|error| error.message.contains("stale") && error.message.contains("badge.contract")))
            && client.checkpoint() == before
            && fs::read_to_string(&path).unwrap() == moved
            && fs::read_to_string(app.join("badge.contract")).unwrap() == original
            && sent.load(Ordering::Relaxed) == 0)
        {
            failures.push(format!("{name}: {rejected:?}"));
        }
        hosted(Record::Close);
        client.call(Op::Close).unwrap();
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn seeded_token_edits_write_the_manifest_selected_design() {
    use std::fs;
    let scratch = Scratch::new("writer-named-design");
    let app = scratch.0.join("app");
    fs::create_dir(&app).unwrap();
    let original =
        "forma selected\ndials\n  tone: color = #111111\ntheme\n  ink = tone  scheme=fixed\n";
    let inactive = original.replace("#111111", "#333333");
    let design = app.join("active.forma");
    let decoy = app.join("app.forma");
    fs::write(
        app.join("app.json"),
        r#"{"forma":"active.forma","app":{"id":"com.example.named-design","name":"Named Design"}}"#,
    )
    .unwrap();
    fs::write(
        app.join("app.contract"),
        "component App\n  view\n    text \"Label\" testId=\"x\" color=\"ink\"\n",
    )
    .unwrap();
    fs::write(&design, original).unwrap();
    fs::write(&decoy, &inactive).unwrap();
    let dir = scratch.0.join("session");
    let make = exact_session::core_engine_for(&app, &dir);
    exact_session::start_for(Some(&app), &dir, make, Default::default()).unwrap();
    let mut client = Client::connect(&dir).unwrap();
    client.open("/").unwrap();
    let opened = client.checkpoint();
    let applied = client.sync(Question::SetToken {
        name: "dial:tone".into(),
        value: "#222222".into(),
    });
    let edited = client.checkpoint();
    let read = || {
        (
            fs::read_to_string(&design).unwrap(),
            fs::read_to_string(&decoy).unwrap(),
        )
    };
    let observed = read();
    assert!(matches!(
        client.call(Op::Reopen(edited)),
        Ok(Answer::Url(_))
    ));
    let replayed = read();
    assert!(matches!(
        client.call(Op::Reopen(opened)),
        Ok(Answer::Url(_))
    ));
    let reopened = read();
    client.call(Op::Close).unwrap();
    let after = original.replace("#111111", "#222222");
    assert!(applied.is_ok(), "{applied:?}");
    assert_eq!(observed, (after.clone(), inactive.clone()));
    assert_eq!(reopened, (original.into(), inactive.clone()));
    assert_eq!(replayed, (after, inactive));
}

fn selection_app(name: &str, source: &str) -> (Scratch, Client) {
    let scratch = Scratch::new(name);
    let path = scratch.0.join("app.contract");
    std::fs::write(path, source).unwrap();
    let dir = scratch.0.join("session");
    let hosts = exact_session::Hosts::default();
    let unused = std::sync::Arc::new(|_: &std::path::Path| unreachable!("the app has no calls"));
    assert!(matches!(
        exact_session::start_app(&dir, &scratch.0, hosts, unused),
        Ok(exact_session::Started::New(_))
    ));
    let client = Client::connect(&dir).unwrap();
    (scratch, client)
}

fn select(
    client: &Client,
    query: exact_session::api::selection::Query,
) -> exact_session::api::selection::Selected {
    use exact_session::api::selection::Selection;
    let answer = client.call(Op::Selection { host: None, query });
    let Ok(Answer::Selection(Ok(Selection::Mounted(found)))) = answer else {
        panic!("{answer:?}");
    };
    found
}

#[test]
fn a_selected_engine_read_refuses_a_reused_node_number() {
    use exact_session::api::selection::{PresentedNode, Query, Target};
    let (app, mut client) = selection_app(
        "selected-race",
        "component App\n  view\n    column\n      text \"A\" testId=\"a\"\n      text \"B\" testId=\"b\"\n",
    );
    client.open("/").unwrap();
    let found = select(&client, Query::Select(Target::TestId("a".into())));
    let expected = PresentedNode {
        node: found.node.node.unwrap(),
        site: found.node.site,
        keys: found.node.keys.unwrap(),
        presented: found.presented_revision,
        source_revision: found.source_revision,
    };
    let read = |property: Option<&str>| Op::Selected {
        expected: expected.clone(),
        property: property.map(str::to_owned),
    };
    assert!(matches!(
        client.call(read(None)),
        Ok(Answer::Selected(Ok(_)))
    ));
    assert!(matches!(
        client.call(read(Some("text_color"))),
        Ok(Answer::Selected(Ok(_)))
    ));
    std::fs::write(
        app.0.join("app.contract"),
        "component App\n  view\n    column\n      text \"B\" testId=\"b\"\n",
    )
    .unwrap();
    assert!(matches!(
        client.call(Op::Reopen(client.checkpoint())),
        Ok(Answer::Url(_))
    ));
    let current = select(&client, Query::Select(Target::TestId("b".into())));
    assert!(
        expected.matches(&current.node),
        "the new declaration reuses the mounted node, site and keys"
    );
    let seeded = client
        .call(Op::Sync(Question::Site {
            node: expected.node,
        }))
        .unwrap();
    assert!(
        matches!(seeded, Answer::Answered(Answered::Site(site)) if site.source.start == current.place.start)
    );
    for property in [None, Some("text_color")] {
        let result = client.call(read(property));
        assert!(
            matches!(result, Ok(Answer::Selected(Err(error))) if error.contains("presentation changed"))
        );
    }
}

#[test]
fn replay_preserves_the_presented_revision_of_a_selection() {
    use exact_engine_api::Acknowledgement;
    use exact_session::api::selection::{Query, Target};
    let (_app, mut client) = selection_app(
        "selected-replay",
        "component App\n  view\n    text \"A\" testId=\"a\"\n",
    );
    client.open("/").unwrap();
    let revision = client.take_revision().unwrap().unwrap();
    let header = revision.header;
    let ack = Acknowledgement::new(header.session, header.revision, header.generation);
    assert_eq!(client.acknowledge(ack), Verdict::Accepted);
    let selected = select(&client, Query::Select(Target::TestId("a".into())));
    assert!(selected.presented_revision > 0);
    assert_eq!(selected.presented_revision, header.revision);
    let checkpoint = client.checkpoint();
    assert!(matches!(
        client.call(Op::Reopen(checkpoint)),
        Ok(Answer::Url(_))
    ));
    let replayed = select(&client, Query::Current);
    assert_eq!(replayed, selected);
}
