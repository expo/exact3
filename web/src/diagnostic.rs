use exact_diag::{Applicability, Class, Diagnostic, Fix, Id, Severity};

// These rows await admission to the shared diagnostic catalogue (LLP 1172.025 A5).
pub(crate) const STATIC: Id = Id {
    name: "web.static-required",
    class: Class::Finding,
    severity: Severity::Error,
    title: "The route needs an active region",
};
pub(crate) const REGION_FALLBACK: Id = Id {
    name: "web.region-fallback",
    class: Class::Finding,
    severity: Severity::Warning,
    title: "The full route session is published",
};
pub(crate) const REPEATED: Id = Id {
    name: "web.repeated-active-site",
    class: Class::Finding,
    severity: Severity::Error,
    title: "An active plan site needs separate instances",
};
pub(crate) const CREDENTIAL_ADDRESS: Id = Id {
    name: "web.credential-in-address",
    class: Class::Finding,
    severity: Severity::Error,
    title: "A credential value can reach an address",
};
pub(crate) const INPUT: Id = Id {
    name: "web.input-invalid",
    class: Class::Finding,
    severity: Severity::Error,
    title: "The static build input is invalid",
};
pub(crate) const URL_CONTINUITY: Id = Id {
    name: "web.url-continuity",
    class: Class::Finding,
    severity: Severity::Error,
    title: "A previously published static URL was removed without a redirect",
};
pub(crate) const IO: Id = Id {
    name: "web.environment",
    class: Class::Environment,
    severity: Severity::Error,
    title: "The static build cannot finish",
};
pub(crate) const USAGE: Id = Id {
    name: "web.usage",
    class: Class::Usage,
    severity: Severity::Error,
    title: "The static operation needs different arguments",
};

pub(crate) fn refusal(id: Id, message: impl Into<String>, fix: impl Into<String>) -> Diagnostic {
    let mut d = Diagnostic::new(id, message)
        .lost("No site is published.")
        .host_fact(
            "web",
            "This emitter supports static elements, declared URL/resource snapshots, document links, scalar action parameters, text input and declared asynchronous list resources.",
        )
        .fix(Fix::command(
            fix,
            Applicability::None,
            ["exact", "--static-web", "build", "APP", "--out", "DIRECTORY"],
        ));
    d.doc = "web/README.md#refusals".into();
    d
}

pub(crate) fn compiler_refusal(
    error: contract::CompileError,
    entry: &std::path::Path,
    app: &std::path::Path,
) -> Diagnostic {
    let file = error.file.as_deref().unwrap_or(entry);
    let name = file.strip_prefix(app).unwrap_or(file).to_string_lossy();
    if error.pass == "app" {
        let (pointer, remedy) = error
            .message
            .strip_prefix('/')
            .and_then(|_| error.message.split_once(": "))
            .map_or((None, error.message.as_str()), |(pointer, remedy)| {
                (Some(pointer.into()), remedy)
            });
        let mut diagnostic = refusal(INPUT, &error.message, remedy);
        diagnostic.id = error.id;
        diagnostic.actual = pointer;
        let text = std::fs::read_to_string(file).unwrap_or_default();
        diagnostic.range = Some(exact_diag::Range::in_text(name, &text, 0, text.len()));
        return diagnostic;
    }
    let mut diagnostic = refusal(
        INPUT,
        error.message,
        "Repair the Contract source at the compiler's range",
    );
    if error.id == "contract-module-target-unsupported" {
        diagnostic.id = error.id;
    }
    if let Ok(text) = std::fs::read_to_string(file) {
        let start = text
            .split_inclusive('\n')
            .take(error.span.line.saturating_sub(1) as usize)
            .map(str::len)
            .sum::<usize>();
        diagnostic.range = Some(exact_diag::Range::in_text(
            name,
            &text,
            start + error.span.col.saturating_sub(1) as usize,
            start + error.span.end_col.saturating_sub(1) as usize,
        ));
    }
    diagnostic
}

pub fn usage(message: impl Into<String>) -> exact_op::Envelope {
    exact_op::Envelope::new(
        None,
        exact_op::Outcome::refused(vec![refusal(
            USAGE,
            message,
            "Use build APP --out NEW_DIRECTORY [--dev] [--fragment ID] [--previous DIRECTORY] [--agent-manifest] [--json]",
        )]),
        exact_op::Receipt {
            tool: "exact-static-web".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            argv: Vec::new(),
            input: serde_json::Value::Null,
            elapsed_ms: 0,
        },
        false,
    )
}
