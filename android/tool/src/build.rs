use crate::activity::compile_activity;
use crate::delivery::{self, Delivery};
use crate::ledger::Ledger;
use crate::sdk::{run, Sdk, RUST_TARGET};
use crate::{verify, Product, Result, Sizes, LIBRARY, PAGE, PLAN};
use exact_module_schema::BundleContribution;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{ErrorKind, Write},
    os::unix::fs::PermissionsExt,
    path::{Component, Path, PathBuf},
    process::Command,
};

const DEVELOPMENT_PASSWORD: &str = "exact-android-development";
const HELLO_MANIFEST: &str = "android/hello/Cargo.toml";
const DEVICE_RECIPE: &str = "toolchain/device/release.toml";
const REMAP_WRAPPER: &str = "toolchain/device/remap-rustc";

/// Builds `product`'s signed APK in `directory`, with the contributions of the app's resolved
/// module slices merged into its manifest. Hello's app reaches no module operation, so its
/// callers pass an empty slice and its manifest bytes are unchanged.
pub fn build(product: Product, directory: &Path, modules: &[BundleContribution]) -> Result<Sizes> {
    let app = Path::new("apps/hello/app.contract");
    let workspace = crate::workspace()?;
    let delivery = delivery::inputs(&workspace, product, &app_directory(&workspace, app))?;
    let opted = delivery.is_some();
    let ledger = Ledger::read(include_str!("../../ledger.toml"))?;
    let ceiling = if opted {
        ledger.delivery_ceiling()
    } else {
        ledger.ceiling(product)
    };
    let inputs = Inputs {
        app,
        ceiling,
        delivery,
        modules: modules.to_vec(),
    };
    build_with(product, directory, inputs, move |workspace, sdk, plan| {
        if opted {
            link_hello_with(workspace, sdk, plan, true)
        } else {
            link_hello(workspace, sdk, plan)
        }
    })
}

/// What an APK is built from: Hello's app, compiled into the plan that is both linked and
/// signed, the ceiling the signed bytes stay under, what the app's `delivery.json` adds, and
/// the contributions of the app's resolved module slices, merged into its manifest.
pub(crate) struct Inputs<'a> {
    pub(crate) app: &'a Path,
    pub(crate) ceiling: Sizes,
    pub(crate) delivery: Option<Delivery>,
    pub(crate) modules: Vec<BundleContribution>,
}

fn app_directory(workspace: &Path, app: &Path) -> PathBuf {
    workspace
        .join(app)
        .parent()
        .map_or_else(|| workspace.into(), Path::to_path_buf)
}

/// `link` builds the library for the staged plan it is handed, and returns it with Cargo's
/// messages, which name the plan Hello's build script admitted.
pub(crate) fn build_with(
    product: Product,
    directory: &Path,
    Inputs {
        app,
        ceiling,
        delivery,
        modules,
    }: Inputs,
    link: impl FnOnce(&Path, &Sdk, &Path) -> Result<(PathBuf, String)>,
) -> Result<Sizes> {
    let workspace = crate::workspace()?;
    let directory = output_directory(&workspace, directory)?;
    let sdk = Sdk::resolve(&workspace, matches!(product, Product::Hello))?;
    io(fs::create_dir_all(&directory), "create APK build directory")?;
    let stage = io(
        tempfile::tempdir_in(&directory),
        "create APK staging directory",
    )?;
    let stage = stage.path();
    let java: Vec<_> = delivery.iter().map(|opted| opted.java.clone()).collect();
    compile_activity(&sdk, stage, product, &java, &modules)?;
    let mut files = vec!["classes.dex"];
    if matches!(product, Product::Hello) {
        prepare_hello(&workspace, &sdk, stage, app, delivery.is_some(), link)?;
        files.extend([LIBRARY, PLAN]);
    }
    if let Some(opted) = &delivery {
        io(
            fs::write(stage.join(delivery::ASSET), &opted.bootstrap),
            "store the validated delivery bootstrap",
        )?;
        files.push(delivery::ASSET);
    }
    let signed = sign(&sdk, stage, &files)?;
    let sizes = verify::verify_apk(&sdk, &signed, product, ceiling, delivery.is_some())?;
    io(
        fs::rename(signed, directory.join(product.apk_name())),
        "publish verified APK",
    )?;
    Ok(sizes)
}

