//! The session holds hosts by name and routes a verb to the one it names (LLP 1172.025 A2a),
//! through the built `exact`, one process per verb. The hosts are the interim host, the
//! session's own engine behind the host interface, registered under table host names (the
//! parser reads a host only among the table's), each in its own session under the outer
//! session's directory. Closing one host leaves the engine and the other host as they were,
//! and `exact close` closes them all. The seeds are refused at a named step.
mod support;

use exact_session::api::Op;
use exact_session::client::Client;
use exact_session::{Hosts, Launch};
use exact_session_host::{About, Answer, Answered, Host, Record};
use exact_session_host_interim::Interim;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;
use support::walk::{self, asked, passes, refused, req, run, walk, Wrong};
use support::{Scratch, Seed};

#[test]
fn interim_lookup_checks_the_mounted_contract_revision_after_a_disk_edit() {
    use exact_session::authored::Sources;
    use exact_session_host::SourcePosition;

    let scratch = Scratch::new("mounted-revision");
    let app = scratch.0.join("source");
    let host_dir = scratch.0.join("host");
    std::fs::create_dir(&app).unwrap();
    let source = "component App\n  view\n    text \"Mounted\" testId=\"target\"\n";
    std::fs::write(app.join("app.contract"), source).unwrap();
    let mut host = Interim::launch(&app, &host_dir).unwrap();
    host.send(Record::Open("/".into())).result.unwrap();
    let copy = host_dir.join("app");
    let read = || Sources::read(&copy).unwrap();
    let mounted = read();
    std::fs::write(
        copy.join("app.contract"),
        format!("// Unpublished\n{source}"),
    )
    .unwrap();
    let disk = read();
    let inspected = host.send(Record::PublishedSite("target".into())).result;
    assert!(
        matches!(&inspected, Ok(Answered::PublishedSite { source_revision, .. })
        if source_revision == mounted.revision()),
        "{inspected:?}"
    );
    for (published, unpublished) in [
        (
            mounted.publication_contract_revision().unwrap(),
            disk.publication_contract_revision().unwrap(),
        ),
        (mounted.revision().into(), disk.revision().into()),
    ] {
        assert_ne!(published, unpublished);
        let lookup = |source_revision| Record::MountedAt {
            place: SourcePosition {
                file: "app.contract".into(),
                line: 3,
                col: None,
            },
            sites: vec![],
            source_revision,
        };
        let accepted = host.send(lookup(published));
        let refused = host.send(lookup(unpublished));
        host.send(Record::Revisions).result.unwrap();
        let Ok(Answered::Located(Some(found))) = accepted.result else {
            panic!("{:?}", accepted.result);
        };
        assert_eq!(found.position[0], 3);
        assert_eq!(found.nodes.len(), 1);
        assert_eq!(found.nodes[0].test_id.as_deref(), Some("target"));
        let refusal = refused.result.unwrap_err();
        assert!(refusal.message.contains("reopen the app"), "{refusal:?}");
        assert_eq!(accepted.at, refused.at);
    }
    host.send(Record::Close).result.unwrap();
}

/// A mutation of the interim host's answers.
#[derive(Clone, Copy, PartialEq)]
enum Mutation {
    /// Answers a relaunch while the candidate already has unrecorded work.
    KeepsOnRelaunch,
    /// Answers a close and keeps answering.
    AnswersAfterClose,
    /// After a relaunch, reads its URL with a query it was never given.
    Drifts,
    /// Claims replay while losing the typed title.
    DropsDraft,
    /// Claims replay while keeping the state, for the declared-answer check.
    SaysReplayed,
    ReportsAcceptedOnReplay,
}

/// The interim host under a table host name, stating that name and the verbs it refuses.
struct Named {
    host: Interim,
    about: About,
    mutation: Option<Mutation>,
    relaunched: bool,
}

impl Host for Named {
    fn about(&self) -> &About {
        &self.about
    }

    fn send(&mut self, record: Record) -> Answer {
        let ignored = match (self.mutation, &record) {
            (Some(Mutation::KeepsOnRelaunch), Record::Relaunch) => {
                assert!(matches!(
                    self.host.send(Record::Open("/notes/99".into())).result,
                    Ok(Answered::Opened(Ok(_)))
                ));
                Some(Answered::Relaunched)
            }
            (Some(Mutation::AnswersAfterClose), Record::Close) => Some(Answered::Closed),
            _ => None,
        };
        if let Some(answered) = ignored {
            let at = self.host.send(Record::Revisions).at;
            return Answer {
                at,
                result: Ok(answered),
            };
        }
        let mutation = self.mutation;
        self.relaunched |= record == Record::Relaunch;
        let edit = matches!(record, Record::SetToken { .. });
        let mut answer = self.host.send(record);
        if edit
            && answer.result.is_ok()
            && matches!(
                mutation,
                Some(Mutation::DropsDraft | Mutation::SaysReplayed)
            )
        {
            if mutation == Some(Mutation::DropsDraft) {
                self.host
                    .send(Record::Type {
                        test_id: "title".into(),
                        text: String::new(),
                    })
                    .result
                    .unwrap();
            }
            answer.result = Ok(Answered::TokenSet(exact_session_host::Applied::Replayed));
        }
        if let (Some(Mutation::Drifts), true, Ok(Answered::Url(url))) =
            (mutation, self.relaunched, &mut answer.result)
        {
            url.push_str("?drifted");
        }
        if mutation == Some(Mutation::ReportsAcceptedOnReplay)
            && self.relaunched
            && answer
                .result
                .as_ref()
                .ok()
                .and_then(Answered::reply_verdict)
                == Some(exact_session_host::Verdict::CommitRefused)
        {
            answer.result = Ok(Answered::Replied(exact_session_host::Verdict::Accepted));
        }
        answer
    }
}

