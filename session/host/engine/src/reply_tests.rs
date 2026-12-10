use super::*;
use exact_engine_api::{Reply, Verdict};

const SOURCE: &str = r#"
type Answer = {
  value: number,
}
source read(id: number) -> Answer:
  url "https://fixture.example/{id}"
component App:
  state id = 0
  resource answer = read(id) when id != 0 as shape Answer else empty()
  action a:
    id = 1
  action b:
    id = 2
  view:
    column gap=1 testId="root":
      button press=a testId="a":
        text "A"
      button press=b testId="b":
        text "B"
      text `${answer.value}` testId="answer"
"#;

fn with_host(name: &str, check: impl FnOnce(&mut Interim)) {
    with_source(name, SOURCE, check);
}

fn with_source(name: &str, source: &str, check: impl FnOnce(&mut Interim)) {
    let root = std::env::temp_dir().join(format!("ih-{name}-{}", std::process::id()));
    let app = root.join("source");
    std::fs::create_dir_all(&app).unwrap();
    std::fs::write(app.join("app.contract"), source).unwrap();
    let mut host = Interim::launch(&app, &root.join("host")).unwrap();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| check(&mut host)));
    host.send(Record::Close).result.unwrap();
    std::fs::remove_dir_all(root).unwrap();
    if let Err(failure) = result {
        std::panic::resume_unwind(failure);
    }
}

fn take(host: &mut Interim) -> exact_session_host::Work<exact_session_host::CapabilityInfo> {
    let Ok(Answered::Requests(mut work)) = host.send(Record::Requests).result else {
        panic!("the host did not list requests")
    };
    assert_eq!(work.len(), 1);
    work.remove(0)
}

#[test]
fn a_release_after_the_checkpoint_cannot_answer_different_work_after_relaunch() {
    with_host("alias", |host| {
        host.send(Record::Open("/".into())).result.unwrap();
        host.send(Record::Press("a".into())).result.unwrap();
        let a = take(host);
        host.send(Record::Relaunch).result.unwrap();
        host.send(Record::Open("/".into())).result.unwrap();
        host.send(Record::Press("b".into())).result.unwrap();
        let b = take(host);
        assert_ne!(a.url, b.url);
        assert_eq!(a.capability.ticket, b.capability.ticket);
        let answer = |capability| Record::Reply {
            capability,
            reply: Reply::Response {
                status: 200,
                headers: vec![],
                body: br#"{"value":29}"#.to_vec(),
            },
        };
        let refused = host.send(answer(a.capability)).result.unwrap();
        assert!(
            matches!(refused, Answered::Replied(Verdict::StaleGeneration)),
            "{refused:?}"
        );
        assert_eq!(take(host), b);
        assert!(matches!(
            host.send(answer(b.capability)).result,
            Ok(Answered::Replied(Verdict::Accepted))
        ));
        assert!(
            matches!(host.send(Record::Texts("answer".into())).result, Ok(Answered::Texts(text)) if text == ["29"])
        );
    });
}

