//! Session-owned compiler overlays and per-compile mutable state (`P12`: zero `thread_local!`).
//!
//! [`CompileOverlays`] carries immutable unsaved `.contract` / `.forma` buffer overlays
//! and verification-edit mode. [`CompileCtx`] composes [`CompileOverlays`] with
//! per-compile [`contract_lower::LowerCtx`] and design-server retention state.

use crate::{CompileError, GraphBase, Plan, SourceGraph, SourceMap};
use std::path::{Path, PathBuf};

/// Immutable unsaved source overlays scoped to a compilation (`P12`).
#[derive(Clone, Debug, Default)]
pub struct CompileOverlays {
    pub(crate) contract_texts: Vec<(PathBuf, String)>,
    pub(crate) design_text: Option<(PathBuf, String)>,
    pub(crate) verification_entry: Option<PathBuf>,
}

impl CompileOverlays {
    /// Create empty overlays reading directly from disk.
    pub fn new() -> Self {
        Self::default()
    }

    /// Replace the staged `.contract` file overlays (canonicalized for lookup).
    pub fn with_contract_texts(mut self, texts: Vec<(PathBuf, String)>) -> Self {
        self.set_contract_texts(texts);
        self
    }

    /// Mutably replace the staged `.contract` file overlays.
    pub fn set_contract_texts(&mut self, texts: Vec<(PathBuf, String)>) -> &mut Self {
        self.contract_texts = texts
            .into_iter()
            .map(|(p, t)| (p.canonicalize().unwrap_or(p), t))
            .collect();
        self
    }

    /// Stage a `.forma` design text overlay for `path`.
    pub fn with_design_text(mut self, path: &Path, text: String) -> Self {
        self.set_design_text(path, text);
        self
    }

    /// Mutably stage a `.forma` design text overlay for `path`.
    pub fn set_design_text(&mut self, path: &Path, text: String) -> &mut Self {
        let key = design_key(path);
        self.design_text = Some((key, text));
        self
    }

    /// Mark `app` as compiling for a verification edit (declaration-only capture).
    pub fn with_verification_entry(mut self, app: &Path) -> Self {
        self.verification_entry = Some(app.to_owned());
        self
    }

    /// Return staged `.contract` text matching canonical `key`, if any.
    pub(crate) fn held_contract_text(&self, key: &Path) -> Option<String> {
        self.contract_texts
            .iter()
            .find(|(p, _)| p == key)
            .map(|(_, s)| s.clone())
    }

    /// Return staged `.contract` text for `path`, if any.
    pub(crate) fn contract_text(&self, path: &Path) -> Option<String> {
        let key = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        self.held_contract_text(&key)
    }

    /// Return staged `.forma` design text for `path`, if any.
    pub(crate) fn design_text(&self, path: &Path) -> Option<String> {
        let key = design_key(path);
        let (held, text) = self.design_text.as_ref()?;
        (*held == key).then(|| text.clone())
    }

    /// Return whether a staged `.forma` overlay exists for `path`.
    pub(crate) fn has_design_text(&self, path: &Path) -> bool {
        let key = design_key(path);
        self.design_text
            .as_ref()
            .is_some_and(|(held, _)| *held == key)
    }

    /// Advance the staged `.forma` text during a replay edit.
    pub(crate) fn advance_design_text(&mut self, path: &Path, text: String) {
        let key = design_key(path);
        let (_, previous) = self
            .design_text
            .as_mut()
            .filter(|(p, _)| *p == key)
            .expect("replay holds the current design text");
        *previous = text;
    }

    /// Whether `app` is currently executing a verification edit.
    pub(crate) fn is_verification_edit(&self, app: &Path) -> bool {
        self.verification_entry.as_deref() == Some(app)
    }

    /// Convert these overlays into a fresh [`CompileCtx`].
    pub fn into_ctx(self) -> CompileCtx {
        CompileCtx {
            overlays: self,
            ..CompileCtx::default()
        }
    }

