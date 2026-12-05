use super::*;
use exact_session::CoreSessionHost as Interim;
#[allow(dead_code)]
#[path = "../../../tests/support/walk-fixtures.rs"]
mod fixtures;

fn result(host: &mut dyn Host, record: Record) -> Value {
    serde_json::to_value(host.send(record).result.unwrap()).unwrap()
}
fn style(id: &str, property: &str) -> Record {
    Record::Style {
        test_id: id.into(),
        property: property.into(),
    }
}

#[test]
fn unrouted_surface_matches_the_engine_and_refuses_each_seed() {
    let app = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/hello");
    for seed in ["", "missing-surface", "accept-elsewhere"] {
        let mut run = Running::app(seed, &app);
        let opened = run.host.send(Record::Open("/".into()));
        if seed == "missing-surface" {
            assert!(opened
                .result
                .unwrap_err()
                .message
                .contains("no development session surface"));
            continue;
        }
        assert!(matches!(opened.result, Ok(Answered::Opened(Ok(ref url))) if url == "/"));
        let mut engine = Interim::launch(&app, &run.scratch.path().join("reference")).unwrap();
        assert_eq!(
            result(&mut engine, Record::Open("/".into())),
            json!({"opened":{"Ok":"/"}})
        );
        let before = run.host.send(Record::Revisions).at;
        for record in [
            Record::Open("/".into()),
            Record::Back,
            Record::Url,
            Record::Requests,
            Record::Cancelled,
        ] {
            let actual = result(&mut run.host, record.clone());
            let expected = result(&mut engine, record);
            if actual.get("input").is_some() {
                assert_eq!(actual["input"]["verdict"], expected["input"]["verdict"]);
            } else {
                assert_eq!(actual, expected);
            }
        }
        assert_eq!(run.host.send(Record::Revisions).at, before);
        let actual = result(&mut run.host, Record::Open("/elsewhere".into()));
        let expected = result(&mut engine, Record::Open("/elsewhere".into()));
        if seed == "accept-elsewhere" {
            assert_ne!(
                actual["opened"]["Err"]["reason"],
                expected["opened"]["Err"]["reason"]
            );
        } else {
            assert_eq!(
                actual["opened"]["Err"]["reason"],
                expected["opened"]["Err"]["reason"]
            );
            assert!(actual["opened"]["Err"]["fix"]
                .as_str()
                .unwrap()
                .contains("declares no routes"));
        }
        assert_eq!(
            run.probe("document.body.textContent.includes('Hello world')"),
            true
        );
    }
}

#[test]
fn every_keyed_row_restyles_and_typed_edits_match_the_engine() {
    let scratch = tempfile::tempdir().unwrap();
    let app = scratch.path().join("app");
    fixtures::feed(
        &app,
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/web-fixture/feed"),
    );
    for seed in ["", "first-row-only"] {
        let mut run = Running::app(seed, &app);
        let mut engine = Interim::launch(&app, &run.scratch.path().join("reference")).unwrap();
        for host in [&mut run.host as &mut dyn Host, &mut engine] {
            result(host, Record::Open("/".into()));
            let Answered::Requests(work) = host.send(Record::Requests).result.unwrap() else {
                panic!("requests")
            };
            result(
                host,
                Record::Reply {
                    capability: work[0].capability.clone(),
                    reply: Completion::Response {
                        status: 200,
                        headers: vec![],
                        body: br#"[{"id":"1","title":"One"},{"id":"2","title":"Two"}]"#.to_vec(),
                    },
                },
            );
        }
        for id in ["row-1", "row-2", "entry"] {
            assert_eq!(
                result(&mut run.host, Record::Inspect(id.into())),
                result(&mut engine, Record::Inspect(id.into()))
            );
        }
        for host in [&mut run.host as &mut dyn Host, &mut engine] {
            result(
                host,
                Record::SetToken {
                    name: "feed.ink".into(),
                    value: "#b91c1c".into(),
                    range: None,
                },
            );
        }
        let mut failures = vec![];
        for id in ["row-1", "row-2"] {
            if result(&mut run.host, style(id, "text_color"))
                != result(&mut engine, style(id, "text_color"))
            {
                failures.push(id);
            }
        }
        assert_eq!(
            failures,
            if seed.is_empty() {
                vec![]
            } else {
                vec!["row-2"]
            }
        );
        if !seed.is_empty() {
            continue;
        }
        run.probe(
            "self.rowNodes=['row-1','row-2'].map(id=>document.body.sessionHost.node(id));true",
        );
        for host in [&mut run.host as &mut dyn Host, &mut engine] {
            result(
                host,
                Record::SetStyle {
                    test_id: "entry".into(),
                    property: "gap".into(),
                    value: "16".into(),
                },
            );
        }
        let actual = result(&mut run.host, style("entry", "row_gap"));
        let expected = result(&mut engine, style("entry", "row_gap"));
        let px = |v: &Value| {
            v["style"]
                .as_str()
                .unwrap()
                .trim_end_matches("px")
                .parse::<f64>()
                .unwrap()
        };
        assert!(
            (px(&actual) - px(&expected)).abs() < 0.0001,
            "{actual} / {expected}"
        );
        assert_eq!(run.probe("[...document.querySelectorAll('[data-testid=entry]')].map(n=>getComputedStyle(n).rowGap)"), json!(["16px", "16px"]));
        assert_eq!(
            run.probe(
                "self.rowNodes.every((n,i)=>n===document.body.sessionHost.node('row-'+(i+1)))"
            ),
            true
        );
        assert_eq!(
            result(&mut run.host, Record::Texts("list".into())),
            result(&mut engine, Record::Texts("list".into()))
        );
        eprintln!(
            "keyed list: three inspections, both token colours and both typed row gaps agree"
        );
    }
}

#[test]
fn development_publications_open_in_a_real_browser() {
    let baseline: Value = serde_json::Value::Object(
        std::fs::read_dir(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web/tests/events-baseline"),
        )
        .unwrap()
        .flat_map(|entry| {
            let row: serde_json::Map<String, Value> =
                serde_json::from_slice(&std::fs::read(entry.unwrap().path()).unwrap()).unwrap();
            row
        })
        .collect(),
    );
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut accepted = 0;
    for name in baseline.as_object().unwrap().keys() {
        let mut run = Running::app("", &repo.join(name));
        let answer = run.host.send(Record::Open("/".into()));
        assert!(
            matches!(answer.result, Ok(Answered::Opened(Ok(_)))),
            "{name}: {answer:?}: {}",
            run.probe("self.hostErrors")
        );
        assert_eq!(run.probe("!!document.body.sessionHost"), true, "{name}");
        accepted += 1;
    }
    assert_eq!(accepted, baseline.as_object().unwrap().len());
    assert!(
        accepted >= 16,
        "the publication corpus fell below its acceptance floor"
    );
    eprintln!("DEVELOPMENT_BROWSER_ACCEPTED={accepted}");
}