#[test]
fn a_transport_record_in_the_restored_prefix_remains_answerable() {
    with_host("prefix", |host| {
        host.send(Record::Open("/".into())).result.unwrap();
        host.send(Record::Press("a".into())).result.unwrap();
        let a = take(host);
        let checkpoint = host.client.checkpoint();
        host.send(Record::Press("b".into())).result.unwrap();
        assert_ne!(take(host).url, a.url);
        host.call(Op::Reopen(checkpoint)).unwrap();
        assert_eq!(take(host), a);
        let result = host
            .send(Record::Reply {
                capability: a.capability,
                reply: Reply::Response {
                    status: 200,
                    headers: vec![],
                    body: br#"{"value":31}"#.to_vec(),
                },
            })
            .result;
        assert!(
            matches!(result, Ok(Answered::Replied(Verdict::Accepted))),
            "{result:?}"
        );
        assert!(
            matches!(host.send(Record::Texts("answer".into())).result, Ok(Answered::Texts(text)) if text == ["31"])
        );
    });
}
#[test]
fn a_typed_edit_replays_delivered_work_and_remints_outstanding_work() {
    with_host("style", |host| {
        let answer = |capability, value| Record::Reply {
            capability,
            reply: Reply::Response {
                status: 200,
                headers: vec![],
                body: format!(r#"{{"value":{value}}}"#).into_bytes(),
            },
        };
        host.send(Record::Open("/".into())).result.unwrap();
        host.send(Record::Press("a".into())).result.unwrap();
        let a = take(host);
        assert!(matches!(
            host.send(answer(a.capability.clone(), 31)).result,
            Ok(Answered::Replied(Verdict::Accepted))
        ));
        host.send(Record::Press("b".into())).result.unwrap();
        let b = take(host);
        let Ok(Answered::Texts(shown)) = host.send(Record::Texts("answer".into())).result else {
            panic!("the host did not show the answer")
        };
        let edited = host
            .send(Record::SetStyle {
                test_id: "root".into(),
                property: "gap".into(),
                value: "9".into(),
            })
            .result;
        assert!(
            matches!(edited, Ok(Answered::StyleSet(Applied::Replayed))),
            "{edited:?}"
        );
        let live = take(host);
        assert!(exact_session_host::same_request(&b, &live));
        assert_ne!(b.capability, live.capability);
        assert!(
            matches!(host.send(Record::Texts("answer".into())).result, Ok(Answered::Texts(text)) if text == shown)
        );
        assert!(matches!(
            host.send(answer(b.capability, 99)).result,
            Ok(Answered::Replied(Verdict::StaleGeneration))
        ));
        let style = host
            .send(Record::Style {
                test_id: "root".into(),
                property: "row_gap".into(),
            })
            .result;
        assert!(
            matches!(&style, Ok(Answered::Style(Some(value))) if value == "9px" || value == "9"),
            "{style:?}"
        );
        assert!(matches!(
            host.send(answer(live.capability, 42)).result,
            Ok(Answered::Replied(Verdict::Accepted))
        ));
        assert!(
            matches!(host.send(Record::Texts("answer".into())).result, Ok(Answered::Texts(text)) if text == ["42"])
        );
    });
}

#[test]
fn spent_commit_refusal_is_journaled_once() {
    with_source(
        "spent",
        include_str!("../../../tests/refused-reply.contract"),
        |host| {
            host.send(Record::Open("/".into())).result.unwrap();
            let work = take(host);
            let reply = Record::Reply {
                capability: work.capability,
                reply: Reply::Failed {
                    kind: exact_engine_api::FailureKind::Network,
                    message: "network failed".into(),
                },
            };
            let result = host.send(reply.clone()).result.unwrap();
            assert!(
                matches!(&result, Answered::ReplyCommitRefused { cause } if cause.contains("NonFiniteValue")),
                "{result:?}"
            );
            assert_eq!(host.journal.last().unwrap().1, Some(Verdict::CommitRefused));
            let before = host.journal.len();
            assert!(matches!(
                host.send(reply).result,
                Ok(Answered::Replied(Verdict::Consumed))
            ));
            assert_eq!(host.journal.len(), before);
        },
    );
}

#[test]
fn failed_styled_replay_leaves_live_engine_and_copy_untouched() {
    with_host("style-rollback", |host| {
        let answer = |capability, value| Record::Reply {
            capability,
            reply: Reply::Response {
                status: 200,
                headers: vec![],
                body: format!(r#"{{"value":{value}}}"#).into_bytes(),
            },
        };
        host.send(Record::Open("/".into())).result.unwrap();
        host.send(Record::Press("a".into())).result.unwrap();
        let a = take(host);
        assert!(matches!(
            host.send(answer(a.capability.clone(), 31)).result,
            Ok(Answered::Replied(Verdict::Accepted))
        ));
        let before_copy = std::fs::read_to_string(host.copy.join("app.contract")).unwrap();
        let before_at = host.send(Record::Revisions).at;
        // Inject a recorded reply whose request ticket is never released on replay.
        let missing = exact_session_host::CapabilityInfo {
            ticket: 999,
            ..a.capability.clone()
        };
        host.journal
            .push((answer(missing, 77), Some(Verdict::Accepted)));
        let refused = host
            .send(Record::SetStyle {
                test_id: "root".into(),
                property: "gap".into(),
                value: "9".into(),
            })
            .result
            .unwrap_err();
        assert!(
            refused.message.contains("did not release request 999"),
            "{refused:?}"
        );
        assert_eq!(
            std::fs::read_to_string(host.copy.join("app.contract")).unwrap(),
            before_copy,
            "failed styled replay must not overwrite copy/app.contract"
        );
        assert_eq!(host.send(Record::Revisions).at, before_at);
        assert!(
            matches!(host.send(Record::Texts("answer".into())).result, Ok(Answered::Texts(text)) if text == ["31"]),
            "failed styled replay must leave the live engine scene intact"
        );
    });
}

#[test]
fn an_invalid_reply_keeps_its_cause_and_is_journaled_once() {
    with_source(
        "invalid",
        include_str!("../../../tests/refused-reply.contract"),
        |host| {
            host.send(Record::Open("/".into())).result.unwrap();
            let work = take(host);
            let reply = Record::Reply {
                capability: work.capability,
                reply: Reply::Called(Ok(Vec::new())),
            };
            let before = host.journal.len();
            let answer = host.send(reply.clone()).result.unwrap();
            assert!(
                matches!(
                    &answer,
                    Answered::ReplyRefused { cause }
                        if cause == "an app call's answer was delivered to HTTP work"
                ),
                "{answer:?}"
            );
            assert_eq!(host.journal.len(), before + 1);
            assert_eq!(host.journal.last().unwrap().1, Some(Verdict::ReplyRefused));
            assert_eq!(
                host.send(reply).result.unwrap().reply_verdict(),
                Some(Verdict::Consumed)
            );
            assert_eq!(host.journal.len(), before + 1);
        },
    );
}
