use super::{BOUNDARY_ENTRIES, BOUNDARY_FINGERPRINT, JAVA};
use std::env::consts;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

mod jdk;
use jdk::{
    jdk_home, jni_platform_header, jvm_library, supported_jdk, Scratch, JDK_TOOLS, JNI_PLATFORM,
};

const ACTIVITY: &str = "dev.exact.shell.ExactSurfaceActivity";
const HARNESS: &str = "dev.exact.shell.ActivityStatusTest";
fn checked_output(command: &mut Command) -> Output {
    let output = command
        .output()
        .unwrap_or_else(|error| panic!("run {command:?}: {error}"));
    assert!(
        output.status.success(),
        "{command:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn checked(command: &mut Command) -> String {
    String::from_utf8(checked_output(command).stdout).unwrap()
}

fn jdk_fixture(label: &str, version: &str) -> Scratch {
    let fixture = Scratch::new(label);
    fs::create_dir(fixture.0.join("bin")).unwrap();
    fs::create_dir_all(fixture.0.join("include").join(JNI_PLATFORM)).unwrap();
    for tool in JDK_TOOLS {
        let tool = fixture.0.join(tool);
        fs::write(&tool, "").unwrap();
        fs::set_permissions(tool, fs::Permissions::from_mode(0o755)).unwrap();
    }
    fs::write(fixture.0.join("include/jni.h"), "").unwrap();
    fs::write(fixture.0.join(jni_platform_header()), "").unwrap();
    fs::create_dir_all(fixture.0.join("lib/server")).unwrap();
    fs::write(fixture.0.join(jvm_library()), "").unwrap();
    fs::write(
        fixture.0.join("release"),
        format!("JAVA_VERSION=\"{version}\"\n"),
    )
    .unwrap();
    fixture
}

#[test]
fn seeded_jdk_11_is_skipped_for_a_supported_installation() {
    let old = jdk_fixture("jdk-11", "11.0.29");
    let installed = jdk_home();
    assert_eq!(
        supported_jdk([old.0.clone(), installed.clone()]),
        Some(installed)
    );
}

#[test]
fn incomplete_java_17_installations_are_skipped_for_a_jdk() {
    let runtime = jdk_fixture("jdk-17-missing-file", "17.0.17");
    let installed = jdk_home();
    let selected = || supported_jdk([runtime.0.clone(), installed.clone()]);
    assert_eq!(selected(), Some(runtime.0.canonicalize().unwrap()));
    let platform_header = jni_platform_header();
    let jvm_library = jvm_library();
    let required = JDK_TOOLS.map(Path::new).into_iter().chain([
        Path::new("include/jni.h"),
        &platform_header,
        &jvm_library,
    ]);
    for file in required {
        let file_path = runtime.0.join(file);
        let saved = file_path.with_extension("hidden");
        fs::rename(&file_path, &saved).unwrap();
        assert_eq!(selected(), Some(installed.clone()), "missing {file:?}");
        fs::rename(saved, file_path).unwrap();
    }
    if unsafe { libc::geteuid() } != 0 {
        for file in [Path::new("include/jni.h"), &platform_header, &jvm_library] {
            let path = runtime.0.join(file);
            fs::set_permissions(&path, fs::Permissions::from_mode(0o0)).unwrap();
            assert_eq!(selected(), Some(installed.clone()), "unreadable {file:?}");
            fs::set_permissions(path, fs::Permissions::from_mode(0o644)).unwrap();
        }
    }
}

#[test]
fn seeded_java_activity_queuing_a_view_failure_dialog_is_refused() {
    let activity = ActivityFixture::new("queued-view-failures");
    let anchor = "private static void reportViewRefusal(IllegalStateException refused) {";
    assert_eq!(JAVA.matches(anchor).count(), 1);
    activity.compile(&JAVA.replacen(
        anchor,
        "private void reportViewRefusal(IllegalStateException refused) {\n        onNativeStatus(refused.getMessage());",
        1,
    ));
    activity.link(BOUNDARY_FINGERPRINT);
    for (case, reason) in [
        ("insets", "inset refusal ended the Activity"),
        ("extent", "holder refusal ended the Activity"),
    ] {
        let output = activity.run(case);
        let failure = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "seed passed in {case}: {failure}");
        assert!(
            failure.contains(&format!("AssertionError: {reason}")),
            "{failure}"
        );
    }
}

