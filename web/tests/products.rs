const _: &str = include_str!("../ratchets/products_storage.toml");
const _: &str = include_str!("../ratchets/products_light.toml");
const _: &str = include_str!("../ratchets/products_absent.toml");
#[allow(dead_code)]
#[path = "support/records.rs"]
mod recorded;
#[allow(dead_code)]
mod support;
use std::path::{Path, PathBuf};
fn products() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/web-fixture/products")
}
#[test]
fn products_engine_steps() {
    let mut engine = contract::compile_path(&products().join("app.contract"))
        .map_err(|e| e.to_string())
        .map(|p| {
            exact_engine_api::host_seams::web_runtime::WebEngine::from_decoded_plan(
                p,
                3,
                exact_engine_api::Viewport {
                    width: 390.0,
                    height: 844.0,
                    font: 17.0,
                },
            )
            .with_app_dir(
                std::path::Path::new(&products().join("app.contract"))
                    .parent()
                    .unwrap()
                    .to_path_buf(),
            )
        })
        .unwrap();
    use exact_engine_api::{Engine, Reply, Verdict};
    // Both targets begin with the same server-known answer, before common observations.
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(products().join("app.json")).unwrap()).unwrap();
    engine
        .open(manifest["web"]["url_states"][0].as_str().unwrap())
        .unwrap();
    let work = engine.take_work();
    assert_eq!(work.len(), 1);
    for request in work {
        let file = manifest["web"]["snapshots"][&request.url].as_str().unwrap();
        let body = std::fs::read(products().join(file)).unwrap();
        assert_eq!(
            engine.deliver(
                &request.capability,
                Reply::Response {
                    status: 200,
                    headers: vec![],
                    body
                }
            ),
            Verdict::Accepted
        );
    }
    let report = exact_engine_slice::run(&mut engine, &products()).unwrap();
    assert!(report.failures().is_empty(), "{:?}", report.failures());
}
#[test]
fn products_documents_are_snapshots_without_script() {
    let temp = tempfile::tempdir().unwrap();
    let out = temp.path().join("site");
    let result = exact_static_web::build(&support::options(&products(), &out));
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    let routes: std::collections::BTreeMap<String, String> =
        serde_json::from_slice(&std::fs::read(out.join("routes.json")).unwrap()).unwrap();
    for (url, file) in routes {
        let html = std::fs::read_to_string(out.join(file)).unwrap();
        check_document(&html, &url);
        assert!(!html.contains("<script"));
        assert_eq!(
            html.contains("Fold box"),
            !url.contains("category=") || url.ends_with("storage")
        );
        assert_eq!(
            html.contains("Paper lamp"),
            !url.contains("category=") || url.ends_with("light")
        );
    }
}

fn copied(temp: &Path) -> PathBuf {
    let app = temp.join("app");
    std::fs::create_dir(&app).unwrap();
    for name in ["app.contract", "app.json", "products.json", "slice.toml"] {
        std::fs::copy(products().join(name), app.join(name)).unwrap();
    }
    app
}

#[test]
fn seeded_products_unreachable_link_has_its_range() {
    for target in ["?category=unbuilt", "/missing"] {
        let temp = tempfile::tempdir().unwrap();
        let app = copied(temp.path());
        let source = std::fs::read_to_string(app.join("app.contract"))
            .unwrap()
            .replace("?category=storage", target);
        std::fs::write(app.join("app.contract"), source).unwrap();
        let result = exact_static_web::build(&support::options(&app, &temp.path().join("site")));
        assert_eq!(result.exit_code, 1, "{:?}", result.findings);
        let d = &result.findings[0];
        assert!(d.message.contains("Unreachable link"), "{d:?}");
        assert!(d.range.is_some(), "{d:?}");
        println!("seed refused: {}", d.message);
    }
}

