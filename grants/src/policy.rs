//! Canonical `grants.json` v1 policy engine, inductive privileged-package closure,
//! split compile/runtime digests, OTA `StoreCeiling`, and `PolicyDiff` (`Ibex design record 0013` §3,
//! `Ibex design record 0013.000` §3.1–3.3).

use crate::sha256::{sha256, Sha256};
use crate::subsumes::set_subsumes_grant;
use crate::{FetchTarget, Grant, GrantSet, Presence};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[path = "policy_parse.rs"]
mod parse;
#[cfg(test)]
#[path = "policy_tests.rs"]
mod tests;

/// Reserved root principal name for the application itself.
pub const APP_PRINCIPAL: &str = "app";

/// Allowed `injectGlobals` names in `grants.json` v1 (`Ibex design record 0013` §3.4).
pub const ALLOWED_INJECT_GLOBALS: [&str; 2] = ["fetch", "WebSocket"];

/// An OS/runner entitlement (`device.*` or `runtime.*`) stripped before VM binding
/// and checked against [`StoreCeiling`] on OTA updates.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RunnerEntitlement {
    pub cap: String,
    pub target: String,
}

/// Shared carrier consumable budget specification (`Ibex design record 0013` §3.2).
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CarrierBudgetSpec {
    pub max_calls: Option<u64>,
    pub max_request_bytes: Option<u64>,
    pub max_response_bytes: Option<u64>,
    pub max_bytes_out: Option<u64>,
    pub max_concurrent: Option<u32>,
}

impl CarrierBudgetSpec {
    fn validate_for(&self, family: &str) -> Result<(), String> {
        match family {
            "net.fetch" | "native.module" => Ok(()),
            "fs.read" | "env.read"
                if self.max_request_bytes.is_some() || self.max_bytes_out.is_some() =>
            {
                Err(format!("{family} has no outbound body to meter"))
            }
            "fs.write" if self.max_response_bytes.is_some() => {
                Err("fs.write has no response body to meter".into())
            }
            "fs.read" | "fs.write" | "env.read" => Ok(()),
            _ => Err(format!("no budgeted carrier for {family}")),
        }
    }

    /// True when every configured cap in `self` is at least as strict as `ceiling`.
    pub fn is_within_ceiling(&self, ceiling: &Self) -> bool {
        let within_u64 = |val: Option<u64>, ceil: Option<u64>| match (val, ceil) {
            (_, None) => true,
            (Some(v), Some(c)) => v <= c,
            (None, Some(_)) => false,
        };
        let within_u32 = |val: Option<u32>, ceil: Option<u32>| match (val, ceil) {
            (_, None) => true,
            (Some(v), Some(c)) => v <= c,
            (None, Some(_)) => false,
        };
        within_u64(self.max_calls, ceiling.max_calls)
            && within_u64(self.max_request_bytes, ceiling.max_request_bytes)
            && within_u64(self.max_response_bytes, ceiling.max_response_bytes)
            && within_u64(self.max_bytes_out, ceiling.max_bytes_out)
            && within_u32(self.max_concurrent, ceiling.max_concurrent)
    }

    fn hash_into(&self, h: &mut Sha256) {
        let opt_u64 = |h: &mut Sha256, v: Option<u64>| match v {
            None => h.update(&[0]),
            Some(n) => {
                h.update(&[1]);
                h.update_u64(n);
            }
        };
        opt_u64(h, self.max_calls);
        opt_u64(h, self.max_request_bytes);
        opt_u64(h, self.max_response_bytes);
        opt_u64(h, self.max_bytes_out);
        opt_u64(h, self.max_concurrent.map(u64::from));
    }
}

/// Per-package grant, importer allowlist, lexical global injection, and sub-budget configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageGrantConfig {
    pub inject_globals: BTreeSet<String>,
    pub allow_importers: BTreeSet<String>,
    pub grants: GrantSet,
    pub limits: BTreeMap<String, CarrierBudgetSpec>,
}

impl Default for PackageGrantConfig {
    fn default() -> Self {
        Self {
            inject_globals: BTreeSet::new(),
            allow_importers: [APP_PRINCIPAL.to_string()].into_iter().collect(),
            grants: GrantSet::none(),
            limits: BTreeMap::new(),
        }
    }
}

/// Canonical `grants.json` v1 policy (`Ibex design record 0013` §3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppGrantPolicy {
    pub version: u32,
    pub app: GrantSet,
    pub app_secret_presence: BTreeMap<String, Presence>,
    pub runner_entitlements: BTreeSet<RunnerEntitlement>,
    pub packages: BTreeMap<String, PackageGrantConfig>,
    pub limits: BTreeMap<String, CarrierBudgetSpec>,
}

