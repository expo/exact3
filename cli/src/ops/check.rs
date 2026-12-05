//! `exact check`: save-time Contract parser/lowering diagnostics and P15 editor grammar
//! generation (LLP 1209.009 D3, LLP 1035.005.003).

use exact_diag::{ids, Diagnostic};
use exact_op::{Outcome, Request};
use serde_json::{json, Value};

pub fn run(request: &Request) -> Outcome {
    if request.flag("grammar-textmate") {
        let grammar = contract_lower::editor_grammar::generate_textmate_grammar();
        let text = serde_json::to_string_pretty(&grammar).unwrap_or_default();
        return Outcome::new(
            json!({ "file": null, "ok": true, "errors": 0, "grammar": grammar }),
            text,
        );
    }
    if request.flag("grammar-treesitter") {
        let grammar = contract_lower::editor_grammar::generate_treesitter_grammar();
        return Outcome::new(
            json!({ "file": null, "ok": true, "errors": 0, "grammar": Value::String(grammar.clone()) }),
            grammar,
        );
    }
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
    if let Err(errors) = contract_lower::editor_grammar::check_source(&src, path.parent()) {
        let count = errors.len();
        let text = errors.join("\n");
        let mut out = Outcome::new(
            json!({ "file": target, "ok": false, "errors": count, "grammar": null }),
            text,
        );
        for err in errors {
            out.findings.push(Diagnostic::new(ids::CLI_INTERNAL, err));
        }
        return out;
    }
    Outcome::new(
        json!({ "file": target, "ok": true, "errors": 0, "grammar": null }),
        format!("{target}: ok"),
    )
}
