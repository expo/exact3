//! Test tools come from the dispatcher or Cargo's artifact records.
#![allow(dead_code)]
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Command,
};

pub fn emitted(command: &mut Command) -> Result<BTreeMap<String, PathBuf>, String> {
    let fix = format!("{command:?}");
    if !command
        .get_args()
        .any(|a| a.to_string_lossy().starts_with("--message-format"))
    {
        command.arg("--message-format=json");
    }
    let output = command
        .output()
        .map_err(|e| format!("tool build {fix}: {e}; run {fix}"))?;
    if !output.status.success() {
        return Err(format!(
            "tool build {fix}: {}; run {fix}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    Ok(String::from_utf8(output.stdout)
        .map_err(|e| e.to_string())?
        .lines()
        .filter_map(|line| {
            let row: serde_json::Value = serde_json::from_str(line).ok()?;
            if row["reason"] != "compiler-artifact" || row["profile"]["test"] == true {
                return None;
            }
            Some((
                row["target"]["name"].as_str()?.into(),
                PathBuf::from(row["executable"].as_str()?),
            ))
        })
        .collect())
}

pub fn artifacts(command: &mut Command) -> BTreeMap<String, PathBuf> {
    emitted(command).unwrap_or_else(|e| panic!("{e}"))
}

pub fn try_tool(root: &Path, name: &str, args: &[&str]) -> Result<PathBuf, String> {
    let fix = format!("cargo build {}", args.join(" "));
    let provided = match std::env::var("EXACT_TEST_TOOLS") {
        Ok(text) => Some(
            serde_json::from_str::<BTreeMap<String, PathBuf>>(&text)
                .map_err(|e| format!("EXACT_TEST_TOOLS must contain Cargo artifact paths: {e}"))?,
        ),
        Err(std::env::VarError::NotPresent) => None,
        Err(error) => {
            return Err(format!(
                "EXACT_TEST_TOOLS must contain Cargo artifact paths: {error}"
            ));
        }
    };
    let path = if let Some(paths) = provided {
        paths
            .get(&format!("CARGO_BIN_EXE_{name}"))
            .ok_or_else(|| {
                format!("tool {name} is not declared; add `{fix}` to this row's build preparation")
            })?
            .clone()
    } else {
        emitted(
            Command::new("cargo")
                .current_dir(root)
                .arg("build")
                .args(args),
        )?
        .remove(name)
        .ok_or_else(|| format!("tool {name} was not emitted; run `{fix}`"))?
    };
    if !path.is_file() {
        return Err(format!(
            "tool {name} is missing at {}; run `{fix}`",
            path.display()
        ));
    }
    Ok(path)
}

pub fn tool(root: &Path, name: &str, args: &[&str]) -> PathBuf {
    try_tool(root, name, args).unwrap_or_else(|e| panic!("{e}"))
}

pub fn peer(name: &str, args: &[&str]) -> PathBuf {
    let path = std::env::current_exe()
        .expect("locate the running Cargo product")
        .with_file_name(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    assert!(path.is_file(), "tool {name} is missing beside the running Cargo product; run `cargo build {}` and run the product from that build", args.join(" "));
    path
}