impl AppGrantPolicy {
    /// Default empty v1 policy — zero ambient authority.
    pub fn empty() -> Self {
        Self {
            version: 1,
            app: GrantSet::none(),
            app_secret_presence: BTreeMap::new(),
            runner_entitlements: BTreeSet::new(),
            packages: BTreeMap::new(),
            limits: BTreeMap::new(),
        }
    }

    /// Parse `grants.json` v1 strictly, failing closed on any unknown field or invalid target.
    pub fn parse_json(input: &str) -> Result<Self, String> {
        parse::parse_policy_json(input)
    }

    /// Resolve this policy against the lockfile module graph, enforcing:
    /// 1. Every declared package principal exists in `graph.packages`.
    /// 2. Every package grant is subsumed by `self.app`.
    /// 3. Inductive privileged-package closure: granted packages and every non-`"app"`
    ///    package listed in their `allowImporters` are gated against unauthorized imports.
    /// 4. Split `compile_policy_digest` vs. `resolved_policy_digest` covering transitive
    ///    dependencies of granted packages and all privileged edges.
    pub fn resolve(&self, graph: &ModuleGraphInput) -> Result<ResolvedPolicy, Vec<String>> {
        let mut errors = Vec::new();

        for (family, spec) in self
            .limits
            .iter()
            .chain(self.packages.values().flat_map(|pkg| &pkg.limits))
        {
            if let Err(error) = spec.validate_for(family) {
                errors.push(error);
            }
        }

        // 1. Every declared package must exist in the resolved lockfile graph.
        for pkg_id in self.packages.keys() {
            if !graph.packages.contains_key(pkg_id) {
                errors.push(format!(
                    "grants.json declares package `{pkg_id}` which is absent from the module graph"
                ));
            }
        }

        // 2. Ceiling check: every package grant and carrier limit must stay within `app`.
        for (pkg_id, cfg) in &self.packages {
            if !self.app.subsumes(&cfg.grants) {
                errors.push(format!(
                    "package `{pkg_id}` grants exceed `app` authority ceiling"
                ));
            }
            for (family, app_limit) in &self.limits {
                if let Some(pkg_limit) = cfg.limits.get(family) {
                    if !pkg_limit.is_within_ceiling(app_limit) {
                        errors.push(format!(
                            "package `{pkg_id}` limits.{family} exceed `app` limits ceiling"
                        ));
                    }
                }
            }
        }

        // 3. Inductive privileged-package closure (Ibex design record 0013.000 §3.2):
        //    Seed = every package with non-empty `grants`.
        //    Step = every non-"app" package listed in `allowImporters` of a privileged package.
        let mut privileged_packages: BTreeSet<String> = self
            .packages
            .iter()
            .filter(|(_, cfg)| !cfg.grants.is_empty())
            .map(|(pkg_id, _)| pkg_id.clone())
            .collect();
        let mut queue: VecDeque<String> = privileged_packages.iter().cloned().collect();
        while let Some(priv_pkg) = queue.pop_front() {
            let importers = effective_allow_importers(&self.packages, &priv_pkg);
            for importer in importers {
                if importer == APP_PRINCIPAL {
                    continue;
                }
                if !graph.packages.contains_key(&importer) {
                    errors.push(format!(
                        "allowImporters on `{priv_pkg}` names unknown package `{importer}`"
                    ));
                    continue;
                }
                if privileged_packages.insert(importer.clone()) {
                    queue.push_back(importer);
                }
            }
        }

        // 4. Validate every graph import edge and derive `allowed_imports` + `privileged_edges`.
        let mut allowed_imports: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut privileged_edges: BTreeSet<(String, String)> = BTreeSet::new();
        for (importer, targets) in &graph.edges {
            if importer != APP_PRINCIPAL && !graph.packages.contains_key(importer) {
                errors.push(format!(
                    "module graph edge importer `{importer}` is missing from graph.packages"
                ));
            }
            for target in targets {
                if target != APP_PRINCIPAL && !graph.packages.contains_key(target) {
                    errors.push(format!(
                        "module graph edge target `{target}` is missing from graph.packages"
                    ));
                    continue;
                }
                if privileged_packages.contains(target) {
                    let allow_set = effective_allow_importers(&self.packages, target);
                    if !allow_set.contains(importer) {
                        errors.push(format!(
                            "unauthorized import edge `{importer}` -> privileged package `{target}` (not listed in allowImporters)"
                        ));
                    } else {
                        privileged_edges.insert((importer.clone(), target.clone()));
                        allowed_imports
                            .entry(importer.clone())
                            .or_default()
                            .insert(target.clone());
                    }
                } else {
                    // Unprivileged `{}` target: auto-derived from lockfile graph.
                    allowed_imports
                        .entry(importer.clone())
                        .or_default()
                        .insert(target.clone());
                }
            }
        }

        // 5. Collect integrity hashes for:
        //    - every privileged package
        //    - every non-"app" allowed importer appearing in privileged_edges
        //    - transitive dependency closure of every granted package
        let mut covered_pkgs: BTreeSet<String> = privileged_packages.clone();
        for (importer, _) in &privileged_edges {
            if importer != APP_PRINCIPAL {
                covered_pkgs.insert(importer.clone());
            }
        }
        let mut dep_queue: VecDeque<String> = self
            .packages
            .iter()
            .filter(|(_, cfg)| !cfg.grants.is_empty())
            .map(|(pkg_id, _)| pkg_id.clone())
            .collect();
        let mut visited_deps: BTreeSet<String> = dep_queue.iter().cloned().collect();
        while let Some(pkg) = dep_queue.pop_front() {
            if let Some(deps) = graph.edges.get(&pkg) {
                for dep in deps {
                    if dep != APP_PRINCIPAL && visited_deps.insert(dep.clone()) {
                        covered_pkgs.insert(dep.clone());
                        dep_queue.push_back(dep.clone());
                    }
                }
            }
        }

        let mut covered_package_hashes = BTreeMap::new();
        for pkg in &covered_pkgs {
            match graph.packages.get(pkg) {
                Some(hash) if !hash.is_empty() => {
                    covered_package_hashes.insert(pkg.clone(), hash.clone());
                }
                _ => {
                    errors.push(format!(
                        "missing non-empty content integrity hash for covered package `{pkg}`"
                    ));
                }
            }
        }

        if !errors.is_empty() {
            return Err(errors);
        }

        let compile_policy_digest =
            compute_compile_policy_digest(self, graph, &allowed_imports, &privileged_packages);
        let resolved_policy_digest = compute_resolved_policy_digest(
            self,
            &compile_policy_digest,
            &covered_package_hashes,
            &privileged_edges,
        );

        Ok(ResolvedPolicy {
            policy: self.clone(),
            privileged_packages,
            privileged_edges,
            allowed_imports,
            covered_package_hashes,
            compile_policy_digest,
            resolved_policy_digest,
        })
    }
}

