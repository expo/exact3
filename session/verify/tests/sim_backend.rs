//! End-to-end W1 checks for `exact verify --sim-backend` (LLP 1203 D5):
//! spawns a real external process speaking the stdio JSON-lines `SimBackend`
//! protocol, verifies provenance recording on the receipt, and checks fail-closed
//! refusal when `frozen_clock` is false or the simulator command is malformed.
#![forbid(unsafe_code)]

use exact_session_verify::{receipt as to_verdict, served, verify, Options};
use exact_session_verify_api::{CoverageOutcome, ExecutionOutcome};
use std::path::{Path, PathBuf};

fn routed() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/web-fixture/routes")
}

fn fixture_script(frozen_clock: bool) -> PathBuf {
    let tag = if frozen_clock { "frozen" } else { "unfrozen" };
    let path = std::env::temp_dir()
        .join(format!("exact-verify-sim-fixture-{tag}-{}.py", std::process::id()));
    let frozen_literal = if frozen_clock { "True" } else { "False" };
    let script = format!(
        r#"import json, sys
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    req = json.loads(line)
    op = req.get("op")
    if op == "provenance":
        rep = {{
            "kind": "provenance",
            "provenance": {{
                "name": "fixture-sim-proc",
                "version": "0.1.0",
                "capabilities": ["sim-v1"],
                "frozen_clock": {frozen_literal},
                "assumed_protocols": ["sim-http-jsonl-v1"]
            }}
        }}
    elif op in ("reset", "set-clock", "inject-fault", "restore"):
        rep = {{"kind": "ok"}}
    elif op == "snapshot":
        rep = {{"kind": "snapshot", "id": 1}}
    elif op == "handle-request":
        rep = {{
            "kind": "response",
            "response": {{
                "status": 200,
                "headers": {{"content-type": "application/json"}},
                "body": "{{\"ok\":true}}"
            }}
        }}
    else:
        rep = {{"kind": "error", "error": {{"error": "unsupported", "message": str(op)}}}}
    sys.stdout.write(json.dumps(rep) + "\n")
    sys.stdout.flush()
"#
    );
    std::fs::write(&path, script).expect("write fixture sim script");
    path
}

#[test]
fn verify_records_external_sim_provenance_when_clock_is_frozen() {
    let script = fixture_script(true);
    let cmd = format!("python3 -u '{}'", script.display());
    let options =
        Options { depth: 1, budget: 20, sim_backend: Some(cmd.clone()), ..Options::default() };
    let receipt = verify(&routed(), &options, exact_session::built_carrier(), None).unwrap();
    let prov = receipt.provenance().expect("receipt carries provenance");
    let ext = prov.external_sim.as_ref().expect("external_sim recorded");
    assert_eq!(ext.name, "fixture-sim-proc");
    assert!(ext.frozen_clock);
    assert_eq!(receipt.execution(), ExecutionOutcome::ZeroDefects);
    assert!(receipt.incomplete_reasons().is_empty());
    assert!(receipt.to_string().contains("external simulator: fixture-sim-proc 0.1.0"));
    let json = serde_json::to_value(&receipt).unwrap();
    let props = json["properties"].as_array().expect("fault probe property recorded");
    let probe = props
        .iter()
        .find(|p| p["fact"] == "sim-backend/fault-schedule")
        .expect("sim-backend/fault-schedule property present");
    assert_eq!(probe["verdict"], "held");
    assert_eq!(probe["evidence"]["kind"], "tested");

    let verdict = served(&routed(), Some(1), Some(20), None, Some(cmd));
    assert!(
        verdict.findings.iter().all(|f| f.id != "verify.false"),
        "unexpected verify.false finding: {:?}",
        verdict.findings
    );
    assert_eq!(verdict.result["provenance"]["external_sim"]["name"], "fixture-sim-proc");
    let _ = std::fs::remove_file(&script);
}

