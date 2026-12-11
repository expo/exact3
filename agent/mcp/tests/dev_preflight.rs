//! Integration and adversarial security tests for `DevPreflightSession` and `WorkspacePolicy`
//! (`LLP 1238.001` D1–D3).

#![forbid(unsafe_code)]

use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use contract::{check_path_source_with_policy, WorkspacePolicy};
use exact_agent_mcp::dev_preflight::{MAX_SOURCE_BYTES, MIN_RESPONSE_BYTES};
use exact_agent_mcp::{DevPreflightSession, SessionBudget, MAX_FRAME_BYTES};
use serde_json::{json, Value};

static TEST_NONCE: AtomicU64 = AtomicU64::new(1);

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let n = TEST_NONCE.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "exact-dev-preflight-{label}-{}-{n}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir.canonicalize().unwrap())
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn call_tool(session: &mut DevPreflightSession, id: u64, name: &str, arguments: Value) -> Value {
    let req = json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "tools/call",
        "params": { "name": name, "arguments": arguments }
    })
    .to_string();
    let reply = session.handle_line(&req).expect("expected JSON-RPC reply");
    serde_json::from_str(&reply).expect("valid JSON-RPC reply")
}

fn init_session(root: &Path) -> DevPreflightSession {
    let mut session = DevPreflightSession::new(root).unwrap();
    let init = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {}
    })
    .to_string();
    let reply: Value = serde_json::from_str(&session.handle_line(&init).unwrap()).unwrap();
    assert_eq!(reply["result"]["protocolVersion"], "2025-03-26");
    session
}

#[test]
fn dev_preflight_check_and_check_source_canonical_schema() {
    let tmp = TempDir::new("schema");
    let valid_src = "component App\n  view\n    text \"Hello\"\n";
    fs::write(tmp.path().join("app.contract"), valid_src).unwrap();

    let mut session = init_session(tmp.path());

    // tools/list advertises exactly the 3 read-only preflight tools (separate from McpSession).
    let list_req = json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }).to_string();
    let list_reply: Value = serde_json::from_str(&session.handle_line(&list_req).unwrap()).unwrap();
    let tool_names: Vec<&str> = list_reply["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        tool_names,
        vec!["check", "check_source", "list_contract_files"]
    );

    // `check` on default app.contract succeeds with canonical keys.
    let ok_reply = call_tool(&mut session, 3, "check", json!({}));
    assert_eq!(ok_reply["result"]["isError"], false);
    let payload = &ok_reply["result"]["structuredContent"];
    assert_eq!(payload["ok"], true);
    assert_eq!(payload["file"], "app.contract");
    assert_eq!(payload["errors"], 0);
    assert_eq!(payload["warnings"], 0);
    assert_eq!(payload["total_diagnostics"], 0);
    assert_eq!(payload["truncated"], false);
    assert!(payload["diagnostics"].as_array().unwrap().is_empty());
    assert!(payload["holes"].as_array().unwrap().is_empty());

    // `check_source` on an unsaved buffer referencing two unimported sibling components emits a
    // real `contract-use-missing` diagnostic with `related` locations AND a `"machine-applicable"`
    // `DiagnosticFix` carrying a preserved `"sha256:..."` revision and workspace-relative paths.
    fs::write(
        tmp.path().join("helper.contract"),
        "component HelperOne\n  view\n    text \"One\"\n\ncomponent HelperTwo\n  view\n    text \"Two\"\n",
    )
    .unwrap();
    let unsaved_src = "component App\n  view\n    column\n      HelperOne()\n      HelperTwo()\n";
    let bad_reply = call_tool(
        &mut session,
        4,
        "check_source",
        json!({ "path": "app.contract", "source": unsaved_src }),
    );
    assert_eq!(bad_reply["result"]["isError"], false);
    let bad_payload = &bad_reply["result"]["structuredContent"];
    assert_eq!(bad_payload["ok"], false);
    assert_eq!(bad_payload["file"], "app.contract");
    let diags = bad_payload["diagnostics"].as_array().unwrap();
    assert!(!diags.is_empty());
    let first = &diags[0];
    assert!(first.get("related").unwrap().is_array());
    assert!(first.get("hole").is_some());
    assert_eq!(first["file"], "app.contract");
    // Prove a real `"machine-applicable"` fix was emitted with canonical nested schema and sha256 revision.
    let mut saw_machine_fix = false;
    for d in diags {
        for fix in d["fixes"].as_array().unwrap() {
            let app = fix["applicability"].as_str().unwrap();
            assert!(
                matches!(app, "machine-applicable" | "possibly-wrong" | "none"),
                "unexpected applicability: {app}"
            );
            if app == "machine-applicable" {
                saw_machine_fix = true;
            }
            assert_eq!(fix["action"]["kind"], "edit");
            for f in fix["action"]["files"].as_array().unwrap() {
                let fpath = f["file"].as_str().unwrap();
                assert!(
                    !fpath.starts_with('/'),
                    "fix file path must be workspace-relative, got: {fpath}"
                );
                let rev = f["revision"].as_str().unwrap();
                assert!(
                    rev.starts_with("sha256:") && rev.len() == 71,
                    "fix must preserve sha256 revision, got: {rev}"
                );
                assert!(!f["replacements"].as_array().unwrap().is_empty());
            }
        }
    }
    assert!(
        saw_machine_fix,
        "expected at least one machine-applicable fix in diagnostics: {bad_payload}"
    );

    // Strict unknown-key rejection.
    let unknown_key = call_tool(&mut session, 5, "check", json!({ "bogus": 1 }));
    assert_eq!(unknown_key["error"]["code"], -32602);
}