/// Lockfile-resolved package integrity table and import graph fed into [`AppGrantPolicy::resolve`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModuleGraphInput {
    /// `package_id -> content_integrity_hash` (every third-party/workspace package).
    pub packages: BTreeMap<String, String>,
    /// `importer_id -> imported package_ids` (`"app"` is the root application principal).
    pub edges: BTreeMap<String, BTreeSet<String>>,
}

/// Validated, lockfile-bound policy with split compile and runtime digests (`Ibex design record 0013.000` §3.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedPolicy {
    policy: AppGrantPolicy,
    privileged_packages: BTreeSet<String>,
    privileged_edges: BTreeSet<(String, String)>,
    allowed_imports: BTreeMap<String, BTreeSet<String>>,
    covered_package_hashes: BTreeMap<String, String>,
    compile_policy_digest: [u8; 32],
    resolved_policy_digest: [u8; 32],
}

impl ResolvedPolicy {
    pub fn policy(&self) -> &AppGrantPolicy {
        &self.policy
    }

    pub fn allowed_imports(&self) -> &BTreeMap<String, BTreeSet<String>> {
        &self.allowed_imports
    }

    /// Static `GrantSet` for `principal` (`"app"` gets `policy.app`; unknown packages get empty `{}`).
    pub fn grants_for_principal(&self, principal: &str) -> &GrantSet {
        if principal == APP_PRINCIPAL {
            &self.policy.app
        } else if let Some(cfg) = self.policy.packages.get(principal) {
            &cfg.grants
        } else {
            empty_grant_set()
        }
    }

    /// True when `principal` is statically allowed to bind virtual capability specifier `cap_spec`
    /// (`exact:http`, `exact:ws`, `exact:fs`, `exact:sqlite`, `exact:kv`, `exact:secret`,
    /// `exact:env`, or `exact:mod/<name>`).
    pub fn allows_capability_binding(&self, principal: &str, cap_spec: &str) -> bool {
        let grants = self.grants_for_principal(principal);
        if cap_spec == "exact:http" {
            return grants.iter().any(|g| g.family_name() == "net.fetch");
        }
        if cap_spec == "exact:ws" {
            return grants.iter().any(|g| g.family_name() == "net.websocket");
        }
        if cap_spec == "exact:fs" {
            return grants
                .iter()
                .any(|g| matches!(g, Grant::FsRead(_) | Grant::FsWrite(_)));
        }
        if cap_spec == "exact:sqlite" {
            return grants.iter().any(|g| matches!(g, Grant::SqliteOpen(_)));
        }
        if cap_spec == "exact:kv" {
            return grants.iter().any(|g| matches!(g, Grant::StorageKv(_)));
        }
        if cap_spec == "exact:secret" {
            return grants.iter().any(|g| matches!(g, Grant::SecretKeep(_)));
        }
        if cap_spec == "exact:env" {
            return grants.iter().any(|g| matches!(g, Grant::EnvRead(_)));
        }
        if let Some(module_name) = cap_spec.strip_prefix("exact:mod/") {
            return grants
                .iter()
                .any(|g| matches!(g, Grant::NativeModule { module, .. } if module == module_name));
        }
        false
    }