#[test]
fn seeded_backend_crash_defect_is_caught_shrunk_and_replayed() {
    let path = std::env::temp_dir()
        .join(format!("exact-verify-sim-crash-defect-{}.py", std::process::id()));
    let script = r#"import json, sys
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    req = json.loads(line)
    op = req.get("op")
    if op == "provenance":
        rep = {
            "kind": "provenance",
            "provenance": {
                "name": "seeded-crash-sim",
                "version": "0.1.0",
                "capabilities": ["sim-v1"],
                "frozen_clock": True,
                "assumed_protocols": ["sim-http-jsonl-v1"]
            }
        }
    elif op == "inject-fault":
        rep = {
            "kind": "error",
            "error": {"error": "fault", "message": "seeded crash recovery failure"}
        }
    elif op in ("reset", "set-clock", "restore"):
        rep = {"kind": "ok"}
    elif op == "snapshot":
        rep = {"kind": "snapshot", "id": 1}
    else:
        rep = {"kind": "response", "response": {"status": 200, "headers": {}, "body": "{}"}}
    sys.stdout.write(json.dumps(rep) + "\n")
    sys.stdout.flush()
"#;
    std::fs::write(&path, script).expect("write crash defect fixture");
    let cmd = format!("python3 -u '{}'", path.display());
    let options =
        Options { depth: 0, budget: 5, sim_backend: Some(cmd.clone()), ..Options::default() };
    let receipt = verify(&routed(), &options, exact_session::built_carrier(), None).unwrap();
    assert_eq!(receipt.execution(), ExecutionOutcome::Failed);
    assert!(!receipt.exit_ok());
    let json = serde_json::to_value(&receipt).unwrap();
    let probe = json["properties"]
        .as_array()
        .expect("properties")
        .iter()
        .find(|p| p["fact"] == "sim-backend/fault-schedule")
        .expect("fault schedule property");
    assert_eq!(probe["verdict"], "false");
    let shrunk_inputs = probe["counterexample"]["inputs"].as_array().expect("shrunk inputs");
    assert_eq!(
        shrunk_inputs.len(),
        1,
        "ScheduleTrace::shrink must reduce 3-event schedule to 1 minimal event, got: {shrunk_inputs:?}"
    );
    assert!(
        shrunk_inputs[0].as_str().unwrap_or("").contains("ServerCrashRestart"),
        "expected minimal ServerCrashRestart witness, got: {shrunk_inputs:?}"
    );

    let verdict = to_verdict(Ok(receipt));
    assert!(!verdict.findings.is_empty(), "receipt() must surface verify.false finding");
    let _ = std::fs::remove_file(&path);
}

#[test]
fn seeded_unfrozen_external_sim_fails_closed_in_verify_and_served() {
    let script = fixture_script(false);
    let cmd = format!("python3 -u '{}'", script.display());
    let options = Options { depth: 0, budget: 5, sim_backend: Some(cmd), ..Options::default() };
    let receipt = verify(&routed(), &options, exact_session::built_carrier(), None).unwrap();
    assert_eq!(receipt.coverage(), CoverageOutcome::Incomplete);
    assert!(!receipt.exit_ok());
    assert!(receipt.incomplete_reasons().iter().any(|r| r.contains("frozen virtual clock")));

    let verdict = to_verdict(Ok(receipt));
    assert!(
        !verdict.findings.is_empty(),
        "receipt() must fail closed with a finding when external sim clock is not frozen"
    );
    assert_eq!(verdict.result["coverage"], "incomplete");
    let _ = std::fs::remove_file(&script);
}

#[test]
fn seeded_malformed_or_missing_sim_backend_is_refused() {
    let options =
        Options { depth: 1, budget: 10, sim_backend: Some("   ".into()), ..Options::default() };
    assert!(verify(&routed(), &options, exact_session::built_carrier(), None).is_err());

    let missing = Options {
        depth: 1,
        budget: 10,
        sim_backend: Some("nonexistent-sim-backend-binary-xyz".into()),
        ..Options::default()
    };
    assert!(verify(&routed(), &missing, exact_session::built_carrier(), None).is_err());
}

