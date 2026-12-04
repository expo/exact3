//! Named native package slots and prebuilt dynamic library validation
//! (LLP 1154 D2/D3, LLP 1203 D2).
//!
//! Direct dependencies whose `exact.json` at the package root declares
//! `"native": {"rust": <root file>, "class": <type>, …}` each occupy a slot
//! keyed by package name, so multiple native storage or platform packages
//! coexist in one app without a single-slot collision. When `"link"` or
//! `"library"` is declared, each target triple maps to `{ "url", "sha256" }`
//! and is validated strictly at build time before any artifact is linked.

use crate::package_views::{dependencies, export, read};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

/// One prebuilt target dynamic-library artifact declared under
/// `native.library.<target_triple>` (LLP 1203 D2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryArtifact {
    /// Download URL for the prebuilt dynamic library archive or binary.
    pub url: String,
    /// Expected 64-character lowercase hexadecimal SHA-256 digest.
    pub sha256: String,
}

/// Validated prebuilt dynamic-library specification on a package's `native`
/// declaration (LLP 1203 D2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeLibrarySpec {
    /// Dynamic library link stem (`<link>.framework`, `lib<link>.so`, etc.).
    pub link: String,
    /// Whether the shim may initialize during `ActivePrewarm=1` launch.
    pub prewarm_safe: bool,
    /// Map from target triple to prebuilt artifact descriptor.
    pub library: BTreeMap<String, LibraryArtifact>,
}

/// One package that fills a named native slot of an app.
#[derive(Debug, Clone, PartialEq)]
pub struct NativeSlot {
    /// The package's name, used as the slot key and in diagnostics.
    pub package: String,
    /// Its `exact.json`.
    pub declaration: PathBuf,
    /// The shim's root file, absolute: the `#[path]` is read from OUT_DIR.
    pub root: PathBuf,
    /// The type in it that implements `exact_js::NativeModule` and has
    /// `fn new(app: &str) -> Self`.
    pub class: String,
    /// Whether the package opts into running initialization under
    /// `ActivePrewarm=1` (defaults to `false`).
    pub prewarm_safe: bool,
    /// Validated `native.link` and `native.library` specification, when declared.
    pub library: Option<NativeLibrarySpec>,
    /// The raw declaration's `native` object.
    pub native: Value,
}

/// What [`native_slot`] chose, and every file it read to choose: a change to
/// any of them asks for the choice again (`cargo:rerun-if-changed`).
#[derive(Debug, Clone, PartialEq)]
pub struct NativeSelection {
    /// The package that fills the single slot, if one does.
    pub slot: Option<NativeSlot>,
    /// The app's `package.json`, each direct dependency's `package.json` and
    /// its `exact.json`, or its directory where it has none, and the chosen
    /// shim's root.
    pub watched: Vec<PathBuf>,
}

/// What [`native_slots`] discovered across all direct dependencies, sorted
/// deterministically by package name, and every file read to make the choice.
#[derive(Debug, Clone, PartialEq)]
pub struct NativeSlotsSelection {
    /// Every package declaring `native`, sorted by package name.
    pub slots: Vec<NativeSlot>,
    /// The app's `package.json`, each direct dependency's `package.json` and
    /// its `exact.json`, or its directory where it has none, and each chosen
    /// shim's root.
    pub watched: Vec<PathBuf>,
}

