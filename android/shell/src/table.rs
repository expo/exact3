//! The single JNI boundary table shared between `GameActivity.java` and Rust (LLP 1183.014 N3).
//!
//! One integer digest (`TABLE_DIGEST`) derived from the class name and every native
//! method's name and JNI signature is stated on both sides and verified at library load.

/// Fully qualified JVM internal name of the shell Activity class.
pub const CLASS_NAME: &str = "org/exact/game/GameActivity";

/// One entry in the JNI boundary table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NativeMethodSpec {
    pub name: &'static str,
    pub signature: &'static str,
    pub units: &'static str,
}

/// Complete ordered table of native entry points called from `GameActivity.java`.
pub const NATIVE_METHODS: &[NativeMethodSpec] = &[
    NativeMethodSpec {
        name: "nativeCreate",
        signature: "(Ljava/lang/String;Landroid/content/res/AssetManager;Ljava/lang/String;IJJ)J",
        units: "game name (nullable), asset manager, private files dir, initial AThermal status, Unix wall ns, CLOCK_BOOTTIME ns -> shell handle",
    },
    NativeMethodSpec {
        name: "nativeSurfaceCreated",
        signature: "(JLandroid/view/Surface;IIFIIIIJ)J",
        units: "shell handle, Surface, width px, height px, density px/dp, safe insets L/T/R/B px, CLOCK_BOOTTIME ns -> window id",
    },
    NativeMethodSpec {
        name: "nativeSurfaceChanged",
        signature: "(JJIIFIIII)V",
        units: "shell handle, window id, width px, height px, density px/dp, safe insets L/T/R/B px",
    },
    NativeMethodSpec {
        name: "nativeSurfaceDestroyed",
        signature: "(JJ)V",
        units: "shell handle, window id (blocks up to 1s for frame thread release)",
    },
    NativeMethodSpec {
        name: "nativeInsetsChanged",
        signature: "(JFIIII)V",
        units: "shell handle, density px/dp, safe insets L/T/R/B px",
    },
    NativeMethodSpec {
        name: "nativeLifecycle",
        signature: "(JIJ)V",
        units: "shell handle, LifecycleKind ordinal (0..=4), CLOCK_BOOTTIME ns",
    },
    NativeMethodSpec {
        name: "nativeWindowFocus",
        signature: "(JZJ)V",
        units: "shell handle, hasWindowFocus, CLOCK_BOOTTIME ns",
    },
    NativeMethodSpec {
        name: "nativeMotionEvent",
        signature: "(JLandroid/view/MotionEvent;)V",
        units: "shell handle, Android MotionEvent (decoded via AMotionEvent_fromJava in ns)",
    },
    NativeMethodSpec {
        name: "nativeKeyEvent",
        signature: "(JLandroid/view/KeyEvent;)V",
        units: "shell handle, Android KeyEvent (decoded via AKeyEvent_fromJava in ns)",
    },
    NativeMethodSpec {
        name: "nativeTrimMemory",
        signature: "(JI)V",
        units: "shell handle, ComponentCallbacks2 trim level",
    },
    NativeMethodSpec {
        name: "nativeStartupError",
        signature: "(J)Ljava/lang/String;",
        units: "shell handle -> nullable refusal sentence",
    },
];

const fn fnv1a_bytes(mut hash: u32, bytes: &[u8]) -> u32 {
    let mut i = 0;
    while i < bytes.len() {
        hash ^= bytes[i] as u32;
        hash = hash.wrapping_mul(0x0100_0193);
        i += 1;
    }
    hash
}

const fn compute_table_digest() -> i32 {
    let mut hash: u32 = 0x811c_9dc5;
    hash = fnv1a_bytes(hash, CLASS_NAME.as_bytes());
    hash = fnv1a_bytes(hash, b"\n");
    let mut i = 0;
    while i < NATIVE_METHODS.len() {
        hash = fnv1a_bytes(hash, NATIVE_METHODS[i].name.as_bytes());
        hash = fnv1a_bytes(hash, b":");
        hash = fnv1a_bytes(hash, NATIVE_METHODS[i].signature.as_bytes());
        hash = fnv1a_bytes(hash, b"\n");
        i += 1;
    }
    hash as i32
}

/// Deterministic 32-bit digest checked at `JNI_OnLoad` and by build-host tests.
pub const TABLE_DIGEST: i32 = compute_table_digest();

/// Verify that `GameActivity.java` declares the exact `TABLE_DIGEST` and every
/// `native` method in `NATIVE_METHODS` with matching names and JNI signatures.
pub fn verify_java_source(java_src: &str) -> Result<(), String> {
    let expected_digest = format!("static final int TABLE_DIGEST = {TABLE_DIGEST};");
    if !java_src.contains(&expected_digest) {
        return Err(format!(
            "GameActivity.java TABLE_DIGEST mismatch; expected `{expected_digest}`"
        ));
    }

    let mut found = Vec::new();
    for raw_line in java_src.lines() {
        let line = raw_line.trim();
        if !line.contains(" native ") || !line.ends_with(';') {
            continue;
        }
        let Some(after_native) = line.split(" native ").nth(1) else {
            continue;
        };
        let after_native = after_native.trim_end_matches(';').trim();
        let Some(open_paren) = after_native.find('(') else {
            return Err(format!("malformed native declaration: {line}"));
        };
        let Some(close_paren) = after_native.rfind(')') else {
            return Err(format!("malformed native declaration: {line}"));
        };
        let prefix = after_native[..open_paren].trim();
        let mut parts = prefix.split_whitespace();
        let ret_ty = parts
            .next()
            .ok_or_else(|| format!("missing return type in `{line}`"))?;
        let name = parts
            .next()
            .ok_or_else(|| format!("missing method name in `{line}`"))?;
        let params_str = after_native[open_paren + 1..close_paren].trim();
        let mut sig = String::from("(");
        if !params_str.is_empty() {
            for param in params_str.split(',') {
                let ty = param
                    .split_whitespace()
                    .next()
                    .ok_or_else(|| format!("missing param type in `{line}`"))?;
                sig.push_str(java_type_to_jni(ty)?);
            }
        }
        sig.push(')');
        sig.push_str(java_type_to_jni(ret_ty)?);
        found.push((name.to_owned(), sig));
    }

    if found.len() != NATIVE_METHODS.len() {
        return Err(format!(
            "GameActivity.java declares {} native methods, Rust table has {}",
            found.len(),
            NATIVE_METHODS.len()
        ));
    }
    for (spec, (java_name, java_sig)) in NATIVE_METHODS.iter().zip(found.iter()) {
        if spec.name != java_name || spec.signature != java_sig {
            return Err(format!(
                "JNI table mismatch: Rust has `{}{}`, Java has `{}{}`",
                spec.name, spec.signature, java_name, java_sig
            ));
        }
    }
    Ok(())
}

fn java_type_to_jni(ty: &str) -> Result<&'static str, String> {
    match ty {
        "void" => Ok("V"),
        "boolean" => Ok("Z"),
        "int" => Ok("I"),
        "long" => Ok("J"),
        "float" => Ok("F"),
        "double" => Ok("D"),
        "String" => Ok("Ljava/lang/String;"),
        "Surface" => Ok("Landroid/view/Surface;"),
        "AssetManager" => Ok("Landroid/content/res/AssetManager;"),
        "MotionEvent" => Ok("Landroid/view/MotionEvent;"),
        "KeyEvent" => Ok("Landroid/view/KeyEvent;"),
        other => Err(format!(
            "unsupported JNI type `{other}` in GameActivity.java"
        )),
    }
}