/// Stores `files` from the stage in its linked `unsigned.apk`, aligns it, and signs it with a
/// new development key, giving the signed APK.
pub(crate) fn sign(sdk: &Sdk, stage: &Path, files: &[&str]) -> Result<PathBuf> {
    let key = stage.join("development.p12");
    development_key(sdk, &key, "365")?;
    sign_with(sdk, stage, files, &key)
}

/// Stores, aligns and signs as `sign` does, with the development key in `key`.
pub(crate) fn sign_with(sdk: &Sdk, stage: &Path, files: &[&str], key: &Path) -> Result<PathBuf> {
    let unsigned = stage.join("unsigned.apk");
    let aligned = stage.join("aligned.apk");
    let signed = stage.join("signed.apk");
    run(
        sdk.command(&sdk.zip)
            .current_dir(stage)
            .args(["-q", "-0", "-X"])
            .arg(&unsigned)
            .args(files),
        "store the dex, native library and assets in the APK",
    )?;
    run(
        sdk.command(&sdk.zipalign)
            .args(["-P", "16", "4"])
            .arg(&unsigned)
            .arg(&aligned),
        "align APK",
    )?;
    run(
        sdk.command(&sdk.apksigner)
            .args(["sign", "--ks"])
            .arg(key)
            .args([
                "--ks-pass",
                &format!("pass:{DEVELOPMENT_PASSWORD}"),
                "--v1-signing-enabled",
                "false",
                "--v4-signing-enabled",
                "false",
                "--out",
            ])
            .arg(&signed)
            .arg(&aligned),
        "sign APK with the local development key",
    )?;
    Ok(signed)
}

pub(crate) fn output_directory(workspace: &Path, directory: &Path) -> Result<PathBuf> {
    if directory.as_os_str().as_encoded_bytes().starts_with(b"-") {
        return Err(format!(
            "unsupported option {:?} in the APK build directory position; use a directory path",
            directory
        ));
    }
    let resolved = resolve(directory, "resolve APK build directory")?;
    if resolved.starts_with(workspace) && !resolved.starts_with(workspace.join("target")) {
        return Err(format!(
            "APK build directory {} is inside the checkout; use target/ or a directory outside the checkout",
            resolved.display()
        ));
    }
    Ok(resolved)
}

/// `path` made absolute, its `..` taken in order and each part that exists resolved through its
/// links, so two spellings of one file, existing or not, resolve alike.
pub(crate) fn resolve(path: &Path, step: &str) -> Result<PathBuf> {
    let mut resolved = PathBuf::new();
    for component in io(std::path::absolute(path), step)?.components() {
        if component == Component::ParentDir {
            resolved.pop();
            continue;
        }
        resolved.push(component);
        match resolved.symlink_metadata() {
            Ok(_) => resolved = io(resolved.canonicalize(), step)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("{step}: {error}")),
        }
    }
    Ok(resolved)
}

fn prepare_hello(
    workspace: &Path,
    sdk: &Sdk,
    stage: &Path,
    app: &Path,
    delivery: bool,
    link: impl FnOnce(&Path, &Sdk, &Path) -> Result<(PathBuf, String)>,
) -> Result<()> {
    let plan = stage.join(PLAN);
    io(
        fs::create_dir_all(plan.parent().unwrap()),
        "create APK assets directory",
    )?;
    compile_plan(workspace, sdk, app, &plan)?;
    let (linked, messages) = link(workspace, sdk, &plan)?;
    let staged = format!(
        "{:x}",
        Sha256::digest(io(fs::read(&plan), "read the staged Hello plan")?)
    );
    let admitted = admitted_plan(&messages)?;
    if admitted != staged {
        return Err(format!(
            "Hello's library admitted plan {admitted}, but the APK stages plan {staged}; link the staged plan"
        ));
    }
    verify::no_driver(&linked_symbols(sdk, &linked)?)?;
    let library = stage.join(LIBRARY);
    io(
        fs::create_dir_all(library.parent().unwrap()),
        "create native library directory",
    )?;
    run(
        sdk.command(&sdk.strip)
            .args(["--strip-all", "-o"])
            .arg(&library)
            .arg(&linked),
        "strip the Hello release cdylib",
    )?;
    let exports = run(
        sdk.command(&sdk.nm)
            .args(["--dynamic", "--defined-only", "--format=posix"])
            .arg(&library),
        "read stripped release exports",
    )?;
    verify::exports(&exports, delivery)?;
    Ok(())
}

