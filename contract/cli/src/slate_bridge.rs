//! Unified Contract Slate v1 edition resolver, canonical-path transitive DAG loader,
//! and single backend dispatcher (`LLP 1228.003` D1.2, `LLP 1229.005` D1/D5).

use crate::{CompileError, CompileOverlays, SourceMap};
use contract_lower::{CaptureSites, LoweredPlan};
use contract_slate::cst::SlateModule;
use contract_slate::hir_api::{DesignInput, ModuleId};
use contract_slate::{CompilerSession, SlateDiag};
use contract_syntax::Span;
use exact_plan::Plan;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ManifestEdition {
    Absent,
    Legacy,
    Slate1,
}

#[derive(Clone, Debug)]
pub(crate) struct ManifestInfo {
    pub(crate) edition: ManifestEdition,
    pub(crate) has_full_stack_features: bool,
    pub(crate) manifest_dir: Option<PathBuf>,
}

/// A loaded, canonical-path-keyed transitive Contract Slate module DAG.
pub(crate) struct LoadedSlateDag {
    pub(crate) entry_path: PathBuf,
    pub(crate) entry_key: String,
    pub(crate) base_dir: PathBuf,
    /// Canonical-key -> source text (`BTreeMap` order defines `ModuleId(0..N)`).
    pub(crate) sources: BTreeMap<String, String>,
    /// Canonical-key -> `(original/canonical path, parsed module)`.
    pub(crate) modules: BTreeMap<String, (PathBuf, SlateModule)>,
}

/// Unified dispatch decision shared across `contract::compile_path`, `contract build`,
/// `compile_publication`, and `source_graph` (`LLP 1229.005` D1.1).
pub(crate) enum SlateDispatch {
    Legacy,
    FullStack,
    DirectPic(LoadedSlateDag),
}

/// Normalize a path canonically (falling back to lexical normalization when not on disk).
pub(crate) fn canonical_module_path(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| {
        let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        crate::resolve::lexical(&abs)
    })
}

fn canonical_key(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// Locate the nearest enclosing `app.json` (stopping at the FIRST one found without
/// climbing past an error) and structurally parse its edition and full-stack manifest keys.
/// Unreadable, malformed JSON, or unknown `"contractEdition"` is ALWAYS a hard error even
/// when `// slate` is present (`LLP 1229.005` D1.1, D5).
pub(crate) fn resolve_manifest_edition(path: &Path) -> Result<ManifestInfo, CompileError> {
    let Some(dir) = path.parent().filter(|p| !p.as_os_str().is_empty()) else {
        return Ok(ManifestInfo {
            edition: ManifestEdition::Absent,
            has_full_stack_features: false,
            manifest_dir: None,
        });
    };
    let mut cur = Some(dir);
    for _ in 0..5 {
        let Some(d) = cur else {
            break;
        };
        let app_json = d.join("app.json");
        match std::fs::read(&app_json) {
            Ok(bytes) => {
                let v = serde_json::from_slice::<serde_json::Value>(&bytes).map_err(|e| {
                    CompileError {
                        pass: "slate",
                        id: "slate-manifest-invalid".into(),
                        message: format!("{}: invalid app.json: {e}", app_json.display()),
                        span: Span::default(),
                        file: Some(app_json.as_path().into()),
                        related: Box::new([]),
                    }
                })?;
                let edition = match v.get("contractEdition") {
                    None => ManifestEdition::Legacy,
                    Some(serde_json::Value::String(s)) if s == "slate-1" => ManifestEdition::Slate1,
                    Some(serde_json::Value::String(s))
                        if matches!(s.as_str(), "legacy" | "v1" | "vnext") =>
                    {
                        ManifestEdition::Legacy
                    }
                    Some(other) => {
                        return Err(CompileError {
                            pass: "slate",
                            id: "slate-unknown-edition".into(),
                            message: format!(
                                "{}: unknown `contractEdition` value {other}; expected \"slate-1\" or \"legacy\"",
                                app_json.display()
                            ),
                            span: Span::default(),
                            file: Some(app_json.as_path().into()),
                            related: Box::new([]),
                        });
                    }
                };
                let non_empty_key = |k: &str| match v.get(k) {
                    None | Some(serde_json::Value::Null) | Some(serde_json::Value::Bool(false)) => {
                        false
                    }
                    Some(serde_json::Value::Array(a)) => !a.is_empty(),
                    Some(serde_json::Value::Object(o)) => !o.is_empty(),
                    Some(serde_json::Value::String(s)) => !s.is_empty(),
                    Some(_) => true,
                };
                let has_full_stack_features = non_empty_key("forma")
                    || non_empty_key("widgets")
                    || non_empty_key("activities")
                    || non_empty_key("watch");
                return Ok(ManifestInfo {
                    edition,
                    has_full_stack_features,
                    manifest_dir: Some(d.to_path_buf()),
                });
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                cur = d.parent();
            }
            Err(e) => {
                return Err(CompileError {
                    pass: "slate",
                    id: "slate-manifest-unreadable".into(),
                    message: format!("{}: cannot read app.json: {e}", app_json.display()),
                    span: Span::default(),
                    file: Some(app_json.as_path().into()),
                    related: Box::new([]),
                });
            }
        }
    }
    // No app.json found; check adjacent `exact.toml` for `[contract] syntax = "slate"`.
    let manifest = dir.join("exact.toml");
    if let Ok(text) = std::fs::read_to_string(&manifest) {
        let mut in_contract = false;
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with('[') && trimmed.ends_with(']') {
                in_contract = trimmed == "[contract]";
                continue;
            }
            if in_contract {
                if let Some((k, v)) = trimmed.split_once('=') {
                    let key = k.trim();
                    let val = v.trim().trim_matches('"').trim_matches('\'');
                    if key == "syntax" && val == "slate" {
                        return Ok(ManifestInfo {
                            edition: ManifestEdition::Slate1,
                            has_full_stack_features: false,
                            manifest_dir: Some(dir.to_path_buf()),
                        });
                    }
                }
            }
        }
    }
    Ok(ManifestInfo {
        edition: ManifestEdition::Absent,
        has_full_stack_features: false,
        manifest_dir: None,
    })
}

