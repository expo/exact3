#[path = "world_audit.rs"]
mod world_audit;
use super::*;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::process::Command;
use world_audit::WorldRendererPolicy;

pub(super) fn header() -> &'static str {
    include_str!("../../../world/include/exact_world.h")
}

pub(super) fn swift_source(root: &Path) -> PathBuf {
    root.join("apple/world/swift/WorldView.swift")
}

pub(super) fn audio_swift_source(root: &Path) -> PathBuf {
    root.join("apple/world/swift/WorldAudio.swift")
}

pub(super) fn session_bridge_header() -> &'static str {
    "bool exact_session_set_surface_record(void *, const uint8_t *, size_t, const uint8_t *, size_t);\n     bool exact_session_take_surface_message(void *, const uint8_t **, size_t *, const uint8_t **, size_t *);\n"
}

pub(super) fn contact_surfaces(
    manifest: &serde_json::Value,
    worlds: &BTreeMap<String, String>,
) -> Result<Vec<String>> {
    let Some(value) = manifest.pointer("/apple/twoFingerWorlds") else {
        return Ok(vec![]);
    };
    let names = value
        .as_array()
        .ok_or("apple.twoFingerWorlds requires an array of declared world surface names")?;
    let mut surfaces = std::collections::BTreeSet::new();
    for name in names {
        let surface = name
            .as_str()
            .filter(|name| worlds.contains_key(*name))
            .ok_or("each apple.twoFingerWorlds entry must name a declared worlds surface")?;
        if !surfaces.insert(surface.to_owned()) {
            return Err(format!("declare {surface:?} only once in apple.twoFingerWorlds").into());
        }
    }
    Ok(surfaces.into_iter().collect())
}

fn contact_header() -> &'static str {
    include_str!("../../../world/include/exact_world_contacts.h")
}

pub(super) fn attach(
    root: &Path,
    worlds: &BTreeMap<String, String>,
    captured: bool,
    two_contacts: bool,
    bridge: &mut String,
    sources: &mut Vec<PathBuf>,
) {
    if !worlds.is_empty() {
        *bridge += header();
        if !captured {
            *bridge += session_bridge_header();
        }
        if two_contacts {
            *bridge += contact_header();
            sources.push(root.join("apple/world/swift/TwoContactWorldView.swift"));
        }
        sources.push(swift_source(root));
        sources.push(audio_swift_source(root));
        sources.push(root.join("apple/world/swift/WorldGamepads.swift"));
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
        "-framework",
        "GameController",
        "-framework",
        "AVFoundation",
        "-framework",
        "CoreText",
        "-framework",
        "CoreGraphics",
        "-framework",
        "CoreFoundation",
    ]));
    Ok(())
}

pub(super) fn emit_view_hooks(out: &mut String, selection: &super::swift_hooks::SwiftHooks) {
    let canvas_type = if !selection.contact_surfaces.is_empty() {
        "TwoContactWorldView.self"
    } else if selection.worlds {
        "WorldView.self"
    } else if selection.canvas {
        "SceneCanvas.self"
    } else {
        "nil"
    };
    let _ = writeln!(
        out,
        "  @inline(__always) func canvasViewType() -> UIView.Type? {{ {canvas_type} }}"
    );
    emit_swift_hooks(
        out,
        selection.worlds,
        selection.world_surface.as_deref(),
        &selection.contact_surfaces,
    );
}

/// Generated `Links.swift` methods connecting `WorldView` to `SessionView` (P9: zero cost when unused).
pub(super) fn emit_swift_hooks(
    out: &mut String,
    worlds: bool,
    default_surface: Option<&str>,
    contacts: &[String],
) {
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
    if !contacts.is_empty() {
        let names = contacts
            .iter()
            .map(|name| format!("String(decoding: {:?}, as: UTF8.self)", name.as_bytes()))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(
            out,
            "      (world as? TwoContactWorldView)?.twoContactInput = [{names}].contains(surface)"
        );
    }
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
    table_source_with_shaders(worlds, &BTreeMap::new(), &BTreeMap::new())
}

