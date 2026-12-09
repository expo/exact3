use super::*;
use exact_session_host::{InPlaceStyle, ReplayHost, SourceSplice, Through, Verdict};
use std::{io::Read, os::unix::net::UnixStream, time::Instant};

#[derive(Clone, Copy, Debug)]
enum AfterSecure {
    Succeed,
    SettlementFails,
    ObservationFails,
    RecoveryPending,
    ReplaySecure,
    ReplayOmit,
}

#[derive(Clone)]
struct Typing {
    about: About,
    display: String,
    relaunches: Arc<AtomicUsize>,
    replaying: bool,
    ready_calls: Arc<AtomicUsize>,
    replayed: Arc<AtomicUsize>,
    discard_secure_disposition: bool,
    after_secure: AfterSecure,
    observation_fails: bool,
}

impl Typing {
    fn is_secure(&self, test_id: &str) -> bool {
        test_id == "secure"
            || (test_id == "reclassified"
                && matches!(self.after_secure, AfterSecure::ReplaySecure)
                && self.replaying)
    }

    fn answer(&mut self, record: Record) -> Answer {
        let result = match record {
            Record::Open(url) => Answered::Opened(Ok(url)),
            Record::Url if std::mem::take(&mut self.observation_fails) => {
                return Answer {
                    at: Revisions::default(),
                    result: Err(Box::new(Diagnostic::new(
                        ids::SESSION_REFUSED,
                        OBSERVATION_ERROR,
                    ))),
                };
            }
            Record::Url => Answered::Url("/".into()),
            Record::Requests => Answered::Requests(vec![]),
            Record::Cancelled => Answered::Cancelled(vec![]),
            Record::Relaunch => {
                self.relaunches.fetch_add(1, Relaxed);
                self.replaying = true;
                self.display.clear();
                Answered::Relaunched
            }
            Record::Type { test_id, .. } if test_id == "abort" => {
                let (mut carrier, peer) = UnixStream::pair().unwrap();
                drop(peer);
                let error = carrier.read_exact(&mut [0]).unwrap_err();
                assert_eq!(error.kind(), std::io::ErrorKind::UnexpectedEof);
                return Answer {
                    at: Revisions::default(),
                    result: Err(Box::new(Diagnostic::new(
                        ids::SESSION_REFUSED,
                        "the carrier transport ended before accepting the input",
                    ))),
                };
            }
            Record::Type { test_id, .. } if test_id == "refuse" => input(Verdict::CommitRefused),
            Record::Type { test_id, .. } if test_id == "drop" => input(Verdict::Dropped),
            Record::Type { test_id, text } => {
                self.display = if self.is_secure(&test_id) {
                    "Masked".into()
                } else {
                    text
                };
                input(Verdict::Accepted)
            }
            Record::Press(_) => {
                self.display.push('!');
                input(Verdict::Accepted)
            }
            Record::SetStyle { .. } => {
                self.display.push_str(" styled");
                self.observation_fails = true;
                Answered::StyleSet(exact_session_host::Applied::Kept)
            }
            Record::Texts(_) => Answered::Texts(vec![self.display.clone()]),
            Record::Close => Answered::Closed,
            _ => panic!("unexpected carrier record"),
        };
        Answer {
            at: Revisions::default(),
            result: Ok(result),
        }
    }
}

impl Host for Typing {
    fn about(&self) -> &About {
        &self.about
    }

    fn send(&mut self, record: Record) -> Answer {
        self.send_journaled(record).answer
    }

    fn send_journaled(&mut self, record: Record) -> JournalReceipt {
        if self.replaying && matches!(record, Record::Open(_) | Record::Type { .. }) {
            self.replayed.fetch_add(1, Relaxed);
        }
        let disposition = match &record {
            Record::Type { test_id, .. } => match test_id.as_str() {
                "reclassified"
                    if matches!(self.after_secure, AfterSecure::ReplayOmit) && self.replaying =>
                {
                    JournalDisposition::Omit
                }
                id if self.is_secure(id) && !self.discard_secure_disposition => {
                    JournalDisposition::SecureType
                }
                "refuse" | "drop" | "abort" => JournalDisposition::Omit,
                _ => JournalDisposition::Keep,
            },
            _ => JournalDisposition::Keep,
        };
        let mut answer = self.answer(record);
        let accepted = matches!(
            answer.result,
            Ok(Answered::Input {
                verdict: Verdict::Accepted,
                ..
            })
        );
        if accepted && disposition == JournalDisposition::SecureType {
            match self.after_secure {
                AfterSecure::Succeed
                | AfterSecure::RecoveryPending
                | AfterSecure::ReplaySecure
                | AfterSecure::ReplayOmit => {}
                AfterSecure::SettlementFails => {
                    answer.result = Err(Box::new(Diagnostic::new(
                        ids::SESSION_REFUSED,
                        "the carrier could not settle a call after accepting the input",
                    )));
                }
                AfterSecure::ObservationFails => self.observation_fails = true,
            }
        }
        JournalReceipt {
            answer,
            disposition,
        }
    }
}