#[test]
fn workspace_policy_stops_ancestor_package_walk() {
    let outer = TempDir::new("ancestor");
    // Place a decoy package in the ancestor directory ABOVE workspace_root.
    let decoy_pkg = outer.path().join("node_modules/ancestor-secret");
    fs::create_dir_all(&decoy_pkg).unwrap();
    fs::write(
        decoy_pkg.join("package.json"),
        r#"{"name":"ancestor-secret","version":"1.0.0","exports":{".":"./index.contract"}}"#,
    )
    .unwrap();
    fs::write(
        decoy_pkg.join("index.contract"),
        "component Secret\n  view\n    text \"LEAKED_FROM_ANCESTOR\"\n",
    )
    .unwrap();
    fs::write(
        outer.path().join("package.json"),
        r#"{"name":"outer-monorepo","workspaces":["ws"],"dependencies":{"ancestor-secret":"1.0.0"}}"#,
    )
    .unwrap();

    // Workspace root sits strictly inside `outer/ws`.
    let ws = outer.path().join("ws");
    fs::create_dir_all(&ws).unwrap();
    let app_path = ws.join("app.contract");
    let src = "use Secret from \"ancestor-secret\"\ncomponent App\n  view\n    Secret()\n";
    fs::write(&app_path, src).unwrap();

    let policy = WorkspacePolicy::new(&ws, 16_384, 262_144).unwrap();
    let report = check_path_source_with_policy(&app_path, src, &policy);
    assert!(
        !report.ok,
        "WorkspacePolicy must stop ancestor package/workspace walk at workspace root"
    );
    assert!(
        report
            .diagnostics
            .iter()
            .any(|d| d.error.id.starts_with("contract-use-")),
        "expected package resolution refusal (not parse error), got: {:?}",
        report
            .diagnostics
            .iter()
            .map(|d| (&d.error.id, &d.error.message))
            .collect::<Vec<_>>()
    );
    let joined: String = report
        .diagnostics
        .iter()
        .map(|d| d.error.message.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !joined.contains("LEAKED_FROM_ANCESTOR"),
        "ancestor package must never be loaded"
    );
}

