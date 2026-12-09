use crate::{replay::Entry, Ios};
use exact_apple_tool::{
    calls_wire::{AppCallRequest, AppCalls},
    root,
};
use exact_session::{
    api::{self, Answer as Said, Code, Op},
    client::Client,
    Hosts, Started,
};
use exact_session_host::{
    About, Answer, Answered, Diagnostic, Host, JournalDisposition, JournalReceipt, Record,
    Revisions, StagedStyle, StyleAccepted, Verdict,
};
use std::{
    fs,
    io::{BufReader, Write},
    os::unix::net::UnixStream,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

struct ObservedIos {
    host: Ios,
    capture: Arc<Mutex<Option<(usize, bool)>>>,
}

impl Host for ObservedIos {
    fn about(&self) -> &About {
        self.host.about()
    }

    fn send(&mut self, record: Record) -> Answer {
        self.host.send(record)
    }
    fn send_journaled(&mut self, record: Record) -> JournalReceipt {
        let capture = match &record {
            Record::Type { test_id, text } if test_id == "secure" => Some(text.clone()),
            _ => None,
        };
        let index = self.host.journal.len();
        let receipt = self.host.send_journaled(record);
        if let Some(sample) = capture {
            let marker = matches!(&self.host.journal[index..], [Entry::SecureType])
                && !format!("{:?}", self.host.journal).contains(&sample);
            *self.capture.lock().unwrap() = Some((index, marker));
        }
        receipt
    }
}

impl StagedStyle for ObservedIos {
    fn staged_style(
        &mut self,
        record: Record,
        source_digest: &str,
        commit: Box<dyn FnOnce() -> Result<(), String> + '_>,
    ) -> Result<StyleAccepted, (Revisions, Box<Diagnostic>)> {
        self.host.staged_style(record, source_digest, commit)
    }
}

fn secure_app(case: &str) -> (PathBuf, PathBuf) {
    let out = root().join(format!("target/{case}-{}", std::process::id()));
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
  state plain = ""
  state password = ""
  state pressed = false
  action savePlain(value: string)
    plain = value
  action savePassword(value: string)
    password = value
  action press
    pressed = true
  view
    column
      input value=plain input=savePlain testId="plain" aria-label="Plain"
      input type="password" value=password input=savePassword testId="secure" aria-label="Secure"
      button "Continue" press=press testId="continue"
      text plain testId="status"
      text (pressed ? "Pressed" : "Ready") testId="buttonStatus"
"#,
    )
    .unwrap();

    (out, app)
}

#[test]
#[ignore = "drives the outer session through an owned UIKit simulator"]
fn outer_journal_omits_a_secure_type_record() {
    let (out, app) = secure_app("outer-secure-journal");
    let capture = Arc::new(Mutex::new(None));
    let observed = capture.clone();
    let hosts = Hosts::default().carrier_with_staged_style(
        "ios",
        Arc::new(move |app, dir| {
            Ok(Box::new(ObservedIos {
                host: super::launch_isolated("outer-secure", app, dir)?,
                capture: observed.clone(),
            }))
        }),
    );
    let dir = out.join("outer");
    let Started::New(handle) =
        exact_session::start_app(&dir, &app, hosts, exact_session::built_carrier()).unwrap()
    else {
        panic!("the check must own its session");
    };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let client = Client::connect(&dir).unwrap();
        let send = |record: Record| {
            let Said::Host(answer) = client
                .call(Op::Host {
                    host: "ios".into(),
                    record: serde_json::to_value(record).unwrap(),
                })
                .unwrap()
            else {
                panic!("expected a host answer");
            };
            serde_json::from_value::<Answer>(answer)
                .unwrap()
                .result
                .unwrap()
        };
        let reopen = |checkpoint: String| {
            client.call(Op::ReopenHost {
                host: "ios".into(),
                checkpoint,
            })
        };
        let accepted = |answer| {
            assert!(matches!(
                answer,
                Answered::Input {
                    verdict: Verdict::Accepted,
                    ..
                }
            ))
        };
        assert!(matches!(
            send(Record::Open("/".into())),
            Answered::Opened(Ok(_))
        ));
        accepted(send(Record::Type {
            test_id: "plain".into(),
            text: "Retained".into(),
        }));
        let plain = client.checkpoint();
        let (index, digest) = api::parse_checkpoint(&plain).unwrap();
        let sample = format!("journal-sample-{}", std::process::id());
        accepted(send(Record::Type {
            test_id: "secure".into(),
            text: sample.clone(),
        }));
        handle
            .check_host_journal("ios", index as usize, &sample)
            .expect("the outer journal discarded the sample at acceptance");
        assert_eq!(*capture.lock().unwrap(), Some((index as usize, true)));
        let secure = client.checkpoint();
        let refusal = reopen(secure.clone()).expect_err("outer replay must refuse secure typing");
        assert_eq!(refusal.code, Code::NotReproduced);
        assert!(refusal.message.contains(&format!("event {index}")));
        let wanted = b"SecureType".iter().fold(digest, |hash, byte| {
            (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
        });
        assert_eq!(
            secure,
            api::checkpoint(index + 1, wanted),
            "outer checkpoint digests the marker alone"
        );
        handle
            .check_host_journal("ios", index as usize, &sample)
            .unwrap();
        assert_eq!(client.checkpoint(), secure);
        assert!(
            matches!(send(Record::Texts("buttonStatus".into())), Answered::Texts(texts) if texts == ["Ready"])
        );
        accepted(send(Record::Press("continue".into())));
        assert!(
            matches!(send(Record::Texts("buttonStatus".into())), Answered::Texts(texts) if texts == ["Pressed"])
        );
        reopen(plain.clone()).unwrap();
        assert_eq!(client.checkpoint(), plain);
        assert!(
            matches!(send(Record::Texts("status".into())), Answered::Texts(texts) if texts == ["Retained"])
        );
    }));
    exact_session::close(&dir).unwrap();
    handle.join();
    if let Err(panic) = result {
        std::panic::resume_unwind(panic);
    }
}

