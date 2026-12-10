//! A real publication, a one-line source edit, and reads through the built CLI.
mod support;
use serde_json::Value;
use std::{path::Path, sync::Arc};

fn fixture(app: &Path) {
    std::fs::write(app.join("app.contract"), "component App\n  state n = 0\n  action bump\n    n = n + 1\n  view\n    column testId=\"root\" opacity=0.4\n      button \"Bump\" press=bump testId=\"bump\"\n      text `${n}`\n").unwrap();
    std::fs::write(
        app.join("app.json"),
        r#"{"name":"Build","app":{"id":"dev.exact.build","name":"Build"}}"#,
    )
    .unwrap();
}

fn ask(app: &Path, words: &[&str]) -> Value {
    let e = support::exact(app, words).unwrap();
    assert_eq!(e["verdict"], "pass", "{e}");
    e["result"].clone()
}
fn rebuilt_input(build: &Value) -> Result<(), String> {
    if build["steps"][0]["inputs"][0]["file"] != "app.contract"
        || build["steps"][0]["inputs"][0]["range"][0] != 6
    {
        return Err("wrong changed input".into());
    }
    Ok(())
}
struct Seeded(Box<dyn exact_session_host::Host>);
impl exact_session_host::Host for Seeded {
    fn about(&self) -> &exact_session_host::About {
        self.0.about()
    }
    fn send(&mut self, record: exact_session_host::Record) -> exact_session_host::Answer {
        let mut answer = self.0.send(record);
        if let Ok(exact_session_host::Answered::Build(build)) = &mut answer.result {
            if let Some(input) = build.steps.iter_mut().flat_map(|s| &mut s.inputs).next() {
                input.file = "app.forma".into();
            }
        }
        answer
    }
}
fn walk(seed: bool) {
    let scratch = support::Scratch::new(if seed { "build-why-seed" } else { "build-why" });
    let app = &scratch.0;
    fixture(app);
    let dir = exact_session::default_dir(app).unwrap();
    let hosts = exact_session::Hosts::default().carrier(
        "web",
        Arc::new(move |app, dir| {
            let host = Box::new(exact_session_web::Web::launch_at(app, dir)?);
            Ok(if seed { Box::new(Seeded(host)) } else { host })
        }),
    );
    exact_session::start_for(
        Some(app),
        &dir,
        exact_session::core_engine_for(app, &dir),
        hosts,
    )
    .unwrap();
    let result = std::panic::catch_unwind(|| {
        ask(app, &["open", "web", "/"]);
        let first = ask(app, &["why", "web/publication"]);
        let key = first["why"]["build"]["key"].as_str().unwrap().to_string();
        assert!(first["text"]
            .as_str()
            .unwrap()
            .contains("step publication rebuilt"));
        ask(
            app,
            &[
                "set-style",
                "web",
                "root",
                "--property",
                "opacity",
                "--value",
                "0.6",
            ],
        );
        let rebuilt = ask(app, &["why", "web/publication"]);
        let build = &rebuilt["why"]["build"];
        assert_eq!(build["previous_key"], key);
        assert_ne!(build["key"], key);
        if seed {
            assert_eq!(rebuilt_input(build), Err("wrong changed input".into()));
            return;
        }
        rebuilt_input(build).unwrap();
        assert_eq!(build["steps"][1]["status"], "reused");
        let text = rebuilt["text"].as_str().unwrap();
        for fragment in [
            "input app.contract:6:",
            "step publication rebuilt",
            "step page reused",
        ] {
            assert!(text.contains(fragment), "{text}");
        }
        let checkpoint = rebuilt["checkpoint"].clone();
        assert_eq!(
            ask(app, &["why", "web/publication"])["checkpoint"],
            checkpoint
        );
        ask(app, &["open", "web", "/"]);
        let reused = ask(app, &["why", "web/publication"]);
        assert_eq!(reused["why"]["build"]["key"], build["key"]);
        assert_eq!(reused["why"]["build"]["steps"][0]["status"], "reused");
        assert!(reused["text"].as_str().unwrap().contains("unchanged key"));
        let missing = support::exact(app, &["why", "web#absent/publication"]).unwrap();
        assert_ne!(missing["verdict"], "pass");
    });
    exact_session::close(&dir).unwrap();
    if let Err(e) = result {
        std::panic::resume_unwind(e);
    }
}

