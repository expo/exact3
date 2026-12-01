use super::*;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

#[path = "catalogue_audit.rs"]
mod audit;
use audit::check_compiler_inputs;

#[path = "catalogue_inputs.rs"]
mod inputs;

#[path = "catalogue_recipe_runner.rs"]
mod recipe_runner;

pub(super) fn declared_build_environment(name: &str) -> bool {
    inputs::declared_build_environment(name)
}

#[path = "catalogue_store.rs"]
mod store;

const SKELIOS: &str = "target/skelios";
const RELEASE_CONFIG: &str = "apple/tool/release.toml";
const PRIVATE_STAMP: &str = "private";

pub(super) fn root_manifest_input(bytes: &[u8]) -> Result<String> {
    let text = std::str::from_utf8(bytes)
        .map_err(|error| format!("read root Cargo.toml as UTF-8: {error}; fix Cargo.toml"))?;
    let mut manifest: toml::Table = text
        .parse()
        .map_err(|error| format!("parse root Cargo.toml: {error}; fix Cargo.toml"))?;
    if let Some(workspace) = manifest
        .get_mut("workspace")
        .and_then(toml::Value::as_table_mut)
    {
        for key in ["members", "exclude", "default-members"] {
            workspace.remove(key);
        }
    }
    toml::to_string(&manifest).map_err(|error| {
        format!("serialize root Cargo.toml for the Apple build key: {error}").into()
    })
}

#[cfg(test)]
fn fixture_directory(name: &str) -> PathBuf {
    let target = std::env::var_os("CARGO_TARGET_DIR").unwrap_or_else(|| "target".into());
    root()
        .join(target)
        .join(format!("{name}-{}", std::process::id()))
}

pub(super) fn target(simulator: bool) -> &'static str {
    if simulator {
        "aarch64-apple-ios-sim"
    } else {
        "aarch64-apple-ios"
    }
}

fn names(simulator: bool) -> (&'static str, &'static str, &'static str) {
    if simulator {
        ("simulator", "iphonesimulator", "cache:apple-simulator")
    } else {
        ("device", "iphoneos", "cache:apple-device")
    }
}

pub(super) fn declared(name: &str) -> bool {
    std::env::var("EXACT_HOURLY_PREBUILT")
        .is_ok_and(|names| names.split_whitespace().any(|candidate| candidate == name))
}

fn directory(simulator: bool, key: &str) -> PathBuf {
    root()
        .join(SKELIOS)
        .join("published")
        .join(names(simulator).0)
        .join(key)
}

fn verify(directory: &Path, simulator: bool, expected: &str) -> Result<()> {
    if directory.symlink_metadata().is_ok_and(|meta| meta.is_dir())
        && fs::read_to_string(directory.join("stamp")).as_deref().ok() == Some(expected)
    {
        return Ok(());
    }
    let platform = names(simulator).0;
    Err(Failure::environment(format!(
        "{platform} catalogue for inputs {expected} was not published or has a stale stamp; run exact-apple-tool prebuild {platform}"
    )))
}

struct Entry {
    args: Vec<String>,
    archive: PathBuf,
    key: String,
}

impl Entry {
    fn recipe_directory(&self) -> Result<&std::ffi::OsStr> {
        let directory =
            flag(&self.args, "--target-dir").ok_or("archive recipe lacks its directory")?;
        Path::new(directory)
            .file_name()
            .ok_or_else(|| "archive recipe lacks its name".into())
    }
}

struct Catalogue {
    entries: Vec<Entry>,
    key: String,
    directory: PathBuf,
    scratch: PathBuf,
    inputs: inputs::Inputs,
}

impl Catalogue {
    fn load(simulator: bool) -> Result<Self> {
        Self::load_with(simulator, |path| fs::read(path))
    }

    fn load_with(
        simulator: bool,
        read: impl Fn(&Path) -> std::io::Result<Vec<u8>>,
    ) -> Result<Self> {
        Self::load_recipes(simulator, super::archive_recipes(simulator), read)
    }

