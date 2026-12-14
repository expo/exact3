//! The board through the built command, over a private copy of notes.
#![cfg(unix)]
mod support;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;

struct App(PathBuf);
#[derive(Clone, Copy, Debug, PartialEq)]
enum Seed {
    PastBound,
    DeclarationOnly,
    OneCopy,
    Checkpoint,
}
impl App {
    fn new() -> Self {
        let app = PathBuf::from("/tmp").join(format!("b2-{}-{}", std::process::id(), {
            static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        }));
        let _ = std::fs::remove_dir_all(&app);
        exact_session::copy_app(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/notes"),
            &app,
        )
        .unwrap();
        let scenarios = scenarios(&app);
        std::fs::write(
            app.join("board.json"),
            serde_json::to_vec(&scenarios).unwrap(),
        )
        .unwrap();
        Self(app)
    }
}
impl Drop for App {
    fn drop(&mut self) {
        let _ = exact_session::close(&exact_session::default_dir(&self.0).unwrap());
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn scenarios(app: &Path) -> Value {
    let reply = |file| json!({"response":{"status":200,"body":std::fs::read_to_string(app.join("data").join(file)).unwrap()}});
    let answer = |url: &str, reply: Value| json!({"method":"GET","url":format!("https://notes.example{url}"),"reply":reply});
    let list = answer("/notes", reply("notes.json"));
    let note = answer("/notes/2", reply("note-2.json"));
    let rows = [
        ("list", "/", json!([]), json!([list])),
        (
            "detail",
            "/",
            json!([{"press":"row-2"}]),
            json!([list, note]),
        ),
        (
            "third",
            "/notes/9",
            json!([]),
            json!([
                list,
                answer("/notes/9", json!({"response":{"status":404,"body":""}}))
            ]),
        ),
        (
            "outstanding",
            "/",
            json!([{"press":"row-2"}]),
            json!([list]),
        ),
        (
            "failed",
            "/",
            json!([{"press":"row-2"}]),
            json!([list, answer("/notes/2", json!({"failed":"offline"}))]),
        ),
    ];
    Value::Array(rows.into_iter().map(|(name,url,prefix,fixture)| json!({
        "name":name,"host":"engine","url":url,"prefix":prefix,"fixture":fixture,
        "reads":[{"texts":"list"},{"texts":"title"},{"style":{"test_id":"title-1","property":"text_color"}}],"cached":null
    })).collect())
}
fn exact(app: &Path, words: &[&str]) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_exact"))
        .args(words)
        .arg("--json")
        .current_dir(app)
        .output()
        .unwrap();
    let envelope: Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|_| panic!("{words:?}: {}", String::from_utf8_lossy(&out.stderr)));
    if let Some(op) = envelope["verb"].as_str().and_then(exact_cli::operation) {
        let errors = support::validate(&exact_cli::schema::output(op), &envelope);
        assert!(errors.is_empty(), "{words:?}: {errors:?}");
    }
    envelope
}
fn pass(app: &Path, words: &[&str]) -> Value {
    let e = exact(app, words);
    assert_eq!(e["verdict"], "pass", "{words:?}: {e}");
    e["result"].clone()
}
fn board(r: &Value) -> &[Value] {
    r["said"]["board"]["cards"].as_array().expect("board cards")
}
fn count(r: &Value) -> u64 {
    r["checkpoint"]
        .as_str()
        .unwrap()
        .split('.')
        .next()
        .unwrap()
        .parse()
        .unwrap()
}
fn colour(c: &Value) -> Option<&str> {
    c["preview"]["preview"]["seen"]
        .as_array()?
        .iter()
        .find_map(|s| s["style"]["value"].as_str())
}