    /// Optional package-level carrier budget for `(principal, family)`.
    pub fn package_budget(&self, principal: &str, family: &str) -> Option<&CarrierBudgetSpec> {
        if principal == APP_PRINCIPAL {
            return None;
        }
        self.policy
            .packages
            .get(principal)
            .and_then(|cfg| cfg.limits.get(family))
    }

    /// Optional app-level carrier budget for `family`.
    pub fn app_budget(&self, family: &str) -> Option<&CarrierBudgetSpec> {
        self.policy.limits.get(family)
    }
}

fn empty_grant_set() -> &'static GrantSet {
    static EMPTY: std::sync::OnceLock<GrantSet> = std::sync::OnceLock::new();
    EMPTY.get_or_init(GrantSet::none)
}

/// Authority ceiling baked into an app-store binary covering BOTH runtime grants and
/// OS/runner entitlements (`Ibex design record 0013.000` §3.3).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StoreCeiling {
    pub app: GrantSet,
    pub runner_entitlements: BTreeSet<RunnerEntitlement>,
    pub limits: BTreeMap<String, CarrierBudgetSpec>,
}

/// Validate that an OTA `ResolvedPolicy` stays strictly within `store_ceiling`.
pub fn validate_ota_ceiling(
    store_ceiling: &StoreCeiling,
    ota_policy: &ResolvedPolicy,
) -> Result<(), Vec<String>> {
    let mut violations = Vec::new();
    for grant in ota_policy.policy.app.iter() {
        if !set_subsumes_grant(&store_ceiling.app, grant) {
            violations.push(format!(
                "OTA app grant `{}` exceeds store binary ceiling",
                canonical_grant_label(grant)
            ));
        }
    }
    for (pkg_id, cfg) in &ota_policy.policy.packages {
        for grant in cfg.grants.iter() {
            if !set_subsumes_grant(&store_ceiling.app, grant) {
                violations.push(format!(
                    "OTA package `{pkg_id}` grant `{}` exceeds store binary ceiling",
                    canonical_grant_label(grant)
                ));
            }
        }
    }
    for ent in &ota_policy.policy.runner_entitlements {
        if !store_ceiling.runner_entitlements.contains(ent) {
            violations.push(format!(
                "OTA runner entitlement `{} {}` exceeds store binary ceiling",
                ent.cap, ent.target
            ));
        }
    }
    for (family, ceiling) in &store_ceiling.limits {
        let app_limit = ota_policy
            .policy
            .limits
            .get(family)
            .cloned()
            .unwrap_or_default();
        if !app_limit.is_within_ceiling(ceiling) {
            violations.push(format!(
                "OTA app limits.{family} exceeds store binary ceiling"
            ));
        }
        for (pkg_id, cfg) in &ota_policy.policy.packages {
            if let Some(pkg_limit) = cfg.limits.get(family) {
                if !pkg_limit.is_within_ceiling(ceiling) {
                    violations.push(format!(
                        "OTA package `{pkg_id}` limits.{family} exceeds store binary ceiling"
                    ));
                }
            }
        }
    }
    if violations.is_empty() {
        Ok(())
    } else {
        Err(violations)
    }
}

/// Host-signed / approved install-time binding verified in Gate 1 (`Ibex design record 0013.000` §3.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovedDeployRecord {
    pub ibc_sha256: [u8; 32],
    pub compile_policy_digest: [u8; 32],
    pub resolved_policy_digest: [u8; 32],
}

impl ApprovedDeployRecord {
    /// Construct an approval record binding `ibc_bytes` and `policy` together.
    pub fn from_artifacts(ibc_bytes: &[u8], policy: &ResolvedPolicy) -> Self {
        Self {
            ibc_sha256: sha256(ibc_bytes),
            compile_policy_digest: policy.compile_policy_digest,
            resolved_policy_digest: policy.resolved_policy_digest,
        }
    }

    /// Gate 1 verification before loading `.ibc` into a VM: fails closed on any mismatch.
    pub fn verify_module_load(
        &self,
        ibc_bytes: &[u8],
        policy: &ResolvedPolicy,
    ) -> Result<(), String> {
        let actual_ibc = sha256(ibc_bytes);
        if actual_ibc != self.ibc_sha256 {
            return Err("Gate 1 refusal: .ibc digest does not match approved deploy record".into());
        }
        if policy.compile_policy_digest != self.compile_policy_digest {
            return Err(
                "Gate 1 refusal: compile_policy_digest mismatch (policy change requires rebuild)"
                    .into(),
            );
        }
        if policy.resolved_policy_digest != self.resolved_policy_digest {
            return Err(
                "Gate 1 refusal: resolved_policy_digest does not match approved deploy record"
                    .into(),
            );
        }
        Ok(())
    }
}

