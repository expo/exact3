use super::*;
use exact_session_host::{About, Completion, HostWake, HostedCalls, ScopedStyle, StagedStyle};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

#[path = "hosts_tests/secure_journal_tests.rs"]
mod secure_journal_tests;

struct Staged {
    about: About,
    entries: Arc<AtomicUsize>,
    answer: u64,
    pending: bool,
    relaunches: Arc<AtomicUsize>,
    greeting: String,
    watch: Option<mpsc::Sender<()>>,
    work: Vec<Work<CapabilityInfo>>,
    replayed_work: Option<Vec<Work<CapabilityInfo>>>,
    work_on_wake: Option<Work<CapabilityInfo>>,
    replay_manifest: Option<PathBuf>,
}

impl Staged {
    fn new() -> Self {
        Self {
            about: About {
                host: "staged".into(),
                design: String::new(),
                platform: None,
                refuses: vec![],
            },
            entries: Arc::default(),
            answer: 0,
            pending: false,
            relaunches: Arc::default(),
            greeting: String::new(),
            watch: None,
            work: vec![],
            replayed_work: None,
            work_on_wake: None,
            replay_manifest: None,
        }
    }

    fn revisions(&self) -> Revisions {
        Revisions {
            applied: self.answer,
            presented: self.answer,
        }
    }
}

impl Host for Staged {
    fn about(&self) -> &About {
        &self.about
    }

    fn send(&mut self, record: Record) -> Answer {
        let result = match record {
            Record::Open(url) => {
                self.answer = u64::from(!self.pending);
                Answered::Opened(Ok(url))
            }
            Record::Relaunch => {
                self.relaunches.fetch_add(1, Relaxed);
                self.answer = 0;
                self.pending = false;
                Answered::Relaunched
            }
            Record::SetStyle { .. } if self.replay_manifest.is_some() => {
                let manifest = self.replay_manifest.as_ref().unwrap();
                if !manifest.is_file() {
                    return Answer {
                        at: self.revisions(),
                        result: Err(Box::new(Diagnostic::new(
                            ids::SESSION_REFUSED,
                            "app.json is missing; restore it",
                        ))),
                    };
                }
                Answered::StyleSet(exact_session_host::Applied::Replayed)
            }
            Record::Cancelled => Answered::Cancelled(vec![]),
            Record::Inspect(id) => {
                self.answer += 1;
                return Answer {
                    at: self.revisions(),
                    result: Err(Box::new(Diagnostic::new(ids::SESSION_NO_TARGET, id))),
                };
            }
            Record::Texts(id) if id == "pump" => {
                self.answer += 1;
                Answered::Texts(vec!["settled".into()])
            }
            Record::Texts(id) if id == "watch" => {
                if let Some(watch) = &self.watch {
                    let _ = watch.send(());
                }
                Answered::Texts(if self.answer == 0 {
                    vec![]
                } else {
                    vec!["settled".into()]
                })
            }
            Record::Texts(_) => Answered::Texts(vec![self.greeting.clone()]),
            Record::Url => Answered::Url("/".into()),
            Record::Requests => Answered::Requests(self.work.clone()),
            Record::Reply { capability, .. } => {
                self.work.retain(|work| work.capability != capability);
                Answered::Replied(exact_session_host::Verdict::Accepted)
            }
            Record::Close => Answered::Closed,
            other => panic!("unexpected {other:?}"),
        };
        Answer {
            at: self.revisions(),
            result: Ok(result),
        }
    }
}

impl StagedStyle for Staged {
    fn staged_style(
        &mut self,
        _: Record,
        _: &str,
        _: Box<dyn FnOnce() -> Result<(), String> + '_>,
    ) -> Result<StyleAccepted, (Revisions, Box<Diagnostic>)> {
        panic!("the read fixture stages no edits")
    }
}

