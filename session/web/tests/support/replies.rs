use super::super::Web;
use exact_session::api::{Answer, Op};
use exact_session::client::Client;
use exact_session_host::{Answered, Completion, Record, Verdict, Work};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

struct Session(PathBuf);

impl Drop for Session {
    fn drop(&mut self) {
        let _ = exact_session::close(&self.0);
    }
}

fn send(
    client: &Client,
    host: &str,
    record: Record,
) -> Result<Answered, Box<exact_diag::Diagnostic>> {
    let answer = client
        .call(Op::Host {
            host: host.into(),
            record: serde_json::to_value(record).unwrap(),
        })
        .unwrap();
    let Answer::Host(answer) = answer else {
        panic!("expected a hosted answer: {answer:?}");
    };
    serde_json::from_value::<exact_session_host::Answer>(answer)
        .unwrap()
        .result
}

fn requests(client: &Client, host: &str) -> Vec<Work<exact_session_host::CapabilityInfo>> {
    let Answered::Requests(work) = send(client, host, Record::Requests).unwrap() else {
        panic!("expected HTTP work");
    };
    work
}

fn frames(client: &Client, host: &str) -> [Value; 4] {
    let send = |record| send(client, host, record);
    let requests = || requests(client, host);
    let frame = |answer| {
        let mut frame = json!({"answer": answer});
        for field in ["pending", "failed", "error", "message", "value"] {
            let id = format!("saved0-{field}");
            let Answered::Texts(text) = send(Record::Texts(id)).unwrap() else {
                panic!("expected text for {field}");
            };
            frame[field] = json!(text.join(""));
        }
        frame["requests"] = json!(requests()
            .into_iter()
            .map(|work| Work {
                capability: (),
                target: work.target,
                method: work.method,
                url: work.url,
                headers: work.headers,
                body: work.body,
                forced: work.forced,
                cacheable: work.cacheable,
            })
            .collect::<Vec<_>>());
        frame
    };

    assert!(matches!(
        send(Record::Open("/".into())),
        Ok(Answered::Opened(Ok(_)))
    ));
    let [load] = requests().try_into().unwrap();
    assert_eq!(load.method, "GET");
    assert!(matches!(
        send(Record::Reply {
            capability: load.capability,
            reply: Completion::Response {
                status: 200,
                headers: vec![],
                body: b"[]".to_vec()
            },
        }),
        Ok(Answered::Replied(Verdict::Accepted))
    ));
    for id in ["assign", "save"] {
        assert!(matches!(
            send(Record::Press(id.into())),
            Ok(Answered::Input {
                verdict: Verdict::Accepted,
                ..
            })
        ));
    }
    let [patch] = requests().try_into().unwrap();
    assert_eq!(patch.method, "PATCH");
    let reply = Completion::Called(Ok(vec![]));
    let mut foreign = patch.capability.clone();
    foreign.session = 0;
    let before = frame(None);
    let refused = frame(Some(send(Record::Reply {
        capability: foreign,
        reply: reply.clone(),
    })));
    let delivery = Record::Reply {
        capability: patch.capability,
        reply,
    };
    let settled = frame(Some(send(delivery.clone())));
    let duplicate = frame(Some(send(delivery)));
    [before, refused, settled, duplicate]
}

fn compare(seed: bool) -> Vec<(&'static str, Value, Value)> {
    let scratch = tempfile::Builder::new()
        .prefix("exwr-")
        .tempdir_in("/tmp")
        .unwrap();
    let app = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/web-fixture/saves");
    let helper = seed.then(|| {
        let source = include_str!("../../helper.mjs");
        let transport = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tools/browser/launch.mjs").canonicalize().unwrap();
        let import = "'../../tools/browser/launch.mjs'";
        assert_eq!(source.matches(import).count(), 1);
        let source = source.replace(import, &json!(transport).to_string());
        let page_reply = "const answered=await evaluate(`${surface}.reply(${c.ticket},${JSON.stringify(reply)})`);";
        assert_eq!(source.matches(page_reply).count(), 1);
        let source = source.replace(page_reply, &format!("{page_reply}\n      if(answered==='Accepted')return {{replied:answered}};"));
        let helper = scratch.path().join("helper.mjs");
        fs::write(&helper, source).unwrap();
        helper
    });
    let hosts = exact_session_host::Hosts::default()
        .carrier(
            "engine",
            Arc::new(|app, dir| {
                Ok(Box::new(exact_session_host_engine::Interim::launch(
                    app, dir,
                )?))
            }),
        )
        .carrier(
            "web",
            Arc::new(move |app, dir| {
                Ok(Box::new(match &helper {
                    Some(helper) => Web::start(app, dir.parent().unwrap(), "web", helper)?,
                    None => Web::launch_at(app, dir)?,
                }))
            }),
        );
    with_session(&app, scratch.path(), hosts, compare_frames)
}

