//! Stage and link package-declared native dynamic libraries for Apple bundles
//! (LLP 1203 D2).
//!
//! Apps without native package slots (such as `apps/hello`) skip staging,
//! emit no linker flags, and leave `SwiftHooks::native_lifecycle` disabled.

use crate::{run, Failure, Result};
use contract::native::{stage_native_libraries, StagedNativeLibraries};
use std::path::{Path, PathBuf};

/// Prepared native package slots and any verified dynamic libraries staged into
/// `<bundle>/Frameworks`.
#[derive(Debug, Default)]
pub(super) struct PreparedNativeLibraries {
    staged: Option<StagedNativeLibraries>,
}

impl PreparedNativeLibraries {
    /// Whether any declared native slot requires `App.swift` lifecycle hooks
    /// (`ActivePrewarm=1` deferral and `sceneDidEnterBackground` suspension).
    pub(super) fn requires_lifecycle(&self) -> bool {
        self.staged
            .as_ref()
            .is_some_and(StagedNativeLibraries::requires_lifecycle)
    }

    /// Append `-L`, `-l`, and `@executable_path/Frameworks` rpath flags to
    /// `swiftc` when one or more dynamic libraries were staged.
    pub(super) fn append_swiftc_args(&self, args: &mut Vec<String>) {
        let Some(staged) = &self.staged else {
            return;
        };
        args.extend(staged.swiftc_link_args(Some("@executable_path/Frameworks")));
    }

    /// Ad-hoc sign staged simulator frameworks before signing the outer bundle.
    pub(super) fn codesign_simulator(&self) -> Result<()> {
        let Some(staged) = &self.staged else {
            return Ok(());
        };
        for lib in &staged.libraries {
            run(
                "/usr/bin/codesign",
                &[
                    "--force".into(),
                    "--sign".into(),
                    "-".into(),
                    lib.path.display().to_string(),
                ],
            )?;
        }
        Ok(())
    }

    #[cfg(test)]
    fn library_paths(&self) -> Vec<PathBuf> {
        self.staged
            .as_ref()
            .map(|s| s.libraries.iter().map(|lib| lib.path.clone()).collect())
            .unwrap_or_default()
    }
}

/// Resolve native package slots on `app_dir`, verify and stage any prebuilt
/// dynamic libraries for `triple` into `<bundle>/Frameworks`, and return the
/// resulting link/lifecycle flags.
pub(super) fn prepare(
    reference: bool,
    app_dir: &Path,
    bundle: &Path,
    triple: &str,
) -> Result<PreparedNativeLibraries> {
    if reference {
        return Ok(PreparedNativeLibraries::default());
    }
    let rust_triple = swift_to_rust_target(triple);
    let frameworks = bundle.join("Frameworks");
    let cache = cache_dir();
    let staged = stage_native_libraries(app_dir, rust_triple, &frameworks, cache.as_deref())
        .map_err(Failure::from)?;
    if staged.slots.is_empty() {
        return Ok(PreparedNativeLibraries::default());
    }
    Ok(PreparedNativeLibraries {
        staged: Some(staged),
    })
}

fn cache_dir() -> Option<PathBuf> {
    std::env::var_os("EXACT_NATIVE_LIBRARY_CACHE").map(PathBuf::from)
}