/// Checked edition query propagating manifest errors (`LLP 1229.005` D1.1).
pub(crate) fn is_slate_file_checked(path: &Path, src: &str) -> Result<bool, CompileError> {
    let info = resolve_manifest_edition(path)?;
    Ok(match info.edition {
        ManifestEdition::Slate1 => true,
        ManifestEdition::Absent => contract_slate::is_slate_source(src),
        ManifestEdition::Legacy => contract_slate::is_slate_source(src),
    })
}

/// True when `src` selects Slate v1 via `app.json`, `exact.toml`, or `// slate`.
pub(crate) fn is_slate_file(path: &Path, src: &str) -> bool {
    is_slate_file_checked(path, src).unwrap_or(false)
}

/// Unified upfront manifest + transitive DAG loader and backend selector (`LLP 1229.005` D1.1).
pub(crate) fn dispatch_path(
    path: &Path,
    src: &str,
    overlays: &CompileOverlays,
) -> Result<SlateDispatch, Vec<CompileError>> {
    let info = resolve_manifest_edition(path).map_err(|e| vec![e])?;
    let is_slate = match info.edition {
        ManifestEdition::Slate1 => true,
        ManifestEdition::Absent | ManifestEdition::Legacy => contract_slate::is_slate_source(src),
    };
    if !is_slate {
        return Ok(SlateDispatch::Legacy);
    }
    let dag = load_slate_dag(path, src, overlays, &info)?;
    let entry_dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let has_dir_features =
        entry_dir.join("app.forma").is_file() || entry_dir.join("strings").is_dir();
    let all_direct_pic = !info.has_full_stack_features
        && !has_dir_features
        && dag
            .modules
            .values()
            .all(|(_, m)| crate::slate_desugar::can_compile_direct_pic_module(m));
    if all_direct_pic {
        Ok(SlateDispatch::DirectPic(dag))
    } else {
        Ok(SlateDispatch::FullStack)
    }
}

