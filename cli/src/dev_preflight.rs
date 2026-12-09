//! `exact dev-preflight [workspace_root]` — delegates to sibling `exact-agent-mcp dev-preflight`
//! without linking MCP tooling into `exact-cli` (`P9`, `LLP 1216.002` D2, `LLP 1238.001`).

use std::env;
use std::path::PathBuf;
use std::process::{self, Command};

fn locate_agent_mcp() -> Option<PathBuf> {
    if let Ok(p) = env::var("EXACT_AGENT_MCP") {
        let pb = PathBuf::from(p);
        if pb.is_file() {
            return Some(pb);
        }
    }
    let mut dirs = Vec::new();
    if let Ok(exe) = env::current_exe() {
        if let Some(dir) = exe.parent() {
            dirs.push(dir.to_path_buf());
        }
    }
    dirs.push(PathBuf::from("target/release"));
    dirs.push(PathBuf::from("target/debug"));
    let bin_name = format!("exact-agent-mcp{}", env::consts::EXE_SUFFIX);
    for dir in dirs {
        let cand = dir.join(&bin_name);
        if cand.is_file() {
            return Some(cand);
        }
    }
    None
}

pub fn main() {
    let args: Vec<String> = env::args().skip(2).collect();
    let workspace = match args.as_slice() {
        [] => ".".to_owned(),
        [root] if !root.starts_with('-') => root.clone(),
        _ => {
            eprintln!("exact dev-preflight: expected `exact dev-preflight [workspace_root]`");
            process::exit(2);
        }
    };
    let bin = locate_agent_mcp().unwrap_or_else(|| PathBuf::from("exact-agent-mcp"));
    match Command::new(&bin)
        .args(["dev-preflight", &workspace])
        .status()
    {
        Ok(status) => process::exit(status.code().unwrap_or(1)),
        Err(e) => {
            eprintln!(
                "exact dev-preflight: could not launch `{}` ({e}); build it with `cargo build -p exact-agent-mcp` or set `EXACT_AGENT_MCP`",
                bin.display()
            );
            process::exit(2);
        }
    }
}
