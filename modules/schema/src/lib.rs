//! Contract-typed native module schema IR, validator, digests, host-support table,
//! closure-scoped packaging solver, and multi-target code generator
//! (LLP 1172.008 E1, E2, E3, E4, E7, E8, E10, E11, E13, E14).
#![forbid(unsafe_code)]

pub mod android;
pub mod closure;
pub mod codegen;
pub mod digest;
pub mod export;
pub mod local;
pub mod predicates;
pub mod support;
pub use predicates::{
    evaluate_response_predicate, PredicateOp, PredicateTerm, ProtocolSchema, ResponsePredicate,
};

#[cfg(test)]
mod tests;

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Whether a module is a first-party toolchain package or an app-local module (LLP 1172.008 E13).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ModuleKind {
    FirstParty,
    AppLocal,
}

/// Every host target in the native module support matrix (LLP 1172.008 E7).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Target {
    Ios,
    Macos,
    Tvos,
    Android,
    Web,
    Linux,
    Windows,
}

impl Target {
    pub const ALL: [Target; 7] = [
        Target::Ios,
        Target::Macos,
        Target::Tvos,
        Target::Android,
        Target::Web,
        Target::Linux,
        Target::Windows,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Target::Ios => "ios",
            Target::Macos => "macos",
            Target::Tvos => "tvos",
            Target::Android => "android",
            Target::Web => "web",
            Target::Linux => "linux",
            Target::Windows => "windows",
        }
    }

    pub fn is_apple(self) -> bool {
        matches!(self, Target::Ios | Target::Macos | Target::Tvos)
    }
}

/// Distribution profile governing store-vs-direct admission (LLP 1172.014 E7, LLP 1172.008.000 §3.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DistributionProfile {
    Direct,
    AppStore,
    Play,
    Enterprise,
    AppDrop,
    MicrosoftStore,
    Flatpak,
}

impl DistributionProfile {
    pub fn as_str(self) -> &'static str {
        match self {
            DistributionProfile::Direct => "direct",
            DistributionProfile::AppStore => "app-store",
            DistributionProfile::Play => "play",
            DistributionProfile::Enterprise => "enterprise",
            DistributionProfile::AppDrop => "app-drop",
            DistributionProfile::MicrosoftStore => "microsoft-store",
            DistributionProfile::Flatpak => "flatpak",
        }
    }
}

/// Operation execution affinity (LLP 1172.008 E2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ExecutionAffinity {
    /// Runs on the platform main thread (UI views and UI framework operations).
    Main,
    /// Runs on the module's bounded executor pool off main.
    Pool,
}

/// Contention behavior for non-reentrant contenders on a busy resource (LLP 1172.008 E2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ContentionPolicy {
    Queue,
    Busy,
}

/// Contention behavior for a registered process-global OS coordinator (LLP 1172.008 E2, LLP 1172.017 E2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CoordinatorPolicy {
    Share,
    ExclusiveLease,
    RefuseSecond,
}

/// Three explicit stream delivery contracts over the session clock (LLP 1172.008 E4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum StreamContract {
    LatestValue {
        #[serde(default = "default_latest_window_ms")]
        window_ms: u32,
    },
    Lossless {
        capacity: u32,
    },
    LossTolerant {
        capacity: u32,
    },
}

const fn default_latest_window_ms() -> u32 {
    16
}

/// Closed replay policy governing journal rebuild and checkpoint restore for `view.send(cmd)` (LLP 1172.008 E4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ViewReplayPolicy {
    Once,
    ReplaySafe,
    CoalesceLatest,
}

/// Crash-recovery contract for `Durable` operations (LLP 1172.005 E11, LLP 1172.009 E15).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RecoveryKind {
    Idempotent,
    Unknown,
}

/// Qualification receipt class per slice and target (LLP 1172.008 E7).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReceiptClass {
    Unattended,
    Attended,
    PeripheralRig,
}

/// Resource identity ordered globally by `(package_id, resource_name)` (LLP 1172.008 E2).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ResourceKey {
    pub package_id: String,
    pub resource_name: String,
}

impl ResourceKey {
    pub fn new(package_id: impl Into<String>, resource_name: impl Into<String>) -> Self {
        Self {
            package_id: package_id.into(),
            resource_name: resource_name.into(),
        }
    }
}