fn launches(app: &Path) -> usize {
    let dir = if app.join(".exact/r").exists() {
        app.join(".exact/r")
    } else {
        exact_session::default_dir(app).unwrap()
    };
    let root = dir.join("board");
    std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|e| std::fs::read_dir(e.path()).into_iter().flatten().count())
        .sum()
}
fn walk(app: &Path) {
    let declared = pass(app, &["studio", "declare", "board.json", "--live", "2"]);
    assert_eq!(board(&declared).len(), 5);
    assert_eq!(launches(app), 0);
    let recorded = pass(app, &["record"]);
    assert_eq!(count(&recorded), count(&declared));
    assert_eq!(
        recorded["turns"][0]["input"]["studio"]["declare"]
            .as_array()
            .unwrap()
            .len(),
        5
    );
    assert!(board(&declared).iter().all(|c| c["live"] == false));
    let first = pass(app, &["studio", "select", "list"]);
    assert_eq!(
        count(&first),
        count(&declared) + 1,
        "checkpoint advances once"
    );
    assert_eq!(
        board(&first).iter().filter(|c| c["live"] == true).count(),
        1
    );
    assert_eq!(launches(app), 1);
    let second = pass(app, &["studio", "select", "detail"]);
    assert_eq!(
        board(&second).iter().filter(|c| c["live"] == true).count(),
        2
    );
    assert_eq!(launches(app), 2);
    let refused = exact(app, &["studio", "select", "third"]);
    assert_eq!(refused["findings"][0]["id"], "studio.live-bound");
    assert!(!refused["findings"][0]["fixes"]
        .as_array()
        .unwrap()
        .is_empty());
    assert_eq!(count(&refused["result"]), count(&second));
    let edited = pass(app, &["studio", "edit", "note.ink", "#B91C1C"]);
    assert_eq!(
        edited["said"]["edited"]["copies"].as_array().unwrap().len(),
        2
    );
    let shown = pass(app, &["studio", "show"]);
    assert_eq!(count(&shown), count(&edited) + 1);
    assert!(board(&shown)[..2]
        .iter()
        .all(|c| c["current"] == true && colour(c) == Some("#b91c1cff")));
    assert!(board(&shown)[2..].iter().all(|c| c["current"] == false));
    let mut started = vec![];
    for _ in 0..20 {
        let tick = pass(app, &["studio", "tick", "--wait", "100"]);
        started.extend(
            tick["said"]["ticked"]["started"]
                .as_array()
                .unwrap()
                .clone(),
        );
        let now = pass(app, &["studio", "show"]);
        if board(&now).iter().all(|c| c["current"] == true) {
            break;
        }
    }
    assert_eq!(started.len(), 3);
    assert_eq!(launches(app), 5);
    let current = pass(app, &["studio", "show"]);
    assert!(board(&current).iter().all(|c| c["current"] == true));
    pass(app, &["studio", "input", "list", "press", "row-2"]);
    pass(app, &["studio", "deselect", "list"]);
    let saved = pass(app, &["checkpoint"]);
    let checkpoint = saved["checkpoint"].as_str().unwrap();
    pass(app, &["studio", "deselect", "detail"]);
    pass(app, &["reopen", checkpoint]);
    let restored = pass(app, &["studio", "show"]);
    assert_eq!(board(&restored).len(), 5);
    assert_eq!(
        board(&restored)
            .iter()
            .filter(|c| c["live"] == true)
            .map(|c| c["name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["detail"]
    );
    pass(app, &["close"]);
    assert!(
        !exact_session::default_dir(app).unwrap().exists(),
        "close releases the board and session directories"
    );
}

#[test]
fn studio_cli() {
    let app = App::new();
    walk(&app.0);
}

/// The same command walk, with a byte-stream carrier mutating one session behaviour.
fn seeded(seed: Seed, expected: &str) {
    let app = App::new();
    proxy(&app.0, seed);
    let refused =
        std::panic::catch_unwind(|| walk(&app.0)).expect_err("the walk accepted the seed");
    let message = refused
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| refused.downcast_ref::<&str>().map(|s| s.to_string()))
        .unwrap_or_default();
    assert!(
        message.contains(expected),
        "{seed:?} refused at another step: {message}"
    );
}
#[test]
fn seeded_a_select_that_launches_past_the_bound() {
    seeded(Seed::PastBound, "studio.live-bound");
}
#[test]
fn seeded_a_reopen_that_restores_only_the_declaration() {
    seeded(Seed::DeclarationOnly, "detail");
}
#[test]
fn seeded_an_edit_that_reaches_only_one_live_card() {
    seeded(Seed::OneCopy, "#b91c1cff");
}
#[test]
fn seeded_a_board_operation_that_keeps_the_checkpoint() {
    seeded(Seed::Checkpoint, "checkpoint advances once");
}

fn proxy(app: &Path, seed: Seed) {
    use exact_session::{
        api::{Op, Reply, Request},
        client::Client,
    };
    use std::io::BufReader;
    use std::os::unix::net::UnixListener;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };
    let real = app.join(".exact/r");
    let seen = Arc::new(AtomicUsize::new(0));
    let hosts = exact_session::Hosts::default().carrier(
        "engine",
        Arc::new(move |app, dir| {
            let inner = exact_session_host_engine::Interim::launch(app, dir)?;
            Ok(Box::new(EditedOne {
                inner,
                skip: seed == Seed::OneCopy && seen.fetch_add(1, Ordering::Relaxed) == 1,
            }))
        }),
    );
    exact_session::start_with(&real, exact_session::core_engine_for(app, &real), hosts).unwrap();
    let dir = exact_session::default_dir(app).unwrap();
    std::fs::create_dir_all(&dir).unwrap();
    let socket = exact_session::socket(&dir);
    let listener = UnixListener::bind(&socket).unwrap();
    std::thread::spawn(move || {
        let mut closing = false;
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut input = BufReader::new(stream.try_clone().unwrap());
            let client = Client::connect(&real).unwrap();
            while let Some(mut request) =
                exact_session::api::receive::<Request>(&mut input).unwrap()
            {
                if let Op::Studio {
                    bounds: Some(bounds),
                    ..
                } = &mut request.op
                {
                    if seed == Seed::PastBound {
                        bounds.live += 1;
                    }
                }
                let reopened = matches!(request.op, Op::Reopen(_));
                let select = matches!(&request.op,Op::Studio { op:exact_studio_api::Op::Select(name),.. } if name=="list");
                closing = request.op == Op::Close;
                let result = client.call(request.op);
                let mut checkpoint = client.checkpoint();
                if select && seed == Seed::Checkpoint {
                    let (n, digest) = exact_session::api::parse_checkpoint(&checkpoint).unwrap();
                    checkpoint = exact_session::api::checkpoint(n - 1, digest);
                }
                if reopened && seed == Seed::DeclarationOnly {
                    client
                        .call(Op::Studio {
                            op: exact_studio_api::Op::Deselect("detail".into()),
                            bounds: None,
                        })
                        .unwrap();
                }
                let reply = Reply {
                    seq: request.seq,
                    checkpoint,
                    result,
                };
                if exact_session::api::send(&mut stream, &reply).is_err() || closing {
                    break;
                }
            }
            if closing {
                break;
            }
        }
        let _ = std::fs::remove_file(socket);
        let _ = std::fs::remove_dir(dir);
    });
}

