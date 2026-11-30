use super::*;

#[test]
fn seeded_final_continuation_checks_omitted_identifiers() {
    let definition = "const view=()=>[]";
    for (snippet, helper) in [
        ("deliver?.();", Some("deliver")),
        ("const f=deliver;f();", Some("deliver")),
        ("const f=`before${deliver}after`;", Some("deliver")),
        ("routeGates();", Some("routeGates")),
        ("release();", Some("release")),
        ("schedule();", Some("schedule")),
        ("send();", Some("send")),
        ("/* deliver(); */ // routeGates();\n", None),
        ("const text='deliver(';const re=/deliver/;", None),
        ("const f=carried.deliver;const g=carried?.deliver;", None),
        ("function routePop(){const release=()=>{};release();}", None),
        (
            "function routePop(){const release=()=>{};release();}release();",
            Some("release"),
        ),
    ] {
        let start = crate::expr::SCRIPT_START.len();
        let script = format!(
            "{}{definition};{snippet}{}",
            crate::expr::SCRIPT_START,
            "})();</script>"
        );
        let document = Document {
            shape_bytes: 0,
            activation: 0..script.len(),
            view: start + "const view=".len()..start + definition.len(),
            edits: Vec::new(),
            sites: BTreeMap::new(),
            covered: false,
            pattern_shell: false,
            control_activation: "",
        };
        let result = continuation(
            &script,
            &document,
            definition,
            "",
            Handoff {
                literal_build: false,
                redirects: false,
                timers: false,
                covering: false,
                keep_covering: false,
            },
            true,
        );
        if let Some(helper) = helper {
            let diagnostic = result.expect_err(snippet);
            assert!(
                diagnostic.contains(&format!("omitted {helper};")),
                "{diagnostic}"
            );
            println!("final continuation refuses {snippet}");
        } else {
            assert!(result.is_ok(), "{snippet}: {result:?}");
        }
    }
}
