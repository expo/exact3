#[allow(dead_code)]
#[path = "support/records.rs"]
mod recorded;
#[allow(dead_code)]
mod support;
use std::path::{Path, PathBuf};
fn draft() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/web-fixture/draft")
}
#[test]
fn draft_engine_steps() {
    let mut engine = contract::compile_path(&draft().join("app.contract"))
        .map_err(|e| e.to_string())
        .map(|p| {
            exact_engine_api::host_seams::web_runtime::WebEngine::from_decoded_plan(
                p,
                4,
                exact_engine_api::Viewport {
                    width: 390.0,
                    height: 844.0,
                    font: 17.0,
                },
            )
            .with_app_dir(
                std::path::Path::new(&draft().join("app.contract"))
                    .parent()
                    .unwrap()
                    .to_path_buf(),
            )
        })
        .unwrap();
    let report = exact_engine_slice::run(&mut engine, &draft()).unwrap();
    assert!(report.failures().is_empty(), "{:?}", report.failures());
}
#[test]
fn draft_is_emitted_before_publication() {
    let temp = tempfile::tempdir().unwrap();
    let request = support::options(&draft(), &temp.path().join("site"));
    let result = exact_static_web::build(&request);
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    let html = std::fs::read_to_string(request.out.join("index.html")).unwrap();
    assert!(html.contains("<input"));
    let script = recorded::inline_scripts(&html);
    check_bytes(html.as_bytes(), script.as_bytes());
}

fn check_bytes(html: &[u8], script: &[u8]) {
    use std::io::Write;
    let ratchets: toml::Value = recorded::ratchets();
    for (name, bytes) in [("raw", html), ("script", script)] {
        let mut compressed = Vec::new();
        brotli::CompressorWriter::new(&mut compressed, 4096, 11, 22)
            .write_all(bytes)
            .unwrap();
        let key = if name == "raw" {
            "brotli"
        } else {
            "script_brotli"
        };
        for (key, count) in [(name, bytes.len()), (key, compressed.len())] {
            assert!(
                count <= ratchets["draft"][key].as_integer().unwrap() as usize,
                "draft.{key} = {count}: growth needs a recorded exception"
            );
        }
    }
}
#[test]
fn seeded_draft_byte_growth() {
    let r: toml::Value = recorded::ratchets();
    check_bytes(b"", b"");
    for key in ["raw", "script"] {
        let bytes = vec![b' '; r["draft"][key].as_integer().unwrap() as usize + 1];
        let failure = std::panic::catch_unwind(|| {
            if key == "raw" {
                check_bytes(&bytes, b"");
            } else {
                check_bytes(b"", &bytes);
            }
        });
        assert!(failure.is_err(), "{key}: byte growth passed");
    }
}
