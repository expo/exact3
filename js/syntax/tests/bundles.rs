use exact_js_syntax::{analyze, Mode, Options};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::path::PathBuf;

#[derive(Deserialize)]
struct Matrix {
    bundle: Vec<Bundle>,
}
#[derive(Deserialize)]
struct Bundle {
    name: String,
    sha256: String,
    required_units: Option<u32>,
    eval_sites: Option<usize>,
    #[serde(default)]
    refusals: Vec<String>,
}

#[test]
#[ignore = "Requires the pinned Rolldown bundles from js/conformance/matrix.toml"]
fn pinned_sdk_admission() {
    let dir = PathBuf::from(
        std::env::var_os("S2_BUNDLES").expect("set S2_BUNDLES to the bundle output directory"),
    );
    let matrix: Matrix = toml::from_str(include_str!("../../conformance/matrix.toml")).unwrap();
    for row in matrix.bundle {
        let path = dir.join(format!("{}.mjs", row.name));
        let src = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            format!("{:x}", Sha256::digest(src.as_bytes())),
            row.sha256,
            "{} changed",
            row.name
        );
        match analyze(&src, Mode::Module, &Options::default()) {
            Ok(r) => {
                assert_eq!(Some(r.required_units), row.required_units, "{}", row.name);
                assert_eq!(Some(r.eval_sites.len()), row.eval_sites, "{}", row.name);
                assert!(row.refusals.is_empty());
            }
            Err(errors) => {
                let found: Vec<_> = errors
                    .iter()
                    .map(|e| format!("{} {}..{}", e.code, e.start_offset, e.end_offset))
                    .collect();
                assert_eq!(found, row.refusals, "{}", row.name);
                assert!(row.required_units.is_none());
            }
        }
    }
}
