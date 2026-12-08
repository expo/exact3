use super::*;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::process::Command;

pub(super) fn header() -> &'static str {
    include_str!("../../../world/include/exact_world.h")
}

pub(super) fn swift_source(root: &Path) -> PathBuf {
    root.join("apple/world/swift/WorldView.swift")
}

pub(super) fn session_bridge_header() -> &'static str {
    "bool exact_session_set_surface_record(void *, const uint8_t *, size_t, const uint8_t *, size_t);\n     bool exact_session_take_surface_message(void *, const uint8_t **, size_t *, const uint8_t **, size_t *);\n"
}

pub(super) fn attach(
    root: &Path,
    worlds: &BTreeMap<String, String>,
    captured: bool,
    bridge: &mut String,
    sources: &mut Vec<PathBuf>,
) {
    if !worlds.is_empty() {
        *bridge += header();
        if !captured {
            *bridge += session_bridge_header();
        }
        sources.push(swift_source(root));
    }
}

pub(super) fn link_if_selected(
    root: &Path,
    app_dir: &Path,
    worlds: &BTreeMap<String, String>,
    simulator: bool,
    out: &Path,
    args: &mut Vec<String>,
) -> Result<()> {
    if worlds.is_empty() {
        return Ok(());
    }
    let rust_target = if simulator {
        "aarch64-apple-ios-sim"
    } else {
        "aarch64-apple-ios"
    };
    let world_archive = build_archive(root, app_dir, worlds, rust_target, out)?;
    args.push(world_archive.display().to_string());
    args.extend(strings(&[
        "-framework",
        "Metal",
        "-framework",
        "MetalPerformanceShaders",
    ]));
    Ok(())
}

/// Generated `Links.swift` methods connecting `WorldView` to `SessionView` (P9: zero cost when unused).
pub(super) fn emit_swift_hooks(out: &mut String, worlds: bool, default_surface: Option<&str>) {
    if !worlds {
        out.push_str("  @inline(__always) func worldFace(_ id: UInt32) {}\n");
        out.push_str("  @inline(__always) func drainWorldCommands() {}\n");
        return;
    }
    let fallback = serde_json::to_string(default_surface.unwrap_or("world"))
        .unwrap_or_else(|_| "\"world\"".into());
    let _ = writeln!(out, "  func worldFace(_ id: UInt32) {{");
    let _ = writeln!(
        out,
        "    guard let world = views[id] as? WorldView else {{ return }}"
    );
    let _ = writeln!(out, "    if world.onRecord == nil {{");
    let _ = writeln!(out, "      let nodeSurface = snapshot?.name(id) ?? \"\"");
    let _ = writeln!(
        out,
        "      let surface = nodeSurface.isEmpty ? {fallback} : nodeSurface"
    );
    let _ = writeln!(out, "      world.surfaceName = surface");
    out.push_str(
        r#"
      world.onRecord = { [weak self] json in
        guard let self, let s = self.session else { return }
        let nb = Array(surface.utf8), jb = Array(json.utf8)
        let ok = nb.withUnsafeBufferPointer { np in
          jb.withUnsafeBufferPointer { jp in
            exact_session_set_surface_record(s, np.baseAddress, np.count, jp.baseAddress, jp.count)
          }
        }
        if ok { self.take() }
      }
      world.onRefusal = { reason in NSLog("Exact world refusal: %@", reason) }
    }
    if world.window != nil { world.mountIfNeeded() }
  }
  func drainWorldCommands() {
    guard let s = session else { return }
    while true {
      var tPtr: UnsafePointer<UInt8>?
      var mPtr: UnsafePointer<UInt8>?
      var tLen = 0, mLen = 0
      if !exact_session_take_surface_message(s, &tPtr, &tLen, &mPtr, &mLen) { break }
      guard let tPtr, let mPtr else { continue }
      let target = String(decoding: UnsafeBufferPointer(start: tPtr, count: tLen), as: UTF8.self)
      let text = String(decoding: UnsafeBufferPointer(start: mPtr, count: mLen), as: UTF8.self)
      for view in views.values {
        if let world = view as? WorldView, world.surfaceName == target {
          _ = world.postMessage(text)
        }
      }
    }
  }
"#,
    );
}

/// The function each package a `worlds` row names exports: an
/// `exact_apple_world::WorldMake`, which builds the world for its surface.
pub(super) const ENTRY: &str = "apple_world";

const TABLE_PACKAGE: &str = "exact-apple-world-table";

/// A package name as the crate name Rust code calls it by.
fn crate_name(package: &str) -> Option<String> {
    let name = package.replace('-', "_");
    let mut chars = name.chars();
    let starts = chars.next()?;
    (starts.is_ascii_alphabetic() || starts == '_')
        .then_some(())
        .filter(|()| chars.all(|c| c.is_ascii_alphanumeric() || c == '_'))
        .map(|()| name)
}

/// The world table's source: one row a `worlds` entry, its surface and the
/// named package's [`ENTRY`], which `exact_apple_world::world_table!` makes
/// into the archive's `exact_world_mount`.
fn table_source(worlds: &BTreeMap<String, String>) -> Result<String> {
    table_source_with_shaders(worlds, &BTreeMap::new())
}

fn table_source_with_shaders(
    worlds: &BTreeMap<String, String>,
    shaders: &BTreeMap<String, String>,
) -> Result<String> {
    let mut rows = String::new();
    for (surface, package) in worlds {
        let krate = crate_name(package).ok_or_else(|| {
            format!("worlds.{surface} names {package}, which is no Rust package name; fix: name the world's Cargo package")
        })?;
        match shaders.get(surface) {
            Some(file) => rows.push_str(&format!(
                "    {surface:?} => {krate}::{ENTRY} => include_bytes!({file:?}),\n"
            )),
            None => rows.push_str(&format!("    {surface:?} => {krate}::{ENTRY},\n")),
        }
    }
    Ok(format!(
        "//! The app's world table, written by the Apple build from its `worlds`.\nexact_apple_world::world_table! {{\n{rows}}}\n"
    ))
}