impl StagedStyle for Typing {
    fn staged_style(
        &mut self,
        _: Record,
        _: &str,
        _: Box<dyn FnOnce() -> Result<(), String> + '_>,
    ) -> Result<StyleAccepted, (Revisions, Box<Diagnostic>)> {
        panic!("the typing fixture stages no edits")
    }
}

impl InPlaceStyle for Typing {
    fn edit_holder(&self) -> &exact_session_host::lease::Holder {
        unreachable!()
    }

    fn send_style(&mut self, _: Record, _: CheckedStyle<'_>) -> Answer {
        unreachable!()
    }

    fn send_token(&mut self, _: Record, _: CheckedToken<'_>) -> Answer {
        unreachable!()
    }

    fn send_inverse(&mut self, _: Record, _: &SourceSplice) -> Answer {
        unreachable!()
    }

    fn ready(&mut self) -> Result<(), String> {
        self.ready_calls.fetch_add(1, Relaxed);
        if matches!(self.after_secure, AfterSecure::RecoveryPending) && self.display == "Masked" {
            self.display = "Reloading".into();
            return Err("the carrier has recovery pending".into());
        }
        Ok(())
    }

    fn decide_edit(&mut self, _: bool) -> Result<Option<Revisions>, String> {
        unreachable!()
    }

    fn position(&mut self, _: bool) -> Result<Reopened, String> {
        unreachable!()
    }

    fn replay_checkpoint(&mut self, replay: &mut ReplayHost<'_>) -> Result<(), String> {
        let mut candidate = self.clone();
        assert!(matches!(
            candidate.send(Record::Relaunch).result,
            Ok(Answered::Relaunched)
        ));
        replay(&mut candidate)?;
        *self = candidate;
        Ok(())
    }

    fn replay_style_at(&mut self, _: Record, _: &Place) -> Answer {
        unreachable!()
    }
}

impl ScopedStyle for Typing {
    fn calls(&mut self) -> &mut dyn HostedCalls {
        self
    }
}

impl HostedCalls for Typing {
    fn replay_point(&self) -> ReplayPoint {
        ReplayPoint {
            events: 0,
            edits: 0,
            answer: 0,
            pending_calls: false,
        }
    }

    fn observe(&mut self) -> Result<Reopened, String> {
        if std::mem::take(&mut self.observation_fails) {
            return Err(OBSERVATION_ERROR.into());
        }
        Ok(Reopened {
            at: Revisions::default(),
            url: "/".into(),
            work: vec![],
        })
    }

    fn reopen(&mut self, _: ReplayPoint, _: ReplayCheck<'_>) -> Result<Reopened, String> {
        panic!("a checkpoint crossing the secure marker entered the scoped candidate")
    }

    fn set_wake(&mut self, _: Option<HostWake>) {}

    fn wake(&mut self) -> Result<(), String> {
        Ok(())
    }
}

fn input(verdict: Verdict) -> Answered {
    Answered::Input {
        verdict,
        through: Through::Engine("typing fixture".into()),
    }
}

const OBSERVATION_ERROR: &str = "the observation transport ended after acceptance";

const SAMPLE: &str = "sample-outer-journal-8642";

fn typing(id: &str, text: &str) -> Record {
    Record::Type {
        test_id: id.into(),
        text: text.into(),
    }
}

#[derive(Clone, Copy, Debug)]
enum Form {
    Plain,
    InPlace,
    Staged,
    Scoped,
}

fn typing_session(
    relaunches: Arc<AtomicUsize>,
    discard_secure_disposition: bool,
    form: Form,
    after_secure: AfterSecure,
) -> Running {
    typing_session_with_counts(
        relaunches,
        Arc::default(),
        Arc::default(),
        discard_secure_disposition,
        form,
        after_secure,
    )
}

fn typing_session_with_counts(
    relaunches: Arc<AtomicUsize>,
    ready_calls: Arc<AtomicUsize>,
    replayed: Arc<AtomicUsize>,
    discard_secure_disposition: bool,
    form: Form,
    after_secure: AfterSecure,
) -> Running {
    let launch = move || {
        Box::new(Typing {
            about: Staged::new().about,
            display: String::new(),
            relaunches: relaunches.clone(),
            replaying: false,
            ready_calls: ready_calls.clone(),
            replayed: replayed.clone(),
            discard_secure_disposition,
            after_secure,
            observation_fails: false,
        })
    };
    let hosts = Hosts::default();
    let hosts = match form {
        Form::Plain => hosts.carrier("staged", Arc::new(move |_, _| Ok(launch()))),
        Form::InPlace => {
            hosts.carrier_with_in_place_style("staged", Arc::new(move |_, _| Ok(launch())))
        }
        Form::Staged | Form::Scoped => hosts.carrier_with_staged_style(
            "staged",
            Arc::new(move |_, _| {
                let host = launch();
                Ok(match form {
                    Form::Scoped => Launched::Scoped(host),
                    _ => host.into(),
                })
            }),
        ),
    };
    let dir = std::env::temp_dir().join(format!("ex3-secure-journal-{}", std::process::id()));
    Running::new(hosts, &dir, None, None)
}