#[test]
#[ignore = "accepts secure input on UIKit and refuses app-call settlement through the listener socket"]
fn secure_type_returns_the_marker_when_app_call_settlement_fails() {
    const SAMPLE: &str = "sample-settlement-boundary";
    const SETTLEMENT_ERROR: &str = "the listener refused this app-call settlement";
    let (out, app) = secure_app("secure-settlement");
    let mut host = super::launch_isolated("secure-settlement", &app, &out).unwrap();
    assert!(matches!(
        host.send(Record::Open("/".into())).result,
        Ok(Answered::Opened(Ok(_)))
    ));
    let before = host.journal.len();
    host.carrier = Some(crate::carrier::Carrier::new(
        Box::new(|| panic!("the failed take releases no work")),
        Default::default(),
    ));
    let record = Record::Type {
        test_id: "secure".into(),
        text: SAMPLE.into(),
    };
    let expected = serde_json::to_value(&record).unwrap();
    let mut listener = host.stream.take();
    let (client, peer) = UnixStream::pair().unwrap();
    for stream in [&client, &peer] {
        stream
            .set_read_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(20)))
            .unwrap();
    }
    let proxy = std::thread::spawn(move || {
        let mut peer = BufReader::new(peer);
        let read = |peer: &mut BufReader<UnixStream>| {
            let mut line = Vec::new();
            assert_ne!(exact_session_host::read_reply(peer, &mut line).unwrap(), 0);
            serde_json::from_slice::<serde_json::Value>(&line).unwrap()
        };
        let wire = read(&mut peer);
        assert_eq!(wire, expected);
        let reply = crate::exchange_line(&mut listener, &wire).unwrap();
        peer.get_mut().write_all(&reply).unwrap();

        let take = serde_json::to_value(AppCalls {
            seq: 1,
            app_calls: AppCallRequest::Take,
        })
        .unwrap();
        for _ in 0..2 {
            assert_eq!(read(&mut peer), take);
            writeln!(
                peer.get_mut(),
                "{}",
                serde_json::json!({"error": SETTLEMENT_ERROR})
            )
            .unwrap();
        }
        listener
    });
    host.stream = Some(BufReader::new(client));
    let receipt = host.send_journaled(record);
    drop(host.stream.take());
    host.stream = proxy.join().unwrap();

    let diagnostic = receipt.answer.result.unwrap_err();
    assert_eq!(diagnostic.id, exact_diag::ids::CLI_INTERNAL.name);
    assert_eq!(diagnostic.message, SETTLEMENT_ERROR);
    assert!(matches!(&host.journal[before..], [Entry::SecureType]));
    assert!(!format!("{:?}", host.journal).contains(SAMPLE));
    assert_eq!(receipt.disposition, JournalDisposition::SecureType);
}
