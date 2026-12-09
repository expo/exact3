//! Reject new package substitute code in runtime and host paths (LLP 1172.008 E12).
use super::CheckReport;
use regex::Regex;
use std::sync::OnceLock;

const RUNTIME_ROOTS: &[&str] =
    &["engine/", "runner/", "apple/", "painted/", "session/", "web/", "host/"];

/// Copied legacy exact2 files that still mention package specifiers; shrinks to empty
/// as exact3 retires legacy module dispatch in Wave 1A (LLP 1172.008 §6, §9).
const LEGACY_SPECIFIER_FILES: &[&str] = &[
    "runner/src/device.rs",
    "runner/src/grants.rs",
    "runner/src/process.rs",
    "runner/src/runner/modules.rs",
    "runner/src/runner/modules/members.rs",
    "runner/src/runner/modules/processes.json",
    "runner/src/runner/modules/processes.rs",
];

struct Rules {
    specifier: Regex,
    simulator: Regex,
}

fn rules() -> &'static Rules {
    static RULES: OnceLock<Rules> = OnceLock::new();
    RULES.get_or_init(|| Rules {
        specifier: Regex::new(r"@exact/[a-z][a-z0-9-]*").unwrap(),
        simulator: Regex::new(
            r"\bAgent(?:Store|Clip|Attestation|AgeRange|Calendar|Contacts|Library)\b",
        )
        .unwrap(),
    })
}

pub(super) fn scan(file: &str, text: &str, report: &mut CheckReport) {
    if !RUNTIME_ROOTS.iter().any(|root| file.starts_with(root)) {
        return;
    }
    let legacy_specifier = LEGACY_SPECIFIER_FILES.contains(&file);
    if !text.contains("Agent") && (legacy_specifier || !text.contains("@exact/")) {
        return;
    }
    let rules = rules();
    for (index, line) in text.lines().enumerate() {
        let hit =
            rules.simulator.is_match(line) || (!legacy_specifier && rules.specifier.is_match(line));
        if hit {
            report.finding(file, index + 1, "package-substitute", "scripts/gate check");
        }
    }
}
