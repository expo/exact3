//! Explicit session-owned Contract compiler context (`LLP 1243.003` D1–D3, `P12`).
//!
//! Owns overlays (`contract_overlays`, `design_overlay`), optional [`WorkspacePolicy`],
//! Forma design-server retention state ([`crate::Kept`]), and the Layer 1 content-addressed
//! [`SessionCache`] (parsed files, `FileRefSummary`, parsed designs, and static data).
//!
//! Multiple [`CompileSession`] instances may run concurrently on separate threads with
//! conflicting overlays and policies without cross-talk or process-wide/thread-local state.

use crate::build_advice::Advised;
use crate::cache::{CacheStats, SessionCache};
use crate::cx::{canonical_or_raw, design_key, CompileCx};
use crate::edits::CheckReport;
use crate::forma_params::AppParams;
use crate::retained::{Check, Retained, Stop};
use crate::symbols::PartialSymbols;
use crate::workspace_policy::ActivePolicy;
use crate::{
    CompileError, GraphBase, Kept, PortCompiled, PreflightDiagnostic, SourceGraph, SourceMap,
    WorkspacePolicy,
};
use exact_plan::Plan;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Explicit session-owned compiler state (`LLP 1243.003` D1–D3, `P12`).
#[derive(Default)]
pub struct CompileSession {
    contract_overlays: BTreeMap<PathBuf, Arc<str>>,
    design_overlay: Option<(PathBuf, Arc<str>)>,
    workspace_policy: Option<WorkspacePolicy>,
    retained: Option<Kept>,
    pub(crate) cache: SessionCache,
}

impl CompileSession {
    /// Creates an empty compiler session with no overlays, no workspace policy, and an empty cache.
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a compiler session governed by an explicit [`WorkspacePolicy`] (`LLP 1238.001`).
    pub fn with_workspace_policy(policy: WorkspacePolicy) -> Self {
        Self {
            workspace_policy: Some(policy),
            ..Self::default()
        }
    }

    /// Sets or replaces the active [`WorkspacePolicy`] for this session.
    pub fn set_workspace_policy(&mut self, policy: Option<WorkspacePolicy>) {
        self.workspace_policy = policy;
    }

    /// Returns the session's active [`WorkspacePolicy`], if any.
    pub fn workspace_policy(&self) -> Option<&WorkspacePolicy> {
        self.workspace_policy.as_ref()
    }

    /// Installs or updates an in-memory `.contract` overlay for `path`.
    pub fn set_contract_overlay(&mut self, path: impl Into<PathBuf>, text: impl Into<Arc<str>>) {
        let raw = path.into();
        let canon = canonical_or_raw(&raw);
        let text: Arc<str> = text.into();
        if canon != raw {
            self.contract_overlays.insert(raw, text.clone());
        }
        self.contract_overlays.insert(canon, text);
    }

    /// Replaces all `.contract` overlays for this session.
    pub fn set_contract_overlays<I, P, S>(&mut self, overlays: I)
    where
        I: IntoIterator<Item = (P, S)>,
        P: Into<PathBuf>,
        S: Into<Arc<str>>,
    {
        self.contract_overlays.clear();
        for (path, text) in overlays {
            self.set_contract_overlay(path, text);
        }
    }

    /// Clears all `.contract` overlays.
    pub fn clear_contract_overlays(&mut self) {
        self.contract_overlays.clear();
    }

    /// Sets or clears the in-memory `.forma` design overlay for `path`.
    pub fn set_design_overlay(&mut self, overlay: Option<(PathBuf, Arc<str>)>) {
        self.design_overlay = overlay.map(|(p, t)| (design_key(&p), t));
    }

    /// Returns the current `.forma` design overlay text for `path`, if set.
    pub fn design_overlay(&self, path: &Path) -> Option<&str> {
        let key = design_key(path);
        let (held, text) = self.design_overlay.as_ref()?;
        (*held == key).then_some(text.as_ref())
    }

    /// Returns the current `.contract` overlay text for `path`, if set.
    pub fn contract_overlay(&self, path: &Path) -> Option<&str> {
        let key = canonical_or_raw(path);
        self.contract_overlays
            .get(&key)
            .or_else(|| self.contract_overlays.get(path))
            .map(Arc::as_ref)
    }

    /// Parse a `.forma` design through this session's content-addressed `ParsedDesignCache`.
    pub fn parse_design(
        &mut self,
        text: &str,
    ) -> Result<Arc<exact_forma::Design>, Vec<exact_forma::Diagnostic>> {
        self.cache.parse_design(text)
    }