/// All direct dependencies of `app_root` that declare `native`, keyed and
/// sorted deterministically by package name (LLP 1203 D2).
///
/// Multiple packages declaring `native` coexist cleanly provided their
/// `native.link` stems are distinct (`bake-native-link-collision`). Malformed
/// declarations, missing dependencies, invalid link stems, and invalid SHA-256
/// digests are refused before build execution.
pub fn native_slots(app_root: &Path) -> Result<NativeSlotsSelection, String> {
    // Absolute, so the search walks past a relative root (`../../..`).
    let app_root =
        std::fs::canonicalize(app_root).map_err(|e| format!("{}: {e}", app_root.display()))?;
    let mut watched: Vec<PathBuf> = (app_root.ancestors())
        .map(|dir| dir.join("package.json"))
        .find(|file| file.is_file())
        .into_iter()
        .collect();
    let mut names = dependencies(&app_root);
    names.sort();
    names.dedup();

    let mut slots: Vec<NativeSlot> = Vec::new();
    let mut link_owners: HashMap<String, String> = HashMap::new();

    for name in names {
        let dir = (app_root.ancestors())
            .map(|a| a.join("node_modules").join(&name))
            .find(|candidate| candidate.join("package.json").is_file())
            .ok_or_else(|| {
                format!(
                    "bake-native-missing: the app depends on {name}, which is not installed: run bun install"
                )
            })?;
        watched.push(dir.join("package.json"));
        let declaration = dir.join("exact.json");
        let exported = (read(&dir.join("package.json")).as_ref())
            .and_then(|manifest| export(&manifest["exports"], ".").map(|main| dir.join(main)))
            .filter(|main| main.ends_with("exact.json") && !main.is_file());
        if let Some(missing) = exported {
            return Err(format!(
                "bake-native-declaration: {name}'s package.json exports {}, which does not exist",
                missing.display()
            ));
        }
        let text = match std::fs::read_to_string(&declaration) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                // Cargo scans a watched directory for a newer file, so the
                // declaration appearing there asks for the choice again.
                watched.push(dir);
                continue;
            }
            Err(e) => {
                return Err(format!(
                    "bake-native-declaration: {name}'s exact.json ({}) cannot be read: {e}",
                    declaration.display()
                ))
            }
        };
        watched.push(declaration.clone());
        let json: Value = serde_json::from_str(&text).map_err(|e| {
            format!(
                "bake-native-declaration: {name}'s exact.json ({}) is not JSON: {e}",
                declaration.display()
            )
        })?;
        let native = &json["native"];
        if native.is_null() {
            continue;
        }
        if !native.is_object() {
            return Err(format!(
                "bake-native-declaration: {} declares \"native\" as a non-object value",
                declaration.display()
            ));
        }
        let file = native["rust"].as_str().ok_or_else(|| {
            format!(
                "bake-native-source: {} declares \"native\" with no \"rust\", the shim's root file",
                declaration.display()
            )
        })?;
        let class = native["class"]
            .as_str()
            .filter(|class| {
                !class.is_empty()
                    && class.split("::").all(|part| {
                        part.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                            && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                    })
            })
            .ok_or_else(|| {
                format!(
                    "bake-native-class: {} declares \"native\" with no \"class\" naming a Rust type in {file}",
                    declaration.display()
                )
            })?;
        let prewarm_safe = parse_prewarm_safe(native, &declaration)?;
        let library = parse_library_spec(native, prewarm_safe, &declaration)?;
        if let Some(spec) = &library {
            if let Some(existing) = link_owners.insert(spec.link.clone(), name.clone()) {
                return Err(format!(
                    "bake-native-link-collision: {existing} and {name} both declare native.link \"{}\": give each native package a distinct dynamic library stem",
                    spec.link
                ));
            }
        }
        let root = std::fs::canonicalize(dir.join(file)).map_err(|e| {
            format!(
                "bake-native-source: {} names {file}: {e}",
                declaration.display()
            )
        })?;
        watched.push(root.clone());
        slots.push(NativeSlot {
            package: name,
            declaration,
            root,
            class: class.to_owned(),
            prewarm_safe,
            library,
            native: native.clone(),
        });
    }
    Ok(NativeSlotsSelection { slots, watched })
}

/// The single package among the app's direct dependencies that declares
/// `native`, if one does; refused by name when two do (`bake-native-twice`).
///
/// New multi-slot callers should use [`native_slots`].
pub fn native_slot(app_root: &Path) -> Result<NativeSelection, String> {
    let NativeSlotsSelection { slots, watched } = native_slots(app_root)?;
    if slots.len() > 1 {
        return Err(format!(
            "bake-native-twice: {} and {} each declare a native module (exact.json \"native\"), and an app has one: depend on one of them",
            slots[0].package, slots[1].package
        ));
    }
    Ok(NativeSelection {
        slot: slots.into_iter().next(),
        watched,
    })
}

/// Look up the prebuilt dynamic library artifact for `target_triple` on `slot`,
/// refusing uncovered targets visibly (`bake-native-target-missing`).
pub fn validate_library_for_target<'a>(
    slot: &'a NativeSlot,
    target_triple: &str,
) -> Result<&'a LibraryArtifact, String> {
    if !is_valid_target_triple(target_triple) {
        return Err(format!(
            "bake-native-target-missing: {} requested invalid target triple \"{target_triple}\"",
            slot.package
        ));
    }
    let Some(spec) = &slot.library else {
        return Err(format!(
            "bake-native-target-missing: {} declares no native.library map for target {target_triple}: add \"link\" and \"library\" entries to {}",
            slot.package,
            slot.declaration.display()
        ));
    };
    spec.library.get(target_triple).ok_or_else(|| {
        let declared: Vec<&str> = spec.library.keys().map(String::as_str).collect();
        format!(
            "bake-native-target-missing: {} declares no native.library artifact for target {target_triple} (declared targets: {}) in {}",
            slot.package,
            if declared.is_empty() {
                "<none>".to_owned()
            } else {
                declared.join(", ")
            },
            slot.declaration.display()
        )
    })
}

