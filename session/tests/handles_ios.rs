//! The real simulator leg of handle opens, including warm stage timings and contention.
mod support;
use exact_session::{
    api::{parse_checkpoint, Answer, Op},
    client::Client,
};
use serde_json::{json, Value};
use std::{
    path::Path,
    time::{Duration, Instant},
};
fn exact(app: &Path, words: &[&str]) -> Value {
    support::exact(app, words).unwrap()
}
fn answer(value: &Value) -> Value {
    let mut result = value["result"].clone();
    let checkpoint = result["checkpoint"].as_str().unwrap();
    let (turns, _) = parse_checkpoint(checkpoint).expect("the open returned a checkpoint");
    result["checkpoint"] = json!(turns);
    json!([
        result,
        value["findings"],
        value["verdict"],
        value["exit_code"]
    ])
}

fn assert_current_checkpoint(app: &Path, opened: &Value) {
    let shown = exact(app, &["show", "ios"]);
    assert_eq!(shown["verdict"], "pass", "{shown}");
    assert_eq!(
        shown["result"]["checkpoint"],
        opened["result"]["checkpoint"]
    );
}

#[test]
#[ignore = "creates and deletes dedicated iOS simulators"]
fn hourly_notes_and_hello_handle_opens() {
    let scratch = support::Scratch::new("ios-handles");
    support::exact_binary();
    for name in ["notes", "hello"] {
        let app = scratch.0.join(name);
        exact_session::copy_app(
            &Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../apps")
                .join(name),
            &app,
        )
        .unwrap();
        assert_eq!(exact(&app, &["open", "/"])["verdict"], "pass");
        let blocking = exact(&app, &["open", "ios", "/"]);
        assert_eq!(blocking["verdict"], "pass", "{blocking}");
        assert_current_checkpoint(&app, &blocking);
        assert_eq!(exact(&app, &["close", "ios"])["verdict"], "pass");
        let dir = exact_session::default_dir(&app).unwrap();
        let client = Client::connect(&dir).unwrap();
        let start = Instant::now();
        let opened = exact(&app, &["open", "ios", "/", "--handle"]);
        let returned = start.elapsed();
        assert!(
            returned < Duration::from_millis(200),
            "{returned:?}: {opened}"
        );
        let handle = opened["result"]["handle"]["handle"].as_str().unwrap();
        let miss = exact(&app, &["wait", handle, "--within", "1"]);
        assert_eq!(miss["findings"][0]["id"], "session.wait-missed", "{miss}");
        let message = miss["findings"][0]["message"].as_str().unwrap();
        assert!(!message.contains("compile"), "{miss}");
        assert!(
            [
                "bundle assembly",
                "simulator lease",
                "simulator create",
                "simulator boot",
                "install",
                "launch"
            ]
            .iter()
            .any(|stage| message.contains(stage)),
            "{miss}"
        );
        let busy = exact(&app, &["show", "ios", "title"]);
        assert!(
            busy["findings"][0]["message"]
                .as_str()
                .unwrap()
                .contains(handle),
            "{busy}"
        );
        let mut stages = std::collections::BTreeMap::new();
        let mut device = None;
        loop {
            let listing = exact(&app, &["handles"]);
            let info = listing["result"]["handles"]
                .as_array()
                .unwrap()
                .iter()
                .find(|i| i["handle"] == handle)
                .unwrap();
            stages.insert(
                info["stage"].as_str().unwrap().to_owned(),
                info["stage_elapsed_ms"].as_u64().unwrap(),
            );
            if let Ok(bytes) = std::fs::read(
                dir.join("ios")
                    .join(dir.file_name().unwrap())
                    .join("lease.json"),
            ) {
                let lease: Value = serde_json::from_slice(&bytes).unwrap();
                if let Some(id) = lease["device"].as_str() {
                    device = Some(id.to_owned());
                }
            }
            if info["state"] != "running" {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(300), "open timeout");
            std::thread::sleep(Duration::from_millis(5));
        }
        let done = exact(&app, &["wait", handle, "--within", "1000"]);
        assert_eq!(answer(&done), answer(&blocking), "{done}");
        assert_current_checkpoint(&app, &done);
        let previous = blocking["result"]["checkpoint"].as_str().unwrap();
        let stale = exact(&app, &["reopen", "ios", previous]);
        assert_eq!(
            stale["findings"][0]["id"], "session.unknown-checkpoint",
            "{stale}"
        );
        assert_current_checkpoint(&app, &done);
        // LLP 1172.025 A7: a booted simulator is leased exclusively across opens.
        // Claim this device, so the pool's other slot and its neighbours are irrelevant.
        let device = device.expect("the owned simulator is recorded");
        let resource = format!("simulator:pool:{device}");
        let registry = exact_session_host::lease::Registry::machine().unwrap();
        let leases = exact(&app, &["leases"]);
        let lease = leases["result"]["leases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["resource"] == resource)
            .expect("the actual device is listed");
        let session = dir.file_name().unwrap().to_str().unwrap();
        assert_eq!(lease["holder"]["session"], session);
        assert_eq!(
            lease["holder"]["app"],
            app.canonicalize().unwrap().display().to_string()
        );
        assert_eq!(lease["alive"], true);
        let contender = exact_session_host::lease::Holder::current("contender", &app).unwrap();
        let refused = registry.claim(&resource, contender, None).err().unwrap();
        assert!(
            refused.contains(session)
                && refused.contains("held by session")
                && refused.contains("until released"),
            "{refused}"
        );
        assert!(!stages.contains_key("compile"), "{stages:?}");
        for stage in [
            "bundle assembly",
            "simulator lease",
            "install",
            "launch",
            "first scene",
        ] {
            assert!(stages.contains_key(stage), "{stages:?}");
        }
        let Answer::Handles(stored) = client.call(Op::Handles).unwrap() else {
            panic!("no handles")
        };
        eprintln!(
            "{name}: handle {} ms; warm stages (ms) {stages:?}; stored {} handles",
            returned.as_millis(),
            stored.len()
        );
        assert_eq!(exact(&app, &["close"])["verdict"], "pass");
        assert!(
            !registry
                .list()
                .unwrap()
                .iter()
                .any(|l| l.resource == resource && l.holder.session == session),
            "close releases this session's device lease"
        );
    }
}