/// Load the full transitive Slate `use` DAG keyed by canonical normalized path,
/// refusing mixed legacy + Slate editions (`P11`).
fn load_slate_dag(
    entry_path: &Path,
    entry_src: &str,
    overlays: &CompileOverlays,
    entry_info: &ManifestInfo,
) -> Result<LoadedSlateDag, Vec<CompileError>> {
    let base_dir = entry_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    let entry_canon = canonical_module_path(entry_path);
    let entry_key = canonical_key(&entry_canon);

    let mut sources = BTreeMap::<String, String>::new();
    let mut modules = BTreeMap::<String, (PathBuf, SlateModule)>::new();
    let mut queue = VecDeque::<(String, PathBuf, String)>::new();
    let mut parse_errors = Vec::<CompileError>::new();
    sources.insert(entry_key.clone(), entry_src.to_string());
    queue.push_back((
        entry_key.clone(),
        entry_canon.clone(),
        entry_src.to_string(),
    ));

    while let Some((key, file_path, text)) = queue.pop_front() {
        let (parsed, diags) = contract_slate::parse_module_recovering(ModuleId(0), &text, None);
        for d in &diags {
            parse_errors.push(diag_to_compile_error(d, &text, Some(&file_path)));
        }
        let parent = file_path.parent().unwrap_or(&base_dir);
        for u in &parsed.uses {
            if u.path.starts_with("@exact/") || u.path.ends_with(".ts") {
                continue;
            }
            if !u.path.starts_with("./") && !u.path.starts_with("../") {
                continue;
            }
            let target_raw = parent.join(&u.path);
            let target_canon = canonical_module_path(&target_raw);
            let target_key = canonical_key(&target_canon);
            if sources.contains_key(&target_key) {
                continue;
            }
            let target_text = overlays
                .contract_text(&target_canon)
                .or_else(|| overlays.contract_text(&target_raw))
                .map_or_else(|| std::fs::read_to_string(&target_canon), Ok)
                .map_err(|e| {
                    vec![CompileError {
                        pass: "use",
                        id: "contract-use-unreadable".into(),
                        message: format!("{}: {e}", target_raw.display()),
                        span: byte_span_to_legacy(u.span, &text),
                        file: Some(file_path.as_path().into()),
                        related: Box::new([]),
                    }]
                })?;
            // Enforce uniform edition across the entire transitive DAG (`P11`).
            let target_info = resolve_manifest_edition(&target_canon).map_err(|e| vec![e])?;
            let target_is_slate = match target_info.edition {
                ManifestEdition::Slate1 => true,
                ManifestEdition::Legacy => {
                    if contract_slate::is_slate_source(&target_text) {
                        true
                    } else if target_info.manifest_dir == entry_info.manifest_dir
                        && entry_info.edition == ManifestEdition::Slate1
                    {
                        true
                    } else {
                        false
                    }
                }
                ManifestEdition::Absent => {
                    entry_info.edition == ManifestEdition::Slate1
                        || contract_slate::is_slate_source(&target_text)
                }
            };
            let looks_legacy = !target_is_slate || looks_like_legacy_contract(&target_text);
            if looks_legacy {
                return Err(vec![CompileError {
                    pass: "slate",
                    id: "slate-mixed-edition".into(),
                    message: format!(
                        "cannot import legacy Contract module `{}` from a Contract Slate v1 module (`P11`): convert it to Slate v1",
                        u.path
                    ),
                    span: byte_span_to_legacy(u.span, &text),
                    file: Some(file_path.as_path().into()),
                    related: Box::new([]),
                }]);
            }
            sources.insert(target_key.clone(), target_text.clone());
            queue.push_back((target_key, target_canon, target_text));
        }
        modules.insert(key, (file_path, parsed));
    }

    if !parse_errors.is_empty() {
        return Err(parse_errors);
    }

    Ok(LoadedSlateDag {
        entry_path: entry_canon,
        entry_key,
        base_dir,
        sources,
        modules,
    })
}

/// Detect legacy brace/indent-without-colon `.contract` modules so mixed-edition imports
/// fail closed even when a legacy file sits in the same directory as a `slate-1` manifest.
fn looks_like_legacy_contract(src: &str) -> bool {
    if contract_slate::is_slate_source(src) {
        return false;
    }
    for line in src.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with("//") {
            continue;
        }
        if t.starts_with("component ") && !t.ends_with(':') {
            return true;
        }
        if t.starts_with("shape ") && !t.ends_with(':') {
            return true;
        }
    }
    false
}

/// Returns `true` when standalone in-memory `src` (no path) selects Slate direct-PIC.
pub(crate) fn should_compile_direct_pic_source(src: &str) -> bool {
    if !contract_slate::is_slate_source(src) {
        return false;
    }
    match contract_slate::parse_module(ModuleId(0), src, None) {
        Ok(m) => crate::slate_desugar::can_compile_direct_pic_module(&m),
        Err(_) => true,
    }
}

/// Format `src` with Contract Slate's canonical formatter when `path`/`src` selects
/// `slate-1` edition (or `// slate` header); returns `None` for legacy files.
pub fn format_if_slate(path: &Path, src: &str) -> Option<Result<String, CompileError>> {
    match is_slate_file_checked(path, src) {
        Ok(false) => None,
        Ok(true) => Some(
            contract_slate::format_slate(src)
                .map_err(|diags| diag_to_compile_error(&diags[0], src, Some(path))),
        ),
        Err(e) => Some(Err(e)),
    }
}