/// A launcher of the interim host on `app`, named `name`.
fn named(app: &Path, name: &'static str, refuses: &[&str], mutation: Option<Mutation>) -> Launch {
    let (app, refuses): (PathBuf, Vec<String>) =
        (app.into(), refuses.iter().map(|v| v.to_string()).collect());
    Box::new(move |dir: &Path| {
        let host = Interim::launch(&app, dir)?;
        let about = About {
            host: name.into(),
            refuses: refuses.clone(),
            ..host.about().clone()
        };
        let relaunched = false;
        Ok(Box::new(Named {
            host,
            about,
            mutation,
            relaunched,
        }))
    })
}

/// A copy of the notes app, and its session holding `hosts`, which `exact` reaches through
/// `seed`'s carrier when there is one. Returns the app and the session's directory.
fn held(
    scratch: &Scratch,
    hosts: impl Fn(&Path) -> Hosts,
    seed: Option<Seed>,
) -> (PathBuf, PathBuf) {
    let app = scratch.0.join("app");
    support::copy_app(&app);
    let front = exact_session::default_dir(&app).unwrap();
    let dir = match seed {
        Some(_) => app.join(".exact/real"),
        None => front.clone(),
    };
    let served = app.clone();
    let make = move || exact_session::core_engine(&served);
    let started = exact_session::start_with(&dir, make, hosts(&app));
    assert!(matches!(started, Ok(exact_session::Started::New(_))));
    if let Some(seed) = seed {
        support::proxy(&front, &dir, seed);
    }
    (app, dir)
}

#[test]
fn web_named_interim_lookup_uses_the_mounted_shared_sites() {
    let scratch = Scratch::new("lookup-interim");
    let app = &scratch.0;
    std::fs::write(
        app.join("app.contract"),
        r#"use Badge from "./badge.contract"
component App
  view
    column
      Badge(id="a")
      Badge(id="b")
      text "Tail" testId="tail"
"#,
    )
    .unwrap();
    std::fs::write(
        app.join("badge.contract"),
        "component Badge\n  props\n    id: string\n  view\n    text id testId=id\n",
    )
    .unwrap();
    let dir = exact_session::default_dir(app).unwrap();
    let source = app.clone();
    let make = move || exact_session::core_engine(&source);
    let hosts = Hosts::default().with("web", named(app, "web", &[], None));
    assert!(matches!(
        exact_session::start_with(&dir, make, hosts),
        Ok(exact_session::Started::New(_))
    ));
    assert_eq!(
        support::exact(app, &["open", "web", "/"]).unwrap()["verdict"],
        "pass"
    );
    let lookup = support::exact(app, &["lookup", "web", "badge.contract:5"]);
    let malformed = support::exact(app, &["lookup", "web", "badge.contract"]);
    assert_eq!(support::exact(app, &["close"]).unwrap()["verdict"], "pass");
    let lookup = lookup.unwrap();
    assert_eq!(lookup["verdict"], "pass", "{lookup}");
    let result = &lookup["result"];
    let malformed = malformed.unwrap();
    assert_eq!(
        malformed["findings"][0]["id"], "session.no-target",
        "{malformed}"
    );
    assert_eq!(malformed["result"]["checkpoint"], result["checkpoint"]);
    let sites = result["sites"].as_array().unwrap();
    assert_eq!(sites.len(), 1, "{lookup}");
    let nodes = result["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 2, "{lookup}");
    for (node, id) in nodes.iter().zip(["a", "b"]) {
        assert_eq!(node["test_id"], id, "{lookup}");
        assert_eq!(node["site"], sites[0], "{lookup}");
    }
}

#[test]
fn ios_lookup_sends_the_position_instead_of_sites_from_the_edited_file() {
    let scratch = Scratch::new("lookup-ios-mounted");
    let app = &scratch.0;
    let entry = app.join("app.contract");
    let element = "text \"Original\" testId=\"original\"";
    let original = format!("component App\n  view\n    column\n      {element}\n");
    std::fs::write(&entry, &original).unwrap();
    let dir = exact_session::default_dir(app).unwrap();
    let source = app.clone();
    let make = move || exact_session::core_engine(&source);
    let hosts = Hosts::default().with("ios", named(app, "ios", &[], None));
    assert!(matches!(
        exact_session::start_with(&dir, make, hosts),
        Ok(exact_session::Started::New(_))
    ));
    assert_eq!(
        support::exact(app, &["open", "ios", "/"]).unwrap()["verdict"],
        "pass"
    );
    let changed = original.replace(
        element,
        &format!("text \"New sibling\" testId=\"new\"\n      {element}"),
    );
    std::fs::write(entry, changed).unwrap();
    let original_position = support::exact(app, &["lookup", "ios", "app.contract:4:7"]).unwrap();
    let edited_position = support::exact(app, &["lookup", "ios", "app.contract:5:7"]).unwrap();
    assert_eq!(support::exact(app, &["close"]).unwrap()["verdict"], "pass");
    assert_eq!(original_position["verdict"], "pass", "{original_position}");
    let result = &original_position["result"];
    let start = original.find(element).unwrap();
    assert_eq!(result["declaration"]["start"], start, "{original_position}");
    assert_eq!(
        result["declaration"]["end"],
        start + element.len(),
        "{original_position}"
    );
    assert_eq!(
        result["nodes"][0]["test_id"], "original",
        "{original_position}"
    );
    assert_eq!(
        edited_position["findings"][0]["id"], "session.no-target",
        "{edited_position}"
    );
    assert_eq!(
        edited_position["result"]["checkpoint"],
        result["checkpoint"]
    );
}

/// A client of the interim host's own session, under the copy of the app it runs: it reads
/// the end of the stream once that session has closed, whatever became of its files.
fn inner(dir: &Path, host: &str) -> Client {
    let candidates = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("replay-"))
        .map(|entry| entry.path().join(host));
    std::iter::once(dir.join(host))
        .chain(candidates)
        .map(|root| root.join("app"))
        .filter(|app| app.is_dir())
        .find_map(|app| Client::connect(&exact_session::default_dir(&app).unwrap()).ok())
        .expect("the host's own session answers")
}

