//! `exact edit`: lossless structural CST inspection and editing by stable node address
//! (`LLP 1217.000` D6).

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
    let cst = contract_syntax::cst::parse_cst(&src);
    if request.flag("list-addrs") || request.string("addr").is_none() {
        let addresses = cst.addresses();
        let text = addresses.join("\n");
        return Outcome::new(
            json!({
                "file": target,
                "addresses": addresses,
                "changed": false,
                "text": null,
            }),
            text,
        );
    }

    let addr = request.string("addr").unwrap_or_default();
    let edited = if request.flag("delete") {
        cst.delete_at(addr)
    } else if let Some(replacement) = request.string("replace") {
        cst.replace_at(addr, replacement)
    } else {
        return Outcome::refused(vec![Diagnostic::new(
            ids::CLI_INTERNAL,
            "pass `--replace <text>` or `--delete` together with `--addr <address>`",
        )]);
    };

    let updated = match edited {
        Ok(text) => text,
        Err(err) => {
            return Outcome::refused(vec![Diagnostic::new(
                ids::CLI_INTERNAL,
                format!("CST edit at `{addr}` failed: {err}"),
            )]);
        }
    };

    if let Err(err) = contract_syntax::parse(&updated) {
        return Outcome::refused(vec![Diagnostic::new(
            ids::CLI_INTERNAL,
            format!("edited `{target}` failed to parse cleanly: {err}"),
        )]);
    }

    let changed = updated != src;
    let dry_run = request.flag("dry-run");
    if changed && !dry_run {
        if let Err(e) = std::fs::write(&path, &updated) {
            return Outcome::refused(vec![Diagnostic::new(
                ids::CLI_INTERNAL,
                format!("cannot write `{target}`: {e}"),
            )]);
        }
    }

    Outcome::new(
        json!({
            "file": target,
            "addresses": [addr],
            "changed": changed,
            "text": if dry_run { Some(updated.clone()) } else { None },
        }),
        if dry_run {
            updated
        } else if changed {
            format!("edited {target} at {addr}")
        } else {
            format!("{target}: unchanged")
        },
    )
}
