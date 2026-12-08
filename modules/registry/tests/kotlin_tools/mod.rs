//! The Kotlin compiler, JDK and runtime types the registry's Kotlin tests compile with.
//!
//! The compiler is found from `EXACT_KOTLIN_LIB` (a directory holding
//! `kotlin-compiler-embeddable-*.jar` and its runtime jars), else the newest Gradle
//! distribution's `lib`; Java from `JAVA_HOME`, else Homebrew's OpenJDK 17, else the path.
//! The runtime types are `modules/android-runtime/ExactModules.kt`, or the file
//! `EXACT_ANDROID_RUNTIME` names.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

pub fn modules_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("modules/")
        .to_path_buf()
}

pub fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").expect("HOME"))
}

/// Entries of `dir`, sorted by name; none when it cannot be read.
pub fn entries(dir: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| rd.filter_map(|e| e.ok().map(|e| e.path())).collect())
        .unwrap_or_default();
    found.sort();
    found
}

pub fn name_of(path: &Path) -> &str {
    path.file_name().and_then(|n| n.to_str()).unwrap_or("")
}

pub fn runtime() -> PathBuf {
    let in_tree = modules_root().join("android-runtime/ExactModules.kt");
    if in_tree.is_file() {
        return in_tree;
    }
    std::env::var_os("EXACT_ANDROID_RUNTIME")
        .map(PathBuf::from)
        .filter(|p| p.is_file())
        .expect("no Android runtime types: set EXACT_ANDROID_RUNTIME to an ExactModules.kt")
}

/// The `lib` directory of a Kotlin compiler.
pub fn kotlin_lib() -> PathBuf {
    if let Some(dir) = std::env::var_os("EXACT_KOTLIN_LIB") {
        return PathBuf::from(dir);
    }
    let mut libs = Vec::new();
    for dist in entries(&home().join(".gradle/wrapper/dists")) {
        for hash in entries(&dist) {
            for root in entries(&hash) {
                let lib = root.join("lib");
                if let Some(jar) = entries(&lib)
                    .into_iter()
                    .find(|p| name_of(p).starts_with("kotlin-compiler-embeddable-"))
                {
                    libs.push((name_of(&jar).to_string(), lib));
                }
            }
        }
    }
    libs.sort();
    libs.pop()
        .map(|(_, lib)| lib)
        .expect("no Kotlin compiler: set EXACT_KOTLIN_LIB")
}

/// The jar in `lib` whose name is `prefix` followed by a version.
pub fn jar(lib: &Path, prefix: &str) -> PathBuf {
    entries(lib)
        .into_iter()
        .find(|p| {
            let name = name_of(p);
            name.ends_with(".jar")
                && name
                    .strip_prefix(prefix)
                    .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
        })
        .unwrap_or_else(|| panic!("{prefix}*.jar not in {}", lib.display()))
}

pub fn java() -> PathBuf {
    if let Some(home) = std::env::var_os("JAVA_HOME") {
        return PathBuf::from(home).join("bin/java");
    }
    [
        "/opt/homebrew/opt/openjdk@17/bin/java",
        "/opt/homebrew/opt/openjdk/bin/java",
    ]
    .into_iter()
    .map(PathBuf::from)
    .find(|p| p.is_file())
    .unwrap_or_else(|| PathBuf::from("java"))
}

pub fn join_paths(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|p| p.to_str().unwrap())
        .collect::<Vec<_>>()
        .join(":")
}

pub fn report(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

pub fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

pub fn compiler(lib: &Path) -> Vec<PathBuf> {
    [
        "kotlin-compiler-embeddable-",
        "kotlin-stdlib-",
        "kotlin-script-runtime-",
        "kotlin-reflect-",
        "kotlin-daemon-embeddable-",
        "kotlinx-coroutines-core-jvm-",
        "annotations-",
    ]
    .map(|prefix| jar(lib, prefix))
    .to_vec()
}

pub fn kotlinc(classpath: &[PathBuf], flags: &[&str], out: &Path, sources: &[PathBuf]) -> Output {
    let lib = kotlin_lib();
    Command::new(java())
        .arg("-cp")
        .arg(join_paths(&compiler(&lib)))
        .arg("org.jetbrains.kotlin.cli.jvm.K2JVMCompiler")
        .args(["-no-stdlib", "-no-reflect", "-jvm-target", "17"])
        .args(flags)
        .arg("-classpath")
        .arg(join_paths(classpath))
        .arg("-d")
        .arg(out)
        .args(sources)
        .output()
        .expect("java")
}
