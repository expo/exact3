//! Cross-product Authoring Diaries v2 conformance & lifecycle tests for `exact feedback`.

use std::collections::BTreeSet;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Barrier};
use std::thread;

use exact_op::Verdict;
use serde_json::{json, Value};

fn run_args(cwd: &Path, args: &[&str]) -> exact_op::Envelope {
    let owned: Vec<String> = args.iter().map(|s| (*s).to_owned()).collect();
    exact_cli::run(&owned, cwd)
}

fn run_bin(
    cwd: &Path,
    cfg_dir: &Path,
    args: &[&str],
    envs: &[(&str, &str)],
) -> std::process::Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_exact"));
    cmd.args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .env("EXACT3_FEEDBACK_CONFIG_DIR", cfg_dir)
        .env_remove("EXACT3_FEEDBACK")
        .env_remove("EXACT3_FEEDBACK_SESSION")
        .env_remove("EXACT3_FEEDBACK_AUTO_SEND")
        .env_remove("EXACT3_FEEDBACK_TOKEN")
        .env_remove("EXACT3_FEEDBACK_ENDPOINT")
        .env_remove("EXACT3_SANDBOX")
        .env_remove("EXACT3_AGENT_SANDBOX")
        .env_remove("CI")
        .env_remove("GITHUB_ACTIONS")
        .env_remove("KUBERNETES_SERVICE_HOST")
        .env_remove("BUILDKITE")
        .env_remove("CIRCLECI")
        .env_remove("GITLAB_CI");
    for (k, v) in envs {
        cmd.env(k, v);
    }
    cmd.output().unwrap()
}

fn init_git_repo(dir: &Path) {
    for args in [
        &["init", "-q"][..],
        &["config", "user.email", "t@example.com"],
        &["config", "user.name", "T"],
    ] {
        let status = Command::new("git")
            .args(args)
            .current_dir(dir)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?} failed");
    }
}

fn commit_all(dir: &Path, msg: &str) {
    for args in [&["add", "-A"][..], &["commit", "-q", "-m", msg]] {
        let status = Command::new("git")
            .args(args)
            .current_dir(dir)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?} failed");
    }
}

fn write_staged_fixture(dir: &Path, sid: &str) -> PathBuf {
    let staged_dir = dir.join(".exact3/feedback/staged");
    fs::create_dir_all(&staged_dir).unwrap();
    let staged = json!({
        "payload": {
            "schemaVersion": 2,
            "product": "exact3",
            "sessionId": sid,
            "tier": 1,
            "items": [],
            "acks": [],
        },
        "secretMatches": 0,
        "highEntropyHits": 0,
        "payloadSha256": "0000000000000000000000000000000000000000000000000000000000000000",
    });
    let path = staged_dir.join(format!("{sid}.json"));
    fs::write(&path, serde_json::to_vec_pretty(&staged).unwrap()).unwrap();
    path
}

fn read_http_request(stream: &mut std::net::TcpStream) -> String {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut content_len = 0usize;
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).unwrap();
        if n == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((name, val)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                content_len = val.trim().parse().unwrap_or(0);
            }
        }
    }
    let mut body = vec![0u8; content_len];
    if content_len > 0 {
        reader.read_exact(&mut body).unwrap();
    }
    String::from_utf8_lossy(&body).into_owned()
}

fn write_http_response(stream: &mut std::net::TcpStream, status: &str, body: &str) {
    let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(resp.as_bytes()).unwrap();
    stream.flush().unwrap();
}

