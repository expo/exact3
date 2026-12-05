//! `exact fmt`: source-preserving Contract formatter (LLP 1209.009 D3).

use exact_diag::{ids, Diagnostic};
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
    let formatted = match contract_syntax::fmt::format(&src) {
        Ok(out) => out,
        Err(err) => {
            let mut out = Outcome::new(
                json!({ "file": target, "changed": false, "formatted": null }),
                err.to_string(),
            );
            out.findings
                .push(Diagnostic::new(ids::CLI_INTERNAL, err.to_string()));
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
            out.findings.push(Diagnostic::new(
                ids::CLI_INTERNAL,
                format!("`{target}` is not formatted; run `exact fmt {target}`"),
            ));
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
