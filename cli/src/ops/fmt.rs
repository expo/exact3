//! `exact fmt`: source-preserving and canonical Option B Contract formatter
//! (`LLP 1209.009` D3, `LLP 1223.003` D2).

use exact_diag::{ids, revision, Applicability, Diagnostic, FileEdit, Fix, Range, Replacement};
use exact_op::{Outcome, Request};
use serde_json::json;

pub fn run(request: &Request) -> Outcome {
    let target = request.target.as_deref().unwrap_or("app.contract");
    let path = request.cwd.join(target);
    let src = match std::fs::read_to_string(&path) {
        Ok(s) => s,
        Err(e) => {
            return Outcome::refused(vec![Diagnostic::new(
                ids::CLI_INTERNAL,
                format!("cannot read `{target}`: {e}"),
            )]);
        }
    };
    let canonical = request.flag("canonical");
    let formatted = if let Some(slate_res) = contract::format_if_slate(&path, &src) {
        slate_res.map_err(|err| contract_syntax::SyntaxError {
            id: "slate-fmt",
            message: err.message,
            span: err.span,
        })
    } else if canonical {
        contract_syntax::fmt::format_canonical(&src)
    } else {
        contract_syntax::fmt::format(&src)
    };
    let formatted = match formatted {
        Ok(out) => out,
        Err(err) => {
            let mut diag =
                Diagnostic::new(ids::CHECK_FINDING, format!("[{}] {}", err.id, err.message))
                    .actual(format!("[{}]", err.id))
                    .fix(Fix::command(
                        "Explain `check.finding`",
                        Applicability::None,
                        ["exact", "explain", ids::CHECK_FINDING.name],
                    ));
            if let Some((start, end)) = contract::edits::span_byte_range(&src, err.span) {
                diag = diag.range(Range::in_text(target, &src, start, end));
            }
            let mut out = Outcome::new(
                json!({ "file": target, "changed": false, "formatted": null }),
                err.to_string(),
            );
            out.findings.push(diag);
            return out;
        }
    };
    let changed = formatted != src;
    if request.flag("check") {
        let mut out = Outcome::new(
            json!({ "file": target, "changed": changed, "formatted": null }),
            if changed {
                format!("{target}: needs formatting")
            } else {
                format!("{target}: formatted")
            },
        );
        if changed {
            let cmd = if canonical {
                format!("exact fmt --canonical {target}")
            } else {
                format!("exact fmt {target}")
            };
            let diag = Diagnostic::new(
                ids::FMT_UNFORMATTED,
                format!("`{target}` is not formatted; run `{cmd}`"),
            )
            .range(Range::in_text(target, &src, 0, src.len()))
            .fix(Fix::edit(
                format!("Format `{target}`"),
                Applicability::MachineApplicable,
                vec![FileEdit {
                    file: target.to_string(),
                    revision: revision(src.as_bytes()),
                    replacements: vec![Replacement {
                        start: 0,
                        end: src.len(),
                        text: formatted,
                    }],
                }],
            ));
            out.findings.push(diag);
        }
        return out;
    }
    if request.flag("stdout") {
        return Outcome::new(
            json!({ "file": target, "changed": changed, "formatted": formatted }),
            formatted,
        );
    }
    if changed {
        if let Err(e) = std::fs::write(&path, &formatted) {
            return Outcome::refused(vec![Diagnostic::new(
                ids::CLI_INTERNAL,
                format!("cannot write `{target}`: {e}"),
            )]);
        }
    }
    Outcome::new(
        json!({ "file": target, "changed": changed, "formatted": null }),
        if changed {
            format!("formatted {target}")
        } else {
            format!("{target}: unchanged")
        },
    )
}
