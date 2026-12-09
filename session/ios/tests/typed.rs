//! Numeric edits observed on UIKit, with the compiler's authored origin beside the value.
use contract_lower::{style_names::STYLE_NAMES, tags::AttrTarget, vocab::codec};
use exact_session::{
    api::{Answer as Said, Code, Op, Why},
    client::Client,
};
use exact_session_host::{
    About, Answer, Answered, Applied, Diagnostic, Host, Record, Revisions, StagedStyle,
    StyleAccepted,
};
use exact_session_ios::Ios;
use std::{fs, path::PathBuf};

struct App(PathBuf);
impl Drop for App {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Seed {
    None,
    PresentsOld,
    LosesOnReopen,
    InverseDiffers,
}

struct CheckedHost {
    real: Ios,
    seed: Seed,
    edits: usize,
}
impl Host for CheckedHost {
    fn about(&self) -> &About {
        self.real.about()
    }
    fn send(&mut self, record: Record) -> Answer {
        self.send_journaled(record).answer
    }
    fn send_journaled(&mut self, record: Record) -> exact_session_host::JournalReceipt {
        if self.seed == Seed::LosesOnReopen && matches!(record, Record::SetStyle { .. }) {
            return exact_session_host::JournalReceipt::keep(Answer {
                at: self.real.send(Record::Revisions).at,
                result: Ok(Answered::StyleSet(Applied::Replayed)),
            });
        }
        self.real.send_journaled(record)
    }
}

impl StagedStyle for CheckedHost {
    fn staged_style(
        &mut self,
        mut record: Record,
        source_digest: &str,
        commit: Box<dyn FnOnce() -> Result<(), String> + '_>,
    ) -> Result<StyleAccepted, (Revisions, Box<Diagnostic>)> {
        self.edits += 1;
        if let Record::SetStyle { value, .. } = &mut record {
            match (self.seed, self.edits) {
                (Seed::PresentsOld, 1) => *value = "1".into(),
                (Seed::InverseDiffers, 2) => *value = "0.25".into(),
                _ => {}
            }
        }
        self.real.staged_style(record, source_digest, commit)
    }
}

/// Select one numeric row for each workload class from the compiler's operation rows.
fn properties() -> impl Iterator<Item = (&'static str, &'static str, &'static str, &'static str)> {
    [
        ("opacity", "1", "0.5"),
        ("row_gap", "8", "16"),
        ("font_size", "17", "23"),
    ]
    .into_iter()
    .map(|(property, before, after)| {
        let style = STYLE_NAMES
            .iter()
            .find_map(|(name, _, target)| match target {
                AttrTarget::Styles([row])
                    if row.name() == property
                        && ["dimension", "f32"].contains(&codec(*row).as_str()) =>
                {
                    Some((*name, row.name()))
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing numeric style class for {property}"));
        (style.0, style.1, before, after)
    })
}

type Case = (&'static str, &'static str, &'static str, &'static str);
fn trip(
    session: &Session,
    (name, row, old, new): Case,
    path: &std::path::Path,
    source: &str,
) -> Result<(), String> {
    let read = || -> Result<_, String> {
        let (_, presented) = session.style(row);
        let trace = session.answer(Record::StyleTrace {
            test_id: "sample".into(),
            property: row.into(),
        });
        let Ok(Answered::StyleTrace(trace)) = trace.result else {
            return Err(format!("{row} has no origin"));
        };
        Ok((presented, serde_json::to_value(&trace[0]).unwrap()))
    };
    let edit = |value: &str| {
        let answer = session
            .record(set_style(name, value))
            .map_err(|e| e.message)?;
        let Said::Edited { host, .. } = answer else {
            return Err(format!("edit refused: {answer:?}"));
        };
        let host: Answer = serde_json::from_value(host).map_err(|e| e.to_string())?;
        if !matches!(host.result, Ok(Answered::StyleSet(Applied::Replayed))) {
            return Err(format!("edit did not replay: {host:?}"));
        }
        Ok(session.client.checkpoint())
    };
    let opened = session.answer(Record::Open("/".into()));
    assert!(matches!(opened.result, Ok(Answered::Opened(Ok(_)))));
    let original = read()?;
    let shown = |read: &(String, serde_json::Value), number: &str| {
        read.0.trim_end_matches("px") == number
            && read.1["value"]
                .as_str()
                .is_some_and(|v| v.trim_end_matches("px") == number)
    };
    if !shown(&original, old) {
        return Err(format!("initial {name}: {original:?}"));
    }
    let started = std::time::Instant::now();
    let point = edit(new)?;
    eprintln!("{name} input to presentation: {:?}", started.elapsed());
    let changed = read()?;
    if !shown(&changed, new) {
        return Err(format!("edit presents {name}: {changed:?}"));
    }
    let authored = &changed.1["origin"];
    let anchor = format!("{name}={old}");
    assert_eq!(source.matches(&anchor).count(), 1);
    let revised = source.replacen(&anchor, &format!("{name}={new}"), 1);
    if fs::read_to_string(path).unwrap() != revised {
        return Err(format!("file does not hold the edited {name}"));
    }
    let span = &authored["range"];
    let start = span["start"].as_u64().unwrap_or(0) as usize;
    let end = span["end"].as_u64().unwrap_or(0) as usize;
    if authored["kind"] != "authored"
        || span["file"] != "app.contract"
        || !revised
            .get(start..end)
            .is_some_and(|text| text.contains(name) && text.contains(new))
    {
        return Err(format!("edited {name} origin: {authored}"));
    }
    let reopened = session.client.call(Op::ReopenHost {
        host: "ios".into(),
        checkpoint: point.clone(),
    });
    if !matches!(&reopened, Ok(Said::Url(url)) if url == "/")
        || session.client.checkpoint() != point
        || read()? != changed
        || fs::read_to_string(path).unwrap() != revised
    {
        return Err(format!("reopen loses {name}: {reopened:?}"));
    }
    edit(old)?;
    if read()? != original || fs::read_to_string(path).unwrap() != source {
        return Err(format!("inverse differs for {name}"));
    }
    Ok(())
}

fn fixture(slot: usize, case: Case, rows: usize) -> (App, String) {
    let (name, _, old, _) = case;
    let root =
        App(std::env::temp_dir().join(format!("ex-ios-typed-{}-{slot}", std::process::id())));
    fs::create_dir_all(root.0.join("app")).unwrap();
    let source = format!(
        "component App\n  view\n    column\n      column testId=\"sample\" {}\n        text \"First\" {}\n        text \"Second\"\n{}",
        if name == "font-size" { "" .to_owned() } else { format!("{name}={old}") },
        if name == "font-size" { format!("testId=\"type\" {name}={old}") } else { String::new() },
        (0..rows).map(|i| format!("      text \"Row {i}\"\n")).collect::<String>()
    );
    let source = if name == "font-size" {
        source
            .replace(" testId=\"sample\"", "")
            .replace("testId=\"type\"", "testId=\"sample\"")
    } else {
        source
    };
    fs::write(root.0.join("app/app.contract"), &source).unwrap();
    fs::write(
        root.0.join("app/app.json"),
        r#"{"name":"Typed edits","app":{"id":"typed-edits","name":"Typed edits"}}"#,
    )
    .unwrap();
    (root, source)
}

#[test]
#[ignore = "creates and deletes one iOS simulator at a time"]
fn typed_properties_round_trip_with_presentation_seeds() {
    let cases: Vec<_> = properties().collect();
    for (slot, (case, rows, seed, expected)) in cases
        .iter()
        .copied()
        .flat_map(|case| [8, 64].map(|rows| (case, rows, Seed::None, "")))
        .chain([
            (cases[0], 8, Seed::PresentsOld, "edit presents"),
            (cases[0], 8, Seed::InverseDiffers, "inverse differs"),
            (cases[0], 8, Seed::LosesOnReopen, "reopen loses"),
        ])
        .enumerate()
    {
        let (app, source) = fixture(slot, case, rows);
        let dir = app.0.join("app");
        let session = Session::seeded(&dir, seed);
        let result = trip(&session, case, &dir.join("app.contract"), &source);
        eprintln!("{rows} rows, {seed:?}, {}: {result:?}", case.0);
        if expected.is_empty() {
            assert_eq!(result, Ok(()));
        } else {
            assert!(result.unwrap_err().contains(expected));
        }
    }
}

struct Session {
    dir: PathBuf,
    client: Client,
}

impl Session {
    fn start(app: &std::path::Path) -> Self {
        Self::seeded(app, Seed::None)
    }

    fn seeded(app: &std::path::Path, seed: Seed) -> Self {
        let hosts = exact_session::Hosts::default().carrier_with_staged_style(
            "ios",
            std::sync::Arc::new(move |app, dir| {
                let real = Ios::launch_at(app, dir)?.into_inner();
                Ok(Box::new(CheckedHost {
                    real,
                    seed,
                    edits: 0,
                }))
            }),
        );
        let dir = exact_session::default_dir(app).unwrap();
        let source = app.to_owned();
        assert!(matches!(
            exact_session::start_for(
                Some(app),
                &dir,
                move || exact_session::core_engine(&source),
                hosts
            ),
            Ok(exact_session::Started::New(_))
        ));
        let client = Client::connect(&dir).unwrap();
        Self { dir, client }
    }

    fn record(
        &self,
        record: Record,
    ) -> Result<exact_session::api::Answer, exact_session::api::Refused> {
        self.client.call(exact_session::api::Op::Host {
            host: "ios".into(),
            record: serde_json::to_value(record).unwrap(),
        })
    }

    fn answer(&self, record: Record) -> Answer {
        let exact_session::api::Answer::Host(answer) = self.record(record).unwrap() else {
            panic!("expected a host answer");
        };
        serde_json::from_value(answer).unwrap()
    }

    fn style(&self, row: &str) -> (exact_session_host::Revisions, String) {
        let answer = self.answer(Record::Style {
            test_id: "sample".into(),
            property: row.into(),
        });
        let Ok(Answered::Style(Some(value))) = answer.result else {
            panic!("{answer:?}");
        };
        (answer.at, value)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        exact_session::close(&self.dir).unwrap();
    }
}

fn set_style(property: &str, value: &str) -> Record {
    Record::SetStyle {
        test_id: "sample".into(),
        property: property.into(),
        value: value.into(),
    }
}

#[test]
#[ignore = "replays a fixture with a manifest-selected Forma input on UIKit"]
fn typed_replay_keeps_a_compiler_selected_design() {
    let case = properties().nth(1).unwrap();
    let (app, _) = fixture(111, case, 0);
    let dir = app.0.join("app");
    let source = dir.join("app.contract");
    fs::write(
        &source,
        "component App\n  view\n    column testId=\"sample\" row-gap=8\n      text \"First\" testId=\"ink\" color=\"fixture.ink\"\n      text \"Second\"\n",
    )
    .unwrap();
    let manifest = dir.join("app.json");
    let mut json = contract::Manifest::read(&dir).unwrap().json;
    json["forma"] = serde_json::json!("design/ink.forma");
    fs::write(manifest, json.to_string()).unwrap();
    let design = dir.join("design/ink.forma");
    fs::create_dir(design.parent().unwrap()).unwrap();
    let tokens = "forma fixture\n\ntheme\n  fixture.ink = #1d4ed8  scheme=fixed\n";
    fs::write(&design, tokens).unwrap();

    let session = Session::start(&dir);
    let opened = session.answer(Record::Open("/".into()));
    assert!(matches!(opened.result, Ok(Answered::Opened(Ok(_)))));
    let colour = || {
        session
            .answer(Record::Style {
                test_id: "ink".into(),
                property: "text_color".into(),
            })
            .result
    };
    assert!(matches!(colour(), Ok(Answered::Style(Some(value))) if value == "#1d4ed8ff"));
    let point = session.client.checkpoint();
    let captured = session
        .dir
        .join("ios")
        .join(session.dir.file_name().unwrap());
    let staged = captured.join("source/design/ink.forma");
    let before = fs::read(&source).unwrap();
    fs::remove_file(&staged).unwrap();
    let refused = session.answer(set_style(case.0, "16"));
    assert!(
        !staged.exists(),
        "the refused edit recreated the captured design"
    );
    fs::write(&staged, tokens).unwrap();
    assert!(
        matches!(&refused.result, Err(error) if error.message.contains("captured compiler input design/ink.forma")
            && error.message.contains("restore it or close and reopen the iOS host")),
        "typed replay must name the missing compiler input: {refused:?}"
    );
    assert_eq!(fs::read(&source).unwrap(), before);
    assert_eq!(
        fs::read(captured.join("source/app.contract")).unwrap(),
        before
    );
    for replacement in ["replacement-edit-a", "replacement-edit-b"] {
        assert!(
            !captured.join(replacement).exists(),
            "{replacement} was staged"
        );
    }
    assert_eq!(session.client.checkpoint(), point);
    assert_eq!(session.style("row_gap").1, "8px");
    assert!(matches!(colour(), Ok(Answered::Style(Some(value))) if value == "#1d4ed8ff"));

    fs::write(&design, tokens.replace("#1d4ed8", "#b91c1c")).unwrap();
    assert!(matches!(
        session.record(set_style(case.0, "16")),
        Ok(Said::Edited { .. })
    ));
    let point = session.client.checkpoint();
    let reopened = session.client.call(Op::ReopenHost {
        host: "ios".into(),
        checkpoint: point.clone(),
    });
    assert!(matches!(reopened, Ok(Said::Url(url)) if url == "/"));
    assert_eq!(session.client.checkpoint(), point);
    assert_eq!(session.style("row_gap").1, "16px");
    assert!(matches!(colour(), Ok(Answered::Style(Some(value))) if value == "#1d4ed8ff"));

    let captured_manifest = captured.join("source/app.json");
    let saved_manifest = fs::read(&captured_manifest).unwrap();
    fs::remove_file(&captured_manifest).unwrap();
    let refused = session.client.call(Op::ReopenHost {
        host: "ios".into(),
        checkpoint: point.clone(),
    });
    fs::write(&captured_manifest, saved_manifest).unwrap();
    assert!(refused.unwrap_err().message.contains("app.json"));
    assert_eq!(session.client.checkpoint(), point);
    assert_eq!(session.style("row_gap").1, "16px");

    let token = session.record(Record::SetToken {
        name: "fixture.ink".into(),
        value: "#15803d".into(),
        range: None,
    });
    assert!(matches!(token, Ok(Said::Edited { .. })), "{token:?}");
    assert!(matches!(colour(), Ok(Answered::Style(Some(value))) if value == "#15803dff"));
    fs::remove_file(&staged).unwrap();
    let edited = session.record(set_style("opacity", "0.5"));
    assert!(matches!(edited, Ok(Said::Edited { .. })), "{edited:?}");
    assert!(!staged.exists());
    assert_eq!(session.style("opacity").1, "0.5");
    assert!(matches!(colour(), Ok(Answered::Style(Some(value))) if value == "#15803dff"));
}

#[test]
#[ignore = "real iOS file and checkpoint transaction"]
fn seeded_unwritable_source_preserves_file_checkpoint_and_uikit() {
    let case = properties().nth(1).unwrap();
    let (app, original) = fixture(109, case, 0);
    let dir = app.0.join("app");
    let source = dir.join("app.contract");
    let session = Session::start(&dir);
    let opened = session.answer(Record::Open("/".into()));
    assert!(matches!(opened.result, Ok(Answered::Opened(Ok(_)))));
    let before = session.style("row_gap");
    assert_eq!(before.1, "8px");
    let point = session.client.checkpoint();
    let build = || {
        let result = session
            .client
            .call(Op::Why("ios/publication".into()))
            .unwrap();
        let Said::Why(Ok(why)) = result else {
            panic!("expected the iOS build answer: {result:?}");
        };
        let Why::Build(build) = *why else {
            panic!("expected a build record: {why:?}");
        };
        build
    };
    let launched = build();

    let permissions = fs::metadata(&source).unwrap().permissions();
    let mut readonly = permissions.clone();
    readonly.set_readonly(true);
    fs::set_permissions(&source, readonly).unwrap();
    let result = session.record(set_style(case.0, "16"));
    fs::set_permissions(&source, permissions).unwrap();
    let after_point = session.client.checkpoint();
    let after = session.style("row_gap");
    assert_eq!(
        (after_point, after, fs::read_to_string(&source).unwrap()),
        (point, before, original),
        "unwritable source changed the checkpoint or UIKit: {result:?}"
    );
    let Ok(exact_session::api::Answer::Host(answer)) = result else {
        panic!("expected a named edit refusal: {result:?}");
    };
    let refused: Answer = serde_json::from_value(answer).unwrap();
    let diagnostic = refused.result.unwrap_err();
    assert!(diagnostic.message.contains("app.contract"));
    assert!(
        diagnostic.message.contains("Permission denied"),
        "{diagnostic:?}"
    );
    assert_eq!(
        build(),
        launched,
        "the refused installed candidate changed why"
    );
    let retry = session.record(set_style(case.0, "16"));
    assert!(matches!(retry, Ok(Said::Edited { .. })), "{retry:?}");
    assert_eq!(session.style("row_gap").1, "16px");
}

#[test]
#[ignore = "a simulator host observes the source shared with a second host"]
fn seeded_stale_host_cannot_overwrite_another_hosts_edit() {
    let case = properties().nth(1).unwrap();
    let (app, original) = fixture(110, case, 0);
    let dir = app.0.join("app");
    let source = dir.join("app.contract");
    let gap = format!("{}={}", case.0, case.2);
    assert_eq!(original.matches(&gap).count(), 1);
    let original = original.replacen(&gap, &format!("{gap} opacity=1"), 1);
    fs::write(&source, &original).unwrap();
    let session = Session::start(&dir);

    // The simulator host opened the shared source before the session's engine host edited it.
    assert!(matches!(
        session.answer(Record::Open("/".into())).result,
        Ok(Answered::Opened(Ok(_)))
    ));
    session.client.call(Op::Open("/".into())).unwrap();
    assert!(matches!(
        session.client.call(Op::SetStyle {
            test_id: "sample".into(),
            property: case.0.into(),
            value: "16".into(),
        }),
        Ok(Said::StyleSet(Ok(_)))
    ));
    let after_a = fs::read_to_string(&source).unwrap();
    assert_eq!(
        after_a,
        original.replacen(&gap, &format!("{}=16", case.0), 1)
    );
    let before = (session.style(case.1), session.style("opacity"));
    let point = session.client.checkpoint();
    let rejected = session.record(set_style("opacity", "0.5"));
    let after_point = session.client.checkpoint();
    let after = (session.style(case.1), session.style("opacity"));
    assert_eq!(
        (after_point, after, fs::read_to_string(&source).unwrap()),
        (point, before, after_a),
        "the stale host accepted an edit based on its private source: {rejected:?}"
    );
    let Ok(Said::Host(answer)) = rejected else {
        panic!("expected a named stale-preimage refusal: {rejected:?}");
    };
    let answer: Answer = serde_json::from_value(answer).unwrap();
    let diagnostic = answer.result.unwrap_err();
    assert_eq!(diagnostic.id, "session.refused");
    assert!(
        diagnostic.message.contains("stale source preimage"),
        "{diagnostic:?}"
    );
}

#[test]
#[ignore = "uses an outstanding native request across a typed replay and a checkpoint reopen"]
fn seeded_stale_capability_after_typed_replay_cannot_move_the_checkpoint() {
    use exact_session_host::{Completion, Verdict};

    let app = App(std::env::temp_dir().join(format!("ex-ios-capability-{}", std::process::id())));
    let dir = app.0.join("app");
    exact_session::copy_app(&exact_apple_tool::root().join("apps/notes"), &dir).unwrap();
    let source = dir.join("app.contract");
    let original = fs::read_to_string(&source).unwrap();
    let gap = "gap=8 testId=\"not-found\"";
    assert_eq!(original.matches(gap).count(), 1);
    let original = original.replacen(gap, "gap=8.0 testId=\"not-found\"", 1);
    fs::write(&source, &original).unwrap();
    let session = Session::start(&dir);
    assert!(matches!(
        session.answer(Record::Open("/nowhere".into())).result,
        Ok(Answered::Opened(Ok(_)))
    ));
    let requests = || {
        let Answered::Requests(work) = session.answer(Record::Requests).result.unwrap() else {
            panic!("expected outstanding work");
        };
        assert!(!work.is_empty(), "the old-capability check needs live work");
        work
    };
    let before = requests();
    let set = |value: &str| {
        session.record(Record::SetStyle {
            test_id: "not-found".into(),
            property: "gap".into(),
            value: value.into(),
        })
    };
    let Ok(Said::Edited { host, .. }) = set("16.00") else {
        panic!("the typed edit was refused");
    };
    let taken: Answer = serde_json::from_value(host).unwrap();
    assert!(matches!(
        taken.result,
        Ok(Answered::StyleSet(Applied::Replayed))
    ));
    let point = session.client.checkpoint();
    let fresh = requests();
    assert_ne!(fresh[0].capability, before[0].capability);
    let stale = session.answer(Record::Reply {
        capability: before[0].capability.clone(),
        reply: Completion::Response {
            status: 200,
            headers: vec![],
            body: fs::read(dir.join("data/notes.json")).unwrap(),
        },
    });
    assert!(
        matches!(
            stale.result,
            Ok(Answered::Replied(
                Verdict::WrongSession | Verdict::StaleGeneration | Verdict::UnknownCapability
            ))
        ),
        "{stale:?}"
    );
    assert_eq!(
        session.client.checkpoint(),
        point,
        "a stale reply advanced the checkpoint"
    );
    assert_eq!(requests(), fresh);
    let edited = fs::read_to_string(&source).unwrap();
    assert_ne!(edited, original);
    let reopen = || {
        session.client.call(Op::ReopenHost {
            host: "ios".into(),
            checkpoint: point.clone(),
        })
    };
    let design = session
        .dir
        .join("ios")
        .join(session.dir.file_name().unwrap())
        .join("source/app.forma");
    let saved = design.with_extension("saved");
    fs::rename(&design, &saved).unwrap();
    fs::create_dir(&design).unwrap();
    let refused = reopen();
    fs::remove_dir(&design).unwrap();
    fs::rename(&saved, &design).unwrap();
    let error = refused.unwrap_err();
    assert_eq!(error.code, Code::NotReproduced, "{error:?}");
    assert_eq!(
        error.message,
        "captured compiler input app.forma: expected a file; restore it or close and reopen the iOS host"
    );
    assert_eq!(
        session.client.checkpoint(),
        point,
        "a refused reopen dropped the journal"
    );
    assert_eq!(requests(), fresh);
    let reopened = reopen();
    assert!(
        matches!(&reopened, Ok(Said::Url(url)) if url == "/nowhere"),
        "{reopened:?}"
    );
    assert_eq!(session.client.checkpoint(), point);
    assert_eq!(fs::read_to_string(&source).unwrap(), edited);
    let gap = session.answer(Record::Style {
        test_id: "not-found".into(),
        property: "row_gap".into(),
    });
    assert!(matches!(gap.result, Ok(Answered::Style(Some(value))) if value == "16px"));
    assert!(edited.contains("gap=16.00 testId=\"not-found\""));
    assert!(matches!(set("24"), Ok(Said::Edited { .. })));
    assert!(matches!(set("16.00"), Ok(Said::Edited { .. })));
    assert_eq!(fs::read_to_string(&source).unwrap(), edited);
    assert!(matches!(set("8.0"), Ok(Said::Edited { .. })));
    assert_eq!(fs::read_to_string(source).unwrap(), original);
}