fn with_session<T>(
    app: &Path,
    scratch: &Path,
    hosts: exact_session_host::Hosts,
    read: impl FnOnce(&Client) -> T,
) -> T {
    let session = Session(scratch.join("session"));
    let exact_session::Started::New(running) = exact_session::start_for(
        Some(app),
        &session.0,
        exact_session::core_engine_for(app, &session.0),
        hosts,
    )
    .unwrap() else {
        panic!("the isolated session must start");
    };
    let client = Client::connect(&session.0).unwrap();
    let result = read(&client);
    exact_session::close(&session.0).unwrap();
    running.join();
    result
}

fn compare_frames(client: &Client) -> Vec<(&'static str, Value, Value)> {
    let expected = frames(client, "engine");
    assert_eq!(expected[0]["pending"], "true");
    assert_eq!(expected[0]["value"], "Assigned");
    let mut refused = expected[0].clone();
    refused["answer"] = json!({"Ok":{"replied":"WrongSession"}});
    assert_eq!(expected[1], refused);
    assert_eq!(expected[2]["pending"], "false");
    assert_eq!(expected[2]["failed"], "true");
    assert_eq!(expected[2]["error"], "error");
    assert_eq!(expected[2]["value"], "Assigned");
    assert_eq!(expected[2]["requests"].as_array().unwrap().len(), 1);
    assert_eq!(expected[2]["requests"][0]["method"], "GET");
    assert_eq!(expected[2]["requests"][0]["target"], "list");
    assert_eq!(
        expected[2]["answer"]["Ok"]["reply_refused"]["cause"],
        expected[2]["message"]
    );
    assert_ne!(expected[2]["message"], "");
    let mut duplicate = expected[2].clone();
    duplicate["answer"] = json!({"Ok":{"replied":"Consumed"}});
    assert_eq!(expected[3], duplicate);
    let actual = frames(client, "web");
    ["held", "wrong session", "settled", "duplicate"]
        .into_iter()
        .zip(expected)
        .zip(actual)
        .filter_map(|((name, expected), actual)| {
            (actual != expected).then_some((name, expected, actual))
        })
        .collect()
}

#[test]
fn a_hosted_wrong_kind_reply_spends_its_http_ticket() {
    let differences = compare(false)
        .into_iter()
        .map(|(name, expected, actual)| format!("{name} frame\ninterim: {expected}\nweb: {actual}"))
        .collect::<Vec<_>>();
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

#[test]
fn the_check_refuses_the_pages_own_verdict_for_a_spent_wrong_kind_reply() {
    let differences = compare(true);
    let [("settled", expected, actual)] = &differences[..] else {
        panic!("{differences:#?}")
    };
    let mut seeded = expected.clone();
    seeded["answer"] = json!({"Ok":{"replied":"Accepted"}});
    assert_eq!(*actual, seeded);
    println!("seed refused: settled frame\ninterim: {expected}\nweb: {actual}");
}

#[test]
fn a_hosted_http_reply_refuses_a_viewport_ticket() {
    let scratch = tempfile::Builder::new()
        .prefix("exwv-")
        .tempdir_in("/tmp")
        .unwrap();
    let app = scratch.path().join("app");
    fs::create_dir(&app).unwrap();
    fs::write(
        app.join("app.json"),
        r#"{"name":"Check","app":{"id":"dev.exact.web.check","name":"Check"}}"#,
    )
    .unwrap();
    fs::write(
        app.join("app.contract"),
        r#"type Window = {
  pointer: string,
}
type Note = {
  id: string,
}
source notes() -> Note[]:
  url "https://feed.example/notes"
component App:
  resource viewport = exactViewport() as shape Window
  resource list = notes() as shape Note[] else empty()
  view:
    column:
      text viewport.pointer testId="pointer"
      text `${list.length}` testId="count"
"#,
    )
    .unwrap();
    let hosts = exact_session_host::Hosts::default().carrier(
        "web",
        Arc::new(|app, dir| Ok(Box::new(Web::launch_at(app, dir)?))),
    );
    let answers = with_session(&app, scratch.path(), hosts, |client| {
        let send = |record| send(client, "web", record);
        assert!(matches!(
            send(Record::Open("/".into())),
            Ok(Answered::Opened(Ok(_)))
        ));
        let [work] = requests(client, "web").try_into().unwrap();
        // The fixture issues its viewport subscription before the initial GET.
        assert_eq!(work.capability.ticket, 2);
        let mut viewport = work.capability.clone();
        viewport.ticket = 1;
        let response = Completion::Response {
            status: 200,
            headers: vec![],
            body: b"[]".to_vec(),
        };
        let called = send(Record::Reply {
            capability: viewport.clone(),
            reply: Completion::Called(Ok(vec![])),
        });
        let forged_response = send(Record::Reply {
            capability: viewport,
            reply: response.clone(),
        });
        let valid = Record::Reply {
            capability: work.capability,
            reply: response,
        };
        [called, forged_response, send(valid.clone()), send(valid)]
    });
    let answers = serde_json::to_value(answers).unwrap();
    assert_eq!(
        answers,
        json!([
            {"Ok":{"replied":"UnknownCapability"}},
            {"Ok":{"replied":"UnknownCapability"}},
            {"Ok":{"replied":"Accepted"}},
            {"Ok":{"replied":"Consumed"}}
        ])
    );
}