/// Contract-typed field/value type reference (LLP 1172.008 E3).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum TypeRef {
    Unit,
    Bool,
    Int {
        #[serde(default)]
        min: Option<i64>,
        #[serde(default)]
        max: Option<i64>,
    },
    Float {
        #[serde(default)]
        min: Option<f64>,
        #[serde(default)]
        max: Option<f64>,
    },
    String {
        #[serde(default)]
        max_bytes: Option<u32>,
    },
    Bytes {
        #[serde(default)]
        max_bytes: Option<u32>,
    },
    Option {
        inner: Box<TypeRef>,
    },
    List {
        item: Box<TypeRef>,
        #[serde(default)]
        max_len: Option<u32>,
    },
    /// Owned or borrowed runtime-held native object handle (LLP 1172.008 E9).
    Handle {
        handle_kind: String,
        #[serde(default)]
        borrowed: bool,
    },
    /// Reference to a declared `ShapeDecl` or `EnumDecl` in the same schema.
    Named {
        name: String,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FieldDecl {
    pub name: String,
    #[serde(rename = "type")]
    pub ty: TypeRef,
    #[serde(default)]
    pub optional: bool,
    #[serde(default)]
    pub doc: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ShapeDecl {
    pub name: String,
    pub fields: Vec<FieldDecl>,
    #[serde(default)]
    pub doc: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnumDecl {
    pub name: String,
    pub members: Vec<String>,
    #[serde(default)]
    pub doc: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CallbackDecl {
    pub name: String,
    pub args: Vec<FieldDecl>,
    pub result: TypeRef,
    pub budget_ms: u32,
    /// Operations permitted to be invoked reentrantly while this callback executes
    /// under a retained outer lease (LLP 1172.008 E2).
    #[serde(default)]
    pub allowed_reentrant_ops: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OperationDecl {
    pub name: String,
    pub slice: String,
    pub affinity: ExecutionAffinity,
    /// Owner threads may never synchronously call a `Main`-affinity operation (LLP 1172.008 E2).
    #[serde(default)]
    pub sync_from_owner: bool,
    #[serde(default)]
    pub args: Vec<FieldDecl>,
    pub result: TypeRef,
    #[serde(default)]
    pub errors: Vec<String>,
    #[serde(default)]
    pub resources: Vec<ResourceKey>,
    #[serde(default)]
    pub coordinators: Vec<String>,
    #[serde(default = "default_contention")]
    pub contention: ContentionPolicy,
    /// Whether this operation retains its lease across declared callbacks for
    /// subset-bounded reentrancy (LLP 1172.008 E2).
    #[serde(default)]
    pub retain_lease_across_callbacks: bool,
    #[serde(default)]
    pub callbacks: Vec<CallbackDecl>,
    /// If present, this operation issues a `Durable` capability rather than one-shot UI work.
    #[serde(default)]
    pub durable: Option<RecoveryKind>,
    #[serde(default)]
    pub grants: Vec<GrantSpec>,
    #[serde(default)]
    pub requires_user_activation: bool,
    #[serde(default)]
    pub requires_foreground: bool,
    #[serde(default)]
    pub doc: String,
}

const fn default_contention() -> ContentionPolicy {
    ContentionPolicy::Queue
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PublishedValueDecl {
    pub name: String,
    pub slice: String,
    #[serde(rename = "type")]
    pub ty: TypeRef,
    #[serde(default)]
    pub doc: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StreamDecl {
    pub name: String,
    pub slice: String,
    pub item: TypeRef,
    pub contract: StreamContract,
    #[serde(default)]
    pub grants: Vec<GrantSpec>,
    #[serde(default)]
    pub doc: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ViewCommandDecl {
    pub name: String,
    #[serde(default)]
    pub args: Vec<FieldDecl>,
    pub replay: ViewReplayPolicy,
    #[serde(default)]
    pub doc: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ViewEventDecl {
    pub name: String,
    pub payload: TypeRef,
    #[serde(default)]
    pub doc: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ViewDecl {
    pub name: String,
    pub slice: String,
    #[serde(default)]
    pub props: Vec<FieldDecl>,
    #[serde(default)]
    pub commands: Vec<ViewCommandDecl>,
    #[serde(default)]
    pub events: Vec<ViewEventDecl>,
    #[serde(default)]
    pub grants: Vec<GrantSpec>,
    #[serde(default)]
    pub doc: String,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum GrantSpec {
    Capability { name: String },
    PathPrefix { capability: String, arg: String },
    UrlOrigin { capability: String, arg: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ActivationKind {
    Boot,
    DelegateHook,
    BackgroundWake,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ActivationRoot {
    pub id: String,
    pub slice: String,
    pub kind: ActivationKind,
    #[serde(default)]
    pub prewarm_safe: bool,
    #[serde(default)]
    pub delegate_hook: Option<String>,
}

/// Bundle and extension contributions declared per capability slice / provider (LLP 1172.008 E10).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum BundleContribution {
    Entitlement {
        key: String,
        value: String,
        #[serde(default)]
        privileged: bool,
    },
    InfoPlist {
        key: String,
        value: String,
    },
    PrivacyManifest {
        category: String,
        reasons: Vec<String>,
    },
    Xcframework {
        name: String,
        dynamic: bool,
    },
    SwiftPm {
        package: String,
        product: String,
        revision: String,
    },
    AndroidPermission {
        name: String,
    },
    AndroidForegroundService {
        service_type: String,
    },
    AndroidMavenRepo {
        url: String,
    },
    AppGroup {
        group_id: String,
    },
    CooperativeDelegate {
        protocol: String,
    },
    OsExtension {
        extension_kind: String,
        target_name: String,
    },
    AppIntentsMetadata {
        module_name: String,
    },
    /// The implementation files a slice compiles from on `target`, relative to the
    /// package directory. A standalone build of the slice compiles exactly these with the
    /// slice's generated interface, and its `target_impl_digest` hashes exactly these.
    AdapterSources {
        target: Target,
        paths: Vec<String>,
    },
    /// An Android library manifest, at `path` in the package directory, whose
    /// `<application>` children join the application manifest of an app that links the
    /// slice ([`android::assemble_android_manifest`]).
    AndroidManifestFragment {
        path: String,
        xml: String,
    },
}

/// Optional predicate narrowing support on a target (never a Cartesian product, LLP 1172.008 E7).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct SupportPredicate {
    pub field: String,
    pub allowed_values: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TargetSupport {
    pub target: Target,
    pub supported: bool,
    #[serde(default)]
    pub min_os: Option<String>,
    #[serde(default)]
    pub refusal_reason: Option<String>,
    /// Implementation binding identifier present for this target (required whenever `supported == true`).
    #[serde(default)]
    pub binding: Option<String>,
    #[serde(default)]
    pub predicates: Vec<SupportPredicate>,
    #[serde(default = "default_receipt_class")]
    pub receipt_class: ReceiptClass,
}

/// Predicate field naming the slices a supported target serves. Any other slice is a
/// declared refusal on that target, carrying the row's `refusal_reason` (LLP 1172.008 E7).
pub const SLICE_PREDICATE: &str = "slice";

impl TargetSupport {
    /// The declared refusal reason for `slice` on this target, or `None` when it is served.
    pub fn refusal_for_slice(&self, slice: &str) -> Option<String> {
        let excluded = self
            .predicates
            .iter()
            .any(|p| p.field == SLICE_PREDICATE && !p.allowed_values.iter().any(|v| v == slice));
        (!self.supported || excluded).then(|| self.refusal_reason.clone().unwrap_or_default())
    }
}

const fn default_receipt_class() -> ReceiptClass {
    ReceiptClass::Unattended
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoordinatorDecl {
    pub name: String,
    pub policy: CoordinatorPolicy,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SliceDecl {
    pub name: String,
    #[serde(default)]
    pub link_unit: String,
    #[serde(default)]
    pub shared_rust_core: Option<String>,
    #[serde(default)]
    pub host_services: Vec<String>,
    #[serde(default)]
    pub grants: Vec<GrantSpec>,
    #[serde(default)]
    pub contributions: Vec<BundleContribution>,
    #[serde(default)]
    pub required_config_keys: Vec<String>,
    #[serde(default)]
    pub doc: String,
}

impl SliceDecl {
    /// The implementation files the slice declares for `target`, if it declares them.
    pub fn adapter_sources(&self, target: Target) -> Option<&[String]> {
        self.contributions.iter().find_map(|c| match c {
            BundleContribution::AdapterSources { target: t, paths } if *t == target => {
                Some(paths.as_slice())
            }
            _ => None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderDecl {
    pub name: String,
    #[serde(default)]
    pub default_for_targets: Vec<Target>,
    pub targets: Vec<TargetSupport>,
    #[serde(default)]
    pub contributions: Vec<BundleContribution>,
    #[serde(default)]
    pub required_config_keys: Vec<String>,
}

/// Complete Contract-typed native module interface schema (LLP 1172.008 E3).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModuleSchema {
    pub package_id: String,
    pub kind: ModuleKind,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub doc: String,
    /// When non-empty, restricts admission to these distribution profiles (e.g., `direct` only).
    #[serde(default)]
    pub allowed_profiles: Vec<DistributionProfile>,
    #[serde(default)]
    pub coordinators: Vec<CoordinatorDecl>,
    #[serde(default)]
    pub shapes: Vec<ShapeDecl>,
    #[serde(default)]
    pub enums: Vec<EnumDecl>,
    pub slices: Vec<SliceDecl>,
    pub providers: Vec<ProviderDecl>,
    #[serde(default)]
    pub operations: Vec<OperationDecl>,
    #[serde(default)]
    pub published_values: Vec<PublishedValueDecl>,
    #[serde(default)]
    pub streams: Vec<StreamDecl>,
    #[serde(default)]
    pub views: Vec<ViewDecl>,
    #[serde(default)]
    pub activation_roots: Vec<ActivationRoot>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SchemaError {
    pub code: &'static str,
    pub path: String,
    pub message: String,
    pub fix: String,
}

impl std::fmt::Display for SchemaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "[{}] {}: {} (fix: {})",
            self.code, self.path, self.message, self.fix
        )
    }
}

impl ModuleSchema {
    pub fn from_toml(text: &str) -> Result<Self, String> {
        toml::from_str(text).map_err(|e| format!("module schema parse error: {e}"))
    }

    pub fn validate(&self) -> Result<(), Vec<SchemaError>> {
        let mut errors = Vec::new();
        self.validate_identity(&mut errors);
        let type_names = self.validate_types(&mut errors);
        let slice_names = self.validate_slices(&mut errors);
        let coord_names = self.validate_coordinators(&mut errors);
        self.validate_providers(&mut errors);
        self.validate_operations(&type_names, &slice_names, &coord_names, &mut errors);
        self.validate_published_and_streams(&type_names, &slice_names, &mut errors);
        self.validate_views(&type_names, &slice_names, &mut errors);
        self.validate_activation_roots(&slice_names, &mut errors);
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    fn validate_identity(&self, errors: &mut Vec<SchemaError>) {
        let valid_id = match self.kind {
            ModuleKind::FirstParty => self.package_id.strip_prefix("@exact/").is_some_and(is_slug),
            ModuleKind::AppLocal => self.package_id.strip_prefix("local/").is_some_and(is_slug),
        };
        if !valid_id {
            errors.push(SchemaError {
                code: "module.schema.id",
                path: "package_id".into(),
                message: format!("invalid package_id {:?}", self.package_id),
                fix: "use '@exact/<slug>' for first-party packages or 'local/<slug>' for app-local modules".into(),
            });
        }
    }

    fn validate_types(&self, errors: &mut Vec<SchemaError>) -> BTreeSet<String> {
        let mut names = BTreeSet::new();
        for e in &self.enums {
            if !is_ident(&e.name) || !names.insert(e.name.clone()) {
                errors.push(SchemaError {
                    code: "module.schema.enum",
                    path: format!("enums.{}", e.name),
                    message: "enum name must be a unique identifier".into(),
                    fix: "rename the enum to a unique PascalCase identifier".into(),
                });
            }
            if e.members.is_empty() {
                errors.push(SchemaError {
                    code: "module.schema.enum-empty",
                    path: format!("enums.{}", e.name),
                    message: "enum must declare at least one member".into(),
                    fix: "add at least one variant to members".into(),
                });
            }
            let mut seen = BTreeSet::new();
            for m in &e.members {
                if m.is_empty() || !seen.insert(m.as_str()) {
                    errors.push(SchemaError {
                        code: "module.schema.enum-member",
                        path: format!("enums.{}.{m}", e.name),
                        message: "enum member must be non-empty and unique".into(),
                        fix: "remove duplicate or empty enum members".into(),
                    });
                }
            }
        }
        for s in &self.shapes {
            if !is_ident(&s.name) || !names.insert(s.name.clone()) {
                errors.push(SchemaError {
                    code: "module.schema.shape",
                    path: format!("shapes.{}", s.name),
                    message: "shape name must be a unique identifier".into(),
                    fix: "rename the shape to a unique PascalCase identifier".into(),
                });
            }
        }
        for s in &self.shapes {
            let mut fseen = BTreeSet::new();
            for field in &s.fields {
                if !is_ident(&field.name) || !fseen.insert(field.name.as_str()) {
                    errors.push(SchemaError {
                        code: "module.schema.field",
                        path: format!("shapes.{}.{}", s.name, field.name),
                        message: "field name must be a unique identifier".into(),
                        fix: "use unique camelCase or snake_case field identifiers".into(),
                    });
                }
                validate_type_ref(
                    &field.ty,
                    &names,
                    &format!("shapes.{}.{}", s.name, field.name),
                    errors,
                );
            }
        }
        names
    }

    fn validate_slices(&self, errors: &mut Vec<SchemaError>) -> BTreeSet<String> {
        let mut slices = BTreeSet::new();
        if self.slices.is_empty() {
            errors.push(SchemaError {
                code: "module.schema.no-slices",
                path: "slices".into(),
                message: "module must declare at least one capability slice".into(),
                fix: "add a [[slices]] entry naming the link unit".into(),
            });
        }
        for slice in &self.slices {
            if !is_slug(&slice.name) || !slices.insert(slice.name.clone()) {
                errors.push(SchemaError {
                    code: "module.schema.slice",
                    path: format!("slices.{}", slice.name),
                    message: "slice name must be a unique lowercase slug".into(),
                    fix: "use a unique lowercase slug such as 'core' or 'audio'".into(),
                });
            }
        }
        slices
    }

    fn validate_coordinators(&self, errors: &mut Vec<SchemaError>) -> BTreeSet<String> {
        let mut coords = BTreeSet::new();
        for c in &self.coordinators {
            if !is_slug(&c.name) || !coords.insert(c.name.clone()) {
                errors.push(SchemaError {
                    code: "module.schema.coordinator",
                    path: format!("coordinators.{}", c.name),
                    message: "coordinator name must be a unique lowercase slug".into(),
                    fix: "rename or deduplicate coordinator entries".into(),
                });
            }
        }
        coords
    }

    fn validate_providers(&self, errors: &mut Vec<SchemaError>) {
        if self.providers.is_empty() {
            errors.push(SchemaError {
                code: "module.schema.no-providers",
                path: "providers".into(),
                message: "module must declare at least one provider".into(),
                fix: "add a [[providers]] entry with per-target support declarations".into(),
            });
            return;
        }
        let mut pnames = BTreeSet::new();
        let mut default_by_target: BTreeMap<Target, String> = BTreeMap::new();
        for p in &self.providers {
            if !is_slug(&p.name) || !pnames.insert(p.name.clone()) {
                errors.push(SchemaError {
                    code: "module.schema.provider",
                    path: format!("providers.{}", p.name),
                    message: "provider name must be a unique lowercase slug".into(),
                    fix: "use a unique slug such as 'default', 'mapkit', or 'maplibre'".into(),
                });
            }
            for &t in &p.default_for_targets {
                if let Some(prev) = default_by_target.insert(t, p.name.clone()) {
                    errors.push(SchemaError {
                        code: "module.schema.duplicate-default-provider",
                        path: format!("providers.{}.default_for_targets", p.name),
                        message: format!(
                            "target {} already has default provider {:?}",
                            t.as_str(),
                            prev
                        ),
                        fix: "keep at most one default provider per target".into(),
                    });
                }
            }
            let mut seen_targets = BTreeSet::new();
            for ts in &p.targets {
                if !seen_targets.insert(ts.target) {
                    errors.push(SchemaError {
                        code: "module.schema.duplicate-target",
                        path: format!("providers.{}.targets.{}", p.name, ts.target.as_str()),
                        message: "duplicate target entry in provider".into(),
                        fix: "declare each target at most once per provider".into(),
                    });
                }
                let slice_predicates = ts.predicates.iter().filter(|p| p.field == SLICE_PREDICATE);
                for pred in slice_predicates {
                    let unknown = pred
                        .allowed_values
                        .iter()
                        .any(|v| !self.slices.iter().any(|s| &s.name == v));
                    let no_reason = ts.refusal_reason.as_deref().unwrap_or("").trim().is_empty();
                    if unknown || no_reason {
                        errors.push(SchemaError {
                            code: "module.schema.slice-predicate",
                            path: format!("providers.{}.targets.{}", p.name, ts.target.as_str()),
                            message: "a slice predicate must name declared slices and carry the refusal_reason for the slices it excludes".into(),
                            fix: "list declared slice names and set refusal_reason".into(),
                        });
                    }
                }
                if ts.supported {
                    if ts
                        .binding
                        .as_deref()
                        .map(str::trim)
                        .unwrap_or("")
                        .is_empty()
                    {
                        errors.push(SchemaError {
                            code: "module.schema.missing-binding",
                            path: format!("providers.{}.targets.{}", p.name, ts.target.as_str()),
                            message: "supported target has no compiled implementation binding (LLP 1172.008 E3/E7)".into(),
                            fix: "declare a binding symbol or mark supported = false with a refusal_reason".into(),
                        });
                    }
                } else if ts
                    .refusal_reason
                    .as_deref()
                    .map(str::trim)
                    .unwrap_or("")
                    .is_empty()
                {
                    errors.push(SchemaError {
                        code: "module.schema.missing-refusal-reason",
                        path: format!("providers.{}.targets.{}", p.name, ts.target.as_str()),
                        message: "unsupported target must declare an explicit refusal_reason"
                            .into(),
                        fix: "set refusal_reason explaining why the target is excluded".into(),
                    });
                }
            }
            for t in Target::ALL {
                if !seen_targets.contains(&t) {
                    errors.push(SchemaError {
                        code: "module.schema.unhandled-target",
                        path: format!("providers.{}.targets.{}", p.name, t.as_str()),
                        message: format!(
                            "provider {:?} has neither a binding nor a declared refusal for target {} (LLP 1172.008 E3)",
                            p.name,
                            t.as_str()
                        ),
                        fix: "declare every target explicitly as supported with a binding or unsupported with a refusal_reason".into(),
                    });
                }
            }
        }
    }

    fn validate_operations(
        &self,
        type_names: &BTreeSet<String>,
        slice_names: &BTreeSet<String>,
        coord_names: &BTreeSet<String>,
        errors: &mut Vec<SchemaError>,
    ) {
        let mut op_map: BTreeMap<&str, &OperationDecl> = BTreeMap::new();
        for op in &self.operations {
            if !is_ident(&op.name) || op_map.insert(op.name.as_str(), op).is_some() {
                errors.push(SchemaError {
                    code: "module.schema.operation",
                    path: format!("operations.{}", op.name),
                    message: "operation name must be a unique identifier".into(),
                    fix: "rename duplicate or invalid operation names".into(),
                });
            }
            if !slice_names.contains(&op.slice) {
                errors.push(SchemaError {
                    code: "module.schema.unknown-slice",
                    path: format!("operations.{}.slice", op.name),
                    message: format!("unknown capability slice {:?}", op.slice),
                    fix: "reference a declared slice in [[slices]]".into(),
                });
            }
            if op.affinity == ExecutionAffinity::Main && op.sync_from_owner {
                errors.push(SchemaError {
                    code: "module.schema.sync-main-call",
                    path: format!("operations.{}", op.name),
                    message: "owner thread cannot call a main-bound operation synchronously (LLP 1172.008 E2)".into(),
                    fix: "set sync_from_owner = false and call asynchronously via later".into(),
                });
            }
            for coord in &op.coordinators {
                if !coord_names.contains(coord) {
                    errors.push(SchemaError {
                        code: "module.schema.unknown-coordinator",
                        path: format!("operations.{}.coordinators", op.name),
                        message: format!("unknown host coordinator {:?}", coord),
                        fix: "declare the coordinator in [[coordinators]]".into(),
                    });
                }
            }
            for arg in &op.args {
                validate_type_ref(
                    &arg.ty,
                    type_names,
                    &format!("operations.{}.args.{}", op.name, arg.name),
                    errors,
                );
            }
            validate_type_ref(
                &op.result,
                type_names,
                &format!("operations.{}.result", op.name),
                errors,
            );
            for cb in &op.callbacks {
                if cb.budget_ms == 0 {
                    errors.push(SchemaError {
                        code: "module.schema.callback-budget",
                        path: format!("operations.{}.callbacks.{}", op.name, cb.name),
                        message:
                            "bidirectional callback must declare a positive session-clock budget_ms"
                                .into(),
                        fix: "set budget_ms > 0".into(),
                    });
                }
                for arg in &cb.args {
                    validate_type_ref(
                        &arg.ty,
                        type_names,
                        &format!(
                            "operations.{}.callbacks.{}.args.{}",
                            op.name, cb.name, arg.name
                        ),
                        errors,
                    );
                }
                validate_type_ref(
                    &cb.result,
                    type_names,
                    &format!("operations.{}.callbacks.{}.result", op.name, cb.name),
                    errors,
                );
            }
        }
        // Validate statically declared reentrant callback targets form subsets of the outer lease (E2).
        for op in &self.operations {
            let outer_resources: BTreeSet<ResourceKey> = effective_resources(self, op);
            for cb in &op.callbacks {
                for target_name in &cb.allowed_reentrant_ops {
                    if !op.retain_lease_across_callbacks {
                        errors.push(SchemaError {
                            code: "module.schema.reentrant-without-retained-lease",
                            path: format!("operations.{}.callbacks.{}", op.name, cb.name),
                            message: format!(
                                "callback {:?} lists reentrant target {:?} but outer op does not set retain_lease_across_callbacks = true",
                                cb.name, target_name
                            ),
                            fix: "set retain_lease_across_callbacks = true or clear allowed_reentrant_ops".into(),
                        });
                        continue;
                    }
                    let Some(target_op) = op_map.get(target_name.as_str()) else {
                        errors.push(SchemaError {
                            code: "module.schema.unknown-reentrant-target",
                            path: format!("operations.{}.callbacks.{}", op.name, cb.name),
                            message: format!(
                                "unknown reentrant target operation {:?}",
                                target_name
                            ),
                            fix: "reference an operation declared in [[operations]]".into(),
                        });
                        continue;
                    };
                    let inner_resources = effective_resources(self, target_op);
                    if !inner_resources.is_subset(&outer_resources) {
                        errors.push(SchemaError {
                            code: "module.schema.reentrant-resource-expansion",
                            path: format!("operations.{}.callbacks.{}", op.name, cb.name),
                            message: format!(
                                "reentrant target {:?} requests resources outside outer op {:?}'s declared lease set (LLP 1172.008 E2)",
                                target_name, op.name
                            ),
                            fix: "acquire all required resources in the outer operation's declared set or remove the reentrant edge".into(),
                        });
                    }
                }
            }
        }
    }

    fn validate_published_and_streams(
        &self,
        type_names: &BTreeSet<String>,
        slice_names: &BTreeSet<String>,
        errors: &mut Vec<SchemaError>,
    ) {
        let mut pseen = BTreeSet::new();
        for pv in &self.published_values {
            if !is_ident(&pv.name) || !pseen.insert(pv.name.as_str()) {
                errors.push(SchemaError {
                    code: "module.schema.published",
                    path: format!("published_values.{}", pv.name),
                    message: "published value name must be a unique identifier".into(),
                    fix: "rename duplicate or invalid published value".into(),
                });
            }
            if !slice_names.contains(&pv.slice) {
                errors.push(SchemaError {
                    code: "module.schema.unknown-slice",
                    path: format!("published_values.{}.slice", pv.name),
                    message: format!("unknown capability slice {:?}", pv.slice),
                    fix: "reference a declared slice".into(),
                });
            }
            validate_type_ref(
                &pv.ty,
                type_names,
                &format!("published_values.{}", pv.name),
                errors,
            );
        }
        let mut sseen = BTreeSet::new();
        for st in &self.streams {
            if !is_ident(&st.name) || !sseen.insert(st.name.as_str()) {
                errors.push(SchemaError {
                    code: "module.schema.stream",
                    path: format!("streams.{}", st.name),
                    message: "stream name must be a unique identifier".into(),
                    fix: "rename duplicate or invalid stream".into(),
                });
            }
            if !slice_names.contains(&st.slice) {
                errors.push(SchemaError {
                    code: "module.schema.unknown-slice",
                    path: format!("streams.{}.slice", st.name),
                    message: format!("unknown capability slice {:?}", st.slice),
                    fix: "reference a declared slice".into(),
                });
            }
            match st.contract {
                StreamContract::LatestValue { window_ms: 0 } => {
                    errors.push(SchemaError {
                        code: "module.schema.stream-window",
                        path: format!("streams.{}.contract", st.name),
                        message: "latest-value stream window_ms must be > 0".into(),
                        fix: "set window_ms to a positive value such as 16".into(),
                    });
                }
                StreamContract::Lossless { capacity: 0 }
                | StreamContract::LossTolerant { capacity: 0 } => {
                    errors.push(SchemaError {
                        code: "module.schema.stream-capacity",
                        path: format!("streams.{}.contract", st.name),
                        message: "bounded stream capacity must be > 0".into(),
                        fix: "set capacity to a positive bound".into(),
                    });
                }
                _ => {}
            }
            validate_type_ref(
                &st.item,
                type_names,
                &format!("streams.{}.item", st.name),
                errors,
            );
        }
    }

    fn validate_views(
        &self,
        type_names: &BTreeSet<String>,
        slice_names: &BTreeSet<String>,
        errors: &mut Vec<SchemaError>,
    ) {
        let mut vseen = BTreeSet::new();
        for v in &self.views {
            let tag = self.kind == ModuleKind::AppLocal && v.name.contains('-') && is_slug(&v.name);
            if !(is_ident(&v.name) || tag) || !vseen.insert(v.name.as_str()) {
                errors.push(SchemaError {
                    code: "module.schema.view",
                    path: format!("views.{}", v.name),
                    message: "view name must be a unique identifier".into(),
                    fix: "rename duplicate or invalid view".into(),
                });
            }
            if !slice_names.contains(&v.slice) {
                errors.push(SchemaError {
                    code: "module.schema.unknown-slice",
                    path: format!("views.{}.slice", v.name),
                    message: format!("unknown capability slice {:?}", v.slice),
                    fix: "reference a declared slice".into(),
                });
            }
            for prop in &v.props {
                validate_type_ref(
                    &prop.ty,
                    type_names,
                    &format!("views.{}.props.{}", v.name, prop.name),
                    errors,
                );
            }
            let mut cseen = BTreeSet::new();
            for cmd in &v.commands {
                if !is_ident(&cmd.name) || !cseen.insert(cmd.name.as_str()) {
                    errors.push(SchemaError {
                        code: "module.schema.view-command",
                        path: format!("views.{}.commands.{}", v.name, cmd.name),
                        message: "view command name must be unique per view".into(),
                        fix: "rename duplicate command".into(),
                    });
                }
                for arg in &cmd.args {
                    validate_type_ref(
                        &arg.ty,
                        type_names,
                        &format!("views.{}.commands.{}.args.{}", v.name, cmd.name, arg.name),
                        errors,
                    );
                }
            }
            let mut eseen = BTreeSet::new();
            for ev in &v.events {
                if !is_ident(&ev.name) || !eseen.insert(ev.name.as_str()) {
                    errors.push(SchemaError {
                        code: "module.schema.view-event",
                        path: format!("views.{}.events.{}", v.name, ev.name),
                        message: "view event name must be unique per view".into(),
                        fix: "rename duplicate event".into(),
                    });
                }
                validate_type_ref(
                    &ev.payload,
                    type_names,
                    &format!("views.{}.events.{}.payload", v.name, ev.name),
                    errors,
                );
            }
        }
    }

    fn validate_activation_roots(
        &self,
        slice_names: &BTreeSet<String>,
        errors: &mut Vec<SchemaError>,
    ) {
        let mut seen = BTreeSet::new();
        for root in &self.activation_roots {
            if !is_slug(&root.id) || !seen.insert(root.id.as_str()) {
                errors.push(SchemaError {
                    code: "module.schema.activation-root",
                    path: format!("activation_roots.{}", root.id),
                    message: "activation root id must be a unique lowercase slug".into(),
                    fix: "rename duplicate or invalid activation root".into(),
                });
            }
            if !slice_names.contains(&root.slice) {
                errors.push(SchemaError {
                    code: "module.schema.unknown-slice",
                    path: format!("activation_roots.{}.slice", root.id),
                    message: format!("unknown capability slice {:?}", root.slice),
                    fix: "reference a declared slice".into(),
                });
            }
        }
    }

    pub fn provider(&self, name: &str) -> Option<&ProviderDecl> {
        self.providers.iter().find(|p| p.name == name)
    }

    pub fn default_provider(&self, target: Target) -> Option<&ProviderDecl> {
        self.providers
            .iter()
            .find(|p| p.default_for_targets.contains(&target))
            .or_else(|| self.providers.first())
    }

    pub fn slice(&self, name: &str) -> Option<&SliceDecl> {
        self.slices.iter().find(|s| s.name == name)
    }
}

/// Effective globally ordered resource set for an operation, combining its package resources
/// and any host OS coordinators (addressed under synthetic `"host-coordinator"` package key).
pub fn effective_resources(schema: &ModuleSchema, op: &OperationDecl) -> BTreeSet<ResourceKey> {
    let mut set = BTreeSet::new();
    for r in &op.resources {
        set.insert(r.clone());
    }
    for coord in &op.coordinators {
        set.insert(ResourceKey::new(
            format!("coordinator:{}", schema.package_id),
            coord.clone(),
        ));
    }
    set
}

fn validate_type_ref(
    ty: &TypeRef,
    known: &BTreeSet<String>,
    path: &str,
    errors: &mut Vec<SchemaError>,
) {
    match ty {
        TypeRef::Int {
            min: Some(lo),
            max: Some(hi),
        } if lo > hi => {
            errors.push(SchemaError {
                code: "module.schema.range",
                path: path.into(),
                message: format!("integer min ({lo}) exceeds max ({hi})"),
                fix: "ensure min <= max".into(),
            });
        }
        TypeRef::Float { min, max } => {
            if min.is_some_and(|v| !v.is_finite()) || max.is_some_and(|v| !v.is_finite()) {
                errors.push(SchemaError {
                    code: "module.schema.range",
                    path: path.into(),
                    message: "float bounds must be finite".into(),
                    fix: "use finite min/max values".into(),
                });
            } else if let (Some(lo), Some(hi)) = (min, max) {
                if lo > hi {
                    errors.push(SchemaError {
                        code: "module.schema.range",
                        path: path.into(),
                        message: format!("float min ({lo}) exceeds max ({hi})"),
                        fix: "ensure min <= max".into(),
                    });
                }
            }
        }
        TypeRef::Option { inner } => validate_type_ref(inner, known, path, errors),
        TypeRef::List { item, .. } => validate_type_ref(item, known, path, errors),
        TypeRef::Named { name } if !known.contains(name) => {
            errors.push(SchemaError {
                code: "module.schema.unknown-type",
                path: path.into(),
                message: format!("unknown named type {:?}", name),
                fix: "declare the shape or enum in the same schema".into(),
            });
        }
        _ => {}
    }
}

fn is_slug(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && s.as_bytes()[0].is_ascii_lowercase()
}

fn is_ident(s: &str) -> bool {
    !s.is_empty()
        && s.as_bytes()[0].is_ascii_alphabetic()
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}
