//! Prebuilt dynamic library resolution, SHA-256 verification, and staging
//! for named native package slots (LLP 1203 D2).
//!
//! Apps without native package slots incur zero work and emit no files or
//! linker flags. Apps that depend on packages declaring `native.library`
//! validate target coverage and verify every artifact's SHA-256 digest before
//! staging it for the platform linker.

use super::slot::{
    native_slots, validate_library_for_target, verify_library_sha256, NativeSlot,
    NativeSlotsSelection,
};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Component, Path, PathBuf};

/// One verified prebuilt dynamic library staged for linking and bundling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedNativeLibrary {
    /// Owning package name.
    pub package: String,
    /// Dynamic library link stem (passed to `-l<link>`).
    pub link: String,
    /// Target triple the artifact was validated against.
    pub target_triple: String,
    /// Verified 64-character lowercase hex SHA-256 digest.
    pub sha256: String,
    /// Directory containing the staged library (`-L <search_dir>`).
    pub search_dir: PathBuf,
    /// Staged dynamic library filename (`lib<link>.dylib`, `lib<link>.so`, `<link>.dll`).
    pub filename: String,
    /// Full path to the staged dynamic library on disk.
    pub path: PathBuf,
}

/// Resolved native slots and any verified, staged dynamic libraries for a target.
#[derive(Debug, Clone, PartialEq)]
pub struct StagedNativeLibraries {
    /// Every declared native slot on the app, sorted by package name.
    pub slots: Vec<NativeSlot>,
    /// Verified dynamic libraries staged into `stage_dir`, in slot order.
    pub libraries: Vec<StagedNativeLibrary>,
    /// Every manifest, shim root, and local library file read during resolution.
    pub watched: Vec<PathBuf>,
}

impl StagedNativeLibraries {
    /// Whether any native package slot is declared on the app and therefore
    /// requires host lifecycle suspension hooks (LLP 1203 D2).
    pub fn requires_lifecycle(&self) -> bool {
        !self.slots.is_empty()
    }

    /// Linker arguments for `swiftc` (`-L`, `-l`, and optional `@executable_path` rpath).
    pub fn swiftc_link_args(&self, rpath: Option<&str>) -> Vec<String> {
        if self.libraries.is_empty() {
            return Vec::new();
        }
        let mut args = Vec::new();
        let mut dirs = BTreeSet::new();
        for lib in &self.libraries {
            if dirs.insert(lib.search_dir.clone()) {
                args.push("-L".to_owned());
                args.push(lib.search_dir.display().to_string());
            }
            args.push(format!("-l{}", lib.link));
        }
        if let Some(rpath) = rpath {
            args.extend([
                "-Xlinker".to_owned(),
                "-rpath".to_owned(),
                "-Xlinker".to_owned(),
                rpath.to_owned(),
            ]);
        }
        args
    }

    /// Linker arguments for `cc` / `clang` (`-L`, `-l`, and optional `-Wl,-rpath`).
    pub fn cc_link_args(&self, rpath: Option<&str>) -> Vec<String> {
        if self.libraries.is_empty() {
            return Vec::new();
        }
        let mut args = Vec::new();
        let mut dirs = BTreeSet::new();
        for lib in &self.libraries {
            if dirs.insert(lib.search_dir.clone()) {
                args.push("-L".to_owned());
                args.push(lib.search_dir.display().to_string());
            }
            args.push(format!("-l{}", lib.link));
        }
        if let Some(rpath) = rpath {
            args.push(format!("-Wl,-rpath,{rpath}"));
        }
        args
    }
}

/// Platform dynamic-library filename for `link` on `target_triple`.
pub fn library_filename(link: &str, target_triple: &str) -> String {
    if target_triple.contains("apple") || target_triple.contains("darwin") {
        format!("lib{link}.dylib")
    } else if target_triple.contains("windows") {
        format!("{link}.dll")
    } else {
        format!("lib{link}.so")
    }
}

/// Whether `app_root` declares any native package slots that require host
/// suspension lifecycle hooks. Returns `Ok(false)` immediately when no
/// `package.json` exists in `app_root`'s ancestors.
pub fn native_lifecycle_required(app_root: &Path) -> Result<bool, String> {
    if !has_package_manifest(app_root) {
        return Ok(false);
    }
    Ok(!native_slots(app_root)?.slots.is_empty())
}