#[test]
fn exact_feedback_lifecycle_redaction_and_identifier_free_surface() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();

    // Seed git repo + Contract app with distinctive proprietary identifiers
    Command::new("git")
        .args(["init", "-q"])
        .current_dir(dir)
        .status()
        .unwrap();
    Command::new("git")
        .args(["config", "user.email", "t@example.com"])
        .current_dir(dir)
        .status()
        .unwrap();
    Command::new("git")
        .args(["config", "user.name", "T"])
        .current_dir(dir)
        .status()
        .unwrap();
    fs::write(
        dir.join("app.contract"),
        "component SecretPayrollScreen\n  state secretSalary = 100\n  view\n    text \"hi\"\n",
    )
    .unwrap();
    fs::write(
        dir.join("app.json"),
        "{\"name\":\"SecretPayroll\",\"app\":{\"id\":\"com.exact.secret\",\"name\":\"SecretPayroll\"}}\n",
    )
    .unwrap();
    Command::new("git")
        .args(["add", "."])
        .current_dir(dir)
        .status()
        .unwrap();
    Command::new("git")
        .args(["commit", "-q", "-m", "seed"])
        .current_dir(dir)
        .status()
        .unwrap();

    // Begin session
    let begin = run_args(dir, &["feedback", "begin", "--label", "eval-exact3"]);
    assert_eq!(begin.verdict, Verdict::Pass);

    // Trigger 2 failed checks + 1 passing check (retry streak) + local file edit (diff-check)
    fs::write(
        dir.join("app.contract"),
        "component Broken\n  view\n    ???\n",
    )
    .unwrap();
    assert_ne!(run_args(dir, &["check", "app.contract"]).exit_code, 0);
    assert_ne!(run_args(dir, &["check", "app.contract"]).exit_code, 0);
    fs::write(
        dir.join("app.contract"),
        "component SecretPayrollScreen\n  state secretSalary = 200\n  view\n    text \"hi\"\n",
    )
    .unwrap();
    let check_ok = run_args(dir, &["check", "app.contract"]);
    assert_eq!(
        check_ok.exit_code, 0,
        "check failed: {:?}",
        check_ok.findings
    );

    // Audit MUST fail with `feedback.audit-incomplete`
    let audit_fail = run_args(dir, &["feedback", "audit"]);
    assert_eq!(audit_fail.verdict, Verdict::Findings);
    assert_eq!(audit_fail.findings[0].id, "feedback.audit-incomplete");

    // Log workaround note for r-001 containing secret -> MUST be redacted
    let note = run_args(
        dir,
        &[
            "feedback",
            "note",
            "--kind",
            "workaround",
            "--for",
            "r-001",
            "--summary",
            "Fixed syntax error after Authorization: Bearer tok_live_9876543210abcdef123456",
        ],
    );
    assert_eq!(note.verdict, Verdict::Pass);

    // Audit now MUST pass!
    let audit_ok = run_args(dir, &["feedback", "audit"]);
    assert_eq!(audit_ok.verdict, Verdict::Pass);
    assert_eq!(audit_ok.result["data"]["summary"]["unexplainedReceipts"], 0);
    assert_eq!(audit_ok.result["data"]["summary"]["explainedReceipts"], 2);
    assert_eq!(audit_ok.result["data"]["summary"]["ackedReceipts"], 0);

    // Tier 2 --surface preview MUST contain zero proprietary Contract identifiers
    let preview = run_args(
        dir,
        &[
            "feedback",
            "preview",
            "--surface",
            "--repro-url",
            "https://user:pass@github.com/expo/exact3?token=secret#L9",
        ],
    );
    assert_eq!(preview.verdict, Verdict::Pass);
    let data = &preview.result["data"];
    let raw = serde_json::to_string(data).unwrap();
    assert!(
        !raw.contains("tok_live_9876543210abcdef123456"),
        "secret leaked"
    );
    assert!(raw.contains("[redacted]"));
    assert!(
        !raw.contains("SecretPayroll"),
        "Tier 2 leaked component identifier"
    );
    assert!(
        !raw.contains("secretSalary"),
        "Tier 2 leaked state identifier"
    );
    assert_eq!(data["schemaVersion"], 2);
    assert_eq!(data["product"], "exact3");
    assert_eq!(data["tier"], 2);
    assert_eq!(data["reproUrl"], "https://github.com/expo/exact3");
    assert_eq!(data["surfaceSummary"]["kind"], "exact3-structural-v1");
    assert_eq!(data["surfaceSummary"]["screenCount"], 1);
    assert_eq!(data["surfaceSummary"]["stateCount"], 1);

    // Non-TTY send under default `ask` MUST stage locally (spawned with null stdin = non-TTY)
    let send_out = Command::new(env!("CARGO_BIN_EXE_exact"))
        .args(["feedback", "send", "--yes", "--json"])
        .current_dir(dir)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(
        send_out.status.success(),
        "send failed: {}",
        String::from_utf8_lossy(&send_out.stderr)
    );
    let send_json: serde_json::Value = serde_json::from_slice(&send_out.stdout).unwrap();
    assert_eq!(send_json["result"]["data"]["staged"], true);
}