/// `host`'s app has ended: its session answers no request.
fn ended(client: &Client, host: &str, name: &str) -> Result<(), Wrong> {
    let answered = client.call(Op::Url);
    let ended = answered.is_err();
    ended.then_some(()).ok_or((
        format!("{name} `{host}`"),
        format!("it answers {answered:?}"),
    ))
}

/// `exact close` ends the session, as the walk's last step; then no host it held answers.
fn closes(app: &Path, dir: &Path, hosts: &[&str]) -> Result<(), Wrong> {
    let held: Vec<Client> = hosts.iter().map(|h| inner(dir, h)).collect();
    walk::close(app, dir, hosts)?;
    let mut held = hosts.iter().zip(&held);
    held.try_for_each(|(host, client)| ended(client, host, "closing the session closes"))
}

/// A refusal by name: the finding `id`, naming `host`, whose message names `word`.
fn by_name(name: &str, e: &Value, host: &str, word: &str) -> Result<(), Wrong> {
    let f = &e["findings"][0];
    let named =
        f["host_fact"]["host"] == host && f["message"].as_str().unwrap_or("").contains(word);
    let fine = e["verdict"] != "pass" && f["id"] == "cli.host-unsupported" && named;
    fine.then_some(()).ok_or((name.into(), e.to_string()))
}

fn checkpoint(e: &Value) -> String {
    e["result"]["checkpoint"]
        .as_str()
        .unwrap_or_default()
        .into()
}

/// Two hosts in one session: driving one moves neither the other's journal, URL, requests
/// nor checkpoint, nor the engine's; a wait on one is woken by that host's answers; a verb a
/// host states it refuses is refused by name; closing the session closes both.
fn apart(app: &Path, dir: &Path) -> Result<(), Wrong> {
    let at = |name, words: &[&str]| run(app, name, words);
    let list = || vec![req(1, "GET", "/notes")];
    let e = at("open web /", &["open", "web", "/"])?;
    let web = passes("open web /", &e, 1, |r| asked(&r["released"]) == list())?;
    let e = at("open ios /", &["open", "ios", "/"])?;
    let ios = passes("open ios /", &e, 1, |r| asked(&r["released"]) == list())?;
    struct Cleanup(Vec<Client>);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            for client in &self.0 {
                let _ = client.call(Op::Close);
            }
        }
    }
    // Keep the real connections until the acceptance has observed the close seed.
    let _cleanup = Cleanup(vec![inner(dir, "web"), inner(dir, "ios")]);
    let distinct = (web != ios)
        .then_some(())
        .ok_or(("each host its own checkpoint".to_string(), ios.clone()));
    distinct?;
    let e = at(
        "answer web's list",
        &["answer", "web", "1", "--body", "data/notes.json"],
    )?;
    passes("answer web's list", &e, 2, |r| r["url"] == "/")?;
    let e = at("press a row on web", &["press", "web", "row-2"])?;
    let pressed = passes("press a row on web", &e, 3, |r| r["url"] == "/notes/2")?;
    let e = at("ios has not moved", &["requests", "ios"])?;
    passes("ios has not moved", &e, 1, |r| {
        r["checkpoint"] == ios.as_str() && asked(&r["outstanding"]) == list()
    })?;
    let e = at("ios shows no list", &["show", "ios", "title-1"])?;
    refused("ios shows no list", &e, "session.no-target", 1)?;
    let e = at("the engine has not moved", &["requests"])?;
    passes("the engine has not moved", &e, 0, |r| {
        r["outstanding"] == json!([])
    })?;

    let shows = ["wait", "ios", "title-1", "--shows", "Groceries", "--within"];
    let e = at("a wait on ios that misses", &[&shows[..], &["50"]].concat())?;
    refused("a wait on ios that misses", &e, "session.wait-missed", 1)?;
    let missed = e["findings"][0]["message"].as_str().unwrap_or("");
    let named = missed.contains("last seen: no node has test id title-1");
    named.then_some(()).ok_or((
        "the miss names the last value".to_string(),
        missed.to_string(),
    ))?;
    let waiter = {
        let app = app.to_path_buf();
        let words: Vec<String> = [&shows[..], &["5000"]]
            .concat()
            .iter()
            .map(|w| w.to_string())
            .collect();
        std::thread::spawn(move || {
            let words: Vec<&str> = words.iter().map(String::as_str).collect();
            run(&app, "a wait ios's answer wakes", &words)
        })
    };
    std::thread::sleep(Duration::from_millis(300));
    let e = at(
        "answer ios's list",
        &["answer", "ios", "1", "--body", "data/notes.json"],
    )?;
    let listed = passes("answer ios's list", &e, 2, |r| r["url"] == "/")?;
    let e = waiter.join().expect("the waiter ran")?;
    passes("a wait ios's answer wakes", &e, 2, |r| {
        r["held"] == r#"["Groceries"]"#
    })?;
    let e = at("web is where it was", &["show", "web", "title"])?;
    passes("web is where it was", &e, 3, |r| {
        r["checkpoint"] == pressed.as_str()
    })?;

    let e = at(
        "ios refuses inspect by name",
        &["inspect", "ios", "title-1"],
    )?;
    by_name("ios refuses inspect by name", &e, "ios", "`inspect`")?;
    let e = at("web inspects", &["inspect", "web", "title"])?;
    passes("web inspects", &e, 3, |r| r["file"] == "app.contract")?;
    one_closes(app, dir, &listed)?;
    closes(app, dir, &["ios", "web"])
}