    fn load_recipes(
        simulator: bool,
        recipes: Vec<Vec<String>>,
        read: impl Fn(&Path) -> std::io::Result<Vec<u8>>,
    ) -> Result<Self> {
        let packages = recipes
            .iter()
            .map(|args| package(args))
            .collect::<Result<BTreeSet<_>>>()?;
        let targets = recipes
            .iter()
            .map(|args| recipe_target(args))
            .collect::<Result<BTreeSet<_>>>()?;
        let inputs = inputs::Inputs::load(names(simulator).1, &packages, &targets, &recipes, read)?;
        let mut hash = Sha256::new();
        inputs::frame(&mut hash, b"apple-catalogue-v1");
        let entries = recipes
            .into_iter()
            .map(|args| {
                let archive = archive_path(&args)?;
                let key = inputs.key(package(&args)?, recipe_target(&args)?, &args);
                inputs::frame(&mut hash, key.as_bytes());
                Ok(Entry { args, archive, key })
            })
            .collect::<Result<Vec<_>>>()?;
        let key = format!("{:x}", hash.finalize());
        let directory = directory(simulator, &key);
        Ok(Self {
            entries,
            key,
            directory,
            scratch: Path::new(SKELIOS)
                .join("catalogue-build")
                .join(names(simulator).0),
            inputs,
        })
    }

    fn read(&self, simulator: bool) -> Result<PathBuf> {
        if let Some(reason) = self.inputs.bypass {
            return Err(Failure::environment(format!(
                "{} catalogue inputs are unkeyable ({reason}); prepare and link in one build",
                names(simulator).0
            )));
        }
        verify(&self.directory, simulator, &self.key)?;
        self.inputs.snapshot.verify()?;
        Ok(self.directory.clone())
    }
}

/// Under the hourly tier a catalogue is read by a unit that declares it and by its own
/// publisher, which checks what it has just published.
fn reads(publishes: Option<&str>, declared: bool, resource: &str) -> bool {
    declared || publishes.is_none_or(|name| name == resource)
}

fn tier_prebuilt(simulator: bool) -> Option<PathBuf> {
    // The hourly tier allocates a products directory per row under its run directory.
    let products = PathBuf::from(std::env::var_os("EXACT_HOURLY_PRODUCTS")?);
    let run = products.parent()?.parent()?;
    products
        .is_absolute()
        .then(|| run.join(format!("prebuilt-apple-{}", names(simulator).0)))
}

