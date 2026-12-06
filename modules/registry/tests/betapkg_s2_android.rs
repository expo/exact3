//! The Beta Slice 2 Android adapters compile with `-Werror` from the sources each slice
//! declares, against the interfaces `generate_kotlin` emits and the runtime types; their
//! Kotlin unit tests (`android/test/*.kt`) run under Robolectric (LLP 1172.008 E3).
//!
//! Each slice compiles alone, so one that needs a file it does not declare fails. The
//! WebView slices' sources are read from the shipped declaration
//! (`declarations/webview.json`, `slices.<slice>.adapterSources.android`).
//!
//! The tools are found from `EXACT_KOTLIN_LIB` (else the newest Gradle distribution's
//! `lib`), `ANDROID_HOME` (else `Library/Android/sdk` in the home directory), the Gradle
//! cache, and `JAVA_HOME` (else Homebrew's OpenJDK 17). The runtime types are
//! `modules/android-runtime/ExactModules.kt`, or the file `EXACT_ANDROID_RUNTIME` names.
#![forbid(unsafe_code)]

use exact_module_schema::codegen::generate_kotlin;
use exact_module_schema::ModuleSchema;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// One slice's Android build: its package directory, generated interface and sources.
struct Slice {
    dir: &'static str,
    slice: &'static str,
    schema: fn() -> ModuleSchema,
}

const SLICES: &[Slice] = &[
    Slice {
        dir: "background",
        slice: "sync",
        schema: exact_pkg_background::schema,
    },
    Slice {
        dir: "notifications",
        slice: "local",
        schema: exact_pkg_notifications::schema,
    },
    Slice {
        dir: "photos",
        slice: "picker",
        schema: exact_pkg_photos::schema,
    },
    Slice {
        dir: "webview",
        slice: "embed",
        schema: exact_pkg_webview::schema,
    },
    Slice {
        dir: "webview",
        slice: "partitioned",
        schema: exact_pkg_webview::schema,
    },
];

/// Kotlin unit tests, by package directory and class.
const KOTLIN_TESTS: &[(&str, &str, &str)] = &[
    (
        "background",
        "android/test/ExactBackgroundOwnershipTest.kt",
        "exact.modules.exact_background.ExactBackgroundOwnershipTest",
    ),
    (
        "notifications",
        "android/test/ExactNotificationsDeliveryFenceTest.kt",
        "exact.modules.exact_notifications.ExactNotificationsDeliveryFenceTest",
    ),
    (
        "photos",
        "android/test/ExactPhotosDestroyDuringDeliveryTest.kt",
        "exact.modules.exact_photos.ExactPhotosDestroyDuringDeliveryTest",
    ),
];

/// AndroidX and Kotlin libraries the adapters compile against, from the Gradle cache. The
/// newest `listenablefuture` is an empty placeholder, so its 1.0 is named.
const ADAPTER_LIBRARIES: &[(&str, &str)] = &[
    ("androidx.core", "core"),
    ("androidx.work", "work-runtime"),
    ("androidx.activity", "activity"),
    ("androidx.webkit", "webkit"),
    ("androidx.lifecycle", "lifecycle-livedata-core"),
    ("androidx.lifecycle", "lifecycle-common-jvm"),
    ("androidx.arch.core", "core-common"),
    ("androidx.annotation", "annotation-jvm"),
    ("com.google.guava", "listenablefuture:1.0"),
    ("org.jspecify", "jspecify"),
];

