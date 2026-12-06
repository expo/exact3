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
