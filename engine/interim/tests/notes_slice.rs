//! The slice's acceptance over the interim engine, and the seeded mutations it refuses.
use exact_engine_api::*;
use exact_engine_interim::{Capability, Interim};
use std::path::{Path, PathBuf};

fn app() -> PathBuf {
    std::env::temp_dir().join(format!(
        "exact-notes-{}-{}",
        std::process::id(),
        std::thread::current().name().unwrap_or("slice")
    ))
}

fn report<E: Engine>(engine: &mut E) -> exact_engine_slice::Report {
    let report = exact_engine_slice::run(engine, &app()).expect("slice.toml reads");
    std::fs::remove_dir_all(app()).unwrap();
    for (i, o) in report.0.iter().enumerate() {
        println!("{:>2} {:<5} {} {:?}", i + 1, o.holds, o.name, o.failed);
    }
    report
}

fn interim() -> Interim {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/notes");
    std::fs::create_dir_all(app().join("data")).unwrap();
    for name in ["app.contract", "app.forma", "slice.toml"] {
        std::fs::copy(source.join(name), app().join(name)).unwrap();
    }
    for file in std::fs::read_dir(source.join("data")).unwrap() {
        let file = file.unwrap();
        std::fs::copy(file.path(), app().join("data").join(file.file_name())).unwrap();
    }
    Interim::new(&app().join("app.contract"), 1).expect("the notes app compiles")
}

#[test]
fn notes_slice() {
    let failures = report(&mut interim()).failures();
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn a_slice_step_reads_only_its_own_write_after_forgetting() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("app.contract");
    std::fs::write(
        &source,
        r#"component App
  state count = 0
  action increment
    count = count + 1
  view
    button press=increment testId="increment"
      text `${count}`
"#,
    )
    .unwrap();
    let mut engine = Interim::new(&source, 1).unwrap();
    engine.open("/").unwrap();
    let Ok(Answered::Node(Some(node))) = engine.sync(Question::Find {
        test_id: "increment".into(),
    }) else {
        panic!("expected increment");
    };
    for _ in 0..2 {
        assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
        assert_eq!(engine.run(), Verdict::Accepted);
    }
    engine.forget_turns(2);
    std::fs::write(
        directory.path().join("slice.toml"),
        r#"
[[step]]
name = "increment after forgetting"
holds = true
events = [{ press = "increment" }]
writes = [{ slot = "count", value = "3", source = "count = count + 1" }]
"#,
    )
    .unwrap();
    let report = exact_engine_slice::run(&mut engine, directory.path()).unwrap();
    let failures = report.failures();
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn save_uses_a_title_owned_by_the_open_note() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/notes/app.contract");
    let url = "https://notes.example/notes/0";
    let node =
        |engine: &mut Interim, id: &str| match engine.sync(Question::Find { test_id: id.into() }) {
            Ok(Answered::Node(Some(n))) => n,
            other => panic!("missing {id}: {other:?}"),
        };
    for (reply, edit, title) in [
        (None, false, None),
        (None, true, Some("")),
        (Some((200, 0)), false, Some("Original")),
        (Some((200, 1)), false, None),
        (Some((503, 0)), false, None),
    ] {
        let mut engine = Interim::new(&source, 1).unwrap();
        engine.open("/notes/0").unwrap();
        let detail = engine
            .take_work()
            .into_iter()
            .find(|r| r.url == url && r.method == "GET")
            .unwrap();
        if let Some((status, id)) = reply {
            let body =
                serde_json::to_vec(&serde_json::json!({"id":id, "title":"Original"})).unwrap();
            let answer = Reply::Response {
                status,
                headers: vec![],
                body,
            };
            assert_eq!(
                engine.deliver(&detail.capability, answer),
                Verdict::Accepted
            );
        }
        if edit {
            let node = node(&mut engine, "title");
            for text in ["A draft", ""] {
                let input = Event::Text {
                    node,
                    text: text.into(),
                };
                assert_eq!(engine.post(input), Verdict::Queued);
                assert_eq!(engine.run(), Verdict::Accepted);
            }
        }
        let save = node(&mut engine, "save");
        assert_eq!(engine.post(Event::Press { node: save }), Verdict::Queued);
        assert_eq!(engine.run(), Verdict::Accepted);
        let writes = engine.take_work();
        assert_eq!(
            writes.len(),
            usize::from(title.is_some()),
            "reply={reply:?}, edit={edit}"
        );
        if let Some(title) = title {
            let patch = &writes[0];
            assert_eq!((patch.method.as_str(), patch.url.as_str()), ("PATCH", url));
            let body: serde_json::Value = serde_json::from_slice(&patch.body).unwrap();
            assert_eq!(body, serde_json::json!({"id":"0","title":title}));
        }
    }
}