struct EditedOne {
    inner: exact_session_host_engine::Interim,
    skip: bool,
}
impl exact_session_host::Host for EditedOne {
    fn about(&self) -> &exact_session_host::About {
        self.inner.about()
    }
    fn send(&mut self, record: exact_session_host::Record) -> exact_session_host::Answer {
        use exact_session_host::{Answer, Answered, Applied, Record};
        if self.skip && matches!(record, Record::SetToken { .. }) {
            return Answer {
                at: Default::default(),
                result: Ok(Answered::TokenSet(Applied::Kept)),
            };
        }
        self.inner.send(record)
    }
}

#[test]
fn board_refusal_fixtures() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../diag/fixtures");
    for entry in exact_diag::catalog::ENTRIES
        .iter()
        .filter(|e| e.layer == "studio")
    {
        let code = entry.id.name.strip_prefix("studio.").unwrap();
        let fixture = root.join(entry.id.name).join("input/code");
        assert_eq!(std::fs::read_to_string(fixture).unwrap().trim(), code);
        let app = App::new();
        let path = &app.0;
        pass(path, &["open", "/"]);
        pass(path, &["studio", "declare", "board.json", "--live", "2"]);
        let command = match code {
            "unknown" => vec!["studio", "select", "absent"],
            "declared" => vec!["studio", "declare", "board.json"],
            "no-host" => {
                let mut s = scenarios(path)[0].clone();
                s["name"] = json!("unavailable");
                s["host"] = json!("absent");
                std::fs::write(path.join("unavailable.json"), json!([s]).to_string()).unwrap();
                vec!["studio", "declare", "unavailable.json"]
            }
            "live-bound" => {
                pass(path, &["studio", "select", "list"]);
                pass(path, &["studio", "select", "detail"]);
                vec!["studio", "select", "third"]
            }
            "not-reproduced" => {
                let mut s = scenarios(path)[0].clone();
                s["name"] = json!("broken");
                s["prefix"] = json!([{"press":"absent"}]);
                std::fs::write(path.join("broken.json"), json!([s]).to_string()).unwrap();
                pass(path, &["studio", "declare", "broken.json"]);
                vec!["studio", "select", "broken"]
            }
            "edit" => vec!["studio", "edit", "absent", "#B91C1C"],
            _ => unreachable!(),
        };
        let e = exact(path, &command);
        assert_eq!(e["findings"][0]["id"], format!("studio.{code}"), "{e}");
        let record = root.join(format!("studio.{code}/record.json"));
        let text = format!(
            "{}\n",
            serde_json::to_string_pretty(&e["findings"][0]).unwrap()
        );
        if std::env::var_os("EXACT_BLESS").is_some() {
            std::fs::write(&record, &text).unwrap();
        }
        assert_eq!(
            std::fs::read_to_string(record).unwrap(),
            text,
            "fixture {code}"
        );
        // The repair is run against the same app and board that refused the operation.
        if code == "live-bound" {
            pass(path, &["studio", "deselect", "list"]);
        }
        match code {
            "declared" | "no-host" | "not-reproduced" => {
                let mut fixed = scenarios(path)[0].clone();
                fixed["name"] = json!("repaired");
                std::fs::write(path.join("repaired.json"), json!([fixed]).to_string()).unwrap();
                pass(path, &["studio", "declare", "repaired.json"]);
                pass(path, &["studio", "select", "repaired"]);
            }
            "edit" => {
                pass(path, &["studio", "edit", "note.ink", "#B91C1C"]);
            }
            "live-bound" => {
                pass(path, &["studio", "select", "third"]);
            }
            _ => {
                pass(path, &["studio", "select", "list"]);
            }
        }
    }
}

#[test]
fn one_carrier_runs_under_several_registry_names() {
    use exact_session::api::{Answer, Op};
    let app = App::new();
    pass(&app.0, &["studio", "declare", "board.json"]);
    let client =
        exact_session::client::Client::connect(&exact_session::default_dir(&app.0).unwrap())
            .unwrap();
    let send = |host: &str, record| {
        client
            .call(Op::Host {
                host: host.into(),
                record,
            })
            .unwrap()
    };
    for name in ["engine#list", "engine#detail"] {
        assert!(matches!(send(name, json!({"open":"/"})), Answer::Host(_)));
    }
    assert!(matches!(
        send("engine#detail", json!("close")),
        Answer::Closed(_)
    ));
    let Answer::Host(remaining) = send("engine#list", json!("url")) else {
        panic!("the other copy closed")
    };
    assert_eq!(remaining["result"]["Ok"]["url"], "/");
    assert!(client
        .call(Op::Host {
            host: "engine#../escape".into(),
            record: json!("url")
        })
        .is_err());
}