#[test]
fn exact_feedback_conforms_to_shared_redaction_vectors() {
    let vec_path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/feedback_redaction.json");
    let json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(vec_path).unwrap()).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();

    assert_eq!(run_args(dir, &["feedback", "begin"]).verdict, Verdict::Pass);
    for case in json["redactionCases"].as_array().unwrap() {
        let input: String = if let Some(s) = case.get("input").and_then(|v| v.as_str()) {
            s.to_owned()
        } else {
            case["inputParts"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap())
                .collect::<Vec<_>>()
                .join("")
        };
        let res = run_args(
            dir,
            &["feedback", "note", "--kind", "rough", "--summary", &input],
        );
        assert_eq!(res.verdict, Verdict::Pass, "case `{}` failed", case["name"]);
    }

    let preview = run_args(dir, &["feedback", "preview"]);
    assert_eq!(preview.verdict, Verdict::Pass);
    let items = preview.result["data"]["items"].as_array().unwrap();
    for (idx, case) in json["redactionCases"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
    {
        let name = case["name"].as_str().unwrap();
        let summary = items[idx]["summary"].as_str().unwrap();
        if let Some(forb) = case.get("mustNotContain").and_then(|v| v.as_array()) {
            for f in forb {
                let needle = f.as_str().unwrap();
                assert!(
                    !summary.contains(needle),
                    "case `{name}` leaked `{needle}` in `{summary}`"
                );
            }
        }
        if let Some(req) = case.get("mustContain").and_then(|v| v.as_array()) {
            for r in req {
                let needle = r.as_str().unwrap();
                assert!(
                    summary.contains(needle),
                    "case `{name}` missing `{needle}` in `{summary}`"
                );
            }
        }
    }
}

