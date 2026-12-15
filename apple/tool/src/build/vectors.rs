//! Vector data is baked before linking; only a reached SVG selects either archive.
use super::*;
#[cfg(any(unix, test))]
pub(super) fn archive_recipes(simulator: bool) -> Vec<Vec<String>> {
    let target = catalogue::target(simulator);
    let mut recipes = Vec::new();
    for (suffix, extra) in [
        ("", ""),
        ("-typography", ",'--cfg','exact_typography'"),
        (
            "-native",
            ",'--cfg','exact_typography','--cfg','exact_native'",
        ),
        (
            "-admission",
            ",'--cfg','exact_typography','--cfg','exact_native','--cfg','exact_scene_admission'",
        ),
    ] {
        for images in [false, true] {
            let directory = format!(
                "target/skelios/rust-vectors{suffix}{}",
                if images { "-images" } else { "" }
            );
            let combined = if images {
                ",'--cfg','exact_vector_images'"
            } else {
                ""
            };
            let flags = format!("build.rustflags=['--cfg','exact_vectors'{extra}{combined}]");
            for package in [
                "exact-apple-vectors",
                "exact-apple-image-reports",
                "exact-apple-images-shown",
            ] {
                recipes.push(strings(&[
                    "rustc",
                    "--locked",
                    "-p",
                    package,
                    "--release",
                    "--lib",
                    "--target",
                    target,
                    "--crate-type",
                    "staticlib",
                    "--target-dir",
                    &directory,
                    "--config",
                    "toolchain/device/release.toml",
                    "--config",
                    &flags,
                ]));
            }
        }
    }
    recipes
}
pub(super) fn swift(
    out: &Path,
    sdk: &str,
    triple: &str,
    development: bool,
    cache: &Path,
    host: Option<&mut Vec<String>>,
) -> Result<PathBuf> {
    let archive = out.join("libExactVectors.a");
    let mut args = strings(&[
        "swiftc",
        "-parse-as-library",
        "-Osize",
        "-whole-module-optimization",
        "-swift-version",
        "5",
        "-module-name",
        "ExactVectors",
        "-sdk",
        sdk,
        "-target",
        triple,
        "-emit-library",
        "-static",
        "-emit-module",
        "-emit-module-path",
    ]);
    if let Some(host) = host {
        let dir = native_views::reuse::sdk_directory(out, "ExactVectors", host)?;
        args.push(dir.join("ExactVectors.swiftmodule").display().to_string());
        args.extend(native_views::reuse::cache_flags(cache)?);
    } else {
        args.push(out.join("ExactVectors.swiftmodule").display().to_string());
    }
    if development {
        args.extend(strings(&["-D", "VECTOR_SEEDS"]));
    } else {
        args.extend(strings(&["-Xfrontend", "-disable-reflection-metadata"]));
    }
    source_paths(&mut args, out, sdk);
    super::paths::link_paths(&mut args);
    args.extend(["VectorRecord", "VectorView"].map(|n| {
        root()
            .join(format!("apple/vectors/swift/{n}.swift"))
            .display()
            .to_string()
    }));
    args.extend(["-o".into(), archive.display().to_string()]);
    run_swift(&args, cache)?;
    Ok(archive)
}
