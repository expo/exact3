use super::{stage_drawer, Path, Value, ROOT};
use std::fs;

#[test]
fn publication_refuses_a_stale_drawer_at_the_changed_field() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("stale-layout-app");
    fs::create_dir_all(&app).unwrap();
    let mut manifest: Value = serde_json::from_str(include_str!("app.json")).unwrap();
    for key in ["icons", "rust"] {
        manifest.as_object_mut().unwrap().remove(key);
    }
    fs::write(app.join("app.json"), serde_json::to_vec(&manifest).unwrap()).unwrap();
    const PRIVATE_FIELD: &str = "layoutCanaryStationZone";
    let source = include_str!("drawing-regressions.contract")
        .replace("zone: number", &format!("{PRIVATE_FIELD}: number"))
        .replace("zone=", &format!("{PRIVATE_FIELD}="));
    let entry = app.join("app.contract");
    fs::write(&entry, &source).unwrap();
    stage_drawer(
        &app,
        &Path::new(ROOT).join("tests/caltrain-home"),
        &[("layout-id-trial", "wrong-layout.wasm")],
    );
    let module_path = app.join("drawers/map.wasm");
    let module = fs::read(&module_path).unwrap();
    let wrong_id = fs::read(temp.path().join("wrong-layout.wasm")).unwrap();
    let has_private_field = |bytes: &[u8]| {
        bytes
            .windows(PRIVATE_FIELD.len())
            .any(|part| part == PRIVATE_FIELD.as_bytes())
    };
    assert!(
        has_private_field(&module),
        "the unshipped signature carries field names"
    );
    let mut failures = Vec::new();
    for development in [false, true] {
        let out = temp
            .path()
            .join(if development { "dev" } else { "release" });
        let build = |out: &Path| {
            exact_static_web::build(&exact_static_web::Build {
                app: app.clone(),
                out: out.to_owned(),
                development,
                fragment: None,
            })
        };
        fs::write(&entry, &source).unwrap();
        let control = build(&out);
        assert_eq!(control.exit_code, 0, "{:?}", control.findings);
        let document = fs::read(out.join("index.html")).unwrap();
        let mut published_module = None;
        for file in control.result["files"].as_array().unwrap() {
            let path = file["file"].as_str().unwrap();
            let content = fs::read(out.join(path)).unwrap();
            assert!(!has_private_field(&content), "field name shipped in {path}");
            if path.ends_with(".wasm") {
                assert!(published_module.replace(content).is_none());
            }
        }
        for (seed, edits, expected) in [
            ("rename", &[("  name: string,", "  title: string,"), ("name=\"", "title=\"")][..],
             &["argument 1[].name", "call field `title`", "module field `name`"][..]),
            ("swap", &[(
                "  train: number,\n  service: string,\n  headsign: string,\n  at: number,",
                "  at: number,\n  service: string,\n  headsign: string,\n  train: number,",
            )], &["argument 3[].train", "call field `at`", "module field `train`"]),
            ("type", &[("  at: number,", "  at: string,"), ("at=10000", "at=\"10000\"")],
             &["argument 3[].at", "call type string", "module type number"]),
            ("call", &[("line.map(selected, board,", "line.map(selected, Departure(id=\"first\", train=1, service=\"Local\", headsign=\"Alpha\", at=10000),")],
             &["argument 3", "call type record", "module type list"]),
            ("nested-list", &[("surface=line.map(", "surface=([line]).map(")],
             &["argument 1[] refuses nested list"]),
            ("option", &[("line.map(selected,", "line.map(some(selected),")],
             &["argument 2 refuses option"]),
            ("unknown", &[("line.map(selected, board,", "line.map(selected, [],")],
             &["argument 3[] refuses unknown type"]),
            ("nested-record", &[
                ("component App:", "type Outer = { inner: Departure }\n\ncomponent App:"),
                ("line.map(selected, board,", "line.map(selected, Outer(inner=Departure(id=\"first\", train=1, service=\"Local\", headsign=\"Alpha\", at=10000)),"),
            ], &["argument 3.inner refuses nested record"]),
            ("list-in-record", &[
                ("component App:", "type Rows = { items: Departure[] }\n\ncomponent App:"),
                ("line.map(selected, board,", "line.map(selected, Rows(items=board),"),
            ], &["argument 3.items refuses list in a record"]),
        ] {
            let changed = edits.iter().fold(source.to_owned(), |source, &(from, to)| {
                let expected = if from == "name=\"" { 2 } else { 1 };
                assert_eq!(source.matches(from).count(), expected, "{seed}: edit {from:?}");
                source.replace(from, to)
            });
            fs::write(&entry, changed).unwrap();
            let destination = out.with_extension(seed);
            let result = build(&destination);
            if result.exit_code == 0 || !result.findings.iter().any(|d| {
                d.message.contains("Drawer map") && expected.iter().all(|part| d.message.contains(part))
            }) {
                failures.push(format!("{development}/{seed}: expected {expected:?}, got {:?}", result.findings));
            } else {
                println!("{development}/{seed}: {}", result.findings[0].message);
                assert!(!destination.exists());
                assert_eq!(fs::read(out.join("index.html")).unwrap(), document);
            }
        }
        fs::write(&entry, &source).unwrap();
        for (seed, bytes, expected) in [
            ("layout-id", wrong_id.as_slice(), "layout identifier: call"),
            (
                "unsealed",
                published_module.as_deref().unwrap(),
                "module has none; rebuild the drawer",
            ),
        ] {
            fs::write(&module_path, bytes).unwrap();
            let destination = out.with_extension(seed);
            let result = build(&destination);
            if result.exit_code == 0
                || !result
                    .findings
                    .iter()
                    .any(|d| d.message.contains("Drawer map") && d.message.contains(expected))
            {
                failures.push(format!(
                    "{development}/{seed}: expected {expected}, got {:?}",
                    result.findings
                ));
            } else {
                println!("{development}/{seed}: {}", result.findings[0].message);
                assert!(!destination.exists());
                assert_eq!(fs::read(out.join("index.html")).unwrap(), document);
            }
        }
        fs::write(&module_path, &module).unwrap();
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
#[ignore = "stages drawing regression publications for Chromium"]
fn drawing_regression_publications() {
    let Ok(output) = std::env::var("EXACT_CALTRAIN_SITE") else {
        panic!("Set EXACT_CALTRAIN_SITE to the regression publication directory");
    };
    let output = Path::new(&output);
    let app = output.join("drawing-regression-app");
    fs::create_dir_all(&app).unwrap();
    let fixture = Path::new(ROOT).join("tests/caltrain-home");
    let mut manifest: Value =
        serde_json::from_slice(&fs::read(fixture.join("app.json")).unwrap()).unwrap();
    for key in ["icons", "rust"] {
        manifest.as_object_mut().unwrap().remove(key);
    }
    fs::write(app.join("app.json"), serde_json::to_vec(&manifest).unwrap()).unwrap();
    fs::write(
        app.join("app.contract"),
        include_str!("drawing-regressions.contract"),
    )
    .unwrap();
    stage_drawer(
        &app,
        &fixture,
        &[
            ("spin-trial", "regression-spin.wasm"),
            ("stale-output-trial", "stale-output.wasm"),
            ("trap-trial", "regression-trap.wasm"),
        ],
    );
    for size in [1, 8, 64] {
        let mut source = include_str!("drawing-regressions.contract").to_owned();
        for index in 1..size {
            let elapsed = if index == 1 { "extraElapsed" } else { "0" };
            source.push_str(&format!(
                "      canvas surface=line.map(\"a\", board, {elapsed}, 16) width=\"100%\" height=160 testId=\"map-{index}\":\n        text \"Station\"\n"
            ));
        }
        fs::write(app.join("app.contract"), source).unwrap();
        for (mode, development) in [("release", false), ("development", true)] {
            let start = std::time::Instant::now();
            let result = exact_static_web::build(&exact_static_web::Build {
                app: app.clone(),
                out: output.join(format!("drawing-regression-{mode}-{size}")),
                development,
                fragment: None,
            });
            println!(
                "{mode}/{size}: publication {:.3} ms",
                start.elapsed().as_secs_f64() * 1000.0
            );
            assert_eq!(result.exit_code, 0, "{mode}/{size}: {:?}", result.findings);
        }
    }
    let source = include_str!("drawing-regressions.contract")
        .replace(
            "component App:\n",
            "type Window = { width: number }\n\ncomponent App:\n  resource viewport = exactViewport() as shape Window\n",
        )
        .replace("text unrelated.toString()", "text (viewport.width + unrelated).toString()");
    fs::write(app.join("app.contract"), source).unwrap();
    for (mode, development) in [("release", false), ("development", true)] {
        let result = exact_static_web::build(&exact_static_web::Build {
            app: app.clone(),
            out: output.join(format!("drawing-regression-{mode}-refusal")),
            development,
            fragment: None,
        });
        assert_eq!(result.exit_code, 0, "{mode}/refusal: {:?}", result.findings);
    }
}

#[test]
fn publication_requires_the_declared_fixed_memory() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("fixed-memory-app");
    fs::create_dir_all(app.join("drawers")).unwrap();
    fs::write(
        app.join("app.contract"),
        include_str!("drawing-regressions.contract"),
    )
    .unwrap();
    let mut manifest: Value = serde_json::from_str(include_str!("app.json")).unwrap();
    for key in ["icons", "rust"] {
        manifest.as_object_mut().unwrap().remove(key);
    }
    fs::write(app.join("app.json"), serde_json::to_vec(&manifest).unwrap()).unwrap();
    stage_drawer(&app, &Path::new(ROOT).join("tests/caltrain-home"), &[]);
    let fixed = fs::read(app.join("drawers/map.wasm")).unwrap();
    let mut findings = Vec::new();
    for (name, details, declared, rejected) in [
        ("fixed", &[1, 1, 18, 18][..], 18, false),
        ("growable", &[1, 1, 18, 19][..], 18, true),
        ("unlimited", &[1, 0, 18][..], 18, true),
        ("wrong-size", &[1, 1, 18, 18][..], 17, true),
    ] {
        // The payload is a standard core module with a single memory section.
        let mut bytes = b"\0asm\x01\0\0\0".to_vec();
        bytes.extend([5, details.len() as u8]);
        bytes.extend_from_slice(details);
        fs::write(
            app.join("drawers/map.wasm"),
            if rejected { &bytes } else { &fixed },
        )
        .unwrap();
        manifest["web_drawers"]["map"]["memory_pages"] = Value::from(declared);
        fs::write(app.join("app.json"), serde_json::to_vec(&manifest).unwrap()).unwrap();
        let result = exact_static_web::build(&exact_static_web::Build {
            app: app.clone(),
            out: temp.path().join(name),
            development: false,
            fragment: None,
        });
        if rejected {
            if !result
                .findings
                .iter()
                .any(|diagnostic| diagnostic.message.contains("fixed memory"))
            {
                findings.push(format!(
                    "{name} accepted or refused for another reason: {:?}",
                    result.findings
                ));
            }
        } else if result.exit_code != 0 {
            findings.push(format!("{name} refused: {:?}", result.findings));
        }
    }
    assert!(findings.is_empty(), "{}", findings.join("\n"));
}