pub(crate) fn compile_plan(workspace: &Path, sdk: &Sdk, source: &Path, plan: &Path) -> Result<()> {
    run(
        cargo(workspace, sdk)
            .args([
                "run", "--locked", "-p", "contract", "--bin", "contract", "--", "build",
            ])
            .arg(source)
            .args(["--target", "android", "-o"])
            .arg(plan),
        "compile the Android release plan",
    )?;
    Ok(())
}

pub(crate) fn cargo(workspace: &Path, sdk: &Sdk) -> Command {
    let rust = sdk.rust.as_ref().expect("a source build resolves Rust");
    let mut command = sdk.command(&rust.cargo);
    command
        .current_dir(workspace)
        .env("RUSTUP_TOOLCHAIN", &rust.channel);
    command
}

pub(crate) fn link_hello(workspace: &Path, sdk: &Sdk, plan: &Path) -> Result<(PathBuf, String)> {
    link_hello_with(workspace, sdk, plan, false)
}

/// `delivery` links the delivery entry points; their verifier's C sources compile with the NDK.
pub(crate) fn link_hello_with(
    workspace: &Path,
    sdk: &Sdk,
    plan: &Path,
    delivery: bool,
) -> Result<(PathBuf, String)> {
    let mut command = staged_hello_command(|| cargo(workspace, sdk), workspace, &sdk.clang, plan)?;
    if delivery {
        command
            .env("CC_aarch64_linux_android", &sdk.clang)
            .env("AR_aarch64_linux_android", &sdk.ar)
            .args(["--features", delivery::FEATURE]);
    }
    export_hello(workspace, Path::new(HELLO_MANIFEST), plan, command)
}

/// The SHA-256 of the plan Hello's build script read, from Cargo's record of its run.
pub(crate) fn admitted_plan(messages: &str) -> Result<String> {
    let rows = messages.lines().filter_map(|line| {
        let row: serde_json::Value = serde_json::from_str(line).ok()?;
        (row["reason"] == "build-script-executed").then_some(row)
    });
    let digests: Vec<String> = rows
        .flat_map(|row| row["env"].as_array().cloned().unwrap_or_default())
        .filter_map(|pair| match pair.as_array()?.as_slice() {
            [name, digest] if name == "EXACT_ANDROID_PLAN_SHA256" => Some(digest.as_str()?.into()),
            _ => None,
        })
        .collect();
    match <[String; 1]>::try_from(digests) {
        Ok([digest]) => Ok(digest),
        Err(_) => Err(
            "Cargo did not report the one plan Hello's build script admitted; link Hello with exact-android-tool"
                .into(),
        ),
    }
}

pub(crate) fn staged_hello_command(
    cargo: impl Fn() -> Command,
    workspace: &Path,
    clang: &Path,
    plan: &Path,
) -> Result<Command> {
    let bytes = io(fs::read(plan), "read the compiled Hello plan")?;
    let cache = link_cache(cargo())?;
    let cached = link_input(&cache, "hello-plan", &bytes, 0o444)?;
    hello_link_command(cargo, workspace, &cache, clang, &cached)
}

pub(crate) fn link_cache(mut cargo: Command) -> Result<PathBuf> {
    #[derive(serde::Deserialize)]
    struct Metadata {
        target_directory: PathBuf,
    }
    let output = run(
        cargo.args(["metadata", "--locked", "--no-deps", "--format-version", "1"]),
        "resolve Hello's Cargo target directory",
    )?;
    let metadata: Metadata = serde_json::from_str(&output)
        .map_err(|error| format!("read Hello's Cargo target directory: {error}"))?;
    Ok(metadata.target_directory.join("android-link-inputs"))
}

fn link_input(directory: &Path, name: &str, bytes: &[u8], mode: u32) -> Result<PathBuf> {
    let path = directory.join(format!("{name}-{:x}", Sha256::digest(bytes)));
    let publish = || -> std::io::Result<()> {
        fs::create_dir_all(directory)?;
        let mut pending = tempfile::NamedTempFile::new_in(directory)?;
        pending.write_all(bytes)?;
        pending
            .as_file()
            .set_permissions(fs::Permissions::from_mode(mode))?;
        match pending.persist_noclobber(&path) {
            Ok(_) => Ok(()),
            Err(error) if error.error.kind() == ErrorKind::AlreadyExists => Ok(()),
            Err(error) => Err(error.error),
        }
    };
    if !io(path.try_exists(), "check the Android link input cache")? {
        io(publish(), "publish the Android link input")?;
    }
    let metadata = io(
        fs::symlink_metadata(&path),
        "check the published Android link input",
    )?;
    if !metadata.is_file()
        || metadata.permissions().mode() & 0o777 != mode
        || io(fs::read(&path), "read the published Android link input")? != bytes
    {
        return Err(format!(
            "invalid Android link input {}; remove it and rebuild",
            path.display()
        ));
    }
    Ok(path)
}