/// The interim with one behaviour mutated.
struct Seeded(Interim, Seed);
#[derive(PartialEq)]
enum Seed {
    AcceptsLateReplies,
    RunsNewestFirst,
    RefusesUnmatchedUrl,
    ForgetsCancellations,
    LosesWrites,
    WrongAssignment,
    FirstLineOnly,
    NoDiff,
    InverseByte,
    AcknowledgesOnTake,
    IgnoresGeneration,
    IgnoresInertness,
    KeepsViewport,
    IgnoresRefusal,
    CommitsMarkedText,
    BacksOnCancellation,
}

impl Engine for Seeded {
    type Capability = Capability;
    fn info(c: &Capability) -> CapabilityInfo {
        Interim::info(c)
    }
    fn post(&mut self, event: Event) -> Verdict {
        let event = match event {
            Event::Observed { record, value }
                if self.1 == Seed::CommitsMarkedText
                    && record.phase == exact_scene::Phase::Changed as u32 =>
            {
                Event::Text {
                    node: record.node,
                    text: String::from_utf8(value).unwrap(),
                }
            }
            Event::Observed { record, .. }
                if self.1 == Seed::BacksOnCancellation
                    && record.kind == exact_scene::Observed::Navigation as u32
                    && record.phase == exact_scene::Phase::Cancelled as u32 =>
            {
                Event::Back
            }
            Event::Shown {
                input,
                generation,
                revision,
            } if self.1 == Seed::IgnoresGeneration => Event::Shown {
                input,
                generation: generation.saturating_sub(1).max(1),
                revision,
            },
            Event::Shown { input, .. }
                if self.1 == Seed::IgnoresInertness && matches!(*input, Event::Press { .. }) =>
            {
                *input
            }
            event => event,
        };
        if self.1 != Seed::RunsNewestFirst {
            return self.0.post(event);
        }
        let earlier = self.0.take_posted().unwrap();
        let verdict = self.0.post(event);
        let newest = self.0.take_posted().unwrap();
        assert!(self.0.restore_posted(earlier).is_ok());
        assert!(self.0.restore_posted(newest).is_ok());
        verdict
    }
    fn run(&mut self) -> Verdict {
        self.0.run()
    }
    fn sync(&mut self, question: Question) -> Result<Answered, Verdict> {
        let first = matches!(&question, Question::SetToken { value, .. } if value == "#b91c1c");
        let back = matches!(&question, Question::SetToken { value, .. } if value == "#1d4ed8");
        let answer = self.0.sync(question)?;
        if self.1 == Seed::NoDiff && first {
            return Ok(Answered::Texts(vec![]));
        }
        if self.1 == Seed::InverseByte && back {
            use std::io::Write;
            std::fs::OpenOptions::new()
                .append(true)
                .open(app().join("app.forma"))
                .unwrap()
                .write_all(b"\n")
                .unwrap();
        }
        Ok(match answer {
            Answered::Site(mut site) if self.1 == Seed::FirstLineOnly => {
                let Answered::Texts(files) = self.0.sync(Question::Sources)? else {
                    unreachable!()
                };
                let text =
                    std::fs::read_to_string(app().join(&files[site.source.file as usize])).unwrap();
                let start = site.source.start as usize;
                site.source.end =
                    (start + text[start..].find('\n').unwrap_or(text.len() - start)) as u32;
                Answered::Site(site)
            }
            answer => answer,
        })
    }
    fn deliver(&mut self, c: &Capability, reply: Reply) -> Verdict {
        match self.0.deliver(c, reply) {
            _ if self.1 == Seed::AcceptsLateReplies => Verdict::Accepted,
            v => v,
        }
    }
    fn take_work(&mut self) -> Vec<Work<Capability>> {
        self.0.take_work()
    }
    fn take_cancelled(&mut self) -> Vec<Ticket> {
        match self.0.take_cancelled() {
            _ if self.1 == Seed::ForgetsCancellations => vec![],
            t => t,
        }
    }
    fn resize(&mut self, viewport: exact_engine_api::Viewport) -> Verdict {
        if self.1 == Seed::KeepsViewport {
            Verdict::Accepted
        } else {
            self.0.resize(viewport)
        }
    }
    fn refuse(&mut self, shown: exact_engine_api::Acknowledgement) -> Verdict {
        if self.1 == Seed::IgnoresRefusal {
            Verdict::Accepted
        } else {
            self.0.refuse(shown)
        }
    }
    fn acknowledge(&mut self, shown: exact_engine_api::Acknowledgement) -> Verdict {
        self.0.acknowledge(shown)
    }
    fn take_revision(&mut self) -> Result<Option<Revision>, String> {
        let r = self.0.take_revision()?;
        if self.1 == Seed::AcknowledgesOnTake {
            if let Some(r) = &r {
                let h = r.header;
                self.0
                    .acknowledge(Acknowledgement::new(h.session, h.revision, h.generation));
            }
        }
        Ok(r)
    }
    fn open(&mut self, url: &str) -> Result<String, Refusal> {
        match self.0.open(url) {
            Ok(_) if self.1 == Seed::RefusesUnmatchedUrl && url == "/nowhere" => Err(Refusal {
                reason: exact_location::Reason::UnknownRoute,
                detail: url.into(),
                fix: "select the declared not-found route",
            }),
            r => r,
        }
    }
    fn url(&self) -> String {
        self.0.url()
    }
    fn turns(&self, from: u64) -> Vec<Turn> {
        let mut turns = self.0.turns(from);
        if self.1 == Seed::LosesWrites {
            turns.iter_mut().for_each(|t| t.writes.clear());
        }
        if self.1 == Seed::WrongAssignment {
            let other = self
                .0
                .turns(0)
                .iter()
                .flat_map(|t| &t.writes)
                .find(|w| w.slot == "draftOf")
                .and_then(|w| w.source);
            for w in turns
                .iter_mut()
                .flat_map(|t| &mut t.writes)
                .filter(|w| w.value == "\"Ideas, sort\"")
            {
                w.source = other;
            }
        }
        turns
    }
}

