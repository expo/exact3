use super::*;
use std::process::Command;

pub(super) fn bridge_include(root: &Path) -> String {
    format!(
        "#include \"{}\"\n",
        root.join("sdui/include/exact_sdui.h").display()
    )
}

pub(super) fn swift_source(root: &Path) -> PathBuf {
    root.join("sdui/apple/SduiBridge.swift")
}

pub(super) fn tree_view_swift_source(root: &Path) -> PathBuf {
    root.join("sdui/apple/ExactSduiTreeView.swift")
}

/// Builds `libexact_sdui_host.a` for the requested Apple target triple into an
/// isolated target directory under `out_dir` (never touching shared `target/`).
pub(super) fn build_archive(root: &Path, target: &str, out_dir: &Path) -> Result<PathBuf> {
    let manifest = root.join("Cargo.toml");
    let output = Command::new("cargo")
        .args([
            "rustc",
            "--locked",
            "--manifest-path",
            &manifest.display().to_string(),
            "-p",
            "exact-sdui-host",
            "--release",
            "--lib",
            "--crate-type",
            "staticlib",
            "--target",
            target,
            "--message-format=json",
        ])
        .env("CARGO_TARGET_DIR", out_dir.join("sdui-target"))
        .stderr(std::process::Stdio::inherit())
        .output()
        .map_err(|e| format!("failed to spawn cargo for exact-sdui-host: {e}"))?;
    if !output.status.success() {
        return Err(format!("exact-sdui-host staticlib build failed for target {target}").into());
    }
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|row| {
            row["reason"] == "compiler-artifact" && row["target"]["name"] == "exact_sdui_host"
        })
        .filter_map(|row| {
            row["filenames"]
                .as_array()?
                .iter()
                .filter_map(|path| path.as_str())
                .map(PathBuf::from)
                .find(|path| path.extension().is_some_and(|ext| ext == "a"))
        })
        .next()
        .ok_or_else(|| "Cargo did not report the exact-sdui-host staticlib archive".into())
}

pub(super) fn attach(root: &Path, enabled: bool, bridge: &mut String, sources: &mut Vec<PathBuf>) {
    if enabled {
        *bridge += &bridge_include(root);
        sources.push(swift_source(root));
        sources.push(tree_view_swift_source(root));
    }
}

pub(super) fn link_if_selected(
    root: &Path,
    enabled: bool,
    simulator: bool,
    out_dir: &Path,
    args: &mut Vec<String>,
) -> Result<()> {
    if !enabled {
        return Ok(());
    }
    let rust_target = if simulator {
        "aarch64-apple-ios-sim"
    } else {
        "aarch64-apple-ios"
    };
    let archive = build_archive(root, rust_target, out_dir)?;
    args.push(archive.display().to_string());
    args.extend(strings(&["-framework", "WebKit"]));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sdui_selection_is_false_for_hello_and_notes_and_true_for_assistant() {
        let hello = contract::compile_path(&root().join("apps/hello/app.contract")).unwrap();
        assert!(
            !crate::selection::sdui(&hello),
            "P9: hello must not select SDUI"
        );

        let notes = contract::compile_path(&root().join("apps/notes/app.contract")).unwrap();
        assert!(
            !crate::selection::sdui(&notes),
            "P9: notes app without SDUI must not select SDUI"
        );

        let assistant =
            contract::compile_path(&root().join("apps/notes/assistant.contract")).unwrap();
        assert!(
            crate::selection::sdui(&assistant),
            "apps/notes/assistant.contract must select opt-in Apple SDUI bridge"
        );
    }

    #[test]
    fn seeded_sdui_selection_and_bridge_assets_match_contract_surfaces() {
        let widget_only = contract::compile("component App\n  view\n    widget-surface\n").unwrap();
        assert!(crate::selection::sdui(&widget_only));

        let plain = contract::compile("component App\n  view\n    text \"plain\"\n").unwrap();
        assert!(!crate::selection::sdui(&plain));

        let include_line = bridge_include(&root());
        assert!(include_line.starts_with("#include \""));
        assert!(include_line.contains("sdui/include/exact_sdui.h"));
        assert!(root().join("sdui/include/exact_sdui.h").is_file());
        assert!(swift_source(&root()).is_file());
        assert!(tree_view_swift_source(&root()).is_file());
    }
}
