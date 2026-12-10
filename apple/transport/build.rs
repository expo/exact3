use super::*;
pub fn select(
    plan: &exact_plan::Plan,
    out: &Path,
    sdk: &str,
    triple: &str,
    development: bool,
    selected: Option<&str>,
    force: bool,
    sources: &mut Vec<PathBuf>,
) -> Result<()> {
    if !force && plan.fetches.is_empty() {
        return Ok(());
    }
    sources.extend([
        archive_with(out, sdk, triple, development, selected)?,
        root().join("apple/transport/TransportHost.swift"),
    ]);
    Ok(())
}
pub fn archive(out: &Path, sdk: &str, triple: &str, development: bool) -> Result<PathBuf> {
    archive_with(out, sdk, triple, development, None)
}
fn archive_with(
    out: &Path,
    sdk: &str,
    triple: &str,
    development: bool,
    selected: Option<&str>,
) -> Result<PathBuf> {
    let source = root().join("apple/transport/Carrier.swift");
    let header = source.with_extension("h");
    let header = if let Some(prefix) = selected {
        let out_header = out.join("Carrier.h");
        let contents = fs::read_to_string(header).map_err(|e| e.to_string())?;
        let declarations = format!(
            "void {prefix}carrier_poll(void *, void *, void (*)(void *, void *), void (*)(void *, uint64_t));\n\
             const uint8_t *{prefix}carrier_deliver(void *, const void *, void *, size_t *);\n\
             bool {prefix}carrier_open_kept(void *, const uint8_t *, size_t, const uint8_t *, size_t);\n\
             const uint8_t *{prefix}carrier_take_kept(void *, size_t *);\n"
        );
        fs::write(&out_header, contents + &declarations).map_err(|e| e.to_string())?;
        out_header
    } else {
        fs::copy(&header, out.join("Carrier.h")).map_err(|e| e.to_string())?;
        header
    };
    let archive = out.join("libExactTransport.a");
    let mut args = strings(&[
        "swiftc",
        "-Osize",
        "-whole-module-optimization",
        "-swift-version",
        "5",
        "-parse-as-library",
        "-emit-library",
        "-static",
        "-emit-module",
        "-module-name",
        "ExactTransport",
        "-sdk",
        sdk,
        "-target",
        triple,
        "-import-objc-header",
    ]);
    args.push(header.display().to_string());
    args.extend(strings(&[
        "-I",
        out.to_str().unwrap(),
        "-I",
        root().join("apple/include").to_str().unwrap(),
    ]));
    source_paths(&mut args, out, sdk);
    if development {
        args.extend(strings(&["-D", "DEVELOPMENT"]));
    }
    if let Some(prefix) = selected {
        let aliases = out.join("CarrierSelection.swift");
        fs::write(
            &aliases,
            format!(
                "let exact_carrier_poll = {prefix}carrier_poll\n\
                 let exact_carrier_deliver = {prefix}carrier_deliver\n\
                 let exact_carrier_open_kept = {prefix}carrier_open_kept\n\
                 let exact_carrier_take_kept = {prefix}carrier_take_kept\n"
            ),
        )
        .map_err(|e| e.to_string())?;
        args.push(aliases.display().to_string());
    }
    args.extend([
        source.display().to_string(),
        "-emit-module-path".into(),
        out.join("ExactTransport.swiftmodule").display().to_string(),
        "-o".into(),
        archive.display().to_string(),
    ]);
    run_swift(&args, out)?;
    Ok(archive)
}
pub fn byte_specimens(options: Options) -> Result<(Product, Product, Product, Product)> {
    Ok((
        app_product(options, "hello", false, false)?,
        app_product(options, "hello", true, true)?,
        app_product(options, "notes", false, false)?,
        app_product(options, "notes", true, false)?,
    ))
}