#[test]
fn snapshot_inputs_change_the_receipt_and_invalid_answers_refuse_publication() {
    let temp = tempfile::tempdir().unwrap();
    let app = copied(temp.path());
    let build =
        |name: &str| exact_static_web::build(&support::options(&app, &temp.path().join(name)));
    let before = build("before");
    let path = app.join("products.json");
    let json = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, json.replace("Fold box", "Fold crate")).unwrap();
    let after = build("after");
    assert_eq!(after.exit_code, 0, "{:?}", after.findings);
    assert_ne!(
        before.receipt.input["inputs_sha256"],
        after.receipt.input["inputs_sha256"]
    );
    std::fs::write(&path, "invalid JSON").unwrap();
    let invalid = build("invalid");
    assert_eq!(invalid.exit_code, 1, "{:?}", invalid.findings);
    assert!(!temp.path().join("invalid").exists());
    std::fs::remove_file(&path).unwrap();
    assert_eq!(build("missing").exit_code, 1);
}

#[test]
fn snapshot_does_not_admit_a_client_fragment() {
    let temp = tempfile::tempdir().unwrap();
    let app = copied(temp.path());
    let source = std::fs::read_to_string(app.join("app.contract"))
        .unwrap()
        .replace(
            "text \"Objects for an invented room\"",
            "text fragment(top(nav))",
        );
    std::fs::write(app.join("app.contract"), source).unwrap();
    let result = exact_static_web::build(&support::options(&app, &temp.path().join("site")));
    assert_eq!(result.exit_code, 1);
    assert!(result.findings[0].message.contains("fragment"));
}

fn check_document(html: &str, url: &str) {
    use std::io::Write;
    let ratchets: toml::Value = recorded::ratchets();
    let key = url
        .split_once("?category=")
        .map_or("products".into(), |(_, v)| format!("products_{v}"));
    let row = &ratchets[&key];
    let mut compressed = Vec::new();
    brotli::CompressorWriter::new(&mut compressed, 4096, 11, 22)
        .write_all(html.as_bytes())
        .unwrap();
    assert_eq!(row["script"].as_integer(), Some(0));
    assert_eq!(row["closure"].as_integer(), Some(0));
    assert!(
        !html.to_ascii_lowercase().contains("<script"),
        "zero script closure"
    );
    assert!(!html.contains("modulepreload"));
    for (name, value) in [("raw", html.len()), ("brotli", compressed.len())] {
        assert!(
            value <= row[name].as_integer().unwrap() as usize,
            "{key}.{name} = {value}"
        );
    }
    println!(
        "{url}: {} raw, {} Brotli; script closure 0",
        html.len(),
        compressed.len()
    );
}
#[test]
fn seeded_products_zero_ceiling() {
    let temp = tempfile::tempdir().unwrap();
    let out = temp.path().join("site");
    assert_eq!(
        exact_static_web::build(&support::options(&products(), &out)).exit_code,
        0
    );
    let html = std::fs::read_to_string(out.join("products/index.html")).unwrap();
    check_document(&html, "/products");
    let mutant = html.replace("</body>", "<script></script></body>");
    assert!(std::panic::catch_unwind(|| check_document(&mutant, "/products")).is_err());
}

#[test]
fn seeded_products_active_row_is_still_refused_by_name() {
    let temp = tempfile::tempdir().unwrap();
    let app = copied(temp.path());
    let source = std::fs::read_to_string(app.join("app.contract"))
        .unwrap()
        .replace(
            "column testId=`product-${p.id}`",
            "column press=follow(storage) role=\"button\" testId=`product-${p.id}`",
        );
    std::fs::write(app.join("app.contract"), source).unwrap();
    let result = exact_static_web::build(&support::options(&app, &temp.path().join("site")));
    assert_eq!(result.exit_code, 1);
    assert_eq!(result.findings[0].id, "web.repeated-active-site");
    assert!(result.findings[0].range.is_some());
}

#[test]
fn a_link_cannot_erase_an_unrelated_action() {
    let temp = tempfile::tempdir().unwrap();
    let app = copied(temp.path());
    let source = std::fs::read_to_string(app.join("app.contract"))
        .unwrap()
        .replace(
            "nav = push(nav, url)",
            "nav = push(nav, url)\n    focus(\"product-list\")",
        );
    std::fs::write(app.join("app.contract"), source).unwrap();
    let result = exact_static_web::build(&support::options(&app, &temp.path().join("site")));
    assert_eq!(result.exit_code, 1);
    assert!(result.findings[0].message.contains("handler"));
}