#[test]
fn pem_redaction_strips_private_keys_after_public_certificates_and_unterminated_blocks() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let cfg = tmp.path().join("cfg");

    let begin = run_bin(dir, &cfg, &["feedback", "begin", "--json"], &[]);
    assert!(begin.status.success());
    let sid = serde_json::from_slice::<Value>(&begin.stdout).unwrap()["result"]["data"]
        ["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();

    let combined = concat!(
        "before-public ",
        "-----BEGIN CERTIFICATE-----\n",
        "PUBLIC_CERT_MARKER_BEFORE\n",
        "-----END CERTIFICATE-----\n",
        "-----BEGIN PRIVATE KEY-----\n",
        "SYNTHETIC_SECRET_LINE_ALPHA\n",
        "SYNTHETIC_SECRET_LINE_BETA\n",
        "-----END PRIVATE KEY-----\n",
        "-----BEGIN CERTIFICATE-----\n",
        "PUBLIC_CERT_MARKER_AFTER\n",
        "-----END CERTIFICATE-----",
        " after-public"
    );
    let unterminated = concat!(
        "-----BEGIN CERTIFICATE-----\n",
        "PUBLIC_CERT_BEFORE_UNTERM\n",
        "-----END CERTIFICATE-----\n",
        "-----BEGIN EC PRIVATE KEY-----\n",
        "SYNTHETIC_UNTERMINATED_SECRET\n",
        "TRAILING_KEY_MATERIAL"
    );

    let r1 = run_bin(
        dir,
        &cfg,
        &[
            "feedback",
            "note",
            "--kind",
            "rough",
            "--summary",
            combined,
            "--detail",
            unterminated,
        ],
        &[],
    );
    assert!(
        r1.status.success(),
        "note failed: {}",
        String::from_utf8_lossy(&r1.stderr)
    );

    let notes_raw = fs::read_to_string(
        dir.join(".exact3/feedback/sessions")
            .join(&sid)
            .join("notes.jsonl"),
    )
    .unwrap();
    let stage = run_bin(dir, &cfg, &["feedback", "stage", "--json"], &[]);
    assert!(stage.status.success());
    let staged_path = serde_json::from_slice::<Value>(&stage.stdout).unwrap()["result"]["data"]
        ["path"]
        .as_str()
        .unwrap()
        .to_owned();
    let staged_raw = fs::read_to_string(&staged_path).unwrap();

    for (label, text) in [("notes.jsonl", &notes_raw), ("staged", &staged_raw)] {
        for forbidden in [
            "SYNTHETIC_SECRET_LINE_ALPHA",
            "SYNTHETIC_SECRET_LINE_BETA",
            "SYNTHETIC_UNTERMINATED_SECRET",
            "TRAILING_KEY_MATERIAL",
        ] {
            assert!(!text.contains(forbidden), "{label} leaked `{forbidden}`");
        }
        for kept in [
            "before-public",
            "PUBLIC_CERT_MARKER_BEFORE",
            "PUBLIC_CERT_MARKER_AFTER",
            "after-public",
            "PUBLIC_CERT_BEFORE_UNTERM",
            "[redacted]",
        ] {
            assert!(text.contains(kept), "{label} dropped `{kept}`");
        }
    }
}

#[test]
fn concurrent_feedback_sends_preserve_all_receipts_and_valid_sent_json() {
    for (first_id, second_id) in [("left", "right"), ("left", "east")] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let cfg = tmp.path().join("cfg");
        let sent_path = dir.join(".exact3/feedback/sent.json");
        fs::create_dir_all(sent_path.parent().unwrap()).unwrap();

        let seed_count = 1_000usize;
        let seeded: Vec<Value> = (0..seed_count)
            .map(|i| {
                json!({
                    "id": format!("seed-{i:04}"),
                    "deleteToken": "tok-seed",
                    "sessionId": format!("s-{i:04}"),
                    "sentAt": "2026-01-01T00:00:00Z",
                    "endpoint": "http://127.0.0.1:1"
                })
            })
            .collect();
        fs::write(&sent_path, serde_json::to_vec(&seeded).unwrap()).unwrap();

        write_staged_fixture(dir, first_id);
        write_staged_fixture(dir, second_id);

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let endpoint = format!("http://{addr}");

        let server = thread::spawn(move || {
            let mut conns = Vec::new();
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let body = read_http_request(&mut stream);
                let parsed: Value = serde_json::from_str(&body).unwrap();
                let sid = parsed["sessionId"].as_str().unwrap().to_owned();
                conns.push((stream, sid));
            }
            // Acknowledge both requests together so both CLI processes write sent.json concurrently.
            for (mut stream, sid) in conns {
                let resp = format!(r#"{{"id":"{sid}","deleteToken":"del-{sid}"}}"#);
                write_http_response(&mut stream, "201 Created", &resp);
            }
        });

        let start = Arc::new(Barrier::new(2));
        let mut handles = Vec::new();
        for sid in [first_id, second_id] {
            let dir = dir.to_path_buf();
            let cfg = cfg.clone();
            let endpoint = endpoint.clone();
            let start = Arc::clone(&start);
            handles.push(thread::spawn(move || {
                start.wait();
                run_bin(
                    &dir,
                    &cfg,
                    &[
                        "feedback",
                        "send",
                        "--staged",
                        sid,
                        "--endpoint",
                        &endpoint,
                        "--json",
                    ],
                    &[
                        ("EXACT3_FEEDBACK_AUTO_SEND", "1"),
                        ("EXACT3_FEEDBACK_TOKEN", "test-ingest-token"),
                    ],
                )
            }));
        }

        for h in handles {
            let out = h.join().unwrap();
            assert!(
                out.status.success(),
                "concurrent send failed: stdout={} stderr={}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr),
            );
            let env_json: Value = serde_json::from_slice(&out.stdout).unwrap();
            assert_eq!(env_json["result"]["data"]["sent"], true);
        }
        server.join().unwrap();

        let receipts: Vec<Value> =
            serde_json::from_str(&fs::read_to_string(&sent_path).unwrap()).unwrap();
        assert_eq!(receipts.len(), seed_count + 2);
        let ids: BTreeSet<&str> = receipts.iter().filter_map(|r| r["id"].as_str()).collect();
        assert!(ids.contains(first_id), "missing `{first_id}` receipt");
        assert!(ids.contains(second_id), "missing `{second_id}` receipt");
    }
}