/// Loaded multi-file Contract Slate module graph with exact `ModuleId -> (PathBuf, String)`
/// attribution aligned with [`CompilerSession::compile_in_memory`] (`LLP 1231.000` D3).
pub(crate) struct LoadedSlateGraph {
    pub(crate) entry_key: String,
    pub(crate) files: BTreeMap<String, String>,
    pub(crate) module_table: BTreeMap<ModuleId, (PathBuf, String)>,
    pub(crate) parse_diags: Vec<(PathBuf, String, SlateDiag)>,
}

/// Load `path` (`src`) and all transitively imported relative `use ... from "./..."`
/// Slate files using [`contract_slate::parse_module_recovering`] so syntax diagnostics
/// across every file are attributed to their exact file and byte offsets.
pub(crate) fn load_slate_graph(
    path: &Path,
    src: &str,
) -> Result<LoadedSlateGraph, Vec<CompileError>> {
    let base_dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let entry_canon = canonical_module_path(path);
    let entry_key = canonical_key(&entry_canon);

    let mut files = BTreeMap::<String, String>::new();
    let mut path_for_key = BTreeMap::<String, PathBuf>::new();
    let mut queue = VecDeque::<(String, PathBuf, String)>::new();
    let mut parse_diags = Vec::<(PathBuf, String, SlateDiag)>::new();

    files.insert(entry_key.clone(), src.to_string());
    path_for_key.insert(entry_key.clone(), entry_canon.clone());
    queue.push_back((entry_key.clone(), entry_canon, src.to_string()));

    while let Some((_key, file_path, text)) = queue.pop_front() {
        let (parsed, diags) = contract_slate::parse_module_recovering(ModuleId(0), &text, None);
        for d in diags {
            parse_diags.push((file_path.clone(), text.clone(), d));
        }
        let parent = file_path.parent().unwrap_or(base_dir);
        for u in &parsed.uses {
            if u.path.starts_with("@exact/") || u.path.ends_with(".ts") {
                continue;
            }
            if !u.path.starts_with("./") && !u.path.starts_with("../") {
                continue;
            }
            let target_raw = parent.join(&u.path);
            let target_canon = canonical_module_path(&target_raw);
            let target_key = canonical_key(&target_canon);
            if files.contains_key(&target_key) {
                continue;
            }
            let target_text = std::fs::read_to_string(&target_canon).map_err(|e| {
                vec![CompileError {
                    pass: "use",
                    id: "contract-use-unreadable".into(),
                    message: format!("{}: {e}", target_raw.display()),
                    span: byte_span_to_legacy(u.span, &text),
                    file: Some(file_path.as_path().into()),
                    related: Box::new([]),
                }]
            })?;
            files.insert(target_key.clone(), target_text.clone());
            path_for_key.insert(target_key.clone(), target_canon.clone());
            queue.push_back((target_key, target_canon, target_text));
        }
    }

    let mut module_table = BTreeMap::new();
    for (idx, (key, text)) in files.iter().enumerate() {
        let p = path_for_key
            .get(key)
            .cloned()
            .unwrap_or_else(|| path.to_path_buf());
        module_table.insert(ModuleId(idx as u32), (p, text.clone()));
    }

    Ok(LoadedSlateGraph {
        entry_key,
        files,
        module_table,
        parse_diags,
    })
}

/// Compile standalone Contract Slate source directly into a validated Format-7 [`Plan`].
pub(crate) fn compile_source(src: &str) -> Result<Plan, CompileError> {
    contract_slate::compile_source(src).map_err(|diags| diag_to_compile_error(&diags[0], src, None))
}

