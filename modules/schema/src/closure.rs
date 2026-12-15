//! Closure-scoped link units, grants, bundle contributions, `--embed` closures,
//! E14 per-artifact linked native surface containment, and offline preflight checks
//! (LLP 1172.008 E1, E8, E10, E11, E14).

use crate::digest::{sha256_hex, target_schema_digest};
use crate::{
    ActivationKind, ActivationRoot, BundleContribution, DistributionProfile, GrantSpec,
    ModuleSchema, Target,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Signed-head byte ceiling from LLP 1172.014 E10.
pub const MAX_SIGNED_HEAD_BYTES: usize = 512;

/// One reached module symbol inside an app or extension plan.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum SymbolRef {
    Operation { package_id: String, name: String },
    Stream { package_id: String, name: String },
    View { package_id: String, name: String },
    PublishedValue { package_id: String, name: String },
}

impl SymbolRef {
    pub fn package_id(&self) -> &str {
        match self {
            SymbolRef::Operation { package_id, .. }
            | SymbolRef::Stream { package_id, .. }
            | SymbolRef::View { package_id, .. }
            | SymbolRef::PublishedValue { package_id, .. } => package_id,
        }
    }

    pub fn symbol_name(&self) -> &str {
        match self {
            SymbolRef::Operation { name, .. }
            | SymbolRef::Stream { name, .. }
            | SymbolRef::View { name, .. }
            | SymbolRef::PublishedValue { name, .. } => name,
        }
    }

    pub fn kind_tag(&self) -> &'static str {
        match self {
            SymbolRef::Operation { .. } => "operation",
            SymbolRef::Stream { .. } => "stream",
            SymbolRef::View { .. } => "view",
            SymbolRef::PublishedValue { .. } => "published-value",
        }
    }
}

/// How generated module runtime types are packaged into the defining image (LLP 1172.008 E1, E8, E10).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "kebab-case")]
pub enum EmbedMode {
    /// Standalone release without shared-framework extensions: static into executable.
    Standalone,
    /// App plus extensions sharing LLP 1172.016 E4's core framework as defining image.
    SharedFramework,
    /// `--embed` with default `ExactModules.xcframework` defining image.
    EmbedSingleAbi,
    /// `--embed` in a multi-toolchain host process (LLP 1172.017 E11): toolchain-scoped alias.
    EmbedMultiAbi { toolchain_abi: String },
}

impl EmbedMode {
    pub fn swift_module_alias(&self) -> String {
        match self {
            EmbedMode::EmbedMultiAbi { toolchain_abi } => format!("ExactModules_{toolchain_abi}"),
            _ => "ExactModules".into(),
        }
    }

    pub fn xcframework_name(&self) -> Option<String> {
        match self {
            EmbedMode::EmbedSingleAbi => Some("ExactModules.xcframework".into()),
            EmbedMode::EmbedMultiAbi { toolchain_abi } => {
                Some(format!("ExactModules_{toolchain_abi}.xcframework"))
            }
            _ => None,
        }
    }
}

/// Kind of linked native artifact (sorted lexicographically by `(kind, id)` per LLP 1172.008 E14).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ArtifactKind {
    EmbedFramework,
    Extension,
    MainExecutable,
}

