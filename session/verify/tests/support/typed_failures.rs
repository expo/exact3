use super::{call_app, fact, run, run_any, run_seeded, Copy};
use serde_json::{json, Value};
use std::fs;
use std::path::Path;

const HTTP: [(&str, &str); 4] =
    [("Timeout", "timeout"), ("Refused", "refused"), ("Status", "status"), ("Decode", "decode")];
const CALL: [(&str, &str); 3] = [
    ("UnknownSource", "unknown-source"),
    ("BadArguments", "bad-arguments"),
    ("Unavailable", "unavailable"),
];

fn app(family: &str, kind: &str, name: &str) -> Copy {
    let app = if family == "call" {
        call_app("call-shown", name)
    } else {
        Copy::of("tests/apps/request-shown", name)
    };
    let (source, message) = if family == "call" {
        ("", format!("load: the verification world returned {kind}"))
    } else {
        (
            "source load() -> Item:\n  url \"https://fixture.example/item\"\n\n",
            format!("the verification world returned {kind} for https://fixture.example/item"),
        )
    };
    let program = format!(
        r#"type Item = {{
  title: string,
}}

{source}component Request:
  resource item = load() as shape Item else empty(title="Loading")
  derive displayed = match failure(item) {{ case some(why) => why.message != {message:?}, case none => true }}
  view:
    column:
      text item.title testId="status"
      if failed(item):
        if displayed:
          text "Could not load the item" testId="failure"
"#,
    );
    fs::write(app.0.join("app.contract"), program).unwrap();
    app
}

fn authored(app: &Path, source: &str) -> Value {
    fs::write(app.join("failure.test.contract"), source).unwrap();
    run_any(app, &["test", "failure.test.contract"])
}

fn counterexamples(family: &str, name: &str, kinds: &[(&str, &str)]) {
    let mut failures = vec![];
    for &(kind, word) in kinds {
        let app = app(family, kind, word);
        let receipt = run(&app.0, &["verify", "--depth", "0"]);
        let claim = fact(&receipt, "requests");
        let line = format!("fail {family} {name:?} as {word} times 1");
        println!("{line}: {claim}");
        let script = claim["counterexample"]["test_contract"].as_str().unwrap_or_default();
        if claim["verdict"] != "false" || !script.contains(&line) {
            failures.push(format!("{line}: {claim}"));
            continue;
        }
        let tested = authored(&app.0, script);
        assert_eq!(tested["exit_code"], 1, "{tested}");
        let row = &tested["result"]["tests"][0];
        assert_eq!(row["failures"], json!(["expected tree to have \"failure\""]), "{tested}");
        assert_eq!(row["carrier_asks"], 0, "{tested}");
        assert_eq!(row["inputs"], claim["counterexample"]["inputs"], "{tested}");
        assert_eq!(row["injected"].as_array().unwrap().len(), 1, "{tested}");
        let injected = &row["injected"][0]["reply"];
        let replay_kind = if family == "call" {
            &injected["Called"]["Err"]["kind"]
        } else {
            &injected["Failed"]["kind"]
        };
        assert_eq!(replay_kind, kind, "{tested}");
        println!("exact test: {row}");
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn typed_fetch_counterexamples_run_as_authored_tests() {
    counterexamples("fetch", "https://fixture.example/item", &HTTP);
}

#[test]
#[ignore = "hourly: builds the fixture carrier"]
fn hourly_typed_call_counterexamples_run_as_authored_tests() {
    counterexamples("call", "load", &CALL);
}

#[test]
fn seeded_a_different_failure_word_cannot_refute_the_fact() {
    if !cfg!(debug_assertions) || std::env::var_os("EXACT_VERIFY_TEST_BINARY").is_some() {
        return;
    }
    let app = app("fetch", "Timeout", "wrong-failure-word");
    let receipt =
        run_seeded(&app.0, &["verify", "--depth", "0"], Some("request-wrong-failure-word"));
    let claim = fact(&receipt, "requests");
    assert_eq!(claim["verdict"], "unknown", "{claim}");
    assert!(
        claim["obligation"].as_str().unwrap().contains("wrong failure: Failed { kind: Network"),
        "{claim}"
    );
    assert!(claim["counterexample"].is_null(), "{claim}");
    println!("{claim}");
}

#[test]
#[ignore = "hourly: builds the fixture carrier"]
fn hourly_app_sources_are_validated_and_unmatched_calls_use_the_carrier() {
    let app = call_app("call-shown", "fault-carrier-control");
    let rejected =
        authored(&app.0, "test \"undeclared\":\n  fail call \"loa\" as unavailable times 1\n");
    assert!(rejected["result"].is_null(), "{rejected}");
    assert!(
        rejected["findings"][0]["message"]
            .as_str()
            .unwrap()
            .contains("fail call names undeclared app source \"loa\"; declared app sources: load"),
        "{rejected}"
    );
    let real = authored(
        &app.0,
        "test \"real carrier\"\n  at \"/\"\n  expect text \"status\" == \"Loaded\"\n",
    );
    assert_eq!(real["exit_code"], 0, "{real}");
    assert_eq!(real["result"]["tests"][0]["carrier_asks"], 1, "{real}");
    assert_eq!(real["result"]["tests"][0]["injected"], json!([]), "{real}");
    println!("{real}");
}