#[test]
fn outbox_write_failure_returns_error_and_preserves_staged_diary() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let cfg = tmp.path().join("cfg");

    let staged_path = write_staged_fixture(dir, "review");
    let original_staged = fs::read(&staged_path).unwrap();
    let outbox_blocker = dir.join(".exact3/feedback/outbox");
    fs::write(&outbox_blocker, "not-a-directory").unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let _ = read_http_request(&mut stream);
        write_http_response(
            &mut stream,
            "503 Service Unavailable",
            r#"{"error":"busy"}"#,
        );
    });

    let out = run_bin(
        dir,
        &cfg,
        &[
            "feedback",
            "send",
            "--staged",
            "review",
            "--endpoint",
            &endpoint,
            "--json",
        ],
        &[
            ("EXACT3_FEEDBACK_AUTO_SEND", "1"),
            ("EXACT3_FEEDBACK_TOKEN", "test-ingest-token"),
        ],
    );
    server.join().unwrap();

    assert!(
        !out.status.success(),
        "expected non-zero exit when outbox cannot be created, got stdout={}",
        String::from_utf8_lossy(&out.stdout)
    );
    let env_json: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_ne!(env_json["verdict"], "pass");
    assert_ne!(env_json["result"]["data"]["queued"], true);
    assert_eq!(fs::read(&staged_path).unwrap(), original_staged);
}

