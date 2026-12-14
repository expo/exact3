use super::*;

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
    *header += &format!(
        "void {prefix}take_clipboard(void *, void *, void (*)(void *, const uint8_t *, size_t));\n"
    );
    *registry += &format!("let takeClipboardWrites = {prefix}take_clipboard\n");
    sources.push(root().join("apple/clipboard/ClipboardCommands.swift"));
}

pub(super) fn attach(ctx: &swift_link::SwiftLinkInputs<'_>, args: &mut Vec<String>) -> Result<()> {
    let package = root().join("modules/packages/clipboard/swift");
    let include = package.join("include");
    let generated = ctx.out.join("ExactClipboardCore.swift");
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
        let archive = ctx.out.join(format!("lib{module}.a"));
        let module_path = ctx.out.join(format!("{module}.swiftmodule"));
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
            ctx.sdk,
            "-target",
            ctx.triple,
            "-I",
            &include.display().to_string(),
            "-I",
            &ctx.out.display().to_string(),
            "-emit-library",
            "-static",
            "-emit-module",
            "-emit-module-path",
            &module_path.display().to_string(),
        ]);
        command.extend(sources.iter().map(|s| s.display().to_string()));
        command.extend(["-o".into(), archive.display().to_string()]);
        run_swift(&command, ctx.swift_cache_root)?;
    }
    args.extend(strings(&[
        "-I",
        &include.display().to_string(),
        "-L",
        &ctx.out.display().to_string(),
        "-lExactClipboardAdapter",
        "-lExactModules",
    ]));
    Ok(())
}