    /// Clone these overlays into a fresh [`CompileCtx`].
    pub fn to_ctx(&self) -> CompileCtx {
        self.clone().into_ctx()
    }
}

pub(crate) fn design_key(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| {
        path.parent()
            .zip(path.file_name())
            .and_then(|(dir, name)| dir.canonicalize().ok().map(|dir| dir.join(name)))
            .unwrap_or_else(|| path.to_owned())
    })
}

/// Session-owned compilation context holding overlays, retention cache, and lowering state (`P12`).
#[derive(Default)]
pub struct CompileCtx {
    /// Immutable source/design buffer overlays for this compilation.
    pub overlays: CompileOverlays,
    /// Per-compile design-server retention state.
    pub(crate) retained: crate::retained::Program,
    /// Per-compile `contract_lower` context.
    pub(crate) lower: contract_lower::LowerCtx,
}

impl CompileCtx {
    /// Create a fresh empty compile context.
    pub fn new() -> Self {
        Self::default()
    }

    /// Stage `.contract` overlays on this context.
    pub fn with_contract_texts(mut self, texts: Vec<(PathBuf, String)>) -> Self {
        self.overlays.set_contract_texts(texts);
        self
    }

    /// Stage a `.forma` design overlay on this context.
    pub fn with_design_text(mut self, path: &Path, text: String) -> Self {
        self.overlays.set_design_text(path, text);
        self
    }

    /// Compile a file by path under these overlays.
    pub fn compile_path(&mut self, path: &Path) -> Result<Plan, CompileError> {
        crate::compile_path_with_ctx(self, path)
    }

    /// Compile a file with its development source map under these overlays.
    pub fn compile_path_mapped(&mut self, path: &Path) -> Result<(Plan, SourceMap), CompileError> {
        crate::compile_path_mapped_with_ctx(self, path)
    }

    /// Compile a file with omissions optionally recorded under these overlays.
    pub fn compile_path_mapped_with_omissions(
        &mut self,
        path: &Path,
        omissions: bool,
    ) -> Result<(Plan, SourceMap), Vec<CompileError>> {
        crate::map::compile_path_mapped_with_omissions_in(self, path, omissions)
    }

    /// Compile a collection-capable publication against an explicit platform under these overlays.
    pub fn compile_path_ported_for_target(
        &mut self,
        path: &Path,
        target: &str,
    ) -> Result<crate::PortCompiled, Vec<CompileError>> {
        crate::collection::ported_in(
            self,
            path,
            contract_lower::CaptureSites::from(true),
            Some(target),
        )
    }

    /// Compile a file reporting all diagnostics under these overlays.
    pub fn compile_path_all(
        &mut self,
        path: &Path,
        mapped: bool,
    ) -> Result<(Plan, Option<SourceMap>), Vec<CompileError>> {
        crate::compile_path_all_with_ctx(self, path, mapped)
    }

    /// Compile a file with inline component expansion under these overlays.
    pub fn compile_path_all_inline(
        &mut self,
        path: &Path,
        mapped: bool,
    ) -> Result<(Plan, Option<SourceMap>), Vec<CompileError>> {
        crate::compile_path_all_inline_with_ctx(self, path, mapped)
    }

    /// Build the full source graph under these overlays.
    pub fn source_graph(&self, path: &Path) -> SourceGraph {
        crate::source_graph_with_overlays(&self.overlays, path)
    }

    /// Build the Contract half of the source graph under these overlays.
    pub fn source_graph_base(&self, path: &Path) -> Result<GraphBase, SourceGraph> {
        crate::source_graph_base_with_overlays(&self.overlays, path)
    }

    /// Return the JSON symbol index for `path` under these overlays.
    pub fn symbols_json(
        &self,
        path: &Path,
        query: Option<&str>,
    ) -> Result<String, crate::PartialSymbols> {
        crate::symbols::symbols_json_with_overlays(&self.overlays, path, query)
    }

