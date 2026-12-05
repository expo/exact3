const _: &str = include_str!("../ratchets/root_height_css.toml");
#[allow(dead_code)]
#[path = "support/records.rs"]
mod recorded;
use exact_engine_api::host_seams::web_runtime::WebDom as Kernel;
use exact_engine_api::host_seams::{web_runtime::WebRunner as Runner, Viewport};
use serde_json::{json, Value};
use std::io::Write;
use std::path::Path;

fn fixture(source: &str, fragment: Option<&str>) -> (tempfile::TempDir, exact_op::Envelope) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("app.json"),
        r#"{"name":"Root height","app":{"id":"dev.exact.root-height","name":"Root height"}}"#,
    )
    .unwrap();
    std::fs::write(dir.path().join("app.contract"), source).unwrap();
    let result = exact_static_web::build(&exact_static_web::Build {
        app: dir.path().into(),
        out: dir.path().join("site"),
        development: false,
        fragment: fragment.map(str::to_string),
    });
    (dir, result)
}

fn model(source: &str, width: f32, height: f32) -> Value {
    model_after(source, width, height, false)
}

fn model_after(source: &str, width: f32, height: f32, press: bool) -> Value {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("app.contract");
    std::fs::write(&path, source).unwrap();
    let plan = contract::compile_path(&path).unwrap();
    let mut runner = Runner::boot(
        plan,
        (),
        Kernel::with_monospace(),
        Viewport {
            width: width.into(),
            height: height.into(),
            ..Default::default()
        },
        "/",
    )
    .unwrap();
    if press {
        let key = runner.kernel().find_by_test_id("toggle")[0];
        let id = runner.kernel().node_by_key(key).unwrap().id;
        runner
            .dispatch(
                id,
                exact_engine_api::host_seams::web_runtime::WebEvent::Press,
            )
            .unwrap();
    }
    if source.contains("env(safe-area-inset-bottom)") {
        let mut env = runner.kernel().env();
        env.bottom = 24.;
        runner.kernel_mut().set_env(env).unwrap();
    }
    for root in runner.kernel().roots().to_vec() {
        runner
            .kernel_mut()
            .compute_layout(root, Offer::definite(width, height))
            .unwrap();
    }
    let mut boxes = serde_json::Map::new();
    for id in ["root", "content", "footer", "fill"] {
        if let Some(key) = runner.kernel().find_by_test_id(id).first() {
            let frame = runner.kernel().node_by_key(*key).unwrap().frame;
            boxes.insert(
                id.into(),
                json!([frame.x, frame.y, frame.width, frame.height]),
            );
        }
    }
    json!(boxes)
}

#[test]
fn root_height_alternatives_and_nonusers() {
    let source = "component App\n  state full = false\n  derive extent = full ? \"100%\" : \"auto\"\n  action toggle\n    full = not full\n  task once mount\n    after(100000, toggle)\n  view\n    column height=extent testId=\"root\"\n      box height=40 flex-shrink=0 testId=\"content\"\n      button press=toggle width=0 height=0 aria-label=\"Resize\" testId=\"toggle\"\n";
    let (dir, result) = fixture(source, None);
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    let files = result.result["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| {
            let name = file["file"].as_str().unwrap();
            (
                name.to_owned(),
                Value::String(std::fs::read_to_string(dir.path().join("site").join(name)).unwrap()),
            )
        })
        .collect::<serde_json::Map<String, Value>>();
    assert!(
        files["index.html"]
            .as_str()
            .unwrap()
            .contains("height:100dvh"),
        "an inactive percentage alternative needs its basis before its first turn"
    );
    let (fresh, result) = fixture(&source.replace("full = false", "full = true"), None);
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    let fresh_files = result.result["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| {
            let name = file["file"].as_str().unwrap();
            (
                name.to_owned(),
                Value::String(
                    std::fs::read_to_string(fresh.path().join("site").join(name)).unwrap(),
                ),
            )
        })
        .collect::<serde_json::Map<String, Value>>();
    for source in [
        include_str!("root-height.contract").replace("height=\"100%\"", "height=40"),
        "component App\n  view\n    column height=200\n      box height=\"100%\"\n".into(),
        "component App\n  view\n    column\n      box height=\"100%\"\n".into(),
    ] {
        let (dir, result) = fixture(&source, None);
        assert_eq!(result.exit_code, 0, "{:?}", result.findings);
        assert!(!std::fs::read_to_string(dir.path().join("site/index.html"))
            .unwrap()
            .contains("100dvh"));
    }
    let states = [
        model_after(source, 800., 600., false),
        model_after(source, 800., 600., true),
    ];
    if let Some(path) = std::env::var_os("EXACT_ROOT_HEIGHT_ACTIVE") {
        std::fs::write(
            path,
            json!({"files":files,"fresh":fresh_files,"states":states}).to_string(),
        )
        .unwrap();
    }
}

