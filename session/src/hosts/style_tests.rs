use super::super::*;
use exact_session_host::{lease::Holder, About, InPlaceStyle, ReplayHost, Unrouted};
use std::{fs, sync::atomic::AtomicBool};

const SOURCE: &str = "component App\n  view\n    column padding=12 testId=\"sample\"\n";

struct App(PathBuf);

impl App {
    fn new(case: &str) -> Self {
        let root = std::env::temp_dir().join(format!("ex-style-{case}-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("app.contract"), SOURCE).unwrap();
        Self(root)
    }

    fn source(&self) -> String {
        fs::read_to_string(self.0.join("app.contract")).unwrap()
    }
}

impl Drop for App {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

struct WrongReply {
    about: About,
    holder: Holder,
}

fn wrong_edit_reply() -> Answered {
    Answered::Opened(Err(Unrouted {
        reason: exact_location::Reason::UnknownRoute,
        detail: "another answer".into(),
        fix: "open /".into(),
    }))
}

impl Host for WrongReply {
    fn about(&self) -> &About {
        &self.about
    }

    fn send(&mut self, record: Record) -> Answer {
        let answer = match record {
            Record::Url => Answered::Url("/".into()),
            Record::Requests => Answered::Requests(vec![]),
            Record::SetToken { .. } => wrong_edit_reply(),
            Record::Close => Answered::Closed,
            other => panic!("unexpected {other:?}"),
        };
        Answer {
            at: Revisions::default(),
            result: Ok(answer),
        }
    }
}

impl InPlaceStyle for WrongReply {
    fn edit_holder(&self) -> &Holder {
        &self.holder
    }

    fn send_style(&mut self, _: Record, _: CheckedStyle<'_>) -> Answer {
        Answer {
            at: Revisions::default(),
            result: Ok(wrong_edit_reply()),
        }
    }

    fn send_token(&mut self, _: Record, _: CheckedToken<'_>) -> Answer {
        unreachable!()
    }

    fn send_inverse(&mut self, _: Record, _: &exact_session_host::SourceSplice) -> Answer {
        unreachable!("this carrier is only used for ordinary style and token edits")
    }

    fn ready(&mut self) -> Result<(), String> {
        Ok(())
    }

    fn decide_edit(&mut self, _: bool) -> Result<Option<Revisions>, String> {
        unreachable!()
    }

    fn position(&mut self, _: bool) -> Result<Reopened, String> {
        unreachable!()
    }

    fn replay_checkpoint(&mut self, _: &mut ReplayHost<'_>) -> Result<(), String> {
        unreachable!()
    }

    fn replay_style_at(&mut self, _: Record, _: &Place) -> Answer {
        unreachable!()
    }
}

#[test]
fn a_wrong_style_reply_leaves_the_first_edit_uncommitted() {
    let app = App::new("wrong-reply");
    let hosts = Hosts::default().carrier_with_in_place_style(
        "test",
        Arc::new(|app, _| {
            Ok(Box::new(WrongReply {
                about: About {
                    host: "test".into(),
                    design: exact_session_host::revision(app)?,
                    platform: None,
                    refuses: vec![],
                },
                holder: Holder::current("wrong-reply", app)?,
            }))
        }),
    );
    let mut running = Running::new(hosts, &app.0.join("hosts"), Some(&app.0), None);
    running.get("test").unwrap();
    let before = running.checkpoint("test");
    let result = running
        .edit_style(
            "test",
            Some("sample".into()),
            "padding".into(),
            "16".into(),
            None,
            None,
        )
        .unwrap();
    let Said::Host(answer) = result else {
        panic!("wrong style reply was accepted: {result:?}");
    };
    let answer: Answer = serde_json::from_value(answer).unwrap();
    let diagnostic = answer.result.unwrap_err();
    assert!(
        diagnostic.message.contains("set-style") && diagnostic.message.contains("Opened"),
        "{diagnostic:?}"
    );
    assert_eq!(app.source(), SOURCE);
    assert_eq!(running.checkpoint("test"), before);
    let held = running.get("test").unwrap();
    assert!(held.edits.is_empty() && held.journal.is_empty() && held.selection.is_empty());
}

#[test]
fn a_wrong_token_reply_writes_nothing_and_the_carrier_answers_again() {
    let app = App::new("wrong-token");
    let design = app.0.join("app.forma");
    let before = "forma sample\n\ntheme\n  accent = #123456\n";
    fs::write(&design, before).unwrap();
    let hosts = Hosts::default().carrier(
        "test",
        Arc::new(|app, _| {
            Ok(Box::new(WrongReply {
                about: About {
                    host: "test".into(),
                    design: exact_session_host::revision(app)?,
                    platform: None,
                    refuses: vec![],
                },
                holder: Holder::current("wrong-token", app)?,
            }))
        }),
    );
    let mut running = Running::new(hosts, &app.0.join("hosts"), Some(&app.0), None);
    running.get("test").unwrap();
    let checkpoint = running.checkpoint("test");
    let call = |running: &mut Running, record| {
        running
            .record("test", serde_json::to_value(record).unwrap())
            .unwrap()
    };
    let reply = call(
        &mut running,
        Record::set_token("accent".into(), "#334455".into()),
    );
    assert_eq!(
        fs::read_to_string(design).unwrap(),
        before,
        "a wrong-kind token reply saved the design"
    );
    assert_eq!(running.checkpoint("test"), checkpoint);
    let refusal = diagnostic(reply);
    assert_eq!(refusal.id, ids::SESSION_REFUSED.name);
    assert!(refusal.message.contains("Opened"), "{refusal:?}");
    assert!(
        matches!(call(&mut running, Record::Url), Said::Host(reply) if reply["result"]["Ok"]["url"] == "/")
    );
}

struct PlainSave {
    about: About,
    source: PathBuf,
    value: String,
    route: String,
    refuse_relaunch: Arc<AtomicBool>,
}

const EXTERNAL: &str = "component App\n  view\n    column padding=12 testId=\"sample\"\n      text \"External save\"\n";

impl Host for PlainSave {
    fn about(&self) -> &About {
        &self.about
    }

    fn send(&mut self, record: Record) -> Answer {
        let answer = match record {
            Record::SetStyle {
                value: exact_session_host::StyleChange::Set(value),
                ..
            } => {
                fs::write(&self.source, EXTERNAL).unwrap();
                self.value = value;
                Answered::StyleSet(exact_session_host::Applied::Kept)
            }
            Record::Open(url) => {
                self.route = url.clone();
                Answered::Opened(Ok(url))
            }
            Record::Relaunch if self.refuse_relaunch.swap(false, Ordering::Relaxed) => {
                return Answer {
                    at: Revisions::default(),
                    result: Err(Box::new(Diagnostic::new(
                        ids::SESSION_REFUSED,
                        "The carrier could not restore its launch",
                    ))),
                };
            }
            Record::Relaunch => {
                self.route = "/".into();
                self.value = "12".into();
                Answered::Relaunched
            }
            Record::Url => Answered::Url(self.route.clone()),
            Record::Requests => Answered::Requests(vec![]),
            Record::Cancelled => Answered::Cancelled(vec![]),
            Record::Style { .. } => Answered::Style(Some(self.value.clone())),
            Record::Close => Answered::Closed,
            other => panic!("unexpected {other:?}"),
        };
        Answer {
            at: Revisions::default(),
            result: Ok(answer),
        }
    }
}

fn plain_save(app: &App, refuse_relaunch: bool) -> Running {
    let refuse_relaunch = Arc::new(AtomicBool::new(refuse_relaunch));
    let hosts = Hosts::default().carrier(
        "test",
        Arc::new(move |app, _| {
            Ok(Box::new(PlainSave {
                about: About {
                    host: "test".into(),
                    design: exact_session_host::revision(app)?,
                    platform: None,
                    refuses: vec![],
                },
                source: app.join("app.contract"),
                value: "12".into(),
                route: "/".into(),
                refuse_relaunch: refuse_relaunch.clone(),
            }))
        }),
    );
    Running::new(hosts, &app.0.join("hosts"), Some(&app.0), None)
}

#[test]
fn a_plain_carrier_restores_the_checkpoint_when_a_source_save_refuses_the_edit() {
    let app = App::new("plain-save");
    let mut running = plain_save(&app, false);
    let send = |running: &mut Running, record| {
        let request = serde_json::to_value(record).unwrap();
        let Said::Host(reply) = running.record("test", request).unwrap() else {
            panic!("the carrier owes a record answer")
        };
        serde_json::from_value::<Answer>(reply)
            .unwrap()
            .result
            .unwrap()
    };
    send(&mut running, Record::Open("/kept".into()));
    let before = running.checkpoint("test");
    let refused = running.edit_style(
        "test",
        Some("sample".into()),
        "padding".into(),
        "16".into(),
        None,
        None,
    );
    assert_eq!(app.source(), EXTERNAL, "the external save survives");
    assert_eq!(running.checkpoint("test"), before);
    let shown = send(
        &mut running,
        Record::Style {
            test_id: "sample".into(),
            property: "padding".into(),
        },
    );
    assert!(
        matches!(shown, Answered::Style(Some(ref value)) if value == "12"),
        "the refused edit is still visible: {shown:?}"
    );
    assert!(matches!(send(&mut running, Record::Url), Answered::Url(url) if url == "/kept"));
    assert!(
        matches!(refused, Err(ref r) if r.message.contains("the source changed")),
        "{refused:?}"
    );
}

#[test]
fn a_carrier_that_cannot_restore_a_refused_edit_is_unavailable_until_reopen() {
    let app = App::new("failed-restore");
    let mut running = plain_save(&app, true);
    let name = "test";
    let read = |running: &mut Running| {
        running.record(
            name,
            serde_json::to_value(Record::Style {
                test_id: "sample".into(),
                property: "padding".into(),
            })
            .unwrap(),
        )
    };
    let edit = |running: &mut Running| {
        running.edit_style(
            name,
            Some("sample".into()),
            "padding".into(),
            "16".into(),
            None,
            None,
        )
    };
    running
        .record(
            name,
            serde_json::to_value(Record::Open("/kept".into())).unwrap(),
        )
        .unwrap();
    let checkpoint = running.checkpoint(name);
    let refusal = edit(&mut running).unwrap_err();
    assert!(
        refusal.message.contains("the source changed"),
        "{refusal:?}"
    );
    assert!(
        refusal.message.contains("could not restore its launch"),
        "{refusal:?}"
    );
    assert_eq!(app.source(), EXTERNAL);
    assert_eq!(running.checkpoint(name), checkpoint);
    let next = read(&mut running);
    assert!(
        matches!(next, Err(ref error) if *error == refusal),
        "the unrestored carrier answered a read: {next:?}"
    );
    assert_eq!(edit(&mut running).unwrap_err(), refusal);
    assert_eq!(running.checkpoint(name), checkpoint);
    assert!(matches!(running.reopen(name, &checkpoint), Ok(Said::Url(url)) if url == "/kept"));
    assert!(
        matches!(read(&mut running), Ok(Said::Host(reply)) if reply["result"]["Ok"]["style"] == "12")
    );
    assert_eq!(app.source(), EXTERNAL);
}

#[derive(Clone, Copy)]
enum Read {
    Site,
    Unsupported,
    Closed,
    Recovery,
    MissingNumber,
    MissingKeys,
}

struct StagedSelection {
    about: About,
    source: PathBuf,
    read: Read,
    selected: bool,
    value: String,
}

impl StagedSelection {
    fn found(&self) -> exact_session_host::selection::Found {
        use exact_session_host::selection::Found;
        let text = fs::read_to_string(&self.source).unwrap();
        let sources = crate::authored::Sources::read(self.source.parent().unwrap()).unwrap();
        let file = "app.contract".to_string();
        let site = exact_engine_api::Site {
            declaration: None,
            source: exact_engine_api::Source {
                file: 0,
                start: text.find("column ").unwrap() as u32,
                end: text.trim_end().len() as u32,
            },
            tokens: vec![],
            contract_revision: None,
            instance: None,
        };
        Found {
            identity: sources.identity(Place::at(file.clone(), &site), vec![], None),
            node: exact_engine_api::Mounted {
                use_id: None,
                site: 1,
                keys: Some(vec![]),
                node: Some(0),
                test_id: None,
            },
            file,
            site,
            source_revision: sources.revision().into(),
        }
    }

    fn recovery() -> Diagnostic {
        Diagnostic::new(ids::SESSION_REFUSED, "The staged selection recovery failed").fix(
            Fix::command(
                "Inspect the recovery",
                Applicability::None,
                ["exact", "leases"],
            ),
        )
    }
}

impl Host for StagedSelection {
    fn about(&self) -> &About {
        &self.about
    }

    fn send(&mut self, record: Record) -> Answer {
        use exact_session_host::selection::Candidate;
        let at = Revisions {
            applied: 7,
            presented: 7,
        };
        let result = match record {
            Record::SelectNode(Candidate::Site(_)) if matches!(self.read, Read::Recovery) => {
                Err(Self::recovery())
            }
            Record::SelectNode(candidate) => {
                self.selected = true;
                let mut found = self.found();
                if matches!(candidate, Candidate::Site(_)) {
                    match self.read {
                        Read::MissingNumber => found.node.node = None,
                        Read::MissingKeys => found.node.keys = None,
                        _ => {}
                    }
                }
                Ok(Answered::SelectionRead(Ok(found)))
            }
            Record::Selected {
                expected,
                property: None,
            } => {
                let found = self.found();
                assert!(self.selected && expected.matches(&found.node));
                assert_eq!(expected.source_revision, found.source_revision);
                match self.read {
                    Read::Site => Ok(Answered::Inspected {
                        file: found.file,
                        site: found.site,
                    }),
                    Read::Unsupported => Err(self.about.refusal("inspect")),
                    Read::Closed => Err(Diagnostic::new(
                        ids::CLI_INTERNAL,
                        "The carrier has closed",
                    )
                    .fix(Fix::command(
                        "Start the carrier",
                        Applicability::None,
                        ["exact", "help", "open"],
                    ))),
                    Read::Recovery | Read::MissingNumber | Read::MissingKeys => unreachable!(),
                }
            }
            Record::Url => Ok(Answered::Url("/".into())),
            Record::Requests => Ok(Answered::Requests(vec![])),
            Record::Close => Ok(Answered::Closed),
            Record::Cancelled => Ok(Answered::Cancelled(vec![])),
            Record::Relaunch => {
                self.value = "12".into();
                Ok(Answered::Relaunched)
            }
            Record::Style { .. } => Ok(Answered::Style(Some(self.value.clone()))),
            other => panic!("unexpected {other:?}"),
        };
        Answer {
            at,
            result: result.map_err(Box::new),
        }
    }
}

impl exact_session_host::StagedStyle for StagedSelection {
    fn staged_style(
        &mut self,
        _: Record,
        _: &str,
        _: Box<dyn FnOnce() -> Result<(), String> + '_>,
    ) -> Result<StyleAccepted, (Revisions, Box<Diagnostic>)> {
        panic!("a selected declaration must never stage by test id")
    }
}

impl exact_session_host::StagedStyleAt for StagedSelection {
    fn staged_style_at(
        &mut self,
        record: Record,
        place: &Place,
        source_digest: &str,
        commit: Box<dyn FnOnce() -> Result<(), String> + '_>,
    ) -> Result<StyleAccepted, (Revisions, Box<Diagnostic>)> {
        let at = Revisions {
            applied: 7,
            presented: 7,
        };
        assert_eq!(
            source_digest,
            exact_session_host::revision_of(&[], &fs::read(&self.source).unwrap())
        );
        let found = self.found();
        assert_eq!(place, &found.place());
        commit().map_err(|error| (at, Box::new(Diagnostic::new(ids::SESSION_REFUSED, error))))?;
        self.replay_style_at(record, place).result.unwrap();
        Ok(StyleAccepted {
            at,
            applied: exact_session_host::Applied::Replayed,
            url: "/".into(),
            work: vec![],
        })
    }

    fn replay_style_at(&mut self, record: Record, place: &Place) -> Answer {
        let Record::SetStyle {
            test_id,
            value: exact_session_host::StyleChange::Set(value),
            ..
        } = record
        else {
            panic!("unexpected replay {record:?}")
        };
        assert_eq!(test_id, "node 0");
        assert_eq!(place.file, "app.contract");
        assert_eq!(
            &SOURCE[place.start as usize..place.end as usize],
            "column padding=12 testId=\"sample\""
        );
        self.value = value;
        Answer {
            at: Revisions {
                applied: 7,
                presented: 7,
            },
            result: Ok(Answered::StyleSet(exact_session_host::Applied::Replayed)),
        }
    }

    fn scoped_calls(&mut self) -> Option<&mut dyn exact_session_host::HostedCalls> {
        None
    }
}

fn staged_for(app: &Path, read: Read, name: &str) -> Running {
    let carrier = name.to_owned();
    let hosts = Hosts::default().carrier_with_staged_style(
        name,
        Arc::new(move |app, _| {
            Ok(Launched::StagedAt(Box::new(StagedSelection {
                about: About {
                    host: carrier.clone(),
                    design: exact_session_host::revision(app)?,
                    platform: None,
                    refuses: vec![],
                },
                source: app.join("app.contract"),
                read,
                selected: false,
                value: "12".into(),
            })))
        }),
    );
    let mut running = Running::new(hosts, &app.join("hosts"), Some(app), None);
    running.get(name).unwrap();
    assert!(matches!(
        running.selection(
            name,
            Query::Select(exact_session_host::selection::Target::Node(0))
        ),
        Ok(Said::Selection(Ok(Selection::Mounted(_))))
    ));
    running
}

fn staged(app: &Path, read: Read) -> Running {
    staged_for(app, read, "test")
}

#[test]
fn the_staged_carrier_refuses_undo_without_touching_its_edit() {
    let app = App::new("unsupported-inverse");
    let mut running = staged_for(&app.0, Read::Site, "ios");
    let changed = running
        .edit_style("ios", None, "padding".into(), "16".into(), None, None)
        .unwrap();
    assert!(matches!(changed, Said::Edited { .. }));
    let before = (app.source(), running.checkpoint("ios"));
    let refused = diagnostic(running.undo("ios", None).unwrap());
    assert_eq!(refused.id, ids::CLI_HOST_UNSUPPORTED.name);
    assert_eq!(refused.message, "`undo` does not run on `ios`");
    assert_eq!((app.source(), running.checkpoint("ios")), before);
}

fn change_held_style(running: &mut Running) -> Said {
    running
        .edit_style("test", None, "padding".into(), "16".into(), None, None)
        .unwrap()
}

fn diagnostic(said: Said) -> Box<Diagnostic> {
    let Said::Host(reply) = said else {
        panic!("expected a host refusal: {said:?}");
    };
    serde_json::from_value::<Answer>(reply)
        .unwrap()
        .result
        .unwrap_err()
}

#[test]
fn a_staged_carrier_reads_and_journals_the_selected_place() {
    let app = App::new("staged-place");
    let linked = app.0.join("linked");
    std::os::unix::fs::symlink(".", &linked).unwrap();
    let mut running = staged(&linked, Read::Site);
    let reply = change_held_style(&mut running);
    assert!(
        matches!(&reply, Said::Edited { place: Some(place), .. } if place.file == "app.contract"),
        "the staged carrier selected a node but could not edit it: {reply:?}"
    );
    let held = running.get("test").unwrap();
    assert!(
        matches!(held.journal.last(), Some(Sent::Styled(_, file, Some(place))) if file == "app.contract" && place.file == *file),
        "linked app journal must name the relative file, got {:?}",
        held.journal.last().and_then(|sent| match sent {
            Sent::Styled(_, file, _) => Some(file),
            _ => None,
        })
    );
    assert!(app.source().contains("padding=16"));
    let checkpoint = running.checkpoint("test");
    assert!(matches!(running.reopen("test", &checkpoint), Ok(Said::Url(url)) if url == "/"));
    let style = Record::Style {
        test_id: "sample".into(),
        property: "padding".into(),
    };
    let Said::Host(reply) = running
        .record("test", serde_json::to_value(style).unwrap())
        .unwrap()
    else {
        panic!("the staged carrier owes an observation")
    };
    assert!(matches!(
        serde_json::from_value::<Answer>(reply).unwrap().result,
        Ok(Answered::Style(Some(value))) if value == "16"
    ));
    assert_eq!(running.checkpoint("test"), checkpoint);
}

#[test]
fn a_staged_carrier_names_an_unsupported_selection_reader() {
    let app = App::new("staged-unsupported");
    let mut running = staged(&app.0, Read::Unsupported);
    let checkpoint = running.checkpoint("test");
    let refusal = diagnostic(change_held_style(&mut running));
    assert_eq!(refusal.id, ids::CLI_HOST_UNSUPPORTED.name, "{refusal:?}");
    assert_eq!(running.checkpoint("test"), checkpoint);
    assert_eq!(app.source(), SOURCE);
}

#[test]
fn a_style_edit_preserves_the_carrier_selection_diagnostic() {
    for (case, read, id, message, fix) in [
        (
            "closed",
            Read::Closed,
            ids::CLI_INTERNAL,
            "The carrier has closed",
            "Start the carrier",
        ),
        (
            "recovery",
            Read::Recovery,
            ids::SESSION_REFUSED,
            "The staged selection recovery failed",
            "Inspect the recovery",
        ),
    ] {
        let app = App::new(case);
        let mut running = staged(&app.0, read);
        let checkpoint = running.checkpoint("test");
        let refusal = diagnostic(change_held_style(&mut running));
        assert_eq!(refusal.id, id.name, "{refusal:?}");
        assert_eq!(refusal.message, message);
        assert_eq!(refusal.fixes[0].title, fix);
        assert_eq!(running.checkpoint("test"), checkpoint);
        assert_eq!(app.source(), SOURCE);
    }
}

#[test]
fn an_incomplete_mounted_reply_is_a_protocol_diagnostic_and_reads_continue() {
    for (case, read) in [
        ("missing-number", Read::MissingNumber),
        ("missing-keys", Read::MissingKeys),
    ] {
        let app = App::new(case);
        let mut running = staged(&app.0, read);
        let checkpoint = running.checkpoint("test");
        let refusal = diagnostic(change_held_style(&mut running));
        assert_eq!(refusal.id, ids::SESSION_REFUSED.name, "{refusal:?}");
        assert!(
            refusal.message.contains("no mounted identity"),
            "{refusal:?}"
        );
        let next = running.record("test", serde_json::to_value(Record::Url).unwrap());
        assert!(matches!(next, Ok(Said::Host(reply)) if reply["result"]["Ok"]["url"] == "/"));
        assert_eq!(running.checkpoint("test"), checkpoint);
        assert_eq!(app.source(), SOURCE);
    }
}

#[test]
fn a_held_style_scrub_compiles_and_publishes_only_the_last_value() {
    use crate::{paint_requests::Ingress, Msg};
    for (count, barrier) in [(8, false), (64, false), (8, true)] {
        let app = App::new("held-scrub");
        let mut running = staged_for(&app.0, Read::Site, "web");
        let queue = Ingress::new(Some(&app.0));
        let (actor, messages) = mpsc::channel();
        let (tell, _) = mpsc::channel();
        let started = std::time::Instant::now();
        for offset in 0..count {
            let op = api::Op::EditStyle {
                host: Some("web".into()),
                test_id: None,
                property: "padding".into(),
                value: (12 + offset).to_string().into(),
                expect: None,
            };
            if barrier && offset != 0 {
                let selection = api::Op::Selection {
                    host: Some("web".into()),
                    query: Query::Select(exact_session_host::selection::Target::Node(0)),
                };
                assert!(queue
                    .send(&actor, Msg::Call(offset, Ok(selection), tell.clone()))
                    .is_ok());
            }
            assert!(queue
                .send(&actor, Msg::Call(offset, Ok(op), tell.clone()))
                .is_ok());
        }
        let mut published = 0;
        for message in messages.try_iter() {
            let result = match message {
                Msg::Call(
                    _,
                    Ok(api::Op::EditStyle {
                        host: Some(host),
                        test_id,
                        property,
                        value,
                        expect,
                    }),
                    _,
                ) => running.edit_style(&host, test_id, property, value, expect.as_deref(), None),
                Msg::Call(
                    _,
                    Ok(api::Op::Selection {
                        host: Some(host),
                        query,
                    }),
                    _,
                ) => running.selection(&host, query),
                Msg::Edit(_, host, record, _, permit) => {
                    running.checked_edit(&host, record, &permit)
                }
                _ => panic!("the actor expects a style edit"),
            };
            if matches!(result.unwrap(), Said::Edited { .. }) {
                published += 1;
            }
        }
        assert!(app.source().contains(&format!("padding={}", 11 + count)));
        let check = || {
            assert_eq!(
                published, 1,
                "{count} queued values compiled and published {published} edits"
            )
        };
        if barrier {
            assert_eq!(
                published, count,
                "the barrier seed must publish every value"
            );
        } else {
            check();
        }
        eprintln!("{count} queued values, {published} candidate compiles and publications, {:?}, barrier={barrier}", started.elapsed());
    }
}

#[cfg(unix)]
#[test]
fn refused_web_candidate_does_not_expose_an_external_package_path() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("app");
    let package = dir.path().join("package");
    fs::create_dir_all(app.join("node_modules")).unwrap();
    fs::create_dir(&package).unwrap();
    fs::write(
        app.join("package.json"),
        r#"{"dependencies":{"badges":"file:../package"}}"#,
    )
    .unwrap();
    fs::write(
        package.join("package.json"),
        r#"{"name":"badges","version":"1.0.0"}"#,
    )
    .unwrap();
    fs::write(package.join("badges.forma"), "forma badges\n").unwrap();
    std::os::unix::fs::symlink(&package, app.join("node_modules/badges")).unwrap();
    let source = r#"use Badge from "badges"
component App
  view
    column
      Badge(id="a", w=1)
      Badge(id="b", w=1)
"#;
    let badge = r#"component Badge
  props
    id: string
    w: number
  view
    text id testId=id margin-top=w widows=w
"#;
    fs::write(app.join("app.contract"), source).unwrap();
    fs::write(package.join("index.contract"), badge).unwrap();
    let hosts = Hosts::default().carrier_with_in_place_style(
        "web",
        Arc::new(|app, _| {
            Ok(Box::new(WrongReply {
                about: About {
                    host: "web".into(),
                    design: exact_session_host::revision(app)?,
                    platform: None,
                    refuses: vec![],
                },
                holder: Holder::current("linked-package-refusal", app)?,
            }))
        }),
    );
    let mut running = Running::new(hosts, &app.join("hosts"), Some(&app), None);
    running.get("web").unwrap();
    let before = running.checkpoint("web");
    let refused = diagnostic(
        running
            .edit_style(
                "web",
                Some("b".into()),
                "margin-top".into(),
                "0".into(),
                None,
                None,
            )
            .unwrap(),
    );
    assert!(
        refused.message.contains("`widows` is a positive integer"),
        "{refused:?}"
    );
    let range = refused.range.unwrap();
    assert_eq!(range.file, "badges/index.contract");
    assert_eq!(range.line, 6);
    assert_eq!(running.checkpoint("web"), before);
    assert_eq!(
        fs::read_to_string(app.join("app.contract")).unwrap(),
        source
    );
    assert_eq!(
        fs::read_to_string(package.join("index.contract")).unwrap(),
        badge
    );
}

const BADGE: &str =
    "component Badge\n  props\n    id: string\n    alpha: number\n  view\n    text id testId=id opacity=alpha\n";
const CALLERS: &str = r#"use Badge from "./badge.contract"
component App
  view
    column
      Badge(id="a", alpha=0.5)
      Badge(id="b", alpha=0.5)
"#;

/// The page an in-place carrier holds: its copy of `app.contract`, and what a reopen asked it
/// to write.
#[derive(Default)]
struct Page {
    text: String,
    offered: Option<String>,
    inverses: Vec<exact_session_host::SourceSplice>,
    declarations: Vec<Place>,
}

/// An in-place carrier whose selection is the body of the second `Badge` use. Each read
/// compiles the app as it is on disk, so the use id, the plan node and both source ranges
/// are the compiler's.
struct SharedInstance {
    about: About,
    holder: Holder,
    app: PathBuf,
    launched: String,
    page: Arc<std::sync::Mutex<Page>>,
}

const AT: Revisions = Revisions {
    applied: 1,
    presented: 1,
};

fn style_set() -> Answer {
    Answer {
        at: AT,
        result: Ok(Answered::StyleSet(exact_session_host::Applied::Kept)),
    }
}

impl SharedInstance {
    fn found(&self) -> exact_session_host::selection::Found {
        let (_, map) = contract::compile_path_mapped(&self.app.join("app.contract")).unwrap();
        let sources = crate::authored::Sources::read(&self.app).unwrap();
        let source = |path: &Path, (head, end): (contract_syntax::Span, contract_syntax::Span)| {
            let text = fs::read_to_string(path).unwrap();
            let at = |line: u32, col: u32| {
                let before = text.split_inclusive('\n').take(line as usize - 1);
                before.map(str::len).sum::<usize>() + col as usize - 1
            };
            let (start, end) = (at(head.line, head.col), at(end.line, end.end_col));
            let source = exact_engine_api::Source {
                file: 0,
                start: start as u32,
                end: end as u32,
            };
            (source, text[start..end].to_owned())
        };
        let bodies: Vec<_> = (0..)
            .map_while(|site| Some((site, map.node(site)?)))
            .filter(|(_, (path, _))| path.ends_with("badge.contract"))
            .map(|(site, (path, span))| (site, source(path, span).0))
            .collect();
        let [(node, body)] = bodies[..] else {
            panic!("Badge must compile to one shared body: {bodies:?}")
        };
        let (use_id, call) = (0..)
            .map_while(|id| Some((id, map.component_use(exact_plan::ComponentUsesId(id))?)))
            .map(|(id, (path, span))| (id, source(path, span)))
            .find(|(_, (_, text))| text.starts_with("Badge(id=\"b\""))
            .map(|(id, (call, _))| (id, call))
            .expect("the second Badge use");
        let site = exact_engine_api::Site {
            declaration: None,
            source: body,
            tokens: vec![],
            contract_revision: None,
            instance: Some(exact_engine_api::ComponentUseSource {
                use_id,
                source: call.clone(),
                file: Some("app.contract".into()),
            }),
        };
        let file = "badge.contract".to_string();
        let mut identity = sources
            .identity(Place::at(file.clone(), &site), vec![], Some("b"))
            .unwrap();
        identity.use_id = Some(use_id);
        identity.call = sources.caller(Place {
            file: "app.contract".into(),
            start: call.start,
            end: call.end,
        });
        exact_session_host::selection::Found {
            identity: Some(identity),
            node: exact_engine_api::Mounted {
                use_id: Some(use_id),
                site: node as u64,
                keys: Some(vec![]),
                node: Some(3),
                test_id: Some("b".into()),
            },
            file,
            site,
            source_revision: sources.revision().into(),
        }
    }
}

impl Host for SharedInstance {
    fn about(&self) -> &About {
        &self.about
    }

    fn send(&mut self, record: Record) -> Answer {
        let result = match record {
            Record::SelectNode(_) => Answered::SelectionRead(Ok(self.found())),
            Record::Selected {
                expected,
                property: None,
            } => {
                let found = self.found();
                assert!(expected.matches(&found.node));
                Answered::Inspected {
                    file: found.file,
                    site: found.site,
                }
            }
            Record::Open(url) => Answered::Opened(Ok(url)),
            Record::Url => Answered::Url("/".into()),
            Record::Requests => Answered::Requests(vec![]),
            Record::Close => Answered::Closed,
            other => panic!("unexpected {other:?}"),
        };
        Answer {
            at: AT,
            result: Ok(result),
        }
    }
}

impl InPlaceStyle for SharedInstance {
    fn edit_holder(&self) -> &Holder {
        &self.holder
    }

    fn send_style(&mut self, _: Record, checked: CheckedStyle<'_>) -> Answer {
        let mut page = self.page.lock().unwrap();
        assert!(checked.selected && (checked.claim)());
        assert_eq!(
            checked.before, page.text,
            "the edit's preimage is the page's caller"
        );
        page.offered = Some(checked.after.to_owned());
        style_set()
    }

    fn send_token(&mut self, _: Record, _: CheckedToken<'_>) -> Answer {
        unreachable!("the fixture edits no design token")
    }

    fn send_inverse(&mut self, _: Record, splice: &exact_session_host::SourceSplice) -> Answer {
        let mut page = self.page.lock().unwrap();
        page.text = splice
            .apply(&page.text)
            .expect("the forward splice fits the page");
        page.inverses.push(splice.clone());
        style_set()
    }

    fn ready(&mut self) -> Result<(), String> {
        Ok(())
    }

    fn decide_edit(&mut self, accept: bool) -> Result<Option<Revisions>, String> {
        let mut page = self.page.lock().unwrap();
        if let Some(after) = page.offered.take().filter(|_| accept) {
            page.text = after;
        }
        self.about.design = exact_session_host::revision(&self.app)?;
        Ok(None)
    }

    fn position(&mut self, _: bool) -> Result<Reopened, String> {
        Ok(Reopened {
            at: AT,
            url: "/".into(),
            work: vec![],
        })
    }

    fn replay_checkpoint(&mut self, replay: &mut ReplayHost<'_>) -> Result<(), String> {
        self.page.lock().unwrap().text = self.launched.clone();
        replay(self)
    }

    fn replay_style_at(&mut self, _: Record, place: &Place) -> Answer {
        self.page.lock().unwrap().declarations.push(place.clone());
        style_set()
    }
}

#[derive(Clone, Copy, PartialEq)]
enum HeldSeed {
    None,
    /// The selection keeps its pre-edit caller, as when a shift skipped other files.
    Unshifted,
    /// Reopen loses the argument mark and replays the style at the shared declaration.
    DeclarationReplay,
}

/// Two held argument edits of the second `Badge` use, then a reopen of the last checkpoint.
fn held_argument_edits(seed: HeldSeed) -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().canonicalize().unwrap();
    fs::write(app.join("app.contract"), CALLERS).unwrap();
    fs::write(app.join("badge.contract"), BADGE).unwrap();
    let page = Arc::new(std::sync::Mutex::new(Page::default()));
    let carrier = page.clone();
    let hosts = Hosts::default().carrier_with_in_place_style(
        "web",
        Arc::new(move |app, _| {
            let launched = fs::read_to_string(app.join("app.contract")).unwrap();
            carrier.lock().unwrap().text = launched.clone();
            Ok(Box::new(SharedInstance {
                about: About {
                    host: "web".into(),
                    design: exact_session_host::revision(app)?,
                    platform: None,
                    refuses: vec![],
                },
                holder: Holder::current("shared-instance", app)?,
                app: app.to_path_buf(),
                launched,
                page: carrier.clone(),
            }))
        }),
    );
    let mut running = Running::new(hosts, &app.join("hosts"), Some(&app), None);
    running.get("web").unwrap();
    let target = exact_session_host::selection::Target::TestId("b".into());
    let selected = running.selection("web", Query::Select(target)).unwrap();
    assert!(
        matches!(&selected, Said::Selection(Ok(Selection::Mounted(s))) if s.node.use_id.is_some()),
        "{selected:?}"
    );
    let held = |running: &mut Running| {
        let held = running.get("web").unwrap();
        held.selection
            .last()
            .and_then(|(_, id)| id.clone())
            .unwrap()
    };
    let edit = |running: &mut Running, was: &str, value: &str| {
        let property = "opacity".into();
        let said = running.edit_style("web", None, property, value.into(), Some(was), None);
        match said.unwrap() {
            Said::Edited {
                place: Some(place), ..
            } if place.file == "app.contract" => Ok(()),
            Said::Host(reply) => {
                let refused = serde_json::from_value::<Answer>(reply).unwrap().result;
                Err(format!(
                    "{was} -> {value} refused: {:?}",
                    refused.unwrap_err().message
                ))
            }
            other => Err(format!("{was} -> {value} answered {other:?}")),
        }
    };
    let file = |name: &str| fs::read_to_string(app.join(name)).unwrap();
    let before = held(&mut running);
    edit(&mut running, "0.5", "0.75")?;
    let caller =
        |alpha: &str| CALLERS.replace("\"b\", alpha=0.5", &format!("\"b\", alpha={alpha}"));
    assert_eq!(file("app.contract"), caller("0.75"));
    // The edit lengthened the caller in app.contract; the selected body did not move.
    let shifted = held(&mut running);
    let (was, now) = (before.call.unwrap(), shifted.call.clone().unwrap());
    assert_eq!(shifted.place, before.place);
    assert_eq!(now.place.file, "app.contract");
    assert_eq!(
        (now.place.start, now.place.end),
        (was.place.start, was.place.end + 1)
    );
    assert_ne!(now.revision, was.revision);
    if seed == HeldSeed::Unshifted {
        running.get("web").unwrap().selection.pop();
    }
    edit(&mut running, "0.75", "0.9")?;
    assert_eq!(file("app.contract"), caller("0.9"));
    assert_eq!(file("badge.contract"), BADGE);
    let held = running.get("web").unwrap();
    let forward: Vec<_> = held
        .edits
        .iter()
        .map(|edit| edit.saved().splice.clone())
        .collect();
    if seed == HeldSeed::DeclarationReplay {
        for edit in &mut held.edits {
            edit.source = Some(super::super::undo::UndoEdit::Barrier);
        }
    }
    let checkpoint = running.checkpoint("web");
    let reopened = running.reopen("web", &checkpoint);
    assert!(
        matches!(&reopened, Ok(Said::Url(url)) if url == "/"),
        "{reopened:?}"
    );
    let page = page.lock().unwrap();
    if !page.declarations.is_empty() {
        return Err(format!(
            "reopen replayed the style at {:?}",
            page.declarations
        ));
    }
    let splice = |s: &exact_session_host::SourceSplice| {
        (
            s.file.clone(),
            s.start,
            s.was.clone(),
            s.written.clone(),
            s.after_sha256.clone(),
        )
    };
    let sent: Vec<_> = page.inverses.iter().map(splice).collect();
    assert_eq!(sent, forward.iter().map(splice).collect::<Vec<_>>());
    assert_eq!(sent.len(), 2);
    assert!(sent.iter().all(|(file, ..)| file == "app.contract"));
    assert_eq!(page.text, caller("0.9"));
    assert_eq!(running.checkpoint("web"), checkpoint);
    assert_eq!(
        (file("app.contract"), file("badge.contract")),
        (caller("0.9"), BADGE.into())
    );
    Ok(())
}

#[test]
fn two_held_argument_edits_shift_their_caller_and_reopen_replays_their_splices() {
    held_argument_edits(HeldSeed::None).unwrap();
}

#[test]
fn seeded_an_unshifted_caller_refuses_the_second_held_argument_edit() {
    let refused = held_argument_edits(HeldSeed::Unshifted).unwrap_err();
    assert!(
        refused.starts_with("0.75 -> 0.9 refused: \"selection.use-changed"),
        "{refused}"
    );
}

#[test]
fn seeded_a_declaration_replay_of_an_argument_edit_is_refused() {
    let refused = held_argument_edits(HeldSeed::DeclarationReplay).unwrap_err();
    assert!(
        refused.starts_with("reopen replayed the style at [Place { file: \"badge.contract\""),
        "{refused}"
    );
}