#[test]
fn drawing_route_keeps_plain_documents_byte_identical() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("drawing-route-app");
    fs::create_dir_all(app.join("drawers")).unwrap();
    let source = r#"routes nav:
  home "/" render=build:
    detail "/detail" render=build
  notfound render=build

SHAPES
component App:
  DRAW_INPUTS
  derive current = top(nav)
  action navigateTo(url: string):
    nav = go(nav, url)
  view:
    main navigationKey=`${current.id}` navigate=navigateTo:
      if current.name == "home":
        SURFACE:
          text "Map"
      if current.name == "detail":
        link href=path("home") testId="home-link":
          text "Home"
      if current.name == "notfound":
        text "Missing"
"#;
    let manifest = serde_json::json!({
        "name":"Draw route",
        "app":{"id":"com.exact.draw-route","name":"Draw route","origin":"https://draw-route.example"},
        "web_drawers":{
            "map":{"wasm":"drawers/map.wasm", "memory_pages":18}
        }
    });
    fs::write(app.join("app.json"), serde_json::to_vec(&manifest).unwrap()).unwrap();
    let regression = include_str!("drawing-regressions.contract");
    fs::write(app.join("app.contract"), regression).unwrap();
    stage_drawer(&app, &Path::new(ROOT).join("tests/caltrain-home"), &[]);
    let (shapes, _) = regression.split_once("component App").unwrap();
    let inputs = regression
        .lines()
        .filter(|line| line.starts_with("  derive "))
        .collect::<Vec<_>>()
        .join("\n");
    let source = source
        .replace("SHAPES", shapes)
        .replace("  DRAW_INPUTS", &inputs);
    for (label, surface) in [
        (
            "drawing",
            "canvas surface=line.map(\"a\", board, 0, 16) width=120 height=160",
        ),
        ("control", "view width=120 height=160"),
    ] {
        fs::write(app.join("app.contract"), source.replace("SURFACE", surface)).unwrap();
        let result = exact_static_web::build(&exact_static_web::Build {
            app: app.clone(),
            out: temp.path().join(label),
            development: false,
            fragment: None,
        });
        assert_eq!(result.exit_code, 0, "{label}: {:?}", result.findings);
    }
    let documents = ["detail/index.html", "404.html"];
    let different: Vec<_> = documents
        .into_iter()
        .filter(|document| {
            fs::read(temp.path().join("drawing").join(document)).unwrap()
                != fs::read(temp.path().join("control").join(document)).unwrap()
        })
        .collect();
    assert!(
        different.is_empty(),
        "plain documents differ: {different:?}"
    );
    let contents = fs::read_to_string(temp.path().join("drawing/index.html")).unwrap();
    assert!(contents.contains("/drawers/"));
    println!("{} plain documents are byte-identical", documents.len());
}

