use exact_static_web::{build, Build};

#[test]
fn emitter_collects_four_refusals_across_arms_and_statements() {
    let temp = tempfile::tempdir().unwrap();
    let out = temp.path().join("site");
    let result = build(&Build {
        app: std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/web-fixture/refusals"),
        out: out.clone(),
        development: true,
        fragment: None,
    });
    assert_eq!(result.findings.len(), 4, "{:?}", result.findings);
    for needle in ["symbol", "id reference", "Command", "Sin"] {
        assert!(
            result.findings.iter().any(|d| d.message.contains(needle)),
            "{needle}: {:?}",
            result.findings
        );
    }
    assert!(
        result.findings.iter().all(|d| d.range.is_some()),
        "{:?}",
        result.findings
    );
    assert!(!out.exists());
}