#[test]
fn seeded_non_executable_jdk_tools_cannot_shadow_the_working_jdk() {
    let shadow = jdk_fixture("jdk-17-non-executable", "17.0.17");
    let installed = jdk_home();
    let selected = || supported_jdk([shadow.0.clone(), installed.clone()]);
    assert_eq!(selected(), Some(shadow.0.canonicalize().unwrap()));
    let modes = if unsafe { libc::geteuid() } == 0 {
        &[0o644][..]
    } else {
        &[0o644, 0o601]
    };
    for &mode in modes {
        for tool in JDK_TOOLS {
            let path = shadow.0.join(tool);
            fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
            assert_eq!(
                selected(),
                Some(installed.clone()),
                "{tool} with mode {mode:o}"
            );
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
}

fn verify_descriptors(javap: &Path, classes: &Path) {
    let listing = checked(
        Command::new(javap)
            .arg("-s")
            .arg("-p")
            .arg("-classpath")
            .arg(classes)
            .arg(ACTIVITY),
    );
    let actual = listing
        .lines()
        .zip(listing.lines().skip(1))
        .filter_map(|(method, descriptor)| {
            let (declaration, _) = method.split_once('(')?;
            let name = declaration.split_whitespace().last()?;
            (method.contains(" native ") || name == "onNativeStatus").then(|| {
                (
                    name,
                    descriptor.trim().strip_prefix("descriptor: ").unwrap(),
                )
            })
        })
        .collect::<Vec<_>>();
    let expected = BOUNDARY_ENTRIES
        .iter()
        .map(|entry| (entry.name, entry.signature))
        .chain([("onNativeStatus", "(Ljava/lang/String;)V")])
        .collect::<Vec<_>>();
    assert_eq!(actual, expected);
}

struct ActivityFixture {
    home: PathBuf,
    classes: Scratch,
    sources: PathBuf,
}

#[test]
fn seeded_unit_density_is_refused_by_both_native_view_callbacks() {
    let activity = ActivityFixture::new("unit-density");
    let anchor = "return getResources().getDisplayMetrics().density;";
    assert_eq!(JAVA.matches(anchor).count(), 1);
    activity.compile(&JAVA.replacen(anchor, "return 1.0f;", 1));
    activity.link(BOUNDARY_FINGERPRINT);
    for (case, entry) in [
        ("insets", "nativeInsets"),
        ("extent", "nativeSurfaceChanged"),
    ] {
        let output = activity.run(case);
        assert!(!output.status.success(), "unit density passed in {case}");
        let failure = String::from_utf8_lossy(&output.stderr);
        assert!(
            failure.contains(&format!(
                "AssertionError: {entry} received the wrong display density"
            )),
            "{failure}"
        );
    }
}

impl ActivityFixture {
    fn new(label: &str) -> Self {
        Self {
            home: jdk_home(),
            classes: Scratch::new(label),
            sources: Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/jvm"),
        }
    }

    fn compile(&self, activity: &str) {
        let classes = &self.classes.0;
        let source = classes.join("ExactSurfaceActivity.java");
        fs::write(&source, activity).unwrap();
        checked(
            Command::new(self.home.join("bin/javac"))
                .args(["--release", "17", "-sourcepath"])
                .arg(&self.sources)
                .arg("-d")
                .arg(classes)
                .arg("-h")
                .arg(classes)
                .arg(&source)
                .arg(self.sources.join("dev/exact/shell/ActivityStatusTest.java")),
        );
    }

    fn link(&self, fingerprint: u64) {
        let classes = &self.classes.0;
        let includes = self.home.join("include");
        checked(
            Command::new("cc")
                .args(["-shared", "-fPIC", "-I"])
                .arg(&includes)
                .arg("-I")
                .arg(includes.join(JNI_PLATFORM))
                .arg("-I")
                .arg(classes)
                .arg(format!("-DBOUNDARY_FINGERPRINT=0x{fingerprint:016x}ULL"))
                .arg(self.sources.join("native.c"))
                .arg("-o")
                .arg(classes.join(format!(
                    "{}exact_surface{}",
                    consts::DLL_PREFIX,
                    consts::DLL_SUFFIX
                ))),
        );
    }

    fn run(&self, case: &str) -> Output {
        let classes = &self.classes.0;
        Command::new(self.home.join("bin/java"))
            .arg(format!("-Djava.library.path={}", classes.display()))
            .arg("-cp")
            .arg(classes)
            .args([HARNESS, case])
            .output()
            .unwrap()
    }
}

#[test]
fn world_forwards_removals_only_while_ready_and_unregisters_before_teardown() {
    let fixture = ActivityFixture::new("world-input");
    fixture.compile(JAVA);
    let classes = &fixture.classes.0;
    checked(
        Command::new(fixture.home.join("bin/javac"))
            .args(["--release", "17", "-sourcepath"])
            .arg(&fixture.sources)
            .arg("-d")
            .arg(classes)
            .arg(
                fixture
                    .sources
                    .join("../../java/dev/exact/shell/ExactWorldSurface.java"),
            )
            .arg(fixture.sources.join("dev/exact/shell/WorldInputTest.java")),
    );
    fixture.link(BOUNDARY_FINGERPRINT);
    checked(
        Command::new(fixture.home.join("bin/java"))
            .arg(format!("-Djava.library.path={}", classes.display()))
            .arg("-cp")
            .arg(classes)
            .arg("dev.exact.shell.WorldInputTest"),
    );
}

#[test]
fn java_activity_shows_and_dismisses_launch_and_frame_failures() {
    let activity = ActivityFixture::new("activity");
    activity.compile(JAVA);
    verify_descriptors(&activity.home.join("bin/javap"), &activity.classes.0);
    activity.link(BOUNDARY_FINGERPRINT);
    for case in ["launch", "worker-launch", "frame"] {
        let output = activity.run(case);
        assert!(
            output.status.success(),
            "{case}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            String::from_utf8(output.stdout).unwrap().trim(),
            format!("{case} displayed the exact failure and finished on dismissal")
        );
    }

    for (anchor, replacement, failures) in [
        (
            "failureDialog.show();",
            "",
            [
                "no dialog was shown for Choose a supported game.",
                "no dialog was shown for Choose a supported game.",
                "no dialog was shown for Restore the Android display surface.",
            ],
        ),
        (
            "dialog -> finish()",
            "dialog -> {}",
            ["dismissal did not finish the Activity once"; 3],
        ),
    ] {
        assert_eq!(JAVA.matches(anchor).count(), 1);
        activity.compile(&JAVA.replacen(anchor, replacement, 1));
        for (case, reason) in ["launch", "worker-launch", "frame"]
            .into_iter()
            .zip(failures)
        {
            let output = activity.run(case);
            assert!(!output.status.success(), "seed passed in {case}");
            let failure = String::from_utf8(output.stderr).unwrap();
            assert!(
                failure.contains(&format!("AssertionError: {reason}")),
                "{failure}"
            );
        }
    }
}

#[test]
fn java_activity_rejects_mismatched_fingerprint_before_native_open() {
    let activity = ActivityFixture::new("fingerprint");
    activity.compile(JAVA);
    activity.link(BOUNDARY_FINGERPRINT ^ 1);
    let output = activity.run("fingerprint");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim(),
        "fingerprint mismatch raised LinkageError before nativeOpen"
    );
}

#[test]
fn seeded_java_activity_bypassing_fingerprint_reaches_native_open() {
    let activity = ActivityFixture::new("fingerprint-bypass");
    let anchor = "nativeBoundaryFingerprint() != BOUNDARY_FINGERPRINT";
    assert_eq!(JAVA.matches(anchor).count(), 1);
    activity.compile(&JAVA.replacen(anchor, "false", 1));
    activity.link(BOUNDARY_FINGERPRINT ^ 1);
    let output = activity.run("fingerprint");
    assert!(!output.status.success());
    let failure = String::from_utf8(output.stderr).unwrap();
    let reason = "AssertionError: fingerprint mismatch reached nativeOpen 1 time(s)";
    assert!(failure.contains(reason), "{failure}");
    println!("{reason}");
}

#[test]
fn seeded_java_activity_dispatching_before_readiness_reaches_native_key() {
    let activity = ActivityFixture::new("readiness-bypass");
    let anchor = "(ready && handle != 0 && nativeKey(handle, event))";
    assert_eq!(JAVA.matches(anchor).count(), 1);
    activity.compile(&JAVA.replacen(anchor, "(handle != 0 && nativeKey(handle, event))", 1));
    activity.link(BOUNDARY_FINGERPRINT);
    let output = activity.run("frame");
    assert!(!output.status.success());
    let failure = String::from_utf8(output.stderr).unwrap();
    let reason = "AssertionError: key reached native before the ready callback";
    assert!(failure.contains(reason), "{failure}");
    println!("{reason}");
}

#[test]
fn seeded_java_touch_listener_omission_and_changed_returns_are_refused() {
    let activity = ActivityFixture::new("touch-dispatch");
    let anchor = "        view.setOnTouchListener((surface, event) -> ready && handle != 0 && nativeTouch(handle, event));";
    assert_eq!(JAVA.matches(anchor).count(), 1);
    for (replacement, reason) in [
        ("", "touch did not reach native once after main-thread readiness"),
        (
            "        view.setOnTouchListener((surface, event) -> ready && handle != 0 && nativeTouch(handle, event) && false);",
            "touch listener did not propagate the native result",
        ),
        (
            "        view.setOnTouchListener((surface, event) -> ready && handle != 0 && (nativeTouch(handle, event) || true));",
            "touch listener did not propagate the native refusal",
        ),
    ] {
        activity.compile(&JAVA.replacen(anchor, replacement, 1));
        activity.link(BOUNDARY_FINGERPRINT);
        let output = activity.run("frame");
        let failure = String::from_utf8(output.stderr).unwrap();
        assert!(!output.status.success());
        assert!(failure.contains(&format!("AssertionError: {reason}")), "{failure}");
        println!("{reason}");
    }
}

#[test]
fn java_activity_preserves_insets_on_refusal_and_forwards_ordered_extents() {
    let activity = ActivityFixture::new("view-reports");
    activity.compile(JAVA);
    activity.link(BOUNDARY_FINGERPRINT);
    for (case, expected) in [
        ("insets", "Supply nonnegative WindowInsets sides."),
        ("extent", "Supply nonnegative SurfaceHolder extents."),
    ] {
        let output = activity.run(case);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{stderr}");
        let diagnostics: Vec<_> = stderr
            .lines()
            .filter_map(|line| line.strip_prefix("ExactSurfaceActivity: "))
            .collect();
        assert_eq!(diagnostics, [expected], "{stderr}");
    }
}

#[test]
fn seeded_java_activity_rethrowing_view_refusals_escapes_each_callback() {
    let activity = ActivityFixture::new("fatal-view-reports");
    let anchor = "Log.w(\"ExactSurfaceActivity\", refused.getMessage());";
    assert_eq!(JAVA.matches(anchor).count(), 1);
    activity.compile(&JAVA.replacen(anchor, "throw refused;", 1));
    activity.link(BOUNDARY_FINGERPRINT);
    for (case, reason, callback) in [
        (
            "insets",
            "Supply nonnegative WindowInsets sides.",
            "android.view.SurfaceView.dispatchApplyWindowInsets",
        ),
        (
            "extent",
            "Supply nonnegative SurfaceHolder extents.",
            "dev.exact.shell.ExactSurfaceActivity.surfaceChanged",
        ),
    ] {
        let output = activity.run(case);
        assert!(!output.status.success());
        let failure = String::from_utf8(output.stderr).unwrap();
        assert!(
            failure.contains(&format!("IllegalStateException: {reason}")),
            "{failure}"
        );
        assert!(failure.contains(&format!("at {callback}")), "{failure}");
    }
}

#[test]
fn seeded_java_activity_swapping_holder_axes_reaches_native_with_wrong_extent() {
    let activity = ActivityFixture::new("swapped-holder-axes");
    let anchor = "nativeSurfaceChanged(handle, token, format, width, height, density())";
    assert_eq!(JAVA.matches(anchor).count(), 1);
    activity.compile(&JAVA.replacen(
        anchor,
        "nativeSurfaceChanged(handle, token, format, height, width, density())",
        1,
    ));
    activity.link(BOUNDARY_FINGERPRINT);
    let output = activity.run("extent");
    assert!(!output.status.success());
    let failure = String::from_utf8(output.stderr).unwrap();
    assert!(
        failure.contains("AssertionError: surfaceChanged delivered 200 x 100"),
        "{failure}"
    );
}

#[test]
fn seeded_java_activity_omitting_holder_registration_receives_no_extent_callbacks() {
    let activity = ActivityFixture::new("missing-holder-callback");
    let anchor = "        view.getHolder().addCallback(this);";
    assert_eq!(JAVA.matches(anchor).count(), 1);
    activity.compile(&JAVA.replacen(anchor, "", 1));
    activity.link(BOUNDARY_FINGERPRINT);
    let output = activity.run("extent");
    assert!(!output.status.success());
    let failure = String::from_utf8(output.stderr).unwrap();
    assert!(
        failure.contains("AssertionError: surfaceCreated did not reach native once"),
        "{failure}"
    );
}

#[test]
fn java_holder_listener_names_each_window_and_uses_the_returned_handle() {
    let activity = ActivityFixture::new("holders");
    activity.compile(JAVA);
    activity.link(BOUNDARY_FINGERPRINT);
    let output = activity.run("holders");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn seeded_java_holder_listener_omitting_destruction_is_refused() {
    let activity = ActivityFixture::new("missing-holder-destruction");
    let anchor =
        "if (handle != 0 && token != null) handle = nativeSurfaceDestroyed(handle, token);";
    assert_eq!(JAVA.matches(anchor).count(), 1);
    activity.compile(&JAVA.replacen(anchor, "", 1));
    activity.link(BOUNDARY_FINGERPRINT);
    let output = activity.run("holders");
    assert!(!output.status.success());
    let failure = String::from_utf8(output.stderr).unwrap();
    assert!(
        failure.contains("AssertionError: surfaceDestroyed did not reach native once"),
        "{failure}"
    );
}

#[test]
fn seeded_java_activity_swapping_inset_types_misroutes_the_rectangles() {
    let activity = ActivityFixture::new("swapped-inset-types");
    let status = "insets.getInsetsIgnoringVisibility(WindowInsets.Type.statusBars())";
    let navigation = "insets.getInsetsIgnoringVisibility(WindowInsets.Type.navigationBars())";
    let anchor = format!("{status},\n                        {navigation},");
    assert_eq!(JAVA.matches(&anchor).count(), 1);
    activity.compile(&JAVA.replacen(
        &anchor,
        &format!("{navigation},\n                        {status},"),
        1,
    ));
    activity.link(BOUNDARY_FINGERPRINT);
    let output = activity.run("insets");
    assert!(!output.status.success());
    let failure = String::from_utf8(output.stderr).unwrap();
    assert!(
        failure.contains(
            "AssertionError: JNI did not receive status, navigation, caption and cutout in order"
        ),
        "{failure}"
    );
}

#[test]
fn seeded_java_activity_ignoring_failure_before_readiness_loses_worker_refusal() {
    let fixture = ActivityFixture::new("activity-worker-refusal-seed");
    let anchor = "ready = failure == null;";
    assert_eq!(JAVA.matches(anchor).count(), 1);
    fixture.compile(&JAVA.replacen(anchor,
        "if (!ready && handle != 0 && failure != null) return;\n            ready = failure == null;", 1));
    fixture.link(BOUNDARY_FINGERPRINT);
    for case in ["launch", "frame"] {
        let output = fixture.run(case);
        assert!(
            output.status.success(),
            "{case}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let output = fixture.run("worker-launch");
    assert!(!output.status.success());
    let failure = String::from_utf8_lossy(&output.stderr);
    assert!(
        failure.contains("AssertionError: no dialog was shown for Choose a supported game."),
        "{failure}"
    );
}

#[test]
fn java_activity_forwards_the_ordered_lifecycle_with_and_without_a_game_extra() {
    let fixture = ActivityFixture::new("activity-lifecycle");
    fixture.compile(JAVA);
    fixture.link(BOUNDARY_FINGERPRINT);
    for case in ["lifecycle", "default"] {
        let output = fixture.run(case);
        assert!(
            output.status.success(),
            "{case}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn seeded_java_activity_changing_jni_lifecycle_order_is_refused() {
    let open = r#"handle = nativeOpen(this, getIntent().getStringExtra("game"), getAssets(), getFilesDir().getAbsolutePath());"#;
    let duplicate_open = format!("{open}\n        {open}");
    for (anchor, replacement, observed) in [
        (
            open,
            duplicate_open.as_str(),
            "open;open;start:1;focus=true:1;resume:1;focus=false:1;pause:1;stop:1;destroy:1;",
        ),
        (
            "nativeStop(handle);",
            "{}",
            "open;start:1;focus=true:1;resume:1;focus=false:1;pause:1;destroy:1;",
        ),
        (
            "nativeWindowFocus(handle, focused);",
            "{}",
            "open;start:1;resume:1;pause:1;stop:1;destroy:1;",
        ),
        (
            "handle = nativeDestroy(handle);",
            "{}",
            "open;start:1;focus=true:1;resume:1;focus=false:1;pause:1;stop:1;",
        ),
    ] {
        assert_eq!(JAVA.matches(anchor).count(), 1);
        let fixture = ActivityFixture::new("activity-lifecycle-seed");
        fixture.compile(&JAVA.replacen(anchor, replacement, 1));
        fixture.link(BOUNDARY_FINGERPRINT);
        let output = fixture.run("lifecycle");
        assert!(!output.status.success());
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            error.contains(&format!("wrong JNI lifecycle order: {observed}")),
            "{error}"
        );
    }
}
