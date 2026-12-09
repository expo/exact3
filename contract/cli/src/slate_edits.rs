//! Typed [`contract_slate::SlateFix`] harvesting for `exact check --json`, `exact fix -`,
//! and `contract check --fix` (`LLP 1230.000` D3).
//!
//! Converts byte-exact [`contract_slate::SlateDiag`] fixes into [`crate::edits::DiagnosticFix`]
//! bundles with `"sha256:<64-hex>"` revisions computed against each resolved target file's exact
//! source text (never attributing an imported module's edit to the entry file).

use crate::edits::{
    display_for_target, sha256_revision, DiagnosticFix, FileReplacement, FixApplicability,
    TextReplacement,
};
use crate::CompileError;
use contract_slate::hir_api::{DesignInput, ModuleId};
use contract_slate::{SlateDiag, SlateFix, SlateFixApplicability};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

pub(crate) type FixKey = (String, String, u32, u32, u32);

/// Collect structured Slate fixes for every `pass == "slate"` diagnostic in `errors`,
/// keyed by `(display_file, code, line, col, end_col)`.
pub(crate) fn collect_slate_fixes(
    entry_path: &Path,
    entry_src: &str,
    errors: &[CompileError],
    files: &BTreeMap<String, String>,
) -> BTreeMap<FixKey, Vec<DiagnosticFix>> {
    let mut out: BTreeMap<FixKey, Vec<DiagnosticFix>> = BTreeMap::new();
    let has_slate = errors.iter().any(|e| e.pass == "slate");
    if !has_slate {
        return out;
    }

    // 1. Collect per-file lex/parse + per-module static check fixes for every file with a Slate error.
    let mut seen_files: BTreeSet<String> = BTreeSet::new();
    let mut needs_hir_pass = false;
    for err in errors {
        if err.pass != "slate" {
            continue;
        }
        if err.id.starts_with('H') || err.id.starts_with('A') || err.id.starts_with('E') {
            needs_hir_pass = true;
        }
        let fdisp = err
            .file
            .as_deref()
            .map(|p| display_for_target(entry_path, p))
            .unwrap_or_else(|| entry_path.to_string_lossy().to_string());
        if !seen_files.insert(fdisp.clone()) {
            continue;
        }
        let ftext = files
            .get(&fdisp)
            .cloned()
            .or_else(|| {
                err.file
                    .as_deref()
                    .and_then(|p| std::fs::read_to_string(p).ok())
            })
            .unwrap_or_else(|| entry_src.to_string());
        let (parsed, parse_diags) =
            contract_slate::parse_module_recovering(ModuleId(0), &ftext, None);
        for d in &parse_diags {
            insert_diag_fixes(&mut out, &fdisp, &ftext, d);
        }
        let static_diags = crate::slate_desugar::run_slate_static_checks(&parsed);
        for d in &static_diags {
            insert_diag_fixes(&mut out, &fdisp, &ftext, d);
        }
    }

    // 2. If any HIR/a11y/emit diagnostic fired, run multi-module `check_modules` over the
    //    loaded Slate graph so imported-file `ModuleId` fixes resolve to their exact target file.
    if needs_hir_pass {
        if let Ok(graph) = crate::slate_bridge::load_slate_graph(entry_path, entry_src) {
            if graph.parse_diags.is_empty() {
                let mut parsed = BTreeMap::new();
                for (idx, (key, text)) in graph.files.iter().enumerate() {
                    if let Ok(m) = contract_slate::parse_module(ModuleId(idx as u32), text, None) {
                        parsed.insert(key.clone(), m);
                    }
                }
                if parsed.len() == graph.files.len() {
                    if let Err(hir_diags) = contract_slate::check_modules(
                        &parsed,
                        &graph.entry_key,
                        &DesignInput::default(),
                    ) {
                        for d in &hir_diags {
                            let (target_path, target_text) = graph
                                .module_table
                                .get(&d.span.module)
                                .map(|(p, s)| (p.as_path(), s.as_str()))
                                .unwrap_or((entry_path, entry_src));
                            let fdisp = display_for_target(entry_path, target_path);
                            insert_diag_fixes(&mut out, &fdisp, target_text, d);
                        }
                    }
                }
            }
        }
    }

    out
}

/// Harvest structured Slate fixes for a single standalone `CompileError` (used by `CompileError::to_json`).
pub(crate) fn fixes_for_slate_compile_error(
    error: &CompileError,
    file_display: &str,
    text: &str,
) -> Vec<DiagnosticFix> {
    if error.pass != "slate" {
        return Vec::new();
    }
    let mut map = BTreeMap::new();
    let (parsed, parse_diags) = contract_slate::parse_module_recovering(ModuleId(0), text, None);
    for d in &parse_diags {
        insert_diag_fixes(&mut map, file_display, text, d);
    }
    for d in &crate::slate_desugar::run_slate_static_checks(&parsed) {
        insert_diag_fixes(&mut map, file_display, text, d);
    }
    let key = (
        file_display.to_string(),
        error.id.clone(),
        error.span.line,
        error.span.col,
        error.span.end_col,
    );
    map.remove(&key).unwrap_or_default()
}

fn insert_diag_fixes(
    out: &mut BTreeMap<FixKey, Vec<DiagnosticFix>>,
    file_display: &str,
    text: &str,
    diag: &SlateDiag,
) {
    if diag.fixes.is_empty() {
        return;
    }
    let legacy = crate::slate_bridge::byte_span_to_legacy(diag.span, text);
    let key: FixKey = (
        file_display.to_string(),
        diag.code.to_string(),
        legacy.line,
        legacy.col,
        legacy.end_col,
    );
    let rev = sha256_revision(text);
    let converted: Vec<DiagnosticFix> = diag
        .fixes
        .iter()
        .filter_map(|f| convert_slate_fix(f, file_display, &rev, text.len()))
        .collect();
    if !converted.is_empty() {
        out.entry(key).or_default().extend(converted);
    }
}

fn convert_slate_fix(
    fix: &SlateFix,
    file_display: &str,
    revision: &str,
    text_len: usize,
) -> Option<DiagnosticFix> {
    let mut replacements: Vec<TextReplacement> = fix
        .edits
        .iter()
        .filter_map(|e| {
            let start = e.start as usize;
            let end = e.end as usize;
            (start <= end && end <= text_len).then(|| TextReplacement {
                start,
                end,
                text: e.text.clone(),
            })
        })
        .collect();
    if replacements.is_empty() {
        return None;
    }
    replacements.sort_by_key(|r| (r.start, r.end));
    let applicability = match fix.applicability {
        SlateFixApplicability::MachineApplicable => FixApplicability::MachineApplicable,
        SlateFixApplicability::PossiblyWrong => FixApplicability::PossiblyWrong,
    };
    Some(DiagnosticFix {
        title: fix.title.clone(),
        applicability,
        files: vec![FileReplacement {
            file: file_display.to_string(),
            revision: revision.to_string(),
            replacements,
        }],
    })
}