fn table_source_with_shaders(
    worlds: &BTreeMap<String, String>,
    shaders: &BTreeMap<String, String>,
    assets: &BTreeMap<String, String>,
) -> Result<String> {
    let mut rows = String::new();
    for (surface, package) in worlds {
        let krate = crate_name(package).ok_or_else(|| {
            format!("worlds.{surface} names {package}, which is no Rust package name; fix: name the world's Cargo package")
        })?;
        match (shaders.get(surface), assets.get(surface)) {
            (Some(s), Some(a)) => rows.push_str(&format!(
                "    {surface:?} => {krate}::{ENTRY} => include_bytes!({s:?}) => include_bytes!({a:?}),\n"
            )),
            (Some(s), None) => rows.push_str(&format!(
                "    {surface:?} => {krate}::{ENTRY} => include_bytes!({s:?}),\n"
            )),
            (None, _) => rows.push_str(&format!("    {surface:?} => {krate}::{ENTRY},\n")),
        }
    }
    Ok(format!(
        "//! The app's world table, written by the Apple build from its `worlds`.\nexact_apple_world::world_table! {{\n{rows}}}\n"
    ))
}

/// Phase 1 (LLP 1225.002 D1/D2, LLP 1226.001 D3): bakes and verifies optional
/// multi-family asset bundles (`assets = true`) and Metal shader bundles for
/// every declared world whose policy is `WorldRendererPolicy::Baked`.
fn bake_and_verify_world_shaders(
    root: &Path,
    worlds: &BTreeMap<String, String>,
    world_dirs: &BTreeMap<String, PathBuf>,
    target: &str,
    crate_dir: &Path,
) -> Result<(
    BTreeMap<String, String>,
    BTreeMap<String, String>,
    Vec<Vec<u8>>,
)> {
    let bake_target = world_audit::bake_target_name(target)?;
    let mut baked = BTreeMap::new();
    let mut baked_assets = BTreeMap::new();
    let mut bundles = Vec::new();
    let game_manifest = root.join("game/Cargo.toml");

    for (index, (surface, package)) in worlds.iter().enumerate() {
        let dir = world_dirs.get(surface).ok_or_else(|| {
            format!("missing resolved directory for world {package} (surface {surface:?})")
        })?;
        match world_audit::resolve_renderer_policy(dir, package)? {
            WorldRendererPolicy::None => continue,
            WorldRendererPolicy::Baked => {}
        }

        let file = world_audit::shader_bundle_filename(index);
        let dest = crate_dir.join(&file);
        let meta = crate_dir.join(format!("world-{index}.meta.json"));
        let manifest_for_bake = if dir.starts_with(root.join("game")) {
            game_manifest.clone()
        } else {
            dir.join("Cargo.toml")
        };
        let manifest_str = manifest_for_bake.display().to_string();

        let asset_dest = if world_audit::world_requires_assets(dir, package)? {
            let asset_file = world_audit::asset_bundle_filename(index);
            let adest = crate_dir.join(&asset_file);
            let status = Command::new("cargo")
                .args([
                    "run",
                    "--locked",
                    "--manifest-path",
                    &manifest_str,
                    "-p",
                    package,
                    "--example",
                    "bake_shaders",
                    "--",
                    "--bake-assets",
                    &adest.display().to_string(),
                ])
                .env_remove("CARGO_ENCODED_RUSTFLAGS")
                .status()
                .map_err(|e| {
                    format!("failed to spawn bake_shaders --bake-assets for {package}: {e}")
                })?;
            if !status.success() {
                return Err(format!("baking multi-family assets for {package} failed").into());
            }
            let abytes = fs::read(&adest)
                .map_err(|e| format!("cannot read asset bundle {}: {e}", adest.display()))?;
            world_audit::verify_asset_bundle_magic(&abytes, package, &adest)?;
            bundles.push(abytes);
            baked_assets.insert(surface.clone(), asset_file);
            Some(adest)
        } else {
            None
        };

        let mut bake_cmd = Command::new("cargo");
        bake_cmd
            .args([
                "run",
                "--locked",
                "--manifest-path",
                &manifest_str,
                "-p",
                package,
                "--example",
                "bake_shaders",
                "--",
                "--contract",
                bake_target,
                &dest.display().to_string(),
                "--meta",
                &meta.display().to_string(),
            ])
            .env_remove("CARGO_ENCODED_RUSTFLAGS");
        if let Some(adest) = &asset_dest {
            bake_cmd.args(["--assets", &adest.display().to_string()]);
        }
        let bake_status = bake_cmd
            .status()
            .map_err(|e| format!("failed to spawn bake_shaders for {package}: {e}"))?;
        if !bake_status.success() {
            return Err(
                format!("baking Metal shaders for {package} ({bake_target}) failed").into(),
            );
        }

        let mut verify_cmd = Command::new("cargo");
        verify_cmd
            .args([
                "run",
                "--locked",
                "--manifest-path",
                &manifest_str,
                "-p",
                package,
                "--example",
                "bake_shaders",
                "--",
                "--verify",
                bake_target,
                &dest.display().to_string(),
            ])
            .env_remove("CARGO_ENCODED_RUSTFLAGS");
        if let Some(adest) = &asset_dest {
            verify_cmd.args(["--assets", &adest.display().to_string()]);
        }
        let verify_status = verify_cmd
            .status()
            .map_err(|e| format!("failed to spawn bake_shaders --verify for {package}: {e}"))?;
        world_audit::require_verifier_success(
            verify_status.success(),
            package,
            bake_target,
            &dest,
        )?;

        let bytes = fs::read(&dest)
            .map_err(|e| format!("cannot read verified shader bundle {}: {e}", dest.display()))?;
        bundles.push(bytes);
        baked.insert(surface.clone(), file);
    }
    Ok((baked, baked_assets, bundles))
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
#[cfg(test)]
pub(super) fn table_crate(
    root: &Path,
    app_dir: &Path,
    worlds: &BTreeMap<String, String>,
    out: &Path,
) -> Result<PathBuf> {
    table_crate_with_dirs(root, app_dir, worlds, out).map(|(manifest, _)| manifest)
}

fn table_crate_with_dirs(
    root: &Path,
    app_dir: &Path,
    worlds: &BTreeMap<String, String>,
    out: &Path,
) -> Result<(PathBuf, BTreeMap<String, PathBuf>)> {
    let app_manifest = app_dir.join("Cargo.toml");
    let app: toml::Value = if app_manifest.is_file() {
        let text = fs::read_to_string(&app_manifest)
            .map_err(|e| format!("cannot read {}: {e}", app_manifest.display()))?;
        toml::from_str(&text)
            .map_err(|e| format!("cannot parse {}: {e}", app_manifest.display()))?
    } else {
        toml::Value::Table(toml::map::Map::new())
    };
    let game_dir = root.join("game");
    let game_ws: toml::Value = fs::read_to_string(game_dir.join("Cargo.toml"))
        .ok()
        .and_then(|s| toml::from_str(&s).ok())
        .unwrap_or_else(|| toml::Value::Table(toml::map::Map::new()));
    let mut dependencies = toml::map::Map::new();
    let mut world_dirs = BTreeMap::new();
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
    let game_member_dir = |package: &str| -> Option<PathBuf> {
        let members = game_ws.get("workspace")?.get("members")?.as_array()?;
        for rel in members.iter().filter_map(|v| v.as_str()) {
            let candidate = game_dir.join(rel);
            let manifest_path = candidate.join("Cargo.toml");
            let text = fs::read_to_string(&manifest_path).ok()?;
            let doc: toml::Value = toml::from_str(&text).ok()?;
            let name = doc
                .get("package")
                .and_then(|p| p.get("name"))
                .and_then(|n| n.as_str());
            if name == Some(package) {
                return Some(candidate);
            }
        }
        None
    };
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
                .or_else(|| game_member_dir(package))
                .ok_or_else(|| {
                    format!(
                        "worlds.{surface} names {package}, which neither {} nor game/Cargo.toml lists as a path dependency; fix: add {package} with its path to the app's [dependencies] or game/Cargo.toml",
                        app_manifest.display()
                    )
                })?
        };
        world_dirs.insert(surface.clone(), dir.clone());
        let mut dep = toml::map::Map::new();
        dep.insert("path".into(), dir.display().to_string().into());
        dep.insert("default-features".into(), toml::Value::Boolean(false));
        dependencies.insert(package.clone(), toml::Value::Table(dep));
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
    Ok((dir.join("Cargo.toml"), world_dirs))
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

/// Audits the Cargo-reported unstripped staticlib before `ld -r`, prelinks into
/// an `_exact_world_*`-isolated relocatable Mach-O object, verifies exact
/// header-derived exports, and scans object bytes for raw WGSL and development
/// command markers (LLP 1221.000 D3.3, LLP 1225.002 D2-D3).
#[cfg(target_os = "macos")]
fn isolate_symbols(
    archive: &Path,
    target: &str,
    out_dir: &Path,
    verified_bundles: &[Vec<u8>],
    world_dirs: &[PathBuf],
    snapshot_capture: bool,
    two_contacts: bool,
) -> Result<PathBuf> {
    let Some((arch, platform, min_version, sdk_name)) = darwin_platform(target) else {
        return Err(format!("unsupported Darwin platform target: {target}").into());
    };

    // 1. Pre-`ld -r` archive symbol audit (demangled llvm-nm preferred, nm -U fallback).
    let prelink_nm = Command::new("xcrun")
        .args(["llvm-nm", "--defined-only", "--demangle", "--no-llvm-bc"])
        .arg(archive)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .or_else(|| {
            Command::new("xcrun")
                .args(["nm", "-U", "--no-llvm-bc"])
                .arg(archive)
                .output()
                .ok()
        })
        .ok_or_else(|| {
            format!(
                "failed to run xcrun llvm-nm/nm on world archive {}",
                archive.display()
            )
        })?;
    if !prelink_nm.status.success() {
        return Err(format!(
            "pre-link symbol inspection failed on {}: {}",
            archive.display(),
            String::from_utf8_lossy(&prelink_nm.stderr).trim()
        )
        .into());
    }
    world_audit::audit_archive_symbols(&String::from_utf8_lossy(&prelink_nm.stdout))?;

    // 2. Prelink staticlib into isolated relocatable Mach-O object.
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

    // 3. Post-`ld -r` exact header-derived export verification (P15).
    let nm = Command::new("xcrun")
        .args(["nm", "-gU", "--no-llvm-bc"])
        .arg(&isolated)
        .output()
        .map_err(|e| format!("failed to inspect isolated world symbols via xcrun nm: {e}"))?;
    if !nm.status.success() {
        return Err(format!(
            "xcrun nm -gU --no-llvm-bc failed on {}: {}",
            isolated.display(),
            String::from_utf8_lossy(&nm.stderr).trim()
        )
        .into());
    }
    let mut declared = header().to_owned();
    if snapshot_capture {
        declared.push_str(include_str!(
            "../../../world/include/exact_world_snapshot.h"
        ));
    }
    if two_contacts {
        declared.push_str(contact_header());
    }
    let expected = world_audit::expected_world_exports(&declared)?;
    world_audit::verify_isolated_exports(&String::from_utf8_lossy(&nm.stdout), &expected)?;

    // 4. Isolated Mach-O byte scan for raw WGSL and development command markers.
    let obj_bytes = fs::read(&isolated).map_err(|e| {
        format!(
            "cannot read isolated world object {}: {e}",
            isolated.display()
        )
    })?;
    let excluded = world_audit::find_embedded_ranges(&obj_bytes, verified_bundles);
    let owned_markers = world_audit::derive_world_dev_markers(world_dirs);
    let marker_refs: Vec<&str> = owned_markers.iter().map(String::as_str).collect();
    world_audit::audit_object_bytes(&obj_bytes, &excluded, &marker_refs)?;

    Ok(isolated)
}

/// Builds the app's world archive (prelinked to an `_exact_world_*`-isolated
/// relocatable Mach-O object on Darwin per LLP 1221.000 D3.3, LLP 1225.002) for
/// the requested Apple target triple into an isolated target directory under `out_dir`.
pub(super) fn build_archive(
    root: &Path,
    app_dir: &Path,
    worlds: &BTreeMap<String, String>,
    target: &str,
    out_dir: &Path,
) -> Result<PathBuf> {
    build_archive_with_options(root, app_dir, worlds, target, out_dir, false, false)
}

pub(super) fn build_archive_with_options(
    root: &Path,
    app_dir: &Path,
    worlds: &BTreeMap<String, String>,
    target: &str,
    out_dir: &Path,
    debug_info: bool,
    snapshot_capture: bool,
) -> Result<PathBuf> {
    let (manifest, world_dirs) = table_crate_with_dirs(root, app_dir, worlds, out_dir)?;
    let crate_dir = manifest.parent().unwrap();
    let (baked, baked_assets, verified_bundles) =
        bake_and_verify_world_shaders(root, worlds, &world_dirs, target, crate_dir)?;
    if !baked.is_empty() {
        fs::write(
            crate_dir.join("lib.rs"),
            table_source_with_shaders(worlds, &baked, &baked_assets)?,
        )
        .map_err(|e| e.to_string())?;
    }
    let manifest_path = app_dir.join("app.json");
    let two_contacts = if target.contains("apple-ios") && manifest_path.is_file() {
        let bytes = fs::read(&manifest_path)
            .map_err(|e| format!("cannot read {}: {e}", manifest_path.display()))?;
        let json = serde_json::from_slice(&bytes)
            .map_err(|e| format!("cannot parse {}: {e}", manifest_path.display()))?;
        !contact_surfaces(&json, worlds)?.is_empty()
    } else {
        false
    };
    let mut extra_flags = vec!["--cfg=exact_baked_shaders"];
    if snapshot_capture {
        extra_flags.push("--cfg=exact_world_snapshot");
    }
    if two_contacts {
        extra_flags.push("--cfg=exact_game_two_contacts");
    }
    let rustflags = world_audit::merged_encoded_rustflags(
        std::env::var("CARGO_ENCODED_RUSTFLAGS").ok().as_deref(),
        std::env::var("RUSTFLAGS").ok().as_deref(),
        &extra_flags,
    );
    let manifest_str = manifest.display().to_string();
    let mut cargo_args = vec![
        "build".to_owned(),
        "--manifest-path".to_owned(),
        manifest_str,
        "--release".to_owned(),
        "--target".to_owned(),
        target.to_owned(),
        "--message-format=json-render-diagnostics".to_owned(),
    ];
    if debug_info {
        cargo_args.push("--config".to_owned());
        cargo_args.push("profile.release.debug=\"line-tables-only\"".to_owned());
        cargo_args.push("--config".to_owned());
        cargo_args.push("profile.release.strip=false".to_owned());
    }
    let target_sub = if snapshot_capture {
        "world-target-snap"
    } else if debug_info {
        "world-target-dbg"
    } else {
        "world-target"
    };
    let output = Command::new("cargo")
        .args(&cargo_args)
        .env("CARGO_TARGET_DIR", out_dir.join(target_sub))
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
        let dirs: Vec<PathBuf> = world_dirs.values().cloned().collect();
        isolate_symbols(
            &archive,
            target,
            out_dir,
            &verified_bundles,
            &dirs,
            snapshot_capture,
            two_contacts,
        )
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (&verified_bundles, &world_dirs);
        Ok(archive)
    }
}

#[cfg(test)]
#[path = "world_tests.rs"]
mod tests;
