//! Host-side JVM harness compiling the Android hybrid Kotlin host in both full and zero-cost
//! stub configurations against `android-36/android.jar` and running
//! `exact.android.AndroidHybridRegressionTest` (`LLP 1177.010` W1 executable check).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("canonical repo root")
}

fn find_kotlinc() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("KOTLINC") {
        let p = PathBuf::from(path);
        if p.is_file() {
            return Some(p);
        }
    }
    let home = std::env::var("HOME").unwrap_or_default();
    for cand in [
        PathBuf::from(
            "/Applications/Android Studio.app/Contents/plugins/Kotlin/kotlinc/bin/kotlinc",
        ),
        PathBuf::from(&home).join(".local/kotlinc/bin/kotlinc"),
    ] {
        if cand.is_file() {
            return Some(cand);
        }
    }
    let which = Command::new("sh")
        .args(["-c", "command -v kotlinc"])
        .output()
        .ok()?;
    if which.status.success() {
        let s = String::from_utf8_lossy(&which.stdout).trim().to_owned();
        if !s.is_empty() {
            return Some(PathBuf::from(s));
        }
    }
    None
}

fn find_android_jar() -> Option<PathBuf> {
    let home = std::env::var("HOME").unwrap_or_default();
    let sdk = std::env::var("ANDROID_HOME")
        .or_else(|_| std::env::var("ANDROID_SDK_ROOT"))
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(home).join("Library/Android/sdk"));
    let jar = sdk.join("platforms/android-36/android.jar");
    jar.is_file().then_some(jar)
}

fn collect_files(dir: &Path, ext: &str, exclude_suffix: Option<&str>, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|d| d.path())).collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            collect_files(&path, ext, exclude_suffix, out);
        } else if path.extension().and_then(|s| s.to_str()) == Some(ext) {
            let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
            if exclude_suffix.is_none_or(|suf| !name.ends_with(suf)) {
                out.push(path);
            }
        }
    }
}

fn run_checked(cmd: &mut Command, label: &str) -> String {
    let out = cmd
        .output()
        .unwrap_or_else(|e| panic!("failed to spawn {label}: {e}"));
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(
        out.status.success(),
        "{label} failed ({}):\nstdout:\n{stdout}\nstderr:\n{stderr}",
        out.status
    );
    stdout
}