fn private_prebuilt(directory: &Path) -> Result<Option<PathBuf>> {
    match directory.symlink_metadata() {
        Ok(meta)
            if meta.is_dir()
                && fs::read_to_string(directory.join("stamp")).as_deref().ok()
                    == Some(PRIVATE_STAMP) =>
        {
            Ok(Some(directory.to_path_buf()))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        _ => Err(Failure::environment(format!(
            "invalid private Apple catalogue {}; rerun its publisher",
            directory.display()
        ))),
    }
}

pub(super) fn read(simulator: bool) -> Result<PathBuf> {
    let (platform, _, resource) = names(simulator);
    let publishes = std::env::var("EXACT_HOURLY_PUBLISHES").ok();
    let declared = declared(resource);
    if !reads(publishes.as_deref(), declared, resource) {
        return Err(Failure::environment(format!(
            "{platform} catalogue reader has no {resource} prerequisite; declare it in prebuilt"
        )));
    }
    if declared || publishes.as_deref() == Some(resource) {
        if let Some(directory) = tier_prebuilt(simulator) {
            if let Some(publication) = private_prebuilt(&directory)? {
                return Ok(publication);
            }
        }
    }
    Catalogue::load(simulator)?.read(simulator)
}

pub(super) fn prepare(simulator: bool) -> Result<PathBuf> {
    let (_, _, resource) = names(simulator);
    let publishes = std::env::var("EXACT_HOURLY_PUBLISHES").ok();
    if declared(resource) || publishes.as_deref().is_some_and(|name| name != resource) {
        return read(simulator);
    }
    let private = (publishes.as_deref() == Some(resource))
        .then(|| tier_prebuilt(simulator))
        .flatten();
    publish(
        simulator,
        Catalogue::load(simulator)?,
        private.as_deref(),
        store::Store::machine,
    )
}

fn publish(
    simulator: bool,
    catalogue: Catalogue,
    handed_to: Option<&Path>,
    open_store: impl FnOnce() -> Result<store::Store>,
) -> Result<PathBuf> {
    let loader = catalogue.inputs.loader.clone();
    publish_with_compiler(
        simulator,
        catalogue,
        handed_to,
        open_store,
        None,
        |args, jobs| compile_archive(args, &loader, Some(jobs)),
    )
}

fn publish_with_compiler(
    simulator: bool,
    catalogue: Catalogue,
    handed_to: Option<&Path>,
    open_store: impl FnOnce() -> Result<store::Store>,
    jobs: Option<usize>,
    compile: impl Fn(&mut Vec<String>, usize) -> Result<String> + Sync,
) -> Result<PathBuf> {
    let (platform, _, _) = names(simulator);
    let parent = catalogue.directory.parent().unwrap();
    let publish = || -> std::io::Result<_> {
        fs::create_dir_all(parent)?;
        store::lock(&parent.join("publish.lock"))
    };
    let _lock =
        publish().map_err(|error| format!("lock {platform} catalogue publication: {error}"))?;
    if catalogue.inputs.bypass.is_none() && catalogue.directory.exists() {
        return catalogue.read(simulator);
    }
    let jobs = jobs.map_or_else(recipe_runner::job_limit, Ok)?;
    let mut private = catalogue.inputs.bypass.is_some();
    let store = if let Some(reason) = catalogue.inputs.bypass {
        eprintln!("Apple catalogue store bypassed: {reason}; using local builds");
        None
    } else {
        open_store()
            .inspect_err(|error| {
                eprintln!("Apple catalogue store is unavailable: {error}; using local builds")
            })
            .ok()
    };
    let pending = catalogue.directory.with_extension("building");
    store::remove_if_present(&pending).map_err(|e| e.to_string())?;
    fs::create_dir(&pending).map_err(|e| e.to_string())?;
    let _cleanup = prebuilt::Building(pending.clone());
    let scratch = &catalogue.scratch;
    // Cargo uses source mtimes for freshness. A catalogue with any changed inputs
    // needs its own intermediates, including when only some of those inputs are backdated.
    let generation = scratch.join(&catalogue.key);
    let workspace = root();
    let absolute = workspace.join(&generation);
    store::remove_if_present(&absolute)
        .map_err(|error| format!("reset Apple catalogue intermediates: {error}"))?;
    let _scratch_cleanup = prebuilt::Building(absolute);
    let store_publication = store
        .as_ref()
        .map(|store| store.publication(&catalogue.key));
    let outcomes = recipe_runner::run(&catalogue.entries, jobs, |entry, jobs| {
        let relative = entry
            .archive
            .strip_prefix(root().join(SKELIOS))
            .map_err(|e| e.to_string())?;
        let copy = pending.join(relative);
        fs::create_dir_all(copy.parent().unwrap()).map_err(|e| e.to_string())?;
        let mut unkeyable = false;
        let build = || {
            eprintln!("Apple {platform} catalogue builds {}", relative.display());
            let mut args = entry.args.clone();
            let directory = args
                .windows(2)
                .position(|pair| pair[0] == "--target-dir")
                .ok_or("archive recipe lacks its directory")?
                + 1;
            args[directory] = generation
                .join(entry.recipe_directory()?)
                .display()
                .to_string();
            if catalogue.inputs.bypass.is_some() {
                let private = args[directory].clone();
                force_build_directory(&mut args, &private);
            }
            let output = compile(&mut args, jobs)?;
            if catalogue.inputs.bypass.is_none() {
                let package = package(&args)?;
                let dir = workspace.join(&args[directory]);
                #[cfg(debug_assertions)]
                let started = std::time::Instant::now();
                let checked = check_compiler_inputs(&output, &workspace, &dir, |path| {
                    catalogue.inputs.covers(package, path)
                });
                #[cfg(debug_assertions)]
                if std::env::var_os("EXACT_TEST_CATALOGUE_AUDIT").is_some() {
                    eprintln!(
                        "Apple {package} dependency audit: {:?}; {:?}",
                        started.elapsed(),
                        checked
                    );
                }
                if let Err(error) = checked {
                    unkeyable = true;
                    eprintln!(
                        "Apple catalogue archive {} stays local: {error}",
                        relative.display()
                    );
                }
            }
            archive_path(&args)
        };
        let hit = if let Some(store) = &store_publication {
            let hit = store.restore(&entry.key, &copy, build)?;
            if !hit && !unkeyable {
                #[cfg(debug_assertions)]
                let started = std::time::Instant::now();
                catalogue
                    .inputs
                    .verify_archive(package(&entry.args)?, recipe_target(&entry.args)?)?;
                #[cfg(debug_assertions)]
                if std::env::var_os("EXACT_TEST_CATALOGUE_AUDIT").is_some() {
                    eprintln!("Apple archive input verification: {:?}", started.elapsed());
                }
                store.commit(&entry.key, &copy)?;
            }
            hit
        } else {
            store::build_into(&copy, build)?;
            false
        };
        Ok((hit, unkeyable))
    })?;
    let hits = outcomes.iter().filter(|(hit, _)| *hit).count();
    private |= outcomes.iter().any(|(_, unkeyable)| *unkeyable);
    // The catalogue stamp covers the whole input set, including restored archives.
    #[cfg(debug_assertions)]
    let started = std::time::Instant::now();
    catalogue.inputs.snapshot.verify()?;
    #[cfg(debug_assertions)]
    if std::env::var_os("EXACT_TEST_CATALOGUE_AUDIT").is_some() {
        eprintln!(
            "Apple catalogue input verification: {:?}",
            started.elapsed()
        );
    }
    let publication = if private {
        match handed_to {
            Some(path) => path.to_path_buf(),
            None => {
                let time = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_err(|error| error.to_string())?
                    .as_nanos();
                catalogue
                    .directory
                    .with_extension(format!("private-{time}-{}", std::process::id()))
            }
        }
    } else {
        catalogue.directory.clone()
    };
    let stamp = if private {
        PRIVATE_STAMP
    } else {
        &catalogue.key
    };
    fs::write(pending.join("stamp"), stamp).map_err(|error| error.to_string())?;
    store::activate_catalogue(&pending, &publication)?;
    if let Ok(directories) = root().join(scratch).read_dir() {
        for directory in directories.flatten() {
            if directory.file_name() != catalogue.key.as_str() {
                if let Err(error) = store::remove_if_present(&directory.path()) {
                    eprintln!("cannot remove old Apple catalogue intermediates: {error}");
                }
            }
        }
    }
    eprintln!(
        "Apple {platform} catalogue restored {hits}/{} archives",
        catalogue.entries.len()
    );
    Ok(publication)
}

fn cargo_options_end(args: &[String]) -> usize {
    args.iter()
        .position(|arg| arg == "--")
        .unwrap_or(args.len())
}

fn force_build_directory(args: &mut Vec<String>, directory: &str) {
    let config = format!("build.build-dir={}", toml::Value::String(directory.into()));
    let position = cargo_options_end(args);
    args.splice(position..position, strings(&["--config", &config]));
}

fn compile_archive(
    args: &mut Vec<String>,
    loader: &[PathBuf],
    jobs: Option<usize>,
) -> Result<String> {
    let archive = archive_path(args)?;
    let position = cargo_options_end(args);
    args.insert(position, "--message-format=json".into());
    let run =
        |args: &[String]| run_catalogue_command(recipe_runner::cargo(jobs), "cargo", args, loader);
    let output = run(args)?;
    match archive_fresh(&archive, &output) {
        Some(false) => return Ok(output),
        None => return Err("Cargo did not report the selected Apple archive".into()),
        Some(true) => {}
    }
    // Cargo can report an old object as fresh when its changed source has an older
    // mtime. On a key miss an already-fresh archive cannot establish these inputs.
    let target =
        root().join(flag(args, "--target-dir").ok_or("archive recipe lacks its directory")?);
    store::remove_if_present(&target)
        .map_err(|error| format!("reset fresh Apple archive after a key miss: {error}"))?;
    let output = run(args)?;
    if archive_fresh(&archive, &output) != Some(false) {
        return Err("Cargo did not compile the selected Apple archive in a clean directory".into());
    }
    Ok(output)
}

fn run_catalogue_tool(program: &str, args: &[String], paths: &[PathBuf]) -> Result<String> {
    run_catalogue_command(tool_command(program), program, args, paths)
}

fn run_catalogue_command(
    mut command: std::process::Command,
    program: &str,
    args: &[String],
    paths: &[PathBuf],
) -> Result<String> {
    command.current_dir(root()).args(args);
    if paths.is_empty() {
        command.env_remove(inputs::LOADER);
    } else {
        command.env(
            inputs::LOADER,
            std::env::join_paths(paths).map_err(|e| e.to_string())?,
        );
    }
    let output = command.output().map_err(|error| {
        Failure::environment(format!(
            "cannot start {program}: {error}; check the pinned toolchain"
        ))
    })?;
    if !output.status.success() {
        return Err(Failure::Internal(format!(
            "{program} {} refused ({}):\n{}\n{}",
            args.join(" "),
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().into())
}

fn cargo_messages(output: &str) -> impl Iterator<Item = serde_json::Value> + '_ {
    output
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
}

pub(super) fn compile_resident(args: &mut Vec<String>) -> Result<bool> {
    let archive = archive_path(args)?;
    args.push("--message-format=json".into());
    archive_fresh(&archive, &run("cargo", args)?).ok_or_else(|| {
        "Cargo did not report the selected resident archive; rebuild the iOS catalogue".into()
    })
}

fn archive_fresh(archive: &Path, output: &str) -> Option<bool> {
    cargo_messages(output)
        .find(|message| {
            message["reason"] == "compiler-artifact"
                && message["filenames"].as_array().is_some_and(|names| {
                    names
                        .iter()
                        .any(|name| name.as_str().map(Path::new) == Some(archive))
                })
        })
        .and_then(|message| message["fresh"].as_bool())
}

fn flag<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.windows(2)
        .find(|pair| pair[0] == name)
        .map(|pair| pair[1].as_str())
}

fn recipe_configs(args: &[String]) -> impl Iterator<Item = &str> {
    args[..cargo_options_end(args)]
        .iter()
        .enumerate()
        .filter_map(|(index, arg)| {
            if arg == "--config" {
                args.get(index + 1).map(String::as_str)
            } else {
                arg.strip_prefix("--config=")
            }
        })
}

fn package(args: &[String]) -> Result<&str> {
    flag(args, "-p").ok_or_else(|| "archive recipe lacks its package".into())
}

fn recipe_target(args: &[String]) -> Result<&str> {
    flag(args, "--target").ok_or_else(|| "archive recipe lacks its target".into())
}

fn archive_path(args: &[String]) -> Result<PathBuf> {
    let package = package(args)?.replace('-', "_");
    let directory = flag(args, "--target-dir").ok_or("archive recipe lacks its directory")?;
    let target = recipe_target(args)?;
    Ok(root()
        .join(directory)
        .join(target)
        .join("release")
        .join(format!("lib{package}.a")))
}

#[cfg(test)]
#[path = "catalogue_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "catalogue_publication_tests.rs"]
mod publication_tests;
