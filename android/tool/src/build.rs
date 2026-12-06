use crate::activity::compile_activity;
use crate::ledger::Ledger;
use crate::sdk::{run, Sdk, RUST_TARGET};
use crate::{verify, Product, Result, Sizes, LIBRARY, PAGE, PLAN};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    path::{Component, Path, PathBuf},
};

const DEVELOPMENT_PASSWORD: &str = "exact-android-development";

pub(crate) fn build(product: Product, directory: &Path) -> Result<Sizes> {
    package_apk(product, directory, |workspace, sdk, stage| {
        prepare_hello(workspace, sdk, stage)
    })
}

/// Package and sign an Android APK directly from a verified prebuilt pack and compiled plan
/// bytes, invoking only Android SDK tools (zero `cargo` or `rustc`; LLP 1210.007 D3).
pub fn build_from_prebuilt_pack(
    pack_dir: &Path,
    plan_bytes: &[u8],
    product: Product,
    directory: &Path,
) -> Result<Sizes> {
    package_apk(product, directory, |_workspace, _sdk, stage| {
        stage_prebuilt_pack(pack_dir, plan_bytes, stage)
    })
}

fn package_apk(
    product: Product,
    directory: &Path,
    prepare: impl FnOnce(&Path, &Sdk, &Path) -> Result<()>,
) -> Result<Sizes> {
    let workspace = crate::workspace()?;
    let directory = output_directory(&workspace, directory)?;
    let sdk = Sdk::resolve(&workspace)?;
    let ceiling = Ledger::read(include_str!("../../ledger.toml"))?.ceiling(product);
    io(fs::create_dir_all(&directory), "create APK build directory")?;
    let stage = io(
        tempfile::tempdir_in(&directory),
        "create APK staging directory",
    )?;
    let stage = stage.path();
    compile_activity(&workspace, &sdk, stage, product)?;
    let mut files = vec!["classes.dex"];
    if matches!(product, Product::Hello) {
        prepare(&workspace, &sdk, stage)?;
        files.extend([LIBRARY, PLAN]);
    }
    let unsigned = stage.join("unsigned.apk");
    let aligned = stage.join("aligned.apk");
    let signed = stage.join("signed.apk");
    run(
        sdk.command(&sdk.zip)
            .current_dir(stage)
            .args(["-q", "-0", "-X"])
            .arg(&unsigned)
            .args(files),
        "store dex, native library and plan in the APK",
    )?;
    run(
        sdk.command(&sdk.zipalign)
            .args(["-P", "16", "4"])
            .arg(&unsigned)
            .arg(&aligned),
        "align APK",
    )?;
    let key = stage.join("development.p12");
    development_key(&sdk, &key)?;
    run(
        sdk.command(&sdk.apksigner)
            .args(["sign", "--ks"])
            .arg(&key)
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
    let sizes = verify::verify_apk(&sdk, &signed, product, ceiling)?;
    io(
        fs::rename(signed, directory.join(product.apk_name())),
        "publish verified APK",
    )?;
    Ok(sizes)
}

fn output_directory(workspace: &Path, directory: &Path) -> Result<PathBuf> {
    if directory.as_os_str().as_encoded_bytes().starts_with(b"-") {
        return Err(format!(
            "unsupported option {:?} in the APK build directory position; use a directory path",
            directory
        ));
    }
    let absolute = io(
        std::path::absolute(directory),
        "resolve APK build directory",
    )?;
    let mut resolved = PathBuf::new();
    for component in absolute.components() {
        if component == Component::ParentDir {
            resolved.pop();
            continue;
        }
        resolved.push(component);
        match resolved.symlink_metadata() {
            Ok(_) => resolved = io(resolved.canonicalize(), "resolve APK build directory")?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("resolve APK build directory: {error}")),
        }
    }
    if resolved.starts_with(workspace) && !resolved.starts_with(workspace.join("target")) {
        return Err(format!(
            "APK build directory {} is inside the checkout; use target/ or a directory outside the checkout",
            resolved.display()
        ));
    }
    Ok(resolved)
}

fn prepare_hello(workspace: &Path, sdk: &Sdk, stage: &Path) -> Result<()> {
    let cargo = || {
        let mut command = sdk.command(&sdk.cargo);
        command
            .current_dir(workspace)
            .env("RUSTUP_TOOLCHAIN", &sdk.rust_channel);
        command
    };
    let artifacts = run(
        cargo()
            .env("CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER", &sdk.clang)
            .args([
                "rustc",
                "--message-format=json",
                "--locked",
                "--release",
                "--config",
                "profile.release.opt-level=\"z\"",
                "--config",
                "profile.release.lto=\"fat\"",
                "--target",
                RUST_TARGET,
                "-p",
                "exact-android-session",
                "--example",
                "hello_android",
                "--",
                "-C",
                "strip=none",
                "-C",
            ])
            .arg(format!(
                "link-arg=-Wl,--gc-sections,--pack-dyn-relocs=android+relr,-z,max-page-size={PAGE}"
            )),
        "link the Hello release cdylib",
    )?;
    let linked = hello_artifact(workspace, &artifacts)?;
    let symbols = run(
        sdk.command(&sdk.nm)
            .args(["--defined-only", "--demangle"])
            .arg(&linked),
        "read linked symbols before stripping",
    )?;
    verify::no_driver(&symbols)?;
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
    verify::exports(&exports)?;
    let plan = stage.join(PLAN);
    io(
        fs::create_dir_all(plan.parent().unwrap()),
        "create APK assets directory",
    )?;
    run(
        cargo()
            .args([
                "run",
                "--locked",
                "-p",
                "contract",
                "--bin",
                "contract",
                "--",
                "build",
                "apps/hello/app.contract",
                "--target",
                "android",
                "-o",
            ])
            .arg(&plan),
        "compile the Hello release plan",
    )?;
    Ok(())
}