impl ScopedStyle for Staged {
    fn calls(&mut self) -> &mut dyn HostedCalls {
        self.entries.fetch_add(1, Relaxed);
        self
    }
}

impl HostedCalls for Staged {
    fn replay_point(&self) -> ReplayPoint {
        ReplayPoint {
            events: 0,
            edits: 0,
            answer: self.answer,
            pending_calls: self.pending,
        }
    }

    fn observe(&mut self) -> Result<Reopened, String> {
        Ok(Reopened {
            at: self.revisions(),
            url: "/".into(),
            work: self.work.clone(),
        })
    }

    fn reopen(&mut self, at: ReplayPoint, check: ReplayCheck<'_>) -> Result<Reopened, String> {
        if at.pending_calls {
            return Err("the checkpoint has outstanding app calls".into());
        }
        let mut observed = self.observe()?;
        if let Some(work) = &self.replayed_work {
            observed.work.clone_from(work);
        }
        (check.reached)(observed.url.clone(), &observed.work)?;
        if !check
            .texts
            .iter()
            .all(|(_, _, expected)| expected == &[self.greeting.clone()])
        {
            return Err("candidate text differs".into());
        }
        Ok(observed)
    }

    fn set_wake(&mut self, _: Option<HostWake>) {}
    fn wake(&mut self) -> Result<(), String> {
        if let Some(work) = self.work_on_wake.take() {
            self.answer += 1;
            self.work.push(work);
        }
        Ok(())
    }
}

fn replay_entries(records: usize, select_replay: bool) -> Result<(), String> {
    let entries = Arc::new(AtomicUsize::new(0));
    let counted = entries.clone();
    let hosts = Hosts::default().carrier_with_staged_style(
        "staged",
        Arc::new(move |_, _| {
            let host = Box::new(Staged {
                entries: counted.clone(),
                ..Staged::new()
            });
            Ok(if select_replay {
                Launched::Scoped(host)
            } else {
                host.into()
            })
        }),
    );
    let mut running = Running::new(hosts, Path::new("."), None, None);
    let start = std::time::Instant::now();
    for _ in 0..records {
        let said = running.record("staged", serde_json::to_value(Record::Url).unwrap());
        assert!(matches!(said, Ok(Said::Host(_))));
    }
    // The fixture has no resource directory to remove.
    running.held.clear();
    let entries = entries.load(Relaxed);
    eprintln!(
        "{records} ordinary records: {entries} replay entries, {:?}",
        start.elapsed()
    );
    if entries != 0 {
        return Err(format!(
            "staged style does not select replay, got {entries} entries"
        ));
    }
    Ok(())
}

#[test]
fn a_staged_host_without_replay_uses_no_replay_entry() {
    for records in [100, 800] {
        replay_entries(records, false).unwrap();
        let error = replay_entries(records, true).unwrap_err();
        assert!(
            error.contains(&format!("got {} entries", records + 3)),
            "{error}"
        );
    }
}

#[test]
fn a_checkpoint_is_bound_to_the_host_that_recorded_the_answer() {
    let launches = AtomicUsize::new(0);
    let hosts = Hosts::default().carrier_with_staged_style(
        "staged",
        Arc::new(move |_, _| {
            Ok(Launched::Scoped(Box::new(Staged {
                greeting: format!("answer {}", launches.fetch_add(1, Relaxed)),
                ..Staged::new()
            })))
        }),
    );
    let mut running = Running::new(hosts, Path::new("."), None, None);
    let open = |running: &mut Running, greeting: &str| {
        running
            .record(
                "staged",
                serde_json::to_value(Record::Open("/".into())).unwrap(),
            )
            .unwrap();
        let read = running
            .record(
                "staged",
                serde_json::to_value(Record::Texts("greeting".into())).unwrap(),
            )
            .unwrap();
        let Said::Host(read) = read else {
            panic!("host has no text answer")
        };
        let read: Answer = serde_json::from_value(read).unwrap();
        assert!(matches!(read.result, Ok(Answered::Texts(texts)) if texts == [greeting]));
        running.checkpoint("staged")
    };
    let old = open(&mut running, "answer 0");
    running
        .record("staged", serde_json::to_value(Record::Close).unwrap())
        .unwrap();
    let current = open(&mut running, "answer 1");
    let reopened = running.reopen("staged", &old);
    assert!(
        matches!(&reopened, Err(r) if r.code == Code::UnknownCheckpoint),
        "old {old}, current {current}: {reopened:?}"
    );
    assert!(running.reopen("staged", &current).is_ok());
}