/// Map `apple/tool`'s Swift target triple (e.g. `arm64-apple-ios17.0-simulator`)
/// onto the Rust target triple key declared in `exact.json` `native.library`.
fn swift_to_rust_target(swift_triple: &str) -> &str {
    if swift_triple.contains("ios") && swift_triple.contains("simulator") {
        if swift_triple.starts_with("x86_64") {
            "x86_64-apple-ios"
        } else {
            "aarch64-apple-ios-sim"
        }
    } else if swift_triple.contains("ios") {
        "aarch64-apple-ios"
    } else if swift_triple.contains("macos") {
        if swift_triple.starts_with("x86_64") {
            "x86_64-apple-darwin"
        } else {
            "aarch64-apple-darwin"
        }
    } else {
        swift_triple
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "exact-apple-native-libs-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn sha256_hex(bytes: &[u8]) -> String {
        let digest = Sha256::digest(bytes);
        let mut out = String::with_capacity(64);
        for b in digest {
            use std::fmt::Write;
            let _ = write!(&mut out, "{b:02x}");
        }
        out
    }

    #[test]
    fn hello_app_has_zero_native_library_overhead() {
        let hello = crate::root().join("apps/hello");
        let bundle = unique_dir("hello-bundle");
        let prepared = prepare(false, &hello, &bundle, "arm64-apple-ios17.0-simulator")
            .expect("hello has no native slots");
        assert!(!prepared.requires_lifecycle());
        let mut args = Vec::new();
        prepared.append_swiftc_args(&mut args);
        assert!(args.is_empty());
        assert!(!bundle.join("Frameworks").exists());
        let _ = fs::remove_dir_all(&bundle);
    }

    #[test]
    fn declared_native_library_stages_into_frameworks_and_enables_lifecycle() {
        let root = unique_dir("staged-app");
        let bundle = root.join("App.app");
        fs::create_dir_all(&bundle).expect("bundle dir");
        let pkg = root.join("node_modules/probe-store");
        fs::create_dir_all(pkg.join("src")).expect("pkg src");
        fs::create_dir_all(pkg.join("prebuilt")).expect("pkg prebuilt");
        let dylib_bytes = b"simulated-mach-o-dylib-bytes";
        let digest = sha256_hex(dylib_bytes);
        fs::write(pkg.join("prebuilt/libprobe_store.dylib"), dylib_bytes).expect("write dylib");
        fs::write(pkg.join("src/shim.rs"), "pub struct ProbeStore;\n").expect("write shim");
        fs::write(
            pkg.join("package.json"),
            r#"{"name":"probe-store","version":"1.0.0"}"#,
        )
        .expect("pkg package.json");
        fs::write(
            pkg.join("exact.json"),
            format!(
                r#"{{
                    "native": {{
                        "rust": "src/shim.rs",
                        "class": "ProbeStore",
                        "link": "probe_store",
                        "prewarmSafe": false,
                        "library": {{
                            "aarch64-apple-ios-sim": {{
                                "url": "prebuilt/libprobe_store.dylib",
                                "sha256": "{digest}"
                            }}
                        }}
                    }}
                }}"#
            ),
        )
        .expect("pkg exact.json");
        fs::write(
            root.join("package.json"),
            r#"{"name":"sample-app","dependencies":{"probe-store":"1.0.0"}}"#,
        )
        .expect("app package.json");

        let prepared = prepare(false, &root, &bundle, "arm64-apple-ios17.0-simulator")
            .expect("declared library should stage");
        assert!(prepared.requires_lifecycle());
        let paths = prepared.library_paths();
        assert_eq!(paths, vec![bundle.join("Frameworks/libprobe_store.dylib")]);
        assert_eq!(fs::read(&paths[0]).expect("staged bytes"), dylib_bytes);
        let mut args = Vec::new();
        prepared.append_swiftc_args(&mut args);
        assert!(args.contains(&"-lprobe_store".to_owned()));
        assert!(args.contains(&"@executable_path/Frameworks".to_owned()));

        // Flipping one byte refuses with SHA-256 mismatch.
        fs::write(pkg.join("prebuilt/libprobe_store.dylib"), b"tampered-bytes")
            .expect("tamper dylib");
        let err = prepare(false, &root, &bundle, "arm64-apple-ios17.0-simulator")
            .expect_err("tampered library must be refused");
        assert!(
            err.to_string().contains("bake-native-sha256-mismatch"),
            "unexpected error: {err}"
        );

        let _ = fs::remove_dir_all(&root);
    }
}
