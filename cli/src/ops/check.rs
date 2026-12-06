//! `exact check`: save-time Contract parser/lowering diagnostics, P15 editor grammar
//! generation, and plan equivalence / OTA compatibility / hot-edit classification
//! (LLP 1209.009 D3, LLP 1035.005.003, LLP 1217.000 D6).

use exact_diag::{ids, Diagnostic};
use exact_op::{Outcome, Request};
use serde_json::{json, Value};

pub fn run(request: &Request) -> Outcome {
    if request.flag("grammar-textmate") {
        let grammar = contract_lower::editor_grammar::generate_textmate_grammar();
        let text = serde_json::to_string_pretty(&grammar).unwrap_or_default();
        return Outcome::new(
            json!({ "file": null, "ok": true, "errors": 0, "grammar": grammar, "report": null }),
            text,
        );
    }
    if request.flag("grammar-treesitter") {
        let grammar = contract_lower::editor_grammar::generate_treesitter_grammar();
        return Outcome::new(
            json!({ "file": null, "ok": true, "errors": 0, "grammar": Value::String(grammar.clone()), "report": null }),
            grammar,
        );
    }
    let target = request.target.as_deref().unwrap_or("app.contract");
    let path = request.cwd.join(target);

    if let Some(baseline) = request.path("same-plan") {
        let receipt = match contract::plan_compat::check_same_plan_paths(&baseline, &path) {
            Ok(r) => r,
            Err(e) => {
                return Outcome::refused(vec![Diagnostic::new(ids::CLI_INTERNAL, e)]);
            }
        };
        let ok = receipt.same_plan;
        let errors = if ok {
            0
        } else {
            receipt.differences.len().max(1)
        };
        let summary = if ok {
            format!("{target}: same plan ({})", receipt.after_sha256)
        } else {
            format!(
                "{target}: plan diverged ({})",
                receipt.differences.join("; ")
            )
        };
        let mut out = Outcome::new(
            json!({
                "file": target,
                "ok": ok,
                "errors": errors,
                "grammar": null,
                "report": receipt.to_json(),
            }),
            summary,
        );
        if !ok {
            for diff in receipt.differences {
                out.findings.push(Diagnostic::new(ids::CLI_INTERNAL, diff));
            }
        }
        return out;
    }

    if let Some(shipped_path) = request.path("against") {
        let shipped = match contract::plan_compat::load_plan_or_contract(&shipped_path) {
            Ok(p) => p,
            Err(e) => return Outcome::refused(vec![Diagnostic::new(ids::CLI_INTERNAL, e)]),
        };
        let candidate = match contract::plan_compat::load_plan_or_contract(&path) {
            Ok(p) => p,
            Err(e) => return Outcome::refused(vec![Diagnostic::new(ids::CLI_INTERNAL, e)]),
        };
        let report = contract::plan_compat::check_ota_compatibility(&shipped, &candidate);
        let ok = report.compatible;
        let errors = report.breaking_changes.len();
        let summary = if ok {
            format!("{target}: OTA compatible")
        } else {
            format!("{target}: {errors} OTA compatibility violation(s)")
        };
        let mut out = Outcome::new(
            json!({
                "file": target,
                "ok": ok,
                "errors": errors,
                "grammar": null,
                "report": report.to_json(),
            }),
            summary,
        );
        for change in &report.breaking_changes {
            out.findings.push(Diagnostic::new(
                ids::CLI_INTERNAL,
                format!("[{}] {}: {}", change.category, change.symbol, change.detail),
            ));
        }
        return out;
    }

    if let Some(baseline) = request.path("hot-classify") {
        let receipt = match contract::plan_compat::classify_hot_edit_paths(&baseline, &path) {
            Ok(r) => r,
            Err(e) => {
                return Outcome::refused(vec![Diagnostic::new(ids::CLI_INTERNAL, e)]);
            }
        };
        let summary = format!(
            "{target}: {} (zero_restart={})",
            receipt.class.as_str(),
            receipt.zero_restart
        );
        return Outcome::new(
            json!({
                "file": target,
                "ok": true,
                "errors": 0,
                "grammar": null,
                "report": receipt.to_json(),
            }),
            summary,
        );
    }

    let src = match std::fs::read_to_string(&path) {
        Ok(s) => s,
        Err(e) => {
            return Outcome::refused(vec![Diagnostic::new(
                ids::CLI_INTERNAL,
                format!("cannot read `{target}`: {e}"),
            )]);
        }
    };
    if request.flag("strict-vnext") {
        if let Err(err) = contract_syntax::parse_strict(&src) {
            let msg = err.to_string();
            let mut out = Outcome::new(
                json!({ "file": target, "ok": false, "errors": 1, "grammar": null, "report": null }),
                msg.clone(),
            );
            out.findings.push(Diagnostic::new(ids::CLI_INTERNAL, msg));
            return out;
        }
    }
    if let Err(errors) = contract::compile_path_source_all(&path, &src, false) {
        let errors: Vec<_> = errors.iter().map(ToString::to_string).collect();
        let count = errors.len();
        let text = errors.join("\n");
        let mut out = Outcome::new(
            json!({ "file": target, "ok": false, "errors": count, "grammar": null, "report": null }),
            text,
        );
        for err in errors {
            out.findings.push(Diagnostic::new(ids::CLI_INTERNAL, err));
        }
        return out;
    }
    Outcome::new(
        json!({ "file": target, "ok": true, "errors": 0, "grammar": null, "report": null }),
        format!("{target}: ok"),
    )
}