fn scoped(prepare: impl Fn(&mut Staged) + Send + Sync + 'static) -> Hosts {
    Hosts::default().carrier_with_staged_style(
        "staged",
        Arc::new(move |_, _| {
            let mut host = Staged::new();
            prepare(&mut host);
            Ok(Launched::Scoped(Box::new(host)))
        }),
    )
}

fn record(running: &mut Running, record: Record) -> Answer {
    let answer = running
        .record("staged", serde_json::to_value(record).unwrap())
        .unwrap();
    let Said::Host(answer) = answer else {
        panic!("expected a host record")
    };
    serde_json::from_value(answer).unwrap()
}

#[test]
fn failed_plain_checkpoint_replay_retains_the_accepted_edit() {
    let root = std::env::temp_dir().join(format!("ex-host-reopen-{}", std::process::id()));
    let manifest = root.join("app.json");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(&manifest, "{}").unwrap();
    let copy = manifest.clone();
    let hosts = Hosts::default().carrier(
        "staged",
        Arc::new(move |_, _| {
            let mut host = Staged::new();
            host.replay_manifest = Some(copy.clone());
            Ok(Box::new(host))
        }),
    );
    let mut running = Running::new(hosts, &root, None, None);
    let held = running.get("staged").unwrap();
    let edit = Sent::Record(Record::SetStyle {
        test_id: "sample".into(),
        property: "opacity".into(),
        value: "0.5".into(),
    });
    assert!(held.event(edit).unwrap().result.is_ok());
    let point = running.checkpoint("staged");
    std::fs::remove_file(&manifest).unwrap();
    let refused = running.reopen("staged", &point).unwrap_err();
    let after = running.checkpoint("staged");
    std::fs::write(&manifest, "{}").unwrap();
    let retried = running.reopen("staged", &point);
    std::fs::remove_dir_all(root).unwrap();
    assert_eq!(refused.code, Code::NotReproduced);
    assert!(refused.message.contains("app.json"), "{refused:?}");
    assert_eq!(after, point);
    assert!(retried.is_ok(), "{retried:?}");
}

#[test]
fn a_refused_read_publishes_the_carrier_turn_it_accepted() {
    let mut running = Running::new(scoped(|_| {}), Path::new("."), None, None);
    record(&mut running, Record::Url);
    let before = running.checkpoint("staged");
    let refused = record(&mut running, Record::Inspect("missing".into()));
    assert!(matches!(refused.result, Err(d) if d.id == ids::SESSION_NO_TARGET.name));
    assert_eq!(refused.at.presented, 1);
    let after = running.checkpoint("staged");
    assert_ne!(before, after, "the refusal hid an accepted carrier turn");
    record(&mut running, Record::Url);
    assert_eq!(
        running.checkpoint("staged"),
        after,
        "one answer published once"
    );
}