/// `exact close web` closes `web` alone: `ios`, at checkpoint `listed`, and the engine are
/// as they were, and the next verb aimed at `web` launches it fresh.
fn one_closes(app: &Path, dir: &Path, listed: &str) -> Result<(), Wrong> {
    let at = |name, words: &[&str]| run(app, name, words);
    let web = inner(dir, "web");
    let e = at("close web", &["close", "web"])?;
    let r = &e["result"];
    let fine = e["verdict"] == "pass" && r["session"] == "running" && r["closed"] == json!(["web"]);
    fine.then_some(())
        .ok_or(("close web".to_string(), e.to_string()))?;
    ended(&web, "web", "close web ends")?;
    let name = "closing web leaves ios as it was";
    let e = at(name, &["show", "ios", "title-1"])?;
    passes(name, &e, 2, |r| {
        r["checkpoint"] == listed && r["texts"] == json!(["Groceries"])
    })?;
    let name = "closing web leaves the engine as it was";
    let e = at(name, &["requests"])?;
    passes(name, &e, 0, |r| r["outstanding"] == json!([]))?;
    let name = "the next verb aimed at web launches it fresh";
    let e = at(name, &["requests", "web"])?;
    passes(name, &e, 0, |r| r["outstanding"] == json!([]))?;
    // The closed app had released two requests; a fresh one mints its first again.
    let name = "a fresh web releases its first request";
    let e = at(name, &["open", "web", "/"])?;
    passes(name, &e, 1, |r| {
        asked(&r["released"]) == [req(1, "GET", "/notes")]
    })
    .map(drop)
}

fn two(app: &Path, mutation: Option<Mutation>) -> Hosts {
    let web = named(app, "web", &[], mutation);
    Hosts::default()
        .with("web", web)
        .with("ios", named(app, "ios", &["inspect"], mutation))
}

#[test]
fn ios_line_lookup_refuses_a_column_from_another_source_revision() {
    let scratch = Scratch::new("ios-line-revision");
    let app = &scratch.0;
    let original =
        "component App\n  view\n    column\n      text \"Original\" testId=\"original\"\n      text \"Sibling\"\n";
    std::fs::write(app.join("app.contract"), original).unwrap();
    open_lookup_carrier(app);
    let lookup = |position| support::exact(app, &["lookup", "ios", position]).unwrap();
    let mounted = lookup("app.contract:4");
    assert_eq!(mounted["result"]["declaration"]["col"], 7, "{mounted}");
    std::fs::write(
        app.join("app.contract"),
        original.replacen("      text", "// text", 1),
    )
    .unwrap();
    let stale = lookup("app.contract:4");
    let explicit = lookup("app.contract:4:7");
    assert_eq!(explicit["result"], {
        let mut result = mounted["result"].clone();
        result["subject"] = json!("app.contract:4:7");
        result
    });
    assert_eq!(stale["findings"][0]["id"], "session.refused", "{stale}");
    assert!(stale["findings"].to_string().contains("reopen"), "{stale}");
    assert_eq!(
        stale["result"]["checkpoint"],
        mounted["result"]["checkpoint"]
    );
    assert_eq!(support::exact(app, &["close"]).unwrap()["verdict"], "pass");
}

#[test]
fn ios_line_lookup_of_a_deleted_line_refuses_the_stale_source() {
    let scratch = Scratch::new("ios-deleted-line");
    let app = &scratch.0;
    let original =
        "component App\n  view\n    column\n      text \"Original\" testId=\"original\"\n      text \"Sibling\"\n";
    std::fs::write(app.join("app.contract"), original).unwrap();
    open_lookup_carrier(app);
    let lookup = |position| support::exact(app, &["lookup", "ios", position]).unwrap();
    let mounted = lookup("app.contract:5");
    assert_eq!(mounted["result"]["declaration"]["col"], 7, "{mounted}");
    let deleted = original.replace("      text \"Sibling\"\n", "");
    assert_eq!(deleted.lines().count(), 4);
    std::fs::write(app.join("app.contract"), deleted).unwrap();
    let stale = lookup("app.contract:5");
    assert_eq!(stale["findings"][0]["id"], "session.refused", "{stale}");
    assert!(stale["findings"].to_string().contains("reopen"), "{stale}");
    assert_eq!(
        stale["result"]["checkpoint"],
        mounted["result"]["checkpoint"]
    );
    assert_eq!(support::exact(app, &["close"]).unwrap()["verdict"], "pass");
}