fn check_secure_journal(
    prefix_types: usize,
    discard_secure_disposition: bool,
    form: Form,
) -> Result<(), &'static str> {
    let relaunches = Arc::new(AtomicUsize::new(0));
    let mut running = typing_session(
        relaunches.clone(),
        discard_secure_disposition,
        form,
        AfterSecure::Succeed,
    );
    let verdict_is = |answer: Answer, expected: Verdict| {
        assert!(
            matches!(answer.result, Ok(Answered::Input { verdict, .. }) if verdict == expected)
        );
    };
    let visible = |running: &mut Running, expected: &str| {
        assert!(
            matches!(record(running, Record::Texts("status".into())).result,
            Ok(Answered::Texts(texts)) if texts == [expected])
        );
    };
    assert!(matches!(
        record(&mut running, Record::Open("/".into())).result,
        Ok(Answered::Opened(Ok(_)))
    ));
    for _ in 0..prefix_types {
        verdict_is(
            record(&mut running, typing("plain", "Ordinary")),
            Verdict::Accepted,
        );
    }
    let plain = running.checkpoint("staged");
    assert!(matches!(running.held["staged"].journal.last(),
        Some(Sent::Record(Record::Type { text, .. })) if text == "Ordinary"));
    running.reopen("staged", &plain).unwrap();
    visible(&mut running, "Ordinary");

    verdict_is(
        record(&mut running, typing("secure", SAMPLE)),
        Verdict::Accepted,
    );
    let secure = running.checkpoint("staged");
    let (index, digest) = api::parse_checkpoint(&plain).unwrap();
    let journal = &running.held["staged"].journal;
    let snapshot = format!("{journal:?}");
    let stored = running.check_host_journal("staged", index as usize, SAMPLE);
    let same_journal = |running: &Running| {
        assert_eq!(format!("{:?}", running.held["staged"].journal), snapshot);
    };
    let input = journal.last().unwrap().digest_input();
    let started = Instant::now();
    let reopened = running.reopen("staged", &secure);
    let attempts = relaunches.load(Relaxed) - 1;
    println!(
        "prefix {index}, digest input {} bytes: secure reopen dispatched {attempts} relaunches in {:?}",
        input.len(),
        started.elapsed()
    );
    if stored == Err("the outer journal retained the typed sample") {
        assert!(reopened.is_ok());
        assert_eq!(attempts, 1);
    }
    stored?;
    assert_eq!(input.as_bytes(), b"SecureType");
    assert_eq!(
        secure,
        api::checkpoint(index + 1, crate::digest(digest, b"SecureType"))
    );
    let refuse = reopened.unwrap_err();
    assert_eq!(refuse.code, Code::NotReproduced);
    assert!(refuse.message.contains(&format!("event {index}")));
    assert_eq!(attempts, 0);
    assert_eq!(running.checkpoint("staged"), secure);
    same_journal(&running);
    visible(&mut running, "Masked");

    for (id, verdict) in [
        ("refuse", Verdict::CommitRefused),
        ("drop", Verdict::Dropped),
    ] {
        verdict_is(record(&mut running, typing(id, SAMPLE)), verdict);
        assert_eq!(running.checkpoint("staged"), secure);
        same_journal(&running);
        visible(&mut running, "Masked");
    }
    assert!(record(&mut running, typing("abort", SAMPLE))
        .result
        .is_err());
    assert_eq!(running.checkpoint("staged"), secure);
    same_journal(&running);
    visible(&mut running, "Masked");
    verdict_is(
        record(&mut running, Record::Press("continue".into())),
        Verdict::Accepted,
    );
    visible(&mut running, "Masked!");
    verdict_is(
        record(&mut running, typing("secure", SAMPLE)),
        Verdict::Accepted,
    );
    let later = running.checkpoint("staged");
    let refusal = running.reopen("staged", &later).unwrap_err();
    assert_eq!(refusal.code, Code::NotReproduced);
    assert!(refusal.message.contains(&format!("event {index}")));
    assert_eq!(running.checkpoint("staged"), later);
    assert_eq!(relaunches.load(Relaxed), 1);

    running.reopen("staged", &plain).unwrap();
    visible(&mut running, "Ordinary");
    record(&mut running, Record::Press("continue".into()))
        .result
        .unwrap();
    let after_press = running.checkpoint("staged");
    running.reopen("staged", &after_press).unwrap();
    visible(&mut running, "Ordinary!");
    Ok(())
}