pub(crate) fn hello_artifact(workspace: &Path, messages: &str) -> Result<PathBuf> {
    let manifest = workspace.join("android/session/Cargo.toml");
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
        _ => Err("Cargo did not report exactly one Hello cdylib; build the hello_android example for Android".into()),
    }
}

fn development_key(sdk: &Sdk, key: &Path) -> Result<()> {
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
                "365",
                "-dname",
                "CN=Exact Android Development",
            ]),
        "create local development key",
    )?;
    Ok(())
}

#[derive(serde::Deserialize)]
struct PrebuiltFileEntry {
    sha256: String,
    bytes: u64,
}

#[derive(serde::Deserialize)]
struct PrebuiltManifest {
    part: String,
    files: BTreeMap<String, PrebuiltFileEntry>,
}

/// Stage a verified prebuilt `android-arm64` native library and compiled plan bytes into `stage`
/// with zero `cargo` or `rustc` invocations (LLP 1210.007 D3).
pub fn stage_prebuilt_pack(pack_dir: &Path, plan_bytes: &[u8], stage: &Path) -> Result<()> {
    let manifest_path = pack_dir.join("pack-manifest.json");
    let raw = io(
        fs::read_to_string(&manifest_path),
        "read prebuilt android pack manifest",
    )?;
    let manifest: PrebuiltManifest = serde_json::from_str(&raw)
        .map_err(|e| format!("parse prebuilt android pack manifest: {e}"))?;
    if manifest.part != "android-arm64" {
        return Err(format!(
            "prebuilt android pack mismatch: expected android-arm64, found {}",
            manifest.part
        ));
    }
    let rel = "libhello_android.so";
    let entry = manifest
        .files
        .get(rel)
        .ok_or_else(|| format!("prebuilt android-arm64 pack missing {rel}"))?;
    let bytes = io(
        fs::read(pack_dir.join(rel)),
        "read prebuilt libhello_android.so",
    )?;
    if bytes.len() as u64 != entry.bytes {
        return Err(format!(
            "prebuilt {rel} size mismatch: expected {}, got {}",
            entry.bytes,
            bytes.len()
        ));
    }
    let actual = format!("{:x}", Sha256::digest(&bytes));
    if actual != entry.sha256 {
        return Err(format!(
            "prebuilt {rel} sha256 mismatch: expected {}, got {actual}",
            entry.sha256
        ));
    }
    if bytes.len() < 20
        || &bytes[0..4] != b"\x7fELF"
        || bytes[4] != 2
        || u16::from_le_bytes([bytes[18], bytes[19]]) != 183
    {
        return Err(
            "prebuilt libhello_android.so is not a valid ELF64 AArch64 shared object".into(),
        );
    }
    let library = stage.join(LIBRARY);
    io(
        fs::create_dir_all(library.parent().unwrap()),
        "create staged native library dir",
    )?;
    io(
        fs::write(&library, &bytes),
        "write staged prebuilt libhello_android.so",
    )?;
    let plan = stage.join(PLAN);
    io(
        fs::create_dir_all(plan.parent().unwrap()),
        "create staged plan dir",
    )?;
    io(fs::write(&plan, plan_bytes), "write staged prebuilt plan")?;
    Ok(())
}

#[cfg(test)]
#[test]
fn seeded_prebuilt_android_pack_stages_without_cargo_and_refuses_tampering() {
    let pack = tempfile::tempdir().unwrap();
    let stage = tempfile::tempdir().unwrap();
    let mut elf = vec![0u8; 64];
    elf[0..4].copy_from_slice(b"\x7fELF");
    elf[4] = 2; // ELFCLASS64
    elf[18..20].copy_from_slice(&183u16.to_le_bytes()); // EM_AARCH64
    fs::write(pack.path().join("libhello_android.so"), &elf).unwrap();
    let hash = format!("{:x}", Sha256::digest(&elf));
    fs::write(
        pack.path().join("pack-manifest.json"),
        serde_json::json!({
            "part": "android-arm64",
            "files": { "libhello_android.so": { "sha256": hash, "bytes": elf.len() } }
        })
        .to_string(),
    )
    .unwrap();
    stage_prebuilt_pack(pack.path(), b"PLAN", stage.path()).unwrap();
    assert_eq!(fs::read(stage.path().join(PLAN)).unwrap(), b"PLAN");
    // Seeded 1-byte tamper must fail closed.
    elf[63] ^= 0xff;
    fs::write(pack.path().join("libhello_android.so"), &elf).unwrap();
    let err = stage_prebuilt_pack(pack.path(), b"PLAN", stage.path()).unwrap_err();
    assert!(err.contains("sha256 mismatch"), "{err}");
}

pub(crate) fn io<T>(result: std::io::Result<T>, step: &str) -> Result<T> {
    result.map_err(|error| format!("{step}: {error}"))
}