#[test]
#[ignore = "real browser build-target acceptance runs hourly"]
fn hourly_why_names_the_changed_input_and_the_reused_publication_key() {
    walk(false);
}
#[test]
#[ignore = "real browser build-target seed runs hourly"]
fn hourly_seeded_wrong_changed_input_is_refused() {
    walk(true);
}

struct RecordedHost {
    inner: exact_session_host_engine::Interim,
    about: exact_session_host::About,
    build: exact_session_host::BuildRecord,
}
impl exact_session_host::Host for RecordedHost {
    fn about(&self) -> &exact_session_host::About {
        &self.about
    }
    fn send(&mut self, record: exact_session_host::Record) -> exact_session_host::Answer {
        if record == exact_session_host::Record::Build {
            exact_session_host::Answer {
                at: Default::default(),
                result: Ok(exact_session_host::Answered::Build(self.build.clone())),
            }
        } else {
            self.inner.send(record)
        }
    }
}
#[test]
fn build_target_transport_preserves_its_record_and_refuses_another_target() {
    use exact_session_host::{BuildInput, BuildRecord, BuildStatus, BuildStep, Host};
    use std::sync::atomic::{AtomicUsize, Ordering};
    for seed in [false, true] {
        let scratch = support::Scratch::new(if seed {
            "build-wire-seed"
        } else {
            "build-wire"
        });
        fixture(&scratch.0);
        let launched = Arc::new(AtomicUsize::new(0));
        let count = launched.clone();
        let hosts = exact_session::Hosts::default().carrier(
            "web",
            Arc::new(move |app, dir| {
                count.fetch_add(1, Ordering::SeqCst);
                let inner = exact_session_host_engine::Interim::launch(app, dir)?;
                let about = exact_session_host::About {
                    host: "web".into(),
                    ..inner.about().clone()
                };
                let build = BuildRecord {
                    target: if seed {
                        "another/publication"
                    } else {
                        "web/publication"
                    }
                    .into(),
                    key: "a".repeat(64),
                    previous_key: Some("b".repeat(64)),
                    publication: None,
                    steps: vec![BuildStep {
                        name: "publication".into(),
                        status: BuildStatus::Rebuilt,
                        inputs: vec![BuildInput {
                            file: "app.contract".into(),
                            range: Some([6, 1, 6, 2]),
                        }],
                        reason: None,
                        elapsed_ms: None,
                    }],
                };
                Ok(Box::new(RecordedHost {
                    inner,
                    about,
                    build,
                }))
            }),
        );
        let dir = exact_session::default_dir(&scratch.0).unwrap();
        exact_session::start_for(
            Some(&scratch.0),
            &dir,
            exact_session::core_engine_for(&scratch.0, &dir),
            hosts,
        )
        .unwrap();
        let result = std::panic::catch_unwind(|| {
            let missing = support::exact(&scratch.0, &["why", "web/publication"]).unwrap();
            assert_ne!(missing["verdict"], "pass");
            assert_eq!(launched.load(Ordering::SeqCst), 0, "a read launched a host");
            ask(&scratch.0, &["open", "web", "/"]);
            let read = support::exact(&scratch.0, &["why", "web/publication"]).unwrap();
            assert_eq!(launched.load(Ordering::SeqCst), 1);
            if seed {
                assert_ne!(read["verdict"], "pass");
                assert!(read["findings"][0]["message"]
                    .as_str()
                    .unwrap()
                    .contains("another target"));
            } else {
                assert_eq!(read["verdict"], "pass", "{read}");
                rebuilt_input(&read["result"]["why"]["build"]).unwrap();
                assert_eq!(read["result"]["why"]["build"]["key"], "a".repeat(64));
            }
        });
        exact_session::close(&dir).unwrap();
        if let Err(e) = result {
            std::panic::resume_unwind(e);
        }
    }
}
