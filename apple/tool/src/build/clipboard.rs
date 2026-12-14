use super::*;

pub use exact_apple_stamp::clipboard_writer;

pub(crate) fn select(
    plan: &exact_plan::Plan,
    manifest: &serde_json::Value,
    standalone: bool,
) -> std::result::Result<bool, String> {
    let selected = exact_apple_stamp::clipboard_writer(plan, manifest)?;
    if selected && !standalone {
        return Err(
            "copyText requires a standalone UIKit product with the clipboard writer linked".into(),
        );
    }
    Ok(selected)
}

pub(super) fn link(
    prefix: &str,
    header: &mut String,
    registry: &mut String,
    sources: &mut Vec<PathBuf>,
) {
    register(prefix, header, registry);
    sources.push(root().join("apple/clipboard/ClipboardCommands.swift"));
}

pub fn register(prefix: &str, header: &mut String, registry: &mut String) {
    *header += &format!(
        "void {prefix}take_clipboard(void *, void *, void (*)(void *, const uint8_t *, size_t));\n"
    );
    *registry += &format!("let takeClipboardWrites = {prefix}take_clipboard\n");
}

pub fn attach(
    out: &Path,
    sdk: &str,
    triple: &str,
    swift_cache_root: &Path,
    args: &mut Vec<String>,
) -> Result<()> {
    let package = root().join("modules/packages/clipboard/swift");
    let include = package.join("include");
    let generated = out.join("ExactClipboardCore.swift");
    let schema = exact_module_schema::codegen::generate_swift6(
        &exact_pkg_clipboard::schema(),
        "core",
        "ExactModules",
    )
    .map_err(|e| e.to_string())?;
    fs::write(&generated, schema.content).map_err(|e| format!("{}: {e}", generated.display()))?;
    for (module, sources) in [
        (
            "ExactModules",
            vec![root().join("modules/apple-runtime/ExactModules.swift")],
        ),
        (
            "ExactClipboardAdapter",
            vec![generated, package.join("ExactClipboard.swift")],
        ),
    ] {
        let archive = out.join(format!("lib{module}.a"));
        let module_path = out.join(format!("{module}.swiftmodule"));
        let mut command = strings(&[
            "swiftc",
            "-parse-as-library",
            "-Osize",
            "-whole-module-optimization",
            "-swift-version",
            "6",
            "-module-name",
            module,
            "-sdk",
            sdk,
            "-target",
            triple,
            "-I",
            &include.display().to_string(),
            "-I",
            &out.display().to_string(),
            "-emit-library",
            "-static",
            "-emit-module",
            "-emit-module-path",
            &module_path.display().to_string(),
        ]);
        command.extend(sources.iter().map(|s| s.display().to_string()));
        command.extend(["-o".into(), archive.display().to_string()]);
        run_swift(&command, swift_cache_root)?;
    }
    args.extend(strings(&[
        "-I",
        &include.display().to_string(),
        "-L",
        &out.display().to_string(),
        "-lExactClipboardAdapter",
        "-lExactModules",
    ]));
    Ok(())
}
