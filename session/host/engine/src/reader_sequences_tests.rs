use super::*;
use exact_session::api::{self, Range, Request};
use std::{io::BufReader, os::unix::net::UnixStream, path::PathBuf};

const FIELD: &str = r#"routes nav:
  home "/"
component App:
  state value = ""
  state secret = INITIAL
  state divisor = 1
  action flip:
    secret = !secret
  action edit(text: string):
    value = text
    divisor = 1 / (text == "abort" ? 0 : 1)
  view:
    column:
      button press=flip testId="flip":
        text "Change"
      input type=(secret ? "password" : "text") value=value input=edit testId="pin" aria-label="PIN"
      text value testId="shown"
"#;

fn with_host(name: &str, source: &str, check: impl FnOnce(&mut Interim, &Path)) {
    let root = std::env::temp_dir().join(format!("ih-reader-{name}-{}", std::process::id()));
    let app = root.join("source");
    std::fs::create_dir_all(&app).unwrap();
    std::fs::write(app.join("app.contract"), source).unwrap();
    let mut host = Interim::launch(&app, &root.join("host")).unwrap();
    let session = exact_session::default_dir(&host.copy).unwrap();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        assert!(matches!(
            host.send(Record::Open("/".into())).result,
            Ok(Answered::Opened(Ok(_)))
        ));
        check(&mut host, &session);
    }));
    host.send(Record::Close).result.unwrap();
    std::fs::remove_dir_all(root).unwrap();
    if let Err(failure) = result {
        std::panic::resume_unwind(failure);
    }
}

fn typed(host: &mut Interim, text: &str) -> JournalReceipt {
    host.send_journaled(Record::Type {
        test_id: "pin".into(),
        text: text.into(),
    })
}

fn style(host: &mut Interim) -> Done<Answered> {
    host.send(Record::SetStyle {
        test_id: "shown".into(),
        property: "opacity".into(),
        value: "0.5".into(),
    })
    .result
}

fn accepted(receipt: &JournalReceipt) {
    assert!(
        matches!(
            receipt.answer.result,
            Ok(Answered::Input {
                verdict: Verdict::Accepted,
                ..
            })
        ),
        "{:?}",
        receipt.answer
    );
}

fn press(client: &Client) {
    let Said::Answered(Asked::Node(Some(node))) = client
        .call(Op::Sync(Question::Find {
            test_id: "flip".into(),
        }))
        .unwrap()
    else {
        panic!("flip button must be mounted");
    };
    assert!(matches!(
        client.call(Op::Input(Event::Press { node })),
        Ok(Said::Verdict(Verdict::Accepted))
    ));
}

// Forward the carrier's actual typing request. Another connected client
// changes the field before the server dispatches it.
fn interleave_type(host: &mut Interim, session: PathBuf, text: &str) -> JournalReceipt {
    let (carrier, mut proxy) = UnixStream::pair().unwrap();
    let mut requests = BufReader::new(proxy.try_clone().unwrap());
    let original = std::mem::replace(&mut host.client, Client::over(carrier).unwrap());
    let forwarding = std::thread::spawn(move || {
        let primary = Client::connect(&session).unwrap();
        let secondary = Client::connect(&session).unwrap();
        let mut typed = 0;
        while let Ok(Some(request)) = api::receive::<Request>(&mut requests) {
            match &request.op {
                Op::Type { .. } => {
                    assert_eq!(typed, 0);
                    press(&secondary);
                    typed += 1;
                }
                Op::TakeRevision | Op::Acknowledge(_) => {}
                other => panic!("typing sent a separate request: {other:?}"),
            }
            let result = primary.call(request.op);
            api::send(
                &mut proxy,
                &api::Reply {
                    seq: request.seq,
                    checkpoint: primary.checkpoint(),
                    result,
                },
            )
            .unwrap();
        }
        assert_eq!(typed, 1);
    });
    let result = typed(host, text);
    host.client = original;
    forwarding.join().unwrap();
    result
}

#[test]
fn reader_a1_embedded_record_keeps_accepted_and_refused_passwords() {
    with_host("record", &FIELD.replace("INITIAL", "true"), |host, _| {
        accepted(&typed(host, "0731"));
        let result = host.call(Op::Record(Range::Last)).unwrap();
        assert!(format!("{result:?}").contains("0731"));
        let node = host.node("pin").unwrap().unwrap();
        let checkpoint = host.client.checkpoint();
        let refused = host.call(Op::Input(Event::Text {
            node,
            text: "abort".into(),
        }));
        assert!(matches!(refused, Ok(Said::Verdict(Verdict::CommitRefused))));
        assert!(format!("{:?}", host.call(Op::Record(Range::Last)).unwrap()).contains("abort"));
        assert_eq!(host.client.checkpoint(), checkpoint);
    });
}