#[test]
fn ios_lookup_reports_its_carriers_checkpoint_when_an_import_is_unreadable() {
    let scratch = Scratch::new("ios-lookup-checkpoint");
    let app = &scratch.0;
    std::fs::write(
        app.join("app.contract"),
        "use Badge from \"./badge.contract\"\ncomponent App\n  view\n    Badge()\n",
    )
    .unwrap();
    let badge = app.join("badge.contract");
    std::fs::write(&badge, "component Badge\n  view\n    text \"Badge\"\n").unwrap();
    open_lookup_carrier(app);
    let lookup = || support::exact(app, &["lookup", "ios", "badge.contract:3"]).unwrap();
    let mounted = lookup();
    assert_eq!(mounted["verdict"], "pass", "{mounted}");
    let hostless = Client::connect(&exact_session::default_dir(app).unwrap()).unwrap();
    hostless.call(Op::Url).unwrap();
    assert_ne!(mounted["result"]["checkpoint"], hostless.checkpoint());
    std::fs::write(badge, [0xff]).unwrap();
    let unreadable = lookup();
    assert_eq!(
        unreadable["findings"][0]["id"], "session.refused",
        "{unreadable}"
    );
    assert!(
        unreadable["findings"]
            .to_string()
            .contains("badge.contract"),
        "{unreadable}"
    );
    assert_eq!(
        unreadable["result"]["checkpoint"],
        mounted["result"]["checkpoint"]
    );
    assert_eq!(support::exact(app, &["close"]).unwrap()["verdict"], "pass");
}

#[test]
fn ios_inspect_never_joins_a_mounted_use_to_a_reordered_wrapper() {
    let scratch = Scratch::new("ios-inspect-wrapper");
    let app = &scratch.0;
    let entry = app.join("app.contract");
    let original = "use WrapA from \"./a.contract\"\nuse WrapB from \"./b.contract\"\ncomponent App\n  view\n    column\n      WrapA()\n      WrapB()\n";
    std::fs::write(&entry, original).unwrap();
    for (wrapper, id) in [("WrapA", "a"), ("WrapB", "b")] {
        std::fs::write(
            app.join(format!("{id}.contract")),
            format!("use Badge from \"./badge.contract\"\ncomponent {wrapper}\n  view\n    Badge(id=\"{id}\")\n"),
        ).unwrap();
    }
    std::fs::write(
        app.join("badge.contract"),
        "component Badge\n  props\n    id: string\n  view\n    text id testId=id\n",
    )
    .unwrap();
    open_lookup_carrier(app);
    let inspect = || support::exact(app, &["inspect", "ios", "a"]).unwrap();
    let mounted = inspect();
    assert_eq!(
        mounted["result"]["instance"]["file"], "a.contract",
        "{mounted}"
    );
    std::fs::write(
        &entry,
        original.replace(
            "      WrapA()\n      WrapB()",
            "      WrapB()\n      WrapA()",
        ),
    )
    .unwrap();
    let stale = inspect();
    assert_eq!(stale["findings"][0]["id"], "session.refused", "{stale}");
    assert!(stale["findings"].to_string().contains("reopen"), "{stale}");
    assert_eq!(
        stale["result"]["checkpoint"],
        mounted["result"]["checkpoint"]
    );
    assert_eq!(support::exact(app, &["close"]).unwrap()["verdict"], "pass");
}

fn open_lookup_carrier(app: &Path) {
    let dir = exact_session::default_dir(app).unwrap();
    let source = app.to_owned();
    let hosts = Hosts::default().with("ios", named(app, "ios", &[], None));
    assert!(matches!(
        exact_session::start_with(&dir, move || exact_session::core_engine(&source), hosts),
        Ok(exact_session::Started::New(_))
    ));
    let opened = support::exact(app, &["open", "ios", "/"]).unwrap();
    assert_eq!(opened["verdict"], "pass", "{opened}");
}

#[test]
fn the_notes_walk_on_a_named_host_passes_as_it_does_on_the_engine() {
    if !support::isolated() {
        return;
    }
    let scratch = Scratch::new("hwalk");
    let only_web = |app: &Path| Hosts::default().with("web", named(app, "web", &[], None));
    let (app, dir) = held(&scratch, only_web, None);
    let walked = walk(&app, Some("web")).and_then(|()| {
        let name = "a host the session does not hold";
        let e = run(&app, name, &["show", "ios", "list"])?;
        by_name(name, &e, "ios", "`ios`")?;
        let e = run(&app, "the engine has not moved", &["requests"])?;
        passes("the engine has not moved", &e, 0, |r| {
            r["outstanding"] == json!([])
        })?;
        closes(&app, &dir, &["web"])
    });
    let _ = exact_session::close(&dir);
    assert_eq!(walked, Ok(()));
}

