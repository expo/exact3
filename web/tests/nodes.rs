use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}
fn page(app: &Path) -> String {
    let temp = tempfile::tempdir().unwrap();
    let out = temp.path().join("site");
    let result = exact_static_web::build(&exact_static_web::Build {
        app: app.into(),
        out: out.clone(),
        development: false,
        fragment: None,
    });
    assert_eq!(result.exit_code, 0, "{app:?}: {:?}", result.findings);
    std::fs::read_to_string(out.join("index.html")).unwrap()
}

#[test]
fn nodes_vectors_images_and_properties_publish_without_script() {
    let html = page(&root().join("apps/web-fixture/nodes"));
    assert!(!html.contains("<script"));
    assert!(html.contains("<svg"));
    assert!(html.contains("<img"));
    assert!(html.contains("aria-controls=\"target\""));
}

#[test]
fn props_placeholder_publishes_without_script() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::write(
        temp.path().join("app.json"),
        std::fs::read_to_string(root().join("apps/hello/app.json"))
            .unwrap()
            .replace("  \"contractEdition\": \"slate-1\",\n", ""),
    )
    .unwrap();
    std::fs::write(
        temp.path().join("app.contract"),
        "component Props\n  view\n    input placeholder=\"Search\" aria-label=\"Search\"\n",
    )
    .unwrap();
    let html = page(temp.path());
    assert!(html.contains("placeholder=\"Search\""));
    assert!(!html.contains("<script"));
}