/// The steps a seed's run gets wrong, each with the observations that refused it.
fn refused(seed: Seed) -> Vec<(String, Vec<String>)> {
    let report = report(&mut Seeded(interim(), seed));
    let wrong = report.0.iter().filter(|o| o.wrong().is_some());
    wrong
        .map(|o| {
            (
                o.name.clone(),
                o.failed.iter().map(|f| f.0.clone()).collect(),
            )
        })
        .collect()
}

fn at(name: &str, observations: &[&str]) -> (String, Vec<String>) {
    (
        name.into(),
        observations.iter().map(|s| s.to_string()).collect(),
    )
}

#[test]
fn seeded_a_late_or_repeated_reply_reported_accepted() {
    assert_eq!(
        refused(Seed::AcceptsLateReplies),
        [
            at("reply to the cancelled request", &["verdict"]),
            at("reply again", &["verdict"]),
        ]
    );
}

#[test]
fn seeded_the_posted_queue_run_newest_first() {
    assert_eq!(
        refused(Seed::RunsNewestFirst),
        [
            at("type and save, posted together, run in order", &["work"]),
            at(
                "a Back with nowhere to go waits its turn: the question after it sees the press",
                &["shows", "url", "cancelled"],
            ),
            at("open / again: the detail request cancelled", &["cancelled"]),
        ]
    );
}

