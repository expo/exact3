//! Standalone opt-in CLI binary for inspecting compiled Exact 3 agent capability manifests and
//! projections without linking MCP/manifest tooling into `exact-cli` or shipping apps (`P9`,
//! LLP 1216.002 D2).

#![forbid(unsafe_code)]

use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

use contract::agent_manifest::{
    agent_manifest, project_android_appfunctions, project_apple_intents, project_mcp_progressive,
    project_webmcp, public_web_manifest,
};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("dev-preflight") {
        return run_dev_preflight(&args[1..]);
    }
    match run(&args) {
        Ok(json) => {
            let mut stdout = std::io::stdout().lock();
            if let Err(err) = writeln!(stdout, "{json}") {
                eprintln!("exact-agent-mcp: failed to write output: {err}");
                return ExitCode::from(1);
            }
            ExitCode::SUCCESS
        }
        Err(msg) => {
            eprintln!("exact-agent-mcp: {msg}");
            ExitCode::from(2)
        }
    }
}

fn run_dev_preflight(args: &[String]) -> ExitCode {
    let [workspace_root] = args else {
        eprintln!("exact-agent-mcp: expected `dev-preflight <workspace_root>`");
        return ExitCode::from(2);
    };
    if workspace_root.starts_with('-') {
        eprintln!("exact-agent-mcp: expected <workspace_root> path after `dev-preflight`");
        return ExitCode::from(2);
    }
    let mut session = match exact_agent_mcp::DevPreflightSession::new(workspace_root) {
        Ok(s) => s,
        Err(err) => {
            eprintln!("exact-agent-mcp: cannot open workspace `{workspace_root}`: {err}");
            return ExitCode::from(2);
        }
    };
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    if let Err(err) = session.serve_stdio(stdin.lock(), stdout.lock()) {
        eprintln!("exact-agent-mcp: stdio error: {err}");
        return ExitCode::from(1);
    }
    ExitCode::SUCCESS
}

fn run(args: &[String]) -> Result<String, String> {
    if args.first().map(String::as_str) != Some("manifest") {
        return Err(
            "expected `manifest <APP_DIR> [--projection manifest|public|mcp|webmcp|apple|android]` or `dev-preflight <workspace_root>`"
                .into(),
        );
    }
    let Some(app_dir) = args.get(1).filter(|s| !s.starts_with('-')) else {
        return Err("expected <APP_DIR> after `manifest`".into());
    };
    let mut projection: Option<String> = None;
    let mut i = 2;
    while i < args.len() {
        match args[i].as_str() {
            "--projection" => {
                i += 1;
                let Some(val) = args.get(i).filter(|s| !s.starts_with('-')) else {
                    return Err("--projection requires a value".into());
                };
                if projection.replace(val.clone()).is_some() {
                    return Err("--projection is repeated".into());
                }
            }
            other => return Err(format!("unexpected argument `{other}`")),
        }
        i += 1;
    }

    let path = PathBuf::from(app_dir);
    let contract_path = if path.is_dir() {
        path.join("app.contract")
    } else {
        path.clone()
    };
    if !contract_path.is_file() {
        return Err(format!(
            "contract source `{}` does not exist",
            contract_path.display()
        ));
    }
    let compiled = contract::compile_path(&contract_path)
        .map_err(|err| format!("failed to compile `{}`: {err}", contract_path.display()))?;
    let manifest = agent_manifest(&compiled)
        .map_err(|err| format!("failed to derive agent manifest: {err}"))?;

    let value = match projection.as_deref().unwrap_or("manifest") {
        "manifest" => manifest.to_json(),
        "public" => public_web_manifest(&manifest).to_json(),
        "mcp" => project_mcp_progressive(&manifest),
        "webmcp" => serde_json::Value::Array(project_webmcp(&manifest)),
        "apple" => serde_json::Value::Array(project_apple_intents(&manifest)),
        "android" => serde_json::Value::Array(project_android_appfunctions(&manifest)),
        other => {
            return Err(format!(
                "unknown projection `{other}` (expected manifest|public|mcp|webmcp|apple|android)"
            ));
        }
    };

    serde_json::to_string_pretty(&value)
        .map_err(|err| format!("failed to serialize JSON output: {err}"))
}
