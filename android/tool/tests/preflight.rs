use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn fake_executable(path: &Path) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        path,
        "#!/bin/sh\nprintf 'preflight launched a command\\n'\nexit 82\n",
    )
    .unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn preflight_checks_workspace_pin_and_every_executable_through_metadata() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let sdk = root.join("sdk");
    let platform = sdk.join("platforms/android-36/android.jar");
    fs::create_dir_all(platform.parent().unwrap()).unwrap();
    fs::write(platform, "").unwrap();
    let tools = sdk.join("build-tools/37.0.0");
    let ndk_host = if cfg!(target_os = "macos") {
        "darwin-x86_64"
    } else {
        "linux-x86_64"
    };
    let ndk = sdk.join(format!(
        "ndk/27.1.12297006/toolchains/llvm/prebuilt/{ndk_host}/bin"
    ));
    let java = root.join("jdk");
    let bin = root.join("bin");
    let rustup = root.join("rustup");
    let workspace_pin: toml::Value =
        toml::from_str(include_str!("../../../rust-toolchain.toml")).unwrap();
    let channel = workspace_pin["toolchain"]["channel"].as_str().unwrap();
    let host = if cfg!(target_os = "macos") {
        "apple-darwin"
    } else {
        "unknown-linux-gnu"
    };
    let toolchain = rustup.join(format!(
        "toolchains/{channel}-{}-{host}",
        std::env::consts::ARCH
    ));
    let libstd = toolchain.join("lib/rustlib/aarch64-linux-android/lib/libstd-fixture.rlib");
    fs::create_dir_all(libstd.parent().unwrap()).unwrap();
    fs::write(&libstd, "").unwrap();
    let rust_src = toolchain.join("lib/rustlib/src/rust");
    fs::create_dir_all(&rust_src).unwrap();
    fs::write(
        root.join("rust-toolchain.toml"),
        "[toolchain]\nchannel = 'missing'\n",
    )
    .unwrap();
    let executables: [(&str, PathBuf, &str); 15] = [
        ("aapt2", tools.join("aapt2"), "sdkmanager"),
        ("d8", tools.join("d8"), "sdkmanager"),
        ("zipalign", tools.join("zipalign"), "sdkmanager"),
        ("apksigner", tools.join("apksigner"), "sdkmanager"),
        (
            "clang",
            ndk.join("aarch64-linux-android31-clang"),
            "sdkmanager",
        ),
        ("llvm-strip", ndk.join("llvm-strip"), "sdkmanager"),
        ("llvm-nm", ndk.join("llvm-nm"), "sdkmanager"),
        ("llvm-ar", ndk.join("llvm-ar"), "sdkmanager"),
        ("java", java.join("bin/java"), "JAVA_HOME"),
        ("javac", java.join("bin/javac"), "JAVA_HOME"),
        ("keytool", java.join("bin/keytool"), "JAVA_HOME"),
        ("zip", bin.join("zip"), "PATH"),
        ("cargo", bin.join("cargo"), "PATH"),
        (
            "cargo",
            toolchain.join("bin/cargo"),
            "rustup toolchain install",
        ),
        (
            "rustc",
            toolchain.join("bin/rustc"),
            "rustup toolchain install",
        ),
    ];
    for (_, path, _) in &executables {
        fake_executable(path);
    }
    fake_executable(&bin.join("rustc"));
    fs::write(java.join("release"), "JAVA_VERSION=\"17.0.1\"\n").unwrap();
    let command = || {
        let mut command = Command::new(env!("CARGO_BIN_EXE_exact-android-tool"));
        command
            .current_dir(root)
            .env("ANDROID_HOME", &sdk)
            .env("JAVA_HOME", &java)
            .env("RUSTUP_HOME", &rustup)
            .env("RUSTUP_TOOLCHAIN", "missing")
            .env("PATH", &bin);
        command
    };
    let preflight = || command().arg("preflight").output().unwrap();
    let refusal = |result: Output, name: &str, fix: &str| {
        assert!(!result.status.success(), "{name} passed");
        let error = String::from_utf8(result.stderr).unwrap();
        assert!(error.contains(name) && error.contains(fix), "{error}");
    };
    let fix = format!("rustup component add rust-src --toolchain {channel}");
    refusal(preflight(), "rust-src is missing", &fix);
    let library = rust_src.join("library");
    fs::create_dir_all(library.join("std")).unwrap();
    let lock = library.join("Cargo.lock");
    let manifest = library.join("std/Cargo.toml");
    fs::write(&lock, "").unwrap();
    refusal(preflight(), "rust-src is missing", &fix);
    fs::remove_file(&lock).unwrap();
    fs::write(manifest, "").unwrap();
    refusal(preflight(), "rust-src is missing", &fix);
    fs::write(lock, "").unwrap();
    let good = preflight();
    assert!(
        good.status.success(),
        "{}",
        String::from_utf8_lossy(&good.stderr)
    );
    for (name, path, fix) in &executables {
        fs::set_permissions(path, fs::Permissions::from_mode(0o644)).unwrap();
        refusal(preflight(), name, fix);
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    fs::remove_file(&libstd).unwrap();
    refusal(preflight(), "aarch64-linux-android", "rustup target add");
    fs::write(libstd, "").unwrap();
    fs::remove_file(sdk.join("platforms/android-36/android.jar")).unwrap();
    refusal(
        preflight(),
        "Android SDK platform 36 is missing",
        "sdkmanager 'platforms;android-36'",
    );
    fs::write(sdk.join("platforms/android-36/android.jar"), "").unwrap();
    fs::remove_dir_all(&rust_src).unwrap();
    refusal(preflight(), "rust-src is missing", &fix);
    let output = root.join("hello-output");
    refusal(
        command()
            .args(["build", "hello"])
            .arg(&output)
            .output()
            .unwrap(),
        "rust-src is missing",
        &fix,
    );
    assert!(!output.exists());
    fs::create_dir(&rust_src).unwrap();
    fs::write(java.join("release"), "JAVA_VERSION=\"11.0.1\"\n").unwrap();
    refusal(preflight(), "Java JDK 17", "JAVA_HOME");
}