#[test]
fn one_drawer_layout_serves_calls_with_different_list_maxima() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    let source = "component App:\n  view:\n    column:\n      canvas surface=paint([1])\n      canvas surface=paint([1, 2])\n";
    probe_app(&app, source);
    compile_probe(&app, PROBE_RUN);
    let entry = app.join("app.contract");
    let inferred = format!("type Spare = {{ xs: number[8] }}\n\n{source}");
    for development in [false, true] {
        fs::write(&entry, source).unwrap();
        let original = publish_probe(
            &app,
            &temp.path().join(format!("unbounded-{development}")),
            development,
        );
        assert_eq!(original.exit_code, 0, "{:?}", original.findings);
        fs::write(&entry, &inferred).unwrap();
        let bounded = publish_probe(
            &app,
            &temp.path().join(format!("inferred-{development}")),
            development,
        );
        assert_eq!(bounded.exit_code, 0, "{:?}", bounded.findings);
        for suffix in [".wasm", ".js"] {
            assert_eq!(
                published_drawer(&original.result, suffix),
                published_drawer(&bounded.result, suffix)
            );
        }
    }
}

#[test]
fn loop_drawer_uses_the_element_type_at_each_checked_list_maximum() {
    let temp = tempfile::tempdir().unwrap();
    let entry = temp.path().join("app.contract");
    let source = |max| {
        format!(
            r#"component App
  state xs: number[{max}] = [10]
  view
    column
      for row, i in [xs.map(n => n + 1)] key=i
        canvas surface=paint(row)
"#
        )
    };
    for development in [false, true] {
        let mut layouts = Vec::new();
        for max in [1, 2] {
            fs::write(&entry, source(max)).unwrap();
            let (plan, map) =
                contract::compile_path_mapped_with_omissions(&entry, development).unwrap();
            let surface = exact_plan::SurfacesId(0);
            assert_eq!(plan.surfaces.len(), 1);
            let checked =
                contract_lower::SurfaceType::List(Box::new(contract_lower::SurfaceType::Number));
            layouts.push((
                checked,
                map.surface_signature(surface).unwrap().to_vec(),
                exact_static_web::drawing_layout::Layout::from_contract(&entry, "paint")
                    .unwrap()
                    .rust(),
            ));
        }
        for (expected, actual, _) in &layouts {
            assert_eq!(
                actual.as_slice(),
                std::slice::from_ref(expected),
                "development={development}"
            );
        }
        assert_eq!(layouts[0].2, layouts[1].2);
    }
}

