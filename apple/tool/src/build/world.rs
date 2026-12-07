use super::*;
use std::collections::BTreeMap;
use std::process::Command;

pub(super) fn header() -> &'static str {
    include_str!("../../../world/include/exact_world.h")
}

pub(super) fn swift_source(root: &Path) -> PathBuf {
    root.join("apple/world/swift/WorldView.swift")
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
    let mut rows = String::new();
    for (surface, package) in worlds {
        let krate = crate_name(package).ok_or_else(|| {
            format!("worlds.{surface} names {package}, which is no Rust package name; fix: name the world's Cargo package")
        })?;
        rows.push_str(&format!("    {surface:?} => {krate}::{ENTRY},\n"));
    }
    Ok(format!(
        "//! The app's world table, written by the Apple build from its `worlds`.\nexact_apple_world::world_table! {{\n{rows}}}\n"
    ))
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
        panic = "abort"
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
    // packages resolve offline; fall back to the world unit's lockfile.
    let lock = [
        app_dir.join("Cargo.lock"),
        root.join("apple/world/Cargo.lock"),
    ]
    .into_iter()
    .find(|p| p.is_file());
    if let Some(lock) = lock {
        if !dir.join("Cargo.lock").exists() {
            fs::copy(&lock, dir.join("Cargo.lock")).map_err(|e| e.to_string())?;
        }
    }
    Ok(dir.join("Cargo.toml"))
}

/// Builds the app's world archive, its world table's `staticlib`, for the
/// requested Apple target triple into an isolated target directory under
/// `out_dir` (never touching shared `target/`).
pub(super) fn build_archive(
    root: &Path,
    app_dir: &Path,
    worlds: &BTreeMap<String, String>,
    target: &str,
    out_dir: &Path,
) -> Result<PathBuf> {
    let manifest = table_crate(root, app_dir, worlds, out_dir)?;
    let output = Command::new("cargo")
        .args([
            "build",
            "--manifest-path",
            &manifest.display().to_string(),
            "--release",
            "--target",
            target,
            "--message-format=json",
        ])
        .env("CARGO_TARGET_DIR", out_dir.join("world-target"))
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
    String::from_utf8_lossy(&output.stdout)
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
        .ok_or_else(|| "Cargo did not report the world archive".into())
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
    /// `Cargo.toml` (`LLP 1219.000` D2.2).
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
        let _ = fs::remove_dir_all(&out);
        assert_eq!(dependencies, want);
        assert!(
            source.contains(r#"    "world" => chronobounce::apple_world,"#),
            "{source}"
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
    use exact_apple_world::ffi::{exact_world_close, exact_world_take_record};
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
        assert!(null_handle.is_null(), "undeclared surface must be refused");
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
}