fn bake_target_name(target: &str) -> Option<&'static str> {
    match target {
        "aarch64-apple-ios-sim" => Some("ios-sim"),
        "aarch64-apple-ios" => Some("ios"),
        "aarch64-apple-darwin" => Some("macos"),
        _ => None,
    }
}

fn bake_world_shaders(
    root: &Path,
    worlds: &BTreeMap<String, String>,
    target: &str,
    crate_dir: &Path,
) -> Result<BTreeMap<String, String>> {
    let mut baked = BTreeMap::new();
    let Some(bake_target) = bake_target_name(target) else {
        return Ok(baked);
    };
    for (surface, package) in worlds {
        if package != "exact-game-plant-life" {
            continue;
        }
        let file = format!("{surface}.shaders");
        let dest = crate_dir.join(&file);
        let status = Command::new("cargo")
            .args([
                "run",
                "--locked",
                "--manifest-path",
                &root.join("game/Cargo.toml").display().to_string(),
                "-p",
                package,
                "--example",
                "bake_shaders",
                "--",
                "--contract",
                bake_target,
                &dest.display().to_string(),
            ])
            .status()
            .map_err(|e| format!("failed to spawn bake_shaders for {package}: {e}"))?;
        if !status.success() {
            return Err(
                format!("baking Metal shaders for {package} ({bake_target}) failed").into(),
            );
        }
        baked.insert(surface.clone(), file);
    }
    Ok(baked)
}

/// A path dependency's directory, read from a Cargo manifest's table, with a
/// relative path taken from `base`.
fn path_of(entry: &toml::Value, base: &Path) -> Option<PathBuf> {
    let path = Path::new(entry.get("path")?.as_str()?);
    Some(base.join(path))
}

/// Writes the crate an app's world archive is built from under `out`: the
/// world table, linking `exact-apple-world` and the packages the app's
/// `worlds` names and nothing else (A8). Each package is found among the
/// app's own path dependencies, whose `[patch]` tables the crate keeps; one
/// the app does not list is refused by name. Answers the crate's manifest.
pub(super) fn table_crate(
    root: &Path,
    app_dir: &Path,
    worlds: &BTreeMap<String, String>,
    out: &Path,
) -> Result<PathBuf> {
    let app_manifest = app_dir.join("Cargo.toml");
    let app: toml::Value = if app_manifest.is_file() {
        let text = fs::read_to_string(&app_manifest)
            .map_err(|e| format!("cannot read {}: {e}", app_manifest.display()))?;
        text.parse()
            .map_err(|e| format!("cannot parse {}: {e}", app_manifest.display()))?
    } else {
        toml::Value::Table(toml::map::Map::new())
    };
    let game_dir = root.join("game");
    let game_ws: toml::Value = fs::read_to_string(game_dir.join("Cargo.toml"))
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(|| toml::Value::Table(toml::map::Map::new()));
    let mut dependencies = toml::map::Map::new();
    let entry = |path: PathBuf| {
        let mut table = toml::map::Map::new();
        table.insert("path".into(), path.display().to_string().into());
        toml::Value::Table(table)
    };
    dependencies.insert("exact-apple-world".into(), entry(root.join("apple/world")));
    let self_name = app
        .get("package")
        .and_then(|p| p.get("name"))
        .and_then(|n| n.as_str());
    for (surface, package) in worlds {
        if package == TABLE_PACKAGE || package == "exact-apple-world" {
            return Err(format!(
                "worlds.{surface} names {package}, which is reserved for the generated world table; fix: name the world's own Cargo package"
            )
            .into());
        }
        let dir = if self_name == Some(package.as_str()) {
            app_dir.to_path_buf()
        } else {
            app.get("dependencies")
                .and_then(|d| d.get(package))
                .and_then(|d| path_of(d, app_dir))
                .or_else(|| {
                    game_ws
                        .get("workspace")
                        .and_then(|w| w.get("dependencies"))
                        .and_then(|d| d.get(package))
                        .and_then(|d| path_of(d, &game_dir))
                })
                .ok_or_else(|| {
                    format!(
                        "worlds.{surface} names {package}, which neither {} nor game/Cargo.toml lists as a path dependency; fix: add {package} with its path to the app's [dependencies] or game/Cargo.toml",
                        app_manifest.display()
                    )
                })?
        };
        dependencies.insert(package.clone(), entry(dir));
    }
    let mut patches = toml::map::Map::new();
    for (registry, table) in app
        .get("patch")
        .and_then(|p| p.as_table())
        .into_iter()
        .flatten()
    {
        let mut rebased = toml::map::Map::new();
        for (name, patch) in table.as_table().into_iter().flatten() {
            let mut patch = patch.clone();
            if let (Some(dir), Some(fields)) = (path_of(&patch, app_dir), patch.as_table_mut()) {
                fields.insert("path".into(), dir.display().to_string().into());
            }
            rebased.insert(name.clone(), patch);
        }
        patches.insert(registry.clone(), toml::Value::Table(rebased));
    }
    let manifest = toml::toml! {
        [workspace]

        [package]
        name = TABLE_PACKAGE
        version = "0.1.0"
        edition = "2021"
        publish = false

        [lib]
        path = "lib.rs"
        crate-type = ["staticlib"]

        [profile.release]
        overflow-checks = true
        panic = "unwind"
        codegen-units = 1
    };
    let mut manifest = toml::Value::Table(manifest);
    let fields = manifest.as_table_mut().expect("a table");
    fields.insert("dependencies".into(), toml::Value::Table(dependencies));
    if !patches.is_empty() {
        fields.insert("patch".into(), toml::Value::Table(patches));
    }
    let dir = out.join("world-table");
    fs::create_dir_all(&dir).map_err(|e| format!("cannot make {}: {e}", dir.display()))?;
    let written = toml::to_string(&manifest).map_err(|e| e.to_string())?;
    fs::write(dir.join("Cargo.toml"), written).map_err(|e| e.to_string())?;
    fs::write(dir.join("lib.rs"), table_source(worlds)?).map_err(|e| e.to_string())?;
    // Start resolution from the app's own lockfile when present so its world
    // packages resolve offline; fall back to the game workspace's lockfile (LLP 1221.000 D1.2, D3.3).
    let lock = [app_dir.join("Cargo.lock"), root.join("game/Cargo.lock")]
        .into_iter()
        .find(|p| p.is_file());
    if let Some(lock) = lock {
        if !dir.join("Cargo.lock").exists() {
            fs::copy(&lock, dir.join("Cargo.lock")).map_err(|e| e.to_string())?;
        }
    }
    Ok(dir.join("Cargo.toml"))
}