#[test]
fn root_height_publication_and_kernel_cases() {
    let base = include_str!("root-height.contract");
    let mut cases = vec![];
    for (name, source) in [
        ("height", base.to_string()),
        ("component", "component App\n  view\n    Surface(extent=\"100%\")\ncomponent Surface\n  props\n    extent: string\n  view\n    column height=extent testId=\"root\"\n      box height=40 flex-shrink=0 testId=\"content\"\n".into()),
        ("fraction", base.replace("height=\"100%\"", "height=\"50%\"")),
        ("calculation", base.replace("height=\"100%\"", "height=\"calc(100% - 20px)\"")),
        ("min-height", base.replace("height=\"100%\"", "min-height=\"100%\"")),
        ("max-height", base.replace("height=\"100%\"", "max-height=\"100%\"")),
        ("child", base.replace("height=40", "height=\"100%\"")),
        ("automatic-parent", base.replace("column height=\"100%\"", "column").replace("height=40", "height=\"100%\"")),
        ("flex", base.replace("      box", "      column flex-grow=1 min-height=0 testId=\"fill\"\n        box")),
        ("minimum-flex", base.replace("height=\"100%\"", "min-height=\"100%\"").replace("      box", "      column flex-grow=1 min-height=0 testId=\"fill\"\n        box")),
        ("scroller", base.replace("column height", "scroll height")),
        ("footer", base.replace("column height", "column position=\"relative\" height").replace("      box", "      scroll flex-grow=1 min-height=0\n        box") + "      box position=\"absolute\" bottom=0 height=20 width=30 testId=\"footer\"\n"),
        ("safe-area", base.replace("testId=\"root\"", "padding-bottom=\"env(safe-area-inset-bottom)\" box-sizing=\"border-box\" testId=\"root\"")),
    ] {
        for tall in [false, true] {
            let source = if tall { source.replace("height=40", "height=1200") } else { source.clone() };
            let (dir, result) = fixture(&source, None);
            if include_str!("root-height-awaited.json").contains("root height") {
                assert_eq!(result.exit_code, 1);
                assert!(format!("{:?}", result.findings).contains("percentage-height root containing block"));
                return;
            }
            assert_eq!(result.exit_code, 0, "{name}: {:?}", result.findings);
            let html = std::fs::read_to_string(dir.path().join("site/index.html")).unwrap();
            let (embed, result) = fixture(&source, Some("mount"));
            assert_eq!(result.exit_code, 0, "{name} embedded: {:?}", result.findings);
            let fragment = std::fs::read_to_string(embed.path().join("site/index.html")).unwrap();
            let frames = [[320., 480.], [800., 600.], [1280., 900.]].map(|[w,h]| {
                json!({"width":w, "height":h, "boxes":model(&source,w,h)})
            });
            println!("ROOT_MODEL {name} tall={tall}: {}", json!(frames));
            cases.push(json!({"name":name,"tall":tall,"html":html,"fragment":fragment,"frames":frames}));
        }
    }
    if let Some(path) = std::env::var_os("EXACT_ROOT_HEIGHT_CASES") {
        std::fs::write(Path::new(&path), json!(cases).to_string()).unwrap();
    }
}

