//! Blocking verification for LLP 1210.000 D4 Android Step 1 (`engine/core` cutover)
//! and Step 2 (greenfield Java-8 HWUI `RenderNode` applier compiled with `javac --release 8`
//! against `android-36/android.jar` + `javap` symbol & P12 zero-mutable-static checks).
//! Physical Android device execution is pending USB hardware.
use std::path::{Path, PathBuf};
use std::process::Command;

const FORBIDDEN_LEGACY_CRATES: &[&str] = &[
    concat!("exact-engine", "-interim"),
    concat!("exact", "-runner"),
    concat!("exact", "-kernel"),
    concat!("exact", "-textflow"),
    concat!("taf", "fy"),
];

const REQUIRED_CORE_CRATES: &[&str] = &[
    "exact-core-engine",
    "exact-engine-api",
    "exact-scene",
    "exact-text",
];

const REQUIRED_JNI_EXPORTS: &[&str] = &[
    "appCreate(byte[], java.lang.String, java.lang.String)",
    "appDestroy(long)",
    "sessionCreate(long, long, float, float, float, float, int[], java.lang.Runnable)",
    "sessionDestroy(long)",
    "sessionDrain(long)",
    "sessionRevisionRange(long, long, long, int)",
    "sessionAcknowledge(long, long, long, long, int, long, boolean)",
    "sessionPostInput(long, byte[])",
];

const REQUIRED_APPLIER_SYMBOLS: &[&str] = &[
    "android.graphics.RenderNode",
    "applyRevision(long, long)",
    "applyShadowLayers(java.nio.ByteBuffer)",
    "sortByPaintOrder(java.util.List<java.lang.Integer>)",
    "advanceQuietScrollFrame(int)",
    "flingScrollContainer(int, int, int, int)",
    "resolveDynamicPalette(android.content.Context)",
    "androidTierForKind(int)",
];

const REQUIRED_CONTROLS_SYMBOLS: &[&str] = &[
    "mountOrUpdateField(",
    "reconcileModalEntries(",
    "registerPredictiveBack(android.app.Activity, java.lang.Runnable)",
    "performHaptic(android.view.View, int)",
    "talkBackClassName(int)",
    "createAccessibilityDelegate(",
];

fn verify_session_manifest(manifest: &str) -> Result<(), String> {
    for legacy in FORBIDDEN_LEGACY_CRATES {
        if manifest.contains(legacy) {
            return Err(format!(
                "android/session/Cargo.toml still depends on legacy crate {legacy}"
            ));
        }
    }
    for required in REQUIRED_CORE_CRATES {
        if !manifest.contains(required) {
            return Err(format!(
                "android/session/Cargo.toml is missing required engine/core dependency {required}"
            ));
        }
    }
    Ok(())
}

fn verify_zero_mutable_statics(javap_output: &str) -> Result<(), String> {
    for line in javap_output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty()
            || trimmed.starts_with("Compiled from")
            || trimmed.starts_with("public final class")
            || trimmed.starts_with("public class")
            || trimmed.starts_with("class ")
            || trimmed == "}"
        {
            continue;
        }
        // Methods carry '('; fields end with ';' without '('.
        let is_field = trimmed.ends_with(';') && !trimmed.contains('(');
        if is_field && trimmed.contains(" static ") && !trimmed.contains(" final ") {
            return Err(format!(
                "mutable static field violates P12 session isolation: {trimmed}"
            ));
        }
    }
    Ok(())
}

fn verify_applier_javap(
    jni_javap: &str,
    applier_javap: &str,
    controls_javap: &str,
    scroll_javap: &str,
    edit_javap: &str,
) -> Result<(), String> {
    for (label, out) in [
        ("ExactJni", jni_javap),
        ("ExactApplier", applier_javap),
        ("ExactControls", controls_javap),
        ("ScrollController", scroll_javap),
        ("ExactEditText", edit_javap),
    ] {
        if out.contains("kotlin.") || out.contains("kotlinx.") {
            return Err(format!("{label} leaked Kotlin runtime dependency"));
        }
        verify_zero_mutable_statics(out)?;
    }
    for sym in REQUIRED_JNI_EXPORTS {
        if !jni_javap.contains(sym) {
            return Err(format!("ExactJni missing required JNI export {sym}"));
        }
    }
    for sym in REQUIRED_APPLIER_SYMBOLS {
        if !applier_javap.contains(sym) {
            return Err(format!(
                "ExactApplier missing required HWUI RenderNode symbol {sym}"
            ));
        }
    }
    for sym in REQUIRED_CONTROLS_SYMBOLS {
        if !controls_javap.contains(sym) {
            return Err(format!(
                "ExactControls missing required native control/TalkBack symbol {sym}"
            ));
        }
    }
    if !scroll_javap.contains("android.widget.OverScroller")
        || !scroll_javap.contains("android.widget.EdgeEffect")
    {
        return Err("ScrollController missing OverScroller or EdgeEffect".into());
    }
    if !edit_javap.contains("extends android.widget.EditText")
        || !edit_javap.contains("onCreateInputConnection(android.view.inputmethod.EditorInfo)")
    {
        return Err("ExactEditText missing native EditText or IME InputConnection".into());
    }
    Ok(())
}

