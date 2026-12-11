//! Seeded admission checks for `exact-js-prelude` (LLP 1198 D3; LLP 1177.010 W1).

use exact_js_api::RuntimeFault;
use exact_js_prelude::check_forbidden_globals;

#[test]
fn seeded_forbidden_globals_refuse_unguarded_and_allow_guarded() {
    assert!(check_forbidden_globals(
        r#"export const env = () => typeof window !== "undefined" ? "web" : "native";"#
    )
    .is_ok());
    assert!(check_forbidden_globals(
        r#"export const ok = (x) => ({ window: x.document, label: "navigator" });"#
    )
    .is_ok());
    for global in ["window", "navigator", "document", "self"] {
        let src = format!("export const leak = () => {global}.x;");
        assert!(
            matches!(
                check_forbidden_globals(&src),
                Err(RuntimeFault::ForbiddenGlobal { ref name }) if name == global
            ),
            "expected ForbiddenGlobal({global})"
        );
    }
}

#[test]
fn seeded_escaped_quotes_templates_and_comments_cannot_bypass_forbidden_globals() {
    let bypasses = [
        (
            r#"const s = "\""; export function run() { return window; }"#,
            "window",
        ),
        (
            r#"const s = '\''; export function run() { return document; }"#,
            "document",
        ),
        (
            r#"const s = "a\"b\""; export function run() { return navigator; }"#,
            "navigator",
        ),
        (r#"const s = `${self}`;"#, "self"),
        (
            r#"/* ok */ export function run() { return window; }"#,
            "window",
        ),
        (
            "const s = \"//\"; export function run() { return window; }",
            "window",
        ),
        (r#"export function run() { return \u0077indow; }"#, "window"),
    ];
    for (src, expected) in bypasses {
        assert!(
            matches!(
                check_forbidden_globals(src),
                Err(RuntimeFault::ForbiddenGlobal { ref name }) if name == expected
            ),
            "expected ForbiddenGlobal({expected}) for: {src}"
        );
    }

    // Legitimate occurrences inside strings, template text, and comments remain admitted.
    for ok in [
        r#"const s = "window \"document\" navigator self"; export const n = 1;"#,
        r#"const s = 'window \'document\''; export const n = 1;"#,
        r#"const s = `window ${1 + 2} document`; export const n = 1;"#,
        "/* window document navigator self */\n// window\nexport const n = 1;",
    ] {
        assert!(
            check_forbidden_globals(ok).is_ok(),
            "unexpected refusal for safe source: {ok}"
        );
    }
}
