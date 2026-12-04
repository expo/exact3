//! Unified beta `@exact/*` roster registry, toolchain package resolver,
//! public release record sanitizer, and full host-support table builder
//! (LLP 1172.008 E7, E8, E10, E12, E13, E14; LLP 1210.005 D1–D4).
#![forbid(unsafe_code)]

#[cfg(test)]
mod tests;

use exact_module_schema::export::{export_declaration_json, package_short_name};
use exact_module_schema::support::HostSupportTable;
use exact_module_schema::{ModuleSchema, SchemaError};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// Total active first-party `@exact/*` packages in the beta workspace
/// (16 native-binding packages + 1 Tier-2 pure-protocol package; LLP 1210.005 D2).
pub const ROSTER_PACKAGE_COUNT: usize = 17;
/// Maximum native-binding beta packages under `rules/DEFERRED.md` (15–20 cap).
pub const NATIVE_BETA_PACKAGE_COUNT: usize = 16;

/// Distinguishes packages requiring native OS bindings from Tier-2 pure-protocol packages (LLP 1210.005 D1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BindingKind {
    NativeHost,
    PureProtocol,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RosterTier {
    Tier1A,
    Tier1B,
    GpuCore,
    Tier2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RolloutWave {
    WaveA,
    WaveB,
    Tier2Protocol,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RosterPackage {
    pub tier: RosterTier,
    pub wave: RolloutWave,
    pub binding: BindingKind,
    pub schema: ModuleSchema,
}

/// Pinned toolchain package resolution entry carrying zero relative `file:` checkout paths (E14).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolchainPackageEntry {
    pub package_id: String,
    pub version: String,
    pub tier: RosterTier,
    pub wave: RolloutWave,
    pub toolchain_uri: String,
}

/// Complete toolchain manifest resolving all 62 `@exact/*` packages from a pinned toolchain install.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolchainPackageManifest {
    pub toolchain_version: String,
    pub toolchain_digest: String,
    pub packages: BTreeMap<String, ToolchainPackageEntry>,
}

/// Returns all 17 active beta `@exact/*` packages (6 Wave A + 10 Wave B native-binding + 1 Tier-2 pure-protocol; LLP 1210.005 D2).
pub fn all_roster_packages() -> Vec<RosterPackage> {
    use BindingKind::*;
    use RolloutWave::*;
    use RosterTier::*;
    vec![
        // Wave A — 6 native-binding packages consumed directly by apps/notes and apps/shop
        entry(Tier1A, WaveA, NativeHost, exact_pkg_auth_session::schema()),
        entry(Tier1A, WaveA, NativeHost, exact_pkg_local_auth::schema()),
        entry(Tier1A, WaveA, NativeHost, exact_pkg_photos::schema()),
        entry(Tier1A, WaveA, NativeHost, exact_pkg_notifications::schema()),
        entry(Tier1B, WaveA, NativeHost, exact_pkg_haptics::schema()),
        entry(Tier1A, WaveA, NativeHost, exact_pkg_clipboard::schema()),
        // Wave B — 10 native-binding beta packages
        entry(Tier1A, WaveB, NativeHost, exact_pkg_device::schema()),
        entry(Tier1A, WaveB, NativeHost, exact_pkg_keyboard::schema()),
        entry(
            Tier1A,
            WaveB,
            NativeHost,
            exact_pkg_in_app_browser::schema(),
        ),
        entry(Tier1A, WaveB, NativeHost, exact_pkg_webview::schema()),
        entry(Tier1A, WaveB, NativeHost, exact_pkg_location::schema()),
        entry(Tier1B, WaveB, NativeHost, exact_pkg_audio::schema()),
        entry(Tier1A, WaveB, NativeHost, exact_pkg_background::schema()),
        entry(Tier1A, WaveB, NativeHost, exact_pkg_purchases::schema()),
        entry(Tier1A, WaveB, NativeHost, exact_pkg_sign_in::schema()),
        entry(Tier1B, WaveB, NativeHost, exact_pkg_store_update::schema()),
        // Tier-2 pure-protocol package (zero native OS bindings by design)
        entry(
            Tier2,
            Tier2Protocol,
            PureProtocol,
            exact_pkg_convex::schema(),
        ),
    ]
}

fn entry(
    tier: RosterTier,
    wave: RolloutWave,
    binding: BindingKind,
    schema: ModuleSchema,
) -> RosterPackage {
    RosterPackage {
        tier,
        wave,
        binding,
        schema,
    }
}

/// Returns all 17 validated first-party `ModuleSchema` declarations.
pub fn all_first_party_schemas() -> Vec<ModuleSchema> {
    all_roster_packages()
        .into_iter()
        .map(|p| p.schema)
        .collect()
}

/// Builds the complete pure source-derived `HostSupportTable` across all 62 `@exact/*` packages (E7).
pub fn build_full_host_support_table() -> Result<HostSupportTable, Vec<SchemaError>> {
    let schemas = all_first_party_schemas();
    let refs: Vec<&ModuleSchema> = schemas.iter().collect();
    HostSupportTable::generate(&refs)
}