/// Resolve every declared native slot for `app_root`, validate target coverage
/// and SHA-256 digests for slots that declare `native.library`, and stage the
/// verified dynamic libraries into `stage_dir`.
///
/// When `app_root` has no `package.json` or no native slots, no directories or
/// files are created.
pub fn stage_native_libraries(
    app_root: &Path,
    target_triple: &str,
    stage_dir: &Path,
    cache_dir: Option<&Path>,
) -> Result<StagedNativeLibraries, String> {
    if !has_package_manifest(app_root) {
        return Ok(StagedNativeLibraries {
            slots: Vec::new(),
            libraries: Vec::new(),
            watched: Vec::new(),
        });
    }
    let NativeSlotsSelection { slots, mut watched } = native_slots(app_root)?;
    let mut libraries = Vec::new();
    for slot in &slots {
        let Some(spec) = &slot.library else {
            continue;
        };
        let artifact = validate_library_for_target(slot, target_triple)?;
        let filename = library_filename(&spec.link, target_triple);
        let (bytes, source_path) = read_library_bytes(
            slot,
            target_triple,
            &artifact.url,
            &artifact.sha256,
            &filename,
            cache_dir,
        )?;
        if let Some(source_path) = source_path {
            watched.push(source_path);
        }
        verify_library_sha256(&bytes, &artifact.sha256).map_err(|err| {
            format!(
                "{err} (package {}, target {target_triple}, url {})",
                slot.package, artifact.url
            )
        })?;
        fs::create_dir_all(stage_dir).map_err(|e| {
            format!(
                "bake-native-stage: cannot create {}: {e}",
                stage_dir.display()
            )
        })?;
        let dest = stage_dir.join(&filename);
        let unchanged = fs::read(&dest).ok().as_deref() == Some(bytes.as_slice());
        if !unchanged {
            fs::write(&dest, &bytes)
                .map_err(|e| format!("bake-native-stage: cannot write {}: {e}", dest.display()))?;
        }
        libraries.push(StagedNativeLibrary {
            package: slot.package.clone(),
            link: spec.link.clone(),
            target_triple: target_triple.to_owned(),
            sha256: artifact.sha256.clone(),
            search_dir: stage_dir.to_path_buf(),
            filename,
            path: dest,
        });
    }
    Ok(StagedNativeLibraries {
        slots,
        libraries,
        watched,
    })
}

fn has_package_manifest(app_root: &Path) -> bool {
    let Ok(canonical) = fs::canonicalize(app_root) else {
        return false;
    };
    canonical
        .ancestors()
        .any(|dir| dir.join("package.json").is_file())
}

fn read_library_bytes(
    slot: &NativeSlot,
    target_triple: &str,
    url: &str,
    sha256: &str,
    filename: &str,
    cache_dir: Option<&Path>,
) -> Result<(Vec<u8>, Option<PathBuf>), String> {
    if let Some(raw_path) = url.strip_prefix("file://") {
        let decoded = decode_file_url_path(raw_path).ok_or_else(|| {
            format!(
                "bake-native-library-url: {} declares malformed file:// URL \"{url}\" for target {target_triple}",
                slot.package
            )
        })?;
        let path = PathBuf::from(decoded);
        let bytes = fs::read(&path).map_err(|e| {
            format!(
                "bake-native-library-read: {} cannot read {} for target {target_triple}: {e}",
                slot.package,
                path.display()
            )
        })?;
        return Ok((bytes, Some(path)));
    }

    if url.starts_with("https://") || url.starts_with("http://") {
        if let Some(cache) = cache_dir {
            let candidates = [cache.join(sha256).join(filename), cache.join(sha256)];
            for candidate in candidates {
                if candidate.is_file() {
                    let bytes = fs::read(&candidate).map_err(|e| {
                        format!(
                            "bake-native-library-read: {} cannot read cached artifact {}: {e}",
                            slot.package,
                            candidate.display()
                        )
                    })?;
                    return Ok((bytes, Some(candidate)));
                }
            }
        }
        let expected_cache = cache_dir
            .map(|dir| dir.join(sha256).join(filename).display().to_string())
            .unwrap_or_else(|| "<no cache directory configured>".to_owned());
        return Err(format!(
            "bake-native-library-fetch: {} requires prebuilt artifact {url} (target {target_triple}, sha256 {sha256}) which is not present in cache ({expected_cache})",
            slot.package
        ));
    }

    if url.contains("://") {
        return Err(format!(
            "bake-native-library-url: {} declares unsupported URL scheme \"{url}\" for target {target_triple}",
            slot.package
        ));
    }

    let pkg_root = slot.declaration.parent().ok_or_else(|| {
        format!(
            "bake-native-library-path: {} has no package root",
            slot.package
        )
    })?;
    let rel = Path::new(url);
    if rel.is_absolute()
        || rel.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err(format!(
            "bake-native-library-path: {} declares path \"{url}\" outside its package root",
            slot.package
        ));
    }
    let canonical_root = fs::canonicalize(pkg_root).map_err(|e| {
        format!(
            "bake-native-library-path: {} root {}: {e}",
            slot.package,
            pkg_root.display()
        )
    })?;
    let candidate = pkg_root.join(rel);
    let canonical_file = fs::canonicalize(&candidate).map_err(|e| {
        format!(
            "bake-native-library-read: {} cannot read {} for target {target_triple}: {e}",
            slot.package,
            candidate.display()
        )
    })?;
    if !canonical_file.starts_with(&canonical_root) {
        return Err(format!(
            "bake-native-library-path: {} library \"{url}\" resolves outside package root {}",
            slot.package,
            canonical_root.display()
        ));
    }
    let bytes = fs::read(&canonical_file).map_err(|e| {
        format!(
            "bake-native-library-read: {} cannot read {} for target {target_triple}: {e}",
            slot.package,
            canonical_file.display()
        )
    })?;
    Ok((bytes, Some(canonical_file)))
}

fn decode_file_url_path(raw: &str) -> Option<String> {
    if raw.is_empty() {
        return None;
    }
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hi = (bytes[i + 1] as char).to_digit(16)?;
            let lo = (bytes[i + 2] as char).to_digit(16)?;
            out.push(((hi << 4) | lo) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}