impl ArtifactKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ArtifactKind::EmbedFramework => "embed-framework",
            ArtifactKind::Extension => "extension",
            ArtifactKind::MainExecutable => "main-executable",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactPlan {
    pub kind: ArtifactKind,
    pub id: String,
    pub reached_symbols: Vec<SymbolRef>,
    /// Explicit link-ahead `(package_id, slice)` pairs for LLP 1172.014 E7's update envelope.
    #[serde(default)]
    pub link_ahead_slices: Vec<(String, String)>,
    /// Explicit opted-in activation roots `(package_id, root_id)` (LLP 1172.008 E1).
    #[serde(default)]
    pub opted_in_activation_roots: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppModulePlan {
    pub app_id: String,
    pub target: Target,
    pub profile: DistributionProfile,
    pub embed_mode: EmbedMode,
    /// Selected provider per `package_id` (falls back to provider's target default if omitted).
    #[serde(default)]
    pub selected_providers: BTreeMap<String, String>,
    /// Declared config keys per `package_id` (e.g. `styleUrl`, `apiKey`).
    #[serde(default)]
    pub config_values: BTreeMap<String, BTreeMap<String, String>>,
    /// Privileged entitlements explicitly acknowledged in `app.json` (LLP 1172.008 E10).
    #[serde(default)]
    pub acknowledged_privileged: BTreeSet<String>,
    pub artifacts: Vec<ArtifactPlan>,
}

/// One reached removable link unit (LLP 1172.008 E1).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct LinkedSlice {
    pub package_id: String,
    pub provider: String,
    pub slice: String,
    pub link_unit: String,
    pub shared_rust_core: Option<String>,
    pub host_services: Vec<String>,
    pub target_schema_digest: String,
}

/// One symbol entry inside an artifact's signed linked native surface set (LLP 1172.008 E14).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct SurfaceEntry {
    pub package_id: String,
    pub provider: String,
    pub slice: String,
    pub symbol_kind: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub view_commands: Vec<String>,
    pub symbol_name: String,
    pub target_schema_digest: String,
}

