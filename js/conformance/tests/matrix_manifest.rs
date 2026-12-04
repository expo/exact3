use exact_js_conformance::{compile_and_eval_ibex_json, load_matrix};
use std::path::Path;

#[test]
fn matrix_manifest_declares_all_15_sdk_bundles_and_traces() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let matrix = load_matrix(&root.join("matrix.toml")).expect("load matrix.toml");
    assert_eq!(matrix.bundle.len(), 15, "expected 15 pinned SDK bundles");
    for entry in &matrix.bundle {
        assert_eq!(entry.sha256.len(), 64, "{}: sha256 length", entry.name);
        let trace = root.join("traces").join(format!("{}.jsonl", entry.name));
        assert!(trace.is_file(), "missing trace {}", trace.display());
    }
}

#[test]
fn ibex3_hardened_profile_runs_smoke_and_refuses_eval() {
    let out = compile_and_eval_ibex_json("JSON.stringify({ n: 2 })").expect("eval json");
    assert_eq!(out, r#"{"n":2}"#);
    assert!(
        compile_and_eval_ibex_json("eval('1 + 1')").is_err(),
        "hardened ibex3 must refuse eval()"
    );
}
