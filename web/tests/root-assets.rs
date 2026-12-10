use std::path::{Path, PathBuf};
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}
fn fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::copy(
        root().join("apps/hello/app.json"),
        dir.path().join("app.json"),
    )
    .unwrap();
    std::fs::write(dir.path().join("app.contract"),"component Asset\n  view\n    image \"assets/picture.svg\" alt=\"Picture\" width=16 height=16\n").unwrap();
    std::fs::create_dir(dir.path().join("assets")).unwrap();
    std::fs::write(dir.path().join("assets/picture.svg"),b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"16\" height=\"16\"><rect width=\"16\" height=\"16\" fill=\"red\"/></svg>").unwrap();
    dir
}
fn build(app: &Path, out: &Path) -> exact_op::Envelope {
    exact_static_web::build(&exact_static_web::Build {
        app: app.into(),
        out: out.into(),
        development: false,
        fragment: None,
    })
}
fn published_asset(out: &Path, stem: &str, ext: &str) -> PathBuf {
    let dir = out.join("assets");
    let prefix = format!("{stem}.");
    let suffix = format!(".{ext}");
    let mut matches: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| {
            p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                n.starts_with(&prefix)
                    && n.ends_with(&suffix)
                    && n.len() == prefix.len() + 12 + suffix.len()
            })
        })
        .collect();
    assert_eq!(
        matches.len(),
        1,
        "expected 1 content-hashed {stem}.<12hex>.{ext} in {}",
        dir.display()
    );
    matches.pop().unwrap()
}
fn identical(app: &Path, out: &Path) -> bool {
    std::fs::read(app.join("assets/picture.svg")).unwrap()
        == std::fs::read(published_asset(out, "picture", "svg")).unwrap()
}
#[test]
fn local_assets_keep_their_bytes_and_build_identity() {
    let dir = fixture();
    let out = dir.path().join("first");
    let first = build(dir.path(), &out);
    assert_eq!(first.exit_code, 0, "{:?}", first.findings);
    let first_asset = published_asset(&out, "picture", "svg");
    assert!(identical(dir.path(), &out));
    std::fs::write(&first_asset, b"wrong published bytes").unwrap();
    assert!(
        !identical(dir.path(), &out),
        "a changed asset must fail the same closure check"
    );
    let changed = std::fs::read_to_string(dir.path().join("assets/picture.svg"))
        .unwrap()
        .replace("red", "blue");
    std::fs::write(dir.path().join("assets/picture.svg"), changed).unwrap();
    let out = dir.path().join("second");
    let second = build(dir.path(), &out);
    assert_eq!(second.exit_code, 0);
    let second_asset = published_asset(&out, "picture", "svg");
    assert_ne!(
        first_asset.file_name(),
        second_asset.file_name(),
        "changing asset bytes must rotate its content-hashed filename"
    );
    assert!(identical(dir.path(), &out));
    assert_ne!(
        first.receipt.input["inputs_sha256"],
        second.receipt.input["inputs_sha256"]
    );
    std::fs::remove_file(dir.path().join("assets/picture.svg")).unwrap();
    let out = dir.path().join("missing");
    let missing = build(dir.path(), &out);
    assert_ne!(missing.exit_code, 0);
    assert!(
        missing.findings[0].message.contains("assets/picture.svg"),
        "{:?}",
        missing.findings
    );
    assert!(!out.exists());
}
#[test]
#[cfg(unix)]
fn seeded_asset_symlink_cannot_publish_bytes_outside_the_app() {
    let dir = fixture();
    let other = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(
        other.path(),
        std::fs::read(dir.path().join("assets/picture.svg")).unwrap(),
    )
    .unwrap();
    std::fs::remove_file(dir.path().join("assets/picture.svg")).unwrap();
    std::os::unix::fs::symlink(other.path(), dir.path().join("assets/picture.svg")).unwrap();
    let out = dir.path().join("site");
    let refused = build(dir.path(), &out);
    assert_ne!(refused.exit_code, 0);
    assert!(
        refused.findings[0].message.contains("escapes the app"),
        "{:?}",
        refused.findings
    );
    assert!(!out.exists());
}

#[test]
fn local_asset_urls_reach_the_published_file_from_nested_routes() {
    let dir = fixture();
    std::fs::write(dir.path().join("app.contract"), "routes nav\n  home \"/\" render=build\n  item \"/items/:id\" render=request\n  notfound render=build\ncomponent Asset\n  state count = 0\n  action add\n    count = count + 1\n  action follow(url: string)\n    nav = go(nav, url)\n  view\n    column navigationKey=`${top(nav).id}` navigate=follow\n      image \"assets/picture.svg\" alt=\"Picture\" width=16 height=16\n      text `${count}`\n      button press=add\n        text \"Add\"\n").unwrap();
    let out = dir.path().join("site");
    let built = build(dir.path(), &out);
    assert_eq!(built.exit_code, 0, "{:?}", built.findings);
    let published = published_asset(&out, "picture", "svg");
    let expected_url = format!(
        "/assets/{}",
        published.file_name().unwrap().to_str().unwrap()
    );
    let html = std::fs::read_to_string(out.join("index.html")).unwrap();
    let reaches_file = |html: &str| {
        let src = html
            .split("src=\"")
            .nth(1)
            .unwrap()
            .split('"')
            .next()
            .unwrap();
        url::Url::parse("https://example.test/items/one")
            .unwrap()
            .join(src)
            .unwrap()
            .path()
            == expected_url
    };
    assert!(
        reaches_file(&html),
        "nested route must request the published asset {expected_url}"
    );
    let template = if let Some(regions) = built.result.get("regions") {
        let path = regions["templates"]["home"]
            .as_str()
            .expect("home template address");
        std::fs::read_to_string(out.join(path.trim_start_matches('/'))).unwrap()
    } else {
        html.clone()
    };
    assert!(
        template.contains(&format!("src:\"{expected_url}\"")),
        "live templates use the same publication address {expected_url}"
    );
    let seed = html.replace(&expected_url, expected_url.trim_start_matches('/'));
    assert!(
        !reaches_file(&seed),
        "a relative-asset seed must fail the same URL check"
    );
}
