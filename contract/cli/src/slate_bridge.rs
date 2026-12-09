//! Transitional Contract Slate dialect dispatch (`LLP 1228.003` D1.2).
//!
//! Dispatches `.contract` sources marked with `// slate` (or an adjacent `exact.toml`
//! setting `[contract] syntax = "slate"`) straight into `contract-slate`'s clean
//! Format-7-only middle end, leaving legacy `.contract` files completely untouched until S4.

use crate::{CompileError, SourceMap};
use contract_lower::{CaptureSites, LoweredPlan};
use contract_slate::hir_api::{DesignInput, ModuleId};
use contract_slate::{CompilerSession, SlateDiag};
use contract_syntax::Span;
use exact_plan::Plan;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};

/// True when `src` starts with `// slate`, an enclosing `app.json` sets
/// `"contractEdition": "slate-1"` (`LLP 1229.001` D2.1), or an adjacent `exact.toml`
/// enables `syntax = "slate"`.
pub(crate) fn is_slate_file(path: &Path, src: &str) -> bool {
    if contract_slate::is_slate_source(src) {
        return true;
    }
    let Some(dir) = path.parent() else {
        return false;
    };
    if manifest_is_slate(dir) {
        return true;
    }
    let manifest = dir.join("exact.toml");
    let Ok(text) = std::fs::read_to_string(manifest) else {
        return false;
    };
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
                    return true;
                }
            }
        }
    }
    false
}

/// Check `app.json` in `dir` (walking up at most 4 parent directories for nested fixtures)
/// for `"contractEdition": "slate-1"`.
fn manifest_is_slate(dir: &Path) -> bool {
    let mut cur = Some(dir);
    for _ in 0..5 {
        let Some(d) = cur else {
            break;
        };
        let app_json = d.join("app.json");
        if let Ok(bytes) = std::fs::read(&app_json) {
            if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&bytes) {
                return v.get("contractEdition").and_then(|e| e.as_str()) == Some("slate-1");
            }
            return false;
        }
        cur = d.parent();
    }
    false
}

/// Returns `true` when `src` selects Slate v1 AND every reachable module in its relative
/// `use` import graph compiles faithfully through `contract-slate`'s Format-7 PIC middle end
/// (no full-stack platform features, styles, pure fns, types, asserts, previews, holes, or
/// unsupported expressions). If a Slate file fails parsing, returns `true` so Slate syntax
/// diagnostics surface directly (`LLP 1231.001` D1).
pub(crate) fn should_compile_direct_pic(path: Option<&Path>, src: &str) -> bool {
    let is_slate = match path {
        Some(p) => is_slate_file(p, src),
        None => contract_slate::is_slate_source(src),
    };
    if !is_slate {
        return false;
    }
    if let Some(p) = path {
        let Ok(graph) = load_slate_graph(p, src) else {
            return false;
        };
        if !graph.parse_diags.is_empty() {
            return true;
        }
        for (idx, (_, text)) in graph.files.iter().enumerate() {
            let Ok(m) = contract_slate::parse_module(ModuleId(idx as u32), text, None) else {
                return true;
            };
            if !crate::slate_desugar::can_compile_direct_pic(Some(p), &m) {
                return false;
            }
        }
        return true;
    }
    match contract_slate::parse_module(ModuleId(0), src, None) {
        Ok(m) => crate::slate_desugar::can_compile_direct_pic(None, &m),
        Err(_) => true,
    }
}

/// Format `src` with Contract Slate's canonical formatter when `path`/`src` selects
/// `slate-1` edition (or `// slate` header); returns `None` for legacy files.
pub fn format_if_slate(path: &Path, src: &str) -> Option<Result<String, CompileError>> {
    if !is_slate_file(path, src) {
        return None;
    }
    Some(
        contract_slate::format_slate(src)
            .map_err(|diags| diag_to_compile_error(&diags[0], src, Some(path))),
    )
}