#[test]
fn external_schema_queries_and_mutations_probe_and_shrink_post_crash_defect() {
    let dir =
        std::env::temp_dir().join(format!("exact-verify-schema-sim-app-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp schema app dir");
    std::fs::write(
        dir.join("store.exact.json"),
        r#"{
  "kind": "schema",
  "name": "demo-store",
  "shapes": {
    "Item": { "id": "string", "title": "string" }
  },
  "sources": [
    { "name": "items", "params": { "room": "string" }, "result": "Item[]" }
  ],
  "mutations": [
    { "name": "addItem", "params": { "title": "string" }, "result": "Item" }
  ]
}"#,
    )
    .expect("write schema json");
    std::fs::write(
        dir.join("app.contract"),
        r#"use Item, items, addItem from "./store.exact.json"

component App
  state draft = ""
  resource list = items(room="main") as shape Item[] else empty()
  mutation added as shape Item refreshes list
  action post
    send added = addItem(title=draft)
  view
    column
      for item in list.slice(0, 10) key=item.id
        text item.title
      button press=post testId="post"
        text "Post"
"#,
    )
    .expect("write contract app");

    let script_path = dir.join("schema_sim.py");
    let script = r#"import json, sys
crashed = False
fail_after_crash = ("--fail-mutation-after-crash" in sys.argv)
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    req = json.loads(line)
    op = req.get("op")
    if op == "provenance":
        rep = {
            "kind": "provenance",
            "provenance": {
                "name": "schema-sim",
                "version": "0.2.0",
                "capabilities": ["sim-v1"],
                "frozen_clock": True,
                "assumed_protocols": ["sim-http-jsonl-v1"]
            }
        }
    elif op == "reset":
        crashed = False
        rep = {"kind": "ok"}
    elif op in ("set-clock", "restore"):
        rep = {"kind": "ok"}
    elif op == "snapshot":
        rep = {"kind": "snapshot", "id": 1}
    elif op == "inject-fault":
        crashed = True
        rep = {"kind": "ok"}
    elif op == "handle-request":
        http = req["request"]
        path = http["path"]
        if fail_after_crash and crashed and path == "/m/addItem":
            rep = {"kind": "response", "response": {"status": 500, "headers": {}, "body": "{\"error\":\"post-crash mutation failed\"}"}}
        else:
            rep = {"kind": "response", "response": {"status": 200, "headers": {"content-type": "application/json"}, "body": "[]"}}
    else:
        rep = {"kind": "error", "error": {"error": "unsupported", "message": str(op)}}
    sys.stdout.write(json.dumps(rep) + "\n")
    sys.stdout.flush()
"#;
    std::fs::write(&script_path, script).expect("write schema sim script");

    // 1. Healthy run exercises both schema ops (`/q/items` and `/m/addItem`).
    let ok_cmd = format!("python3 -u '{}'", script_path.display());
    let ok_opts = Options { depth: 0, budget: 5, sim_backend: Some(ok_cmd), ..Options::default() };
    let ok_receipt = verify(&dir, &ok_opts, exact_session::built_carrier(), None).unwrap();
    let ok_json = serde_json::to_value(&ok_receipt).unwrap();
    let ok_probe = ok_json["properties"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["fact"] == "sim-backend/fault-schedule")
        .expect("fault schedule property");
    assert_eq!(ok_probe["verdict"], "held");
    assert!(
        ok_probe["detail"].as_str().unwrap_or("").contains("2 schema ops"),
        "expected 2 schema ops exercised, got: {}",
        ok_probe["detail"]
    );

    // 2. Seeded post-crash mutation defect shrinks 7-event schedule to 2 minimal events.
    let bad_cmd = format!("python3 -u '{}' --fail-mutation-after-crash", script_path.display());
    let bad_opts =
        Options { depth: 0, budget: 5, sim_backend: Some(bad_cmd), ..Options::default() };
    let bad_receipt = verify(&dir, &bad_opts, exact_session::built_carrier(), None).unwrap();
    assert_eq!(bad_receipt.execution(), ExecutionOutcome::Failed);
    let bad_json = serde_json::to_value(&bad_receipt).unwrap();
    let bad_probe = bad_json["properties"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["fact"] == "sim-backend/fault-schedule")
        .expect("fault schedule property");
    assert_eq!(bad_probe["verdict"], "false");
    let shrunk = bad_probe["counterexample"]["inputs"].as_array().expect("shrunk inputs");
    assert_eq!(shrunk.len(), 2, "expected 2-event minimal witness, got: {shrunk:?}");
    assert!(shrunk[0].as_str().unwrap_or("").contains("ServerCrashRestart"));
    assert!(shrunk[1].as_str().unwrap_or("").contains("/m/addItem"));

    let _ = std::fs::remove_dir_all(&dir);
}