#[test]
fn outer_journal_omits_a_secure_type_record() {
    for prefix_types in [1, 15] {
        assert_eq!(
            check_secure_journal(prefix_types, false, Form::Staged),
            Ok(())
        );
    }
}

#[test]
fn seeded_lost_disposition_exposes_a_secure_journal_record() {
    for form in [Form::Staged, Form::Plain, Form::InPlace] {
        for prefix_types in [1, 15] {
            assert_eq!(
                check_secure_journal(prefix_types, true, form),
                Err("the outer journal retained the typed sample"),
                "{form:?}"
            );
        }
    }
}

#[test]
fn plain_carrier_keeps_the_secure_disposition() {
    for prefix_types in [1, 15] {
        assert_eq!(
            check_secure_journal(prefix_types, false, Form::Plain),
            Ok(())
        );
    }
}

#[test]
fn in_place_carrier_keeps_the_secure_disposition() {
    for prefix_types in [1, 15] {
        assert_eq!(
            check_secure_journal(prefix_types, false, Form::InPlace),
            Ok(())
        );
    }
}

#[test]
fn scoped_reopen_refuses_before_the_candidate() {
    for prefix in [2, 16] {
        let relaunches = Arc::new(AtomicUsize::new(0));
        let mut running = typing_session(
            relaunches.clone(),
            false,
            Form::Scoped,
            AfterSecure::Succeed,
        );
        assert!(matches!(
            record(&mut running, Record::Open("/".into())).result,
            Ok(Answered::Opened(Ok(_)))
        ));
        for _ in 1..prefix {
            assert!(matches!(
                record(&mut running, typing("plain", "Ordinary")).result,
                Ok(Answered::Input {
                    verdict: Verdict::Accepted,
                    ..
                })
            ));
        }
        assert!(matches!(
            record(&mut running, typing("secure", SAMPLE)).result,
            Ok(Answered::Input {
                verdict: Verdict::Accepted,
                ..
            })
        ));
        let checkpoint = running.checkpoint("staged");
        let started = Instant::now();
        let refusal = running.reopen("staged", &checkpoint).unwrap_err();
        assert_eq!(refusal.code, Code::NotReproduced);
        assert!(refusal.message.contains(&format!("event {prefix}")));
        assert_eq!(running.checkpoint("staged"), checkpoint);
        assert_eq!(relaunches.load(Relaxed), 0);
        println!(
            "scoped prefix {prefix}: secure reopen dispatched 0 candidates in {:?}",
            started.elapsed()
        );
    }
}

fn check_failed_after_acceptance(form: Form, window: AfterSecure, prefix: usize) {
    let relaunches = Arc::new(AtomicUsize::new(0));
    let mut running = typing_session(relaunches.clone(), false, form, window);
    assert!(matches!(
        record(&mut running, Record::Open("/".into())).result,
        Ok(Answered::Opened(Ok(_)))
    ));
    for _ in 1..prefix {
        let answer = record(&mut running, typing("plain", "Ordinary"));
        assert!(matches!(
            answer.result,
            Ok(Answered::Input {
                verdict: Verdict::Accepted,
                ..
            })
        ));
    }
    let before = running.checkpoint("staged");
    let (index, digest) = api::parse_checkpoint(&before).unwrap();
    assert_eq!(index as usize, prefix);
    let result = running.record(
        "staged",
        serde_json::to_value(typing("secure", SAMPLE)).unwrap(),
    );
    match window {
        AfterSecure::SettlementFails => {
            let Ok(Said::Host(answer)) = result else {
                panic!("expected the carrier's settlement diagnostic");
            };
            let error = serde_json::from_value::<Answer>(answer)
                .unwrap()
                .result
                .unwrap_err();
            assert_eq!(
                error.message,
                "the carrier could not settle a call after accepting the input"
            );
        }
        AfterSecure::ObservationFails => assert_eq!(
            result.unwrap_err().message,
            match form {
                Form::Scoped => OBSERVATION_ERROR,
                _ => "the host did not answer its URL and requests",
            }
        ),
        AfterSecure::Succeed
        | AfterSecure::RecoveryPending
        | AfterSecure::ReplaySecure
        | AfterSecure::ReplayOmit => {
            unreachable!()
        }
    }
    assert!(matches!(
        record(&mut running, Record::Texts("status".into())).result,
        Ok(Answered::Texts(texts)) if texts == ["Masked"]
    ));
    let checkpoint = running.checkpoint("staged");
    assert_eq!(
        checkpoint,
        api::checkpoint(index + 1, crate::digest(digest, b"SecureType")),
        "the accepted secure type must advance the checkpoint even when its call fails"
    );
    running
        .check_host_journal("staged", prefix, SAMPLE)
        .unwrap();
    let digest_bytes = running.held["staged"].journal[prefix].digest_input().len();
    assert_eq!(digest_bytes, 10);
    let start = Instant::now();
    let refusal = running.reopen("staged", &checkpoint).unwrap_err();
    assert_eq!(refusal.code, Code::NotReproduced);
    assert!(refusal.message.contains(&format!("event {index}")));
    assert_eq!(relaunches.load(Relaxed), 0);
    assert_eq!(running.checkpoint("staged"), checkpoint);
    println!("{form:?} {window:?}, prefix {prefix}: {digest_bytes} digest bytes and no replay dispatch in {:?}", start.elapsed());
}