/// Links with `command` and keeps the library Cargo reports for `manifest`.
pub(crate) fn export_hello(
    workspace: &Path,
    manifest: &Path,
    plan: &Path,
    mut command: Command,
) -> Result<(PathBuf, String)> {
    let stage = plan.parent().unwrap();
    let artifacts = io(
        tempfile::tempdir_in(stage),
        "create private Hello artifact directory",
    )?;
    let messages = run(
        command.arg("--artifact-dir").arg(artifacts.path()),
        "link the Hello release cdylib",
    )?;
    let library = artifacts.path().join(
        hello_artifact(workspace, manifest, &messages)?
            .file_name()
            .unwrap(),
    );
    // Cargo exports this copy while it still holds the shared target lock.
    let output = io(
        tempfile::NamedTempFile::with_suffix_in(".so", stage),
        "stage the exported Hello cdylib",
    )?;
    io(
        fs::copy(library, output.path()),
        "retain the exported Hello cdylib",
    )?;
    output
        .keep()
        .map(|(_, path)| (path, messages))
        .map_err(|error| error.to_string())
}

pub(crate) fn hello_link_command(
    cargo: impl Fn() -> Command,
    workspace: &Path,
    cache: &Path,
    clang: &Path,
    plan: &Path,
) -> Result<Command> {
    #[derive(serde::Deserialize)]
    struct Release {
        build: Build,
    }
    #[derive(serde::Deserialize)]
    struct Build {
        rustflags: Vec<String>,
    }
    let input = io(
        fs::read_to_string(workspace.join(DEVICE_RECIPE)),
        "read the shared device recipe",
    )?;
    let release: Release = toml::from_str(&input)
        .map_err(|error| format!("read the shared device Rust flags: {error}"))?;
    let bytes = io(
        fs::read(workspace.join(REMAP_WRAPPER)),
        "read the device remapping wrapper",
    )?;
    let root = workspace
        .to_str()
        .ok_or("device checkout path is not UTF-8")?;
    let body = bytes
        .strip_prefix(b"#!/bin/sh\n")
        .ok_or("device wrapper must start with #!/bin/sh")?;
    let prelude = format!(
        "#!/bin/sh\nEXACT_REMAP_ROOT='{}'\n",
        root.replace('\'', "'\\''")
    );
    let wrapper = link_input(
        cache,
        "remap-rustc",
        &[prelude.as_bytes(), body].concat(),
        0o555,
    )?;
    let wrapper_name = wrapper.file_name().unwrap().to_str().unwrap();
    let config_path = |path: &Path| {
        path.to_str()
            .map(|path| toml::Value::String(path.into()))
            .ok_or_else(|| format!("Cargo config path is not UTF-8: {}", path.display()))
    };
    let wrapper_config = format!("build.rustc-wrapper={}", config_path(&wrapper)?);
    let mut flags = release.build.rustflags;
    flags.extend([
        // Cargo tracks these flags but only tracks the wrapper by path.
        format!("--remap-path-prefix=/exact-wrapper/{wrapper_name}=/exact-wrapper/{wrapper_name}"),
        "-Cforce-unwind-tables=no".into(),
        format!(
            "-Clink-arg=-Wl,--gc-sections,--pack-dyn-relocs=android+relr,-z,max-page-size={PAGE}"
        ),
    ]);
    let mut command = cargo();
    command
        .env("RUSTC_WRAPPER", wrapper)
        // An empty value also overrides Cargo config, which would nest the two wrappers.
        .env("RUSTC_WORKSPACE_WRAPPER", "")
        .env("EXACT_ANDROID_PLAN", plan)
        // This takes precedence over both inherited flags and target-specific Cargo config.
        .env("CARGO_ENCODED_RUSTFLAGS", flags.join("\x1f"))
        .env("CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER", clang)
        .env("RUSTC_BOOTSTRAP", "1")
        .args(hello_link_args())
        .args(["--config", &wrapper_config]);
    if cargo_forces_plan(cargo())? {
        // Cargo merges table keys only into a table. A scalar uses the child environment.
        command.args([
            &format!(
                "--config=env.EXACT_ANDROID_PLAN.value={}",
                config_path(plan)?
            ),
            "--config=env.EXACT_ANDROID_PLAN.force=true",
            "--config=env.EXACT_ANDROID_PLAN.relative=false",
        ]);
    }
    Ok(command)
}