struct TempDir(PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
#[ignore = "compiles Android hybrid Kotlin host against android-36/android.jar and runs AndroidHybridRegressionTest on the JVM"]
fn android_hybrid_kotlin_compiles_full_and_stub_and_passes_jvm_regressions() {
    let javac_major = Command::new("javac")
        .arg("-version")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| {
            let text = format!(
                "{} {}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            );
            text.split_whitespace()
                .nth(1)
                .and_then(|ver| ver.split('.').next())
                .and_then(|major| major.parse::<u32>().ok())
        });
    if javac_major.is_none_or(|v| v < 17) {
        eprintln!(
            "Android JVM test unavailable (exit 77): javac >= 17 required (found {javac_major:?})"
        );
        std::process::exit(77);
    }
    let Some(kotlinc) = find_kotlinc() else {
        eprintln!("Android JVM test unavailable (exit 77): kotlinc not found");
        std::process::exit(77);
    };
    let Some(android_jar) = find_android_jar() else {
        eprintln!(
            "Android JVM test unavailable (exit 77): platforms/android-36/android.jar not found"
        );
        std::process::exit(77);
    };
    let kotlinc = fs::canonicalize(&kotlinc).unwrap_or(kotlinc);
    let Some(stdlib) = std::env::var("KOTLIN_STDLIB")
        .map(PathBuf::from)
        .ok()
        .filter(|p| p.is_file())
        .or_else(|| {
            let prefix = kotlinc.parent()?.parent()?;
            [
                prefix.join("lib/kotlin-stdlib.jar"),
                prefix.join("libexec/lib/kotlin-stdlib.jar"),
            ]
            .into_iter()
            .find(|p| p.is_file())
        })
    else {
        eprintln!(
            "Android JVM test unavailable (exit 77): kotlin-stdlib.jar not found beside {}",
            kotlinc.display()
        );
        std::process::exit(77);
    };

    let root = repo_root();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let stage = TempDir(
        std::env::temp_dir().join(format!("exact-android-jvm-{}-{nanos}", std::process::id())),
    );
    let shell_classes = stage.0.join("shell-classes");
    let stub_android_classes = stage.0.join("stub-android-classes");
    let full_classes = stage.0.join("full-classes");
    let stub_classes = stage.0.join("stub-classes");
    for d in [
        &shell_classes,
        &stub_android_classes,
        &full_classes,
        &stub_classes,
    ] {
        fs::create_dir_all(d).unwrap();
    }

    let mut shell_java = Vec::new();
    collect_files(
        &root.join("android/shell/java"),
        "java",
        None,
        &mut shell_java,
    );
    run_checked(
        Command::new("javac")
            .args(["--release", "17", "-cp"])
            .arg(&android_jar)
            .arg("-d")
            .arg(&shell_classes)
            .args(&shell_java),
        "javac android/shell/java",
    );

    let mut jvm_stubs = Vec::new();
    collect_files(
        &root.join("android/hybrid/tests/jvm/stubs"),
        "java",
        None,
        &mut jvm_stubs,
    );
    run_checked(
        Command::new("javac")
            .args(["--release", "17", "-d"])
            .arg(&stub_android_classes)
            .args(&jvm_stubs),
        "javac jvm stubs",
    );

    let mut full_kt = Vec::new();
    collect_files(
        &root.join("android/hybrid/app/src/main/java"),
        "kt",
        Some("Stub.kt"),
        &mut full_kt,
    );
    full_kt.push(root.join("modules/packages/clipboard/android/ClipboardText.kt"));
    full_kt.push(root.join("android/hybrid/tests/jvm/AndroidHybridRegressionTest.kt"));
    full_kt.push(root.join("android/hybrid/tests/jvm/Wave3AccessibilityTest.kt"));
    let full_cp = format!("{}:{}", android_jar.display(), shell_classes.display());
    run_checked(
        Command::new(&kotlinc)
            .args(["-jvm-target", "17", "-cp", &full_cp])
            .args(&full_kt)
            .arg("-d")
            .arg(&full_classes),
        "kotlinc full + AndroidHybridRegressionTest",
    );

    let mut stub_kt = Vec::new();
    for entry in fs::read_dir(root.join("android/hybrid/app/src/main/java/exact/android")).unwrap()
    {
        let p = entry.unwrap().path();
        if p.extension().and_then(|s| s.to_str()) == Some("kt") {
            let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
            if name != "Tier2Shaper.kt" {
                stub_kt.push(p);
            }
        } else if p.is_dir() {
            let mut sub = Vec::new();
            collect_files(&p, "kt", None, &mut sub);
            stub_kt.extend(sub.into_iter().filter(|f| {
                f.file_name()
                    .and_then(|s| s.to_str())
                    .is_some_and(|n| n.ends_with("Stub.kt"))
            }));
        }
    }
    stub_kt.sort();
    run_checked(
        Command::new(&kotlinc)
            .args(["-jvm-target", "17", "-cp"])
            .arg(&android_jar)
            .args(&stub_kt)
            .arg("-d")
            .arg(&stub_classes),
        "kotlinc core stub variant",
    );

    let run_cp = format!(
        "{}:{}:{}:{}:{}",
        stub_android_classes.display(),
        full_classes.display(),
        shell_classes.display(),
        android_jar.display(),
        stdlib.display(),
    );
    let stdout = run_checked(
        Command::new("java").args(["-cp", &run_cp, "exact.android.AndroidHybridRegressionTest"]),
        "java AndroidHybridRegressionTest",
    );
    assert!(
        stdout.contains("AndroidHybridRegressionTest passed"),
        "unexpected JVM output: {stdout}"
    );
}