/// Robolectric 4.17 and what its runner loads, from the Gradle cache.
const ROBOLECTRIC: &[(&str, &[&str])] = &[
    (
        "org.robolectric",
        &[
            "robolectric",
            "shadows-framework",
            "sandbox",
            "utils",
            "utils-reflector",
            "pluginapi",
            "resources",
            "annotations",
            "shadowapi",
            "junit",
            "nativeruntime",
            "nativeruntime-dist-compat",
            "plugins-maven-dependency-resolver",
        ],
    ),
    ("javax.inject", &["javax.inject"]),
    ("javax.annotation", &["javax.annotation-api"]),
    ("androidx.test", &["monitor"]),
    ("org.bouncycastle", &["bcprov-jdk18on"]),
    ("org.conscrypt", &["conscrypt-openjdk-uber"]),
    ("com.almworks.sqlite4java", &["sqlite4java"]),
    ("com.ibm.icu", &["icu4j"]),
    ("com.google.auto.value", &["auto-value-annotations"]),
    (
        "org.ow2.asm",
        &["asm", "asm-commons", "asm-tree", "asm-analysis", "asm-util"],
    ),
    ("com.google.guava", &["guava", "failureaccess"]),
    ("androidx.collection", &["collection-jvm"]),
    ("junit", &["junit"]),
    ("org.hamcrest", &["hamcrest-core"]),
];

fn modules_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("modules/")
        .to_path_buf()
}

fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").expect("HOME"))
}

/// Entries of `dir`, sorted by name; none when it cannot be read.
fn entries(dir: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| rd.filter_map(|e| e.ok().map(|e| e.path())).collect())
        .unwrap_or_default();
    found.sort();
    found
}

fn name_of(path: &Path) -> &str {
    path.file_name().and_then(|n| n.to_str()).unwrap_or("")
}