fn probe_app(app: &Path, source: &str) {
    fs::create_dir_all(app.join("drawers")).unwrap();
    fs::write(
        app.join("app.json"),
        r#"{"name":"Drawer probe","app":{"id":"com.exact.drawer-probe","name":"Drawer probe","origin":"https://drawer-probe.example"},"web_drawers":{"paint":{"wasm":"drawers/paint.wasm","memory_pages":18}}}"#,
    )
    .unwrap();
    fs::write(app.join("app.contract"), source).unwrap();
}

fn compile_probe(app: &Path, run: &str) -> Vec<u8> {
    let layout =
        exact_static_web::drawing_layout::Layout::from_contract(&app.join("app.contract"), "paint")
            .unwrap();
    compile_probe_with_layout(app, &layout.rust(), run)
}

fn compile_probe_with_layout(app: &Path, layout: &str, run: &str) -> Vec<u8> {
    let source = app.join("drawer.rs");
    fs::write(
        &source,
        format!(
            "#![no_std]
            #[panic_handler] fn panic(_: &core::panic::PanicInfo<'_>) -> ! {{ loop {{}} }}
            #[repr(C)] struct List<T>(u32, u32, core::marker::PhantomData<T>);
            #[repr(C)] #[derive(Clone, Copy)] struct Text(u32, u32);
            #[repr(transparent)] #[derive(Clone, Copy)] struct Boolean(u64);
            {layout}\n#[no_mangle] pub extern \"C\" fn draw_layout() -> u32 {{ DRAW_LAYOUT }}\n{run}",
        ),
    )
    .unwrap();
    let module = app.join("drawers/paint.wasm");
    let output = std::process::Command::new("rustc")
        .args([
            "--crate-type=cdylib",
            "--target=wasm32-unknown-unknown",
            "--edition=2021",
            "-Copt-level=z",
            "-Cdebuginfo=2",
            "-Cpanic=abort",
            "-Clink-arg=-zstack-size=65536",
            "-Clink-arg=--initial-memory=1179648",
            "-Clink-arg=--max-memory=1179648",
            "-Clink-arg=--export=__heap_base",
        ])
        .arg(&source)
        .arg("-o")
        .arg(&module)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    fs::read(module).unwrap()
}

const PROBE_RUN: &str =
    "#[no_mangle] pub extern \"C\" fn draw_run(_: u32, _: u32, _: u32) -> u32 { 0 }";

#[test]
fn a_version_two_drawer_keeps_working_when_the_list_maximum_changes() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    probe_app(
        &app,
        "component App\n  state xs: number[2] = [10]\n  view\n    canvas surface=paint(xs)\n",
    );
    let signature = br#"{"version":2,"args":[{"List":[{"Scalar":"Number"},1]}]}"#;
    let id = signature_id(signature);
    let layout = format!(
        "const DRAW_LAYOUT: u32 = {id};\n#[unsafe(link_section = \"exact.drawer.layout\")]\nstatic DRAW_SIGNATURE: [u8; {}] = {signature:?};",
        signature.len()
    );
    compile_probe_with_layout(&app, &layout, PROBE_RUN);
    for development in [false, true] {
        let result = publish_probe(
            &app,
            &temp.path().join(format!("legacy-{development}")),
            development,
        );
        assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    }
}

fn signature_id(signature: &[u8]) -> u32 {
    use sha2::{Digest, Sha256};

    let mut hash = Sha256::new();
    hash.update(b"exact-rectangle-drawer\0");
    hash.update(signature);
    u32::from_le_bytes(hash.finalize()[..4].try_into().unwrap())
}

fn one_page_drawer(app: &Path, source: &str) {
    probe_app(app, source);
    let path = app.join("app.json");
    let mut manifest: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    manifest["web_drawers"]["paint"]["memory_pages"] = 1.into();
    fs::write(path, serde_json::to_vec(&manifest).unwrap()).unwrap();
}

const NUMBER_ARGS: &str = r#"[{"Scalar":"Number"}]"#;