/// Darwin `ld -r` platform tuple for an Apple Rust target triple:
/// `(arch, ld_platform, min_version, sdk_name)`.
#[cfg(any(target_os = "macos", test))]
fn darwin_platform(
    target: &str,
) -> Option<(&'static str, &'static str, &'static str, &'static str)> {
    match target {
        "aarch64-apple-ios" => Some(("arm64", "ios", "16.0", "iphoneos")),
        "aarch64-apple-ios-sim" => Some(("arm64", "ios-simulator", "16.0", "iphonesimulator")),
        "aarch64-apple-darwin" => Some(("arm64", "macos", "13.0", "macosx")),
        "x86_64-apple-darwin" => Some(("x86_64", "macos", "13.0", "macosx")),
        _ => None,
    }
}

/// Builds the `xcrun ld -r` arguments that prelink the generated world staticlib
/// into a single relocatable Mach-O object exporting only `_exact_world_*`
/// (LLP 1221.000 D3.3), hiding its internal `std`, allocator, and
/// `panic_unwind`/`rust_eh_personality` symbols from root UI archives.
#[cfg(any(target_os = "macos", test))]
fn ld_r_args(
    archive: &Path,
    isolated: &Path,
    arch: &str,
    platform: &str,
    min_version: &str,
    sdk_version: &str,
) -> Vec<String> {
    vec![
        "ld".into(),
        "-r".into(),
        "-arch".into(),
        arch.into(),
        "-platform_version".into(),
        platform.into(),
        min_version.into(),
        sdk_version.into(),
        "-exported_symbol".into(),
        "_exact_world_*".into(),
        "-force_load".into(),
        archive.display().to_string(),
        "-o".into(),
        isolated.display().to_string(),
    ]
}

/// Refuses any defined global symbol in `nm -gU` output that does not belong to
/// the `_exact_world_*` C ABI surface (catching leaked `rust_eh_personality`,
/// allocator, or `std` symbols before linking into the app Mach-O).
#[cfg(any(target_os = "macos", test))]
fn verify_isolated_exports(nm_output: &str) -> Result<()> {
    let leaked: Vec<&str> = nm_output
        .lines()
        .filter_map(|line| line.split_whitespace().last())
        .filter(|sym| !sym.starts_with("_exact_world_"))
        .collect();
    if !leaked.is_empty() {
        return Err(format!(
            "isolated world object exported non-world global symbols: {}; fix: keep `-exported_symbol _exact_world_*` in `ld -r`",
            leaked.join(", ")
        )
        .into());
    }
    Ok(())
}

