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
            cold: Default::default(),
            rebind_controls: false,
            shape_bytes: 0,
            activation: 0..script.len(),
            view: start + "const view=".len()..start + definition.len(),
            edits: Vec::new(),
            sites: BTreeMap::new(),
            visible: Vec::new(),
            covered: false,
            pattern_shell: false,
            early_controls: false,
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

#[test]
fn seeded_continuation_template_refuses_missing_or_duplicate_points() {
    let point = "routeInput(destination,owner);";
    assert!(Edit::template(0, point, point, "elsewhere();").is_ok());
    for seed in [String::new(), point.repeat(2)] {
        let error = Edit::template(0, &seed, point, "elsewhere();")
            .err()
            .unwrap();
        assert!(error.contains(point));
    }
}

#[test]
fn seeded_region_loader_refuses_missing_and_duplicate_hooks() {
    for (press, single) in [(false, false), (true, false), (true, true)] {
        for redirects in [false, true] {
            let template = if press { PRESS_LOADER } else { LOADER };
            let single = single && !redirects;
            let source = loader_template(template, true, press, single, redirects);
            let author_text = "/*region.kernel*//*region.data*//*region.redirects*//*region.hints*//*region.source*/";
            let source_row = (press && !single).then_some("0");
            assert!(loader_from(
                &source,
                "/kernel.js",
                author_text,
                "",
                source_row,
                redirects
            )
            .unwrap()
            .contains(author_text));
            for marker in ["/*region.kernel*/", "/*region.data*/"]
                .into_iter()
                .chain(source_row.map(|_| "/*region.source*/"))
                .chain(
                    redirects
                        .then_some(["/*region.redirects*/", "/*region.hints*/"])
                        .into_iter()
                        .flatten(),
                )
            {
                for value in [String::new(), marker.repeat(2)] {
                    assert!(loader_from(
                        &source.replace(marker, &value),
                        "/kernel.js",
                        "",
                        "",
                        source_row,
                        redirects
                    )
                    .is_err());
                }
            }
        }
    }
}