fn write_one_page_module(app: &Path, heap: u32, args: &str, sections: &str) {
    let signature = format!(r#"{{"version":3,"args":{args}}}"#);
    let id = signature_id(signature.as_bytes());
    let signature = signature
        .bytes()
        .map(|byte| format!("\\{byte:02x}"))
        .collect::<String>();
    let wasm = wat::parse_str(format!(
        r#"(module
            (@custom "exact.drawer.layout" "{signature}")
            (memory (export "memory") 1 1)
            (global (export "__heap_base") i32 (i32.const {heap}))
            (func (export "draw_layout") (result i32) i32.const {id})
            (func (export "draw_run") (param i32 i32 i32) (result i32) i32.const 0)
            {sections})"#
    ))
    .unwrap();
    wasmparser::Validator::new().validate_all(&wasm).unwrap();
    fs::write(app.join("drawers/paint.wasm"), wasm).unwrap();
}

#[test]
fn publication_refuses_heap_base_below_active_data() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    one_page_drawer(&app, NUMBER_DRAWER);
    for (label, colour) in [
        ("literal", r#"(data (i32.const 256) "\ff\80\40\ff")"#),
        (
            "computed",
            r#"(global $base i32 (i32.const -1))
               (data (i32.add (i32.mul (i32.sub (global.get $base) (i32.const -129))
                                      (i32.const 2)) (i32.const 0)) "\ff\80\40\ff")"#,
        ),
    ] {
        let data = format!(r#"{colour} (data (i32.const 120) "earlier") (data "passive")"#);
        for development in [false, true] {
            write_one_page_module(&app, 264, NUMBER_ARGS, &data);
            let installed = temp.path().join(format!("{label}-accepted-{development}"));
            let result = publish_probe(&app, &installed, development);
            assert_eq!(result.exit_code, 0, "{:?}", result.findings);
            let document = fs::read(installed.join("index.html")).unwrap();

            write_one_page_module(&app, 256, NUMBER_ARGS, &data);
            let rejected = temp.path().join(format!("{label}-overlap-{development}"));
            let result = publish_probe(&app, &rejected, development);
            assert!(
                result.exit_code != 0
                    && result.findings.iter().any(|finding| {
                        finding
                            .message
                            .contains("Drawer paint: __heap_base at byte 256")
                            && finding.message.contains("active data end at byte 260")
                    }),
                "exit {}: {:?}",
                result.exit_code,
                result.findings
            );
            assert!(!rejected.exists());
            assert_eq!(fs::read(installed.join("index.html")).unwrap(), document);
        }
    }
}

#[test]
fn publication_refuses_the_drawer_start_section() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    one_page_drawer(&app, NUMBER_DRAWER);
    for development in [false, true] {
        write_one_page_module(&app, 256, NUMBER_ARGS, "(func $initialize)");
        let installed = temp.path().join(format!("accepted-{development}"));
        let result = publish_probe(&app, &installed, development);
        assert_eq!(result.exit_code, 0, "{:?}", result.findings);
        let document = fs::read(installed.join("index.html")).unwrap();

        write_one_page_module(
            &app,
            256,
            NUMBER_ARGS,
            "(func $initialize) (start $initialize)",
        );
        let rejected = temp.path().join(format!("start-{development}"));
        let result = publish_probe(&app, &rejected, development);
        assert!(
            result.exit_code != 0
                && result.findings.iter().any(|finding| {
                    finding.message.contains("Drawer paint:")
                        && finding.message.contains("start section")
                }),
            "exit {}: {:?}",
            result.exit_code,
            result.findings
        );
        assert!(!rejected.exists());
        assert_eq!(fs::read(installed.join("index.html")).unwrap(), document);
    }
}