    /// Return the editor JSON symbol index for `path` under these overlays.
    pub fn editor_symbols_json(
        &self,
        path: &Path,
        query: Option<&str>,
    ) -> Result<String, crate::PartialSymbols> {
        crate::symbols::editor_symbols_json_with_overlays(&self.overlays, path, query)
    }

    /// Compile for `contract build` with package preflight under these overlays.
    pub fn compile_path_for_build(
        &mut self,
        path: &Path,
        profile: contract_lower::Profile,
        target: Option<&str>,
    ) -> Result<crate::Advised, Vec<crate::PreflightDiagnostic>> {
        crate::build_advice::compile_path_for_build_in(self, path, profile, target)
    }

    /// Return the app's design path under these overlays.
    pub fn design_path(&self, root: &Path) -> Option<PathBuf> {
        crate::sources::design_path_in(&self.overlays, root)
    }

    /// Read component params of `app` under these overlays.
    pub fn params_of(&self, app: &Path) -> crate::forma_params::AppParams {
        crate::forma_params::params_of_with_overlays(&self.overlays, app)
    }

    /// Compile an admitted web publication with warnings and inline expansion under these overlays.
    pub fn compile_web_source_captured(
        &mut self,
        path: &Path,
        app: Option<&Path>,
        mapped: bool,
        captured: Option<crate::CapturedManifest<'_>>,
    ) -> crate::Warned {
        let mut warnings = Vec::new();
        let result = crate::lowered::compile_publication_in(
            self,
            path,
            app,
            mapped.into(),
            false,
            Some("web"),
            Some(&mut warnings),
            captured,
        )
        .map(crate::lowered::ordinary);
        warnings.sort_by_key(crate::warning_rank);
        (result, warnings)
    }

    /// Compile a file with warnings under these overlays.
    pub fn compile_path_all_warned_with(
        &mut self,
        path: &Path,
        mapped: bool,
        surfaces: bool,
    ) -> crate::Warned {
        let mut warned = Vec::new();
        let result = crate::read_source_in(&self.overlays, path)
            .map_err(|e| vec![e])
            .and_then(|src| {
                crate::lowered::compile_path_warned_in(
                    self,
                    path,
                    &src,
                    mapped.into(),
                    surfaces,
                    contract_lower::Profile::Web,
                    Some(&mut warned),
                )
            });
        warned.sort_by_key(crate::warning_rank);
        (result, warned)
    }

    /// Compile with declaration-only sites for verification under these overlays.
    pub fn compile_path_for_verification(
        &mut self,
        path: &Path,
    ) -> Result<(Plan, SourceMap), CompileError> {
        let source = crate::read_source_in(&self.overlays, path)?;
        crate::lowered::compile_path_warned_in(
            self,
            path,
            &source,
            contract_lower::CaptureSites::Verification,
            true,
            contract_lower::Profile::Web,
            None,
        )
        .map(|(plan, map)| {
            let map = map.expect("verification requests a map");
            debug_assert_eq!(
                map.caller_record_count(),
                0,
                "verification omits caller records"
            );
            (plan, map)
        })
        .map_err(|mut all| all.swap_remove(0))
    }

    /// Build the app at `path` as far as retention under these overlays.
    pub fn retention_build(
        &mut self,
        path: &Path,
        offered: Option<crate::retained::Kept>,
    ) -> crate::retained::Retained {
        crate::retained::retention_build_with_ctx(self, path, offered)
    }

    /// Check the app at `path` reusing `kept` under these overlays.
    pub fn check_path_reusing(
        &mut self,
        path: &Path,
        kept: &mut Option<crate::retained::Kept>,
        stop: crate::retained::Stop,
    ) -> crate::retained::Check {
        crate::retained::check_path_reusing_with_ctx(self, path, kept, stop)
    }

    /// Take the retention roots recorded by this context's last compile.
    pub fn take_retention(&mut self) -> Option<exact_forma::Retention> {
        self.lower.take_retention()
    }

    /// Take the synthetic token candidates recorded by this context's last compile.
    pub fn take_synthetic_candidates(&mut self) -> Vec<(String, bool)> {
        self.lower.take_synthetic_candidates()
    }
}