/// Per-artifact linked native surface set stored in LLP 1172.014 E10's index.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactSurfaceSet {
    pub artifact_kind: ArtifactKind,
    pub artifact_id: String,
    pub entries: BTreeSet<SurfaceEntry>,
    pub surface_digest: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedActivation {
    pub package_id: String,
    pub root: ActivationRoot,
    /// Under iOS `ActivePrewarm=1`, `Boot` roots defer past prewarm unless `prewarm_safe` (E1).
    pub deferred_past_prewarm: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmbedClosure {
    pub swift_module_alias: String,
    pub modules_xcframework: Option<String>,
    pub composition_product: bool,
    pub merged_privacy_entries: BTreeSet<(String, Vec<String>)>,
    pub app_intents_modules: BTreeSet<String>,
    pub extension_targets: BTreeSet<(String, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedClosure {
    pub linked_slices: BTreeSet<LinkedSlice>,
    pub grants: BTreeSet<GrantSpec>,
    pub contributions: BTreeSet<BundleContribution>,
    pub activations: Vec<ResolvedActivation>,
    pub embed: EmbedClosure,
    pub artifact_surfaces: Vec<ArtifactSurfaceSet>,
    /// Single release compatibility digest over per-artifact digests sorted by `(artifact_kind, artifact_id)`.
    pub release_compat_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClosureError {
    pub code: &'static str,
    pub subject: String,
    pub message: String,
    pub fix: String,
}

impl std::fmt::Display for ClosureError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "[{}] {}: {} (fix: {})",
            self.code, self.subject, self.message, self.fix
        )
    }
}

/// Solves minimal closure-scoped link units, grants, bundle contributions, `--embed` output,
/// and E14 per-artifact surface sets (LLP 1172.008 E1, E10, E11, E14).
pub fn solve_closure(
    schemas: &[&ModuleSchema],
    plan: &AppModulePlan,
) -> Result<ResolvedClosure, Vec<ClosureError>> {
    let schema_map: BTreeMap<&str, &ModuleSchema> = schemas
        .iter()
        .map(|s| (s.package_id.as_str(), *s))
        .collect();
    let mut errors = Vec::new();
    let mut all_linked_slices = BTreeSet::new();
    let mut all_grants = BTreeSet::new();
    let mut all_contributions = BTreeSet::new();
    let mut activations = Vec::new();
    let mut artifact_surfaces = Vec::new();

    // Sort artifacts deterministically by `(artifact_kind, artifact_id)` (E14).
    let mut artifacts = plan.artifacts.clone();
    artifacts.sort_by(|a, b| (a.kind, &a.id).cmp(&(b.kind, &b.id)));

    for artifact in &artifacts {
        // Track reached `(package_id, slice)` pairs for this artifact.
        let mut artifact_slices: BTreeSet<(String, String)> = BTreeSet::new();

        for sym in &artifact.reached_symbols {
            let Some(schema) = schema_map.get(sym.package_id()) else {
                errors.push(ClosureError {
                    code: "module.closure.unknown-package",
                    subject: sym.package_id().into(),
                    message: format!(
                        "reached symbol {} references unknown package",
                        sym.symbol_name()
                    ),
                    fix: "declare the package in app dependencies or workspace modules/".into(),
                });
                continue;
            };
            let slice_name = match sym {
                SymbolRef::Operation { name, .. } => {
                    schema.operations.iter().find(|o| o.name == *name).map(|o| {
                        for g in &o.grants {
                            all_grants.insert(g.clone());
                        }
                        o.slice.clone()
                    })
                }
                SymbolRef::Stream { name, .. } => {
                    schema.streams.iter().find(|s| s.name == *name).map(|s| {
                        for g in &s.grants {
                            all_grants.insert(g.clone());
                        }
                        s.slice.clone()
                    })
                }
                SymbolRef::View { name, .. } => {
                    schema.views.iter().find(|v| v.name == *name).map(|v| {
                        for g in &v.grants {
                            all_grants.insert(g.clone());
                        }
                        v.slice.clone()
                    })
                }
                SymbolRef::PublishedValue { name, .. } => schema
                    .published_values
                    .iter()
                    .find(|p| p.name == *name)
                    .map(|p| p.slice.clone()),
            };
            match slice_name {
                Some(slice) => {
                    artifact_slices.insert((schema.package_id.clone(), slice));
                }
                None => errors.push(ClosureError {
                    code: "module.closure.unknown-symbol",
                    subject: format!("{}::{}", sym.package_id(), sym.symbol_name()),
                    message: format!(
                        "symbol {} ({}) does not exist in schema",
                        sym.symbol_name(),
                        sym.kind_tag()
                    ),
                    fix: "check the symbol name against the package schema".into(),
                }),
            }
        }

        for (pkg, slice) in &artifact.link_ahead_slices {
            if let Some(schema) = schema_map.get(pkg.as_str()) {
                if schema.slice(slice).is_some() {
                    artifact_slices.insert((pkg.clone(), slice.clone()));
                } else {
                    errors.push(ClosureError {
                        code: "module.closure.unknown-slice",
                        subject: format!("{pkg}:{slice}"),
                        message: "link-ahead slice does not exist in package schema".into(),
                        fix: "name a declared slice from [[slices]]".into(),
                    });
                }
            } else {
                errors.push(ClosureError {
                    code: "module.closure.unknown-package",
                    subject: pkg.clone(),
                    message: "link-ahead package is not declared".into(),
                    fix: "declare the package before listing link-ahead slices".into(),
                });
            }
        }

        for (pkg, root_id) in &artifact.opted_in_activation_roots {
            let Some(schema) = schema_map.get(pkg.as_str()) else {
                errors.push(ClosureError {
                    code: "module.closure.unknown-package",
                    subject: pkg.clone(),
                    message: "activation root references unknown package".into(),
                    fix: "declare the package".into(),
                });
                continue;
            };
            let Some(root) = schema.activation_roots.iter().find(|r| r.id == *root_id) else {
                errors.push(ClosureError {
                    code: "module.closure.unknown-activation-root",
                    subject: format!("{pkg}:{root_id}"),
                    message: "opted-in activation root does not exist in schema".into(),
                    fix: "reference a declared activation root id".into(),
                });
                continue;
            };
            artifact_slices.insert((pkg.clone(), root.slice.clone()));
            let deferred_past_prewarm = plan.target == Target::Ios
                && root.kind == ActivationKind::Boot
                && !root.prewarm_safe;
            activations.push(ResolvedActivation {
                package_id: pkg.clone(),
                root: root.clone(),
                deferred_past_prewarm,
            });
        }

        let mut surface_entries = BTreeSet::new();
        let mut checked_pkg_profiles = BTreeSet::new();

        for (pkg, slice_name) in &artifact_slices {
            let schema = schema_map[pkg.as_str()];
            // Enforce distribution-profile restriction (e.g. direct-only desktop-update).
            if checked_pkg_profiles.insert(pkg.as_str())
                && !schema.allowed_profiles.is_empty()
                && !schema.allowed_profiles.contains(&plan.profile)
            {
                errors.push(ClosureError {
                    code: "module.closure.profile-refused",
                    subject: pkg.clone(),
                    message: format!(
                        "{pkg} is refused under distribution profile {}; allowed: {}",
                        plan.profile.as_str(),
                        schema
                            .allowed_profiles
                            .iter()
                            .map(|p| p.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                    fix: "switch distribution profile or remove this package from store-distributed builds".into(),
                });
                continue;
            }

            let provider = match plan.selected_providers.get(pkg) {
                Some(name) => match schema.provider(name) {
                    Some(p) => p,
                    None => {
                        errors.push(ClosureError {
                            code: "module.closure.unknown-provider",
                            subject: format!("{pkg}:{name}"),
                            message: format!("selected provider {name:?} is not declared by {pkg}"),
                            fix: "select one of the package's declared providers in app.json"
                                .into(),
                        });
                        continue;
                    }
                },
                None => match schema.default_provider(plan.target) {
                    Some(p) => p,
                    None => {
                        errors.push(ClosureError {
                            code: "module.closure.no-provider",
                            subject: pkg.clone(),
                            message: "package declares no provider".into(),
                            fix: "add a provider declaration".into(),
                        });
                        continue;
                    }
                },
            };

            let target_support = provider.targets.iter().find(|t| t.target == plan.target);
            match target_support {
                Some(ts) if ts.refusal_for_slice(slice_name).is_none() => {}
                Some(ts) => {
                    errors.push(ClosureError {
                        code: "module.closure.declared-refusal",
                        subject: format!("{pkg}:{}:{}", provider.name, slice_name),
                        message: format!(
                            "provider {:?} refuses target {}: {}",
                            provider.name,
                            plan.target.as_str(),
                            ts.refusal_reason.as_deref().unwrap_or("unsupported")
                        ),
                        fix: "select a supported provider for this target or guard the call".into(),
                    });
                    continue;
                }
                None => {
                    errors.push(ClosureError {
                        code: "module.closure.unhandled-target",
                        subject: format!("{pkg}:{}:{}", provider.name, slice_name),
                        message: format!(
                            "provider {:?} does not declare target {}",
                            provider.name,
                            plan.target.as_str()
                        ),
                        fix: "declare target support in the package schema".into(),
                    });
                    continue;
                }
            }

            let slice_decl = schema.slice(slice_name).unwrap();
            let digest = match target_schema_digest(schema, &provider.name, slice_name, plan.target)
            {
                Ok(d) => d,
                Err(msg) => {
                    errors.push(ClosureError {
                        code: "module.closure.digest",
                        subject: format!("{pkg}:{slice_name}"),
                        message: msg,
                        fix: "fix schema validation errors first".into(),
                    });
                    continue;
                }
            };

            // Check required config keys strictly for this reached slice and selected provider (E11).
            let pkg_cfg = plan.config_values.get(pkg);
            for key in slice_decl
                .required_config_keys
                .iter()
                .chain(provider.required_config_keys.iter())
            {
                let present = pkg_cfg
                    .and_then(|m| m.get(key))
                    .is_some_and(|v| !v.trim().is_empty());
                if !present {
                    errors.push(ClosureError {
                        code: "module.closure.missing-config",
                        subject: format!("{pkg}:{}:{key}", provider.name),
                        message: format!(
                            "selected provider {:?} / slice {:?} requires non-empty config key {:?}",
                            provider.name, slice_name, key
                        ),
                        fix: format!("provide {key:?} in app.json for {pkg}"),
                    });
                }
            }

            let link_unit = if slice_decl.link_unit.is_empty() {
                format!("{}:{}:{}", pkg, provider.name, slice_name)
            } else {
                slice_decl.link_unit.clone()
            };
            all_linked_slices.insert(LinkedSlice {
                package_id: pkg.clone(),
                provider: provider.name.clone(),
                slice: slice_name.clone(),
                link_unit,
                shared_rust_core: slice_decl.shared_rust_core.clone(),
                host_services: slice_decl.host_services.clone(),
                target_schema_digest: digest.clone(),
            });

            for g in &slice_decl.grants {
                all_grants.insert(g.clone());
            }
            for c in slice_decl
                .contributions
                .iter()
                .chain(provider.contributions.iter())
            {
                if let BundleContribution::Entitlement {
                    key,
                    privileged: true,
                    ..
                } = c
                {
                    if !plan.acknowledged_privileged.contains(key) {
                        errors.push(ClosureError {
                            code: "module.closure.unacknowledged-privilege",
                            subject: format!("{pkg}:{key}"),
                            message: format!("privileged entitlement {key:?} requires explicit acknowledgement in app.json (LLP 1172.008 E10)"),
                            fix: format!("add {key:?} to app.json acknowledged_privileged"),
                        });
                    }
                }
                all_contributions.insert(c.clone());
            }

            // Record EVERY symbol belonging to the linked capability-slice unit (E14).
            for op in schema.operations.iter().filter(|o| o.slice == *slice_name) {
                surface_entries.insert(SurfaceEntry {
                    package_id: pkg.clone(),
                    provider: provider.name.clone(),
                    slice: slice_name.clone(),
                    symbol_kind: "operation".into(),
                    view_commands: vec![],
                    symbol_name: op.name.clone(),
                    target_schema_digest: digest.clone(),
                });
            }
            for st in schema.streams.iter().filter(|s| s.slice == *slice_name) {
                surface_entries.insert(SurfaceEntry {
                    package_id: pkg.clone(),
                    provider: provider.name.clone(),
                    slice: slice_name.clone(),
                    symbol_kind: "stream".into(),
                    view_commands: vec![],
                    symbol_name: st.name.clone(),
                    target_schema_digest: digest.clone(),
                });
            }
            for v in schema.views.iter().filter(|v| v.slice == *slice_name) {
                surface_entries.insert(SurfaceEntry {
                    package_id: pkg.clone(),
                    provider: provider.name.clone(),
                    slice: slice_name.clone(),
                    symbol_kind: "view".into(),
                    view_commands: v.commands.iter().map(|cmd| cmd.name.clone()).collect(),
                    symbol_name: v.name.clone(),
                    target_schema_digest: digest.clone(),
                });
            }
            for pv in schema
                .published_values
                .iter()
                .filter(|p| p.slice == *slice_name)
            {
                surface_entries.insert(SurfaceEntry {
                    package_id: pkg.clone(),
                    provider: provider.name.clone(),
                    slice: slice_name.clone(),
                    symbol_kind: "published-value".into(),
                    view_commands: vec![],
                    symbol_name: pv.name.clone(),
                    target_schema_digest: digest.clone(),
                });
            }
        }

        let surface_bytes = serde_json::to_vec(&surface_entries).unwrap_or_default();
        let surface_digest = sha256_hex(&surface_bytes);
        artifact_surfaces.push(ArtifactSurfaceSet {
            artifact_kind: artifact.kind,
            artifact_id: artifact.id.clone(),
            entries: surface_entries,
            surface_digest,
        });
    }

    if !errors.is_empty() {
        return Err(errors);
    }

    // Build `--embed` closure metadata (LLP 1172.008 E1, E8, E10).
    let mut merged_privacy_entries = BTreeSet::new();
    let mut app_intents_modules = BTreeSet::new();
    let mut extension_targets = BTreeSet::new();
    for c in &all_contributions {
        match c {
            BundleContribution::PrivacyManifest { category, reasons } => {
                merged_privacy_entries.insert((category.clone(), reasons.clone()));
            }
            BundleContribution::AppIntentsMetadata { module_name } => {
                app_intents_modules.insert(module_name.clone());
            }
            BundleContribution::OsExtension {
                extension_kind,
                target_name,
            } => {
                extension_targets.insert((extension_kind.clone(), target_name.clone()));
            }
            _ => {}
        }
    }

    let embed = EmbedClosure {
        swift_module_alias: plan.embed_mode.swift_module_alias(),
        modules_xcframework: plan.embed_mode.xcframework_name(),
        composition_product: matches!(
            plan.embed_mode,
            EmbedMode::EmbedSingleAbi | EmbedMode::EmbedMultiAbi { .. }
        ),
        merged_privacy_entries,
        app_intents_modules,
        extension_targets,
    };

    // Single release compatibility digest sorted lexicographically by `(artifact_kind, artifact_id)` (E14).
    let mut compat_payload = String::from("exact-release-compat-v1\n");
    for surface in &artifact_surfaces {
        compat_payload.push_str(surface.artifact_kind.as_str());
        compat_payload.push(':');
        compat_payload.push_str(&surface.artifact_id);
        compat_payload.push('=');
        compat_payload.push_str(&surface.surface_digest);
        compat_payload.push('\n');
    }
    let release_compat_id = sha256_hex(compat_payload.as_bytes());

    Ok(ResolvedClosure {
        linked_slices: all_linked_slices,
        grants: all_grants,
        contributions: all_contributions,
        activations,
        embed,
        artifact_surfaces,
        release_compat_id,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContainmentViolation {
    pub artifact_kind: ArtifactKind,
    pub artifact_id: String,
    pub reason: String,
    pub fix: String,
}

/// Checks LLP 1172.008 E14 per-artifact containment for `exact push`:
/// every native symbol and `target_schema_digest` reached by the candidate OTA bundle
/// for each targeted artifact must be contained in that artifact's linked native surface set.
/// Dropping previously used calls inside the linked envelope is admissible.
pub fn check_ota_containment(
    linked: &[ArtifactSurfaceSet],
    candidate: &[ArtifactSurfaceSet],
) -> Result<(), Vec<ContainmentViolation>> {
    let linked_map: BTreeMap<(ArtifactKind, &str), &ArtifactSurfaceSet> = linked
        .iter()
        .map(|s| ((s.artifact_kind, s.artifact_id.as_str()), s))
        .collect();
    let mut violations = Vec::new();

    for cand in candidate {
        let Some(base) = linked_map.get(&(cand.artifact_kind, cand.artifact_id.as_str())) else {
            violations.push(ContainmentViolation {
                artifact_kind: cand.artifact_kind,
                artifact_id: cand.artifact_id.clone(),
                reason: "candidate targets an artifact absent from the linked binary release"
                    .into(),
                fix: "publish a new native binary build that includes this artifact".into(),
            });
            continue;
        };
        for entry in &cand.entries {
            if !base.entries.contains(entry) {
                let schema_changed = base.entries.iter().any(|b| {
                    b.package_id == entry.package_id
                        && b.provider == entry.provider
                        && b.slice == entry.slice
                        && b.symbol_kind == entry.symbol_kind
                        && b.symbol_name == entry.symbol_name
                });
                let reason = if schema_changed {
                    format!(
                        "{}::{} ({}/{}) changed target_schema_digest from linked binary",
                        entry.package_id, entry.symbol_name, entry.provider, entry.slice
                    )
                } else {
                    format!(
                        "{}::{} ({}/{}) is not linked in this artifact",
                        entry.package_id, entry.symbol_name, entry.provider, entry.slice
                    )
                };
                violations.push(ContainmentViolation {
                    artifact_kind: cand.artifact_kind,
                    artifact_id: cand.artifact_id.clone(),
                    reason,
                    fix: "ship a new native binary build before pushing a bundle that reaches this native surface".into(),
                });
            }
        }
    }

    if violations.is_empty() {
        Ok(())
    } else {
        Err(violations)
    }
}

/// Offline preflight validation inputs (LLP 1172.008 E8).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OfflinePreflightInputs {
    pub target: Target,
    pub cert_valid: bool,
    pub cert_expired: bool,
    pub cert_revoked_cached: bool,
    pub provisioning_entitlements: BTreeSet<String>,
    pub has_app_icon: bool,
    pub has_arm64_required_device_cap: bool,
    pub has_privacy_manifest: bool,
    pub has_gradle_lockfile: bool,
    pub signed_head_bytes: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreflightError {
    pub code: &'static str,
    pub message: String,
    pub fix: String,
}

/// Under-1 s offline preflight check executed before invoking Rust, Swift, or Gradle compilers (E8).
pub fn preflight_offline(
    closure: &ResolvedClosure,
    inputs: &OfflinePreflightInputs,
) -> Result<(), Vec<PreflightError>> {
    let mut errors = Vec::new();
    if !inputs.cert_valid || inputs.cert_expired || inputs.cert_revoked_cached {
        errors.push(PreflightError {
            code: "preflight.signing-cert",
            message: "local signing certificate is invalid, expired, or locally marked revoked"
                .into(),
            fix: "install a valid non-expired signing identity before building".into(),
        });
    }
    if inputs.target.is_apple() {
        if !inputs.has_app_icon {
            errors.push(PreflightError {
                code: "preflight.app-icon",
                message: "AppIcon asset is missing".into(),
                fix: "provide an AppIcon asset in the app bundle".into(),
            });
        }
        if inputs.target == Target::Ios && !inputs.has_arm64_required_device_cap {
            errors.push(PreflightError {
                code: "preflight.arm64-capability",
                message: "UIRequiredDeviceCapabilities is missing arm64".into(),
                fix: "declare arm64 in Info.plist UIRequiredDeviceCapabilities".into(),
            });
        }
        let needs_privacy = !closure.embed.merged_privacy_entries.is_empty();
        if needs_privacy && !inputs.has_privacy_manifest {
            errors.push(PreflightError {
                code: "preflight.privacy-manifest",
                message: "reached slices declare required-reason APIs without a merged PrivacyInfo.xcprivacy".into(),
                fix: "generate and embed the merged PrivacyInfo.xcprivacy manifest".into(),
            });
        }
        for c in &closure.contributions {
            if let BundleContribution::Entitlement { key, .. } = c {
                if !inputs.provisioning_entitlements.contains(key) {
                    errors.push(PreflightError {
                        code: "preflight.entitlement",
                        message: format!("provisioning profile lacks required entitlement {key:?}"),
                        fix: format!("regenerate the provisioning profile enabling {key:?}"),
                    });
                }
            }
        }
    }
    if inputs.target == Target::Android && !inputs.has_gradle_lockfile {
        errors.push(PreflightError {
            code: "preflight.gradle-lockfile",
            message: "Android build is missing pinned Gradle lockfile".into(),
            fix: "commit the pinned gradle.lockfile before building".into(),
        });
    }
    if closure.artifact_surfaces.is_empty() {
        errors.push(PreflightError {
            code: "preflight.empty-surfaces",
            message: "release closure declares zero artifact surface sets (LLP 1172.008 E14)"
                .into(),
            fix: "include at least the main executable artifact plan".into(),
        });
    }
    if inputs.signed_head_bytes > MAX_SIGNED_HEAD_BYTES {
        errors.push(PreflightError {
            code: "preflight.signed-head-size",
            message: format!(
                "signed head size {} bytes exceeds {} byte limit (LLP 1172.014 E10)",
                inputs.signed_head_bytes, MAX_SIGNED_HEAD_BYTES
            ),
            fix: "move per-artifact surface details into the out-of-head content-addressed index"
                .into(),
        });
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}