#[test]
fn secure_type_keeps_its_barrier_after_settlement_fails() {
    for form in [Form::Plain, Form::InPlace, Form::Staged, Form::Scoped] {
        for prefix in [2, 16] {
            check_failed_after_acceptance(form, AfterSecure::SettlementFails, prefix);
        }
    }
}

#[test]
fn secure_type_keeps_its_barrier_after_observation_fails() {
    for form in [Form::Plain, Form::InPlace, Form::Staged, Form::Scoped] {
        for prefix in [2, 16] {
            check_failed_after_acceptance(form, AfterSecure::ObservationFails, prefix);
        }
    }
}

#[test]
fn seeded_secure_marker_retains_typed_sample() {
    let relaunches = Arc::new(AtomicUsize::new(0));
    for (prefix, clears_at_reopen) in [2, 16]
        .into_iter()
        .flat_map(|prefix| [false, true].map(|clears_at_reopen| (prefix, clears_at_reopen)))
    {
        let mut running = typing_session(
            relaunches.clone(),
            false,
            Form::Staged,
            AfterSecure::Succeed,
        );
        record(&mut running, Record::Open("/".into()));
        for _ in 1..prefix {
            record(&mut running, typing("plain", "Ordinary"));
        }
        let plain = running.checkpoint("staged");
        let (index, digest) = api::parse_checkpoint(&plain).unwrap();
        record(&mut running, typing("secure", SAMPLE));
        let retained =
            |running: &Running| running.check_host_journal("staged", index as usize, SAMPLE);
        assert_eq!(retained(&running), Ok(()));

        let entry = running
            .held
            .get_mut("staged")
            .unwrap()
            .journal
            .last_mut()
            .unwrap();
        *entry = Sent::SeededSecureType(typing("secure", SAMPLE));
        assert!(
            matches!(entry, Sent::SeededSecureType(Record::Type { text, .. }) if text == SAMPLE)
        );
        assert_eq!(entry.digest_input().as_bytes(), b"SecureType");
        let leaked = Err("the outer journal retained the typed sample");
        assert_eq!(retained(&running), leaked);

        let secure = running.checkpoint("staged");
        assert_eq!(
            secure,
            api::checkpoint(index + 1, crate::digest(digest, b"SecureType"))
        );
        if clears_at_reopen {
            running.held.get_mut("staged").unwrap().journal[index as usize] = Sent::SecureType;
        }
        let attempts = relaunches.load(Relaxed);
        let refusal = running.reopen("staged", &secure).unwrap_err();
        assert_eq!(refusal.code, Code::NotReproduced);
        assert!(refusal.message.contains(&format!("event {index}")));
        assert_eq!(relaunches.load(Relaxed), attempts);
        assert_eq!(
            retained(&running),
            if clears_at_reopen { Ok(()) } else { leaked }
        );
        running.reopen("staged", &plain).unwrap();
    }
}

fn hold_secure_checkpoint(running: &mut Running, prefix: usize) -> String {
    assert!(matches!(
        record(running, Record::Open("/".into())).result,
        Ok(Answered::Opened(Ok(_)))
    ));
    for _ in 1..prefix {
        assert!(matches!(
            record(running, typing("plain", "Ordinary")).result,
            Ok(Answered::Input {
                verdict: Verdict::Accepted,
                ..
            })
        ));
    }
    assert!(matches!(
        record(running, typing("secure", SAMPLE)).result,
        Ok(Answered::Input {
            verdict: Verdict::Accepted,
            ..
        })
    ));
    running
        .check_host_journal("staged", prefix, SAMPLE)
        .unwrap();
    running.checkpoint("staged")
}

fn assert_secure_checkpoint_preserved(running: &mut Running, checkpoint: &str) {
    let answer = running
        .held
        .get_mut("staged")
        .unwrap()
        .host
        .send(Record::Texts("status".into()));
    assert!(matches!(answer.result, Ok(Answered::Texts(texts)) if texts == ["Masked"]));
    assert_eq!(running.checkpoint("staged"), checkpoint);
}