fn runtime() -> PathBuf {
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
fn kotlin_lib() -> PathBuf {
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
fn jar(lib: &Path, prefix: &str) -> PathBuf {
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

fn android_jar() -> PathBuf {
    let sdk = std::env::var_os("ANDROID_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join("Library/Android/sdk"));
    let mut platforms: Vec<(u32, PathBuf)> = entries(&sdk.join("platforms"))
        .into_iter()
        .filter_map(|p| {
            let level = name_of(&p)
                .strip_prefix("android-")?
                .split('.')
                .next()?
                .parse()
                .ok()?;
            Some((level, p.join("android.jar")))
        })
        .filter(|(_, jar)| jar.is_file())
        .collect();
    platforms.sort();
    platforms
        .pop()
        .map(|(_, jar)| jar)
        .expect("no Android platform: set ANDROID_HOME")
}

/// The newest cached version of `group:artifact` (or the version `artifact:version` names)
/// that has a file ending `ext`.
fn find_cached(group: &str, artifact: &str, ext: &str) -> Option<PathBuf> {
    let (artifact, pinned) = match artifact.split_once(':') {
        Some((artifact, version)) => (artifact, Some(version)),
        None => (artifact, None),
    };
    let versions = home()
        .join(".gradle/caches/modules-2/files-2.1")
        .join(group)
        .join(artifact);
    let mut found: Vec<(Vec<u32>, PathBuf)> = Vec::new();
    for version in entries(&versions) {
        if pinned.is_some_and(|v| v != name_of(&version)) {
            continue;
        }
        let key: Vec<u32> = name_of(&version)
            .split(['.', '-'])
            .map_while(|n| n.parse().ok())
            .collect();
        let file = format!("{artifact}-{}{ext}", name_of(&version));
        for hash in entries(&version) {
            if hash.join(&file).is_file() {
                found.push((key.clone(), hash.join(&file)));
            }
        }
    }
    found.sort();
    found.pop().map(|(_, path)| path)
}

/// The newest cached `group:artifact`: its jar, or its archive's classes extracted into `out`.
fn library(group: &str, artifact: &str, out: &Path) -> PathBuf {
    if let Some(jar) = find_cached(group, artifact, ".jar") {
        return jar;
    }
    let aar = find_cached(group, artifact, ".aar")
        .unwrap_or_else(|| panic!("no {group}:{artifact} in the Gradle cache"));
    let classes = out.join(format!("{group}-{}.jar", artifact.replace(':', "-")));
    let extracted = Command::new("unzip")
        .arg("-p")
        .arg(&aar)
        .arg("classes.jar")
        .output()
        .expect("unzip");
    assert!(extracted.status.success(), "unzip {}", aar.display());
    std::fs::write(&classes, extracted.stdout).unwrap();
    classes
}

fn java() -> PathBuf {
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

fn join_paths(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|p| p.to_str().unwrap())
        .collect::<Vec<_>>()
        .join(":")
}

fn report(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The Android sources `slice` declares, relative to its package directory. The WebView
/// slices name theirs in the shipped declaration; the other packages have one adapter file.
fn declared_sources(slice: &Slice) -> Vec<String> {
    if slice.dir != "webview" {
        return entries(
            &modules_root()
                .join("packages")
                .join(slice.dir)
                .join("android"),
        )
        .into_iter()
        .filter(|p| p.extension().is_some_and(|e| e == "kt"))
        .map(|p| format!("android/{}", name_of(&p)))
        .collect();
    }
    let declaration: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(modules_root().join("registry/declarations/webview.json"))
            .unwrap(),
    )
    .unwrap();
    declaration["slices"][slice.slice]["adapterSources"]["android"]
        .as_array()
        .unwrap_or_else(|| {
            panic!(
                "webview.json declares no Android sources for {}",
                slice.slice
            )
        })
        .iter()
        .map(|p| p.as_str().unwrap().to_string())
        .collect()
}

/// The slice's generated interface and its sources, each passed through `edit`, written
/// into `out`.
fn slice_sources(
    slice: &Slice,
    sources: &[String],
    out: &Path,
    edit: &dyn Fn(&str, &str, String) -> String,
) -> Vec<PathBuf> {
    let generated = generate_kotlin(&(slice.schema)(), slice.slice).unwrap();
    let mut written = vec![out.join(name_of(Path::new(&generated.relative_path)))];
    std::fs::write(&written[0], generated.content).unwrap();
    let package = modules_root().join("packages").join(slice.dir);
    for rel in sources {
        let original = std::fs::read_to_string(package.join(rel)).unwrap();
        let path = out.join(name_of(Path::new(rel)));
        std::fs::write(&path, edit(slice.dir, rel, original)).unwrap();
        written.push(path);
    }
    written
}

fn compiler(lib: &Path) -> Vec<PathBuf> {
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

fn kotlinc(classpath: &[PathBuf], flags: &[&str], out: &Path, sources: &[PathBuf]) -> Output {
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

fn adapter_classpath(out: &Path) -> Vec<PathBuf> {
    let lib = kotlin_lib();
    let mut classpath = vec![
        jar(&lib, "kotlin-stdlib-"),
        jar(&lib, "kotlinx-coroutines-core-jvm-"),
        android_jar(),
    ];
    classpath.extend(ADAPTER_LIBRARIES.iter().map(|(g, a)| library(g, a, out)));
    classpath
}

/// Compiles `slice` alone with `-Werror` from `sources`; the compiler's report when it refuses.
fn compile_slice(slice: &Slice, sources: &[String], tag: &str) -> Result<(), String> {
    let out = scratch(&format!("betapkg-s2-kotlin-{tag}"));
    let src = out.join("src");
    std::fs::create_dir_all(&src).unwrap();
    let mut files = vec![runtime()];
    files.extend(slice_sources(slice, sources, &src, &|_, _, s| s));
    let compiled = kotlinc(
        &adapter_classpath(&out),
        &["-Werror"],
        &out.join("classes"),
        &files,
    );
    let _ = std::fs::remove_dir_all(&out);
    if compiled.status.success() {
        Ok(())
    } else {
        Err(report(&compiled))
    }
}

#[test]
#[ignore = "needs a JDK, a Kotlin compiler, the Android platform library and AndroidX"]
fn kotlin_slices_compile_alone_from_their_declared_sources() {
    for slice in SLICES {
        let sources = declared_sources(slice);
        let tag = format!("{}-{}", slice.dir, slice.slice);
        compile_slice(slice, &sources, &tag)
            .unwrap_or_else(|err| panic!("{tag} ({sources:?}):\n{err}"));
        println!("{tag}: compiled with -Werror from {sources:?}");
    }
    let partitioned = &SLICES[4];
    assert_eq!(
        declared_sources(partitioned),
        exact_pkg_webview::ANDROID_PARTITIONED_SOURCES
    );
}

/// Seed: the partitioned slice built without the profile helpers it declares fails.
#[test]
#[ignore = "needs a JDK, a Kotlin compiler, the Android platform library and AndroidX"]
fn seeded_partitioned_slice_without_its_declared_helpers_fails_to_compile() {
    let partitioned = &SLICES[4];
    let sources: Vec<String> = declared_sources(partitioned)
        .into_iter()
        .filter(|s| !s.ends_with("ExactWebViewProfileHelpers.kt"))
        .collect();
    let err = compile_slice(partitioned, &sources, "webview-partitioned-seeded").unwrap_err();
    assert!(
        err.contains("unresolved reference 'requireMultiProfile'"),
        "{err}"
    );
}

/// Compiles the Kotlin unit tests with their adapters (each source passed through `edit`),
/// the generated interfaces and the runtime, and runs them with JUnit under Robolectric on
/// Android 15 (SDK 35). JUnit's report, or the compiler's or JUnit's report on failure.
fn run_kotlin_tests(
    tag: &str,
    edit: &dyn Fn(&str, &str, String) -> String,
) -> Result<String, String> {
    let out = scratch(&format!("betapkg-s2-robolectric-{tag}"));
    let mut files = vec![runtime()];
    for (dir, test, _) in KOTLIN_TESTS {
        let slice = SLICES.iter().find(|s| s.dir == *dir).unwrap();
        let src = out.join("src").join(dir);
        std::fs::create_dir_all(&src).unwrap();
        files.extend(slice_sources(slice, &declared_sources(slice), &src, edit));
        files.push(modules_root().join("packages").join(dir).join(test));
    }
    let lib = kotlin_lib();
    let mut libraries = vec![
        jar(&lib, "kotlin-stdlib-"),
        jar(&lib, "kotlinx-coroutines-core-jvm-"),
    ];
    for (group, artifact) in ADAPTER_LIBRARIES {
        libraries.push(library(group, artifact, &out));
    }
    for (group, artifacts) in ROBOLECTRIC {
        libraries.extend(artifacts.iter().map(|a| library(group, a, &out)));
    }
    libraries.push(android_jar());
    let compiled = kotlinc(&libraries, &["-nowarn"], &out.join("classes"), &files);
    if !compiled.status.success() {
        let _ = std::fs::remove_dir_all(&out);
        return Err(format!("compiling: {}", report(&compiled)));
    }
    let res = out.join("res");
    std::fs::create_dir_all(&res).unwrap();
    std::fs::write(res.join("robolectric.properties"), "sdk=35\n").unwrap();
    let mut classpath = vec![out.join("classes"), res];
    classpath.extend(libraries);
    let ran = Command::new(java())
        .arg("-cp")
        .arg(join_paths(&classpath))
        .arg("org.junit.runner.JUnitCore")
        .args(KOTLIN_TESTS.iter().map(|(_, _, class)| *class))
        .output()
        .expect("java");
    let _ = std::fs::remove_dir_all(&out);
    if ran.status.success() {
        Ok(report(&ran))
    } else {
        Err(report(&ran))
    }
}

/// `source` with each anchor, present exactly once, replaced.
fn mutated(mut source: String, edits: &[(&str, &str)]) -> String {
    for (anchor, replacement) in edits {
        assert_eq!(source.matches(anchor).count(), 1, "{anchor}");
        source = source.replace(anchor, replacement);
    }
    source
}

const KOTLIN_TEST_COUNT: usize = 12;

#[test]
#[ignore = "needs a JDK, a Kotlin compiler, Robolectric and Android 15's instrumented platform"]
fn kotlin_unit_tests_pass_under_robolectric() {
    let report = run_kotlin_tests("pass", &|_, _, source| source).unwrap();
    let ok = report.lines().find(|l| l.starts_with("OK ("));
    let expected = format!("OK ({KOTLIN_TEST_COUNT} tests)");
    assert_eq!(ok, Some(expected.as_str()), "{report}");
    println!("Kotlin unit tests under Robolectric: {}", ok.unwrap());
}

/// One fix removed from a package's adapter: the edits that remove it, the Kotlin test and
/// failure message that refuse it, and how many tests fail in all.
struct Seed {
    tag: &'static str,
    dir: &'static str,
    edits: &'static [(&'static str, &'static str)],
    test: &'static str,
    message: &'static str,
    failures: usize,
}

const SEEDS: &[Seed] = &[
    Seed {
        tag: "notifications",
        dir: "notifications",
        edits: &[(
            "        synchronized(fence) {\n            if (fence.getString(tag, null) != token) return\n",
            "        run {\n            if (fence.getString(tag, null) != token) return\n",
        )],
        test: "destroyReturnsOnlyAfterAPostThatPassedItsCheckIsSwept",
        message: "destroy() returned while a checked post was still to come",
        failures: 1,
    },
    Seed {
        tag: "photos-await",
        dir: "photos",
        edits: &[("        inFlight?.done?.await()\n", "")],
        test: "destroyWaitsUntilAClaimedPickIsDelivered",
        message: "destroy() returned while a claimed pick was being delivered",
        // The two-destroy race relies on the same wait.
        failures: 2,
    },
    // The pick a `destroy()` won belongs to that call alone, so a teardown by another call
    // drops it.
    Seed {
        tag: "photos-claim",
        dir: "photos",
        edits: &[
            (
                "    fun destroy() {\n        val inFlight = synchronized(stateMonitor) {",
                "    fun destroy() {\n        var mine: PendingPick? = null\n        val inFlight = synchronized(stateMonitor) {",
            ),
            (
                "                destroyClaimed = pending?.let { claimLocked(it.id) }\n",
                "                mine = pending?.let { claimLocked(it.id) }\n",
            ),
            (
                "        inFlight?.done?.await()\n        tearDown()\n",
                "        inFlight?.done?.await()\n        synchronized(stateMonitor) { destroyClaimed = mine }\n        tearDown()\n",
            ),
        ],
        test: "aPickPendingWhenTwoDestroysRaceIsSettledExactlyOnce",
        message: "a pick pending across two destroys was settled 0 times",
        failures: 1,
    },
    // A `destroy()` inside the callback tears down at once.
    Seed {
        tag: "photos-reentrant",
        dir: "photos",
        edits: &[(
            "                teardownDeferred = true\n                return\n",
            "                return tearDown()\n",
        )],
        test: "destroyInsideTheSuccessCallbackDeletesFilesOnlyAfterItReturns",
        message: "destroy() inside the callback deleted the file it was reading",
        failures: 1,
    },
    Seed {
        tag: "background-restore",
        dir: "background",
        edits: &[(
            "                    putPrior(restore, request.taskId, priorOwner, priorAccount)\n",
            "",
        )],
        test: "aFailedReplacementKeepsTheFirstOwnerAndItsWork",
        message: "a failed enqueue took ownership",
        // Without the rollback a failed first enqueue keeps its owner too, and a takeover
        // whose rollback commit fails no longer reads the first owner in memory.
        failures: 3,
    },
    // An interrupt ends the wait for WorkManager's result.
    Seed {
        tag: "background-interrupt",
        dir: "background",
        edits: &[(
            "            } catch (_: InterruptedException) {\n                interrupted = true\n            }\n",
            "            } catch (stop: InterruptedException) {\n                throw stop\n            }\n",
        )],
        test: "anInterruptedEnqueueThatSucceedsKeepsTheNewOwner",
        message: "an interrupted enqueue that succeeded was reported as failed",
        failures: 1,
    },
    // The rollback's commit result is ignored.
    Seed {
        tag: "background-commit",
        dir: "background",
        edits: &[(
            "                    if (!restore.commit()) {\n",
            "                    if (!restore.commit() && false) {\n",
        )],
        test: "aRollbackThatCannotBeCommittedIsReportedAndRetried",
        message: "a failed rollback went unreported",
        // An unrecorded rollback leaves teardown nothing to retry either.
        failures: 2,
    },
    // A rollback that fails again lets the owner change behind it proceed.
    Seed {
        tag: "background-pending",
        dir: "background",
        edits: &[(
            "        check(editor.commit()) { \"an earlier rollback of ${pendingRestores.keys} was not persisted\" }\n        pendingRestores.clear()\n",
            "        if (editor.commit()) pendingRestores.clear()\n",
        )],
        test: "aRegistrationIsRefusedWhileAnEarlierRollbackStillCannotBeCommitted",
        message: "a registration ran behind an uncommitted rollback",
        failures: 1,
    },
    // A destroy after the first returns at once, though the first could not commit.
    Seed {
        tag: "background-destroy-retry",
        dir: "background",
        edits: &[(
            "            if (destroyed && activeTasks.isEmpty() && pendingRestores.isEmpty()) return\n",
            "            if (destroyed) return\n",
        )],
        test: "aTeardownWhoseCommitFailsIsRetriedByTheNextDestroy",
        message: "a second destroy did not retry the failed teardown",
        failures: 1,
    },
    // A rollback whose failed commit already reads as done is no longer retried.
    Seed {
        tag: "background-owned-only",
        dir: "background",
        edits: &[(
            "            (current == owner && owners.getString(",
            "            (current == ownerToken && current == owner && owners.getString(",
        )],
        test: "aTeardownWhoseCommitFailsIsRetriedByTheNextDestroy",
        message: "a second destroy did not retry the failed teardown",
        // The registration path's retry relies on the same check.
        failures: 2,
    },
    // A teardown drops the rollbacks it cannot see as its own before its commit succeeds.
    Seed {
        tag: "background-drop-early",
        dir: "background",
        edits: &[(
            "            val tracked = synchronized(stateMonitor) { activeTasks.toList() }\n",
            "            val tracked = synchronized(stateMonitor) { activeTasks.toList() }\n            pendingRestores.keys.retainAll { owners.getString(ownerKey(it), null) == ownerToken }\n",
        )],
        test: "aTeardownWhoseCommitFailsIsRetriedByTheNextDestroy",
        message: "a second destroy did not retry the failed teardown",
        failures: 1,
    },
    // A rollback is written over a record a third session took since.
    Seed {
        tag: "background-third-session",
        dir: "background",
        edits: &[(
            "        return current == ownerToken ||\n",
            "        return taskId.isNotEmpty() || current == ownerToken ||\n",
        )],
        test: "aTeardownLeavesATaskAThirdSessionTookAfterAFailedRollback",
        message: "teardown overwrote a third session's record",
        failures: 1,
    },
    // A claim whose commit fails leaves nothing to put the prior record back.
    Seed {
        tag: "background-claim",
        dir: "background",
        edits: &[(
            "                    pendingRestores[request.taskId] = Pair(priorOwner, priorAccount)\n                    throw IllegalStateException(\"background schedule owners",
            "                    throw IllegalStateException(\"background schedule owners",
        )],
        test: "aRegistrationIsRefusedWhileAnEarlierRollbackStillCannotBeCommitted",
        message: "a claim whose commit failed stayed on record",
        failures: 1,
    },
];

/// Seeds: each fix removed fails the test written for it.
#[test]
#[ignore = "needs a JDK, a Kotlin compiler, Robolectric and Android 15's instrumented platform"]
fn seeded_teardown_races_fail_their_kotlin_tests() {
    for batch in SEEDS.chunks(4) {
        std::thread::scope(|scope| {
            let runs: Vec<_> = batch
                .iter()
                .map(|seed| {
                    scope.spawn(move || {
                        run_kotlin_tests(&format!("seed-{}", seed.tag), &|d, rel, source| {
                            let applies = seed.edits.iter().all(|(a, _)| source.contains(a));
                            if d == seed.dir && !rel.contains("/test/") && applies {
                                return mutated(source, seed.edits);
                            }
                            source
                        })
                    })
                })
                .collect();
            for (seed, run) in batch.iter().zip(runs) {
                let tag = seed.tag;
                let err = run.join().unwrap().unwrap_err();
                assert!(err.contains(&format!(") {}(", seed.test)), "{tag}: {err}");
                assert!(err.contains(seed.message), "{tag}: {err}");
                let summary = format!(
                    "Tests run: {KOTLIN_TEST_COUNT},  Failures: {}",
                    seed.failures
                );
                assert!(err.contains(&summary), "{tag}: {err}");
                println!("{tag}: refused by {}", seed.test);
            }
        });
    }
}