#[test]
fn publication_requires_memory_for_one_complete_drawer_call() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    let mut failures = Vec::new();
    for (label, source, args, needed, refused) in [
        ("number", NUMBER_DRAWER, NUMBER_ARGS, 152, &[120, 144][..]),
        (
            "no-arguments",
            "component App\n  view\n    canvas surface=paint()\n",
            "[]",
            144,
            &[120][..],
        ),
    ] {
        one_page_drawer(&app, source);
        for development in [false, true] {
            write_one_page_module(&app, 65536 - needed, args, "");
            let installed = temp.path().join(format!("{label}-accepted-{development}"));
            let result = publish_probe(&app, &installed, development);
            assert_eq!(result.exit_code, 0, "{:?}", result.findings);
            let document = fs::read(installed.join("index.html")).unwrap();
            for available in refused {
                write_one_page_module(&app, 65536 - available, args, "");
                let rejected = temp
                    .path()
                    .join(format!("{label}-{available}-{development}"));
                let result = publish_probe(&app, &rejected, development);
                let expected = format!("needs {needed} bytes for one call, {available} available");
                if result.exit_code == 0
                    || !result.findings.iter().any(|finding| {
                        finding.message.contains("Drawer paint:")
                            && finding.message.contains(&expected)
                    })
                {
                    failures.push(format!(
                        "{label}/{development}/{available}: {:?}",
                        result.findings
                    ));
                } else {
                    assert!(!rejected.exists());
                }
                assert_eq!(fs::read(installed.join("index.html")).unwrap(), document);
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn a_style_edit_refuses_a_changed_drawer_until_the_page_reopens() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    let source = "component App\n  view\n    canvas surface=paint(1) opacity=1\n";
    let edited = "component App\n  view\n    canvas surface=paint(1) opacity=0.75\n";
    probe_app(&app, source);
    let original = compile_probe(&app, PROBE_RUN);
    let replacement = compile_probe(
        &app,
        "#[no_mangle] pub extern \"C\" fn draw_run(_: u32, _: u32, _: u32) -> u32 { 1 }",
    );
    assert_ne!(original, replacement);
    let mut metadata_only = original.clone();
    // A custom section named x is discarded from the served module.
    metadata_only.extend_from_slice(&[0, 2, 1, b'x']);
    wasmparser::Validator::new()
        .validate_all(&metadata_only)
        .unwrap();
    let module = app.join("drawers/paint.wasm");
    fs::write(&module, original).unwrap();

    let mut design = exact_static_web::Design::read(&app).unwrap();
    let installed = temp.path().join("installed");
    let start = design.publish(&installed);
    assert_eq!(start.exit_code, 0, "{:?}", start.findings);
    let document = fs::read(installed.join("index.html")).unwrap();
    let drawer = published_drawer(&start.result, ".wasm")["file"]
        .as_str()
        .unwrap();
    let bytes = fs::read(installed.join(drawer)).unwrap();
    let style_only = design.prepare_source_edit(edited.to_owned()).unwrap();
    assert_eq!(style_only.table["styles"].as_object().unwrap().len(), 1);
    assert!(style_only.table["sites"].is_object());
    let same_drawer_hash = style_only.table["inputs_sha256"]
        .as_str()
        .unwrap()
        .to_owned();
    drop(style_only);
    assert_eq!(design.source(), source);

    for bytes in [metadata_only, replacement] {
        fs::write(&module, bytes).unwrap();
        match design.prepare_source_edit(edited.to_owned()) {
            Err(reason) => assert!(reason.contains("reopen the page"), "{reason}"),
            Ok(kept) => panic!(
                "style edit was kept with changed drawer input hash {}",
                kept.table["inputs_sha256"]
            ),
        }
    }
    assert_eq!(design.source(), source);
    assert_eq!(fs::read(installed.join("index.html")).unwrap(), document);
    assert_eq!(fs::read(installed.join(drawer)).unwrap(), bytes);

    fs::write(app.join("app.contract"), edited).unwrap();
    let mut reopened = exact_static_web::Design::read(&app).unwrap();
    let destination = temp.path().join("reopened");
    let result = reopened.publish(&destination);
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    assert_ne!(
        result.receipt.input["inputs_sha256"].as_str().unwrap(),
        same_drawer_hash
    );
    let new = published_drawer(&result.result, ".wasm")["file"]
        .as_str()
        .unwrap();
    assert_ne!(new, drawer);
    assert_ne!(fs::read(destination.join(new)).unwrap(), bytes);
}

fn publish_probe(app: &Path, out: &Path, development: bool) -> exact_op::Envelope {
    exact_static_web::build(&exact_static_web::Build {
        app: app.to_owned(),
        out: out.to_owned(),
        development,
        fragment: None,
    })
}

fn published_drawer<'a>(result: &'a Value, suffix: &str) -> &'a Value {
    let mut files = result["files"].as_array().unwrap().iter().filter(|row| {
        row["file"]
            .as_str()
            .is_some_and(|file| file.starts_with("drawers/") && file.ends_with(suffix))
    });
    let file = files.next().unwrap();
    assert!(files.next().is_none());
    file
}

#[test]
fn a_drawer_reads_the_list_count_even_above_the_declared_maximum() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    probe_app(
        &app,
        "component App\n  state xs: number[1] = [10]\n  view\n    canvas surface=paint(xs)\n",
    );
    compile_probe(&app, PROBE_RUN);
    for development in [false, true] {
        let out = temp.path().join(format!("published-{development}"));
        let result = publish_probe(&app, &out, development);
        assert_eq!(result.exit_code, 0, "{:?}", result.findings);
        let carrier = published_drawer(&result.result, ".js")["file"]
            .as_str()
            .unwrap();
        let script = out.join("pack-probe.mjs");
        fs::write(
            &script,
            format!(
                "{}\nconst input=drawLayouts[0][1]([[10,20]],{{width:1,height:1}},1);
                const view=new DataView(input), start=view.getUint32(24,true);
                if(view.getUint32(28,true)!==2 || view.getFloat64(start,true)!==10 ||
                    view.getFloat64(start+8,true)!==20) throw Error('list count or values changed');",
                fs::read_to_string(out.join(carrier)).unwrap()
            ),
        )
        .unwrap();
        let probe = std::process::Command::new("bun")
            .arg(&script)
            .output()
            .unwrap();
        assert!(
            probe.status.success(),
            "{}",
            String::from_utf8_lossy(&probe.stderr)
        );
    }
}

#[test]
fn a_deep_drawer_record_refuses_at_its_first_nested_field() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    for depth in [3, 30] {
        let mut source = String::from("type Row0 = {\n  value: number,\n}\n\n");
        for index in 1..=depth {
            let child = index - 1;
            source.push_str(&format!(
                "type Row{index} = {{ left: Row{child}, right: Row{child} }}\n\n"
            ));
        }
        source.push_str(&format!(
            "component App:\n  state rows: Row{depth}[] = []\n  view:\n    canvas surface=paint(rows)\n"
        ));
        probe_app(&app, &source);
        for development in [false, true] {
            let out = temp.path().join(format!("deep-{depth}-{development}"));
            let start = std::time::Instant::now();
            let result = publish_probe(&app, &out, development);
            let elapsed = start.elapsed();
            assert_ne!(result.exit_code, 0);
            assert!(
                result.findings.iter().any(|finding| finding
                    .message
                    .contains("Drawer paint: argument 1[].left refuses nested record")),
                "{:?}",
                result.findings
            );
            assert!(!out.exists());
            assert!(
                elapsed < std::time::Duration::from_secs(1),
                "{depth}: {elapsed:?}"
            );
            println!("depth {depth}, development={development}: {elapsed:?}");
        }
    }
}