#[test]
fn root_height_css_bytes_and_seed() {
    let (dir, result) = fixture(include_str!("root-height.contract"), None);
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    let html = std::fs::read_to_string(dir.path().join("site/index.html")).unwrap();
    let css = html
        .split_once("<style>")
        .unwrap()
        .1
        .split_once("body{margin")
        .unwrap()
        .0;
    let cost = |bytes: &[u8]| {
        let mut encoded = vec![];
        {
            let mut encoder = brotli::CompressorWriter::new(&mut encoded, 4096, 11, 22);
            encoder.write_all(bytes).unwrap();
        }
        (bytes.len(), encoded.len())
    };
    let limits: toml::Value = recorded::ratchets();
    let accepts = |bytes: &[u8]| {
        let (raw, brotli) = cost(bytes);
        raw <= limits["root_height_css"]["raw"].as_integer().unwrap() as usize
            && brotli <= limits["root_height_css"]["brotli"].as_integer().unwrap() as usize
    };
    let (raw, brotli) = cost(css.as_bytes());
    println!("ROOT_HEIGHT_CSS raw={raw} brotli={brotli} script=0");
    assert!(accepts(css.as_bytes()));
    let mut seed = css.as_bytes().to_vec();
    seed.resize(
        limits["root_height_css"]["raw"].as_integer().unwrap() as usize + 1,
        b' ',
    );
    assert!(
        !accepts(&seed),
        "one excess byte must refuse through the same cost check"
    );
}

#[test]
fn root_height_static_routes_select_only_their_own_css() {
    let source = "routes nav\n  home \"/\" render=build\n  away \"/away\" render=build\n  notfound render=build\ncomponent App\n  view\n    column height=(top(nav).name == \"away\" ? \"100%\" : \"auto\")\n      text \"Route document\"\n";
    let (dir, result) = fixture(source, None);
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    let home = std::fs::read_to_string(dir.path().join("site/index.html")).unwrap();
    let away = std::fs::read_to_string(dir.path().join("site/away/index.html")).unwrap();
    assert!(
        !home.contains("100dvh"),
        "an independent cold page must not pay for another route's root percentages"
    );
    assert!(away.contains("100dvh"));
}

#[test]
#[ignore = "compares the recorded main publications with the final root-sizing tree"]
fn root_height_main_artifacts_differ_only_in_selected_css() {
    use sha2::{Digest, Sha256};
    let path = std::env::var_os("EXACT_ROOT_HEIGHT_MAIN")
        .expect("record current main's publication hashes first");
    let baseline: std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>> =
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut total = 0;
    let mut changed = vec![];
    for (app, files) in &baseline {
        let dir = tempfile::tempdir().unwrap();
        let result = exact_static_web::build(&exact_static_web::Build {
            app: repository.join(app),
            out: dir.path().join("site"),
            development: false,
            fragment: None,
        });
        assert_eq!(result.exit_code, 0, "{app}: {:?}", result.findings);
        assert_eq!(
            result.result["files"].as_array().unwrap().len(),
            files.len(),
            "{app}"
        );
        for (name, expected) in files {
            let bytes = std::fs::read(dir.path().join("site").join(name)).unwrap();
            total += 1;
            if format!("{:x}", Sha256::digest(&bytes)) == *expected {
                continue;
            }
            let html = String::from_utf8(bytes).unwrap();
            let chain = "html{height:100%;height:100dvh}body{height:100%}";
            assert_eq!(html.matches(chain).count(), 1, "{app}/{name}");
            let previous = html.replacen(chain, "html,body{height:100%}", 1);
            assert_eq!(
                format!("{:x}", Sha256::digest(previous.as_bytes())),
                *expected,
                "only selected root CSS may change: {app}/{name}"
            );
            changed.push(format!("{app}/{name}"));
        }
    }
    assert_eq!(changed.len(), 6, "{changed:?}");
    println!(
        "ROOT_ARTIFACTS apps={} artifacts={total} identical={} css_only={} changed={changed:?}",
        baseline.len(),
        total - changed.len(),
        changed.len()
    );
}
