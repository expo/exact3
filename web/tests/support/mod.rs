pub mod core_engine;
use std::path::{Path, PathBuf};

pub fn hello() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/hello")
}

pub fn options(app: &Path, out: &Path) -> exact_static_web::Build {
    exact_static_web::Build {
        app: app.into(),
        out: out.into(),
        development: false,
        fragment: None,
    }
}

pub fn two_copies(temp: &Path) -> Vec<u8> {
    let mut fragments = Vec::new();
    for root in ["left", "right"] {
        let mut build = options(&hello(), &temp.join(root));
        build.fragment = Some(root.into());
        let result = exact_static_web::build(&build);
        assert_eq!(result.exit_code, 0, "{:?}", result.findings);
        fragments.push(std::fs::read_to_string(build.out.join("index.html")).unwrap());
    }
    include_str!("../two-copies.html")
        .replace("{{left}}", &fragments[0])
        .replace("{{right}}", &fragments[1])
        .into_bytes()
}

pub fn counter() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/web-fixture/counter")
}

pub fn counter_site(temp: &Path) -> PathBuf {
    let out = temp.join("counter");
    let result = exact_static_web::build(&options(&counter(), &out));
    assert_eq!(result.exit_code, 0, "counter build: {:?}", result.findings);
    out
}

pub fn variant(temp: &Path) -> PathBuf {
    let app = temp.join("variant-app");
    std::fs::create_dir(&app).unwrap();
    for file in ["app.json", "app.contract", "counter.contract", "slice.toml"] {
        let source = std::fs::read_to_string(counter().join(file)).unwrap();
        let source = if file == "counter.contract" {
            source
                .replace("count = 0", "count = 4")
                .replace("count + 1", "count + 3")
                .replace("  view", "  action unused\n    focus(\"unused\")\n  view")
        } else if file == "slice.toml" {
            source
                .replace("[\"0\"]", "[\"4\"]")
                .replace("[\"1\"]", "[\"7\"]")
                .replace("[\"2\"]", "[\"10\"]")
        } else {
            source
        };
        std::fs::write(app.join(file), source).unwrap();
    }
    app
}

pub fn nested(temp: &Path) -> PathBuf {
    std::fs::create_dir_all(temp).unwrap();
    let app = variant(temp);
    let path = app.join("counter.contract");
    let source = std::fs::read_to_string(&path)
        .unwrap()
        .replace("  view", "  action outer\n    count = count + 100\n  view")
        .replace(
            "    column",
            "    column press=outer role=\"button\" testId=\"outer-press\"",
        );
    std::fs::write(path, source).unwrap();
    app
}