/// Verify downloaded dynamic library bytes against an expected 64-character
/// lowercase hexadecimal SHA-256 digest (`bake-native-sha256-mismatch`).
pub fn verify_library_sha256(bytes: &[u8], expected_hex: &str) -> Result<(), String> {
    if !is_valid_sha256_hex(expected_hex) {
        return Err(format!(
            "bake-native-sha256-malformed: expected 64 lowercase hex characters for SHA-256 digest, got \"{expected_hex}\""
        ));
    }
    let actual = sha256_hex(bytes);
    if actual != expected_hex {
        return Err(format!(
            "bake-native-sha256-mismatch: artifact SHA-256 digest mismatch: expected {expected_hex}, got {actual}"
        ));
    }
    Ok(())
}

fn parse_prewarm_safe(native: &Value, declaration: &Path) -> Result<bool, String> {
    match native.get("prewarmSafe") {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err(format!(
            "bake-native-prewarm-safe: {} declares \"prewarmSafe\" with a non-boolean value: set true or false",
            declaration.display()
        )),
    }
}

fn parse_library_spec(
    native: &Value,
    prewarm_safe: bool,
    declaration: &Path,
) -> Result<Option<NativeLibrarySpec>, String> {
    let link_val = native.get("link").filter(|v| !v.is_null());
    let lib_val = native.get("library").filter(|v| !v.is_null());
    if link_val.is_none() && lib_val.is_none() {
        return Ok(None);
    }
    let link = link_val
        .and_then(Value::as_str)
        .filter(|s| is_valid_link_stem(s))
        .ok_or_else(|| {
            format!(
                "bake-native-link: {} must declare a valid non-empty \"link\" stem ([A-Za-z_][A-Za-z0-9_-]*)",
                declaration.display()
            )
        })?
        .to_owned();
    let Some(map) = lib_val.and_then(Value::as_object) else {
        return Err(format!(
            "bake-native-library: {} declares \"link\" without a \"library\" object mapping target triples to {{ url, sha256 }}",
            declaration.display()
        ));
    };
    let mut library = BTreeMap::new();
    for (triple, entry) in map {
        if !is_valid_target_triple(triple) {
            return Err(format!(
                "bake-native-library: {} declares invalid target triple \"{triple}\" in native.library",
                declaration.display()
            ));
        }
        let Some(obj) = entry.as_object() else {
            return Err(format!(
                "bake-native-library: {} entry native.library[\"{triple}\"] must be an object with \"url\" and \"sha256\"",
                declaration.display()
            ));
        };
        let url = obj
            .get("url")
            .and_then(Value::as_str)
            .filter(|u| !u.is_empty() && !u.chars().any(|c| c.is_whitespace() || c.is_control()))
            .ok_or_else(|| {
                format!(
                    "bake-native-library-url: {} entry native.library[\"{triple}\"] must declare a non-empty \"url\" without whitespace",
                    declaration.display()
                )
            })?
            .to_owned();
        let sha256 = obj
            .get("sha256")
            .and_then(Value::as_str)
            .filter(|s| is_valid_sha256_hex(s))
            .ok_or_else(|| {
                format!(
                    "bake-native-sha256-malformed: {} entry native.library[\"{triple}\"] must declare a 64-character lowercase hex \"sha256\" digest",
                    declaration.display()
                )
            })?
            .to_owned();
        library.insert(triple.clone(), LibraryArtifact { url, sha256 });
    }
    Ok(Some(NativeLibrarySpec {
        link,
        prewarm_safe,
        library,
    }))
}

fn is_valid_link_stem(stem: &str) -> bool {
    let mut chars = stem.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
}

fn is_valid_target_triple(triple: &str) -> bool {
    !triple.is_empty()
        && triple
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn is_valid_sha256_hex(hex: &str) -> bool {
    hex.len() == 64 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}
