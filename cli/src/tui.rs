//! `exact tui <build|dev> ...` — delegates to `exact-tui-build` (LLP 1211.001).

use std::env;
use std::path::PathBuf;
use std::process::{self, Command};

fn locate_tui_build() -> Option<PathBuf> {
    if let Ok(p) = env::var("EXACT_TUI_BUILD") {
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
    dirs.push(PathBuf::from("host/tui-stub/target/release"));
    for dir in dirs {
        let cand = dir.join("exact-tui-build");
        if cand.is_file() {
            return Some(cand);
        }
    }
    None
}

pub fn main() {
    let args: Vec<String> = env::args().skip(2).collect();
    let bin = locate_tui_build().unwrap_or_else(|| PathBuf::from("exact-tui-build"));
    match Command::new(&bin).args(&args).status() {
        Ok(status) => process::exit(status.code().unwrap_or(1)),
        Err(e) => {
            eprintln!(
                "exact tui: could not launch `{}` ({e}); build it with `./host/tui-stub/build-stubs.sh` or set `EXACT_TUI_BUILD`",
                bin.display()
            );
            process::exit(2);
        }
    }
}