/// Whether Cargo's resolved `[env]` table forces the Hello plan. The whole resolved
/// configuration is read as data, so an absent table or key reads as unforced, no key of the
/// checkout's is shadowed, and Cargo's warnings never decide the answer.
pub(crate) fn cargo_forces_plan(mut cargo: Command) -> Result<bool> {
    let output = io(
        cargo
            .env("RUSTC_BOOTSTRAP", "1")
            .args(["config", "get", "--format=json", "-Zunstable-options"])
            .output(),
        "read Cargo's Hello plan setting",
    )?;
    if !output.status.success() {
        return Err(format!(
            "read Cargo's Hello plan setting: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    // Other configuration values stay out of the diagnostic.
    let config: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("read Cargo's Hello plan setting as JSON: {error}"))?;
    let setting = match config.get("env") {
        None => None,
        Some(serde_json::Value::Object(table)) => table.get("EXACT_ANDROID_PLAN"),
        Some(_) => return Err("Cargo's [env] is not a table; fix its config".into()),
    };
    match setting {
        None | Some(serde_json::Value::String(_)) => Ok(false),
        Some(serde_json::Value::Object(setting)) => Ok(setting.get("force") == Some(&true.into())),
        Some(_) => {
            Err("Cargo's EXACT_ANDROID_PLAN is neither a string nor a table; fix its config".into())
        }
    }
}

pub(crate) fn linked_symbols(sdk: &Sdk, library: &Path) -> Result<String> {
    run(
        sdk.command(&sdk.nm)
            .args(["--defined-only", "--demangle"])
            .arg(library),
        "read linked symbols before stripping",
    )
}

pub(crate) fn hello_link_args() -> Vec<String> {
    [
        "build",
        "--message-format=json",
        "--locked",
        "--release",
        "--target",
        RUST_TARGET,
        "-p",
        "exact-android-hello",
        "--lib",
        "--config",
        DEVICE_RECIPE,
        "-Zbuild-std=std,panic_abort",
        "-Zbuild-std-features=optimize_for_size",
        "-Zunstable-options",
    ]
    .map(str::to_owned)
    .into()
}

pub(crate) fn hello_artifact(
    workspace: &Path,
    manifest: impl AsRef<Path>,
    messages: &str,
) -> Result<PathBuf> {
    let manifest = workspace.join(manifest);
    let mut paths = Vec::new();
    for line in messages.lines() {
        let message: serde_json::Value = serde_json::from_str(line)
            .map_err(|error| format!("read Cargo's Hello artifact messages: {error}"))?;
        if message["reason"] != "compiler-artifact"
            || message["target"]["name"] != "hello_android"
            || message["manifest_path"].as_str().map(Path::new) != Some(&manifest)
        {
            continue;
        }
        paths.extend(
            message["filenames"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|file| file.as_str().map(Path::new))
                .filter(|file| {
                    file.is_absolute() && file.file_name() == Some("libhello_android.so".as_ref())
                })
                .map(Path::to_path_buf),
        );
    }
    match paths.as_slice() {
        [library] => Ok(library.clone()),
        _ => Err(
            "Cargo did not report exactly one Hello cdylib; build exact-android-hello for Android"
                .into(),
        ),
    }
}

/// Makes a development key valid for `days` in the keystore `key`.
pub(crate) fn development_key(sdk: &Sdk, key: &Path, days: &str) -> Result<()> {
    run(
        sdk.command(&sdk.keytool)
            .arg("-genkeypair")
            .arg("-keystore")
            .arg(key)
            .args([
                "-storepass",
                DEVELOPMENT_PASSWORD,
                "-alias",
                "development",
                "-keyalg",
                "RSA",
                "-validity",
                days,
                "-dname",
                "CN=Exact Android Development",
            ]),
        "create local development key",
    )?;
    Ok(())
}

pub(crate) fn io<T>(result: std::io::Result<T>, step: &str) -> Result<T> {
    result.map_err(|error| format!("{step}: {error}"))
}