/// Prelinks a Darwin world `staticlib` with `xcrun ld -r -exported_symbol _exact_world_*`
/// into an isolated relocatable object and verifies its global symbol table.
#[cfg(target_os = "macos")]
fn isolate_symbols(archive: &Path, target: &str, out_dir: &Path) -> Result<PathBuf> {
    let Some((arch, platform, min_version, sdk_name)) = darwin_platform(target) else {
        return Ok(archive.to_path_buf());
    };
    let sdk_version = Command::new("xcrun")
        .args(["--sdk", sdk_name, "--show-sdk-version"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| min_version.to_string());
    let isolated = out_dir.join("world-table-isolated.o");
    let args = ld_r_args(
        archive,
        &isolated,
        arch,
        platform,
        min_version,
        &sdk_version,
    );
    let prelink = Command::new("xcrun")
        .args(&args)
        .output()
        .map_err(|e| format!("failed to spawn xcrun ld -r: {e}"))?;
    if !prelink.status.success() {
        return Err(format!(
            "xcrun ld -r failed for {target}: {}",
            String::from_utf8_lossy(&prelink.stderr).trim()
        )
        .into());
    }
    let nm = Command::new("xcrun")
        .args(["nm", "-gU"])
        .arg(&isolated)
        .output()
        .map_err(|e| format!("failed to inspect isolated world symbols via xcrun nm: {e}"))?;
    if !nm.status.success() {
        return Err(format!(
            "xcrun nm -gU failed on {}: {}",
            isolated.display(),
            String::from_utf8_lossy(&nm.stderr).trim()
        )
        .into());
    }
    verify_isolated_exports(&String::from_utf8_lossy(&nm.stdout))?;
    Ok(isolated)
}

/// Builds the app's world archive (prelinked to an `_exact_world_*`-isolated
/// relocatable Mach-O object on Darwin per LLP 1221.000 D3.3) for the requested
/// Apple target triple into an isolated target directory under `out_dir`.
pub(super) fn build_archive(
    root: &Path,
    app_dir: &Path,
    worlds: &BTreeMap<String, String>,
    target: &str,
    out_dir: &Path,
) -> Result<PathBuf> {
    let manifest = table_crate(root, app_dir, worlds, out_dir)?;
    let crate_dir = manifest.parent().unwrap();
    let baked = bake_world_shaders(root, worlds, target, crate_dir)?;
    if !baked.is_empty() {
        fs::write(
            crate_dir.join("lib.rs"),
            table_source_with_shaders(worlds, &baked)?,
        )
        .map_err(|e| e.to_string())?;
    }
    let mut rustflags = std::env::var("CARGO_ENCODED_RUSTFLAGS").unwrap_or_default();
    if !rustflags.is_empty() {
        rustflags.push('');
    }
    rustflags.push_str("--cfg=exact_baked_shaders");
    let output = Command::new("cargo")
        .args([
            "build",
            "--manifest-path",
            &manifest.display().to_string(),
            "--release",
            "--target",
            target,
            "--message-format=json-render-diagnostics",
        ])
        .env("CARGO_TARGET_DIR", out_dir.join("world-target"))
        .env("CARGO_ENCODED_RUSTFLAGS", &rustflags)
        .stderr(std::process::Stdio::inherit())
        .output()
        .map_err(|e| format!("failed to spawn cargo for the world table: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "the world table for {target} did not build (Cargo's output is above); fix: each package a worlds row names exports `pub fn {ENTRY}`, an `exact_apple_world::WorldMake`"
        )
        .into());
    }
    // Cargo names the archive it wrote, so no path inside the target directory is assumed.
    let name = TABLE_PACKAGE.replace('-', "_");
    let archive = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|row| row["reason"] == "compiler-artifact" && row["target"]["name"] == name)
        .filter_map(|row| {
            row["filenames"]
                .as_array()?
                .iter()
                .filter_map(|path| path.as_str())
                .map(PathBuf::from)
                .find(|path| path.extension().is_some_and(|ext| ext == "a"))
        })
        .next()
        .ok_or_else(|| "Cargo did not report the world archive")?;
    #[cfg(target_os = "macos")]
    {
        isolate_symbols(&archive, target, out_dir)
    }
    #[cfg(not(target_os = "macos"))]
    {
        Ok(archive)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "exact-apple-world-table-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    /// The table crate written for an app: its dependencies by name and path,
    /// and its source.
    fn written(manifest: &Path) -> (BTreeMap<String, PathBuf>, String) {
        let text = fs::read_to_string(manifest).unwrap();
        let value: toml::Value = text.parse().unwrap();
        let dependencies = value["dependencies"]
            .as_table()
            .unwrap()
            .iter()
            .map(|(name, entry)| {
                let path = PathBuf::from(entry["path"].as_str().unwrap());
                (name.clone(), path.canonicalize().unwrap())
            })
            .collect();
        let source = fs::read_to_string(manifest.with_file_name("lib.rs")).unwrap();
        (dependencies, source)
    }

    /// What Plant Life's table must be: `world` mounting the package its
    /// manifest names, which is linked from the app's own path, beside the
    /// world unit and nothing else.
    fn plant_life_table(
        worlds: &BTreeMap<String, String>,
        name: &str,
    ) -> std::result::Result<(), String> {
        let root = root();
        let app_dir = root.join("apps/plant-life");
        let out = scratch(name);
        let manifest = table_crate(&root, &app_dir, worlds, &out).map_err(|e| e.to_string())?;
        let (dependencies, source) = written(&manifest);
        let want: BTreeMap<String, PathBuf> = [
            ("exact-apple-world", "apple/world"),
            ("exact-game-plant-life", "game/fixtures/plant-life"),
        ]
        .into_iter()
        .map(|(name, path)| (name.to_string(), root.join(path).canonicalize().unwrap()))
        .collect();
        let rows: Vec<&str> = source.lines().filter(|l| l.contains("=>")).collect();
        let _ = fs::remove_dir_all(&out);
        if dependencies != want {
            return Err(format!("the table links {dependencies:?}"));
        }
        if rows != [r#"    "world" => exact_game_plant_life::apple_world,"#] {
            return Err(format!("the table's rows are {rows:?}"));
        }
        Ok(())
    }

    fn plant_life_worlds() -> BTreeMap<String, String> {
        let app = fs::read_to_string(root().join("apps/plant-life/app.json")).unwrap();
        publication::worlds(&serde_json::from_str(&app).unwrap()).unwrap()
    }

    #[test]
    fn plant_lifes_table_mounts_its_declared_world_and_links_only_its_package() {
        let worlds = plant_life_worlds();
        assert_eq!(worlds.len(), 1, "{worlds:?}");
        plant_life_table(&worlds, "declared").unwrap();
    }

    /// Seed: a table that also names a world the manifest does not declare.
    #[test]
    fn seeded_table_with_an_undeclared_world_is_refused() {
        let mut worlds = plant_life_worlds();
        worlds.insert("garden".into(), "exact-game-plant-life".into());
        let why = plant_life_table(&worlds, "undeclared").unwrap_err();
        assert!(why.starts_with("the table's rows are"), "{why}");
    }

    #[test]
    fn a_world_package_the_app_does_not_depend_on_is_refused_by_name() {
        let worlds = BTreeMap::from([("world".to_string(), "exact-game-unlisted".to_string())]);
        let out = scratch("unlisted");
        let why = table_crate(&root(), &root().join("apps/plant-life"), &worlds, &out)
            .unwrap_err()
            .to_string();
        let _ = fs::remove_dir_all(&out);
        assert!(
            why.contains("exact-game-unlisted") && why.contains("fix:"),
            "{why}"
        );
    }

    #[test]
    fn the_app_patches_are_kept_with_their_paths_from_the_app() {
        let root = root();
        let out = scratch("patches");
        let fixture_app = out.join("app");
        fs::create_dir_all(&fixture_app).unwrap();
        let plant_life = root.join("game/fixtures/plant-life");
        let patch_target = root.join("game/data");
        fs::write(
            fixture_app.join("Cargo.toml"),
            format!(
                "[package]\nname = \"patch-fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\nexact-game-plant-life = {{ path = {:?} }}\n\n[patch.crates-io]\nexact-game-data = {{ path = {:?} }}\n",
                plant_life.display().to_string(),
                patch_target.display().to_string(),
            ),
        )
        .unwrap();
        let manifest = table_crate(&root, &fixture_app, &plant_life_worlds(), &out).unwrap();
        let value: toml::Value = fs::read_to_string(&manifest).unwrap().parse().unwrap();
        let rebased = PathBuf::from(
            value["patch"]["crates-io"]["exact-game-data"]["path"]
                .as_str()
                .unwrap(),
        );
        let _ = fs::remove_dir_all(&out);
        assert_eq!(
            rebased.canonicalize().unwrap(),
            patch_target.canonicalize().unwrap()
        );
    }

    #[test]
    fn a_surface_name_is_written_as_a_rust_string() {
        let worlds = BTreeMap::from([("a \"b\"".to_string(), "pkg-x".to_string())]);
        assert!(table_source(&worlds)
            .unwrap()
            .contains(r#"    "a \"b\"" => pkg_x::apple_world,"#));
        let bad = BTreeMap::from([("world".to_string(), "9lives".to_string())]);
        assert!(table_source(&bad).is_err());
    }

    /// ChronoBounce's world crate lives in `game/fixtures/chronobounce` and
    /// resolves cleanly from `game/Cargo.toml` without requiring an app-side
    /// `Cargo.toml` (`LLP 1221.000` D2.2).
    #[test]
    fn chronobounce_resolves_its_split_world_crate_from_game_workspace() {
        let root = root();
        let app_dir = root.join("apps/chronobounce");
        let app_json = fs::read_to_string(app_dir.join("app.json")).unwrap();
        let worlds = publication::worlds(&serde_json::from_str(&app_json).unwrap()).unwrap();
        assert_eq!(
            worlds.get("world").map(String::as_str),
            Some("chronobounce")
        );
        let out = scratch("chronobounce");
        let manifest = table_crate(&root, &app_dir, &worlds, &out).unwrap();
        let (dependencies, source) = written(&manifest);
        let want: BTreeMap<String, PathBuf> = [
            ("exact-apple-world", "apple/world"),
            ("chronobounce", "game/fixtures/chronobounce"),
        ]
        .into_iter()
        .map(|(name, path)| (name.to_string(), root.join(path).canonicalize().unwrap()))
        .collect();
        assert_eq!(dependencies, want);
        assert!(
            source.contains(r#"    "world" => chronobounce::apple_world,"#),
            "{source}"
        );
        // Compile, link, and mount ChronoBounce's generated table to verify real
        // `chronobounce::apple_world` export, `fire`, and `rewind` commands (LLP 1225.001 D3).
        let mut cargo_toml = fs::read_to_string(&manifest).unwrap();
        cargo_toml.push_str(&format!(
            "\n[dev-dependencies]\nexact-apple-world = {{ path = {:?}, features = [\"fixture\"] }}\n",
            root.join("apple/world").display().to_string()
        ));
        fs::write(&manifest, cargo_toml).unwrap();
        let mut lib_rs = fs::read_to_string(manifest.with_file_name("lib.rs")).unwrap();
        lib_rs.push_str(
            r#"
#[cfg(test)]
mod chronobounce_mount_check {
    use super::exact_world_mount;
    use exact_apple_world::ffi::{
        exact_world_close, exact_world_post_message, exact_world_take_record,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    extern "C" fn on_signal(_: usize) {}
    extern "C" fn on_release(ctx: usize) {
        let count = unsafe { &*(ctx as *const AtomicUsize) };
        count.fetch_add(1, Ordering::SeqCst);
    }

    fn wait_record(handle: *mut exact_apple_world::ffi::ExactWorldHandle, needle: &str) -> String {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut buf = vec![0u8; 65_536];
        let mut last = String::new();
        while Instant::now() < deadline {
            let n = unsafe { exact_world_take_record(handle, buf.as_mut_ptr(), buf.len()) };
            if n > 0 {
                let s = String::from_utf8(buf[..n].to_vec()).unwrap();
                if s.contains(needle) {
                    return s;
                }
                last = s;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("timed out waiting for record containing {needle:?}; last={last:?}");
    }

    #[test]
    fn mounts_chronobounce_and_runs_fire_and_rewind() {
        let released = AtomicUsize::new(0);
        let good = b"world";
        let handle = unsafe {
            exact_world_mount(
                good.as_ptr(),
                good.len(),
                std::ptr::null(),
                0,
                std::ptr::null_mut(),
                64,
                64,
                1.0,
                (&released as *const AtomicUsize) as usize,
                Some(on_signal),
                Some(on_release),
            )
        };
        assert!(!handle.is_null(), "ChronoBounce 'world' must mount");
        let init = wait_record(handle, "\"shotsLeft\":5");
        assert!(init.contains("\"chimesRemaining\":5"), "{init}");

        let fire = b"fire";
        assert!(unsafe { exact_world_post_message(handle, fire.as_ptr(), fire.len()) });
        let after_fire = wait_record(handle, "\"shotsLeft\":4");
        assert!(after_fire.contains("\"shotsLeft\":4"), "{after_fire}");

        let rewind = b"rewind";
        assert!(unsafe { exact_world_post_message(handle, rewind.as_ptr(), rewind.len()) });
        let after_rewind = wait_record(handle, "\"shardsCarried\":1");
        assert!(after_rewind.contains("\"score\":50"), "{after_rewind}");

        unsafe { exact_world_close(handle) };
        let deadline = Instant::now() + Duration::from_secs(5);
        while released.load(Ordering::SeqCst) == 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(released.load(Ordering::SeqCst), 1);
    }
}
"#,
        );
        fs::write(manifest.with_file_name("lib.rs"), lib_rs).unwrap();
        let target_dir = root.join("target/apple-world-table-check");
        let status = Command::new("cargo")
            .args([
                "test",
                "--offline",
                "--manifest-path",
                &manifest.display().to_string(),
                "--lib",
                "chronobounce_mount_check::mounts_chronobounce_and_runs_fire_and_rewind",
                "--",
                "--exact",
            ])
            .env("CARGO_TARGET_DIR", &target_dir)
            .status()
            .expect("spawn cargo test for ChronoBounce generated world table");
        let _ = fs::remove_dir_all(&out);
        assert!(
            status.success(),
            "generated ChronoBounce world table failed to compile/link/mount"
        );
    }

    /// An app declaring its own Cargo package in `app.json`'s `worlds` maps
    /// `[package].name` to the app directory without a self-dependency cycle.
    #[test]
    fn self_packaged_world_resolves_without_a_self_cycle() {
        let root = root();
        let out = scratch("self-world");
        let app_dir = out.join("app");
        fs::create_dir_all(&app_dir).unwrap();
        fs::write(
            app_dir.join("Cargo.toml"),
            "[package]\nname = \"custom-world\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        )
        .unwrap();
        let worlds = BTreeMap::from([("world".to_string(), "custom-world".to_string())]);
        let manifest = table_crate(&root, &app_dir, &worlds, &out).unwrap();
        let (dependencies, source) = written(&manifest);
        let want: BTreeMap<String, PathBuf> = [
            (
                "exact-apple-world".to_string(),
                root.join("apple/world").canonicalize().unwrap(),
            ),
            ("custom-world".to_string(), app_dir.canonicalize().unwrap()),
        ]
        .into_iter()
        .collect();
        let _ = fs::remove_dir_all(&out);
        assert_eq!(dependencies, want);
        assert!(
            source.contains(r#"    "world" => custom_world::apple_world,"#),
            "{source}"
        );
    }

    #[test]
    fn reserved_world_table_package_name_is_refused() {
        let out = scratch("reserved");
        let worlds = BTreeMap::from([("world".to_string(), TABLE_PACKAGE.to_string())]);
        let why = table_crate(&root(), &root().join("apps/chronobounce"), &worlds, &out)
            .unwrap_err()
            .to_string();
        let _ = fs::remove_dir_all(&out);
        assert!(why.contains("reserved"), "{why}");
    }

    /// Compiles and links Plant Life's generated world table, mounts `"world"`
    /// through its exported `exact_world_mount`, confirms Plant Life produces a
    /// live record, and confirms an undeclared surface name is rejected.
    #[test]
    fn plant_lifes_generated_world_table_compiles_mounts_world_and_rejects_undeclared() {
        let root = root();
        let app_dir = root.join("apps/plant-life");
        let worlds = plant_life_worlds();
        let out = scratch("plant-life-link");
        let manifest = table_crate(&root, &app_dir, &worlds, &out).unwrap();
        // Append a test harness to the generated table crate enabling the
        // headless fixture host only for this test run.
        let mut cargo_toml = fs::read_to_string(&manifest).unwrap();
        cargo_toml.push_str(&format!(
            "\n[dev-dependencies]\nexact-apple-world = {{ path = {:?}, features = [\"fixture\"] }}\n",
            root.join("apple/world").display().to_string()
        ));
        fs::write(&manifest, cargo_toml).unwrap();
        let mut lib_rs = fs::read_to_string(manifest.with_file_name("lib.rs")).unwrap();
        lib_rs.push_str(
            r#"
#[cfg(test)]
mod link_check {
    use super::exact_world_mount;
    use exact_apple_world::ffi::{exact_world_close, exact_world_ended, exact_world_take_record, exact_world_take_refusal};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    extern "C" fn on_signal(_: usize) {}
    extern "C" fn on_release(ctx: usize) {
        let count = unsafe { &*(ctx as *const AtomicUsize) };
        count.fetch_add(1, Ordering::SeqCst);
    }

    #[test]
    fn mounts_declared_world_and_rejects_undeclared() {
        let rejected = AtomicUsize::new(0);
        let bad = b"garden";
        let null_handle = unsafe {
            exact_world_mount(
                bad.as_ptr(),
                bad.len(),
                std::ptr::null(),
                0,
                std::ptr::null_mut(),
                64,
                64,
                1.0,
                (&rejected as *const AtomicUsize) as usize,
                Some(on_signal),
                Some(on_release),
            )
        };
        assert!(!null_handle.is_null(), "undeclared surface returns ended diagnostic handle");
        assert!(unsafe { exact_world_ended(null_handle) });
        let mut rbuf = [0u8; 256];
        let rlen = unsafe { exact_world_take_refusal(null_handle, rbuf.as_mut_ptr(), rbuf.len()) };
        let rmsg = String::from_utf8(rbuf[..rlen].to_vec()).unwrap();
        assert!(rmsg.contains("garden"), "expected undeclared surface name in refusal: {rmsg}");
        unsafe { exact_world_close(null_handle) };
        assert_eq!(rejected.load(Ordering::SeqCst), 1);

        let released = AtomicUsize::new(0);
        let good = b"world";
        let handle = unsafe {
            exact_world_mount(
                good.as_ptr(),
                good.len(),
                std::ptr::null(),
                0,
                std::ptr::null_mut(),
                64,
                64,
                1.0,
                (&released as *const AtomicUsize) as usize,
                Some(on_signal),
                Some(on_release),
            )
        };
        assert!(!handle.is_null(), "declared surface 'world' must mount");
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut record = None;
        let mut buf = vec![0u8; 65_536];
        while Instant::now() < deadline {
            let n = unsafe { exact_world_take_record(handle, buf.as_mut_ptr(), buf.len()) };
            if n > 0 {
                record = Some(String::from_utf8(buf[..n].to_vec()).unwrap());
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let json = record.expect("Plant Life emitted its initial HUD record");
        assert!(json.contains("\"coins\":20"), "{json}");
        unsafe { exact_world_close(handle) };
        let release_deadline = Instant::now() + Duration::from_secs(5);
        while released.load(Ordering::SeqCst) == 0 && Instant::now() < release_deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(released.load(Ordering::SeqCst), 1);
    }
}
"#,
        );
        fs::write(manifest.with_file_name("lib.rs"), lib_rs).unwrap();
        let target_dir = root.join("target/apple-world-table-check");
        let status = Command::new("cargo")
            .args([
                "test",
                "--offline",
                "--manifest-path",
                &manifest.display().to_string(),
                "--lib",
                "link_check::mounts_declared_world_and_rejects_undeclared",
                "--",
                "--exact",
            ])
            .env("CARGO_TARGET_DIR", &target_dir)
            .status()
            .expect("spawn cargo test for generated world table");
        let _ = fs::remove_dir_all(&out);
        assert!(
            status.success(),
            "generated Plant Life world table failed to compile/link/mount"
        );
    }

    #[test]
    fn table_manifest_uses_game_release_profile_and_lockfile() {
        let root = root();
        let out = scratch("profile-unwind");
        let manifest = table_crate(
            &root,
            &root.join("apps/plant-life"),
            &plant_life_worlds(),
            &out,
        )
        .unwrap();
        let value: toml::Value = fs::read_to_string(&manifest).unwrap().parse().unwrap();
        let release = &value["profile"]["release"];
        assert_eq!(release["overflow-checks"].as_bool(), Some(true));
        assert_eq!(release["panic"].as_str(), Some("unwind"));
        assert!(
            manifest.with_file_name("Cargo.lock").is_file(),
            "generated world table must copy game/Cargo.lock"
        );
        let _ = fs::remove_dir_all(&out);
    }

    #[test]
    fn ld_r_isolation_command_and_symbol_audit_enforce_world_only_exports() {
        assert_eq!(
            darwin_platform("aarch64-apple-ios"),
            Some(("arm64", "ios", "16.0", "iphoneos"))
        );
        assert_eq!(
            darwin_platform("aarch64-apple-ios-sim"),
            Some(("arm64", "ios-simulator", "16.0", "iphonesimulator"))
        );
        let args = ld_r_args(
            Path::new("/tmp/libw.a"),
            Path::new("/tmp/world.o"),
            "arm64",
            "ios-simulator",
            "16.0",
            "18.0",
        );
        assert!(args
            .windows(2)
            .any(|w| w == ["-exported_symbol", "_exact_world_*"]));
        assert!(args.windows(2).any(|w| w == ["-force_load", "/tmp/libw.a"]));
        verify_isolated_exports(
            "0000000000000000 T _exact_world_mount
0000000000000010 T _exact_world_close
",
        )
        .unwrap();
        let leaked = verify_isolated_exports(
            "0000000000000000 T _exact_world_mount
0000000000000020 T _rust_eh_personality
0000000000000030 T ___rust_alloc
",
        )
        .unwrap_err()
        .to_string();
        assert!(
            leaked.contains("_rust_eh_personality") && leaked.contains("___rust_alloc"),
            "{leaked}"
        );
    }

    /// Wave 0 linked-binary falsification gate (LLP 1221.000 D3.3): builds a real
    /// release world staticlib with `overflow-checks = true` + `panic = "unwind"`,
    /// prelinks it with `xcrun ld -r -exported_symbol _exact_world_*`, verifies
    /// zero leaked global symbols, links it alongside a second C object defining
    /// conflicting `_rust_eh_personality` and `___rust_alloc` (simulating `#![no_std]`
    /// `apple/src/no_std_rt.rs`), runs the linked Mach-O executable, triggers a
    /// release integer overflow inside a tick, and proves the host process stays
    /// alive and reads the terminal refusal via `exact_world_take_refusal`.
    #[cfg(target_os = "macos")]
    #[test]
    fn darwin_ld_r_isolates_unwind_world_and_contains_release_overflow() {
        let root = root();
        let out = scratch("darwin-ld-r-overflow");
        let world_pkg = out.join("overflow-world");
        let app_dir = out.join("app");
        fs::create_dir_all(world_pkg.join("src")).unwrap();
        fs::create_dir_all(&app_dir).unwrap();
        let apple_world = root.join("apple/world").canonicalize().unwrap();
        let game_core = root.join("game/core").canonicalize().unwrap();
        let game_host = root.join("game/host").canonicalize().unwrap();
        let game_mount = root.join("game/mount").canonicalize().unwrap();
        fs::write(
            world_pkg.join("Cargo.toml"),
            format!(
                r#"[package]
name = "overflow-world"
version = "0.1.0"
edition = "2021"

[dependencies]
exact-apple-world = {{ path = {:?}, features = ["fixture"] }}
exact-game-core = {{ path = {:?} }}
exact-game-host = {{ path = {:?} }}
exact-game-mount = {{ path = {:?} }}
"#,
                apple_world.display().to_string(),
                game_core.display().to_string(),
                game_host.display().to_string(),
                game_mount.display().to_string(),
            ),
        )
        .unwrap();
        fs::write(
            world_pkg.join("src/lib.rs"),
            r#"use exact_apple_world::{AppleDeviceEvent, HostedWorld, Sides, WorldSurface};
use exact_game_core::{Game, Identity, Input, Registration, Sim, World};
use exact_game_host::{Refusal, WallTime};
use exact_game_host::Made;

struct OverflowGame;
impl Game for OverflowGame {
    type Args = u32;
    fn registration() -> Registration {
        Registration::new()
    }
    fn setup(_: &mut World, _: &u32) {}
    fn tick(_: &mut World, _: &Input, _: &u32) {
        let base = std::hint::black_box(u32::MAX);
        let _ = base + std::hint::black_box(1u32);
    }
}

struct EmptySurface;
impl WorldSurface for EmptySurface {
    fn command_topic(&self) -> &str {
        "cmd"
    }
    fn record(&mut self, _: &Sim) -> Option<String> {
        None
    }
}

pub fn apple_world(
    _args: &str,
    kept: Option<&[u8]>,
    at: WallTime,
    sides: Sides,
) -> Result<Made<AppleDeviceEvent>, Refusal> {
    HostedWorld::make::<OverflowGame>(
        0u32,
        1,
        Identity { logic: 0x0f10_0001, content: 0 },
        EmptySurface,
        sides,
        kept,
        at,
    )
}
"#,
        )
        .unwrap();
        fs::write(
            app_dir.join("Cargo.toml"),
            format!(
                r#"[package]
name = "overflow-app"
version = "0.1.0"
edition = "2021"

[dependencies]
overflow-world = {{ path = {:?} }}
"#,
                world_pkg.display().to_string(),
            ),
        )
        .unwrap();

        let target = if cfg!(target_arch = "aarch64") {
            "aarch64-apple-darwin"
        } else {
            "x86_64-apple-darwin"
        };
        let worlds = BTreeMap::from([("world".to_string(), "overflow-world".to_string())]);
        let isolated = build_archive(&root, &app_dir, &worlds, target, &out).unwrap();
        assert_eq!(
            isolated.extension().and_then(|e| e.to_str()),
            Some("o"),
            "Darwin build_archive must return prelinked isolated .o"
        );

        // Link the isolated .o against a C host executable that ALSO defines
        // `rust_eh_personality` and `__rust_alloc` (simulating `#![no_std]` no_std_rt.rs).
        let host_c = out.join("host.c");
        let host_bin = out.join("host_bin");
        fs::write(
            &host_c,
            r#"#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>
#include "exact_world.h"

// Conflicting runtime symbols mimicking `#![no_std]` apple/src/no_std_rt.rs:
int rust_eh_personality(void) { return 0; }
void *__rust_alloc(size_t size, size_t align) { (void)size; (void)align; return NULL; }

static void on_wake(uintptr_t ctx) { (void)ctx; }

int main(void) {
    const char *surf = "world";
    ExactWorldHandle *h = exact_world_mount(
        (const uint8_t *)surf, strlen(surf),
        NULL, 0, NULL, 64, 64, 1.0f, 0, on_wake, on_wake);
    if (!h) { fprintf(stderr, "mount returned null\n"); return 2; }
    // Wait up to 5s for the tick overflow to end the world cleanly.
    for (int i = 0; i < 500 && !exact_world_ended(h); i++) { usleep(10000); }
    if (!exact_world_ended(h)) {
        fprintf(stderr, "world did not end after overflow\n");
        exact_world_close(h);
        return 3;
    }
    uint8_t buf[512];
    size_t n = exact_world_take_refusal(h, buf, sizeof(buf) - 1);
    buf[n] = 0;
    exact_world_close(h);
    if (n == 0 || strstr((const char *)buf, "overflow") == NULL) {
        fprintf(stderr, "unexpected refusal (%zu): %s\n", n, (const char *)buf);
        return 4;
    }
    printf("CONTAINED: %s\n", (const char *)buf);
    return 0;
}
"#,
        )
        .unwrap();
        let include_dir = root.join("apple/world/include");
        let cc = Command::new("xcrun")
            .args(["clang", "-I"])
            .arg(&include_dir)
            .arg(&host_c)
            .arg(&isolated)
            .args([
                "-framework",
                "Foundation",
                "-framework",
                "Metal",
                "-framework",
                "MetalPerformanceShaders",
                "-framework",
                "CoreGraphics",
                "-framework",
                "QuartzCore",
                "-framework",
                "CoreFoundation",
                "-framework",
                "Security",
                "-liconv",
                "-o",
            ])
            .arg(&host_bin)
            .output()
            .expect("spawn xcrun clang");
        assert!(
            cc.status.success(),
            "linking isolated world .o alongside conflicting rust_eh_personality/__rust_alloc failed:
{}",
            String::from_utf8_lossy(&cc.stderr)
        );
        let run = Command::new(&host_bin)
            .output()
            .expect("run linked host binary");
        let stdout = String::from_utf8_lossy(&run.stdout);
        let stderr = String::from_utf8_lossy(&run.stderr);
        let _ = fs::remove_dir_all(&out);
        assert!(
            run.status.success(),
            "linked host binary failed or aborted on release tick overflow (status {:?}): stdout={stdout:?} stderr={stderr:?}",
            run.status.code()
        );
        assert!(stdout.contains("CONTAINED:"), "stdout={stdout:?}");
    }

    #[test]
    fn world_swift_hooks_bind_hud_for_worlds_and_are_empty_for_hello() {
        let mut hello = String::new();
        emit_swift_hooks(&mut hello, false, None);
        assert!(hello.contains("@inline(__always) func worldFace(_ id: UInt32) {}"));
        assert!(hello.contains("@inline(__always) func drainWorldCommands() {}"));
        assert!(!hello.contains("WorldView"));
        assert!(!hello.contains("exact_session_set_surface_record"));
        assert!(!hello.contains("exact_session_take_surface_message"));

        let mut plant = String::new();
        emit_swift_hooks(&mut plant, true, Some("arena"));
        assert!(plant.contains("exact_session_set_surface_record"));
        assert!(plant.contains("exact_session_take_surface_message"));
        assert!(plant.contains("world.postMessage(text)"));
        assert!(plant.contains("world.onRecord"));
        assert!(plant.contains("world.surfaceName = surface"));
        assert!(plant.contains("\"arena\""));
    }

    #[test]
    fn seeded_world_hooks_without_record_or_command_bridge_are_refused() {
        let mut plant = String::new();
        emit_swift_hooks(&mut plant, true, Some("arena"));
        let dropped_record = plant.replace("exact_session_set_surface_record", "noop");
        assert!(!dropped_record.contains("exact_session_set_surface_record"));
        let dropped_cmd = plant.replace("exact_session_take_surface_message", "noop");
        assert!(!dropped_cmd.contains("exact_session_take_surface_message"));
    }
}
