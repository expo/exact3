//! Cross-product Authoring Diaries v2 conformance & lifecycle tests for `exact feedback`.

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use exact_op::Verdict;

fn run_args(cwd: &std::path::Path, args: &[&str]) -> exact_op::Envelope {
    let owned: Vec<String> = args.iter().map(|s| (*s).to_owned()).collect();
    exact_cli::run(&owned, cwd)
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