#[test]
fn workspace_policy_bounds_aggregate_read_bytes() {
    let tmp = TempDir::new("read-budget");
    let big_pad = "a".repeat(2_000);
    fs::write(
        tmp.path().join("a.contract"),
        format!("component A\n  view\n    text \"{big_pad}\"\n"),
    )
    .unwrap();
    fs::write(
        tmp.path().join("b.contract"),
        format!("component B\n  view\n    text \"{big_pad}\"\n"),
    )
    .unwrap();
    let entry_path = tmp.path().join("app.contract");
    let entry_src =
        "use A from \"./a.contract\"\nuse B from \"./b.contract\"\ncomponent App\n  view\n    column\n      A()\n      B()\n";
    fs::write(&entry_path, entry_src).unwrap();

    // Generous budget succeeds.
    let generous = WorkspacePolicy::new(tmp.path(), 16_384, 65_536).unwrap();
    let ok_report = check_path_source_with_policy(&entry_path, entry_src, &generous);
    assert!(
        ok_report.ok,
        "generous read budget should compile cleanly, got: {:?}",
        ok_report
            .diagnostics
            .iter()
            .map(|d| (&d.error.id, &d.error.message))
            .collect::<Vec<_>>()
    );

    // Tight aggregate budget (allows one 2 KB file, refuses the second) fails closed.
    let tight = WorkspacePolicy::new(tmp.path(), 4_096, 2_500).unwrap();
    let refused_report = check_path_source_with_policy(&entry_path, entry_src, &tight);
    assert!(
        !refused_report.ok,
        "tight aggregate read budget must fail closed before exceeding max_total_read_bytes"
    );
    assert!(
        refused_report
            .diagnostics
            .iter()
            .any(|d| d.error.id == "contract-use-unreadable"),
        "expected read-budget refusal id, got: {:?}",
        refused_report
            .diagnostics
            .iter()
            .map(|d| (&d.error.id, &d.error.message))
            .collect::<Vec<_>>()
    );
}

#[test]
fn dev_preflight_normalizes_all_paths_including_related_and_messages() {
    let tmp = TempDir::new("normalize");
    // Unreadable relative `use` triggers `unreadable_target`, putting the absolute target path
    // directly into `error.related[0].file` — proving `DevPreflightSession` normalizes `related[*].file`
    // and scrubs any host workspace root prefix from `message` and `related[*].note`.
    let main_src =
        "use Missing from \"./missing.contract\"\ncomponent App\n  view\n    Missing()\n";
    fs::write(tmp.path().join("app.contract"), main_src).unwrap();

    let mut session = init_session(tmp.path());
    let reply = call_tool(&mut session, 2, "check", json!({ "path": "app.contract" }));
    let payload = &reply["result"]["structuredContent"];
    assert_eq!(payload["ok"], false);

    // Serialize the entire structuredContent and prove the host workspace root path NEVER appears anywhere!
    let serialized = serde_json::to_string(payload).unwrap();
    let host_root = tmp.path().to_string_lossy();
    assert!(
        !serialized.contains(host_root.as_ref()),
        "host workspace root `{host_root}` leaked in payload: {serialized}"
    );
    let diags = payload["diagnostics"].as_array().unwrap();
    assert!(!diags.is_empty());
    let mut saw_missing_related = false;
    for d in diags {
        assert!(!d["file"].as_str().unwrap().starts_with('/'));
        for r in d["related"].as_array().unwrap() {
            let rf = r["file"].as_str().unwrap();
            assert!(
                !rf.starts_with('/'),
                "related.file leaked absolute path: {rf}"
            );
            if rf == "missing.contract" {
                saw_missing_related = true;
            }
        }
    }
    assert!(
        saw_missing_related,
        "expected normalized related[0].file == \"missing.contract\", got: {serialized}"
    );
}

