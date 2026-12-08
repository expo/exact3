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
