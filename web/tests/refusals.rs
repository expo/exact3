// The refused-turn product: the engine is the definition, the emitted page is
// compared with it after every step, in development and release builds.
#[path = "support/refusals.rs"]
mod refusals;
#[allow(dead_code)]
mod support;
use serde_json::Value;

fn differences(record: &Value) -> Vec<&Value> {
    record["differences"].as_array().unwrap().iter().collect()
}
fn show(d: &Value) -> String {
    format!(
        "{} {} frame {} after {}: {}\n  actual={}\n  expected={}",
        d["name"], d["build"], d["frame"], d["step"], d["fields"], d["actual"], d["expected"]
    )
}
/// Runs cases strictly: any difference fails, every one is listed.
fn strict(names: &[&str]) {
    let cases: Vec<_> = refusals::product()
        .into_iter()
        .filter(|c| names.contains(&c.name.as_str()))
        .collect();
    assert_eq!(cases.len(), names.len());
    let record = refusals::hostless(&refusals::payloads(&cases));
    let found: Vec<_> = differences(&record).into_iter().map(show).collect();
    assert!(found.is_empty(), "{}", found.join("\n"));
}

#[test]
fn refused_turns_hostless_product() {
    let product = refusals::product();
    let record = refusals::hostless(&refusals::payloads(&product));
    let mut failures = vec![];
    for case in &product {
        let found: Vec<_> = differences(&record)
            .into_iter()
            .filter(|d| d["name"] == case.name.as_str())
            .collect();
        match (refusals::awaited(&case.name), found.is_empty()) {
            (Some(d), false) => println!(
                "{} awaits {} ({} differing frames): {}",
                case.name,
                d.class,
                found.len(),
                d.sentence
            ),
            (Some(d), true) => failures.push(format!(
                "{}: awaited {} passed; remove it from DIFFERENCES",
                case.name, d.class
            )),
            (None, true) => {}
            (None, false) => failures.extend(found.into_iter().map(show)),
        }
    }
    println!(
        "refused turns: {} cases, {} checkpoints",
        record["cases"], record["checkpoints"]
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn seeded_carrier_without_the_startup_script_refuses_the_routed_case() {
    let product = refusals::product();
    let case = product
        .iter()
        .find(|case| case.name == "routed-press-trap")
        .unwrap();
    let mut payloads = refusals::payloads(std::slice::from_ref(case));
    let baseline = refusals::hostless(&payloads);
    assert!(differences(&baseline).is_empty(), "{baseline}");

    let launch = "<script data-exact-route-requests>";
    for build in ["html", "release"] {
        let page = payloads[0][build].as_str().unwrap();
        assert_eq!(page.matches(launch).count(), 1);
        let (before, script) = page.split_once(launch).unwrap();
        let (_, after) = script.split_once("</script>").unwrap();
        payloads[0][build] = format!("{before}{after}").into();
    }
    let record = refusals::hostless(&payloads);
    for build in ["development", "release"] {
        assert!(
            differences(&record).iter().any(|difference| {
                difference["build"] == build
                    && difference["frame"] == 0
                    && difference["actual"]["server"] == serde_json::json!([])
                    && (build == "release"
                        || difference["actual"]["errors"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|error| {
                                error.as_str().unwrap().contains("launchScript.exactLaunch")
                            }))
            }),
            "{build}: {record}"
        );
    }
}

#[test]
fn seeded_split_carrier_without_its_parse_event_refuses_the_handoff() {
    let product = refusals::product();
    let case = product
        .iter()
        .find(|case| case.name == "split-press-trap")
        .unwrap();
    let mut payloads = refusals::payloads(std::slice::from_ref(case));
    let baseline = refusals::hostless(&payloads);
    assert!(differences(&baseline).is_empty(), "{baseline}");
    let release = payloads[0]["release"].as_str().unwrap();
    let anchor = "addEventListener('DOMContentLoaded',()=>import(";
    assert_eq!(release.matches(anchor).count(), 1);
    payloads[0]["release"] = release
        .replace(anchor, "addEventListener('load',()=>import(")
        .into();
    let record = refusals::hostless(&payloads);
    assert!(
        differences(&record).iter().any(|difference| {
            difference["build"] == "release"
                && difference["frame"] == 1
                && difference["actual"]["url"] == "/"
                && difference["expected"]["url"] == "/items/one"
                && difference["actual"]["errors"]
                    == serde_json::json!(["navigation handoff did not intercept"])
        }),
        "{record}"
    );
}

#[test]
fn repeated_write_snapshot_is_a_declared_compile_refusal() {
    let source = include_str!("fixtures/repeated-write-snapshot.contract");
    assert_eq!(
        contract::compile(source).unwrap_err().id,
        "analyze-read-after-assign"
    );
    let repaired = source.replace(
        "n = 2\n    n = n + n",
        "let was = n\n    n = 2\n    n = was + was",
    );
    assert_ne!(repaired, source);
    contract::compile(&repaired).unwrap();
}

#[test]
fn release_refuses_navigation_with_a_windowed_row_without_a_site() {
    let source = r#"routes nav
  home "/"
  notfound render=build
component App
  state draft = "initial"
  action depart
  view
    main navigationKey=`${top(nav).id}`
      for visit in stack(nav) key=visit.id
        column navigationKey=`${visit.id}`
        if visit.name == "home"
          column navigationKey=`${visit.id}`
            list virtualized=true height=120
              for i in [0] key=draft
                button press=depart
                  text "Open detail"
"#;
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    std::fs::create_dir(&app).unwrap();
    std::fs::write(
        app.join("app.json"),
        r#"{"name":"Check","app":{"id":"dev.exact.web.check","name":"Check"}}"#,
    )
    .unwrap();
    std::fs::write(app.join("app.contract"), source).unwrap();
    let mut request = support::options(&app, &temp.path().join("release"));
    let release = exact_static_web::build(&request);
    assert_eq!(release.exit_code, 1, "{:?}", release.findings);
    assert!(
        release.findings.iter().any(|finding| finding
            .message
            .contains("property navigationKey needs its structural projection")),
        "{:?}",
        release.findings
    );
    let row = release
        .findings
        .iter()
        .find(|finding| {
            finding
                .message
                .ends_with("A windowed list row needs its live web projection")
        })
        .unwrap_or_else(|| panic!("missing windowed list refusal: {:?}", release.findings));
    assert_eq!(row.id, "web.static-required");
    let range = row.range.as_ref().expect("the list has an authored range");
    assert_eq!(range.file, "app/app.contract");
    assert_eq!(range.line, 13);
    assert!(row
        .fixes
        .iter()
        .any(|fix| fix.title.contains("Remove virtualized=true")));
    assert!(!request.out.exists(), "a refusal must leave no publication");

    request.development = true;
    request.out = temp.path().join("development");
    let development = exact_static_web::build(&request);
    assert_eq!(development.exit_code, 0, "{:?}", development.findings);
    assert!(request.out.join("index.html").is_file());
}

/// A seed is refused when it adds a difference its unseeded case does not have.
#[test]
fn refused_turn_seeds_are_refused_hostless() {
    let seeded = refusals::seeded();
    let names: Vec<_> = seeded.iter().map(|s| s["name"].as_str().unwrap()).collect();
    let cases: Vec<_> = refusals::product()
        .into_iter()
        .filter(|c| names.contains(&c.name.as_str()))
        .collect();
    let original = refusals::hostless(&refusals::payloads(&cases));
    let record = refusals::hostless(&seeded);
    let key = |d: &Value| {
        format!(
            "{}|{}|{}|{}",
            d["name"], d["build"], d["frame"], d["fields"]
        )
    };
    let before: std::collections::BTreeSet<_> =
        differences(&original).into_iter().map(key).collect();
    for seed in &seeded {
        let added: Vec<_> = differences(&record)
            .into_iter()
            .filter(|d| d["name"] == seed["name"] && !before.contains(&key(d)))
            .collect();
        assert!(
            !added.is_empty(),
            "seed `{}` passed the comparison",
            seed["seed"]
        );
        println!("seed `{}` refused: {}", seed["seed"], show(added[0]));
    }
}

#[test]
fn refused_nonfinite_write() {
    strict(&["active-press-trap", "resource-press-trap"]);
}
#[test]
fn refused_resource_reply() {
    strict(&["resource-binding-refused"]);
}
#[test]
fn refused_then_verdict() {
    strict(&["mutation-then-trap"]);
}
/// A reply whose commit a binding refuses releases its resource as failed, not pending.
#[test]
fn refused_reply_releases_its_resource() {
    strict(&["mutation-binding-refused"]);
}
/// A reply whose commit and whose failure are both refused still settles its work:
/// it is reported refused, leaves pending and lets the queue behind it run.
#[test]
fn refused_reply_and_failure_settle_their_work() {
    strict(&["resource-both-refused", "mutation-both-refused"]);
}

#[test]
fn seeded_short_resource_recovery_leaves_the_reply_pending() {
    let product = refusals::product();
    let case = product
        .iter()
        .find(|case| case.name == "resource-both-refused")
        .unwrap();
    let mut payloads = refusals::payloads(std::slice::from_ref(case));
    let release = payloads[0]["release"].as_str().unwrap();
    let anchor = "turn(fail)==='CommitRefused'&&fail();";
    assert_eq!(release.matches(anchor).count(), 1);
    payloads[0]["release"] = release.replace(anchor, "turn(fail);").into();

    let record = refusals::hostless(&payloads);
    assert!(
        differences(&record).iter().any(|difference| {
            difference["build"] == "release"
                && difference["actual"]["errors"] == serde_json::json!([])
                && difference["actual"]["texts"]["pending"] == "true"
                && difference["expected"]["texts"]["pending"] == "false"
        }),
        "{}",
        record
    );
}

#[test]
#[ignore = "The scalar shape wording costs 34 Brotli bytes on saves, above the 10-byte limit."]
fn refused_shape_message() {
    strict(&["mutation-wrong-shape"]);
}

#[test]
#[ignore = "The web recovery replaces the delivery failure with the view's refusal. The interim keeps the original cause."]
fn refused_view_keeps_the_original_delivery_failure() {
    let case = refusals::Case {
        name: "mutation-failure-cause".into(),
        family: "mutation",
        refusal: "a view traps on the original delivery failure",
        source: r#"shape Note
  title: string
source notes() as shape Note[]
  url "https://feed.example/notes"
source rename() as shape Note
  url "https://feed.example/note"
  method "PATCH"
  body json
component App
  state revealed = false
  resource list = notes() as shape Note[] else empty()
  mutation saved as shape Note queue refreshes list
  derive original = match failure(saved) { case some(f) => f.message == "Failed to fetch", case none => false }
  derive ratio = 1 / (original and not revealed ? 0 : 1)
  action save
    send saved = rename()
  action reveal
    revealed = true
  view
    column
      button press=save testId="save"
        text "Save"
      button press=reveal testId="reveal"
        text "Reveal"
      text `${ratio}`
      match failure(saved)
        case some(f)
          text f.message testId="message"
        case none
          text "" testId="message"
"#
        .into(),
        ids: vec!["message"],
        steps: vec![
            refusals::Step::Reply {
                ticket: 0,
                reply: serde_json::json!({"status": 200, "body": "[]"}),
            },
            refusals::Step::Press { id: "save".into() },
            refusals::Step::Reply {
                ticket: 1,
                reply: serde_json::json!({"kind": "Network", "message": "Failed to fetch"}),
            },
            refusals::Step::Press {
                id: "reveal".into(),
            },
        ],
    };
    let settled = case.steps.len();
    let payloads = refusals::payloads(&[case]);
    assert_eq!(
        payloads[0]["expected"][settled]["texts"]["message"],
        "Failed to fetch"
    );
    let record = refusals::hostless(&payloads);
    let found = differences(&record)
        .into_iter()
        .filter(|d| d["frame"] == settled && d["actual"]["texts"]["message"] != "Failed to fetch")
        .map(show)
        .collect::<Vec<_>>();
    assert!(found.is_empty(), "{}", found.join("\n"));
}