fn find_javac_and_javap() -> Option<(PathBuf, PathBuf)> {
    let mut homes = Vec::new();
    if let Some(env_home) = std::env::var_os("JAVA_HOME") {
        homes.push(PathBuf::from(env_home));
    }
    for prefix in ["/opt/homebrew", "/usr/local"] {
        homes.push(Path::new(prefix).join("opt/openjdk@17/libexec/openjdk.jdk/Contents/Home"));
        homes.push(Path::new(prefix).join("opt/openjdk/libexec/openjdk.jdk/Contents/Home"));
    }
    for home in homes {
        let javac = home.join("bin/javac");
        let javap = home.join("bin/javap");
        if javac.is_file() && javap.is_file() {
            if Command::new(&javac)
                .arg("-version")
                .output()
                .is_ok_and(|o| o.status.success())
            {
                return Some((javac, javap));
            }
        }
    }
    if Command::new("javac")
        .arg("-version")
        .output()
        .is_ok_and(|o| o.status.success())
    {
        return Some((PathBuf::from("javac"), PathBuf::from("javap")));
    }
    None
}

fn find_android_jar() -> Option<PathBuf> {
    let sdk = std::env::var_os("ANDROID_HOME")
        .or_else(|| std::env::var_os("ANDROID_SDK_ROOT"))
        .map(PathBuf::from)
        .or_else(|| {
            std::env::home_dir().map(|h| {
                h.join(if cfg!(target_os = "macos") {
                    "Library/Android/sdk"
                } else {
                    "Android/Sdk"
                })
            })
        })?;
    let jar = sdk.join("platforms/android-36/android.jar");
    jar.is_file().then_some(jar)
}

fn run_javap(javap: &Path, classpath: &str, class_name: &str) -> String {
    let out = Command::new(javap)
        .args(["-p", "-cp", classpath, class_name])
        .output()
        .unwrap_or_else(|e| panic!("run javap {class_name}: {e}"));
    assert!(
        out.status.success(),
        "javap {class_name} failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn android_session_manifest_uses_engine_core_with_zero_legacy_crates() {
    let manifest = include_str!("../../session/Cargo.toml");
    verify_session_manifest(manifest).unwrap();
}

#[test]
fn seeded_legacy_engine_dependency_in_android_session_manifest_is_refused() {
    let manifest = include_str!("../../session/Cargo.toml");
    let legacy = FORBIDDEN_LEGACY_CRATES[0];
    let seeded = format!("{manifest}\n{legacy} = {{ path = \"../../engine/interim\" }}\n");
    let err = verify_session_manifest(&seeded).unwrap_err();
    assert!(err.contains(legacy), "{err}");
}

#[test]
fn android_hwui_applier_compiles_with_javac_release_8_and_passes_javap_checks() {
    let (javac, javap) = find_javac_and_javap()
        .expect("JDK 17+ javac/javap must be available to verify Java-8 Android applier");
    let android_jar =
        find_android_jar().expect("Android SDK platform android-36/android.jar must be available");

    let workspace = crate::workspace().unwrap();
    let java_dir = workspace.join("android/session/java/dev/exact/core");
    let sources = [
        java_dir.join("ExactJni.java"),
        java_dir.join("ExactControls.java"),
        java_dir.join("ExactApplier.java"),
    ];
    for src in &sources {
        assert!(
            src.is_file(),
            "missing Java applier source {}",
            src.display()
        );
    }

    let out_dir = tempfile::tempdir().unwrap();
    let compile = Command::new(&javac)
        .args(["--release", "8", "-Xlint:all", "-Werror", "-classpath"])
        .arg(&android_jar)
        .arg("-d")
        .arg(out_dir.path())
        .args(&sources)
        .output()
        .unwrap();
    assert!(
        compile.status.success(),
        "javac --release 8 failed:\n{}{}",
        String::from_utf8_lossy(&compile.stderr),
        String::from_utf8_lossy(&compile.stdout)
    );

    let cp = format!("{}:{}", out_dir.path().display(), android_jar.display());
    let jni = run_javap(&javap, &cp, "dev.exact.core.ExactJni");
    let applier = run_javap(&javap, &cp, "dev.exact.core.ExactApplier");
    let controls = run_javap(&javap, &cp, "dev.exact.core.ExactControls");
    let scroll = run_javap(&javap, &cp, "dev.exact.core.ExactApplier$ScrollController");
    let edit = run_javap(&javap, &cp, "dev.exact.core.ExactControls$ExactEditText");
    verify_applier_javap(&jni, &applier, &controls, &scroll, &edit).unwrap();
}

#[test]
fn seeded_mutable_static_in_android_applier_is_refused() {
    let seeded = "Compiled from \"ExactApplier.java\"\n\
public final class dev.exact.core.ExactApplier {\n\
  private static dev.exact.core.ExactApplier SHARED_INSTANCE;\n\
}\n";
    let err = verify_zero_mutable_statics(seeded).unwrap_err();
    assert!(err.contains("mutable static field"), "{err}");
}

#[test]
fn seeded_missing_hwui_rendernode_applier_symbol_is_refused() {
    let jni = REQUIRED_JNI_EXPORTS.join("\n");
    let applier_without_rendernode = "public final class dev.exact.core.ExactApplier {\n\
  public boolean applyRevision(long, long);\n\
  public void applyShadowLayers(java.nio.ByteBuffer);\n\
  private java.util.List<dev.exact.core.ExactApplier$SceneNode> sortByPaintOrder(java.util.List<java.lang.Integer>);\n\
  public boolean advanceQuietScrollFrame(int);\n\
  public void flingScrollContainer(int, int, int, int);\n\
  public static int[] resolveDynamicPalette(android.content.Context);\n\
  public static int androidTierForKind(int);\n\
}\n";
    let controls = REQUIRED_CONTROLS_SYMBOLS.join("\n");
    let scroll = "android.widget.OverScroller\nandroid.widget.EdgeEffect";
    let edit = "extends android.widget.EditText\nonCreateInputConnection(android.view.inputmethod.EditorInfo)";
    let err = verify_applier_javap(&jni, applier_without_rendernode, &controls, scroll, edit)
        .unwrap_err();
    assert!(err.contains("android.graphics.RenderNode"), "{err}");
}