#[test]
fn reviewed_admission_holes_are_refused_and_controls_build() {
    for (name, source_edit, manifest_edit, id, message) in [
        (
            "fragment",
            ("?category=storage", "?category=storage#list"),
            false,
            "",
            "",
        ),
        (
            "nonanchor",
            (
                "link role=\"link\" href=storage",
                "column role=\"link\" href=storage",
            ),
            false,
            "web.static-required",
            "handler",
        ),
        (
            "missing-snapshot",
            (
                "  products \"/products\" render=build",
                "  products \"/products\" render=build\n  notfound render=build",
            ),
            true,
            "web.input-invalid",
            "Unreachable snapshot",
        ),
        (
            "notfound-control",
            (
                "  products \"/products\" render=build",
                "  products \"/products\" render=build\n  notfound render=build",
            ),
            false,
            "",
            "",
        ),
        ("control", ("unchanged", "unchanged"), false, "", ""),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let app = copied(temp.path());
        let path = app.join("app.contract");
        let source = std::fs::read_to_string(&path)
            .unwrap()
            .replace(source_edit.0, source_edit.1);
        std::fs::write(path, source).unwrap();
        if manifest_edit {
            let path = app.join("app.json");
            let mut manifest: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            manifest["web"]["url_states"]
                .as_array_mut()
                .unwrap()
                .push("/missing".into());
            std::fs::write(path, serde_json::to_vec(&manifest).unwrap()).unwrap();
        }
        let result = exact_static_web::build(&support::options(&app, &temp.path().join("site")));
        assert_eq!(
            result.exit_code,
            i32::from(!id.is_empty()),
            "{name}: {:?}",
            result.findings
        );
        if name == "fragment" {
            assert!(
                result
                    .artifacts
                    .iter()
                    .any(|a| std::fs::read_to_string(&a.path)
                        .unwrap_or_default()
                        .contains("?category=storage#list")),
                "native fragments remain in the published href"
            );
        }
        if !id.is_empty() {
            assert_eq!(result.findings[0].id, id, "{name}");
            assert!(!temp.path().join("site").exists());
            if name != "missing-snapshot" {
                assert!(result.findings[0].range.is_some());
            }
            assert!(
                result.findings[0].message.contains(message),
                "{name}: {:?}",
                result.findings
            );
            println!(
                "{name}: {} {}",
                result.findings[0].id, result.findings[0].message
            );
        }
    }
}

#[test]
fn resource_inputs_cannot_depend_on_handler_writes() {
    for (kind, resource) in [
        ("argument", "load(count) as shape string"),
        ("derive", "load(input) as shape string"),
        ("gate", "load(0) when input == 0 as shape string"),
        (
            "collection",
            "load(item) for item in [input] as shape string",
        ),
        ("resource", "load(first.length) as shape string"),
        ("control", "load(0) as shape string"),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let app = temp.path().join("app");
        std::fs::create_dir(&app).unwrap();
        std::fs::write(app.join("app.json"), r#"{"name":"Resource","app":{"id":"dev.exact.resource","name":"Resource"},"web":{"url_states":["/"],"snapshots":{"https://data.example/0":"answer.json"}}}"#).unwrap();
        std::fs::write(app.join("answer.json"), "\"Answer\"").unwrap();
        let first = if kind == "resource" {
            "  resource first = load(count) as shape string\n"
        } else {
            ""
        };
        let source = format!("routes nav\n  home \"/\" render=build\nsource load(value: number) as shape string\n  url \"https://data.example/{{value}}\"\ncomponent App\n  state count = 0\n  derive input = count + 0\n{first}  resource answer = {resource}\n  action increment\n    count = count + 1\n  view\n    column\n      text \"Static\"\n      button press=increment\n        text \"Add\"\n");
        std::fs::write(app.join("app.contract"), source).unwrap();
        let result = exact_static_web::build(&support::options(&app, &temp.path().join("site")));
        assert_eq!(
            result.exit_code,
            i32::from(kind != "control"),
            "{kind}: {:?}",
            result.findings
        );
        if kind != "control" {
            assert_eq!(
                result.findings[0].id, "web.static-required",
                "{kind}: {:?}",
                result.findings
            );
            assert!(
                result
                    .findings
                    .iter()
                    .any(|d| d.message.contains("writable") && d.range.is_some()),
                "{kind}: {:?}",
                result.findings
            );
            println!(
                "{kind}: {} {}",
                result.findings[0].id, result.findings[0].message
            );
        }
    }
}