/// Compile an already-loaded direct-PIC Slate DAG with per-module `ModuleId` diagnostic
/// attribution and full multi-module dev `SourceMap` (`0 B` in release).
pub(crate) fn compile_loaded_dag(
    dag: &LoadedSlateDag,
    capture: CaptureSites,
) -> Result<(LoweredPlan, Option<SourceMap>), Vec<CompileError>> {
    // `CompilerSession::compile_in_memory` assigns `ModuleId(idx)` in `BTreeMap` key order.
    let module_list: Vec<(&PathBuf, &str)> = dag
        .sources
        .iter()
        .map(|(k, text)| {
            let p = dag
                .modules
                .get(k)
                .map(|(p, _)| p)
                .unwrap_or(&dag.entry_path);
            (p, text.as_str())
        })
        .collect();

    let mut session = CompilerSession::new(DesignInput::default());
    let (plan, _stats) = session
        .compile_in_memory(&dag.sources, &dag.entry_key)
        .map_err(|diags| {
            diags
                .iter()
                .map(|d| {
                    let idx = d.span.module.0 as usize;
                    let (file_path, text) = module_list
                        .get(idx)
                        .copied()
                        .unwrap_or((&dag.entry_path, dag.sources[&dag.entry_key].as_str()));
                    diag_to_compile_error(d, text, Some(file_path))
                })
                .collect::<Vec<_>>()
        })?;

    let map = if !matches!(capture, CaptureSites::None) {
        // Put the entry module first (source_id 0), followed by all imported modules.
        let mut paths = Vec::with_capacity(dag.sources.len());
        let mut origins = Vec::with_capacity(dag.sources.len());
        let mut digests = Vec::with_capacity(dag.sources.len());
        let mut homes = Vec::with_capacity(dag.sources.len());
        let mut texts = Vec::with_capacity(dag.sources.len());
        let push_mod = |p: &Path,
                        text: &str,
                        paths: &mut Vec<PathBuf>,
                        origins: &mut Vec<crate::resolve::Origin>,
                        digests: &mut Vec<String>,
                        homes: &mut Vec<Option<String>>,
                        texts: &mut Vec<std::sync::Arc<str>>| {
            let home = p
                .strip_prefix(&dag.base_dir)
                .ok()
                .or_else(|| p.file_name().map(Path::new))
                .map(|r| r.to_string_lossy().replace('\\', "/"));
            paths.push(p.to_path_buf());
            origins.push(crate::resolve::Origin::App);
            digests.push(crate::map::plan_digest(text.as_bytes()));
            homes.push(home);
            texts.push(std::sync::Arc::<str>::from(text));
        };
        if let Some(entry_text) = dag.sources.get(&dag.entry_key) {
            push_mod(
                &dag.entry_path,
                entry_text,
                &mut paths,
                &mut origins,
                &mut digests,
                &mut homes,
                &mut texts,
            );
        }
        for (k, text) in &dag.sources {
            if k == &dag.entry_key {
                continue;
            }
            if let Some((p, _)) = dag.modules.get(k) {
                push_mod(
                    p,
                    text,
                    &mut paths,
                    &mut origins,
                    &mut digests,
                    &mut homes,
                    &mut texts,
                );
            }
        }
        let sources = crate::sources::Sources {
            paths,
            origins,
            imports: Vec::new(),
            packages: Vec::new(),
            consulted: Vec::new(),
            digests,
            homes,
            texts,
            manifest: crate::Manifest::read(&dag.base_dir).ok(),
            manifest_bytes: Vec::new(),
            package_admission: Vec::new(),
            endorsed: HashMap::new(),
            admission_importer: dag.base_dir.clone(),
            admission_root: dag.base_dir.clone(),
            admitted_watch: None,
            entry_names: HashMap::new(),
            views: BTreeMap::new(),
            #[cfg(test)]
            declaration_opens: 0,
            app_design_source: None,
            motion: Vec::new(),
            var_fallbacks: Vec::new(),
        };
        Some(SourceMap::for_slate(&plan, sources))
    } else {
        None
    };

    Ok((LoweredPlan::Ordinary(plan), map))
}

pub(crate) fn diag_to_compile_error(d: &SlateDiag, src: &str, file: Option<&Path>) -> CompileError {
    CompileError {
        pass: "slate",
        id: d.code.to_string(),
        message: d.message.clone(),
        span: byte_span_to_legacy(d.span, src),
        file: file.map(|p| p.into()),
        related: Box::new([]),
    }
}

/// UTF-8 char-boundary-safe byte-span to 1-based `(line, col, end_col)` mapping,
/// clamped to the start line (`LLP 1229.005` D5.1).
pub(crate) fn byte_span_to_legacy(span: contract_slate::hir_api::Span, src: &str) -> Span {
    let mut start = (span.start as usize).min(src.len());
    while start > 0 && !src.is_char_boundary(start) {
        start -= 1;
    }
    let mut end = (span.end as usize).min(src.len()).max(start);
    while end > start && !src.is_char_boundary(end) {
        end -= 1;
    }
    let prefix = &src[..start];
    let line = prefix.bytes().filter(|&b| b == b'\n').count() as u32 + 1;
    let line_start = prefix.rfind('\n').map_or(0, |i| i + 1);
    let line_end = src[line_start..]
        .find('\n')
        .map_or(src.len(), |i| line_start + i);
    let clamped_end = end.min(line_end).max(start);
    let col = (start - line_start) as u32 + 1;
    let end_col = (clamped_end - line_start) as u32 + 1;
    Span::at(line, col, end_col, 0)
}
