//! Explicit session-owned Contract compiler context (`LLP 1243.003` D1–D3, `P12`).
//!
//! Owns overlays (`contract_overlays`, `design_overlay`), optional [`WorkspacePolicy`],
//! Forma design-server retention state ([`crate::Kept`]), and the Layer 1 content-addressed
//! [`SessionCache`] (parsed files, `FileRefSummary`, parsed designs, and static data).
//!
//! Multiple [`CompileSession`] instances may run concurrently on separate threads with
//! conflicting overlays and policies without cross-talk.

use crate::cache::{CacheStats, SessionCache};
use crate::edits::CheckReport;
use crate::{CompileError, Kept, SourceMap, WorkspacePolicy};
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
        let path = canonical_or_lexical(&path.into());
        self.contract_overlays.insert(path, text.into());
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
        self.design_overlay = overlay.map(|(p, t)| (canonical_or_lexical(&p), t));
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

    /// Execute `f` with this session's overlays, workspace policy, and Layer 1 cache active.
    pub(crate) fn run_with_context<R>(&mut self, f: impl FnOnce() -> R) -> R {
        let contract_list: Vec<(PathBuf, String)> = self
            .contract_overlays
            .iter()
            .map(|(p, t)| (p.clone(), t.to_string()))
            .collect();
        let design = self
            .design_overlay
            .as_ref()
            .map(|(p, t)| (p.clone(), t.to_string()));
        let policy = self.workspace_policy.clone();
        // Temporarily move the session's Layer 1 cache into the scoped runner for the duration
        // of this single compile, restoring it unconditionally on return/panic.
        let cache = std::mem::take(&mut self.cache);
        let (result, cache) = crate::sources::with_session_cache(cache, || {
            let run_policy = || {
                let run_design = || {
                    if contract_list.is_empty() {
                        f()
                    } else {
                        crate::sources::with_contract_texts(contract_list, f)
                    }
                };
                match design {
                    Some((path, text)) => crate::sources::with_design_text(&path, text, run_design),
                    None => run_design(),
                }
            };
            match policy {
                Some(ref p) => crate::workspace_policy::with_workspace_policy(p, run_policy),
                None => run_policy(),
            }
        });
        self.cache = cache;
        result
    }

    /// Compile the Contract program at `path` inside this session, reusing Layer 1 caches.
    pub fn compile_path(&mut self, path: &Path) -> Result<Plan, CompileError> {
        self.run_with_context(|| crate::compile_path(path))
    }

    /// Compile the Contract program at `path` with source provenance inside this session.
    pub fn compile_path_mapped(&mut self, path: &Path) -> Result<(Plan, SourceMap), CompileError> {
        self.run_with_context(|| crate::compile_path_mapped(path))
    }

    /// Compile for web publication inside this session, reusing Layer 1 parse/design/data caches
    /// (`LLP 1243.003` D2/D3).
    pub fn compile_path_mapped_with_omissions(
        &mut self,
        path: &Path,
        development_provenance: bool,
    ) -> Result<(Plan, SourceMap), Vec<CompileError>> {
        self.run_with_context(|| {
            crate::compile_path_mapped_with_omissions(path, development_provenance)
        })
    }

    /// Check `src` at `path` under this session's workspace policy, overlays, and Layer 1 cache
    /// (`LLP 1238.001`, `LLP 1243.003` D3).
    pub fn check_path_source(&mut self, path: &Path, src: &str) -> CheckReport {
        self.run_with_context(|| crate::check_path_source(path, src))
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

fn canonical_or_lexical(path: &Path) -> PathBuf {
    path.canonicalize()
        .unwrap_or_else(|_| crate::resolve::lexical(path))
}