#[test]
fn drawer_fields_keep_authored_names_and_compile_as_rust_fields() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    let source = |fields: &str| {
        format!(
        "type Stop = {{\n{fields}\n}}\n\ncomponent App:\n  state stops: Stop[] = []\n  view:\n    canvas surface=paint(stops)\n"
    )
    };
    let authored = source("  stop-id: string,\n  type: number,");
    probe_app(&app, &authored);
    let layout =
        exact_static_web::drawing_layout::Layout::from_contract(&app.join("app.contract"), "paint")
            .unwrap();
    let rust = layout.rust();
    assert!(rust.contains("r#stop_id: Text"), "{rust}");
    assert!(rust.contains("r#type: f64"), "{rust}");
    compile_probe(&app, PROBE_RUN);
    for development in [false, true] {
        fs::write(app.join("app.contract"), &authored).unwrap();
        let result = publish_probe(
            &app,
            &temp.path().join(format!("accepted-{development}")),
            development,
        );
        assert_eq!(result.exit_code, 0, "{:?}", result.findings);
        for (seed, fields, parts) in [
            (
                "rename",
                "  stop_id: string,\n  type: number,",
                &["call field `stop_id`, module field `stop-id`"][..],
            ),
            (
                "collision",
                "  stop-id: string,\n  stop_id: string,",
                &["stop-id", "stop_id", "both map"],
            ),
            (
                "reserved",
                "  self: string,",
                &["argument 1[].self", "Rust"],
            ),
        ] {
            fs::write(app.join("app.contract"), source(fields)).unwrap();
            let out = temp.path().join(format!("{seed}-{development}"));
            let result = publish_probe(&app, &out, development);
            assert_ne!(result.exit_code, 0);
            assert!(
                result
                    .findings
                    .iter()
                    .any(|d| parts.iter().all(|part| d.message.contains(part))),
                "{seed}: {:?}",
                result.findings
            );
            assert!(!out.exists());
        }
    }
}

#[test]
fn publication_strips_every_custom_section_from_a_drawer_with_debug_fields() {
    const FIELD: &str = "drawingFieldMetadataCanary";
    let has_field = |bytes: &[u8]| {
        bytes
            .windows(FIELD.len())
            .any(|part| part == FIELD.as_bytes())
    };
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    probe_app(&app, &format!(
        "type DrawRow = {{ {FIELD}: number }}\n\ncomponent App:\n  state row: DrawRow = DrawRow({FIELD}=42)\n  view:\n    canvas surface=paint(row)\n"
    ));
    let source = format!(
        "#[no_mangle] pub extern \"C\" fn draw_run(input: u32, _: u32, _: u32) -> u32 {{
            let args = unsafe {{ &*(input as *const Args) }};
            (args.a0.{FIELD} == 42.0) as u32
        }}"
    );
    let input = compile_probe(&app, &source);
    assert!(
        wasmparser::Parser::new(0)
            .parse_all(&input)
            .any(|part| matches!(
                part.unwrap(),
                wasmparser::Payload::CustomSection(section)
                    if section.name() == ".debug_str" && has_field(section.data())
            )),
        "the real unstripped input must carry the field in DWARF"
    );

    for development in [false, true] {
        let out = temp.path().join(format!("output-{development}"));
        let result = publish_probe(&app, &out, development);
        assert_eq!(result.exit_code, 0, "{:?}", result.findings);
        let module = published_drawer(&result.result, ".wasm");
        println!(
            "development={development}: served Wasm {} raw, {} Brotli",
            module["raw"], module["brotli"]
        );
        let custom_sections: Vec<_> = wasmparser::Parser::new(0)
            .parse_all(&fs::read(out.join(module["file"].as_str().unwrap())).unwrap())
            .filter_map(|part| match part.unwrap() {
                wasmparser::Payload::CustomSection(section) => Some(section.name().to_owned()),
                _ => None,
            })
            .collect();
        assert!(
            custom_sections.is_empty(),
            "published Wasm still carries {custom_sections:?}"
        );
        for artifact in result.result["files"].as_array().unwrap() {
            let file = artifact["file"].as_str().unwrap();
            assert!(
                !has_field(&fs::read(out.join(file)).unwrap()),
                "field name shipped in {file}"
            );
        }
    }
}

const NUMBER_DRAWER: &str = "component App:\n  view:\n    canvas surface=paint(1)\n";

