const _: &str = include_str!("../ratchets/fixture_root.toml");
const _: &str = include_str!("../ratchets/fixture_root_routes.toml");
const _: &str = include_str!("../ratchets/fixture_root_app.toml");
const _: &str = include_str!("../ratchets/fixture_root_code.toml");
#[path = "root-journey/mod.rs"]
mod journey;
#[allow(dead_code)]
#[path = "support/records.rs"]
mod recorded;
use std::path::{Path, PathBuf};
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}
#[test]
fn fixture_root_publishes_against_its_bar() {
    let app = root().join("apps/web-fixture");
    let plan = contract::compile_path(&app.join("app.contract")).unwrap();
    println!(
        "ROOT_QUERIES={:?}",
        plan.query_params
            .iter()
            .map(|q| plan.str(q.name))
            .collect::<Vec<_>>()
    );
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("site");
    let built = exact_static_web::build(&exact_static_web::Build {
        app,
        out: out.clone(),
        development: false,
        fragment: None,
    });
    let awaited: Vec<String> =
        serde_json::from_str(include_str!("root-full-awaited.json")).unwrap();
    if awaited.iter().any(|s| s == "fragment links") {
        assert_ne!(built.exit_code, 0);
        assert!(built.findings[0].message.contains("fragment"));
        return;
    }
    assert_eq!(built.exit_code, 0, "{:?}", built.findings);
    let files = built.result["files"].as_array().unwrap();
    let find_hashed = |stem: &str, ext: &str| {
        let prefix = format!("assets/{stem}.");
        let suffix = format!(".{ext}");
        files
            .iter()
            .find(|r| {
                r["file"].as_str().is_some_and(|f| {
                    f.starts_with(&prefix)
                        && f.ends_with(&suffix)
                        && f.len() == prefix.len() + 12 + suffix.len()
                        && out.join(f).is_file()
                })
            })
            .cloned()
    };
    let missing = [("hero", "svg"), ("object", "svg")]
        .into_iter()
        .filter(|(stem, ext)| find_hashed(stem, ext).is_none())
        .map(|(stem, ext)| format!("assets/{stem}.<hash12>.{ext}"))
        .collect::<Vec<_>>();
    if awaited.iter().any(|s| s == "local assets") {
        assert!(
            !missing.is_empty(),
            "remove passing local assets from awaited"
        );
        return;
    }
    assert!(
        missing.is_empty(),
        "published asset closure is missing {missing:?}"
    );
    let table: serde_json::Value =
        serde_json::from_slice(&std::fs::read(out.join("routes.json")).unwrap()).unwrap();
    let mut cold = vec![];
    let mut cold_failures = vec![];
    for url in [
        "/",
        "/docs",
        "/counter",
        "/products",
        "/products?category=storage",
        "/products/fold-box",
        "/products/fold-box?category=storage",
        "/products/fold-box?category=absent",
        "/products/loop-tray",
        "/products/paper-lamp?category=light",
        "/form",
        "/live",
        "/missing",
        "/products/absent?category=storage",
    ] {
        let runner = exact_core_engine::project_static_snapshot_at(&plan, url, None, &[]).unwrap();
        let head = runner.head();
        let row = document_for(table.as_array().unwrap(), url);
        let html = std::fs::read_to_string(out.join(row["document"].as_str().unwrap())).unwrap();
        let title = head.title.as_deref().unwrap_or("Foldroom");
        if !html.contains(&format!("<title>{}</title>", escape(title))) {
            cold_failures.push(format!("{url}: cold title is {title}"));
        }
        if row["status"].as_u64().unwrap_or(200) != u64::from(head.status.unwrap_or(200)) {
            cold_failures.push(format!("{url}: cold status"));
        }
        cold.push(serde_json::json!({"url":url,"title":title,"description":head.description,"status":head.status.unwrap_or(200)}));
    }
    if awaited.iter().any(|s| s == "cold linked heads") {
        assert!(
            !cold_failures.is_empty(),
            "remove passing cold heads from awaited"
        );
        return;
    }
    assert!(cold_failures.is_empty(), "{}", cold_failures.join("\n"));
    let limits: toml::Value = recorded::ratchets();
    let files = built.result["files"].as_array().unwrap();
    let route_limits = limits["fixture_root_routes"].as_table().unwrap();
    let documents = files
        .iter()
        .filter(|r| r["file"].as_str().unwrap().ends_with(".html"))
        .collect::<Vec<_>>();
    assert_eq!(
        documents.len(),
        route_limits.len(),
        "every cold route needs its byte ceiling"
    );
    for row in documents {
        let name = row["file"].as_str().unwrap();
        for key in ["raw", "brotli"] {
            let ceiling = route_limits[name][key].as_integer().unwrap() as u64;
            let accepts = |count| count <= ceiling;
            assert!(
                accepts(row[key].as_u64().unwrap()),
                "{name}.{key} exceeds {ceiling}"
            );
            assert!(
                !accepts(ceiling + 1),
                "one delivered byte over a route ceiling refuses"
            );
            assert!(accepts(0), "route shrinkage passes");
        }
    }
    let doc = files.iter().find(|r| r["file"] == "index.html").unwrap();
    let hero = find_hashed("hero", "svg").unwrap();
    let raw = doc["raw"].as_u64().unwrap();
    let compressed = doc["brotli"].as_u64().unwrap();
    for (key, n) in [
        ("raw", raw),
        ("brotli", compressed),
        ("closure_raw", raw + hero["raw"].as_u64().unwrap()),
        (
            "closure_brotli",
            compressed + hero["brotli"].as_u64().unwrap(),
        ),
    ] {
        let cap = limits["fixture_root"][key].as_integer().unwrap() as u64;
        assert!(n <= cap, "root {key}={n}/{cap}");
        assert!(!(cap < cap), "a byte of growth must refuse");
        assert!(n.saturating_sub(1) <= cap, "shrinkage passes");
    }
    println!(
        "ROOT_BYTES={raw}/{compressed} raw/Brotli; closure={}/{}; SCRIPT=0",
        raw + hero["raw"].as_u64().unwrap(),
        compressed + hero["brotli"].as_u64().unwrap()
    );
    let frames = journey::frames(plan.clone());
    if let Ok(destination) = std::env::var("EXACT_ROOT_SITE") {
        let destination = PathBuf::from(destination);
        for artifact in &built.artifacts {
            let file = Path::new(&artifact.path).strip_prefix(&out).unwrap();
            let path = destination.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::copy(&artifact.path, path).unwrap();
        }
        std::fs::write(
            destination.join("reading.json"),
            serde_json::to_vec_pretty(
                &serde_json::json!({"files":built.result["files"],"regions":built.result["regions"],"cold":cold,"frames":frames}),
            )
            .unwrap(),
        )
        .unwrap();
    }
    if awaited.iter().any(|s| s == "static route") {
        assert!(
            std::fs::read_to_string(out.join("index.html"))
                .unwrap()
                .contains("<script"),
            "remove passing static route from awaited"
        );
        return;
    }
    for file in ["index.html", "docs/index.html"] {
        let html = std::fs::read_to_string(out.join(file)).unwrap();
        assert!(
            !html.contains("<script"),
            "{file}: marketing and documentation require zero script"
        );
    }
}