#[cfg(unix)]
#[test]
fn dev_preflight_refuses_dotdot_and_symlink_escape() {
    use std::os::unix::fs::symlink;

    let outer = TempDir::new("escape");
    let secret = outer.path().join("secret.contract");
    fs::write(&secret, "component Secret\n  view\n    text \"NOPE\"\n").unwrap();

    let ws = outer.path().join("ws");
    fs::create_dir_all(&ws).unwrap();
    fs::write(
        ws.join("app.contract"),
        "component App\n  view\n    text \"OK\"\n",
    )
    .unwrap();
    symlink(&secret, ws.join("escape_link.contract")).unwrap();
    symlink(outer.path(), ws.join("escape_dir")).unwrap();

    let mut session = init_session(&ws);

    // 1. `..` traversal refused for both `check` and `check_source`.
    let dotdot = call_tool(
        &mut session,
        2,
        "check",
        json!({ "path": "../secret.contract" }),
    );
    assert_eq!(dotdot["result"]["isError"], true);
    assert_eq!(
        dotdot["result"]["structuredContent"]["error"],
        "workspace_read_refused"
    );

    let dotdot_src = call_tool(
        &mut session,
        3,
        "check_source",
        json!({ "path": "../secret.contract", "source": "component X\n  view\n    text \"x\"\n" }),
    );
    assert_eq!(dotdot_src["result"]["isError"], true);
    assert_eq!(
        dotdot_src["result"]["structuredContent"]["error"],
        "workspace_path_refused"
    );

    // 2. Direct symlink file escape refused.
    let link_check = call_tool(
        &mut session,
        4,
        "check",
        json!({ "path": "escape_link.contract" }),
    );
    assert_eq!(link_check["result"]["isError"], true);

    // 3. Symlinked directory escape refused.
    let link_dir = call_tool(
        &mut session,
        5,
        "check",
        json!({ "path": "escape_dir/secret.contract" }),
    );
    assert_eq!(link_dir["result"]["isError"], true);

    // 4. Absolute path outside workspace refused.
    let abs_out = call_tool(
        &mut session,
        6,
        "check",
        json!({ "path": secret.to_string_lossy() }),
    );
    assert_eq!(abs_out["result"]["isError"], true);

    // 5. `list_contract_files` skips symlinked escapes and returns only in-workspace `.contract` files.
    let listed = call_tool(&mut session, 7, "list_contract_files", json!({}));
    assert_eq!(listed["result"]["isError"], false);
    let files: Vec<&str> = listed["result"]["structuredContent"]["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(files, vec!["app.contract"]);

    // 6. Oversized source (> 16,384 decoded UTF-8 bytes) rejected cleanly inside valid frame.
    let huge_src = " ".repeat(MAX_SOURCE_BYTES + 1);
    let too_big = call_tool(
        &mut session,
        8,
        "check_source",
        json!({ "path": "app.contract", "source": huge_src }),
    );
    assert_eq!(too_big["result"]["isError"], true);
    assert_eq!(
        too_big["result"]["structuredContent"]["error"],
        "source_exceeds_max_bytes"
    );

    // 7. Oversized JSON-RPC wire frame (> 65,536 bytes) rejected at stdio ingress independently.
    let mut out = Vec::new();
    let giant_line = format!("{}\n", "x".repeat(MAX_FRAME_BYTES + 16));
    session
        .serve_stdio(Cursor::new(giant_line.as_bytes()), &mut out)
        .unwrap();
    let frame_reply: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(frame_reply["error"]["code"], -32600);
}

#[test]
fn dev_preflight_complete_payload_fits_max_bytes_and_session_budget_holds() {
    let tmp = TempDir::new("budget");
    // Source with multiple errors so full diagnostics exceed 256 bytes.
    let many_errs = "component App\n  view\n    UnknownOne\n    UnknownTwo\n    UnknownThree\n    UnknownFour\n";
    fs::write(tmp.path().join("app.contract"), many_errs).unwrap();

    let mut session = DevPreflightSession::with_budget(
        tmp.path(),
        SessionBudget {
            max_calls: 3,
            ..SessionBudget::default()
        },
    )
    .unwrap();
    let _ = session
        .handle_line(&json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize" }).to_string());

    let reply = call_tool(
        &mut session,
        2,
        "check",
        json!({ "path": "app.contract", "max_bytes": MIN_RESPONSE_BYTES }),
    );
    let payload = &reply["result"]["structuredContent"];
    let bytes = serde_json::to_string(payload).unwrap().len();
    assert!(
        bytes <= MIN_RESPONSE_BYTES,
        "complete serialized payload ({bytes} B) exceeded max_bytes ({MIN_RESPONSE_BYTES} B): {payload}"
    );
    assert_eq!(payload["truncated"], true);
    assert!(payload["total_diagnostics"].as_u64().unwrap() >= 1);

    // Extremely long relative filename where even the base envelope exceeds 256 bytes returns
    // structured bounded refusal `base_envelope_exceeds_max_bytes` fitting <= max_bytes.
    let long_name = format!("{}.contract", "a".repeat(220));
    let base_refused = call_tool(
        &mut session,
        3,
        "check_source",
        json!({ "path": long_name, "source": "component A\n  view\n    text \"x\"\n", "max_bytes": MIN_RESPONSE_BYTES }),
    );
    assert_eq!(base_refused["result"]["isError"], true);
    let refusal_payload = &base_refused["result"]["structuredContent"];
    assert_eq!(refusal_payload["error"], "base_envelope_exceeds_max_bytes");
    assert!(serde_json::to_string(refusal_payload).unwrap().len() <= MIN_RESPONSE_BYTES);

    // Third call succeeds; fourth call hits session_budget_exceeded (`P12`).
    let _ = call_tool(&mut session, 4, "list_contract_files", json!({}));
    let exhausted = call_tool(&mut session, 5, "list_contract_files", json!({}));
    assert_eq!(exhausted["result"]["isError"], true);
    assert_eq!(
        exhausted["result"]["structuredContent"]["error"],
        "session_budget_exceeded"
    );
}

#[test]
fn dev_preflight_requires_initialize_before_notifications_initialized_and_rejects_huge_u64() {
    let tmp = TempDir::new("init-order");
    let mut session = DevPreflightSession::new(tmp.path()).unwrap();

    // notifications/initialized before initialize must NOT initialize the session.
    assert!(session
        .handle_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized","params":{}}"#)
        .is_none());
    let pre: Value = serde_json::from_str(
        &session
            .handle_line(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}"#)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(pre["error"]["code"], -32002);

    // Now initialize properly and verify huge u64 values (which would truncate on 32-bit) are rejected.
    let _ = session
        .handle_line(r#"{"jsonrpc":"2.0","id":2,"method":"initialize","params":{}}"#)
        .unwrap();
    let bad_limit: Value = serde_json::from_str(
        &session
            .handle_line(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 3,
                    "method": "tools/call",
                    "params": {
                        "name": "list_contract_files",
                        "arguments": { "limit": (u32::MAX as u64) + 2 }
                    }
                })
                .to_string(),
            )
            .unwrap(),
    )
    .unwrap();
    assert_eq!(bad_limit["error"]["code"], -32602);
    let bad_max_bytes: Value = serde_json::from_str(
        &session
            .handle_line(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 4,
                    "method": "tools/call",
                    "params": {
                        "name": "check_source",
                        "arguments": {
                            "path": "app.contract",
                            "source": "component A\n  view\n    text \"x\"\n",
                            "max_bytes": (u32::MAX as u64) + 512
                        }
                    }
                })
                .to_string(),
            )
            .unwrap(),
    )
    .unwrap();
    assert_eq!(bad_max_bytes["error"]["code"], -32602);
}