fn rename_export(bytes: &[u8], name: &str, replacement: &str) -> Vec<u8> {
    assert_eq!(name.len(), replacement.len());
    let offsets: Vec<_> = wasmparser::Parser::new(0)
        .parse_all(bytes)
        .filter_map(|part| match part.unwrap() {
            wasmparser::Payload::ExportSection(reader) => Some(reader),
            _ => None,
        })
        .flat_map(|reader| reader.into_iter_with_offsets())
        .filter_map(|item| {
            let (offset, export) = item.unwrap();
            (export.name == name).then_some(offset)
        })
        .collect();
    let &[offset] = offsets.as_slice() else {
        panic!("expected one export named {name}: {offsets:?}");
    };
    assert_eq!(
        bytes[offset] as usize,
        name.len(),
        "the fixture uses a single-byte length"
    );
    let mut changed = bytes.to_vec();
    changed[offset + 1..offset + 1 + name.len()].copy_from_slice(replacement.as_bytes());
    changed
}

#[test]
fn publication_requires_the_worker_exports_and_their_types() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    probe_app(&app, NUMBER_DRAWER);
    let control = compile_probe(&app, PROBE_RUN);
    let wrong_params = compile_probe(
        &app,
        "#[no_mangle] pub extern \"C\" fn draw_run(_: u32, _: u32) -> u32 { 0 }",
    );
    let wrong_result = compile_probe(
        &app,
        "#[no_mangle] pub extern \"C\" fn draw_run(_: u32, _: u32, _: u32) -> f64 { 0.0 }",
    );
    let seeds = [
        (
            "missing-run",
            rename_export(&control, "draw_run", "draw_off"),
            "draw_run",
        ),
        ("wrong-params", wrong_params, "draw_run"),
        ("wrong-result", wrong_result, "draw_run"),
        (
            "missing-memory",
            rename_export(&control, "memory", "hidden"),
            "memory",
        ),
        (
            "missing-heap",
            rename_export(&control, "__heap_base", "__heap_hide"),
            "__heap_base",
        ),
    ];
    let path = app.join("drawers/paint.wasm");
    let mut failures = Vec::new();
    for development in [false, true] {
        let accepted = temp.path().join(format!("accepted-{development}"));
        fs::write(&path, &control).unwrap();
        let result = publish_probe(&app, &accepted, development);
        assert_eq!(result.exit_code, 0, "{:?}", result.findings);
        let document = fs::read(accepted.join("index.html")).unwrap();
        for (seed, bytes, export) in &seeds {
            fs::write(&path, bytes).unwrap();
            let out = temp.path().join(format!("{seed}-{development}"));
            let result = publish_probe(&app, &out, development);
            if result.exit_code == 0
                || !result
                    .findings
                    .iter()
                    .any(|d| d.message.contains("Drawer paint") && d.message.contains(export))
            {
                failures.push(format!("{seed}/{development}: {:?}", result.findings));
            } else {
                assert!(!out.exists());
                assert_eq!(fs::read(accepted.join("index.html")).unwrap(), document);
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn published_carriers_link_only_the_writers_their_layouts_use() {
    let temp = tempfile::tempdir().unwrap();
    let mut failures = Vec::new();
    for (name, source, helpers, check) in [
        (
            "number",
            NUMBER_DRAWER,
            &[][..],
            ("[1]", "view.getFloat64(24,true)===1"),
        ),
        (
            "boolean",
            "component App\n  view\n    canvas surface=paint(true)\n",
            &["function boolean("],
            ("[true]", "view.getUint32(24,true)===1"),
        ),
        (
            "text",
            "component App\n  view\n    canvas surface=paint(\"ok\")\n",
            &["function text(", "const drawEncoder", "function span("],
            (
                "[\"ok\"]",
                "view.getUint32(28,true)===2 && new TextDecoder().decode(new Uint8Array(input,view.getUint32(24,true),2))==='ok'",
            ),
        ),
        (
            "list-and-record",
            "type Row = {\n  value: number,\n}\n\ncomponent App:\n  state rows: Row[] = [Row(value=1)]\n  view:\n    canvas surface=paint(rows)\n",
            &["function list(", "function record(", "function span("],
            ("[[[1]]]", "view.getUint32(28,true)===1 && view.getFloat64(view.getUint32(24,true),true)===1"),
        ),
    ] {
        let app = temp.path().join(name);
        probe_app(&app, source);
        compile_probe(&app, PROBE_RUN);
        for development in [false, true] {
            let out = temp.path().join(format!("{name}-{development}"));
            let result = publish_probe(&app, &out, development);
            assert_eq!(result.exit_code, 0, "{:?}", result.findings);
            let file = published_drawer(&result.result, ".js");
            println!("{name}/{development} carrier: {} raw, {} Brotli", file["raw"], file["brotli"]);
            let carrier = fs::read_to_string(out.join(file["file"].as_str().unwrap())).unwrap();
            for helper in [
                "function boolean(", "function text(", "const drawEncoder",
                "function list(", "function record(", "function span(",
            ] {
                if carrier.contains(helper) != helpers.contains(&helper) {
                    failures.push(format!("{name}/{development}: unexpected selection of {helper}"));
                }
            }
            let (args, condition) = check;
            let script = out.join("pack-probe.mjs");
            fs::write(&script, format!(
                "{carrier}\nconst input=drawLayouts[0][1]({args},{{width:1,height:1}},1);
                const view=new DataView(input);
                if(!({condition})) throw Error('incorrect packed value');"
            )).unwrap();
            let probe = std::process::Command::new("bun").arg(&script).output().unwrap();
            assert!(probe.status.success(), "{}", String::from_utf8_lossy(&probe.stderr));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