#[test]
fn plain_style_refuses_before_dispatch_when_rollback_crosses_a_secure_marker() {
    let dir = std::env::temp_dir().join(format!("ex-style-secure-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("app.contract");
    let source = "component App\n  view\n    column padding=12 testId=\"sample\"\n";
    std::fs::write(&path, source).unwrap();
    for prefix in [2, 16] {
        let relaunches = Arc::new(AtomicUsize::new(0));
        let ready_calls = Arc::new(AtomicUsize::new(0));
        let mut running = typing_session_with_counts(
            relaunches.clone(),
            ready_calls.clone(),
            Arc::default(),
            false,
            Form::Plain,
            AfterSecure::Succeed,
        );
        running.app = Some(path.clone());
        let checkpoint = hold_secure_checkpoint(&mut running, prefix);
        let start = Instant::now();
        let result = running.edit_style(
            "staged",
            Some("sample".into()),
            "padding".into(),
            "16".into(),
            None,
            None,
        );
        assert_eq!(
            (relaunches.load(Relaxed), ready_calls.load(Relaxed)),
            (0, 0),
            "{result:?}"
        );
        let refusal = result.unwrap_err();
        assert_eq!(refusal.code, Code::EditRefused);
        assert!(
            refusal.message.contains("rollback")
                && refusal.message.contains(&format!("event {prefix}")),
            "{refusal:?}"
        );
        assert_secure_checkpoint_preserved(&mut running, &checkpoint);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), source);

        let held = running.held.get_mut("staged").unwrap();
        let refusal = held.reopen_by_records(prefix + 1).unwrap_err();
        assert!(refusal.contains(&format!("event {prefix}")), "{refusal}");
        assert_eq!(relaunches.load(Relaxed), 0);
        assert_secure_checkpoint_preserved(&mut running, &checkpoint);
        println!("plain prefix {prefix}: style and direct replay dispatched 0 relaunches and 0 ready calls in {:?}", start.elapsed());
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn in_place_reopen_refuses_a_secure_checkpoint_before_ready() {
    for prefix in [2, 16] {
        let relaunches = Arc::new(AtomicUsize::new(0));
        let ready_calls = Arc::new(AtomicUsize::new(0));
        let mut running = typing_session_with_counts(
            relaunches.clone(),
            ready_calls.clone(),
            Arc::default(),
            false,
            Form::InPlace,
            AfterSecure::RecoveryPending,
        );
        let checkpoint = hold_secure_checkpoint(&mut running, prefix);
        let before = ready_calls.load(Relaxed);
        let start = Instant::now();
        let refusal = running.reopen("staged", &checkpoint).unwrap_err();
        assert_eq!(
            (relaunches.load(Relaxed), ready_calls.load(Relaxed) - before),
            (0, 0),
            "{refusal:?}"
        );
        assert_eq!(refusal.code, Code::NotReproduced);
        assert!(refusal.message.contains(&format!("event {prefix}")));
        assert_secure_checkpoint_preserved(&mut running, &checkpoint);
        println!(
            "in-place prefix {prefix}: reopen dispatched 0 relaunches and 0 ready calls in {:?}",
            start.elapsed()
        );
    }
}

#[test]
fn successful_replay_cannot_keep_clear_input_reclassified_as_secure() {
    for form in [Form::Plain, Form::InPlace] {
        for (seed, expected) in [
            (AfterSecure::ReplaySecure, JournalDisposition::SecureType),
            (AfterSecure::ReplayOmit, JournalDisposition::Omit),
        ] {
            for index in [2, 16] {
                let relaunches = Arc::new(AtomicUsize::new(0));
                let replayed = Arc::new(AtomicUsize::new(0));
                let mut running = typing_session_with_counts(
                    relaunches.clone(),
                    Arc::default(),
                    replayed.clone(),
                    false,
                    form,
                    seed,
                );
                record(&mut running, Record::Open("/".into()))
                    .result
                    .unwrap();
                for _ in 1..index {
                    record(&mut running, typing("plain", "Ordinary"))
                        .result
                        .unwrap();
                }
                record(&mut running, typing("reclassified", SAMPLE))
                    .result
                    .unwrap();
                record(&mut running, typing("plain", "Following"))
                    .result
                    .unwrap();
                let latest = running.checkpoint("staged");
                let held = &running.held["staged"];
                let journal = format!("{:?}", held.journal);
                let checkpoints: Vec<_> = (0..=held.journal.len())
                    .map(|n| held.checkpoint(n))
                    .collect();
                assert_eq!(
                    running.check_host_journal("staged", index, SAMPLE),
                    Err("the outer journal retained the typed sample")
                );

                let start = Instant::now();
                let refusal = running.reopen("staged", &latest).unwrap_err();
                assert_eq!(refusal.code, Code::NotReproduced);
                assert_eq!(
                    refusal.message,
                    format!("replay event {index} changed journal disposition from Keep to {expected:?}")
                );
                assert_eq!(relaunches.load(Relaxed), 1);
                assert_eq!(replayed.load(Relaxed), index + 1);
                assert_eq!(running.checkpoint("staged"), latest);
                let shown = record(&mut running, Record::Texts("status".into()));
                assert!(
                    matches!(&shown.result, Ok(Answered::Texts(texts)) if texts == &["Following"]),
                    "{form:?} live text after refused replay: {shown:?}"
                );
                let held = &running.held["staged"];
                assert_eq!(format!("{:?}", held.journal), journal);
                for (n, checkpoint) in checkpoints.iter().enumerate() {
                    assert_eq!(&held.checkpoint(n), checkpoint);
                }
                println!(
                    "{form:?}: {expected:?} refused at event {index} after one relaunch and {} replayed events in {:?}",
                    replayed.load(Relaxed),
                    start.elapsed()
                );
            }
        }
    }
}

const JOURNAL_APP: &str = r#"routes nav
  home "/"
component App
  state ordinary = ""
  state password = ""
  state revealed = false
  state guard = 0
  action keepOrdinary(value: string)
    ordinary = value
  action keepPassword(value: string)
    password = value
    revealed = true
    guard = 1 / (value == "abort-input" ? 0 : 1)
  view
    column
      input value=ordinary input=keepOrdinary testId="plain" aria-label="Plain"
      input type=(revealed ? "text" : "password") value=password input=keepPassword testId="secure" aria-label="Password"
      text ordinary testId="ordinary"
      text (revealed ? "Revealed" : "Masked") testId="status"
"#;

struct CountedCarrier {
    carrier: Box<dyn Host>,
    relaunches: Arc<AtomicUsize>,
    keep_types: bool,
}

impl Host for CountedCarrier {
    fn about(&self) -> &About {
        self.carrier.about()
    }

    fn send(&mut self, record: Record) -> Answer {
        self.send_journaled(record).answer
    }

    fn send_journaled(&mut self, record: Record) -> JournalReceipt {
        if record == Record::Relaunch {
            self.relaunches.fetch_add(1, Relaxed);
        }
        let mut receipt = self.carrier.send_journaled(record);
        if self.keep_types && receipt.disposition == JournalDisposition::SecureType {
            receipt.disposition = JournalDisposition::Keep;
        }
        receipt
    }
}

fn check_real_carrier(
    name: &'static str,
    prefix: usize,
    keep_types: bool,
    launch: fn(&Path, &Path) -> Result<Box<dyn Host>, String>,
) -> Result<(), &'static str> {
    let root = std::env::temp_dir().join(format!(
        "ex-journal-{}-{name}-{prefix}-{keep_types}",
        std::process::id()
    ));
    let app = root.join("app");
    std::fs::create_dir_all(&app).unwrap();
    std::fs::write(app.join("app.contract"), JOURNAL_APP).unwrap();
    std::fs::write(
        app.join("app.json"),
        r#"{"name":"Journal","app":{"id":"test.journal","name":"Journal"}}"#,
    )
    .unwrap();
    let relaunches = Arc::new(AtomicUsize::new(0));
    let counter = relaunches.clone();
    let hosts = Hosts::default().carrier(
        name,
        Arc::new(move |app, dir| {
            Ok(Box::new(CountedCarrier {
                carrier: launch(app, dir)?,
                relaunches: counter.clone(),
                keep_types,
            }))
        }),
    );
    let host_dir = root.join("hosts");
    std::fs::create_dir_all(&host_dir).unwrap();
    let mut running = Running::new(hosts, &host_dir, Some(&app), None);
    let send = |running: &mut Running, record: Record| {
        let Said::Host(answer) = running
            .record(name, serde_json::to_value(record).unwrap())
            .unwrap()
        else {
            panic!("expected a host record");
        };
        serde_json::from_value::<Answer>(answer).unwrap().result
    };
    let accepted = |answer| {
        assert!(
            matches!(
                answer,
                Ok(Answered::Input {
                    verdict: Verdict::Accepted,
                    ..
                })
            ),
            "{answer:?}"
        );
    };
    let visible = |running: &mut Running, id: &str, expected: &str| {
        let answer = send(running, Record::Texts(id.into()));
        assert!(
            matches!(&answer, Ok(Answered::Texts(texts)) if texts == &[expected]),
            "{answer:?}"
        );
    };

    assert!(matches!(
        send(&mut running, Record::Open("/".into())),
        Ok(Answered::Opened(Ok(_)))
    ));
    let untyped = running.checkpoint(name);
    for step in 1..prefix {
        accepted(send(
            &mut running,
            typing("plain", &format!("ordinary-{step}")),
        ));
    }
    let plain = running.checkpoint(name);
    let (index, digest) = api::parse_checkpoint(&plain).unwrap();
    assert_eq!(index as usize, prefix);
    assert!(matches!(
        running.held[name].journal.last(),
        Some(Sent::Record(Record::Type { test_id, .. })) if test_id == "plain"
    ));
    running.reopen(name, &plain).unwrap();
    assert_eq!(relaunches.load(Relaxed), 1);
    visible(
        &mut running,
        "ordinary",
        &format!("ordinary-{}", prefix - 1),
    );
    visible(&mut running, "status", "Masked");

    let aborted = send(&mut running, typing("secure", "abort-input"));
    assert!(
        matches!(
            aborted,
            Ok(Answered::Input {
                verdict: Verdict::CommitRefused,
                ..
            })
        ),
        "{aborted:?}"
    );
    assert_eq!(running.checkpoint(name), plain);
    visible(&mut running, "status", "Masked");

    let start = Instant::now();
    accepted(send(&mut running, typing("secure", SAMPLE)));
    let capture = start.elapsed();
    let secure = running.checkpoint(name);
    visible(&mut running, "status", "Revealed");
    let stored = running.check_host_journal(name, prefix, SAMPLE);
    if stored.is_ok() {
        let held = &running.held[name];
        let journal = format!("{:?}", held.journal);
        let digest_input = held.journal[prefix].digest_input();
        assert_eq!(digest_input.as_bytes(), b"SecureType");
        assert!(held
            .journal
            .iter()
            .all(|entry| !entry.digest_input().contains(SAMPLE)));
        assert_eq!(
            secure,
            api::checkpoint(index + 1, crate::digest(digest, b"SecureType"))
        );
        let start = Instant::now();
        let refusal = running.reopen(name, &secure).unwrap_err();
        let reopen = start.elapsed();
        assert_eq!(refusal.code, Code::NotReproduced);
        assert!(refusal.message.contains(&format!("event {index}")));
        assert_eq!(relaunches.load(Relaxed), 1);
        assert_eq!(running.checkpoint(name), secure);
        assert_eq!(format!("{:?}", running.held[name].journal), journal);
        visible(&mut running, "status", "Revealed");
        visible(
            &mut running,
            "ordinary",
            &format!("ordinary-{}", prefix - 1),
        );
        assert!(send(&mut running, typing("missing", SAMPLE)).is_err());
        assert_eq!(running.checkpoint(name), secure);
        assert_eq!(format!("{:?}", running.held[name].journal), journal);
        if name == "engine" {
            let capture = host_dir.join("engine/app/app.contract");
            let refusal = running
                .held
                .get_mut(name)
                .unwrap()
                .host
                .send(Record::SetStyle {
                    test_id: "status".into(),
                    property: "opacity".into(),
                    value: "0.5".into(),
                })
                .result
                .unwrap_err();
            assert!(refusal
                .message
                .contains(&format!("event {index} is secure field input")));
            assert_eq!(std::fs::read_to_string(capture).unwrap(), JOURNAL_APP);
            visible(&mut running, "status", "Revealed");
        }
        println!(
            "{name} event {index}: capture {capture:?}, {} digest bytes, secure reopen {reopen:?}, 0 relaunches",
            digest_input.len()
        );
        accepted(send(&mut running, typing("secure", "now-plain")));
        assert!(matches!(
            running.held[name].journal.last(),
            Some(Sent::Record(Record::Type { text, .. })) if text == "now-plain"
        ));
        running.reopen(name, &plain).unwrap();
        visible(&mut running, "status", "Masked");
        running.reopen(name, &untyped).unwrap();
        visible(&mut running, "status", "Masked");
    }
    assert!(matches!(
        running.record(name, serde_json::to_value(Record::Close).unwrap()),
        Ok(Said::Closed(_))
    ));
    std::fs::remove_dir_all(root).unwrap();
    stored
}

fn launch_web(app: &Path, dir: &Path) -> Result<Box<dyn Host>, String> {
    Ok(Box::new(exact_session_web::Web::launch_at(app, dir)?))
}

fn launch_engine(app: &Path, dir: &Path) -> Result<Box<dyn Host>, String> {
    Ok(Box::new(exact_session_host_engine::Interim::launch(
        app, dir,
    )?))
}

#[test]
fn web_carrier_keeps_secure_typing_out_of_the_outer_journal() {
    for prefix in [2, 16] {
        assert_eq!(check_real_carrier("web", prefix, false, launch_web), Ok(()));
    }
}

#[test]
fn engine_carrier_keeps_secure_typing_out_of_the_outer_journal() {
    for prefix in [2, 16] {
        assert_eq!(
            check_real_carrier("engine", prefix, false, launch_engine),
            Ok(())
        );
    }
}

#[test]
fn seeded_real_carriers_keep_secure_typing_in_the_outer_journal() {
    for (name, launch) in [
        ("web", launch_web as fn(&Path, &Path) -> _),
        ("engine", launch_engine),
    ] {
        for prefix in [2, 16] {
            assert_eq!(
                check_real_carrier(name, prefix, true, launch),
                Err("the outer journal retained the typed sample")
            );
        }
    }
}

#[path = "reader_sequences_tests.rs"]
mod reader_sequences;