pub(crate) fn compile_path_with_ctx(
    ctx: &mut CompileCtx,
    path: &Path,
) -> Result<Plan, CompileError> {
    let src = crate::read_source_in(&ctx.overlays, path)?;
    crate::compile_path_checked_with_ctx(ctx, path, &src, false, true, contract_lower::Profile::Web)
        .map(|(plan, _)| plan)
        .map_err(|mut all| all.swap_remove(0))
}

pub(crate) fn compile_path_mapped_with_ctx(
    ctx: &mut CompileCtx,
    path: &Path,
) -> Result<(Plan, SourceMap), CompileError> {
    if ctx.overlays.is_verification_edit(path) {
        ctx.compile_path_for_verification(path)
    } else {
        let src = crate::read_source_in(&ctx.overlays, path)?;
        crate::compile_path_checked_with_ctx(
            ctx,
            path,
            &src,
            true,
            true,
            contract_lower::Profile::Web,
        )
        .map(|(plan, map)| (plan, map.expect("map requested")))
        .map_err(|mut all| all.swap_remove(0))
    }
}

pub(crate) fn compile_path_all_with_ctx(
    ctx: &mut CompileCtx,
    path: &Path,
    mapped: bool,
) -> Result<(Plan, Option<SourceMap>), Vec<CompileError>> {
    let src = crate::read_source_in(&ctx.overlays, path).map_err(|e| vec![e])?;
    crate::compile_path_checked_with_ctx(
        ctx,
        path,
        &src,
        mapped,
        true,
        contract_lower::Profile::Web,
    )
}

pub(crate) fn compile_path_all_inline_with_ctx(
    ctx: &mut CompileCtx,
    path: &Path,
    mapped: bool,
) -> Result<(Plan, Option<SourceMap>), Vec<CompileError>> {
    let src = crate::read_source_in(&ctx.overlays, path).map_err(|e| vec![e])?;
    crate::lowered::compile_path_warned_inline_in(
        ctx,
        path,
        &src,
        mapped.into(),
        true,
        contract_lower::Profile::Web,
        None,
    )
}

pub(crate) fn source_graph_with_overlays(overlays: &CompileOverlays, path: &Path) -> SourceGraph {
    source_graph_base_with_overlays(overlays, path)
        .map_or_else(|refused| refused, |base| base.tail_with_overlays(overlays))
}

pub(crate) fn source_graph_base_with_overlays(
    overlays: &CompileOverlays,
    path: &Path,
) -> Result<GraphBase, SourceGraph> {
    let refused = |message: String| SourceGraph {
        sources: Vec::new(),
        packages: Vec::new(),
        consulted: Vec::new(),
        owners: Vec::new(),
        errors: vec![CompileError {
            pass: "use",
            id: "contract-use-unreadable".into(),
            message,
            span: contract_syntax::Span::default(),
            file: Some(path.into()),
            related: Box::new([]),
        }],
    };
    let src = match overlays
        .contract_text(path)
        .map_or_else(|| std::fs::read_to_string(path), Ok)
    {
        Ok(src) => src,
        Err(e) => return Err(refused(format!("{}: {e}", path.display()))),
    };
    let source_root = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    match source_root.canonicalize() {
        Ok(app_root) => {
            let is_slate = match crate::slate_bridge::is_slate_file_checked(path, &src) {
                Ok(v) => v,
                Err(e) => {
                    return Err(SourceGraph {
                        sources: vec![crate::Source {
                            path: path.to_path_buf(),
                            origin: crate::resolve::Origin::App,
                        }],
                        packages: Vec::new(),
                        consulted: Vec::new(),
                        errors: vec![e],
                        owners: Vec::new(),
                    });
                }
            };
            if is_slate {
                return Ok(GraphBase::for_slate(path, &src, &app_root));
            }
            Ok(crate::sources::graph_base_in(
                overlays, path, &src, &app_root,
            ))
        }
        Err(e) => Err(refused(format!("{}: {e}", source_root.display()))),
    }
}