#[test]
fn waiting_for_one_read_rechecks_earlier_waits_after_carrier_progress() {
    use crate::{api::Op, client::Client, Started};
    use std::time::{Duration, Instant};

    for size in [2, 16] {
        let dir =
            std::env::temp_dir().join(format!("exact-host-wait-{}-{size}", std::process::id()));
        let app = Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/hello");
        let (seen, reads) = mpsc::channel();
        let hosts = scoped(move |host| host.watch = Some(seen.clone()));
        let Started::New(actor) =
            crate::start_for(None, &dir, move || crate::core_engine(&app), hosts).unwrap()
        else {
            panic!("the wait fixture has its own resident");
        };
        let wait = |id: &str| Op::Wait {
            host: Some("staged".into()),
            until: Until::Shows {
                test_id: id.into(),
                text: "settled".into(),
            },
            within_ms: 5000,
        };
        let (tell, observed) = mpsc::channel();
        let mut watchers = vec![];
        for _ in 0..size {
            let client = Client::connect(&dir).unwrap();
            let tell = tell.clone();
            let wait = wait("watch");
            watchers.push(std::thread::spawn(move || {
                let _ = tell.send(client.call(wait));
            }));
        }
        drop(tell);
        for _ in 0..size {
            reads.recv_timeout(Duration::from_secs(3)).unwrap();
        }
        let started = Instant::now();
        let pumped = Client::connect(&dir).unwrap().call(wait("pump"));
        let mut count = 0;
        while let Ok(Ok(Said::Held(_))) = observed.recv_timeout(Duration::from_secs(1)) {
            count += 1;
        }
        let elapsed = started.elapsed();
        let rechecks = reads.try_iter().count();
        crate::close(&dir).unwrap();
        actor.join();
        for watcher in watchers {
            watcher.join().unwrap();
        }
        eprintln!("{size} waiting clients: {count} settled, {rechecks} rechecks, {elapsed:?}");
        assert!(matches!(pumped, Ok(Said::Held(_))), "{pumped:?}");
        assert_eq!(
            count, size,
            "an earlier wait missed the accepted carrier turn"
        );
        assert_eq!(rechecks, size, "one recheck per wait after publication");
    }
}

fn request(ticket: u64) -> Work<CapabilityInfo> {
    Work {
        capability: serde_json::from_value(serde_json::json!({
            "session": 1, "generation": 1, "owner": 0, "ticket": ticket, "kind": "OneShot"
        }))
        .unwrap(),
        target: "get".into(),
        method: "GET".into(),
        url: "/pending".into(),
        headers: vec![("accept".into(), "text/plain".into())],
        body: vec![0x80],
        forced: false,
        cacheable: false,
    }
}