/// One structured policy diff item (`Ibex design record 0013` §3.5).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct DiffEntry {
    pub scope: String,
    pub detail: String,
}

/// Semantic difference between two resolved policies (`Ibex design record 0013` §3.5).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PolicyDiff {
    pub added: Vec<DiffEntry>,
    pub widened: Vec<DiffEntry>,
    pub content_changed: Vec<DiffEntry>,
    pub narrowed: Vec<DiffEntry>,
    pub removed: Vec<DiffEntry>,
}

impl PolicyDiff {
    /// True whenever non-agent (human / CI) approval is required against `resolved_policy_digest`.
    pub fn requires_human_approval(&self) -> bool {
        !self.added.is_empty() || !self.widened.is_empty() || !self.content_changed.is_empty()
    }

    /// True when both resolved policies are semantically identical.
    pub fn is_empty(&self) -> bool {
        self.added.is_empty()
            && self.widened.is_empty()
            && self.content_changed.is_empty()
            && self.narrowed.is_empty()
            && self.removed.is_empty()
    }
}

/// Compute a structured [`PolicyDiff`] between two resolved policies.
pub fn diff_resolved(before: &ResolvedPolicy, after: &ResolvedPolicy) -> PolicyDiff {
    let mut diff = PolicyDiff::default();

    // 1. App runtime grants and secret presence requirements
    diff_grant_sets(
        APP_PRINCIPAL,
        &before.policy.app,
        &after.policy.app,
        &mut diff,
    );
    diff_secret_presence(
        &before.policy.app_secret_presence,
        &after.policy.app_secret_presence,
        &mut diff,
    );

    // 2. Runner entitlements
    for ent in after
        .policy
        .runner_entitlements
        .difference(&before.policy.runner_entitlements)
    {
        diff.added.push(DiffEntry {
            scope: APP_PRINCIPAL.into(),
            detail: format!("entitlement {} {}", ent.cap, ent.target),
        });
    }
    for ent in before
        .policy
        .runner_entitlements
        .difference(&after.policy.runner_entitlements)
    {
        diff.removed.push(DiffEntry {
            scope: APP_PRINCIPAL.into(),
            detail: format!("entitlement {} {}", ent.cap, ent.target),
        });
    }

    // 3. Per-package grants, injectGlobals, allowImporters, and package budgets
    let all_pkgs: BTreeSet<&String> = before
        .policy
        .packages
        .keys()
        .chain(after.policy.packages.keys())
        .collect();
    for pkg in all_pkgs {
        match (
            before.policy.packages.get(pkg),
            after.policy.packages.get(pkg),
        ) {
            (None, Some(after_cfg)) => {
                for g in after_cfg.grants.iter() {
                    diff.added.push(DiffEntry {
                        scope: pkg.clone(),
                        detail: canonical_grant_label(g),
                    });
                }
                for glob in &after_cfg.inject_globals {
                    diff.added.push(DiffEntry {
                        scope: pkg.clone(),
                        detail: format!("injectGlobals:{glob}"),
                    });
                }
                let default_importers: BTreeSet<String> =
                    [APP_PRINCIPAL.to_string()].into_iter().collect();
                for imp in after_cfg.allow_importers.difference(&default_importers) {
                    diff.widened.push(DiffEntry {
                        scope: pkg.clone(),
                        detail: format!("allowImporters:+{imp}"),
                    });
                }
                for imp in default_importers.difference(&after_cfg.allow_importers) {
                    diff.narrowed.push(DiffEntry {
                        scope: pkg.clone(),
                        detail: format!("allowImporters:-{imp}"),
                    });
                }
                diff_limit_maps(pkg, &BTreeMap::new(), &after_cfg.limits, &mut diff);
            }
            (Some(before_cfg), None) => {
                for g in before_cfg.grants.iter() {
                    diff.removed.push(DiffEntry {
                        scope: pkg.clone(),
                        detail: canonical_grant_label(g),
                    });
                }
                for glob in &before_cfg.inject_globals {
                    diff.removed.push(DiffEntry {
                        scope: pkg.clone(),
                        detail: format!("injectGlobals:{glob}"),
                    });
                }
                let default_importers: BTreeSet<String> =
                    [APP_PRINCIPAL.to_string()].into_iter().collect();
                for imp in default_importers.difference(&before_cfg.allow_importers) {
                    diff.widened.push(DiffEntry {
                        scope: pkg.clone(),
                        detail: format!("allowImporters:+{imp}"),
                    });
                }
                for imp in before_cfg.allow_importers.difference(&default_importers) {
                    diff.narrowed.push(DiffEntry {
                        scope: pkg.clone(),
                        detail: format!("allowImporters:-{imp}"),
                    });
                }
                diff_limit_maps(pkg, &before_cfg.limits, &BTreeMap::new(), &mut diff);
            }
            (Some(b_cfg), Some(a_cfg)) => {
                diff_grant_sets(pkg, &b_cfg.grants, &a_cfg.grants, &mut diff);
                for glob in a_cfg.inject_globals.difference(&b_cfg.inject_globals) {
                    diff.added.push(DiffEntry {
                        scope: pkg.clone(),
                        detail: format!("injectGlobals:{glob}"),
                    });
                }
                for glob in b_cfg.inject_globals.difference(&a_cfg.inject_globals) {
                    diff.removed.push(DiffEntry {
                        scope: pkg.clone(),
                        detail: format!("injectGlobals:{glob}"),
                    });
                }
                for imp in a_cfg.allow_importers.difference(&b_cfg.allow_importers) {
                    diff.widened.push(DiffEntry {
                        scope: pkg.clone(),
                        detail: format!("allowImporters:+{imp}"),
                    });
                }
                for imp in b_cfg.allow_importers.difference(&a_cfg.allow_importers) {
                    diff.narrowed.push(DiffEntry {
                        scope: pkg.clone(),
                        detail: format!("allowImporters:-{imp}"),
                    });
                }
                diff_limit_maps(pkg, &b_cfg.limits, &a_cfg.limits, &mut diff);
            }
            (None, None) => {}
        }
    }

    // 4. App-level carrier limits
    diff_limit_maps(
        APP_PRINCIPAL,
        &before.policy.limits,
        &after.policy.limits,
        &mut diff,
    );

    // 5. Privileged import edges
    for edge in after.privileged_edges.difference(&before.privileged_edges) {
        diff.added.push(DiffEntry {
            scope: edge.1.clone(),
            detail: format!("privilegedEdge:{}->{}", edge.0, edge.1),
        });
    }
    for edge in before.privileged_edges.difference(&after.privileged_edges) {
        diff.removed.push(DiffEntry {
            scope: edge.1.clone(),
            detail: format!("privilegedEdge:{}->{}", edge.0, edge.1),
        });
    }

    // 6. Content integrity hashes of covered packages (privileged + transitive deps of granted pkgs)
    for (pkg, after_hash) in &after.covered_package_hashes {
        match before.covered_package_hashes.get(pkg) {
            Some(before_hash) if before_hash != after_hash => {
                diff.content_changed.push(DiffEntry {
                    scope: pkg.clone(),
                    detail: format!("integrity:{before_hash}->{after_hash}"),
                });
            }
            None => {
                diff.content_changed.push(DiffEntry {
                    scope: pkg.clone(),
                    detail: format!("integrity:new:{after_hash}"),
                });
            }
            Some(_) => {}
        }
    }

    diff
}