/// A host that does not state it refuses `set-token` takes the edit, so the walk's branch
/// for a refusal by name is not what passed it.
#[test]
fn a_host_that_takes_set_token_applies_it_and_keeps_its_state() {
    if !support::isolated() {
        return;
    }
    let scratch = Scratch::new("htoken");
    let only_web = |app: &Path| Hosts::default().with("web", named(app, "web", &[], None));
    let (app, dir) = held(&scratch, only_web, None);
    let opened = run(&app, "open", &["open", "web", "/"]);
    let words = ["set-token", "web", "note.ink", "--value", "#b91c1c"];
    let e = opened.and_then(|_| run(&app, "set-token web", &words));
    let _ = exact_session::close(&dir);
    let e = e.unwrap();
    assert_eq!(
        (&e["verdict"], &e["result"]["applied"]),
        (&json!("pass"), &json!("kept")),
        "{e}"
    );
}

/// `set-token` on a host of an app without a design is refused before the host is asked,
/// naming the verb, the token and the file to add, and nothing is written.
#[test]
fn a_token_edit_without_a_design_names_the_verb_the_token_and_the_fix() {
    let scratch = Scratch::new("hnodesign");
    let only_web = |app: &Path| Hosts::default().with("web", named(app, "web", &[], None));
    let (app, dir) = held(&scratch, only_web, None);
    // Hello's source, which has no design, in place of the copy's.
    let hello = support::app().join("../hello/app.contract");
    std::fs::copy(hello, app.join("app.contract")).unwrap();
    std::fs::remove_file(app.join("app.forma")).unwrap();
    let opened = run(&app, "open", &["open", "web", "/"]);
    let words = ["set-token", "web", "ink", "--value", "#b91c1c"];
    let e = opened.and_then(|_| run(&app, "set-token web", &words));
    let _ = exact_session::close(&dir);
    let e = e.unwrap();
    let message = e["findings"][0]["message"].as_str().unwrap_or_default();
    assert_eq!(e["findings"][0]["id"], "session.refused", "{e}");
    assert!(
        message.contains("set-token ink") && message.contains("add app.forma beside app.contract"),
        "{message}"
    );
    assert!(
        !app.join("app.forma").exists(),
        "a refused edit writes nothing"
    );
}

#[test]
fn two_hosts_in_one_session_keep_apart_and_close_with_it() {
    if !support::isolated() {
        return;
    }
    let scratch = Scratch::new("htwo");
    let (app, dir) = held(&scratch, |app| two(app, None), None);
    let result = apart(&app, &dir);
    let _ = exact_session::close(&dir);
    assert_eq!(result, Ok(()));
}

#[test]
fn a_replay_that_does_not_reach_the_same_url_is_refused_as_not_reproduced() {
    if !support::isolated() {
        return;
    }
    let scratch = Scratch::new("hdrift");
    let drifts =
        |app: &Path| Hosts::default().with("web", named(app, "web", &[], Some(Mutation::Drifts)));
    let (app, dir) = held(&scratch, drifts, None);
    let opened = run(&app, "open", &["open", "web", "/"]).unwrap();
    let e = run(&app, "reopen", &["reopen", "web", &checkpoint(&opened)]).unwrap();
    let _ = exact_session::close(&dir);
    assert_eq!(e["findings"][0]["id"], "session.not-reproduced", "{e}");
    let message = e["findings"][0]["message"].as_str().unwrap();
    assert!(message.contains("?drifted"), "{message}");
}

/// The step at which `apart`, with `seed`'s carrier and `mutation`'s hosts, goes wrong.
fn seeded_apart(name: &str, seed: Option<Seed>, mutation: Option<Mutation>) -> Option<String> {
    let scratch = Scratch::new(name);
    let (app, dir) = held(&scratch, |app| two(app, mutation), seed);
    let result = apart(&app, &dir);
    let _ = exact_session::close(&dir);
    result.err().map(|(step, _)| step)
}

#[test]
fn seeded_a_verb_aimed_at_one_host_that_reaches_another() {
    if !support::isolated() {
        return;
    }
    let step = seeded_apart("hreach", Some(Seed::ReachesAnother), None);
    assert_eq!(step.as_deref(), Some("open ios /"));
}

#[test]
fn seeded_a_journal_shared_between_hosts() {
    if !support::isolated() {
        return;
    }
    let step = seeded_apart("hshare", Some(Seed::SharesJournal), None);
    assert_eq!(step.as_deref(), Some("open ios /"));
}

#[test]
fn seeded_a_wait_that_reads_the_engine_when_a_host_was_named() {
    if !support::isolated() {
        return;
    }
    let step = seeded_apart("hengine", Some(Seed::WaitsOnEngine), None);
    assert_eq!(step.as_deref(), Some("a wait on ios that misses"));
}

#[test]
#[ignore = "hourly: full named-host CLI walk"]
fn seeded_a_close_of_one_host_that_closes_the_session() {
    if !support::isolated() {
        return;
    }
    let step = seeded_apart("hcloses", Some(Seed::ClosesSession), None);
    assert_eq!(step.as_deref(), Some("closing web leaves ios as it was"));
}

