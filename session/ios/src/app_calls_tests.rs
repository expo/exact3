use super::*;
use exact_apple_tool::calls_wire::{AppCallCause, AppCallExchange, AppCallRequest, AppCallTurn};
use exact_engine_api::{Cause, Reply, Verdict};
use serde_json::json;

fn calls(host: &mut Ios, delivery: Option<(&CapabilityInfo, Reply)>) -> AppCallExchange {
    let request = match delivery {
        Some((capability, reply)) => AppCallRequest::Deliver {
            capability: capability.clone(),
            reply,
        },
        None => AppCallRequest::Take,
    };
    host.call_exchange(request).unwrap()
}

fn exchange(host: &mut Ios, wire: Value) -> Value {
    let stream = host.stream.as_mut().expect("resident listener");
    writeln!(stream.get_mut(), "{wire}").unwrap();
    let mut line = Vec::new();
    exact_session_host::read_reply(stream, &mut line).unwrap();
    serde_json::from_slice(&line).unwrap()
}

fn shown(host: &mut Ios, id: &str, expected: &str) {
    let answer = host.exchange(&Record::Texts(id.into())).unwrap();
    assert!(
        matches!(answer, Answered::Texts(ref texts) if texts == &[expected]),
        "UIKit {id}: {answer:?}"
    );
}

fn answer(title: &str) -> Reply {
    Reply::Called(Ok(exact_plan::Value::record(vec![
        exact_plan::Value::from(title),
    ])
    .to_bytes()))
}

#[test]
#[ignore = "checks app calls, checkpoints and relaunch against UIKit on one simulator"]
fn resident_app_calls() {
    use std::panic::{catch_unwind, AssertUnwindSafe};

    let mut device = Simulator::named_for_automation(&format!("app-calls-{}", std::process::id()))
        .expect("start SpringBoard for app calls");
    let cases: &[(&str, fn(&str))] = &[
        ("checkpoint_reuses_answers", checkpoint_reuses_answers),
        (
            "idle_carrier_presents_without_input",
            idle_carrier_presents_without_input,
        ),
        (
            "relaunch_refuses_replies_to_reused_tickets",
            relaunch_refuses_replies_to_reused_tickets,
        ),
        ("resident_app_calls", check_resident_app_calls),
    ];
    let mut refused = Vec::new();
    for &(name, check) in cases {
        let started = Instant::now();
        eprintln!("{name} on simulator {}", device.id);
        if catch_unwind(AssertUnwindSafe(|| check(&device.id))).is_err() {
            refused.push(name);
        }
        eprintln!("{name}: {:.3}s", started.elapsed().as_secs_f64());
    }
    device.delete().expect("delete the app-call simulator");
    assert!(refused.is_empty(), "app-call cases failed: {refused:?}");
}

fn check_resident_app_calls(device: &str) {
    use std::panic::{catch_unwind, AssertUnwindSafe};

    type Case = fn(&mut Ios, &caltrain::Scratch);

    let fixture = caltrain::Scratch::at(fixture_root());
    let (scratch, mut host) = launch(&fixture.0.join("app"), device);
    let cases: &[(&str, Case)] = &[
        ("ordered answers", ordered_answers),
        ("inline, late and aborted replies", refuse_inline_and_late),
        ("malformed responses", refuse_malformed_responses),
        ("UIKit tap", settle_uikit_tap),
        ("carrier restart and replay", restart_carrier),
        ("lost and truncated responses", retry_committed_delivery),
        ("unrecoverable notice delivery", failed_notice_settles_calls),
        ("listener work", check_listener_work),
        (
            "pending follow-up after replacement",
            adopt_pending_follow_up,
        ),
        ("exited listener", |host, _| {
            crate::typed_tests::exited_listener_refuses_build_and_reads(host);
        }),
    ];
    let mut failed = Vec::new();
    for (index, &(name, check)) in cases.iter().enumerate() {
        if index != 0 {
            host.seed.clear();
            host.journal.clear();
            host.restart(None).unwrap();
        }
        let start = Instant::now();
        if catch_unwind(AssertUnwindSafe(|| check(&mut host, &scratch))).is_err() {
            failed.push(name);
        }
        eprintln!("{name}: {:.3}s", start.elapsed().as_secs_f64());
    }
    assert!(failed.is_empty(), "app-call cases failed: {failed:?}");
}

fn ordered_answers(host: &mut Ios, _scratch: &caltrain::Scratch) {
    assert!(matches!(
        host.exchange(&Record::Open("/".into())),
        Ok(Answered::Opened(Ok(_)))
    ));
    let Ok(Answered::Build(build)) = host.send(Record::Build).result else {
        panic!("the calling resident did not answer why");
    };
    let selection = build.publication.unwrap().selection;
    assert_eq!(selection["catalogue"], "rust-app-calls");
    assert_eq!(selection["rust features"], "app-calls");
    assert!(selection["swift flag selection"].contains("-D APP_CALLS"));
    shown(host, "first", "Waiting");
    shown(host, "next", "Finding nearest");
    let opened = calls(host, None);
    let [first] = opened.released.as_slice() else {
        panic!("open released {:?}", opened.released)
    };
    assert_eq!(first.source, "greet");
    let delivered = calls(host, Some((&first.capability, answer("Hello First"))));
    assert_eq!(delivered.verdict, Some(Verdict::Accepted));
    shown(host, "first", "Hello First");
    let [next] = delivered.released.as_slice() else {
        panic!("first delivery released {:?}", delivered.released)
    };
    assert_eq!(next.source, "nearest");
    assert_eq!(
        next.args,
        exact_plan::Value::list(vec![exact_plan::Value::from("Hello First")]).to_bytes()
    );
    shown(host, "next", "Finding nearest");
    let delivered = calls(
        host,
        Some((&next.capability, answer("Station from the nearest reply"))),
    );
    assert_eq!(delivered.verdict, Some(Verdict::Accepted));
    assert!(delivered.released.is_empty());
    shown(host, "next", "Station from the nearest reply");
}

