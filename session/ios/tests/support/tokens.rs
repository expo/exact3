use super::*;
use exact_session_host::{Applied, Completion};
use serde_json::json;
fn send(host: &mut Ios, record: Record) -> Answered {
    let answer = host.send(record.clone());
    eprintln!(
        "{} => {}",
        serde_json::to_string(&record).unwrap(),
        serde_json::to_string(&answer).unwrap()
    );
    answer.result.unwrap()
}
fn styles(host: &mut Ios) -> Vec<Option<String>> {
    ["title-1", "title-2", "title", "save"]
        .into_iter()
        .map(|id| {
            match send(
                host,
                Record::Style {
                    test_id: id.into(),
                    property: "text_color".into(),
                },
            ) {
                Answered::Style(value) => value,
                answer => panic!("Style answered {answer:?}"),
            }
        })
        .collect()
}
fn state(host: &mut Ios) -> Value {
    let url = serde_json::to_value(send(host, Record::Url)).unwrap();
    let text = serde_json::to_value(send(host, Record::Texts("title".into()))).unwrap();
    let mut work = serde_json::to_value(send(host, Record::Requests)).unwrap();
    for w in work["requests"].as_array_mut().unwrap() {
        w.as_object_mut().unwrap().remove("capability");
    }
    json!([url, text, work])
}
fn reply(host: &mut Ios, file: &str) {
    let Answered::Requests(work) = send(host, Record::Requests) else {
        panic!("no requests")
    };
    let capability = work[0].capability.clone();
    let body = fs::read(exact_apple_tool::root().join("apps/notes/data").join(file)).unwrap();
    send(
        host,
        Record::Reply {
            capability,
            reply: Completion::Response {
                status: 200,
                headers: vec![],
                body,
            },
        },
    );
}
fn setup(seed: &str) -> (Ios, PathBuf, String) {
    let name = format!("token-{seed}-{}", std::process::id());
    let root = std::env::temp_dir().join(&name);
    let app = resident_tests::stage_app(
        &exact_apple_tool::root().join("apps/notes"),
        root.join("app"),
    );
    let mut host = Ios::launch(&name, &app, &root).unwrap();
    host.seed = seed.into();
    if !seed.is_empty() {
        host.device.as_mut().unwrap().stop(host.pid).unwrap();
        host.stream = None;
        fs::remove_file(&host.socket).unwrap();
        host.start_with(seed).unwrap();
    }
    send(&mut host, Record::Open("/".into()));
    reply(&mut host, "notes.json");
    send(&mut host, Record::Press("row-2".into()));
    reply(&mut host, "note-2.json");
    send(
        &mut host,
        Record::Type {
            test_id: "title".into(),
            text: "The typed draft".into(),
        },
    );
    send(&mut host, Record::Press("save".into()));
    (host, root, name)
}
fn edit(host: &mut Ios, value: &str) -> Answered {
    send(
        host,
        Record::SetToken {
            name: "note.ink".into(),
            value: value.into(),
            range: None,
        },
    )
}
#[path = "publication.rs"]
mod publication;
#[test]
#[ignore = "creates and deletes its own iOS simulator"]
fn token_product_round_trip_and_three_seeds() {
    let app = exact_apple_tool::root().join("apps/notes/app.forma");
    let launched = fs::read(&app).unwrap();
    let mut expected = None;
    for seed in ["", "reload-kept", "stale-ink", "edit-drift", "scene-style"] {
        let (mut host, root, name) = setup(seed);
        if seed == "scene-style" {
            let answer = host.send(Record::Style {
                test_id: "title-1".into(),
                property: "text_color".into(),
            });
            assert!(answer
                .result
                .unwrap_err()
                .message
                .contains("platform-colour"));
            eprintln!("seed scene-style refused: platform-colour");
            send(&mut host, Record::Close);
            fs::remove_dir_all(root).unwrap();
            continue;
        }
        let held = state(&mut host);
        let pending = publication::pending(&mut host);
        assert!(!pending.is_empty());
        let pid = host.pid;
        let before = styles(&mut host);
        assert_eq!(before[0].as_deref(), Some("#1d4ed8ff"));
        let answer = edit(&mut host, "#B91C1C");
        assert!(matches!(answer, Answered::TokenSet(Applied::Kept)));
        let after = styles(&mut host);
        let presented = publication::presented(&mut host);
        let unchanged = state(&mut host) == held && publication::pending(&mut host) == pending;
        let landed = publication::finish(&mut host, pending[0].capability.clone());
        let mut faults = Vec::new();
        if !unchanged || !landed || host.pid != pid {
            faults.push("kept state and capability");
        }
        if after[0].as_deref() != Some("#b91c1cff") {
            faults.push("edited UIKit colour");
        }
        if let Some(expected) = &expected {
            if &presented != expected {
                faults.push("rebuilt presentation");
            }
        }
        if seed.is_empty() {
            assert!(faults.is_empty(), "{faults:?}");
            let revision = host.at;
            for (name, value) in [("note.nowhere", "#000000"), ("note.ink", "12px")] {
                let answer = host.send(Record::SetToken {
                    name: name.into(),
                    value: value.into(),
                    range: None,
                });
                assert_eq!(answer.result.unwrap_err().id, "session.refused");
                assert_eq!(host.at, revision);
                assert_eq!(publication::presented(&mut host), presented);
            }
            // Rebuild independently and replay exactly the journal taken before the edit.
            let source = root.join(&name).join("source/app.contract");
            let mut compile_session = contract::CompileSession::new();
            compile_session.set_design_overlay(Some((
                source.with_extension("forma"),
                host.design.clone().unwrap().into(),
            )));
            let product = host
                .publication()
                .replace_in(
                    Some(&mut compile_session),
                    &name,
                    &root.join("comparison"),
                    &source,
                    None,
                )
                .unwrap();
            let mut journal = host.journal.clone();
            journal.pop(); // The completion proved above follows the comparison checkpoint.
            host.restart(Some(product)).unwrap();
            host.play(&journal, |_, _, _| Ok(())).unwrap();
            assert_eq!(publication::presented(&mut host), presented);
            assert_eq!(state(&mut host), held);
            expected = Some(presented);
            eprintln!("in-place equals rebuilt: every node, platform text and UIKit colour");
            send(&mut host, Record::Relaunch);
            send(&mut host, Record::Open("/".into()));
            reply(&mut host, "notes.json");
            assert_eq!(styles(&mut host)[0].as_deref(), Some("#1d4ed8ff"));
        } else {
            let required = match seed {
                "reload-kept" => "kept state and capability",
                "stale-ink" => "edited UIKit colour",
                _ => "rebuilt presentation",
            };
            assert!(faults.contains(&required), "{seed}: {faults:?}");
            eprintln!("seed {seed} refused: {faults:?}");
        }
        assert_eq!(fs::read(&app).unwrap(), launched);
        assert_eq!(
            fs::read(root.join(&name).join("source/app.forma")).unwrap(),
            launched
        );
        send(&mut host, Record::Close);
        drop(host);
        fs::remove_dir_all(root).unwrap();
    }
}