#[test]
#[ignore = "hourly: full named-host CLI walk"]
fn seeded_a_style_read_on_a_host_answered_from_the_last_edit_sent() {
    if !support::isolated() {
        return;
    }
    let step = seeded_walk("hlastedit", Seed::AnswersLastEdit);
    assert_eq!(step.as_deref(), Some("a refused edit leaves the colour"));
}

/// A close that answers and leaves a host running.
#[test]
#[ignore = "hourly: full named-host CLI walk"]
fn seeded_a_closed_host_that_still_answers() {
    if !support::isolated() {
        return;
    }
    let step = seeded_apart("hclosed", None, Some(Mutation::AnswersAfterClose));
    assert_eq!(step.as_deref(), Some("close web ends `web`"));
}

/// The session's close, when `ios` answers a close and keeps running and `web` does not.
#[test]
#[ignore = "hourly: full named-host CLI walk"]
fn seeded_a_session_close_that_leaves_a_host_running() {
    if !support::isolated() {
        return;
    }
    let scratch = Scratch::new("hleaves");
    let hosts = |app: &Path| {
        let ios = named(app, "ios", &["inspect"], Some(Mutation::AnswersAfterClose));
        Hosts::default()
            .with("web", named(app, "web", &[], None))
            .with("ios", ios)
    };
    let (app, dir) = held(&scratch, hosts, None);
    let step = apart(&app, &dir).err().map(|(step, _)| step);
    let _ = exact_session::close(&dir);
    assert_eq!(step.as_deref(), Some("closing the session closes `ios`"));
}

/// The step at which the walk on a named `web`, with `seed`'s carrier, goes wrong.
fn seeded_walk(name: &str, seed: Seed) -> Option<String> {
    let scratch = Scratch::new(name);
    let only_web = |app: &Path| Hosts::default().with("web", named(app, "web", &[], None));
    let (app, dir) = held(&scratch, only_web, Some(seed));
    let walked = walk(&app, Some("web"));
    let _ = exact_session::close(&dir);
    walked.err().map(|(step, _)| step)
}

#[test]
#[ignore = "hourly: full named-host CLI walk"]
fn seeded_a_host_token_edit_that_leaves_the_checkpoint_where_it_was() {
    if !support::isolated() {
        return;
    }
    let step = seeded_walk("hedit", Seed::EditKeepsCheckpoint);
    let moves = "set the token on the host: its checkpoint moves";
    assert_eq!(step.as_deref(), Some(moves));
}

#[test]
#[ignore = "hourly: full named-host CLI walk"]
fn seeded_a_host_token_edit_made_on_the_engine() {
    if !support::isolated() {
        return;
    }
    let step = seeded_walk("hengedit", Seed::EditsTheEngine);
    let moves = "set the token on the host: its checkpoint moves";
    assert_eq!(step.as_deref(), Some(moves));
}

#[test]
#[ignore = "hourly: full named-host CLI walk"]
fn seeded_a_reopen_that_replays_without_relaunching() {
    if !support::isolated() {
        return;
    }
    let scratch = Scratch::new("hkeeps");
    let keeps = |app: &Path| {
        let web = named(app, "web", &[], Some(Mutation::KeepsOnRelaunch));
        Hosts::default().with("web", web)
    };
    let (app, dir) = held(&scratch, keeps, None);
    let walked = walk(&app, Some("web"));
    let _ = exact_session::close(&dir);
    assert_eq!(
        walked.err().map(|(step, _)| step).as_deref(),
        Some("reopen the host after the first edit")
    );
}

fn edit_seed(name: &str, mutation: Mutation, expected: &str) -> Wrong {
    let scratch = Scratch::new(name);
    let hosts = |app: &Path| Hosts::default().with("web", named(app, "web", &[], Some(mutation)));
    let (app, dir) = held(&scratch, hosts, None);
    let result = walk::expecting(&app, Some("web"), expected);
    let _ = exact_session::close(&dir);
    result.unwrap_err()
}

#[test]
#[ignore = "hourly: full named-host CLI walk"]
fn seeded_a_replayed_edit_that_drops_the_typed_draft() {
    if !support::isolated() {
        return;
    }
    let wrong = edit_seed("hdraft", Mutation::DropsDraft, "replayed");
    eprintln!("replayed draft seed refused: {wrong:?}");
    assert_eq!(wrong.0, "the token edit keeps the typed draft");
}

#[test]
#[ignore = "hourly: full named-host CLI walk"]
fn seeded_a_host_edit_answer_that_differs_from_its_declared_answer() {
    if !support::isolated() {
        return;
    }
    let wrong = edit_seed("hanswer", Mutation::SaysReplayed, "kept");
    eprintln!("declared answer seed refused: {wrong:?}");
    assert_eq!(wrong.0, "web token edit answers kept");
}

/// Whether a refused typed edit, on the engine or on a `web` that states it refuses
/// `set-style`, left the app's source as it was, through `seed`'s carrier.
fn refused_edit_writes_nothing(name: &str, host: Option<&str>, seed: Option<Seed>) -> bool {
    let scratch = Scratch::new(name);
    let refusing = |app: &Path| {
        let web = named(app, "web", &["set-style"], None);
        Hosts::default().with("web", web)
    };
    let (app, dir) = held(&scratch, refusing, seed);
    let source = || std::fs::read(app.join("app.contract")).unwrap();
    let opened = source();
    let words = [
        "set-style",
        "not-found",
        "--property",
        "gap",
        "--value",
        "red",
    ];
    let ran = run(&app, "open", &walk::aimed(host, &["open", "/nowhere"]))
        .and_then(|_| run(&app, "a refused typed edit", &walk::aimed(host, &words)));
    let _ = exact_session::close(&dir);
    let id = ["session.refused", "cli.host-unsupported"][host.is_some() as usize];
    assert_eq!(ran.unwrap()["findings"][0]["id"], id);
    source() == opened
}

