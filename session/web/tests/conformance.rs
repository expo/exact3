use exact_session_host_conformance::{conform, conform_with};
use exact_session_web::Web;
use std::path::Path;

#[test]
fn the_web_host_conforms() {
    let scratch = tempfile::Builder::new()
        .prefix("exw-")
        .tempdir_in("/tmp")
        .unwrap();
    let app = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../apps/notes")
        .canonicalize()
        .unwrap();
    let mut host = Web::launch(&app, scratch.path(), "notes").expect("web launch");
    let resources: serde_json::Value = serde_json::from_slice(
        &std::fs::read(scratch.path().join("notes/resources.json")).unwrap(),
    )
    .unwrap();
    let start = std::time::Instant::now();
    // Uninstrumented carrier check; browser-witness verification runs in lib tests.
    let report = conform_with(&mut host, &app, scratch.path(), None).expect("the check runs");
    eprintln!("web conformance: {:?}", start.elapsed());
    assert_eq!(report.failures, []);
    assert_eq!(report.refused, []);
    assert_eq!(report.unreached, []);
    assert!(
        !scratch.path().join("notes").exists(),
        "the lease and outputs are released"
    );
    let pid = resources["browser"].as_u64().unwrap().to_string();
    assert!(!std::process::Command::new("kill")
        .args(["-0", &pid])
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap()
        .success());
    let port = resources["port"].as_u64().unwrap() as u16;
    assert!(std::net::TcpListener::bind(("127.0.0.1", port)).is_ok());
}

#[test]
fn collection_journey_presents_its_numbered_rows() {
    use exact_session_host::{Answered, Host, Record};

    let scratch = tempfile::tempdir().unwrap();
    let app = scratch.path().join("app");
    exact_session::copy_app(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/notes"),
        &app,
    )
    .unwrap();
    std::fs::write(
        app.join("app.contract"),
        include_str!("../../tests/scroll/app.contract"),
    )
    .unwrap();
    let mut web = Web::launch(&app, scratch.path(), "journey").unwrap();
    web.send(Record::Open("/".into())).result.unwrap();
    let Answered::Texts(labels) = web.send(Record::Texts("products".into())).result.unwrap() else {
        panic!("expected list text");
    };
    assert_eq!(labels, (0..40).map(|i| i.to_string()).collect::<Vec<_>>());
    let mut reference =
        exact_session_host_engine::Interim::launch(&app, &scratch.path().join("reference"))
            .unwrap();
    let failures = exact_session_host_conformance::conform_inputs(&mut web, &mut reference);
    web.send(Record::Close).result.unwrap();
    reference.send(Record::Close).result.unwrap();
    assert_eq!(failures, []);
}

#[test]
fn reader_a7_conformance_sends_the_accepted_password_again_after_relaunch() {
    use exact_session_host::{About, Answer, Answered, Host, Record, Verdict};

    struct Observed {
        host: exact_session_host_engine::Interim,
        about: About,
        secure_types: Vec<bool>,
        relaunched: bool,
    }

    impl Host for Observed {
        fn about(&self) -> &About {
            &self.about
        }

        fn send(&mut self, record: Record) -> Answer {
            if let Some(verb) = record
                .verb()
                .filter(|verb| self.about.refuses.iter().any(|r| r == verb))
            {
                return Answer {
                    at: self.host.send(Record::Revisions).at,
                    result: Err(Box::new(self.about.refusal(verb))),
                };
            }
            let typing = matches!(&record, Record::Type { text, .. } if text == "0731");
            self.relaunched |= record == Record::Relaunch;
            let answer = self.host.send(record);
            if typing {
                assert!(matches!(
                    answer.result,
                    Ok(Answered::Input {
                        verdict: Verdict::Accepted,
                        ..
                    })
                ));
                self.secure_types.push(self.relaunched);
            }
            answer
        }
    }

    let scratch = tempfile::Builder::new()
        .prefix("ex-a7-")
        .tempdir_in("/tmp")
        .unwrap();
    let app = scratch.path().join("app");
    std::fs::create_dir(&app).unwrap();
    std::fs::write(
        app.join("app.contract"),
        r#"component App
  state value = ""
  action edit(text: string)
    value = text
  view
    input type="password" value=value input=edit testId="pin" aria-label="PIN"
"#,
    )
    .unwrap();
    std::fs::write(
        app.join("slice.toml"),
        r#"[[step]]
name = "open"
open = "/"

[[step]]
name = "type"
events = [{ text = ["pin", "0731"] }]
"#,
    )
    .unwrap();
    let host =
        exact_session_host_engine::Interim::launch(&app, &scratch.path().join("host")).unwrap();
    let mut about = host.about().clone();
    about
        .refuses
        .extend(["set-token".into(), "set-style".into()]);
    let mut observed = Observed {
        host,
        about,
        secure_types: Vec::new(),
        relaunched: false,
    };
    let failures = conform(&mut observed, &app, scratch.path()).unwrap();
    assert_eq!(observed.secure_types, [false, true], "{failures:?}");
}
