use exact_android_shell::boundary::{BOUNDARY_ENTRIES, BOUNDARY_FINGERPRINT};

const JAVA: &str = include_str!("../java/dev/exact/shell/ExactSurfaceActivity.java");
const WORLD_SURFACE_JAVA: &str = include_str!("../java/dev/exact/shell/ExactWorldSurface.java");

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod jvm;

fn descriptor(java_type: &str) -> &str {
    match java_type {
        "void" => "V",
        "boolean" => "Z",
        "int" => "I",
        "long" => "J",
        "float" => "F",
        "String" => "Ljava/lang/String;",
        "ExactSurfaceActivity" => "Ldev/exact/shell/ExactSurfaceActivity;",
        "AssetManager" => "Landroid/content/res/AssetManager;",
        "Surface" => "Landroid/view/Surface;",
        "Insets" => "Landroid/graphics/Insets;",
        "MotionEvent" => "Landroid/view/MotionEvent;",
        "KeyEvent" => "Landroid/view/KeyEvent;",
        _ => panic!("no JNI descriptor for {java_type}"),
    }
}

fn check(java: &str) -> Result<(), String> {
    let source = java.split_whitespace().collect::<Vec<_>>().join(" ");
    let code = source.split('"').step_by(2).collect::<String>();
    let mut declarations = code.match_indices(" native ");
    for entry in BOUNDARY_ENTRIES {
        let (offset, marker) = declarations
            .next()
            .ok_or_else(|| format!("{} missing", entry.name))?;
        let source = &code[offset + marker.len()..];
        let (head, arguments) = source.split_once('(').unwrap();
        let (kind, name) = head.split_once(' ').unwrap();
        let (parameters, _) = arguments.split_once(");").unwrap();
        let types = parameters
            .split(", ")
            .filter(|s| !s.is_empty())
            .map(|pair| descriptor(pair.split_once(' ').unwrap().0))
            .collect::<String>();
        let signature = format!("({types}){}", descriptor(kind));
        if (name, parameters, signature.as_str()) != (entry.name, entry.parameters, entry.signature)
        {
            return Err(format!(
                "{} declaration differs: {name}({parameters}) {signature}",
                entry.name
            ));
        }
        assert!(!entry.units.is_empty(), "{} parameter units", entry.name);
    }
    if declarations.next().is_some() {
        return Err("unlisted native declaration".into());
    }
    let marker = "long BOUNDARY_FINGERPRINT = ";
    if source.matches(marker).count() != 1
        || !source.contains(&format!("{marker}0x{BOUNDARY_FINGERPRINT:016x}L;"))
    {
        return Err("BOUNDARY_FINGERPRINT differs".into());
    }
    Ok(())
}

#[test]
fn java_declares_the_boundary_table_verbatim() {
    check(JAVA).unwrap();
}

#[test]
fn seeded_boundary_fingerprint_drift() {
    let fingerprint = format!("0x{BOUNDARY_FINGERPRINT:016x}L");
    assert_eq!(JAVA.matches(&fingerprint).count(), 1);
    let seeded = JAVA.replace(
        &fingerprint,
        &format!("0x{:016x}L", BOUNDARY_FINGERPRINT ^ 1),
    );
    let reason = check(&seeded).unwrap_err();
    println!("{reason}");
    assert_eq!(reason, "BOUNDARY_FINGERPRINT differs");
}

#[test]
fn seeded_boundary_parameter_drift() {
    let declared =
        "nativeSurfaceChanged(long handle, long holder, int format, int width, int height, float density)";
    assert_eq!(JAVA.matches(declared).count(), 1);
    let seeded = JAVA.replace(declared, &declared.replace("int width", "long width"));
    let reason = check(&seeded).unwrap_err();
    println!("{reason}");
    assert!(reason.starts_with("nativeSurfaceChanged declaration differs:"));
}

#[test]
fn world_surface_haptics_stay_zero_permission_and_ensure_glyphs_avoids_handle_lock() {
    // Zero-permission haptics: must never call Vibrator.vibrate (requires VIBRATE permission).
    assert!(
        !WORLD_SURFACE_JAVA.contains("VIBRATOR_SERVICE")
            && !WORLD_SURFACE_JAVA.contains(".vibrate("),
        "ExactWorldSurface must use zero-permission View.performHapticFeedback without Vibrator.vibrate"
    );
    assert!(WORLD_SURFACE_JAVA.contains("target.performHapticFeedback(constant);"));

    // ensureGlyphs must publish volatile glyphs under its own lock, never acquiring handleLock
    // (which surfaceDestroyed holds while blocking for the frame thread).
    assert!(
        WORLD_SURFACE_JAVA.contains("private volatile ExactWorldGlyphs glyphs;"),
        "glyphs field must be volatile for safe double-checked locking"
    );
    let eg_start = WORLD_SURFACE_JAVA
        .find("private ExactWorldGlyphs ensureGlyphs()")
        .expect("ensureGlyphs method");
    let eg_end = eg_start
        + WORLD_SURFACE_JAVA[eg_start..]
            .find("return g;\n    }")
            .expect("ensureGlyphs body end");
    let eg_body = &WORLD_SURFACE_JAVA[eg_start..eg_end];
    assert!(
        !eg_body.contains("handleLock"),
        "ensureGlyphs must never synchronize on handleLock: {eg_body}"
    );
    assert!(
        eg_body.contains("synchronized (glyphsLock)"),
        "ensureGlyphs must synchronize on dedicated glyphsLock"
    );
}