#[test]
fn a_scoped_reopen_compares_all_request_data_and_allows_a_reminted_capability() {
    type Mutation = (&'static str, fn(&mut Work<CapabilityInfo>));
    let mutations: &[Mutation] = &[
        ("target", |work| work.target = "other".into()),
        ("method", |work| work.method = "PUT".into()),
        ("url", |work| work.url = "/other".into()),
        ("headers", |work| {
            work.headers[0].1 = "application/json".into()
        }),
        ("invalid utf-8 bytes", |work| work.body[0] = 0x81),
        ("forced", |work| work.forced = true),
        ("capability", |work| work.capability.generation += 1),
    ];
    let mut differences = vec![];
    for (field, mutate) in mutations {
        let original = request(7);
        let mut replayed = original.clone();
        mutate(&mut replayed);
        let hosts = scoped(move |host| {
            host.work = vec![original.clone()];
            host.replayed_work = Some(vec![replayed.clone()]);
        });
        let mut running = Running::new(hosts, Path::new("."), None, None);
        assert!(record(&mut running, Record::Open("/".into()))
            .result
            .is_ok());
        let point = running.checkpoint("staged");
        if matches!(running.reopen("staged", &point), Err(r) if r.code == Code::NotReproduced) {
            differences.push(*field);
        }
        assert_eq!(running.checkpoint("staged"), point);
    }
    assert_eq!(
        differences,
        [
            "target",
            "method",
            "url",
            "headers",
            "invalid utf-8 bytes",
            "forced"
        ]
    );
}

#[test]
fn a_scoped_reopen_reports_whether_it_verified_text() {
    let hosts = scoped(|host| host.greeting = "shown".into());
    let mut running = Running::new(hosts, Path::new("."), None, None);
    record(&mut running, Record::Open("/".into()));
    let point = running.checkpoint("staged");
    let answer = |running: &mut Running| {
        serde_json::to_value(running.reopen("staged", &point).unwrap()).unwrap()
    };
    let unchecked = answer(&mut running);
    assert_eq!(
        unchecked["reopened_host"]["text_verified"], false,
        "{unchecked}"
    );
    assert!(matches!(
        record(&mut running, Record::Texts("greeting".into())).result,
        Ok(Answered::Texts(text)) if text == ["shown"]
    ));
    let checked = answer(&mut running);
    assert_eq!(checked["reopened_host"]["text_verified"], true, "{checked}");
}

#[test]
fn a_scoped_host_never_relaunches_before_its_first_answer() {
    for (scoped, pending) in [(true, true), (true, false), (false, false)] {
        let relaunches = Arc::new(AtomicUsize::new(0));
        let count = relaunches.clone();
        let hosts = Hosts::default().carrier_with_staged_style(
            "staged",
            Arc::new(move |_, _| {
                let host = Box::new(Staged {
                    pending,
                    relaunches: count.clone(),
                    ..Staged::new()
                });
                Ok(if scoped {
                    Launched::Scoped(host)
                } else {
                    host.into()
                })
            }),
        );
        let mut running = Running::new(hosts, Path::new("."), None, None);
        let input = if scoped && !pending {
            Record::Url
        } else {
            Record::Open("/".into())
        };
        assert!(record(&mut running, input).result.is_ok());
        let before = running.checkpoint("staged");
        let result = running.reopen("staged", &before);
        if pending {
            assert!(
                matches!(&result, Err(r) if r.code == Code::NotReproduced && r.message.contains("outstanding app calls")),
                "{result:?}"
            );
            assert_eq!(
                relaunches.load(Relaxed),
                0,
                "the refusal touched the live process"
            );
        } else if scoped {
            assert!(
                matches!(result, Ok(Said::ReopenedHost {url, text_verified: false}) if url == "/")
            );
            assert_eq!(relaunches.load(Relaxed), 0);
        } else {
            assert!(matches!(result, Ok(Said::Url(url)) if url == "/"));
            assert_eq!(relaunches.load(Relaxed), 1);
        }
        assert_eq!(running.checkpoint("staged"), before);
    }
}

#[test]
fn scoped_replay_journals_a_replacement_owner_with_a_reused_ticket() {
    let work = |owner| {
        let mut row = request(7);
        row.capability.owner = owner;
        row
    };
    let hosts = scoped(move |host| {
        host.work = vec![work(1)];
        host.work_on_wake = Some(work(2));
    });
    let (owner, _inbox) = mpsc::channel();
    let mut running = Running::new(hosts, Path::new("."), None, Some(owner));
    record(&mut running, Record::Url);
    let reply = |owner| Record::Reply {
        capability: work(owner).capability,
        reply: Completion::Response {
            status: 200,
            headers: vec![],
            body: vec![],
        },
    };
    assert!(matches!(
        record(&mut running, reply(1)).result,
        Ok(Answered::Replied(exact_session_host::Verdict::Accepted))
    ));
    let key = running.held["staged"]
        .replay
        .as_ref()
        .unwrap()
        .wake
        .clone()
        .unwrap();
    running.hear("staged", &key);
    let before = running.held["staged"].journal.len();
    assert!(matches!(
        record(&mut running, reply(2)).result,
        Ok(Answered::Replied(exact_session_host::Verdict::Accepted))
    ));
    assert_eq!(
        running.held["staged"].journal.len(),
        before + 1,
        "an accepted reply for the replacement owner must enter replay"
    );
}

fn wake_releases_work(history: u64, scan: bool) -> Result<(), String> {
    let hosts = scoped(move |host| {
        host.work = (1..=history).map(request).collect();
        host.work_on_wake = Some(request(history + 1));
    });
    let (owner, _inbox) = mpsc::channel();
    let mut running = Running::new(hosts, Path::new("."), None, Some(owner));
    record(&mut running, Record::Url);
    let reply = |ticket| Record::Reply {
        capability: request(ticket).capability,
        reply: Completion::Response {
            status: 200,
            headers: vec![],
            body: vec![],
        },
    };
    for ticket in 1..=history {
        assert!(record(&mut running, reply(ticket)).result.is_ok());
    }

    let scope = running
        .held
        .get_mut("staged")
        .unwrap()
        .replay
        .as_mut()
        .unwrap();
    scope.release_probe = ReleaseProbe {
        scan,
        ..ReleaseProbe::default()
    };
    let key = scope.wake.clone().unwrap();
    let start = std::time::Instant::now();
    running.hear("staged", &key);
    let scope = running.held["staged"].replay.as_ref().unwrap();
    let counts = (scope.release_probe.lookups, scope.release_probe.visits);
    eprintln!(
        "{history} retained HTTP releases: {counts:?} lookups and visits, {:?}",
        start.elapsed()
    );
    if counts != (1, 0) {
        return Err(format!(
            "expected one lookup and no history visits, got {counts:?}"
        ));
    }
    let released = running.checkpoint("staged");
    assert!(record(&mut running, reply(history + 1)).result.is_ok());
    assert_ne!(
        running.checkpoint("staged"),
        released,
        "the wake released a request that the session could not journal a reply to"
    );
    Ok(())
}

#[test]
fn a_wake_remembers_http_work_before_a_client_asks_for_it() {
    for history in [2, 16] {
        wake_releases_work(history, false).unwrap();
        let refused = wake_releases_work(history, true).unwrap_err();
        assert!(
            refused.contains(&format!("got (1, {history})")),
            "{refused}"
        );
    }
}

#[test]
fn selection_refusal_is_named_and_unsent() {
    let hosts = Hosts::default().carrier(
        "ios",
        Arc::new(|_, _| {
            let mut host = Staged::new();
            host.about.host = "ios".into();
            host.about.refuses.push("select".into());
            Ok(Box::new(host))
        }),
    );
    let dir = std::env::temp_dir().join(format!("exact-selection-refusal-{}", std::process::id()));
    let mut running = Running::new(hosts, &dir, None, None);
    let before = running.get("ios").unwrap().at;
    let checkpoint = running.checkpoint("ios");
    let query = Query::Select(exact_session_host::selection::Target::TestId(
        "heading".into(),
    ));
    let Said::Host(refusal) = running.selection("ios", query).unwrap() else {
        panic!("selection must return the host's named refusal");
    };
    let answer: Answer = serde_json::from_value(refusal).unwrap();
    assert_eq!(answer.at, before);
    let refusal = answer.result.unwrap_err();
    assert_eq!(refusal.id, ids::CLI_HOST_UNSUPPORTED.name);
    assert_eq!(refusal.message, "`select` does not run on `ios`");
    let fix = serde_json::to_value(&refusal.fixes[0]).unwrap();
    assert_eq!(
        fix["action"]["argv"],
        serde_json::json!(["exact", "help", "select"])
    );
    assert_eq!(running.checkpoint("ios"), checkpoint);
}

#[test]
fn engine_style_refuses_the_missing_private_design_without_moving_the_checkpoint() {
    let root = std::env::temp_dir().join(format!("ex-engine-style-{}", std::process::id()));
    let app = root.join("app");
    let host_dir = root.join("hosts");
    std::fs::create_dir_all(app.join("design")).unwrap();
    let design = "forma fixture\n\ntheme\n  fixture.ink = #1d4ed8  scheme=fixed\n";
    let source = "component App\n  view\n    text \"First\" testId=\"sample\" color=\"fixture.ink\" opacity=0.8\n";
    std::fs::write(app.join("app.contract"), source).unwrap();
    std::fs::write(app.join("design/ink.forma"), design).unwrap();
    std::fs::write(
        app.join("app.json"),
        r#"{"app":{"id":"test.engine","name":"Engine"},"forma":"design/ink.forma"}"#,
    )
    .unwrap();
    let hosts = Hosts::default().carrier(
        "engine",
        Arc::new(|app, dir| {
            Ok(Box::new(exact_session_host_engine::Interim::launch(
                app, dir,
            )?))
        }),
    );
    let mut running = Running::new(hosts, &host_dir, Some(&app), None);
    let send = |running: &mut Running, item| {
        running
            .record("engine", serde_json::to_value(item).unwrap())
            .unwrap()
    };
    send(&mut running, Record::Open("/".into()));
    let point = running.checkpoint("engine");
    let captured = host_dir.join("engine/app");
    std::fs::remove_file(captured.join("design/ink.forma")).unwrap();
    let Said::Host(refused) = send(
        &mut running,
        Record::SetStyle {
            test_id: "sample".into(),
            property: "opacity".into(),
            value: "0.5".into(),
        },
    ) else {
        panic!("the edit must be refused")
    };
    let answer: Answer = serde_json::from_value(refused).unwrap();
    let error = answer.result.unwrap_err();
    let unchanged = running.checkpoint("engine") == point
        && std::fs::read_to_string(app.join("app.contract")).unwrap() == source
        && std::fs::read_to_string(captured.join("app.contract")).unwrap() == source;
    send(&mut running, Record::Close);
    std::fs::remove_dir_all(&root).unwrap();
    assert!(unchanged);
    assert_eq!(error.id, ids::SESSION_REFUSED.name);
    assert!(
        error
            .message
            .contains("captured compiler input design/ink.forma"),
        "{error:?}"
    );
    assert!(
        error
            .message
            .contains("restore it or close and reopen the engine host"),
        "{error:?}"
    );
    assert!(!error.message.contains(root.to_str().unwrap()), "{error:?}");
}

#[test]
fn failed_plain_reopen_leaves_live_host_unrelaunched_and_intact() {
    use std::sync::atomic::AtomicBool;

    let root = std::env::temp_dir().join(format!("ex-plain-reopen-intact-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let diverge = Arc::new(AtomicBool::new(false));
    let live_relaunches = Arc::new(AtomicUsize::new(0));
    let launches = Arc::new(AtomicUsize::new(0));
    let (d, r, l) = (diverge.clone(), live_relaunches.clone(), launches.clone());
    let hosts = Hosts::default().carrier(
        "staged",
        Arc::new(move |_, _| {
            let first = l.fetch_add(1, Relaxed) == 0;
            let mut host = Staged::new();
            if first {
                host.relaunches = r.clone();
            }
            host.greeting = if d.load(Relaxed) {
                "drifted".into()
            } else {
                "initial".into()
            };
            Ok(Box::new(host))
        }),
    );
    let mut running = Running::new(hosts, &root, None, None);
    record(&mut running, Record::Open("/".into()));
    let shown = record(&mut running, Record::Texts("greeting".into()));
    assert!(matches!(shown.result, Ok(Answered::Texts(t)) if t == ["initial"]));
    let point = running.checkpoint("staged");

    diverge.store(true, Relaxed);
    let refused = running.reopen("staged", &point).unwrap_err();
    assert_eq!(refused.code, Code::NotReproduced, "{refused:?}");
    assert_eq!(
        live_relaunches.load(Relaxed),
        0,
        "failed reopen must not send Record::Relaunch to the live host"
    );
    assert_eq!(running.checkpoint("staged"), point);
    let after = record(&mut running, Record::Texts("greeting".into()));
    assert!(matches!(after.result, Ok(Answered::Texts(t)) if t == ["initial"]));
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn failed_style_commit_and_reopen_leave_plain_and_candidate_hosts_unchanged() {
    use std::os::unix::fs::PermissionsExt;

    for candidate in [false, true] {
        let label = if candidate { "cand" } else { "plain" };
        let root =
            std::env::temp_dir().join(format!("ex-style-commit-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let app = root.join("app");
        let host_dir = root.join("hosts");
        std::fs::create_dir_all(&app).unwrap();
        let source = "component App\n  view\n    column gap=8 testId=\"sample\"\n      text \"Hello\" testId=\"greeting\"\n      text \"World\"\n";
        std::fs::write(app.join("app.contract"), source).unwrap();
        std::fs::write(
            app.join("app.json"),
            r#"{"app":{"id":"test.engine","name":"Engine"}}"#,
        )
        .unwrap();
        let hosts = if candidate {
            Hosts::default().carrier_with_candidate_style(
                "engine",
                Arc::new(|app, dir| {
                    Ok(Box::new(exact_session_host_engine::Interim::launch(
                        app, dir,
                    )?))
                }),
            )
        } else {
            Hosts::default().carrier(
                "engine",
                Arc::new(|app, dir| {
                    Ok(Box::new(exact_session_host_engine::Interim::launch(
                        app, dir,
                    )?))
                }),
            )
        };
        let mut running = Running::new(hosts, &host_dir, Some(&app), None);
        let send = |running: &mut Running, item| {
            running
                .record("engine", serde_json::to_value(item).unwrap())
                .unwrap()
        };
        send(&mut running, Record::Open("/".into()));
        let before_point = running.checkpoint("engine");
        let contract_path = app.join("app.contract");
        let permissions = std::fs::metadata(&contract_path).unwrap().permissions();
        std::fs::set_permissions(&contract_path, std::fs::Permissions::from_mode(0o444)).unwrap();

        let refused = send(
            &mut running,
            Record::SetStyle {
                test_id: "sample".into(),
                property: "gap".into(),
                value: "16".into(),
            },
        );
        std::fs::set_permissions(&contract_path, permissions).unwrap();
        let Said::Host(answer) = refused else {
            panic!("read-only app.contract must refuse SetStyle: {refused:?}");
        };
        let answer: Answer = serde_json::from_value(answer).unwrap();
        assert!(answer.result.is_err(), "{answer:?}");
        assert_eq!(running.checkpoint("engine"), before_point);
        assert_eq!(std::fs::read_to_string(&contract_path).unwrap(), source);
        let Said::Host(style_val) = send(
            &mut running,
            Record::Style {
                test_id: "sample".into(),
                property: "row_gap".into(),
            },
        ) else {
            panic!("expected style answer");
        };
        let style_answer: Answer = serde_json::from_value(style_val).unwrap();
        assert!(
            matches!(style_answer.result, Ok(Answered::Style(Some(ref v))) if v == "8px" || v == "8"),
            "live host style must remain 8px after failed commit: {style_answer:?}"
        );

        // Failed reopen on candidate Interim must preserve live host state.
        if candidate {
            let captured_manifest = host_dir.join("engine/app/app.json");
            let saved = std::fs::read(&captured_manifest).unwrap();
            std::fs::remove_file(&captured_manifest).unwrap();
            let err = running.reopen("engine", &before_point).unwrap_err();
            std::fs::write(&captured_manifest, saved).unwrap();
            assert_eq!(err.code, Code::NotReproduced, "{err:?}");
            assert_eq!(running.checkpoint("engine"), before_point);
            let Said::Host(texts_val) = send(&mut running, Record::Texts("greeting".into())) else {
                panic!("expected texts answer");
            };
            let texts_answer: Answer = serde_json::from_value(texts_val).unwrap();
            assert!(
                matches!(texts_answer.result, Ok(Answered::Texts(ref t)) if t == &["Hello"]),
                "{texts_answer:?}"
            );
        }

        send(&mut running, Record::Close);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