#[test]
fn seeded_open_refusing_the_declared_not_found_route() {
    assert_eq!(
        refused(Seed::RefusesUnmatchedUrl),
        [at("open a URL no route matches", &["verdict"])]
    );
}

#[test]
fn seeded_a_cancellation_never_reported() {
    assert_eq!(
        refused(Seed::ForgetsCancellations),
        [
            at("Back cancels the detail request", &["cancelled"]),
            at(
                "the save lands: the list asked again, forced, in the reply's turn, superseding the last",
                &["cancelled"],
            ),
            at("open / again: the detail request cancelled", &["cancelled"]),
        ]
    );
}

/// An awaited step that fails for another reason than the one it names is a failure.
#[test]
fn seeded_an_accepted_input_that_writes_nothing() {
    assert_eq!(
        refused(Seed::LosesWrites),
        [
            at("type into the field", &["writes", "source"]),
            at(
                "a write carries its assignment's range",
                &["writes", "source"]
            ),
        ]
    );
}

#[test]
fn seeded_a_write_with_another_assignments_range() {
    assert_eq!(
        refused(Seed::WrongAssignment),
        [at("a write carries its assignment's range", &["source"])]
    );
}

#[test]
fn seeded_a_declaration_ending_on_its_first_line() {
    assert_eq!(
        refused(Seed::FirstLineOnly),
        [at(
            "inspect a row: a declaration over two lines",
            &["extent"]
        )]
    );
}

#[test]
fn seeded_a_token_edit_that_writes_without_a_diff() {
    assert_eq!(
        refused(Seed::NoDiff),
        [at("set the list's token", &["diff"])]
    );
}
#[test]
fn seeded_an_inverse_leaving_one_byte_different() {
    assert_eq!(
        refused(Seed::InverseByte),
        [at(
            "set it back: the file restored byte for byte",
            &["restored"]
        )]
    );
}

#[test]
fn seeded_acknowledgement_on_take_publishes_while_in_flight() {
    let failures = refused(Seed::AcknowledgesOnTake);
    assert!(
        failures
            .iter()
            .any(|(s, _)| s == "first write while a revision is in flight publishes nothing"),
        "{failures:?}"
    );
}
#[test]
fn seeded_generation_is_ignored() {
    let failures = refused(Seed::IgnoresGeneration);
    assert!(
        failures
            .iter()
            .any(|(s, _)| s == "input aimed at another generation is dropped without writes"),
        "{failures:?}"
    );
}
#[test]
fn seeded_inertness_is_ignored() {
    let failures = refused(Seed::IgnoresInertness);
    assert!(
        failures
            .iter()
            .any(|(s, _)| s == "input aimed at a covered list row is dropped"),
        "{failures:?}"
    );
}
#[test]
fn seeded_old_viewport_is_kept() {
    let failures = refused(Seed::KeepsViewport);
    assert!(
        failures
            .iter()
            .any(|(s, _)| s == "resize to 320 by 568 and withhold presentation"),
        "{failures:?}"
    );
}

#[test]
fn seeded_refusal_does_not_recover() {
    assert!(refused(Seed::IgnoresRefusal)
        .iter()
        .any(|(s, _)| s == "a refused change is answered whole without another write"));
}
#[test]
fn seeded_marked_text_commits() {
    assert!(refused(Seed::CommitsMarkedText)
        .iter()
        .any(|(s, _)| s == "composition changed keeps the authored field text"));
}
#[test]
fn seeded_cancelled_navigation_runs_back() {
    assert!(refused(Seed::BacksOnCancellation)
        .iter()
        .any(|(s, _)| s == "cancelled interactive navigation keeps entries and URL"));
}