/// A typed edit refused, by the session's check or by a host by name, writes nothing: a
/// session that writes the source although the edit was refused is seen.
#[test]
#[ignore = "hourly: full named-host CLI walk"]
fn seeded_a_session_that_writes_the_source_although_the_edit_was_refused() {
    if !support::isolated() {
        return;
    }
    for host in [None, Some("web")] {
        assert!(refused_edit_writes_nothing("hstyle", host, None));
        let seed = Some(Seed::WritesRefusedEdit);
        assert!(!refused_edit_writes_nothing("hstyled", host, seed));
    }
}

#[test]
fn replacing_prepared_binaries_keeps_the_harness_snapshot() {
    if !support::isolated() {
        return;
    }
    let scratch = Scratch::new("binary-snapshot");
    let source = scratch.0.join("source");
    let held = scratch.0.join("held");
    std::fs::create_dir_all(&source).unwrap();
    {
        let name = "exact";
        std::fs::write(source.join(name), b"prepared").unwrap();
    }
    support::snapshot(&source, &held);
    {
        let name = "exact";
        let replacement = source.join("new");
        std::fs::write(&replacement, b"replacement").unwrap();
        std::fs::rename(replacement, source.join(name)).unwrap();
        assert_eq!(std::fs::read(held.join(name)).unwrap(), b"prepared");
    }
}

#[test]
fn the_carrier_keeps_connections_with_a_small_descriptor_budget() {
    if !support::isolated() {
        return;
    }
    const CHILD: &str = "EXACT_CARRIER_DESCRIPTOR_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let result = std::process::Command::new("sh")
            .args(["-c", "ulimit -n 256 || exit 1; exec \"$0\" --exact the_carrier_keeps_connections_with_a_small_descriptor_budget --nocapture"])
            .arg(std::env::current_exe().unwrap())
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        return;
    }
    let scratch = Scratch::new("descriptor-budget");
    let dir = scratch.start("s");
    let front = scratch.0.join("front");
    support::proxy(&front, &dir, Seed::ReadsTitle);
    let ballast: Vec<_> = (0..150)
        .map(|_| std::fs::File::open("/dev/null").unwrap())
        .collect();
    let clients: Vec<_> = (0..12)
        .map(|_| {
            let client = Client::connect(&front).unwrap();
            client.call(Op::Url).unwrap();
            client
        })
        .collect();
    for client in &clients {
        client.call(Op::Url).unwrap();
    }
    drop((clients, ballast));
}

#[test]
fn a_spent_host_reply_replays_with_its_commit_verdict() {
    spent_reply_replay(None, true);
}

#[test]
fn seeded_replay_that_reports_acceptance_for_spent_refusal_is_refused() {
    spent_reply_replay(Some(Mutation::ReportsAcceptedOnReplay), false);
}

fn spent_reply_replay(mutation: Option<Mutation>, replays: bool) {
    let scratch = Scratch::new(if replays {
        "host-spent"
    } else {
        "host-spent-seed"
    });
    let app = scratch.0.join("app");
    std::fs::create_dir(&app).unwrap();
    std::fs::write(
        app.join("app.contract"),
        include_str!("refused-reply.contract"),
    )
    .unwrap();
    let dir = exact_session::default_dir(&app).unwrap();
    let make = exact_session::core_engine_for(&app, &dir);
    let hosts = Hosts::default().with("web", named(&app, "web", &[], mutation));
    exact_session::start_for(Some(&app), &dir, make, hosts).unwrap();
    let run = |words: &[&str]| support::exact(&app, words).unwrap();
    let opened = run(&["open", "web", "/"]);
    assert_eq!(opened["verdict"], "pass", "{opened}");
    let answered = run(&["answer", "web", "1", "--failed", "network failed"]);
    let point = checkpoint(&answered);
    let reopened = run(&["reopen", "web", &point]);
    let requests = run(&["requests", "web"]);
    exact_session::close(&dir).unwrap();

    assert_eq!(answered["verdict"], "pass", "{answered}");
    assert_eq!(
        answered["result"]["commit"]["verdict"], "CommitRefused",
        "{answered}"
    );
    assert!(
        answered["result"]["commit"]["cause"]
            .as_str()
            .is_some_and(|cause| cause.contains("NonFiniteValue")),
        "{answered}"
    );
    assert_eq!(exact_session::api::parse_checkpoint(&point).unwrap().0, 2);
    assert_eq!(requests["result"]["outstanding"], json!([]), "{requests}");
    if replays {
        assert_eq!(reopened["verdict"], "pass", "{reopened}");
        assert_eq!(checkpoint(&reopened), point);
    } else {
        assert_ne!(reopened["verdict"], "pass", "{reopened}");
        let message = reopened["findings"][0]["message"].as_str().unwrap();
        assert!(
            message.contains("replayed as Accepted") && message.contains("expected CommitRefused"),
            "{reopened}"
        );
    }
}
