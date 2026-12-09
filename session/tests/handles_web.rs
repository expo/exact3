//! Hourly real browser leg: the CLI exits during launch, then waits for the same answer.
mod support;
use exact_session::{
    api::{Answer, Op},
    client::Client,
    Hosts, Started,
};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

struct Running {
    app: PathBuf,
    dir: PathBuf,
}
impl Running {
    fn start(root: &Path, name: &str, fail: bool) -> Self {
        let app = root.join(name);
        support::copy_app(&app);
        let dir = exact_session::default_dir(&app).unwrap();
        let hosts = Hosts::default().carrier(
            "web",
            Arc::new(move |app, dir| {
                exact_session_host::stage::advance(dir, "launch")?;
                std::thread::sleep(Duration::from_secs(2));
                if fail {
                    return Err("controlled launch failure; repair the carrier".into());
                }
                Ok(Box::new(exact_session_web::Web::launch_at(app, dir)?))
            }),
        );
        let served = app.clone();
        assert!(matches!(
            exact_session::start_with(&dir, move || exact_session::core_engine(&served), hosts),
            Ok(Started::New(_))
        ));
        Self { app, dir }
    }
    fn exact(&self, words: &[&str]) -> Value {
        support::exact(&self.app, words).unwrap()
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        exact_session::close(&self.dir).unwrap();
    }
}
fn answer(e: &Value) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!([
        e["result"],
        e["findings"],
        e["verdict"],
        e["exit_code"]
    ]))
    .unwrap()
}

#[test]
#[ignore = "real browser and deliberately slow launch run hourly"]
fn hourly_handles_web_and_cli_equality() {
    let scratch = support::Scratch::new("handle-web");
    let a = Running::start(&scratch.0, "a", false);
    let b = Running::start(&scratch.0, "b", false);
    support::exact_binary();
    let initial = a.exact(&["checkpoint"])["result"]["checkpoint"].clone();
    let start = Instant::now();
    let started = a.exact(&["open", "web", "/", "--handle"]);
    let returned = start.elapsed();
    assert!(
        returned < Duration::from_millis(200),
        "handle took {returned:?}: {started}"
    );
    let handle = started["result"]["handle"]["handle"].as_str().unwrap();
    let miss = a.exact(&["wait", handle, "--within", "1"]);
    assert_eq!(miss["findings"][0]["id"], "session.wait-missed");
    assert!(miss["findings"][0]["message"]
        .as_str()
        .unwrap()
        .contains("launch"));
    let busy = a.exact(&["show", "web", "title"]);
    assert!(busy["findings"][0]["message"]
        .as_str()
        .unwrap()
        .contains(handle));
    let listed = a.exact(&["handles"]);
    assert_eq!(listed["result"]["handles"][0]["state"], "running");
    let done = a.exact(&["wait", handle, "--within", "10000"]);
    assert_eq!(done["verdict"], "pass");
    assert!(start.elapsed() >= Duration::from_secs(2));
    assert_eq!(a.exact(&["checkpoint"])["result"]["checkpoint"], initial);
    let blocked = b.exact(&["open", "web", "/"]);
    assert_eq!(
        answer(&done),
        answer(&blocked),
        "both forms return identical answer bytes"
    );
    let c = Client::connect(&a.dir).unwrap();
    let Answer::OpenDone(verdict) = c
        .call(Op::WaitHandle {
            handle: handle.into(),
            within_ms: 0,
        })
        .unwrap()
    else {
        panic!("no verdict")
    };
    // Text rendering is read through a later CLI process too.
    let text = std::process::Command::new(support::exact_binary())
        .args(["wait", handle, "--within", "0"])
        .current_dir(&a.app)
        .output()
        .unwrap();
    assert!(text.status.success());
    let rendered = String::from_utf8(text.stdout).unwrap();
    let (body, _) = rendered
        .split_once("\n\n")
        .expect("answer before command receipt");
    assert_eq!(format!("{body}\n").as_bytes(), verdict.text.as_bytes());
    let finished = b.exact(&["handles"]);
    assert_eq!(
        finished["result"]["handles"][0]["verdict"]["text"]
            .as_str()
            .unwrap()
            .as_bytes(),
        verdict.text.as_bytes()
    );
    let leases = a.exact(&["leases"]);
    assert!(leases["result"]["leases"]
        .as_array()
        .unwrap()
        .iter()
        .any(|l| l["resource"].as_str().unwrap().starts_with("port:") && l["alive"] == true));
    println!("real web handle returned in {returned:?}; launch and first scene {:?}; equal answer {} bytes", start.elapsed(), answer(&done).len());
    drop((a, b));
    let a = Running::start(&scratch.0, "fail-a", true);
    let b = Running::start(&scratch.0, "fail-b", true);
    let started = a.exact(&["open", "web", "/", "--handle"]);
    let handle = started["result"]["handle"]["handle"].as_str().unwrap();
    let done = a.exact(&["wait", handle, "--within", "10000"]);
    let blocked = b.exact(&["open", "web", "/"]);
    assert_ne!(done["verdict"], "pass");
    assert_eq!(
        answer(&done),
        answer(&blocked),
        "launch refusals match byte for byte"
    );
}
