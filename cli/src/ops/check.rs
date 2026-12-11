//! `exact check`: multi-file Contract compiler diagnostics with `exact fix`-compatible
//! structured edits and P15 editor grammar generation (`LLP 1209.009` D3, `LLP 1223.003` D2).

use exact_diag::{ids, Applicability, Diagnostic, FileEdit, Fix, Id, Range, Replacement};
use exact_op::{Outcome, Request};
use serde_json::{json, Value};
use std::path::Path;

#[path = "check_admit.rs"]
mod admit;

fn diag_id_for(error: &contract::CompileError) -> Id {
    if error.is_warning() {
        return match error.id.as_str() {
            "lower-termination-bound" => ids::LOWER_TERMINATION_BOUND,
            _ => ids::CHECK_WARNING,
        };
    }
    match error.id.as_str() {
        "analyze-read-after-assign" => ids::ANALYZE_READ_AFTER_ASSIGN,
        "lower-control-unnamed" => ids::LOWER_CONTROL_UNNAMED,
        "lower-control-image-unnamed" => ids::LOWER_CONTROL_IMAGE_UNNAMED,
        "lower-press-not-control" => ids::LOWER_PRESS_NOT_CONTROL,
        _ => ids::CHECK_FINDING,
    }
}

fn rel_display(cwd: &Path, file: &str) -> String {
    let p = Path::new(file);
    if let Ok(rel) = p.strip_prefix(cwd) {
        return rel.to_string_lossy().to_string();
    }
    if let (Ok(canon_cwd), Ok(canon_p)) = (cwd.canonicalize(), p.canonicalize()) {
        if let Ok(rel) = canon_p.strip_prefix(&canon_cwd) {
            return rel.to_string_lossy().to_string();
        }
    }
    file.to_string()
}

fn to_diag_fix(cwd: &Path, fix: &contract::DiagnosticFix) -> Fix {
    let applicability = match fix.applicability {
        contract::FixApplicability::MachineApplicable => Applicability::MachineApplicable,
        contract::FixApplicability::PossiblyWrong => Applicability::PossiblyWrong,
        contract::FixApplicability::None => Applicability::None,
    };
    let files = fix
        .files
        .iter()
        .map(|f| FileEdit {
            file: rel_display(cwd, &f.file),
            revision: f.revision.clone(),
            replacements: f
                .replacements
                .iter()
                .map(|r| Replacement {
                    start: r.start,
                    end: r.end,
                    text: r.text.clone(),
                })
                .collect(),
        })
        .collect();
    Fix::edit(fix.title.clone(), applicability, files)
}