    /// Layer 1 cache statistics for this session.
    pub fn cache_stats(&self) -> CacheStats {
        self.cache.stats()
    }

    /// Reset Layer 1 cache counters (keeps cached entries intact).
    pub fn reset_cache_stats(&mut self) {
        self.cache.reset_stats();
    }

    /// Clear all cached Layer 1 entries.
    pub fn clear_cache(&mut self) {
        self.cache.clear();
    }

    /// Retained design-server program cache (`Kept`).
    pub fn retained(&self) -> Option<&Kept> {
        self.retained.as_ref()
    }

    /// Mutable access to retained design-server program cache (`Kept`).
    pub fn retained_mut(&mut self) -> &mut Option<Kept> {
        &mut self.retained
    }

    /// Run `f` with a fresh [`CompileCx`] referencing this session's overlays, policy, and cache.
    pub(crate) fn with_cx<R>(&mut self, f: impl FnOnce(&mut CompileCx<'_>) -> R) -> R {
        let mut cx = CompileCx {
            contract_overlays: self.contract_overlays.clone(),
            design_overlay: self.design_overlay.clone(),
            policy: self
                .workspace_policy
                .as_ref()
                .map(ActivePolicy::from_policy),
            cache: Some(&mut self.cache),
            retention: None,
            verification_entry: None,
            diagnostic_sources: None,
        };
        let result = f(&mut cx);
        self.design_overlay = cx.design_overlay;
        result
    }

    /// Compile the Contract program at `path` inside this session, reusing Layer 1 caches.
    pub fn compile_path(&mut self, path: &Path) -> Result<Plan, CompileError> {
        self.with_cx(|cx| crate::compile_path_in(cx, path))
    }

    /// Compile the Contract program at `path` with all diagnostics inside this session.
    pub fn compile_path_all(
        &mut self,
        path: &Path,
        mapped: bool,
    ) -> Result<(Plan, Option<SourceMap>), Vec<CompileError>> {
        self.with_cx(|cx| crate::compile_path_all_in(cx, path, mapped))
    }

    /// Compile the Contract program at `path` with source provenance inside this session.
    pub fn compile_path_mapped(&mut self, path: &Path) -> Result<(Plan, SourceMap), CompileError> {
        self.with_cx(|cx| crate::compile_path_mapped_in(cx, path))
    }

    /// Compile for web publication inside this session, reusing Layer 1 parse/design/data caches
    /// (`LLP 1243.003` D2/D3).
    pub fn compile_path_mapped_with_omissions(
        &mut self,
        path: &Path,
        development_provenance: bool,
    ) -> Result<(Plan, SourceMap), Vec<CompileError>> {
        self.with_cx(|cx| {
            crate::map::compile_path_mapped_with_omissions_in(cx, path, development_provenance)
        })
    }

    /// Run host preflight against the package's collection capability. A target refusal
    /// may name an import the host-neutral check accepted without a diagnostic.
    pub fn check_target(
        &mut self,
        path: &Path,
        target: Option<&str>,
        files: &mut BTreeMap<String, String>,
    ) -> Result<PortCompiled, Vec<CompileError>> {
        self.with_cx(|cx| {
            cx.diagnostic_sources = Some(BTreeMap::new());
            let compiled = crate::collection::compile_in(
                cx,
                path,
                contract_lower::CaptureSites::Admission,
                target != Some("android"),
                target,
            );
            if let Err(errors) = &compiled {
                let sources = cx.diagnostic_sources.take().unwrap();
                for path in errors.iter().filter_map(|error| error.file.as_deref()) {
                    if let Some(text) = sources.get(path) {
                        files.insert(path.to_string_lossy().into_owned(), text.to_string());
                    }
                }
            }
            compiled
        })
    }

    /// Compile for web publication inside this session while also collecting lowering warnings.
    pub fn compile_path_mapped_with_omissions_and_warnings(
        &mut self,
        path: &Path,
        development_provenance: bool,
        warnings: &mut Vec<CompileError>,
    ) -> Result<(Plan, SourceMap), Vec<CompileError>> {
        self.with_cx(|cx| {
            crate::map::compile_path_mapped_with_omissions_warned_in(
                cx,
                path,
                development_provenance,
                Some(warnings),
            )
        })
    }

    /// Compile a ported target with the authored locations used by native preflight.
    pub fn compile_path_ported_for_target(
        &mut self,
        path: &Path,
        target: &str,
    ) -> Result<PortCompiled, Vec<CompileError>> {
        self.with_cx(|cx| {
            crate::collection::ported_in(
                cx,
                path,
                contract_lower::CaptureSites::Admission,
                Some(target),
            )
        })
    }

    /// Compile a host-neutral publication with source sites for preview admission.
    pub fn compile_path_ported(&mut self, path: &Path) -> Result<PortCompiled, Vec<CompileError>> {
        self.with_cx(|cx| {
            crate::collection::ported_in(cx, path, contract_lower::CaptureSites::Admission, None)
        })
    }

    /// Compile for `contract build` with offline preflight inside this session.
    pub fn compile_path_for_build(
        &mut self,
        path: &Path,
        profile: contract_lower::Profile,
        target: Option<&str>,
    ) -> Result<Advised, Vec<PreflightDiagnostic>> {
        self.with_cx(|cx| crate::build_advice::compile_in(cx, path, true, profile, Some(target)))
    }

    /// Build the source graph for `path` inside this session.
    pub fn source_graph(&mut self, path: &Path) -> SourceGraph {
        self.source_graph_base(path)
            .map_or_else(|refused| refused, |base| base.tail())
    }

    /// Build the Contract half of the source graph inside this session.
    pub fn source_graph_base(&mut self, path: &Path) -> Result<GraphBase, SourceGraph> {
        self.with_cx(|cx| crate::source_graph_base_in(cx, path))
    }

    /// Compute the app's Forma component params inside this session.
    pub fn params_of(&mut self, app_contract: &Path) -> AppParams {
        self.with_cx(|cx| crate::forma_params::params_of_in(cx, app_contract))
    }

    /// Check and publish a token edit inside this session (updating any staged design overlay).
    pub fn edit_design_token(
        &mut self,
        app: &Path,
        name: &str,
        value: &str,
        publish: impl FnOnce(Plan, SourceMap) -> Result<(), String>,
    ) -> Result<exact_forma::FileEdit, String> {
        self.with_cx(|cx| crate::forma_params::edit_design_token_in(cx, app, name, value, publish))
    }

    /// Run a design-server retention build inside this session.
    pub fn retention_build(&mut self, path: &Path, offered: Option<Kept>) -> Retained {
        self.with_cx(|cx| crate::retained::retention_build_in(cx, path, offered))
    }

    /// Run a design-server incremental write check inside this session.
    pub fn check_path_reusing(
        &mut self,
        path: &Path,
        kept: &mut Option<Kept>,
        stop: Stop,
    ) -> Check {
        self.with_cx(|cx| crate::retained::check_path_reusing_in(cx, path, kept, stop))
    }

    /// Query `symbols_json` inside this session.
    pub fn symbols_json(
        &mut self,
        path: &Path,
        name: Option<&str>,
    ) -> Result<String, PartialSymbols> {
        self.with_cx(|cx| crate::symbols::symbols_in(cx, path, name, false))
    }

    /// Query `editor_symbols_json` inside this session.
    pub fn editor_symbols_json(
        &mut self,
        path: &Path,
        name: Option<&str>,
    ) -> Result<String, PartialSymbols> {
        self.with_cx(|cx| crate::symbols::symbols_in(cx, path, name, true))
    }

    /// Render a source excerpt for `error`, reading any overlaid text held by this session.
    pub fn excerpt(&self, error: &CompileError) -> String {
        crate::excerpt::excerpt_with(error, |p| self.contract_overlay(p).map(str::to_owned))
    }

    /// Check `src` at `path` under this session's workspace policy, overlays, and Layer 1 cache
    /// (`LLP 1238.001`, `LLP 1243.003` D3).
    pub fn check_path_source(&mut self, path: &Path, src: &str) -> CheckReport {
        self.with_cx(|cx| crate::edits::check_path_source_in(cx, path, src))
    }

    /// Run `check_path_source` with a temporary per-call overlay map merged on top of the
    /// session's overlays, leaving the session's overlays unchanged afterward.
    pub fn check_path_source_with_overlays(
        &mut self,
        path: &Path,
        src: &str,
        extra_overlays: &[(PathBuf, String)],
    ) -> CheckReport {
        if extra_overlays.is_empty() {
            return self.check_path_source(path, src);
        }
        let saved = self.contract_overlays.clone();
        for (p, t) in extra_overlays {
            self.set_contract_overlay(p.clone(), t.as_str());
        }
        let report = self.check_path_source(path, src);
        self.contract_overlays = saved;
        report
    }
}
