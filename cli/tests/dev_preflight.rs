//! End-to-end CLI delegation tests for `exact dev-preflight [workspace_root]` (`LLP 1238.001`).

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}

fn ensure_agent_mcp_binary() -> PathBuf {
    let status = Command::new("cargo")
        .current_dir(workspace_root())
        .args(["build", "--offline", "-p", "exact-agent-mcp"])
        .status()
        .expect("build exact-agent-mcp");
    assert!(status.success(), "cargo build -p exact-agent-mcp failed");
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_exact"))
        .parent()
        .unwrap()
        .join(format!("exact-agent-mcp{}", std::env::consts::EXE_SUFFIX));
    assert!(
        exe.is_file(),
        "expected built exact-agent-mcp at {}",
        exe.display()
    );
    exe
}

#[test]
fn exact_dev_preflight_delegates_stdio_mcp_and_defaults_to_cwd() {
    let agent_mcp = ensure_agent_mcp_binary();
    let tmp = tempfile::tempdir().expect("tempdir");
    std::fs::write(
        tmp.path().join("app.contract"),
        "app Hello\n  text \"hi\"\n",
    )
    .expect("write app.contract");

    let mut child = Command::new(env!("CARGO_BIN_EXE_exact"))
        .current_dir(tmp.path())
        .env("EXACT_AGENT_MCP", &agent_mcp)
        .arg("dev-preflight")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn exact dev-preflight");

    let requests = concat!(
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2025-03-26\",\"capabilities\":{},\"clientInfo\":{\"name\":\"cli-test\",\"version\":\"1\"}}}\n",
        "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\",\"params\":{}}\n",
        "{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":{\"name\":\"list_contract_files\",\"arguments\":{}}}\n"
    );
    child
        .stdin
        .take()
        .unwrap()
        .write_all(requests.as_bytes())
        .expect("write stdin");

    let output = child.wait_with_output().expect("wait exact dev-preflight");
    assert!(
        output.status.success(),
        "exact dev-preflight failed: stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let lines: Vec<serde_json::Value> = stdout
        .lines()
        .map(|l| serde_json::from_str(l).expect("valid JSON-RPC line"))
        .collect();
    assert_eq!(
        lines.len(),
        3,
        "expected 3 JSON-RPC responses, got:\n{stdout}"
    );
    assert_eq!(lines[0]["id"], 1);
    assert_eq!(lines[0]["result"]["protocolVersion"], "2025-03-26");
    assert_eq!(lines[1]["id"], 2);
    let tools = lines[1]["result"]["tools"].as_array().expect("tools array");
    assert!(tools.iter().any(|t| t["name"] == "check_source"));
    assert_eq!(lines[2]["id"], 3);
    assert_eq!(lines[2]["result"]["isError"], false);
    assert!(lines[2]["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or("")
        .contains("app.contract"));
}

#[test]
fn exact_dev_preflight_refuses_unexpected_flags() {
    let output = Command::new(env!("CARGO_BIN_EXE_exact"))
        .args(["dev-preflight", "--bad-flag"])
        .output()
        .expect("run exact dev-preflight --bad-flag");
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("exact dev-preflight"));
}