fn diff_secret_presence(
    before: &BTreeMap<String, Presence>,
    after: &BTreeMap<String, Presence>,
    diff: &mut PolicyDiff,
) {
    let all_names: BTreeSet<&String> = before.keys().chain(after.keys()).collect();
    for name in all_names {
        match (before.get(name), after.get(name)) {
            (None, None) => {}
            (Some(b), Some(a)) if b == a => {}
            (Some(b), None) => {
                diff.widened.push(DiffEntry {
                    scope: APP_PRINCIPAL.into(),
                    detail: format!("secret.presence:{name}:{}->none", b.line_words()),
                });
            }
            (None, Some(a)) => {
                diff.narrowed.push(DiffEntry {
                    scope: APP_PRINCIPAL.into(),
                    detail: format!("secret.presence:{name}:none->{}", a.line_words()),
                });
            }
            (Some(b), Some(a)) => {
                let entry = DiffEntry {
                    scope: APP_PRINCIPAL.into(),
                    detail: format!(
                        "secret.presence:{name}:{}->{}",
                        b.line_words(),
                        a.line_words()
                    ),
                };
                if presence_strictly_narrowed(b, a) {
                    diff.narrowed.push(entry);
                } else {
                    diff.widened.push(entry);
                }
            }
        }
    }
}

fn presence_strictly_narrowed(before: &Presence, after: &Presence) -> bool {
    let policy_at_least_as_strict = match (before.policy, after.policy) {
        (b, a) if b == a => true,
        (crate::Policy::UserPresence, _) => true,
        (crate::Policy::BiometryAny, crate::Policy::BiometryCurrentSet) => true,
        _ => false,
    };
    let optional_at_least_as_strict = before.optional || !after.optional;
    let words_unchanged = before.words == after.words;
    policy_at_least_as_strict && optional_at_least_as_strict && words_unchanged
}