fn check_policy_after_second_client(initial: bool, text: &str, expected: JournalDisposition) {
    for retained in [2, 16] {
        let source = FIELD.replace("INITIAL", &initial.to_string())
            + &"      text \"Retained\"\n".repeat(retained);
        let name = if initial { "show" } else { "hide" };
        with_host(name, &source, |host, session| {
            let start = std::time::Instant::now();
            let receipt = interleave_type(host, session.into(), text);
            accepted(&receipt);
            assert_eq!(receipt.disposition, expected);
            eprintln!(
                "engine typing with {retained} retained labels: one type request, {expected:?}, {:?}",
                start.elapsed()
            );
        });
    }
}

#[test]
fn reader_a2_dispatch_that_accepts_a_password_returns_a_marker() {
    check_policy_after_second_client(false, "0731", JournalDisposition::SecureType);
}

#[test]
fn reader_b1_textarea_with_password_type_is_plain_and_replays() {
    let source = FIELD.replace("INITIAL", "true").replace(
        "input type=(secret ? \"password\" : \"text\")",
        "textarea type=\"password\"",
    );
    with_host("multiline", &source, |host, _| {
        let receipt = typed(host, "meeting notes");
        accepted(&receipt);
        assert_eq!(receipt.disposition, JournalDisposition::Keep);
        assert!(matches!(
            style(host),
            Ok(Answered::StyleSet(Applied::Replayed))
        ));
        assert!(
            matches!(host.send(Record::Texts("shown".into())).result, Ok(Answered::Texts(texts)) if texts == ["meeting notes"])
        );
    });
}

#[test]
fn reader_b2_dispatch_that_accepts_a_revealed_field_keeps_the_text() {
    check_policy_after_second_client(true, "meeting notes", JournalDisposition::Keep);
}

#[test]
fn reader_a6_style_replay_discards_the_changed_receipt() {
    with_host(
        "style",
        &FIELD.replace("INITIAL", "true"),
        |host, session| {
            press(&Client::connect(session).unwrap());
            let receipt = typed(host, "0731");
            accepted(&receipt);
            assert_eq!(receipt.disposition, JournalDisposition::Keep);
            assert!(matches!(
                style(host),
                Ok(Answered::StyleSet(Applied::Replayed))
            ));
            assert!(format!("{:?}", host.journal).contains("0731"));
        },
    );
}

#[test]
fn reader_c2_refused_open_does_not_shift_the_secure_event_index() {
    with_host("index", &FIELD.replace("INITIAL", "true"), |host, _| {
        assert!(matches!(
            host.send(Record::Open("/missing".into())).result,
            Ok(Answered::Opened(Err(_)))
        ));
        assert_eq!(
            typed(host, "0731").disposition,
            JournalDisposition::SecureType
        );
        let refusal = style(host).unwrap_err();
        assert!(
            refusal.message.contains("event 1 is secure field input"),
            "{refusal:?}"
        );
    });
}

#[test]
fn reader_d_typing_selects_a_field_past_a_label_with_the_same_test_id() {
    let source = FIELD.replace("INITIAL", "true").replace(
        "      input",
        "      text \"Label\" testId=\"pin\"\n      input",
    );
    with_host("label", &source, |host, _| {
        let receipt = typed(host, "0731");
        accepted(&receipt);
        assert_eq!(receipt.disposition, JournalDisposition::SecureType);
    });
}

#[test]
fn reader_d_typing_selects_the_active_visit() {
    let source = r#"routes nav
  home "/"
    detail "/detail"
component App
  state value = ""
  action edit(text: string)
    value = text
  action next
    nav = push(nav, path("detail"))
  view
    column navigationBack="back" navigationKey=`${top(nav).id}`
      for visit in stack(nav) key=visit.id
        column navigationKey=`${visit.id}`
          if visit.name == "home"
            button press=next testId="next"
              text "Next"
            input type="text" value=value input=edit testId="pin" aria-label="PIN"
          if visit.name == "detail"
            input type="password" value=value input=edit testId="pin" aria-label="PIN"
"#;
    with_host("visit", source, |host, _| {
        assert!(matches!(
            host.send(Record::Press("next".into())).result,
            Ok(Answered::Input {
                verdict: Verdict::Accepted,
                ..
            })
        ));
        assert!(
            matches!(host.send(Record::Url).result, Ok(Answered::Url(url)) if url == "/detail")
        );
        let receipt = typed(host, "0731");
        accepted(&receipt);
        assert_eq!(receipt.disposition, JournalDisposition::SecureType);
    });
}