fn fixture_root() -> PathBuf {
    exact_apple_tool::root().join(format!(
        "target/ios-app-call-fixture/{}",
        std::process::id()
    ))
}

use exact_session::{
    api::{Answer as Said, Op},
    client::Client,
    Hosts,
};

fn staged_fixture(name: &str) -> caltrain::Scratch {
    let fixture = caltrain::Scratch::at(fixture_root().with_extension(name));
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/call-fixture");
    exact_session::copy_app(&source, &fixture.0.join("app")).unwrap();
    fixture
}

struct CallsSession {
    dir: PathBuf,
    client: Client,
    actor: Option<exact_session::Handle>,
}

impl CallsSession {
    fn start(
        scratch: &caltrain::Scratch,
        fixture: &caltrain::Scratch,
        name: &'static str,
        device: &str,
        setting: (&'static str, std::ffi::OsString),
        prepare: impl Fn(&mut carrier::Carrier) + Send + Sync + 'static,
    ) -> Self {
        let app = fixture.0.join("app");
        let dir = scratch.0.join("session");
        let endpoint = scratch.0.join("host.sock");
        let starts_seen = scratch.1.clone();
        let device = device.to_owned();
        let hosts = Hosts::default().carrier_with_staged_style(
            "ios",
            std::sync::Arc::new(move |app, dir| {
                let mut host = launch_on(name, app, dir, &device, starts_seen.clone(), || {
                    endpoint.clone()
                })?;
                let built = exact_session::built_carrier()(app)?;
                let (key, value) = setting.clone();
                let starts = Box::new(move || {
                    let mut command = built();
                    command.env(key, &value);
                    command
                });
                let mut carrier = carrier::Carrier::new(starts, starts_seen.clone());
                prepare(&mut carrier);
                host.carrier = Some(carrier);
                Ok(Box::new(ResidentIos(host)))
            }),
        );
        let source = app.clone();
        let exact_session::Started::New(actor) = exact_session::start_for(
            Some(&app),
            &dir,
            move || exact_session::core_engine(&source),
            hosts,
        )
        .unwrap() else {
            panic!("expected a fresh session")
        };
        let client = Client::connect(&dir).unwrap();
        Self {
            dir,
            client,
            actor: Some(actor),
        }
    }

    fn send(&self, record: Record) -> Answer {
        let Said::Host(answer) = self
            .client
            .call(Op::Host {
                host: "ios".into(),
                record: serde_json::to_value(record).unwrap(),
            })
            .unwrap()
        else {
            panic!("expected an iOS host answer")
        };
        serde_json::from_value(answer).unwrap()
    }
}

impl Drop for CallsSession {
    fn drop(&mut self) {
        let _ = exact_session::close(&self.dir);
        self.actor.take().unwrap().join();
    }
}

fn idle_carrier_presents_without_input(device: &str) {
    use carrier::WakeSeed;
    use std::sync::{atomic::Ordering::Relaxed, mpsc, Arc};

    const BOUND: Duration = Duration::from_secs(5);
    let fixture = staged_fixture("idle");
    let scratch = caltrain::Scratch::new();
    let (output, presented) = mpsc::channel();
    let probe = Arc::new(carrier::IdleProbe {
        presented: output,
        wakes: Default::default(),
        seed: Default::default(),
    });
    let watch = probe.clone();
    let session = CallsSession::start(
        &scratch,
        &fixture,
        "idle",
        device,
        ("EXACT_TEST_GREET_DELAY_MS", "3000".into()),
        move |carrier| carrier.idle = Some(watch.clone()),
    );
    let warm = session.send(Record::Url);
    assert!(matches!(warm.result, Ok(Answered::Url(_))));
    let deliver = |record: Option<Record>, expected: &str, retained| -> Result<(), String> {
        let before = probe.wakes.load(Relaxed);
        let start = Instant::now();
        let (previous, handle) = if let Some(record) = record {
            let input = session.send(record);
            assert!(
                matches!(
                    input.result,
                    Ok(Answered::Input {
                        verdict: Verdict::Accepted,
                        ..
                    })
                ),
                "{input:?}",
            );
            (input.at.presented, None)
        } else {
            let Said::Handle(handle) = session
                .client
                .call(Op::StartOpen {
                    host: "ios".into(),
                    url: "/".into(),
                })
                .unwrap()
            else {
                panic!("expected the open handle")
            };
            (warm.at.presented, Some(handle.handle))
        };
        for _ in 0..2 {
            let at = presented
                .recv_timeout(BOUND.saturating_sub(start.elapsed()))
                .map_err(|_| format!("no settled UIKit reply within {BOUND:?} without input"))?;
            assert!(at.presented > previous, "{previous}, {at:?}");
        }
        let elapsed = start.elapsed();
        assert!(
            elapsed >= Duration::from_secs(3) && elapsed <= BOUND,
            "{elapsed:?}"
        );
        let seen = session.send(Record::Texts("next".into()));
        assert!(matches!(seen.result, Ok(Answered::Texts(texts)) if texts == [expected]));
        if let Some(handle) = handle {
            let opened = session
                .client
                .call(Op::WaitHandle {
                    handle,
                    within_ms: 0,
                })
                .unwrap();
            assert!(matches!(opened, Said::OpenDone(done) if done.findings.is_empty()));
        }
        let wakes = probe.wakes.load(Relaxed) - before;
        if retained == 2 || retained == 16 {
            eprintln!("{retained} retained replies: two presented deliveries, {wakes} owner wakes, {elapsed:?}");
        }
        if wakes != 2 {
            return Err(format!("two replies took {wakes} owner wakes"));
        }
        Ok(())
    };
    let no_wakes = || {
        let before = probe.wakes.load(Relaxed);
        std::thread::sleep(Duration::from_secs(10));
        assert_eq!(probe.wakes.load(Relaxed) - before, 0);
        eprintln!("idle with no pending call: zero owner wakes in 10 seconds");
    };
    deliver(None, "Station near Hello First", 0).unwrap();
    no_wakes();
    let repeats =
        std::env::var("EXACT_TEST_IDLE_REPEATS").map_or(9, |value| value.parse::<usize>().unwrap());
    for i in 1..repeats {
        let text = if i % 2 == 1 {
            "Station near Hello Replacement"
        } else {
            "Station near Hello First"
        };
        deliver(Some(Record::Press("replace".into())), text, i * 2).unwrap();
    }
    no_wakes();
    eprintln!("idle delivery repeats: {repeats}/{repeats}");

    let point = session.client.checkpoint();
    let before = probe.wakes.load(Relaxed);
    #[cfg(debug_assertions)]
    let starts = scratch.1.count();
    let reopened = session.client.call(Op::ReopenHost {
        host: "ios".into(),
        checkpoint: point.clone(),
    });
    assert!(matches!(reopened, Ok(Said::ReopenedHost { url, text_verified: true }) if url == "/"));
    assert_eq!(session.client.checkpoint(), point);
    assert_eq!(probe.wakes.load(Relaxed) - before, 0);
    #[cfg(debug_assertions)]
    assert_eq!(scratch.1.count() - starts, 0);

    let text = if repeats % 2 == 1 {
        "Station near Hello Replacement"
    } else {
        "Station near Hello First"
    };
    let before = probe.wakes.load(Relaxed);
    *probe.seed.lock().unwrap() = WakeSeed::Duplicate;
    let error = deliver(Some(Record::Press("replace".into())), text, repeats * 2).unwrap_err();
    let wakes = probe.wakes.load(Relaxed) - before;
    assert!(wakes > 2);
    assert_eq!(error, format!("two replies took {wakes} owner wakes"));
    eprintln!("duplicate owner work refused: {error}");

    *probe.seed.lock().unwrap() = WakeSeed::Drop;
    let error = deliver(
        Some(Record::Press("replace".into())),
        text,
        (repeats + 1) * 2,
    )
    .unwrap_err();
    assert_eq!(error, "no settled UIKit reply within 5s without input");
    eprintln!("dropped owner notice refused: {error}");

    let before = session.client.checkpoint();
    let refused = session.send(Record::Inspect("missing".into()));
    assert!(refused.result.is_err(), "{refused:?}");
    assert_ne!(
        session.client.checkpoint(),
        before,
        "the rejected UIKit inspect hid an accepted carrier delivery"
    );
}

fn checkpoint_reuses_answers(device: &str) {
    use replay::CheckpointSeed;
    use std::sync::{atomic::Ordering::Relaxed, Arc};

    let fixture = staged_fixture("checkpoint");
    let scratch = caltrain::Scratch::new();
    let count = scratch.0.join("greet-count");
    let probe = Arc::new(replay::CheckpointProbe::default());
    let watch = probe.clone();
    let session = CallsSession::start(
        &scratch,
        &fixture,
        "checkpoint",
        device,
        ("EXACT_TEST_GREET_COUNT", count.clone().into_os_string()),
        move |carrier| carrier.probe = Some(watch.clone()),
    );
    let client = &session.client;
    let send = |record| session.send(record);
    let screen = || send(Record::Texts("next".into())).result.unwrap();
    let reopen = |checkpoint: &str| {
        client.call(Op::ReopenHost {
            host: "ios".into(),
            checkpoint: checkpoint.into(),
        })
    };
    let seed = |mode| *probe.seed.lock().unwrap() = mode;
    let replace = || {
        assert!(matches!(
            send(Record::Press("replace".into())).result,
            Ok(Answered::Input {
                verdict: Verdict::Accepted,
                ..
            })
        ));
    };
    assert!(matches!(
        send(Record::Open("/".into())).result,
        Ok(Answered::Opened(Ok(_)))
    ));
    let measure_record = |retained| {
        let points = probe.points.load(Relaxed);
        let entries = probe.entries.load(Relaxed);
        let started = Instant::now();
        let text = screen();
        let work = (
            probe.points.load(Relaxed) - points,
            probe.entries.load(Relaxed) - entries,
        );
        eprintln!(
            "checkpoint read with {retained} retained events: {work:?}, {:?}",
            started.elapsed()
        );
        assert_eq!(
            work,
            (1, 0),
            "one cursor snapshot and no replay visits per read"
        );
        text
    };
    assert!(
        matches!(measure_record(3), Answered::Texts(texts) if texts == ["Station near Hello First 1"])
    );
    let point = client.checkpoint();
    replace();
    assert!(
        matches!(screen(), Answered::Texts(texts) if texts == ["Station near Hello Replacement 2"])
    );

    let style = |expected: &str| {
        let seen = send(Record::Style {
            test_id: "replace".into(),
            property: "opacity".into(),
        });
        assert!(
            matches!(
                seen.result,
                Ok(Answered::Style(Some(ref value))) if value == expected
            ),
            "{seen:?}"
        );
    };
    let edit = client.call(Op::Host {
        host: "ios".into(),
        record: json!({"set_style": {"test_id": "replace", "property": "opacity", "value": "0.65"}}),
    }).unwrap();
    assert!(matches!(edit, Said::Edited { .. }), "{edit:?}");
    style("0.65");
    let later = client.checkpoint();
    assert!(
        matches!(reopen(&later), Ok(Said::ReopenedHost { url, text_verified: false }) if url == "/")
    );
    style("0.65");
    let staged = session.dir.join("ios/checkpoint/source/app.contract");
    let captured = staged.with_extension("held");
    fs::rename(&staged, &captured).unwrap();
    let refused = reopen(&point);
    fs::rename(&captured, &staged).unwrap();
    let error = refused.unwrap_err();
    assert!(
        error.message.contains("captured compiler input"),
        "{error:?}"
    );
    assert_eq!(client.checkpoint(), later);

    seed(CheckpointSeed::Abort);
    let error = reopen(&point).unwrap_err();
    seed(CheckpointSeed::None);
    assert!(
        error
            .message
            .contains("checkpoint replay aborted after accepted open"),
        "{error:?}"
    );
    assert_eq!(client.checkpoint(), later);
    assert!(
        matches!(screen(), Answered::Texts(texts) if texts == ["Station near Hello Replacement 2"])
    );
    assert_eq!(fs::read_to_string(&count).unwrap(), "2");

    let check_reopen = |retained| {
        let count_before = fs::read_to_string(&count).unwrap();
        #[cfg(debug_assertions)]
        let starts_before = scratch.1.count();
        let visits = probe.entries.load(Relaxed);
        let started = Instant::now();
        let reopened = reopen(&point);
        assert!(
            matches!(reopened, Ok(Said::ReopenedHost { ref url, text_verified: true }) if url == "/"),
            "{reopened:?}"
        );
        assert_eq!(client.checkpoint(), point);
        assert_eq!(fs::read_to_string(&count).unwrap(), count_before);
        #[cfg(debug_assertions)]
        assert_eq!(
            scratch.1.count() - starts_before,
            0,
            "reopen started a carrier"
        );
        let visits = probe.entries.load(Relaxed) - visits;
        eprintln!(
            "checkpoint reopen with {retained} retained events: {visits} visits, {:?}",
            started.elapsed()
        );
        if visits != 3 {
            return Err(format!(
                "replayed {visits} entries for a three-entry prefix"
            ));
        }
        Ok(())
    };
    check_reopen(6).unwrap();
    style("1");
    assert!(matches!(screen(), Answered::Texts(texts) if texts == ["Station near Hello First 1"]));
    for _ in 0..15 {
        replace();
    }
    assert!(
        matches!(measure_record(48), Answered::Texts(texts) if texts == ["Station near Hello Replacement 17"])
    );
    check_reopen(48).unwrap();

    let repeats = std::env::var("EXACT_TEST_CHECKPOINT_REPEATS")
        .map_or(1, |value| value.parse::<usize>().unwrap());
    for _ in 0..repeats {
        check_reopen(3).unwrap();
    }
    eprintln!("checkpoint replay repeats: {repeats}/{repeats}");

    replace();
    seed(CheckpointSeed::Scan);
    let error = check_reopen(6).unwrap_err();
    assert_eq!(error, "replayed 9 entries for a three-entry prefix");
    eprintln!("extra journal work refused: {error}");

    seed(CheckpointSeed::ChangeReply);
    let error = reopen(&point).unwrap_err();
    assert!(
        error.message.contains("Station near Hello First 1"),
        "{error:?}"
    );
    assert!(
        error.message.contains("Station near Hello First 19"),
        "{error:?}"
    );
    eprintln!("altered carrier answer refused: {}", error.message);
}

fn launch(target: &Path, device: &str) -> (caltrain::Scratch, Ios) {
    let scratch = caltrain::Scratch::new();
    let app = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/call-fixture");
    // The staged data crate stays at the depth from which its runner path resolves.
    exact_session::copy_app(&app, target).unwrap();
    let host = launch_fixture(&scratch, "app-calls", target, device);
    (scratch, host)
}

fn launch_fixture(scratch: &caltrain::Scratch, name: &str, app: &Path, device: &str) -> Ios {
    launch_on(name, app, &scratch.0, device, scratch.1.clone(), || {
        scratch.0.join("host.sock")
    })
    .expect("launch the app-call fixture")
}

fn launch_on(
    name: &str,
    app: &Path,
    root: &Path,
    device: &str,
    starts: exact_session::CarrierStarts,
    endpoint: impl FnOnce() -> PathBuf,
) -> Result<Ios, String> {
    Ios::launch_with_device(name, app, root, starts, endpoint, |holder, _, _| {
        pool::Device::borrow_ready(holder, device)
    })
}

fn refuse_inline_and_late(host: &mut Ios, _scratch: &caltrain::Scratch) {
    assert!(matches!(
        host.exchange(&Record::Open("/".into())),
        Ok(Answered::Opened(Ok(_)))
    ));
    let old = calls(host, None).released.remove(0);
    let before = host.at;
    let mixed = exchange(
        host,
        json!({
            "open": "/",
            "app_calls": {"deliver": {"capability": old.capability, "reply": answer("Inline")}}
        }),
    );
    assert!(
        mixed["error"].as_str().is_some_and(
            |error| error.contains("an app-call exchange must be a separate listener request")
        ),
        "{mixed}"
    );
    shown(host, "first", "Waiting");
    assert_eq!(host.at, before);
    assert!(calls(host, None).released.is_empty());

    assert!(matches!(
        host.exchange(&Record::Press("replace".into())),
        Ok(Answered::Input {
            verdict: Verdict::Accepted,
            ..
        })
    ));
    let changed = calls(host, None);
    assert_eq!(changed.cancelled, [old.capability.ticket]);
    let before = host.at;
    let turns_before = inspect(host).turns.len();
    let late = calls(host, Some((&old.capability, answer("Late"))));
    assert_eq!(late.verdict, Some(Verdict::Cancelled));
    assert!(late.released.is_empty());
    assert_eq!(host.at, before);
    assert_eq!(
        inspect(host).turns.len(),
        turns_before,
        "a late reply opened a phantom turn"
    );
    shown(host, "first", "Waiting");

    host.seed = "abort-app-call".into();
    host.restart(None).unwrap();
    assert!(matches!(
        host.exchange(&Record::Open("/".into())),
        Ok(Answered::Opened(Ok(_)))
    ));
    let call = calls(host, None).released.remove(0);
    let before = host.at;
    let abort = host
        .call_exchange(AppCallRequest::Deliver {
            capability: call.capability.clone(),
            reply: answer("Aborted"),
        })
        .err()
        .expect("the listener aborted before delivering");
    assert!(
        abort
            .message
            .contains("app-call delivery aborted before commit"),
        "{abort:?}"
    );
    shown(host, "first", "Waiting");
    assert_eq!(host.at, before);
    let inspection = host
        .call_exchange(AppCallRequest::Inspect)
        .unwrap()
        .inspection
        .unwrap();
    assert_eq!(inspection.calls[0].settled, None);
    assert!(!inspection
        .turns
        .iter()
        .any(|turn| turn.cause == AppCallCause::Engine(Cause::Deliver(call.capability.ticket))));
}

fn restart_carrier(host: &mut Ios, _scratch: &caltrain::Scratch) {
    #[cfg(debug_assertions)]
    let starts_before = _scratch.1.count();
    assert!(matches!(
        host.send(Record::Open("/".into())).result,
        Ok(Answered::Opened(Ok(_)))
    ));
    shown(host, "next", "Station near Hello First");
    assert!(matches!(
        host.send(Record::Press("stop".into())).result,
        Ok(Answered::Input {
            verdict: Verdict::Accepted,
            ..
        })
    ));
    shown(host, "first", "Failed");
    let records = host
        .call_exchange(AppCallRequest::Inspect)
        .unwrap()
        .inspection
        .unwrap();
    assert!(
        records.calls.iter().any(|call| call.source == "greet"
            && call
                .settled
                .as_ref()
                .is_some_and(|status| status.starts_with("greet: the carrier ended"))),
        "{records:?}"
    );
    assert!(matches!(
        host.send(Record::Press("replace".into())).result,
        Ok(Answered::Input {
            verdict: Verdict::Accepted,
            ..
        })
    ));
    shown(host, "next", "Station near Hello Replacement");
    #[cfg(debug_assertions)]
    assert_eq!(
        _scratch.1.count() - starts_before,
        2,
        "the failed carrier and its replacement started"
    );
    let journal = host.journal.clone();
    host.restart(None).unwrap();
    host.play(&journal, |_, _, _| Ok(())).unwrap();
    shown(host, "next", "Station near Hello Replacement");
    #[cfg(debug_assertions)]
    assert_eq!(
        _scratch.1.count() - starts_before,
        2,
        "replay must use the journal's answers"
    );
}

fn changed_calls(host: &mut Ios, name: &str, open: bool) -> Vec<AppCallExchange> {
    let record = if open {
        Record::Open("/".into())
    } else {
        Record::Press("replace".into())
    };
    let acted = host.exchange(&record).unwrap();
    assert!(
        matches!(
            acted,
            Answered::Opened(Ok(_))
                | Answered::Input {
                    verdict: Verdict::Accepted,
                    ..
                }
        ),
        "{acted:?}"
    );
    let released = calls(host, None);
    assert_eq!(released.released.len(), 1);
    assert_eq!(released.released[0].source, "greet");
    let first = format!("Hello {name}");
    let followed = calls(
        host,
        Some((&released.released[0].capability, answer(&first))),
    );
    assert_eq!(followed.verdict, Some(Verdict::Accepted));
    assert_eq!(followed.released.len(), 1);
    assert_eq!(followed.released[0].source, "nearest");
    let final_text = format!("Station near {first}");
    let delivered = calls(
        host,
        Some((&followed.released[0].capability, answer(&final_text))),
    );
    assert_eq!(delivered.verdict, Some(Verdict::Accepted));
    assert!(delivered.released.is_empty());
    shown(host, "next", &final_text);
    vec![released, followed, delivered]
}

fn inspect(host: &mut Ios) -> exact_apple_tool::calls_wire::AppCallInspection {
    host.call_exchange(AppCallRequest::Inspect)
        .unwrap()
        .inspection
        .unwrap()
}

// One press changes one argument and releases two calls. Each exchange drains one turn.
// Each stage holds at most one pending ticket. The input allows sixteen visits and the
// deliveries twelve and eight, including the listener's settlement before each answer.
fn check_work(
    history: usize,
    batches: Vec<AppCallExchange>,
    turns: usize,
    elapsed: Duration,
) -> Result<(), String> {
    let sizes = batches
        .iter()
        .map(|batch| (batch.work.keys, batch.work.turns, batch.work.ticket_visits))
        .collect::<Vec<_>>();
    eprintln!("{history} retained app calls: {sizes:?}, {turns} turns, elapsed {elapsed:?}");
    if turns != 3
        || sizes
            .iter()
            .map(|&(keys, turns, _)| (keys, turns))
            .ne([(2, 1), (3, 1), (1, 1)])
    {
        return Err(format!(
            "one input and two delivery turns: {turns}, {sizes:?}"
        ));
    }
    if sizes
        .iter()
        .zip([16, 12, 8])
        .any(|(&(_, _, visits), bound)| visits > bound)
    {
        return Err(format!(
            "the engine visited issued ticket history: {sizes:?}"
        ));
    }
    Ok(())
}

fn check_listener_work(host: &mut Ios, _scratch: &caltrain::Scratch) {
    changed_calls(host, "First", true);
    for index in 1..=64 {
        let before = inspect(host);
        let started = Instant::now();
        let name = if index % 2 == 0 {
            "First"
        } else {
            "Replacement"
        };
        let batches = changed_calls(host, name, false);
        if [1, 8, 64].contains(&index) {
            let elapsed = started.elapsed();
            let after = inspect(host);
            assert_eq!(before.calls.len(), index * 2);
            assert_eq!(after.calls.len(), before.calls.len() + 2);
            check_work(
                before.calls.len(),
                batches,
                after.turns.len() - before.turns.len(),
                elapsed,
            )
            .unwrap();
        }
    }
    host.seed = "app-calls-scan-history".into();
    host.restart(None).unwrap();
    changed_calls(host, "First", true);
    let before = inspect(host);
    let started = Instant::now();
    let seeded = changed_calls(host, "Replacement", false);
    let elapsed = started.elapsed();
    let after = inspect(host);
    assert!(check_work(
        before.calls.len(),
        seeded,
        after.turns.len() - before.turns.len(),
        elapsed
    )
    .unwrap_err()
    .starts_with("the engine visited issued ticket history"));
}

fn retry_committed_delivery(host: &mut Ios, _scratch: &caltrain::Scratch) {
    for seed in ["truncate-app-call-answer", "drop-app-call-answer"] {
        recovered_delivery(host, seed);
    }
}

fn recovered_delivery(host: &mut Ios, seed: &str) {
    host.journal.clear();
    host.seed = seed.into();
    host.restart(None).unwrap();
    let opened = host.send(Record::Open("/".into()));
    assert!(
        matches!(opened.result, Ok(Answered::Opened(Ok(_)))),
        "{opened:?}"
    );
    shown(host, "next", "Station near Hello First");
    let journal = host.journal.clone();
    assert_eq!(journal.len(), 3, "{journal:?}");
    for (entry, source) in journal[1..].iter().zip(["greet", "nearest"]) {
        assert!(
            matches!(
                entry, replay::Entry::AppCall(call, Reply::Called(Ok(_)), Verdict::Accepted)
                if call.source == source
            ),
            "{entry:?}"
        );
    }
    let inspect = host
        .call_exchange(AppCallRequest::Inspect)
        .unwrap()
        .inspection
        .unwrap();
    assert_eq!(
        inspect
            .turns
            .iter()
            .filter(|turn| matches!(turn.cause, AppCallCause::Engine(Cause::Deliver(_))))
            .count(),
        2,
        "{inspect:?}"
    );
    host.seed.clear();
    host.restart(None).unwrap();
    host.play(&journal, |_, _, _| Ok(())).unwrap();
    shown(host, "first", "Hello First");
    shown(host, "next", "Station near Hello First");
}

fn failed_notice_settles_calls(host: &mut Ios, _scratch: &caltrain::Scratch) {
    use std::sync::{mpsc, Arc};

    let (post, posted) = mpsc::channel();
    host.set_carrier_wake(Some(Arc::new(move || {
        let _ = post.send(());
    })));
    assert!(matches!(
        host.record_event(Record::Open("/".into())),
        Ok((Answered::Opened(Ok(_)), JournalDisposition::Keep))
    ));
    host.settle_through_release("greet").unwrap();
    posted.recv_timeout(Duration::from_secs(3)).unwrap();

    let (client, peer) = UnixStream::pair().unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let peer = std::thread::spawn(move || {
        let mut reader = BufReader::new(peer);
        let mut attempts = vec![];
        loop {
            let mut line = vec![];
            if exact_session_host::read_reply(&mut reader, &mut line).unwrap() == 0 {
                return attempts;
            }
            attempts.push(line);
            writeln!(reader.get_mut(), "{{}}").unwrap();
        }
    });
    let listener = host.stream.replace(BufReader::new(client));
    let before = host.at;
    let journal = host.journal.len();
    let failure = host.carrier_notice().unwrap_err();
    let repeated = host.carrier_notice().unwrap_err();
    host.stream = listener;
    let attempts = peer.join().unwrap();
    host.set_carrier_wake(None);
    assert_eq!(attempts.len(), 2, "one delivery and one retry");
    assert_eq!(
        attempts[0], attempts[1],
        "the retry carries the same delivery"
    );
    assert!(
        failure.contains("failed 1 outstanding app call"),
        "{failure}"
    );
    assert!(
        failure.contains("invalid app-call response for deliver"),
        "{failure}"
    );
    assert_eq!(repeated, failure);
    assert_eq!(host.at, before);
    assert_eq!(host.journal.len(), journal);
    assert!(
        posted.try_recv().is_err(),
        "a terminal failure posted another wake"
    );
}

fn refuse_malformed_responses(host: &mut Ios, _scratch: &caltrain::Scratch) {
    use std::panic::{catch_unwind, AssertUnwindSafe};

    assert!(matches!(
        host.exchange(&Record::Open("/".into())),
        Ok(Answered::Opened(Ok(_)))
    ));
    let before = host.at;
    assert!(before.applied > 0);
    let both = json!({
        "seq": 1,
        "error": "an ambiguous envelope",
        "appCalls": AppCallExchange::<AppCallTurn>::default(),
        "at": {"applied": 999, "presented": 999},
    });
    let mut outcomes = vec![];
    for malformed in ["[]".into(), "{".into(), both.to_string()] {
        let (client, peer) = UnixStream::pair().unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let peer = std::thread::spawn(move || {
            let mut stream = BufReader::new(peer);
            let mut line = vec![];
            while exact_session_host::read_reply(&mut stream, &mut line).unwrap() != 0 {
                let wire: Value = serde_json::from_slice(&line).unwrap();
                assert_eq!(wire["seq"], 1);
                if writeln!(stream.get_mut(), "{malformed}").is_err() {
                    break;
                }
                line.clear();
            }
        });
        let listener = host.stream.replace(BufReader::new(client));
        let response = catch_unwind(AssertUnwindSafe(|| {
            host.call_exchange(AppCallRequest::Take)
        }));
        host.stream = listener;
        peer.join().unwrap();
        assert_eq!(host.at, before);
        outcomes.push(response.map(|r| r.err().map(|e| e.message)));
    }
    assert!(
        outcomes.iter().all(
            |r| matches!(r, Ok(Some(message)) if message.contains("invalid app-call response for take"))
        ),
        "{outcomes:?}"
    );
    assert_eq!(calls(host, None).released.len(), 1);
}

fn settle_uikit_tap(host: &mut Ios, _scratch: &caltrain::Scratch) {
    host.seed = "tap-app-call-from-uikit".into();
    host.restart(None).unwrap();
    assert!(matches!(
        host.send(Record::Open("/".into())).result,
        Ok(Answered::Opened(Ok(_)))
    ));
    shown(host, "next", "Station near Hello First");
    assert_eq!(inspect(host).calls.len(), 2);

    let until = Instant::now() + Duration::from_secs(2);
    loop {
        let first = host.exchange(&Record::Texts("first".into())).unwrap();
        if matches!(first, Answered::Texts(ref texts) if texts == &["Waiting"]) {
            break;
        }
        assert!(
            Instant::now() < until,
            "UIKit did not take the independent tap: {first:?}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let observed = host.send(Record::Texts("next".into()));
    assert!(
        matches!(observed.result, Ok(Answered::Texts(ref texts)) if texts == &["Station near Hello Replacement"]),
        "{observed:?}"
    );
}

fn adopt_pending_follow_up(host: &mut Ios, scratch: &caltrain::Scratch) {
    use exact_session_host::{Applied, HostedCalls, ReplayCheck, ReplayPoint, StagedStyle};
    use std::cell::Cell;

    #[cfg(debug_assertions)]
    let starts_before = scratch.1.count();
    let fixture = fixture_root().join("app");
    let built = exact_session::built_carrier()(&fixture).unwrap();
    let first = Cell::new(true);
    let marker = scratch.0.join("nearest-pending");
    let wrote = marker.clone();
    let starts = Box::new(move || {
        let mut command = built();
        if first.replace(false) {
            command.env("EXACT_TEST_HOLD_NEAREST", &wrote);
        }
        command
    });
    host.carrier = Some(carrier::Carrier::new(starts, scratch.1.clone()));

    let open = host.record_event(Record::Open("/".into()));
    assert!(
        matches!(
            open,
            Ok((Answered::Opened(Ok(_)), JournalDisposition::Keep))
        ),
        "{open:?}"
    );
    host.settle_through_release("nearest").unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while !marker.is_file() {
        assert!(
            Instant::now() < deadline,
            "the original carrier did not start nearest"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    shown(host, "next", "Finding nearest");
    let before = inspect(host);
    assert_eq!(before.calls.len(), 2);
    assert_eq!(before.calls[1].source, "nearest");
    assert_eq!(before.calls[1].settled, None);

    let outstanding = host.replay_point();

    let edit = Record::SetStyle {
        test_id: "replace".into(),
        property: "opacity".into(),
        value: "0.65".into(),
    };
    let source = fs::read(fixture.join("app.contract")).unwrap();
    let digest = exact_session_host::revision_of(&[], &source);
    let at = host.at;
    let refused = host.staged_style(
        edit.clone(),
        &digest,
        Box::new(|| Err("seeded style commit refusal".into())),
    );
    let Err((revision, error)) = refused else {
        panic!("the staged commit accepted its refusal seed");
    };
    assert_eq!(revision, at);
    assert!(
        error.message.contains("seeded style commit refusal"),
        "{error:?}"
    );
    assert_eq!(inspect(host).calls[1].settled, None);
    #[cfg(debug_assertions)]
    assert_eq!(
        scratch.1.count() - starts_before,
        1,
        "the refused candidate ran no carrier"
    );

    let edited = host.send(edit);
    assert!(
        matches!(edited.result, Ok(Answered::StyleSet(Applied::Replayed))),
        "{edited:?}"
    );
    let next = host.send(Record::Texts("next".into()));
    assert!(
        matches!(next.result, Ok(Answered::Texts(ref texts)) if texts == &["Station near Hello First"]),
        "{next:?}"
    );
    #[cfg(debug_assertions)]
    assert_eq!(
        scratch.1.count() - starts_before,
        2,
        "only the adopted host starts a fresh carrier"
    );
    assert_eq!(inspect(host).calls[1].settled.as_deref(), Some("answered"));

    let check = || ReplayCheck {
        reached: &|_, _| Ok(()),
        texts: &[],
    };
    let settled = host.replay_point();
    let (pid, at, candidate) = (host.pid, host.at, host.candidate_number);
    #[cfg(debug_assertions)]
    let starts = scratch.1.count();
    let refused = host.reopen(outstanding, check());
    assert!(
        matches!(&refused, Err(message) if message.contains("checkpoint has outstanding app calls")),
        "checkpoint taken with nearest pending: {:?}",
        refused.err()
    );
    assert_eq!(
        (host.pid, host.at, host.candidate_number),
        (pid, at, candidate)
    );
    assert_eq!(host.replay_point(), settled);

    let changed = ReplayPoint {
        events: outstanding.events,
        edits: outstanding.edits,
        ..settled
    };
    let refused = host.reopen(changed, check());
    assert!(
        matches!(&refused, Err(message) if message.contains("unrecorded outstanding app call") && message.contains("nearest")),
        "settled checkpoint with a leftover call in its candidate: {:?}",
        refused.err()
    );
    assert_eq!((host.pid, host.at), (pid, at));
    assert_eq!(host.replay_point(), settled);
    shown(host, "next", "Station near Hello First");
    #[cfg(debug_assertions)]
    assert_eq!(scratch.1.count(), starts);
}

fn relaunch_refuses_replies_to_reused_tickets(device: &str) {
    let fixture = staged_fixture("reply-relaunch");
    let app = fixture.0.join("app");
    fs::write(
        app.join("app.contract"),
        include_str!("../tests/support/reply-relaunch.contract"),
    )
    .unwrap();
    let scratch = caltrain::Scratch::new();
    let mut host = launch_fixture(&scratch, "reply-relaunch", &app, device);

    let http_work = |host: &mut Ios| {
        let Answered::Requests(work) = host.exchange(&Record::Requests).unwrap() else {
            panic!("the resident host must publish HTTP work");
        };
        work.into_iter()
            .map(|work| work.capability)
            .collect::<Vec<_>>()
    };
    let open = |host: &mut Ios| {
        // A raw listener exchange deliberately holds both answers at the carrier.
        assert!(matches!(
            host.exchange(&Record::Open("/".into())),
            Ok(Answered::Opened(Ok(_)))
        ));
        shown(host, "remote", "Waiting for HTTP");
        shown(host, "local", "Waiting for app");
        let [http] = http_work(host).try_into().expect("one HTTP request");
        let [call] = calls(host, None).released.try_into().expect("one app call");
        (http, call.capability)
    };
    let http_reply = |host: &mut Ios, capability: &CapabilityInfo, title: &str| {
        let Answered::Replied(verdict) = host
            .exchange(&Record::Reply {
                capability: capability.clone(),
                reply: Reply::Response {
                    status: 200,
                    headers: vec![],
                    body: serde_json::to_vec(&json!({"title": title})).unwrap(),
                },
            })
            .unwrap()
        else {
            panic!("the resident host must answer HTTP replies");
        };
        verdict
    };
    let (old_http, old_call) = open(&mut host);
    let old_pid = host.pid;
    assert!(matches!(
        host.send(Record::Relaunch).result,
        Ok(Answered::Relaunched)
    ));
    assert_ne!(host.pid, old_pid);
    assert_eq!(host.device.as_ref().unwrap().id, device);
    let (http, call) = open(&mut host);
    assert_eq!(old_http.generation, old_call.generation);
    assert_eq!(http.generation, call.generation);
    for (old, fresh) in [(&old_http, &http), (&old_call, &call)] {
        assert_ne!(old.session, fresh.session);
        assert_eq!(old.ticket, fresh.ticket);
        assert_eq!(old.owner, fresh.owner);
        assert_eq!(old.kind, fresh.kind);
        assert_ne!(old.generation, fresh.generation);
    }
    let before = host.at;
    let turns = inspect(&mut host).turns.len();
    assert_eq!(
        http_reply(&mut host, &old_http, "Old HTTP answer"),
        Verdict::UnknownCapability
    );
    let legacy = CapabilityInfo {
        owner: 0,
        generation: 1,
        ..http.clone()
    };
    assert_eq!(
        http_reply(&mut host, &legacy, "Legacy HTTP answer"),
        Verdict::OwnerGone
    );
    assert_eq!(
        calls(&mut host, Some((&old_call, answer("Old app answer")))).verdict,
        Some(Verdict::UnknownCapability)
    );
    // Relaunch also changes the session. Reuse its address to check generation alone.
    let stale_http = CapabilityInfo {
        session: http.session,
        ..old_http
    };
    let stale_call = CapabilityInfo {
        session: call.session,
        ..old_call
    };
    assert_eq!(
        http_reply(&mut host, &stale_http, "Stale HTTP answer"),
        Verdict::UnknownCapability
    );
    assert_eq!(
        calls(&mut host, Some((&stale_call, answer("Stale app answer")))).verdict,
        Some(Verdict::UnknownCapability)
    );
    shown(&mut host, "remote", "Waiting for HTTP");
    shown(&mut host, "local", "Waiting for app");
    assert_eq!(host.at, before);
    let held = inspect(&mut host);
    assert_eq!(held.turns.len(), turns);
    assert_eq!(held.calls.len(), 1);
    assert_eq!(held.calls[0].settled, None);
    assert_eq!(http_work(&mut host), [http.clone()]);

    assert_eq!(
        http_reply(&mut host, &http, "Fresh HTTP answer"),
        Verdict::Accepted
    );
    shown(&mut host, "remote", "Fresh HTTP answer");
    shown(&mut host, "local", "Waiting for app");
    assert!(http_work(&mut host).is_empty());
    assert_eq!(
        calls(&mut host, Some((&call, answer("Fresh app answer")))).verdict,
        Some(Verdict::Accepted)
    );
    shown(&mut host, "local", "Fresh app answer");
    assert_eq!(inspect(&mut host).turns.len(), turns + 2);
    assert!(matches!(
        host.send(Record::Close).result,
        Ok(Answered::Closed)
    ));
}