/// Compile standalone Contract Slate source directly into a validated Format-7 [`Plan`].
pub(crate) fn compile_source(src: &str) -> Result<Plan, CompileError> {
    contract_slate::compile_source(src).map_err(|diags| diag_to_compile_error(&diags[0], src, None))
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
    let entry_key = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("app.contract")
        .to_string();

    let mut files = BTreeMap::<String, String>::new();
    let mut path_for_key = BTreeMap::<String, PathBuf>::new();
    let mut queue = VecDeque::<(String, PathBuf, String)>::new();
    let mut parse_diags = Vec::<(PathBuf, String, SlateDiag)>::new();

    files.insert(entry_key.clone(), src.to_string());
    path_for_key.insert(entry_key.clone(), path.to_path_buf());
    queue.push_back((entry_key.clone(), path.to_path_buf(), src.to_string()));

    while let Some((_key, file_path, text)) = queue.pop_front() {
        let (parsed, diags) = contract_slate::parse_module_recovering(ModuleId(0), &text, None);
        for d in diags {
            parse_diags.push((file_path.clone(), text.clone(), d));
        }
        let parent = file_path.parent().unwrap_or(base_dir);
        for u in &parsed.uses {
            let rel = u.path.strip_prefix("./").unwrap_or(&u.path);
            if files.contains_key(rel) {
                continue;
            }
            let target_path = parent.join(rel);
            let target_text = std::fs::read_to_string(&target_path).map_err(|e| {
                vec![CompileError {
                    pass: "use",
                    id: "contract-use-unreadable".into(),
                    message: format!("{}: {e}", target_path.display()),
                    span: byte_span_to_legacy(u.span, &text),
                    file: Some(file_path.as_path().into()),
                    related: Box::new([]),
                }]
            })?;
            files.insert(rel.to_string(), target_text.clone());
            path_for_key.insert(rel.to_string(), target_path.clone());
            queue.push_back((rel.to_string(), target_path, target_text));
        }
    }

    let module_table: BTreeMap<ModuleId, (PathBuf, String)> = files
        .iter()
        .enumerate()
        .map(|(idx, (key, text))| {
            let p = path_for_key
                .get(key)
                .cloned()
                .unwrap_or_else(|| path.to_path_buf());
            (ModuleId(idx as u32), (p, text.clone()))
        })
        .collect();

    Ok(LoadedSlateGraph {
        entry_key,
        files,
        module_table,
        parse_diags,
    })
}

/// Compile a Contract Slate file by path (loading any relative `use ... from "./..."` modules).
pub(crate) fn compile_path(
    path: &Path,
    src: &str,
    capture: CaptureSites,
    stamp_publication: bool,
) -> Result<(LoweredPlan, Option<SourceMap>), Vec<CompileError>> {
    let base_dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let graph = load_slate_graph(path, src)?;
    if !graph.parse_diags.is_empty() {
        return Err(graph
            .parse_diags
            .iter()
            .map(|(file_path, text, d)| diag_to_compile_error(d, text, Some(file_path)))
            .collect());
    }

    let mut session = CompilerSession::new(DesignInput::default());
    let (mut plan, _stats) = session
        .compile_in_memory(&graph.files, &graph.entry_key)
        .map_err(|diags| {
            diags
                .iter()
                .map(|d| {
                    let (target_path, target_src) = graph
                        .module_table
                        .get(&d.span.module)
                        .map(|(p, s)| (p.as_path(), s.as_str()))
                        .unwrap_or((path, src));
                    diag_to_compile_error(d, target_src, Some(target_path))
                })
                .collect::<Vec<_>>()
        })?;

    let manifest = crate::Manifest::read(base_dir).ok();
    if stamp_publication {
        plan.surface = "gui".into();
        if let Some(m) = &manifest {
            if plan.app_id.is_empty() {
                plan.app_id = m.id.clone();
            }
        }
    }

    let map = if !matches!(capture, CaptureSites::None) {
        let sources = crate::sources::Sources {
            paths: vec![path.to_path_buf()],
            origins: vec![crate::resolve::Origin::App],
            imports: Vec::new(),
            packages: Vec::new(),
            consulted: Vec::new(),
            digests: vec![crate::map::plan_digest(src.as_bytes())],
            homes: vec![Some(graph.entry_key.clone())],
            texts: vec![std::sync::Arc::<str>::from(src)],
            manifest,
            manifest_bytes: Vec::new(),
            package_admission: Vec::new(),
            endorsed: HashMap::new(),
            admission_importer: base_dir.to_path_buf(),
            admission_root: base_dir.to_path_buf(),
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

fn diag_to_compile_error(d: &SlateDiag, src: &str, file: Option<&Path>) -> CompileError {
    CompileError {
        pass: "slate",
        id: d.code.to_string(),
        message: d.message.clone(),
        span: byte_span_to_legacy(d.span, src),
        file: file.map(|p| p.into()),
        related: Box::new([]),
    }
}

pub(crate) fn byte_span_to_legacy(span: contract_slate::hir_api::Span, src: &str) -> Span {
    let start = (span.start as usize).min(src.len());
    let end = (span.end as usize).min(src.len()).max(start);
    let prefix = &src[..start];
    let line = prefix.bytes().filter(|&b| b == b'\n').count() as u32 + 1;
    let line_start = prefix.rfind('\n').map_or(0, |i| i + 1);
    let col = (start - line_start) as u32 + 1;
    let end_col = (end - line_start) as u32 + 1;
    Span::at(line, col, end_col, 0)
}
