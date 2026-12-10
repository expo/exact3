use exact_diag::{catalog, ids, Applicability, Class, Diagnostic, Fix, Id, Severity};
use exact_op::{Outcome, Request};
use exact_toolchain::Refusal;
use std::path::PathBuf;

const OLD_HEAD: Id = Id {
    name: "toolchain.head-old",
    class: Class::Finding,
    severity: Severity::Error,
    title: "The signed head is older than three days",
};

pub fn run(request: &Request) -> Outcome {
    let unset = "set EXACT_TOOLCHAIN_ORIGIN to an HTTPS URL, or run \
                 exact-bootstrap APP DIRECTORY CACHE --airgapped-origin -- update [--check]";
    let check = request.flag("check");
    let releases = request.flag("releases");
    let all_pages = request.flag("all-pages");
    let trust_root_arg = request.path("trust-root");
    if all_pages && !releases {
        return Outcome::refused(vec![Diagnostic::new(
            ids::CLI_UNEXPECTED_ARGUMENT,
            "--all-pages requires --releases",
        )
        .lost("No catalog or pin was checked.")
        .fix(Fix::command(
            "Pass --check --releases --all-pages",
            Applicability::None,
            ["exact", "update", "--check", "--releases", "--all-pages"],
        ))]);
    }
    if trust_root_arg.is_some() && !releases {
        return Outcome::refused(vec![Diagnostic::new(
            ids::CLI_UNEXPECTED_ARGUMENT,
            "--trust-root requires --releases",
        )
        .lost("No catalog or pin was checked.")
        .fix(Fix::command(
            "Pass --check --releases --trust-root <path>",
            Applicability::None,
            ["exact", "update", "--check", "--releases"],
        ))]);
    }
    if releases {
        if !check {
            return Outcome::refused(vec![Diagnostic::new(
                ids::CLI_MISSING_ARGUMENT,
                "--releases is read-only and requires --check",
            )
            .lost("No catalog was read and app.json was not changed.")
            .fix(Fix::command(
                "List verified releases read-only",
                Applicability::None,
                ["exact", "update", "--check", "--releases", "--json"],
            ))]);
        }
        let anchor = trust_root_arg
            .or_else(|| {
                std::env::var_os("EXACT_TOOLCHAIN_TRUST_ROOT")
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from)
            })
            .unwrap_or_else(|| request.cwd.clone());
        let result = std::env::var_os("EXACT_TOOLCHAIN_ORIGIN")
            .filter(|origin| !origin.is_empty())
            .map(PathBuf::from)
            .ok_or_else(|| Refusal::new("toolchain.offline", unset))
            .and_then(|origin| {
                exact_toolchain::catalog::list_releases(&origin, &anchor, all_pages, false)
            });
        return match result {
            Ok(catalog) => Outcome::new(serde_json::json!(catalog), catalog.text()),
            Err(error) => Outcome::refused(vec![finding(error)]),
        };
    }
    let result = std::env::var_os("EXACT_TOOLCHAIN_ORIGIN")
        .filter(|origin| !origin.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| Refusal::new("toolchain.offline", unset))
        .and_then(|origin| exact_toolchain::update(&request.cwd, &origin, check));
    match result {
        Ok(update) => {
            let mut outcome = Outcome::new(serde_json::json!(update), update.text());
            if check && update.head_age_warning {
                let mut age = Diagnostic::new(
                    OLD_HEAD,
                    "Confirm the current head with the release operator.",
                )
                .lost("The toolchain pin is unchanged.")
                .fix(Fix::command(
                    "Recheck after confirming the current head",
                    Applicability::None,
                    ["exact", "update", "--check"],
                ));
                age.doc = "LLP 1172.025.001".into();
                outcome.findings.push(age);
            }
            outcome
        }
        Err(error) => Outcome::refused(vec![finding(error)]),
    }
}

fn finding(error: Refusal) -> Diagnostic {
    let diagnostic = if let Some(entry) = catalog::find(error.code) {
        let own = error.remedy.iter().map(|remedy| format!("; {remedy}"));
        let said = own.fold(error.reason.clone(), |said, own| said + &own);
        Diagnostic::new(entry.id, said)
    } else {
        Diagnostic::new(ids::CLI_INTERNAL, error.to_string()).actual(error.code)
    };
    diagnostic
        .lost(match error.code {
            "toolchain.durability-uncertain" => {
                "The new pin is visible. Its survival across a restart is uncertain."
            }
            "toolchain.app-cleanup-pending" => {
                "Nothing: app.json holds the pin named above, durably; the next update removes the displaced copy and the exchange record."
            }
            "toolchain.app-saved" => {
                "Nothing was discarded: app.json and the saved file named above are both kept, and app.json may hold the new pin."
            }
            _ => "The toolchain pin is unchanged.",
        })
        .fix(Fix::command(
            "Check the origin after repairing the reported input",
            Applicability::None,
            ["exact", "update", "--check"],
        ))
}
