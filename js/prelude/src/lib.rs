//! Forbidden-global build admission for native JS bundles (LLP 1198 D3).
#![forbid(unsafe_code)]

use exact_js_admit::{admit_source, GrantedCapabilities, ModuleOrigin};
use exact_js_api::RuntimeFault;

/// Browser globals intentionally omitted on native runtimes (LLP 1198 D3; LLP 1172.005 E17).
pub const FORBIDDEN_GLOBALS: [&str; 4] = ["window", "navigator", "document", "self"];

/// Static build-time check for unguarded forbidden browser globals.
/// Accepts guarded feature checks (`typeof window !== "undefined"`) and refuses unguarded
/// reads by name using `exact_js_admit`'s full ECMAScript lexer and admission pass so
/// backslash-escaped quotes, template literals, comments, and Unicode escapes cannot bypass it.
pub fn check_forbidden_globals(source: &str) -> Result<(), RuntimeFault> {
    let report = admit_source(
        source,
        ModuleOrigin::AppAuthored,
        GrantedCapabilities {
            clock: true,
            timers: true,
            crypto_random: true,
        },
    );
    for finding in &report.findings {
        if FORBIDDEN_GLOBALS.contains(&finding.symbol.as_str()) {
            return Err(RuntimeFault::ForbiddenGlobal {
                name: finding.symbol.clone(),
            });
        }
        // Fail closed if lexing itself aborted (e.g. malformed escape or unterminated literal)
        // so a syntax anomaly earlier in the file cannot hide a later forbidden global.
        if finding.reason.contains("unknown syntax build-refused")
            || finding.reason.contains("malformed")
            || finding.reason.contains("unterminated")
        {
            return Err(RuntimeFault::ForbiddenGlobal {
                name: finding.symbol.clone(),
            });
        }
    }
    Ok(())
}