#[test]
fn parallel_cli_commands_retain_all_telemetry_events_with_unique_ids() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let cfg = tmp.path().join("cfg");
    fs::write(
        dir.join("app.contract"),
        "component Home\n  view\n    text \"ok\"\n",
    )
    .unwrap();

    let begin = run_bin(dir, &cfg, &["feedback", "begin", "--json"], &[]);
    assert!(begin.status.success());
    let sid = serde_json::from_slice::<Value>(&begin.stdout).unwrap()["result"]["data"]
        ["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();

    // One serial command followed by concurrent independent CLI processes.
    let first = run_bin(dir, &cfg, &["check", "app.contract"], &[]);
    assert!(first.status.success());

    let workers = 16usize;
    let barrier = Arc::new(Barrier::new(workers));
    let mut handles = Vec::new();
    for _ in 0..workers {
        let dir = dir.to_path_buf();
        let cfg = cfg.clone();
        let barrier = Arc::clone(&barrier);
        handles.push(thread::spawn(move || {
            barrier.wait();
            run_bin(&dir, &cfg, &["check", "app.contract"], &[])
        }));
    }
    for h in handles {
        let out = h.join().unwrap();
        assert!(
            out.status.success(),
            "parallel check failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    let telemetry_path = dir
        .join(".exact3/feedback/sessions")
        .join(&sid)
        .join("telemetry.jsonl");
    let raw = fs::read_to_string(&telemetry_path).unwrap();
    let lines: Vec<&str> = raw.lines().filter(|l| !l.trim().is_empty()).collect();
    assert_eq!(lines.len(), workers + 1);
    let mut ids = BTreeSet::new();
    for line in &lines {
        let parsed: Value = serde_json::from_str(line).expect("valid JSONL line");
        let id = parsed["id"].as_str().unwrap().to_owned();
        assert!(ids.insert(id.clone()), "duplicate telemetry id `{id}`");
    }
    assert_eq!(ids.len(), workers + 1);
}

#[test]
fn receipt_ids_remain_unique_across_retention_limit_for_independent_streaks() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let cfg = tmp.path().join("cfg");

    let begin = run_bin(dir, &cfg, &["feedback", "begin", "--json"], &[]);
    assert!(begin.status.success());
    let sid = serde_json::from_slice::<Value>(&begin.stdout).unwrap()["result"]["data"]
        ["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();

    // Seed 500 passing telemetry records at the retention cap.
    let session_dir = dir.join(".exact3/feedback/sessions").join(&sid);
    let mut seeded = String::new();
    for i in 1..=500u64 {
        seeded.push_str(
            &json!({
                "id": format!("r-{i:03}"),
                "ts": "2026-01-01T00:00:00Z",
                "epoch": 1_700_000_000u64 + i,
                "source": "cli",
                "component": "exact3",
                "verb": "check",
                "exit": 0,
                "ms": 1,
                "errorCodes": []
            })
            .to_string(),
        );
        seeded.push('\n');
    }
    fs::write(session_dir.join("telemetry.jsonl"), seeded).unwrap();

    // Trigger two independent failing commands past the 500-record retention limit.
    let fail_check = run_bin(dir, &cfg, &["check", "missing.contract"], &[]);
    assert!(!fail_check.status.success());
    let fail_fmt = run_bin(dir, &cfg, &["fmt", "missing.contract"], &[]);
    assert!(!fail_fmt.status.success());

    let audit1 = run_bin(dir, &cfg, &["feedback", "audit", "--json"], &[]);
    let audit1_json: Value = serde_json::from_slice(&audit1.stdout).unwrap();
    let receipts = audit1_json["result"]["data"]["receipts"]
        .as_array()
        .unwrap();
    let failure_ids: Vec<String> = receipts
        .iter()
        .filter(|r| r["kind"] == "unrecovered_failure")
        .map(|r| r["id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(failure_ids.len(), 2, "receipts: {receipts:?}");
    assert_ne!(
        failure_ids[0], failure_ids[1],
        "failure streaks collided on receipt id `{}`",
        failure_ids[0]
    );
    assert!(failure_ids.contains(&"r-501".to_owned()));
    assert!(failure_ids.contains(&"r-502".to_owned()));

    // Acknowledging only the first receipt must leave the second open.
    let ack = run_bin(
        dir,
        &cfg,
        &[
            "feedback",
            "ack",
            "--receipt",
            &failure_ids[0],
            "--reason",
            "expected missing fixture",
        ],
        &[],
    );
    assert!(ack.status.success());

    let audit2 = run_bin(dir, &cfg, &["feedback", "audit", "--json"], &[]);
    assert!(!audit2.status.success());
    let audit2_json: Value = serde_json::from_slice(&audit2.stdout).unwrap();
    assert_eq!(audit2_json["result"]["data"]["summary"]["ackedReceipts"], 1);
    assert_eq!(
        audit2_json["result"]["data"]["summary"]["unexplainedReceipts"],
        1
    );
    let second = audit2_json["result"]["data"]["receipts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == failure_ids[1])
        .unwrap();
    assert_eq!(second["acked"], false);
    assert_eq!(second["explained"], false);
}

#[test]
fn git_status_parser_counts_one_char_unstaged_same_suffix_staged_and_renamed_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let cfg = tmp.path().join("cfg");

    init_git_repo(dir);
    fs::write(dir.join("a"), "v1\n").unwrap();
    fs::write(dir.join("xa"), "v1\n").unwrap();
    fs::write(dir.join("ya"), "v1\n").unwrap();
    fs::write(dir.join("staged.txt"), "v1\n").unwrap();
    fs::write(dir.join("old name.txt"), "v1\n").unwrap();
    commit_all(dir, "seed");

    assert!(run_bin(dir, &cfg, &["feedback", "begin"], &[])
        .status
        .success());

    let diff_count = |dir: &Path| -> Option<usize> {
        let out = run_bin(dir, &cfg, &["feedback", "audit", "--json"], &[]);
        let json: Value = serde_json::from_slice(&out.stdout).unwrap();
        let desc = json["result"]["data"]["receipts"]
            .as_array()?
            .iter()
            .find(|r| r["id"] == "diff-check")?["description"]
            .as_str()?;
        let rest = desc.strip_prefix("local diff (")?;
        let count_str = rest.split_once(" file(s) changed")?.0;
        count_str.parse().ok()
    };

    assert_eq!(diff_count(dir), None);

    // 1. One-character unstaged edit (` M a`).
    fs::write(dir.join("a"), "v2\n").unwrap();
    assert_eq!(diff_count(dir), Some(1));

    // 2. Two distinct unstaged files sharing the same suffix (` M xa`, ` M ya`).
    fs::write(dir.join("xa"), "v2\n").unwrap();
    fs::write(dir.join("ya"), "v2\n").unwrap();
    assert_eq!(diff_count(dir), Some(3));

    // 3. Index-only staged change (`M  staged.txt`).
    fs::write(dir.join("staged.txt"), "v2\n").unwrap();
    assert!(Command::new("git")
        .args(["add", "staged.txt"])
        .current_dir(dir)
        .status()
        .unwrap()
        .success());
    assert_eq!(diff_count(dir), Some(4));

    // 4. Staged rename with spaces (`R  new name.txt\0old name.txt\0`) must count as 1 file, not 2.
    assert!(Command::new("git")
        .args(["mv", "old name.txt", "new name.txt"])
        .current_dir(dir)
        .status()
        .unwrap()
        .success());
    assert_eq!(diff_count(dir), Some(5));
}

#[test]
fn feedback_send_refuses_path_traversal_and_endpoint_flag_injection() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let cfg = tmp.path().join("cfg");
    fs::write(dir.join("outside.json"), "{}").unwrap();

    // 1. Path traversal in --staged must be refused before reading outside staged/.
    for bad_staged in ["../../../../outside", "/tmp/outside", "a/b"] {
        let out = run_bin(
            dir,
            &cfg,
            &["feedback", "send", "--staged", bad_staged, "--json"],
            &[],
        );
        assert!(
            !out.status.success(),
            "expected refusal for --staged {bad_staged}"
        );
    }

    // 2. Crafted sessionId inside a staged JSON file must not write outside .exact3/feedback/.
    let staged_dir = dir.join(".exact3/feedback/staged");
    fs::create_dir_all(&staged_dir).unwrap();
    let escaped = tmp.path().join("escaped_write.json");
    let bad_env = json!({
        "payload": {
            "sessionId": "../../../../escaped_write",
            "tier": 1
        },
        "secretMatches": 0,
        "highEntropyHits": 0,
        "payloadSha256": "00"
    });
    fs::write(
        staged_dir.join("craft.json"),
        serde_json::to_vec(&bad_env).unwrap(),
    )
    .unwrap();
    let out = run_bin(
        dir,
        &cfg,
        &["feedback", "send", "--staged", "craft", "--json"],
        &[],
    );
    assert!(!out.status.success());
    assert!(
        !escaped.exists(),
        "crafted sessionId must never create files outside .exact3/feedback/"
    );

    // 3. Flag injection and cleartext non-loopback HTTP in --endpoint must be refused before curl runs.
    write_staged_fixture(dir, "valid");
    for bad_ep in [
        "-K/nonexistent_curl_cfg",
        "http://collector.example/api",
        "https://user:pass@collector.example",
        "https://collector.example\r\nX-Inj: 1",
    ] {
        let out = run_bin(
            dir,
            &cfg,
            &[
                "feedback",
                "send",
                "--staged",
                "valid",
                "--endpoint",
                bad_ep,
                "--json",
            ],
            &[
                ("EXACT3_FEEDBACK_AUTO_SEND", "1"),
                ("EXACT3_FEEDBACK_TOKEN", "tok"),
            ],
        );
        assert!(
            !out.status.success(),
            "expected refusal for --endpoint {bad_ep}"
        );
        let combined = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            !combined.contains("curl: option"),
            "curl must not interpret endpoint `{bad_ep}` as a flag: {combined}"
        );
    }
}

#[test]
fn note_carries_the_selected_command_revision_and_redacted_repro() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    run_args(dir, &["feedback", "begin"]);
    run_args(dir, &["check", "ios"]);
    let audit = run_args(dir, &["feedback", "audit"]);
    let receipt = &audit.result["data"]["commands"][0];
    let id = receipt["id"]
        .as_str()
        .expect("audit lists the recorded command");
    let args = [
        "feedback",
        "note",
        "--kind",
        "rough",
        "--summary",
        "Accent on launch",
        "--receipt",
        id,
        "--repro-input",
        "color=green\nAuthorization: Bearer synthetic_example_9876543210",
        "--repro-url",
        "https://user:pass@example.org/fixture?temporary=query#fragment",
    ];
    assert_eq!(run_args(dir, &args).exit_code, 0);
    let oversized = "x".repeat(4097);
    let mut too_long = args;
    too_long[9] = &oversized;
    assert_ne!(run_args(dir, &too_long).exit_code, 0);
    assert_ne!(
        run_args(
            dir,
            &[
                "feedback",
                "note",
                "--kind",
                "rough",
                "--summary",
                "Missing command",
                "--receipt",
                "absent"
            ]
        )
        .exit_code,
        0
    );
    assert_eq!(
        run_args(
            dir,
            &[
                "feedback",
                "note",
                "--kind",
                "win",
                "--summary",
                "Independent entry"
            ]
        )
        .exit_code,
        0
    );
    let mut linked = args.to_vec();
    linked.extend(["--for", "audit-fixture"]);
    assert_eq!(run_args(dir, &linked).exit_code, 0);
    let preview = run_args(dir, &["feedback", "preview"]);
    let data = &preview.result["data"];
    let revision = option_env!("EXACT_SOURCE_REVISION");
    assert_eq!(data["commit"].as_str(), revision);
    assert_eq!(data["components"][0]["commit"].as_str(), revision);
    assert_eq!(data["items"].as_array().unwrap().len(), 3);
    let note = &data["items"][0];
    assert_eq!(note["receiptRef"], id);
    let detail = &note["detail"];
    assert_eq!(detail["command"]["verb"], "check");
    assert_eq!(detail["command"]["id"], id);
    assert_eq!(detail["command"]["exactRevision"].as_str(), revision);
    let sample = detail["reproInput"].as_str().unwrap();
    assert!(sample.starts_with("color=green\n"));
    assert!(sample.contains("[redacted]"));
    assert!(!sample.contains("synthetic_example"));
    assert_eq!(detail["exactRevision"].as_str(), revision);
    assert_eq!(detail["reproUrl"], "https://example.org/fixture");
    assert!(data["items"][1]["detail"].is_null());
    assert_eq!(data["items"][2]["receiptRef"], "audit-fixture");
    assert_eq!(data["items"][2]["detail"]["command"]["id"], id);
    assert!(data["commands"].is_null());
}