fn diff_grant_sets(scope: &str, before: &GrantSet, after: &GrantSet, diff: &mut PolicyDiff) {
    let before_families: BTreeSet<&str> = before.iter().map(Grant::family_name).collect();
    for g in after.iter() {
        if set_subsumes_grant(before, g) {
            continue;
        }
        let entry = DiffEntry {
            scope: scope.to_string(),
            detail: canonical_grant_label(g),
        };
        if before_families.contains(g.family_name()) {
            diff.widened.push(entry);
        } else {
            diff.added.push(entry);
        }
    }
    for g in before.iter() {
        if set_subsumes_grant(after, g) {
            continue;
        }
        let after_has_family = after.iter().any(|ag| ag.family_name() == g.family_name());
        let entry = DiffEntry {
            scope: scope.to_string(),
            detail: canonical_grant_label(g),
        };
        if after_has_family {
            diff.narrowed.push(entry);
        } else {
            diff.removed.push(entry);
        }
    }
}

fn diff_limit_maps(
    scope: &str,
    before: &BTreeMap<String, CarrierBudgetSpec>,
    after: &BTreeMap<String, CarrierBudgetSpec>,
    diff: &mut PolicyDiff,
) {
    let all_keys: BTreeSet<&String> = before.keys().chain(after.keys()).collect();
    for fam in all_keys {
        let b = before.get(fam).cloned().unwrap_or_default();
        let a = after.get(fam).cloned().unwrap_or_default();
        diff_opt_limit(scope, fam, "maxCalls", b.max_calls, a.max_calls, diff);
        diff_opt_limit(
            scope,
            fam,
            "maxRequestBytes",
            b.max_request_bytes,
            a.max_request_bytes,
            diff,
        );
        diff_opt_limit(
            scope,
            fam,
            "maxResponseBytes",
            b.max_response_bytes,
            a.max_response_bytes,
            diff,
        );
        diff_opt_limit(
            scope,
            fam,
            "maxBytesOut",
            b.max_bytes_out,
            a.max_bytes_out,
            diff,
        );
        diff_opt_limit(
            scope,
            fam,
            "maxConcurrent",
            b.max_concurrent.map(u64::from),
            a.max_concurrent.map(u64::from),
            diff,
        );
    }
}

fn diff_opt_limit(
    scope: &str,
    fam: &str,
    field: &str,
    before: Option<u64>,
    after: Option<u64>,
    diff: &mut PolicyDiff,
) {
    if before == after {
        return;
    }
    let detail = format!("limit:{fam}.{field}:{before:?}->{after:?}");
    let entry = DiffEntry {
        scope: scope.to_string(),
        detail,
    };
    match (before, after) {
        (Some(b), Some(a)) if a > b => diff.widened.push(entry),
        (Some(_), None) => diff.widened.push(entry),
        (Some(b), Some(a)) if a < b => diff.narrowed.push(entry),
        (None, Some(_)) => diff.narrowed.push(entry),
        _ => {}
    }
}

fn effective_allow_importers(
    packages: &BTreeMap<String, PackageGrantConfig>,
    pkg_id: &str,
) -> BTreeSet<String> {
    if let Some(cfg) = packages.get(pkg_id) {
        cfg.allow_importers.clone()
    } else {
        [APP_PRINCIPAL.to_string()].into_iter().collect()
    }
}

fn compute_compile_policy_digest(
    policy: &AppGrantPolicy,
    graph: &ModuleGraphInput,
    allowed_imports: &BTreeMap<String, BTreeSet<String>>,
    privileged_packages: &BTreeSet<String>,
) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update_str("exact-grants:compile-policy:v1");
    h.update_u64(u64::from(policy.version));

    // App capability specifiers (not individual origins/methods/budgets)
    let app_specs = policy.app.capability_specifiers();
    h.update_u64(app_specs.len() as u64);
    for spec in &app_specs {
        h.update_str(spec);
    }

    // Per-package compile-relevant configuration: allowImporters, injectGlobals, capability families
    h.update_u64(policy.packages.len() as u64);
    for (pkg_id, cfg) in &policy.packages {
        h.update_str(pkg_id);
        h.update_u64(cfg.inject_globals.len() as u64);
        for g in &cfg.inject_globals {
            h.update_str(g);
        }
        h.update_u64(cfg.allow_importers.len() as u64);
        for imp in &cfg.allow_importers {
            h.update_str(imp);
        }
        let specs = cfg.grants.capability_specifiers();
        h.update_u64(specs.len() as u64);
        for spec in &specs {
            h.update_str(spec);
        }
    }

    // Privileged package set and full module import graph edges / allowed_imports
    h.update_u64(privileged_packages.len() as u64);
    for pkg in privileged_packages {
        h.update_str(pkg);
    }
    h.update_u64(graph.edges.len() as u64);
    for (imp, targets) in &graph.edges {
        h.update_str(imp);
        h.update_u64(targets.len() as u64);
        for t in targets {
            h.update_str(t);
        }
    }
    h.update_u64(allowed_imports.len() as u64);
    for (imp, targets) in allowed_imports {
        h.update_str(imp);
        h.update_u64(targets.len() as u64);
        for t in targets {
            h.update_str(t);
        }
    }
    h.finalize()
}

