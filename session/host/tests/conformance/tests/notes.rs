//! The interim host, the session's own engine behind the host interface, passes the check,
//! and each seeded host, the interim host with one behaviour mutated, is refused at the step
//! that shows it. Each runs on its own copy of the notes app, since a seed may write it.
//! `hourly_` names the additional seeds and controls outside the blocking rule classes.
use exact_session::CoreSessionHost as Interim;
use exact_session_host::Through;
use exact_session_host::{About, Answer, Answered, Applied, CapabilityInfo, Host, Record, Verdict};
use exact_session_host_conformance::{conform, conform_with, Refusal, Report, Unreached};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn app() -> PathBuf {
    let app = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../../apps/notes");
    app.canonicalize().expect("the notes app")
}

/// A copy of the notes app under `scratch`.
fn copy(scratch: &Scratch) -> PathBuf {
    let to = scratch.0.join("app");
    std::fs::create_dir_all(to.join("data")).unwrap();
    for file in ["app.contract", "app.forma", "app.json", "slice.toml"] {
        std::fs::copy(app().join(file), to.join(file)).unwrap();
    }
    for file in std::fs::read_dir(app().join("data")).unwrap() {
        let file = file.unwrap().path();
        std::fs::copy(&file, to.join("data").join(file.file_name().unwrap())).unwrap();
    }
    to
}