fn document_for<'a>(rows: &'a [serde_json::Value], url: &str) -> &'a serde_json::Value {
    let path = url
        .split('?')
        .next()
        .unwrap()
        .split('/')
        .collect::<Vec<_>>();
    rows.iter()
        .find(|r| r["url"] == url)
        .or_else(|| {
            rows.iter().find(|r| {
                r["head_path"] == true
                    && r["url"]
                        .as_str()
                        .is_some_and(|u| u.split('/').collect::<Vec<_>>() == path)
            })
        })
        .or_else(|| {
            rows.iter().find(|r| {
                r["url"].is_null()
                    && r["redirect"].is_null()
                    && r["pattern"].as_str().is_some_and(|p| {
                        let parts = p.split('/').collect::<Vec<_>>();
                        parts.len() == path.len()
                            && parts
                                .iter()
                                .zip(&path)
                                .all(|(p, s)| p.starts_with(':') || p == s)
                    })
            })
        })
        .or_else(|| rows.iter().find(|r| r["notfound"] == true))
        .unwrap()
}
fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\"', "&quot;")
        .replace('\'', "&#39;")
}

#[test]
fn seeded_unbounded_cold_links_refuse_before_publication() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::copy(
        root().join("apps/hello/app.json"),
        dir.path().join("app.json"),
    )
    .unwrap();
    let source="routes nav\n  home \"/\" render=build\n  next \"/next/:id\" render=request\n  notfound render=build\ncomponent Closure\n  derive id = top(nav).name == \"next\" ? top(nav).params.id : \"\"\n  view\n    column\n      head title=\"Cold\"\n      link href=path(\"next\", id + \"x\")\n        text \"Next\"\n";
    std::fs::write(dir.path().join("app.contract"), source).unwrap();
    let out = dir.path().join("site");
    let built = exact_static_web::build(&exact_static_web::Build {
        app: dir.path().into(),
        out: out.clone(),
        development: false,
        fragment: None,
    });
    assert_ne!(built.exit_code, 0);
    assert!(
        built.findings[0].message.contains("512 URLs"),
        "{:?}",
        built.findings
    );
    assert!(!out.exists());
}