/// Resolves all 62 `@exact/*` packages from a pinned toolchain install with zero checkout `file:` URIs (E14).
pub fn build_toolchain_manifest(
    toolchain_version: &str,
    toolchain_digest: &str,
) -> Result<ToolchainPackageManifest, String> {
    if toolchain_version.trim().is_empty() || toolchain_digest.len() != 64 {
        return Err("toolchain_version and 64-hex toolchain_digest are required".into());
    }
    let mut packages = BTreeMap::new();
    for item in all_roster_packages() {
        let slug = item
            .schema
            .package_id
            .strip_prefix("@exact/")
            .ok_or_else(|| format!("non-first-party package {}", item.schema.package_id))?;
        let uri = format!("exact-toolchain://{toolchain_digest}/packages/{slug}");
        packages.insert(
            item.schema.package_id.clone(),
            ToolchainPackageEntry {
                package_id: item.schema.package_id,
                version: item.schema.version,
                tier: item.tier,
                wave: item.wave,
                toolchain_uri: uri,
            },
        );
    }
    Ok(ToolchainPackageManifest {
        toolchain_version: toolchain_version.into(),
        toolchain_digest: toolchain_digest.into(),
        packages,
    })
}

/// Public release record emitted by `exact push` / `exact release` after stripping local paths,
/// hostnames, and usernames (LLP 1172.008 E14).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicReleaseRecord {
    pub app_id: String,
    pub release_compat_id: String,
    pub toolchain_digest: String,
    pub artifact_digests: BTreeMap<String, String>,
    pub diagnostics: Vec<String>,
}

/// Strips filesystem root paths, hostnames, and usernames from public release records (E14).
pub fn sanitize_public_release_record(
    mut record: PublicReleaseRecord,
    local_root: &str,
    hostname: &str,
    username: &str,
) -> PublicReleaseRecord {
    let scrub = |text: &str| -> String {
        let mut s = text.to_string();
        if !local_root.is_empty() {
            s = s.replace(local_root, "<workspace>");
        }
        if !hostname.is_empty() {
            s = s.replace(hostname, "<host>");
        }
        if !username.is_empty() {
            s = s.replace(username, "<user>");
        }
        s
    };
    record.diagnostics = record.diagnostics.iter().map(|d| scrub(d)).collect();
    record
}

const DECLARATIONS_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/declarations");

pub fn write_declarations() -> Result<usize, Vec<String>> {
    sync_declarations(&all_first_party_schemas(), true)
}

fn sync_declarations(schemas: &[ModuleSchema], write: bool) -> Result<usize, Vec<String>> {
    let dir = Path::new(DECLARATIONS_DIR);
    let mut expected = BTreeMap::new();
    for schema in schemas {
        let short = package_short_name(&schema.package_id)
            .ok_or_else(|| vec![format!("invalid package id {:?}", schema.package_id)])?;
        expected.insert(
            format!("{short}.json"),
            export_declaration_json(schema).map_err(|e| vec![e])?,
        );
    }
    check_directory(dir, &expected)?;
    let mut errors = Vec::new();
    for (name, want) in &expected {
        let path = dir.join(name);
        if write {
            let temporary = path.with_extension("tmp");
            let result = std::fs::File::create_new(&temporary).and_then(|mut file| {
                use std::io::Write;
                let result = file.write_all(want.as_bytes());
                drop(file);
                let result = result.and_then(|()| std::fs::rename(&temporary, &path));
                if result.is_err() {
                    let _ = std::fs::remove_file(temporary);
                }
                result
            });
            if let Err(e) = result {
                errors.push(format!("{name}: {e}"));
            }
        } else if std::fs::read_to_string(&path).ok().as_deref() != Some(want.as_str()) {
            errors.push(format!(
                "exported declaration {name} is missing or drifted; run `cargo run -p exact-module-registry --bin export-declarations`"
            ));
        }
    }
    errors.is_empty().then_some(expected.len()).ok_or(errors)
}

fn check_directory(dir: &Path, expected: &BTreeMap<String, String>) -> Result<(), Vec<String>> {
    let fs_error = |e: std::io::Error| vec![format!("{}: {e}", dir.display())];
    if !std::fs::symlink_metadata(dir).map_err(fs_error)?.is_dir() {
        return Err(vec![format!(
            "{} must be the registry's real declarations directory",
            dir.display()
        )]);
    }
    let mut errors = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(fs_error)? {
        let entry = entry.map_err(fs_error)?;
        let name = entry.file_name();
        let known = name
            .to_str()
            .is_some_and(|name| expected.contains_key(name));
        if !known || !entry.file_type().map_err(fs_error)?.is_file() {
            errors.push(format!(
                "unrecognised declaration entry {}; move it out of the declarations directory",
                entry.path().display()
            ));
        }
    }
    errors.is_empty().then_some(()).ok_or(errors)
}
