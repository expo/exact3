//! LLP 1210.007 D2/D3 release authority and zero-legacy-token checks.
#![forbid(unsafe_code)]

use std::fs;
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if path.file_name().is_some_and(|n| n == "target") {
                continue;
            }
            collect_rs_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

fn scan_production_lines(text: &str, forbidden: &[&str]) -> Vec<(usize, String)> {
    let mut hits = Vec::new();
    let mut pending_cfg_test = false;
    let mut skip_depth: Option<i32> = None;
    let mut brace_depth: i32 = 0;
    for (idx, line) in text.lines().enumerate() {
        let trimmed = line.trim();
        if skip_depth.is_none() && trimmed.starts_with("#[cfg(test)]") {
            pending_cfg_test = true;
        }
        let opens = line.bytes().filter(|&b| b == b'{').count() as i32;
        let closes = line.bytes().filter(|&b| b == b'}').count() as i32;
        if pending_cfg_test && opens > 0 {
            skip_depth = Some(brace_depth);
            pending_cfg_test = false;
        }
        let in_test = skip_depth.is_some();
        brace_depth += opens - closes;
        if let Some(target) = skip_depth {
            if brace_depth <= target {
                skip_depth = None;
            }
        }
        if pending_cfg_test && trimmed.ends_with(';') {
            pending_cfg_test = false;
            continue;
        }
        if in_test || trimmed.starts_with("//") {
            continue;
        }
        for tok in forbidden {
            if line.contains(tok) {
                hits.push((idx + 1, (*tok).to_string()));
            }
        }
    }
    hits
}

fn scan_forbidden(roots: &[&str], forbidden: &[&str]) -> Vec<String> {
    let base = repo_root();
    let mut hits = Vec::new();
    for rel in roots {
        let mut files = Vec::new();
        collect_rs_files(&base.join(rel), &mut files);
        for file in files {
            if file
                .file_name()
                .is_some_and(|n| n == "release_authority.rs")
            {
                continue;
            }
            let Ok(text) = fs::read_to_string(&file) else {
                continue;
            };
            for (line_no, tok) in scan_production_lines(&text, forbidden) {
                hits.push(format!(
                    "{}:{line_no}: forbidden token `{tok}`",
                    file.strip_prefix(&base).unwrap_or(&file).display(),
                ));
            }
        }
    }
    hits
}

#[test]
fn zero_exact_agent_env_reads_in_core_delivery_toolchain_and_data() {
    let hits = scan_forbidden(
        &[
            "engine/core",
            "engine/core-plan",
            "engine/core-eval",
            "engine/core-engine",
            "engine/core-origin",
            "engine/core-data",
            "delivery/client/src",
            "toolchain/src",
            "data/src",
        ],
        &["EXACT_AGENT"],
    );
    assert!(
        hits.is_empty(),
        "found forbidden EXACT_AGENT references:\n{}",
        hits.join("\n")
    );
}

#[test]
fn zero_legacy_head_or_curl_tokens_in_toolchain_sources() {
    let forbidden = [
        "EXACT_TOOLCHAIN_PUBLIC_KEY_HEX",
        "EXACT_TOOLCHAIN_DEV_PUBLIC_KEY_HEX",
        "ReleaseHead",
        "verify_head",
        "HEAD_FILE",
        "toolchainTrustMigrated",
        "CURL_CA_BUNDLE",
    ];
    let hits = scan_forbidden(&["toolchain/src", "toolchain/api/src"], &forbidden);
    assert!(
        hits.is_empty(),
        "found legacy toolchain trust/curl tokens:\n{}",
        hits.join("\n")
    );
}

#[test]
fn seeded_forbidden_token_scanner_refuses_exact_agent_leak() {
    let hits = scan_production_lines(
        "pub fn bad() { let _ = std::env::var(\"EXACT_AGENT\"); }\n",
        &["EXACT_AGENT"],
    );
    assert_eq!(hits.len(), 1, "seeded leak must be detected: {hits:?}");
}