pub fn run(request: &Request) -> Outcome {
    if request.flag("grammar-textmate") {
        let grammar = contract_lower::editor_grammar::generate_textmate_grammar();
        let text = serde_json::to_string_pretty(&grammar).unwrap_or_default();
        return Outcome::new(
            json!({ "file": null, "ok": true, "errors": 0, "holes": [], "grammar": grammar }),
            text,
        );
    }
    if request.flag("grammar-treesitter") {
        let grammar = contract_lower::editor_grammar::generate_treesitter_grammar();
        return Outcome::new(
            json!({ "file": null, "ok": true, "errors": 0, "holes": [], "grammar": Value::String(grammar.clone()) }),
            grammar,
        );
    }

    let target = request
        .string("stdin-as")
        .or(request.target.as_deref())
        .unwrap_or("app.contract");
    let path = request.cwd.join(target);

    let report = if request.flag("stdin") {
        let buf = match read_bounded_stdin(std::io::stdin(), MAX_CHECK_STDIN_BYTES) {
            Ok(s) => s,
            Err(e) => {
                return Outcome::refused(vec![Diagnostic::new(
                    ids::CLI_INTERNAL,
                    format!("cannot read stdin: {e}"),
                )]);
            }
        };
        contract::check_path_source(&path, &buf)
    } else {
        contract::check_path(&path)
    };

    let mut error_count = report.error_count();
    let mut findings = Vec::with_capacity(report.diagnostics.len());
    let mut holes = Vec::new();
    let mut text_lines = Vec::with_capacity(report.diagnostics.len());
    let mut overall_ok = report.ok;

    for item in &report.diagnostics {
        let err = &item.error;
        let id = diag_id_for(err);
        let is_generic = id == ids::CHECK_FINDING || id == ids::CHECK_WARNING;
        let message = if is_generic {
            format!("[{}] {}", err.id, err.message)
        } else {
            err.message.clone()
        };
        let mut diag = Diagnostic::new(id, message.clone());
        if let Some(info) = &item.hole {
            diag = diag.expected(info.expected.clone()).actual("?");
        } else if is_generic {
            diag = diag.actual(format!("[{}]", err.id));
        }

        let file_key = err
            .file
            .as_deref()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|| report.file.clone());
        let rel_file = rel_display(&request.cwd, &file_key);
        if let Some(info) = &item.hole {
            let mut h = contract::edits::hole_info_json(info);
            h["file"] = json!(rel_file);
            h["line"] = json!(err.span.line);
            h["col"] = json!(err.span.col);
            h["end_col"] = json!(err.span.end_col);
            holes.push(h);
        }
        if let Some(src_text) = report
            .files
            .get(&file_key)
            .or_else(|| report.files.get(&report.file))
        {
            if let Some((start, end)) = contract::edits::span_byte_range(src_text, err.span) {
                diag = diag.range(Range::in_text(&rel_file, src_text, start, end));
            }
        }

        if item.fixes.is_empty() {
            if !is_generic {
                diag = diag.fix(Fix::command(
                    format!("Explain `{}`", id.name),
                    Applicability::None,
                    ["exact", "explain", id.name],
                ));
            }
        } else {
            for fix in &item.fixes {
                diag = diag.fix(to_diag_fix(&request.cwd, fix));
            }
        }
        text_lines.push(format!("{rel_file}:{}: {message}", err.span.line));
        findings.push(diag);
    }

    // When an explicit target host is supplied (`exact check macos` / `exact check ios` /
    // `exact check android` / `exact check web`), also run that host's shared pure
    // target-admission check with source ranges without spawning Cargo or platform SDKs
    // (`LLP 1258.003` D4.2/D4.3).
    if overall_ok {
        if let Some(host) = request.host.as_deref() {
            let app_dir = path.parent().unwrap_or(&request.cwd);
            let target_key = match host {
                "ios" | "macos" => "ios",
                other => other,
            };
            let compiled = if request.flag("stdin") {
                None
            } else {
                Some(contract::compile_path_ported_for_target(&path, target_key))
            };
            if let Some(Ok(ported)) = compiled {
                let (plan, map, is_origin) = match ported {
                    contract::PortCompiled::Ordinary(plan, map) => (plan, map, false),
                    contract::PortCompiled::Collection(coll) => {
                        (coll.plan.into_plan(), coll.map, true)
                    }
                };
                let ctx = admit::AdmissionContext {
                    plan: &plan,
                    map: &map,
                    cwd: &request.cwd,
                    target,
                    host,
                };
                let guidance = |k: &str| exact_macos::format_refusal_guidance(k).1;
                match host {
                    "macos" => {
                        if !is_origin {
                            if let Ok(adm) =
                                exact_core_link::dynamic_images(exact_core_plan::StyleColumn::Web)
                                    .admit(&plan)
                            {
                                if !adm.missing.is_empty() {
                                    overall_ok = false;
                                    admit::push_admission_missing(
                                        &ctx,
                                        &adm.missing,
                                        guidance,
                                        &mut findings,
                                        &mut text_lines,
                                        &mut error_count,
                                    );
                                }
                            }
                        }
                        if overall_ok {
                            if let Err(refusals) =
                                exact_macos::admit_plan(&plan, app_dir, is_origin)
                            {
                                overall_ok = false;
                                for r in refusals {
                                    error_count += 1;
                                    let mut diag =
                                        Diagnostic::new(ids::CHECK_FINDING, r.message.clone());
                                    if let Some(key) = r.key.as_deref() {
                                        if let Some((_, range)) =
                                            admit::range_for_refusal_key(&ctx, key)
                                        {
                                            diag = diag.range(range);
                                        }
                                        diag = diag.actual(key);
                                    }
                                    if let Some(hint) = r.guidance {
                                        diag = diag.expected(hint);
                                    }
                                    text_lines.push(format!("{target} ({host}): {}", r.message));
                                    findings.push(diag);
                                }
                            }
                        }
                    }
                    "ios" => {
                        if !is_origin {
                            if let Ok(adm) =
                                exact_core_link::dynamic_images(exact_core_plan::StyleColumn::Ios)
                                    .admit(&plan)
                            {
                                if !adm.missing.is_empty() {
                                    overall_ok = false;
                                    admit::push_admission_missing(
                                        &ctx,
                                        &adm.missing,
                                        guidance,
                                        &mut findings,
                                        &mut text_lines,
                                        &mut error_count,
                                    );
                                }
                            }
                        }
                        if overall_ok {
                            if let Err(refusals) =
                                exact_apple_tool::admit_ios_plan(&plan, app_dir, is_origin)
                            {
                                overall_ok = false;
                                for r in refusals {
                                    error_count += 1;
                                    let mut diag =
                                        Diagnostic::new(ids::CHECK_FINDING, r.message.clone());
                                    if let Some(key) = r.key.as_deref() {
                                        if let Some((_, range)) =
                                            admit::range_for_refusal_key(&ctx, key)
                                        {
                                            diag = diag.range(range);
                                        }
                                        diag = diag.actual(key);
                                    }
                                    if let Some(hint) = r.guidance {
                                        diag = diag.expected(hint);
                                    }
                                    text_lines.push(format!("{target} ({host}): {}", r.message));
                                    findings.push(diag);
                                }
                            }
                        }
                    }
                    "android" => {
                        if !is_origin {
                            if let Ok(adm) =
                                exact_core_link::dynamic_images(exact_core_plan::StyleColumn::Web)
                                    .admit(&plan)
                            {
                                if !adm.missing.is_empty() {
                                    overall_ok = false;
                                    admit::push_admission_missing(
                                        &ctx,
                                        &adm.missing,
                                        guidance,
                                        &mut findings,
                                        &mut text_lines,
                                        &mut error_count,
                                    );
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    let text = if overall_ok && findings.is_empty() {
        match request.host.as_deref() {
            Some(host) => format!("{target} ({host}): ok"),
            None => format!("{target}: ok"),
        }
    } else {
        text_lines.join("\n")
    };
    let mut out = Outcome::new(
        json!({ "file": target, "ok": overall_ok, "errors": error_count, "holes": holes, "grammar": null }),
        text,
    );
    out.findings = findings;
    out
}

/// Maximum bytes accepted from `stdin` for `exact check --stdin` (16 MiB).
const MAX_CHECK_STDIN_BYTES: usize = 16 * 1024 * 1024;

fn read_bounded_stdin<R: std::io::Read>(reader: R, limit: usize) -> std::io::Result<String> {
    use std::io::Read as _;
    let mut raw = Vec::new();
    reader
        .take((limit as u64).saturating_add(1))
        .read_to_end(&mut raw)?;
    if raw.len() > limit {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("stdin exceeds {limit} byte limit"),
        ));
    }
    String::from_utf8(raw).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

#[cfg(test)]
mod stdin_bound_tests {
    use super::*;

    #[test]
    fn read_bounded_stdin_enforces_limit() {
        assert_eq!(read_bounded_stdin(&b"ok"[..], 2).unwrap(), "ok");
        let err = read_bounded_stdin(&b"too"[..], 2).expect_err("must reject oversized stdin");
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    }
}