fn compute_resolved_policy_digest(
    policy: &AppGrantPolicy,
    compile_digest: &[u8; 32],
    covered_package_hashes: &BTreeMap<String, String>,
    privileged_edges: &BTreeSet<(String, String)>,
) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update_str("exact-grants:resolved-policy:v1");
    h.update(compile_digest);

    hash_grant_set(&mut h, &policy.app);
    h.update_u64(policy.app_secret_presence.len() as u64);
    for (name, pres) in &policy.app_secret_presence {
        h.update_str(name);
        h.update_str(&pres.line_words());
    }
    h.update_u64(policy.runner_entitlements.len() as u64);
    for ent in &policy.runner_entitlements {
        h.update_str(&ent.cap);
        h.update_str(&ent.target);
    }
    hash_limits_map(&mut h, &policy.limits);

    h.update_u64(policy.packages.len() as u64);
    for (pkg_id, cfg) in &policy.packages {
        h.update_str(pkg_id);
        hash_grant_set(&mut h, &cfg.grants);
        hash_limits_map(&mut h, &cfg.limits);
    }

    h.update_u64(covered_package_hashes.len() as u64);
    for (pkg, hash) in covered_package_hashes {
        h.update_str(pkg);
        h.update_str(hash);
    }
    h.update_u64(privileged_edges.len() as u64);
    for (imp, target) in privileged_edges {
        h.update_str(imp);
        h.update_str(target);
    }
    h.finalize()
}

fn hash_grant_set(h: &mut Sha256, set: &GrantSet) {
    let labels: Vec<String> = set.iter().map(canonical_grant_label).collect();
    h.update_u64(labels.len() as u64);
    for label in &labels {
        h.update_str(label);
    }
}

fn hash_limits_map(h: &mut Sha256, limits: &BTreeMap<String, CarrierBudgetSpec>) {
    h.update_u64(limits.len() as u64);
    for (fam, spec) in limits {
        h.update_str(fam);
        spec.hash_into(h);
    }
}

/// Deterministic canonical string representation of a [`Grant`] for digests and diffs.
pub fn canonical_grant_label(grant: &Grant) -> String {
    match grant {
        Grant::Fetch(o) => format!("net.fetch origin={}://{}:{}", o.scheme, o.host, o.port),
        Grant::FetchSubdomains(o) => {
            format!(
                "net.fetch subdomains={}://*.{}:{}",
                o.scheme, o.host, o.port
            )
        }
        Grant::FetchScheme(s) => format!("net.fetch scheme={s}:"),
        Grant::FetchLocalNetwork { loopback } => {
            format!("net.fetch local-network loopback={loopback}")
        }
        Grant::FetchMethods { target, methods } => {
            let t = match target {
                FetchTarget::Origin(o) => format!("origin={}://{}:{}", o.scheme, o.host, o.port),
                FetchTarget::Subdomains(o) => {
                    format!("subdomains={}://*.{}:{}", o.scheme, o.host, o.port)
                }
                FetchTarget::Scheme(s) => format!("scheme={s}:"),
                FetchTarget::LocalNetwork { loopback } => {
                    format!("local-network loopback={loopback}")
                }
            };
            let ms: Vec<&str> = methods.iter().map(|m| m.as_str()).collect();
            format!("net.fetch {t} methods=[{}]", ms.join(","))
        }
        Grant::WebSocket(o) => {
            format!("net.websocket origin={}://{}:{}", o.scheme, o.host, o.port)
        }
        Grant::WebSocketSubdomains(o) => format!(
            "net.websocket subdomains={}://*.{}:{}",
            o.scheme, o.host, o.port
        ),
        Grant::WebSocketScheme(s) => format!("net.websocket scheme={s}:"),
        Grant::WebSocketLocalNetwork { loopback } => {
            format!("net.websocket local-network loopback={loopback}")
        }
        Grant::FsRead(p) => format!("fs.read {p}"),
        Grant::FsWrite(p) => format!("fs.write {p}"),
        Grant::SqliteOpen(p) => format!("sqlite.open {p}"),
        Grant::EnvRead(n) => format!("env.read {n}"),
        Grant::SecretKeep(n) => format!("secret.keep {n}"),
        Grant::StorageKv(s) => format!("storage.kv {s}"),
        Grant::NativeModule { module, ops } => match ops {
            None => format!("native.module {module} ops=*"),
            Some(set) => {
                let list: Vec<&str> = set.iter().map(String::as_str).collect();
                format!("native.module {module} ops=[{}]", list.join(","))
            }
        },
    }
}