/// A directory under /tmp, short enough for a socket's path, removed on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Scratch {
        let dir = PathBuf::from(format!("/tmp/exh-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn the_interim_host_conforms() {
    let scratch = Scratch::new("interim");
    let app = copy(&scratch);
    let mut host = Interim::launch(&app, &scratch.0.join("host")).expect("the host launches");
    let failures = conform(&mut host, &app, &scratch.0).expect("the check runs");
    assert_eq!(failures, []);
    let design = std::fs::read(app.join("app.forma")).unwrap();
    assert_eq!(
        design,
        std::fs::read(self::app().join("app.forma")).unwrap()
    );
}

/// A mutation of one behaviour a host claims, made on the interim host's answers.
#[derive(Clone, Copy, PartialEq)]
enum Seed {
    /// No mutation.
    None,
    /// Says an input took the platform's path; this host has none.
    ClaimsThePlatform,
    /// Answers no cancellation.
    DropsACancellation,
    /// Answers the texts it read before the last applied revision, claiming that revision.
    AnswersStaleTexts,
    /// States it refuses `inspect`, and answers it.
    AcceptsARefusedVerb,
    /// Answers a relaunch and keeps the running app.
    KeepsStateOnRelaunch,
    /// Delivers a completion released by another session as if it were its own.
    AcceptsAnotherSessionsCompletion,
    /// Reports twice every applied and presented revision.
    DoublesRevisions,
    /// Reports presented revision zero on every read of texts.
    PresentedGoesBack,
    /// Declares a platform and says every input took its path, while calling the engine.
    ClaimsADeclaredPlatform,
    /// Reports every released request with another target.
    AltersRequestTargets,
    /// Reports every released request with a header added.
    AltersRequestHeaders,
    /// States it refuses `press`, and refuses each press by name.
    RefusesPress,
    /// Refuses each press by name without stating it refuses `press`.
    RefusesPressUnstated,
    /// Writes a token edit into the app's design file and leaves its running app as it was.
    EditsTheFileNotTheApp,
    /// Applies a token edit, then empties the field typed into, and says it kept its state.
    LosesTypedTextKeepingState,
    /// After a relaunch, answers each token edit as applied without applying it.
    DoesNotReplayTheEdit,
    /// Answers a node's colour with the last token value it was sent.
    AnswersTheValueItWasSent,
    /// Answers an edit of a token the design does not declare as applied.
    AcceptsAnUnknownToken,
    /// States it refuses `set-token`, and refuses it by name.
    RefusesSetToken,
    /// Answers a typed edit as kept without applying it, so it presents the old value.
    PresentsTheOldGap,
    /// Takes a typed edit by relaunching and replaying every record but its typings, and
    /// says it kept its state.
    LosesTheDraftOnATypedEdit,
    AcceptsAnOldCapabilityAfterATypedEdit,
    /// States it refuses `set-style`, and refuses it by name.
    RefusesSetStyle,
}

struct Seeded {
    host: Interim,
    seed: Seed,
    about: About,
    /// Each test id's texts as last read, and the revision they were read at.
    read: BTreeMap<String, (u64, Vec<String>)>,
    /// Every capability it released.
    own: Vec<CapabilityInfo>,
    /// The app it was launched on, the last token value it was sent, and whether it has
    /// relaunched.
    app: PathBuf,
    sent: Option<String>,
    relaunched: bool,
    replayed_style: bool,
    /// Each record with an effect it was sent since launch.
    journal: Vec<Record>,
}

impl Seeded {
    /// A typed edit, mutated as the seed says; `None` for the host's own answer.
    fn typed(&mut self, record: &Record) -> Option<Answer> {
        let kept = || Ok(Answered::StyleSet(Applied::Kept));
        // An edit the host would refuse is the host's to refuse.
        let Record::SetStyle {
            test_id,
            property,
            value,
        } = record
        else {
            return None;
        };
        exact_session::edit::check(&self.app, test_id, property, value).ok()?;
        match self.seed {
            Seed::PresentsTheOldGap => {
                let at = self.host.send(Record::Revisions).at;
                Some(Answer { at, result: kept() })
            }
            Seed::LosesTheDraftOnATypedEdit => {
                self.host.send(Record::Relaunch).result.ok()?;
                let typed = |r: &&Record| !matches!(r, Record::Type { .. });
                for r in self.journal.clone().iter().filter(typed) {
                    self.host.send(r.clone());
                }
                let mut answer = self.host.send(record.clone());
                answer.result = answer.result.and(kept());
                Some(answer)
            }
            _ => None,
        }
    }
}

impl Host for Seeded {
    fn about(&self) -> &About {
        &self.about
    }

    fn send(&mut self, record: Record) -> Answer {
        self.relaunched |= record == Record::Relaunch;
        if record == Record::Relaunch {
            self.replayed_style = false;
        }
        let stated = |verb: &str| self.about.refuses.iter().any(|r| r == verb);
        let refused = match record.verb() {
            Some("set-token") => self.seed == Seed::RefusesSetToken,
            Some("set-style") => stated("set-style"),
            _ => false,
        };
        if let (true, Some(verb)) = (refused, record.verb()) {
            let at = self.host.send(Record::Revisions).at;
            let result = Err(Box::new(self.about.refusal(verb)));
            return Answer { at, result };
        }
        if let Record::SetStyle { .. } = &record {
            if let Some(answer) = self.typed(&record) {
                self.journal.push(record);
                return answer;
            }
        }
        let effect = matches!(
            record,
            Record::Open(_)
                | Record::Press(_)
                | Record::Type { .. }
                | Record::Back
                | Record::Reply { .. }
                | Record::SetToken { .. }
        );
        if effect {
            self.journal.push(record.clone());
        }
        if record == Record::Relaunch {
            self.journal.clear();
        }
        if let Record::SetToken { name, value, .. } = &record {
            self.sent = Some(value.clone());
            let unapplied = match self.seed {
                Seed::EditsTheFileNotTheApp => {
                    let design = self.app.join("app.forma");
                    let text = std::fs::read_to_string(&design).unwrap();
                    let line = |v: &str| format!("{name} = {v}");
                    std::fs::write(&design, text.replace(&line("#1d4ed8"), &line(value))).unwrap();
                    true
                }
                Seed::DoesNotReplayTheEdit => self.relaunched,
                Seed::AcceptsAnUnknownToken => name == "note.nowhere",
                _ => false,
            };
            if unapplied {
                let at = self.host.send(Record::Revisions).at;
                let result = Ok(Answered::TokenSet(Applied::Kept));
                return Answer { at, result };
            }
        }
        if self.seed == Seed::KeepsStateOnRelaunch && record == Record::Relaunch {
            let at = self.host.send(Record::Revisions).at;
            return Answer {
                at,
                result: Ok(Answered::Relaunched),
            };
        }
        let refuse = matches!(self.seed, Seed::RefusesPress | Seed::RefusesPressUnstated);
        if refuse && matches!(record, Record::Press(_)) {
            let at = self.host.send(Record::Revisions).at;
            let mut about = self.about.clone();
            about.refuses = vec!["press".into()];
            let result = Err(Box::new(about.refusal("press")));
            return Answer { at, result };
        }
        let record = match (self.seed, record) {
            (Seed::AcceptsAnotherSessionsCompletion, Record::Reply { capability, reply }) => {
                let own = self.own.iter().find(|c| c.ticket == capability.ticket);
                let capability = own.cloned().unwrap_or(capability);
                Record::Reply { capability, reply }
            }
            (_, record) => record,
        };
        let mut answer = self.host.send(record.clone());
        if self.seed == Seed::AcceptsAnOldCapabilityAfterATypedEdit {
            if matches!(answer.result, Ok(Answered::StyleSet(Applied::Replayed))) {
                self.replayed_style = true;
            }
            if self.replayed_style
                && matches!(record, Record::Reply { .. })
                && matches!(
                    answer.result,
                    Ok(Answered::Replied(
                        Verdict::WrongSession
                            | Verdict::StaleGeneration
                            | Verdict::UnknownCapability
                    ))
                )
            {
                answer.result = Ok(Answered::Replied(Verdict::Accepted));
            }
        }
        let edited = matches!(answer.result, Ok(Answered::TokenSet(_)));
        if self.seed == Seed::LosesTypedTextKeepingState && edited {
            let (test_id, text) = ("title".into(), String::new());
            answer.at = self.host.send(Record::Type { test_id, text }).at;
        }
        if let Ok(Answered::Requests(work)) = &answer.result {
            self.own.extend(work.iter().map(|w| w.capability.clone()));
        }
        match self.seed {
            Seed::DoublesRevisions => {
                answer.at.applied *= 2;
                answer.at.presented *= 2;
            }
            Seed::PresentedGoesBack if matches!(record, Record::Texts(_)) => {
                answer.at.presented = 0
            }
            _ => {}
        }
        match (self.seed, &record, &mut answer.result) {
            (
                Seed::ClaimsThePlatform | Seed::ClaimsADeclaredPlatform,
                _,
                Ok(Answered::Input { through, .. }),
            ) => *through = Through::Platform,
            (Seed::AltersRequestTargets, _, Ok(Answered::Requests(work))) => {
                work.iter_mut().for_each(|w| w.target = "elsewhere".into())
            }
            (Seed::AltersRequestHeaders, _, Ok(Answered::Requests(work))) => {
                (work.iter_mut()).for_each(|w| w.headers.push(("x-seeded".into(), "1".into())))
            }
            (Seed::DropsACancellation, _, Ok(Answered::Cancelled(tickets))) => tickets.clear(),
            (Seed::AnswersTheValueItWasSent, _, Ok(Answered::Style(Some(value)))) => {
                if let Some(sent) = &self.sent {
                    *value = sent.clone();
                }
            }
            (Seed::AnswersStaleTexts, Record::Texts(id), Ok(Answered::Texts(texts))) => {
                let now = (answer.at.applied, texts.clone());
                match self.read.insert(id.clone(), now) {
                    Some((then, old)) if then < answer.at.applied => *texts = old,
                    _ => {}
                }
            }
            _ => {}
        }
        answer
    }
}

/// The step and the observation where the check first refuses the seeded host.
fn refused(seed: Seed, name: &str) -> Option<(String, &'static str)> {
    let failures = report(seed, name, None).failures;
    failures.into_iter().next().map(|f| (f.step, f.what))
}

/// The check's report on the seeded host, with the platform's witness when one is given.
fn report(seed: Seed, name: &str, witness: Option<&mut dyn FnMut() -> u64>) -> Report {
    let scratch = Scratch::new(name);
    let app = copy(&scratch);
    let host = Interim::launch(&app, &scratch.0.join("host")).expect("the host launches");
    let mut about = host.about().clone();
    match seed {
        Seed::AcceptsARefusedVerb => about.refuses.push("inspect".into()),
        Seed::RefusesPress => about.refuses.push("press".into()),
        Seed::RefusesSetToken => about.refuses.push("set-token".into()),
        Seed::RefusesSetStyle => about.refuses.push("set-style".into()),
        Seed::ClaimsADeclaredPlatform => about.platform = Some("seeded".into()),
        _ => {}
    }
    // A seed of another rule class declares it refuses `set-style`, so the typed round trip,
    // which the host's own run and the typed seeds take, is recorded as not reached.
    let typed = [
        Seed::None,
        Seed::PresentsTheOldGap,
        Seed::LosesTheDraftOnATypedEdit,
        Seed::AcceptsAnOldCapabilityAfterATypedEdit,
    ];
    let listed = [
        Seed::RefusesSetStyle,
        Seed::RefusesPress,
        Seed::RefusesSetToken,
    ];
    if !typed.contains(&seed) && !listed.contains(&seed) {
        about.refuses.push("set-style".into());
    }
    let read = BTreeMap::new();
    if seed == Seed::AcceptsAnOldCapabilityAfterATypedEdit {
        about.host = "ios".into();
    }
    let (own, sent, relaunched) = (vec![], None, false);
    let mut seeded = Seeded {
        host,
        seed,
        about,
        read,
        own,
        app: app.clone(),
        sent,
        relaunched,
        replayed_style: false,
        journal: vec![],
    };
    conform_with(&mut seeded, &app, &scratch.0, witness).expect("the check runs")
}

fn at(step: &str, what: &'static str) -> Option<(String, &'static str)> {
    Some((step.into(), what))
}

#[test]
fn seeded_a_host_that_claims_the_platform_path_it_did_not_take() {
    let first = refused(Seed::ClaimsThePlatform, "platform");
    assert_eq!(first, at("press a row", "through"));
}

#[test]
fn seeded_a_host_that_drops_a_cancellation() {
    let first = refused(Seed::DropsACancellation, "dropped");
    assert_eq!(first, at("Back cancels the detail request", "cancelled"));
}

#[test]
fn seeded_a_host_that_answers_texts_from_before_the_last_applied_revision() {
    let first = refused(Seed::AnswersStaleTexts, "stale");
    assert_eq!(first, at("reply with the list", "texts"));
}

#[test]
fn seeded_a_host_that_accepts_a_record_it_states_it_refuses() {
    let first = refused(Seed::AcceptsARefusedVerb, "accepts");
    let step = "inspect a title: its declaration and its colour's token";
    assert_eq!(first, at(step, "refuses"));
}

#[test]
fn hourly_seeded_a_host_whose_relaunch_keeps_state() {
    let first = refused(Seed::KeepsStateOnRelaunch, "keeps");
    assert_eq!(first, at("relaunch", "relaunch"));
}

#[test]
fn seeded_a_host_that_accepts_another_sessions_completion() {
    let first = refused(Seed::AcceptsAnotherSessionsCompletion, "cross");
    assert_eq!(
        first,
        at("reply with the list", "another session's completion")
    );
}

#[test]
fn seeded_a_host_that_doubles_its_revisions() {
    let first = refused(Seed::DoublesRevisions, "double");
    assert_eq!(first, at("open / cold", "revisions"));
}

#[test]
fn hourly_seeded_a_host_whose_presented_revision_goes_backwards() {
    let first = refused(Seed::PresentedGoesBack, "back");
    assert_eq!(first, at("open / cold", "revisions"));
}

/// No platform delivered an input to the interim host, whatever it declares.
fn nothing_delivered() -> u64 {
    0
}

#[test]
fn seeded_a_host_that_claims_its_declared_platform_against_the_witness() {
    let mut witness = nothing_delivered;
    let failures = report(
        Seed::ClaimsADeclaredPlatform,
        "declared",
        Some(&mut witness),
    )
    .failures;
    let first = failures.into_iter().next().map(|f| (f.step, f.what));
    assert_eq!(first, at("press a row", "witness"));
}

/// Without a witness the claim is unchecked: this is why each host with a platform
/// supplies one.
#[test]
fn hourly_a_declared_platform_claim_is_unchecked_without_a_witness() {
    assert_eq!(refused(Seed::ClaimsADeclaredPlatform, "unwitnessed"), None);
}

#[test]
fn hourly_the_interim_host_conforms_against_a_witness_of_no_platform_input() {
    let mut witness = nothing_delivered;
    let checked = report(Seed::None, "witnessed", Some(&mut witness));
    assert_eq!(
        checked,
        Report {
            edits: vec![Applied::Kept, Applied::Replayed],
            ..Report::default()
        }
    );
}

#[test]
fn hourly_seeded_a_host_that_changes_released_request_targets() {
    let first = refused(Seed::AltersRequestTargets, "target");
    assert_eq!(first, at("open / cold", "requests"));
}

#[test]
fn seeded_a_host_that_changes_released_request_headers() {
    let first = refused(Seed::AltersRequestHeaders, "headers");
    assert_eq!(first, at("open / cold", "requests"));
}

/// A refusal the host stated and answered by name is not a failure; what depends on the
/// refused press is reported once, as not reached.
#[test]
fn hourly_a_host_that_refuses_press_by_name_is_refused_there_and_not_failed() {
    let checked = report(Seed::RefusesPress, "press", None);
    assert_eq!(checked.failures, []);
    let step = "press a row".to_string();
    assert_eq!(
        checked.refused,
        [Refusal {
            step,
            verb: "press"
        }]
    );
    let [Unreached { verb, steps }] = &checked.unreached[..] else {
        panic!(
            "one report of what was not reached: {:?}",
            checked.unreached
        );
    };
    assert_eq!(
        (*verb, steps[0].as_str()),
        ("press", "Back cancels the detail request")
    );
}

#[test]
fn hourly_seeded_a_host_that_refuses_a_verb_it_did_not_state() {
    let first = refused(Seed::RefusesPressUnstated, "unstated");
    assert_eq!(first, at("press a row", "refuses"));
}

/// Every observation at which the check refuses the seeded host, in order.
fn refusals(seed: Seed, name: &str) -> Vec<(String, &'static str)> {
    let failures = report(seed, name, None).failures;
    failures.into_iter().map(|f| (f.step, f.what)).collect()
}

/// The check refuses the seeded host first at `step`, where it sees each of `what`.
fn refused_first_at(seed: Seed, name: &str, step: &str, what: &[&str]) {
    let refused = refusals(seed, name);
    let first = refused.first().map(|r| r.0.as_str());
    assert_eq!(first, Some(step), "{refused:?}");
    for what in what {
        let seen = refused.iter().any(|r| r.0 == step && r.1 == *what);
        assert!(seen, "{what} at {step}: {refused:?}");
    }
}

#[test]
fn seeded_a_host_that_edits_the_file_and_not_the_running_app() {
    let seed = Seed::EditsTheFileNotTheApp;
    refused_first_at(seed, "file", "round trip: edit", &["style", "file"]);
}

#[test]
fn seeded_a_host_that_loses_typed_text_and_says_it_kept_its_state() {
    let seed = Seed::LosesTypedTextKeepingState;
    refused_first_at(seed, "typed", "round trip: edit", &["texts"]);
}

#[test]
fn hourly_seeded_a_host_whose_reopen_does_not_replay_the_edit() {
    let first = refusals(Seed::DoesNotReplayTheEdit, "noreplay")
        .into_iter()
        .next();
    assert_eq!(first, at("replay", "replay"));
}

#[test]
fn hourly_seeded_a_host_that_answers_the_colour_from_the_edit_it_was_sent() {
    let seed = Seed::AnswersTheValueItWasSent;
    refused_first_at(seed, "echo", "round trip: edit", &["style"]);
}

#[test]
fn seeded_a_host_that_accepts_an_unknown_token() {
    let first = refusals(Seed::AcceptsAnUnknownToken, "unknown")
        .into_iter()
        .next();
    assert_eq!(first, at("round trip: an unknown token", "refused"));
}

/// A host that states it refuses `set-token` is refused there by name, not failed, and the
/// round trip is reported once as not reached.
#[test]
fn hourly_a_host_that_refuses_set_token_leaves_the_round_trip_unreached() {
    let checked = report(Seed::RefusesSetToken, "refusestoken", None);
    assert_eq!(checked.failures, []);
    let refusal = Refusal {
        step: "round trip".into(),
        verb: "set-token",
    };
    assert_eq!(checked.refused, [refusal]);
    let steps = vec!["round trip".to_string()];
    assert_eq!(
        checked.unreached,
        [Unreached {
            verb: "set-token",
            steps
        }]
    );
}

#[test]
fn seeded_a_host_that_presents_the_old_value_after_a_typed_edit() {
    let seed = Seed::PresentsTheOldGap;
    refused_first_at(seed, "oldgap", "typed round trip: edit", &["gap"]);
}

#[test]
fn hourly_seeded_a_host_that_loses_the_draft_on_a_typed_edit_and_says_it_kept_it() {
    let refused = refusals(Seed::LosesTheDraftOnATypedEdit, "typeddraft");
    eprintln!("lost draft on a typed edit refused: {refused:?}");
    let first = refused.first().map(|(step, _)| step.as_str());
    assert_eq!(first, Some("typed round trip: edit"), "{refused:?}");
    let back = |r: &&(String, &str)| r.0 == "typed round trip: back to the draft" && r.1 == "texts";
    assert!(refused.iter().any(|r| back(&r)), "{refused:?}");
}

/// A host that states it refuses `set-style` is refused there by name, not failed, and the
/// typed round trip is reported once as not reached.
#[test]
fn hourly_a_host_that_refuses_set_style_leaves_the_typed_round_trip_unreached() {
    let checked = report(Seed::RefusesSetStyle, "refusesstyle", None);
    assert_eq!(checked.failures, []);
    let step = "typed round trip".to_string();
    assert_eq!(
        checked.refused,
        [Refusal {
            step: step.clone(),
            verb: "set-style"
        }]
    );
    let unreached = Unreached {
        verb: "set-style",
        steps: vec![step],
    };
    assert_eq!(checked.unreached, [unreached]);
}

#[test]
#[ignore = "scene role table lacks listitem; the collection journey cannot be presented"]
fn the_interim_answers_scroll_and_clock_records() {
    let scratch = Scratch::new("inputs");
    let app = scratch.0.join("app");
    std::fs::create_dir(&app).unwrap();
    std::fs::write(
        app.join("app.contract"),
        include_str!("../../../../tests/scroll/app.contract"),
    )
    .unwrap();
    let mut host = Interim::launch(&app, &scratch.0.join("host")).unwrap();
    let mut reference = Interim::launch(&app, &scratch.0.join("reference")).unwrap();
    let failed = exact_session_host_conformance::conform_inputs(&mut host, &mut reference);
    host.send(Record::Close).result.unwrap();
    reference.send(Record::Close).result.unwrap();
    assert_eq!(failed, []);
}

#[test]
fn seeded_a_replayed_typed_edit_that_honours_the_old_capability() {
    refused_first_at(
        Seed::AcceptsAnOldCapabilityAfterATypedEdit,
        "oldtypedcap",
        "typed round trip: old capability",
        &["old capability"],
    );
}

#[test]
fn conform_refuses_a_platform_host_without_a_witness() {
    struct PlatformHost(About);
    impl Host for PlatformHost {
        fn about(&self) -> &About {
            &self.0
        }
        fn send(&mut self, _: Record) -> Answer {
            unreachable!("conform must refuse platform hosts before sending any record")
        }
    }
    let mut host = PlatformHost(About {
        host: "seeded".into(),
        design: String::new(),
        platform: Some("seeded".into()),
        refuses: vec![],
    });
    let scratch = Scratch::new("conform-platform");
    let error = conform(&mut host, &app(), &scratch.0).unwrap_err();
    assert!(
        error.contains("seeded") && error.contains("conform_with"),
        "{error}"
    );
}

#[test]
fn conform_fails_when_a_host_refuses_a_verb_by_name() {
    struct RefusingHost {
        about: About,
        closed: bool,
    }
    impl Host for RefusingHost {
        fn about(&self) -> &About {
            &self.about
        }
        fn send(&mut self, record: Record) -> Answer {
            let at = exact_session_host::Revisions::default();
            if self.closed {
                return Answer {
                    at,
                    result: Err(Box::new(self.about.refusal("closed"))),
                };
            }
            if let Some(verb) = record.verb() {
                if self.about.refuses.iter().any(|r| r == verb) {
                    return Answer {
                        at,
                        result: Err(Box::new(self.about.refusal(verb))),
                    };
                }
            }
            let result = match record {
                Record::Url => Ok(Answered::Url(String::new())),
                Record::Requests => Ok(Answered::Requests(vec![])),
                Record::Texts(_) => Ok(Answered::Texts(vec![])),
                Record::Close => {
                    self.closed = true;
                    Ok(Answered::Closed)
                }
                other => Err(Box::new(
                    self.about.refusal(other.verb().unwrap_or("record")),
                )),
            };
            Answer { at, result }
        }
    }
    let scratch = Scratch::new("conform-refuses-open");
    let mut host = RefusingHost {
        about: About {
            host: "refusing".into(),
            design: String::new(),
            platform: None,
            refuses: vec![
                "open".into(),
                "set-token".into(),
                "set-style".into(),
                "reopen".into(),
            ],
        },
        closed: false,
    };
    let failures = conform(&mut host, &app(), &scratch.0).expect("the check runs");
    assert!(
        failures
            .iter()
            .any(|f| f.what == "refused" && f.host.contains("open")),
        "{failures:?}"
    );
    assert!(
        failures
            .iter()
            .any(|f| f.what == "unreached" && f.host.contains("open")),
        "{failures:?}"
    );
}
