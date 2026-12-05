use super::*;

#[test]
fn window_mode_script_bytes() {
    fn accepts(delta: isize, limit: isize) -> bool {
        delta <= limit
    }
    fn script_bytes(html: &str) -> (usize, usize) {
        use std::io::Write;
        let script: String = html
            .split("<script>")
            .skip(1)
            .map(|part| part.split_once("</script>").unwrap().0)
            .collect();
        let mut compressed = Vec::new();
        if !script.is_empty() {
            let mut writer = brotli::CompressorWriter::new(&mut compressed, 4096, 11, 22);
            writer.write_all(script.as_bytes()).unwrap();
        }
        (script.len(), compressed.len())
    }
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    let mut failures = Vec::new();
    for kind in ["static", "controls", "changing-pin"] {
        let controls = if kind != "static" {
            "      input type=\"checkbox\" checked=on input=edit aria-label=\"Checked\"\n"
        } else {
            ""
        };
        for development in [false, true] {
            let mut readings: Vec<(usize, usize)> = Vec::new();
            let mut documents = Vec::new();
            let pin = if kind == "changing-pin" {
                format!("      column {PIN} gap=\"space\"\n")
            } else {
                String::new()
            };
            for dynamic in [false, true] {
                let action = if dynamic { WINDOW_PRESS } else { "" };
                let button = if dynamic {
                    "      button \"Roomy\" press=flip\n"
                } else {
                    "      button \"Roomy\"\n"
                };
                fixture(&app, &format!("component App\n  state on = false\n  action edit(v: bool)\n    on = v\n{action}  view\n    column gap=\"space\"\n{controls}{pin}{button}"));
                let out = temp
                    .path()
                    .join(format!("bytes-{kind}-{development}-{dynamic}"));
                let result = exact_static_web::build(&exact_static_web::Build {
                    app: app.clone(),
                    out: out.clone(),
                    development,
                    fragment: None,
                });
                assert_eq!(result.exit_code, 0, "{:?}", result.findings);
                let files = result.result["files"].as_array().unwrap();
                let entry = files
                    .iter()
                    .find(|row| row["file"] == "index.html")
                    .unwrap();
                documents.push(entry["brotli"].as_i64().unwrap() as isize);
                let html = std::fs::read_to_string(out.join("index.html")).unwrap();
                if kind == "static" && !development && dynamic {
                    use sha2::{Digest, Sha256};
                    let seed = (0..8)
                        .map(|i| format!("{:x}", Sha256::digest([i])))
                        .collect::<String>();
                    let grown = format!("{html}<script>/*{seed}*/</script>");
                    let seeded = script_bytes(&grown).1 as isize - readings[0].1 as isize;
                    assert!(!accepts(seeded, 257), "seeded script fits: {seeded} bytes");
                    println!("seeded literal script refused {seeded} more Brotli bytes");
                }
                readings.push(script_bytes(&html));
            }
            let [literal, dynamic] = readings.as_slice() else {
                unreachable!()
            };
            let delta = dynamic.1 as isize - literal.1 as isize;
            println!("window script fixture={kind} development={development} literal={literal:?} dynamic={dynamic:?} brotli_delta={delta}");
            // The dynamic page's button is a press beside its checkbox, so the page is admitted
            // (LLP 1172.011.000 §9): it records each checkbox change and each press made before
            // its handlers attach, and delivers them in order. The literal page has no press,
            // is outside admission and links no recorder. The same facts of their structure cut
            // both pages' writers, so the allowance is the recorder, the drain and the bound
            // delivery alone: 524 and 502 Brotli bytes, read from the pages.
            let limit = if development {
                20
            } else if kind == "static" {
                257
            } else if kind == "controls" {
                524
            } else {
                502
            };
            if !accepts(delta, limit) {
                failures.push((kind, development, "script", delta, limit));
            }
            let document_delta = documents[1] - documents[0];
            println!("window document fixture={kind} development={development} brotli={documents:?} delta={document_delta}");
            // The dynamic pin also exposes a button before the mode handler is ready,
            // and carries an inline script hash in its static <meta> CSP (LLP 1210.004 D3).
            let document_limit = if !development && kind == "static" {
                363
            } else if !development && kind == "changing-pin" {
                565
            } else {
                limit
            };
            if (development || kind != "controls") && !accepts(document_delta, document_limit) {
                failures.push((
                    kind,
                    development,
                    "document",
                    document_delta,
                    document_limit,
                ));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "window-mode script exceeds its Brotli allowance: {failures:?}"
    );
}

const WINDOW_LIFECYCLE: &str = r#"component App
  state shown = false
  action change
    setMode("density", "roomy")
  action mount
    shown = not shown
  view
    column gap="space" testId="reader"
      button "Change" press=change testId="change"
      button "Mount" press=mount testId="mount"
      if shown
        column gap="space" testId="late-branch"
      for item in (shown ? ["Late"] : []) key=item
        column gap="space" testId="late-row"
          text item
"#;

#[test]
#[ignore = "browser publication matrix"]
fn window_lifecycle_publications() {
    let out = std::path::PathBuf::from(std::env::var_os("EXACT_MODE_PINS_OUT").unwrap());
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    let view = "  view\n    column gap=\"space\" testId=\"reader\"\n";
    assert_eq!(WINDOW_LIFECYCLE.matches(view).count(), 1);
    let routed = r#"  action next
    nav = push(nav, "/detail")
  view
    main navigationKey=`${top(nav).id}` navigationBack="back" gap="space" testId="reader"
      button "Next" press=next testId="next"
      for tab in nav.tabs key=tab.name
        for entry in tab.stack key=entry.id
          column navigationKey=`${entry.id}`
            if entry.name == "detail"
              column gap="space" testId="late-route"
"#;
    for development in [false, true] {
        fixture(&app, WINDOW_LIFECYCLE);
        build(
            &app,
            &out.join(format!("window-late-{development}")),
            development,
        );
        fixture(
            &app,
            &format!(
                "routes nav\n  tab home \"/\"\n    detail \"/detail\"\n  tab other \"/other\"\n\n{}",
                WINDOW_LIFECYCLE.replacen(view, routed, 1)
            ),
        );
        build(
            &app,
            &out.join(format!("window-route-{development}")),
            development,
        );
    }
}

const WINDOW_BATCH: &str = r#"component App
  state on = false
  action twice
    setMode("density", "roomy")
    setMode("tone", "strong")
  action both
    setMode("density", "compact")
    on = not on
  action unchanged
    setMode("density", "roomy")
    setMode("density", "compact")
  view
    column gap="space" testId="reader"
      button "Twice" press=twice testId="twice"
      button "Both" press=both testId="both"
      button "Unchanged" press=unchanged testId="unchanged"
      column -exact-mode=(on ? "density=roomy" : "density=compact") gap="space" testId="boundary"
        column -exact-mode="density=compact" gap="space" testId="child"
"#;

#[test]
#[ignore = "browser publication matrix"]
fn window_batch_publications() {
    let out = std::path::PathBuf::from(std::env::var_os("EXACT_MODE_PINS_OUT").unwrap());
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    fixture(&app, WINDOW_BATCH);
    std::fs::write(
        app.join("app.forma"),
        DESIGN.replace(
            "compact | roomy\n",
            "compact | roomy\n  tone = soft | strong\n",
        ),
    )
    .unwrap();
    for dev in [false, true] {
        build(&app, &out.join(format!("window-batch-{dev}")), dev);
    }
}

const WINDOW_REFUSALS: &str = r#"component App
  state count = 0
  state zero = 0
  state unknown = "unknown"
  state shown = true
  action accept
    setMode("density", "roomy")
  action reset
    setMode("density", "compact")
  action badAxis
    count = count + 1
    setMode("density", "compact")
    setMode(unknown, "compact")
  action badValue
    count = count + 1
    setMode("density", "compact")
    setMode("density", unknown)
  action badFirst
    setMode(unknown, "roomy")
    count = count + 1
    setMode("density", "compact")
  action refuse
    setMode("density", "compact")
    count = count / zero
  action remove
    shown = not shown
  view
    column gap="space" testId="reader"
      button "Accept" press=accept testId="accept"
      button "Reset" press=reset testId="reset"
      button "Bad axis" press=badAxis testId="bad-axis"
      button "Bad value" press=badValue testId="bad-value"
      button "Bad first" press=badFirst testId="bad-first"
      button "Refuse" press=refuse testId="refuse"
      button "Remove" press=remove testId="remove"
      text `${count}` testId="count"
      if shown
        column -exact-mode="tone=strong" gap="space" testId="removable"
"#;

#[test]
#[ignore = "browser publication matrix"]
fn window_refusal_publications() {
    use exact_engine_api::{Event, Verdict};
    let out = std::path::PathBuf::from(std::env::var_os("EXACT_MODE_PINS_OUT").unwrap());
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    fixture(&app, WINDOW_REFUSALS);
    std::fs::write(
        app.join("app.forma"),
        DESIGN.replace(
            "compact | roomy\n",
            "compact | roomy\n  tone = soft | strong\n",
        ),
    )
    .unwrap();
    let mut engine = contract::compile_path(&app.join("app.contract"))
        .map_err(|e| e.to_string())
        .map(|p| {
            exact_engine_api::host_seams::web_runtime::WebEngine::from_decoded_plan(
                p,
                1,
                exact_engine_api::Viewport {
                    width: 390.0,
                    height: 844.0,
                    font: 17.0,
                },
            )
            .with_app_dir(
                std::path::Path::new(&app.join("app.contract"))
                    .parent()
                    .unwrap()
                    .to_path_buf(),
            )
        })
        .unwrap();
    engine.open("/").unwrap();
    let node = |engine: &mut Interim, id: &str| {
        let Answered::Node(Some(node)) =
            engine.sync(Question::Find { test_id: id.into() }).unwrap()
        else {
            panic!("missing {id}")
        };
        node
    };
    let mut readings = Vec::new();
    for id in ["bad-axis", "bad-value", "bad-first"] {
        for button in ["accept", id] {
            let node = node(&mut engine, button);
            assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
            assert_eq!(engine.run(), Verdict::Accepted);
        }
        let reader = node(&mut engine, "reader");
        let count = node(&mut engine, "count");
        let Answered::Texts(count) = engine.sync(Question::Text { node: count }).unwrap() else {
            panic!("missing count")
        };
        let gap = &engine.style_trace(reader, "row_gap").unwrap()[0].value;
        let tuple = engine
            .read_development(|runner, _, _| {
                Ok(runner
                    .modes()
                    .into_iter()
                    .map(|(axis, value)| format!("{axis}={value}"))
                    .collect::<Vec<_>>()
                    .join(" "))
            })
            .unwrap();
        readings.push(serde_json::json!({"count": count[0], "gap": gap, "tuple": tuple}));
    }
    engine
        .read_development(|runner, _, _| {
            assert_eq!(
                runner
                    .journal()
                    .filter(|line| line.contains("setMode(") && line.contains("refused"))
                    .count(),
                3
            );
            Ok(())
        })
        .unwrap();
    drop(engine);
    std::fs::write(
        out.join("window-invalid-expected.json"),
        serde_json::to_string(&readings).unwrap(),
    )
    .unwrap();
    for dev in [false, true] {
        build(&app, &out.join(format!("window-refusal-{dev}")), dev);
        for id in ["window-a", "window-b"] {
            let result = exact_static_web::build(&exact_static_web::Build {
                app: app.clone(),
                out: out.join(format!("window-fragment-{id}-{dev}")),
                development: dev,
                fragment: Some(id.into()),
            });
            assert_eq!(result.exit_code, 0, "{:?}", result.findings);
        }
    }
}

#[test]
#[ignore = "browser publication matrix"]
fn window_cold_publications() {
    let out = std::path::PathBuf::from(std::env::var_os("EXACT_MODE_PINS_OUT").unwrap());
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    for (initial, axis) in [("compact", "compact | roomy"), ("roomy", "roomy | compact")] {
        for setter in [false, true] {
            let action = if setter { WINDOW_PRESS } else { "" };
            let button = if setter { FLIP } else { "" };
            fixture(
                &app,
                &format!("component App\n{action}  view\n    column gap=\"space\" testId=\"reader\"\n{button}"),
            );
            std::fs::write(
                app.join("app.forma"),
                DESIGN.replace("compact | roomy", axis),
            )
            .unwrap();
            let mut engine = contract::compile_path(&app.join("app.contract"))
                .map_err(|e| e.to_string())
                .map(|p| {
                    exact_engine_api::host_seams::web_runtime::WebEngine::from_decoded_plan(
                        p,
                        1,
                        exact_engine_api::Viewport {
                            width: 390.0,
                            height: 844.0,
                            font: 17.0,
                        },
                    )
                    .with_app_dir(
                        std::path::Path::new(&app.join("app.contract"))
                            .parent()
                            .unwrap()
                            .to_path_buf(),
                    )
                })
                .unwrap();
            engine.open("/").unwrap();
            let Answered::Node(Some(reader)) = engine
                .sync(Question::Find {
                    test_id: "reader".into(),
                })
                .unwrap()
            else {
                panic!("missing cold reader")
            };
            let gap = if initial == "compact" { "4px" } else { "8px" };
            assert_eq!(engine.style_trace(reader, "row_gap").unwrap()[0].value, gap);
            for dev in [false, true] {
                let html = build(
                    &app,
                    &out.join(format!("window-cold-{initial}-{setter}-{dev}")),
                    dev,
                );
                if !setter && !dev {
                    assert!(!html.contains("<script"));
                }
                if setter {
                    assert!(html.contains(&format!("<body data-exact-mode=\"density={initial}\">")));
                }
            }
        }
    }
}

#[test]
fn window_mode_names_tokens_with_incompatible_shapes() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    fixture(
        &app,
        &format!("component App\n{WINDOW_PRESS}  view\n    column box-shadow=\"shade\"\n{FLIP}"),
    );
    for dev in [false, true] {
        let design = "forma shapes\n\naxes\n  density = compact | roomy\n\ntheme\n  shade: box-shadow = 0 1px 3px #000000\n    when density=roomy: 0 1px 4px #111111";
        std::fs::write(app.join("app.forma"), format!("{design}\n")).unwrap();
        build(&app, &temp.path().join(format!("same-shape-{dev}")), dev);

        std::fs::write(
            app.join("app.forma"),
            format!("{design}, 0 2px 4px #222222\n"),
        )
        .unwrap();
        let output = temp.path().join(format!("different-shape-{dev}"));
        let result = exact_static_web::build(&exact_static_web::Build {
            app: app.clone(),
            out: output.clone(),
            development: dev,
            fragment: None,
        });
        assert_ne!(result.exit_code, 0);
        assert!(!output.exists());
        assert!(
            result.findings.iter().any(|finding| {
                finding.message.contains(
                    "style box_shadow reads token \"shade\" with different declaration shapes",
                )
            }),
            "{:?}",
            result.findings
        );
    }
}

#[test]
#[ignore = "browser publication matrix"]
fn window_repair_publications() {
    use exact_engine_api::{Event, Verdict};
    let out = std::path::PathBuf::from(std::env::var_os("EXACT_MODE_PINS_OUT").unwrap());
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    let shell = r#"routes nav
  tab home "/"
    detail "/detail"
  tab other "/other"

component App
  state zero = 0
  action flip
    setMode("density", "roomy")
    nav = push(nav, "/detail")
  action refuse
    zero = 1 / zero
  view
    main navigationKey=`${top(nav).id}` gap="space" testId="reader"
      input aria-label="Draft" blur=refuse testId="field"
      button "Next" press=flip testId="flip"
      for tab in nav.tabs key=tab.name
        for entry in tab.stack key=entry.id
          column navigationKey=`${entry.id}`
            text entry.name
"#;
    let dialog = r#"component App
  state shown = false
  action flip
    shown = true
    setMode("density", "roomy")
    setMode("tone", "strong")
    showModal("notice")
  view
    column gap="space" testId="reader"
      button "Popover" popovertarget="notice" testId="popover"
      button "Dialog" press=flip testId="flip"
      dialog id="notice" popover="manual" background-color="transparent" testId="dialog"
        text "Notice"
      column -exact-mode=(shown ? "tone=soft" : "tone=strong") gap="space" testId="pin"
"#;
    let scheme = format!("component App\n{WINDOW_PRESS}  view\n    column color-scheme=\"light\" color=\"ink\"\n{FLIP}      column\n        text \"Inherit\" color-scheme=\"dark\" testId=\"reader\"\n");
    let caret = r#"component App
  state shown = false
  action flip
    setMode("density", "roomy")
  action mount
    shown = true
  view
    column caret-color="caret" testId="parent"
      button "Roomy" press=flip testId="flip"
      button "Mount" press=mount testId="mount"
      if shown
        input -exact-mode="density=compact" aria-label="Caret" testId="reader"
"#;
    let retirement = format!(
        "component App\n{WINDOW_PRESS}  view\n    column gap=\"space\" testId=\"reader\"\n{FLIP}"
    );
    for (name, source) in [
        ("dialog", dialog),
        ("nested", shell),
        ("scheme", &scheme),
        ("retirement", &retirement),
        ("caret", caret),
    ] {
        fixture(&app, source);
        let design = format!("{}  ink = light-dark(#111111, #222222)\n    when density=roomy: light-dark(#aaaaaa, #bbbbbb)\n  caret = #112233\n    when density=roomy: #aabbcc\n", DESIGN.replace("compact | roomy\n", if name=="dialog" { "compact | roomy\n  tone = soft | strong\n" } else { "compact | roomy\n" }));
        std::fs::write(app.join("app.forma"), design).unwrap();
        let mut engine = contract::compile_path(&app.join("app.contract"))
            .map_err(|e| e.to_string())
            .map(|p| {
                exact_engine_api::host_seams::web_runtime::WebEngine::from_decoded_plan(
                    p,
                    1,
                    exact_engine_api::Viewport {
                        width: 390.0,
                        height: 844.0,
                        font: 17.0,
                    },
                )
                .with_app_dir(
                    std::path::Path::new(&app.join("app.contract"))
                        .parent()
                        .unwrap()
                        .to_path_buf(),
                )
            })
            .unwrap();
        engine.open("/").unwrap();
        let press = |engine: &mut Interim, id: &str| {
            let Answered::Node(Some(node)) =
                engine.sync(Question::Find { test_id: id.into() }).unwrap()
            else {
                panic!("missing {id}")
            };
            assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
            assert_eq!(engine.run(), Verdict::Accepted);
        };
        if matches!(name, "nested" | "scheme" | "caret") {
            press(&mut engine, "flip");
            if name == "caret" {
                press(&mut engine, "mount");
            }
        }
        let property = match name {
            "scheme" => "text_color",
            "caret" => "caret_color",
            _ => "row_gap",
        };
        let Answered::Node(Some(node)) = engine
            .sync(Question::Find {
                test_id: "reader".into(),
            })
            .unwrap()
        else {
            panic!("{name} missing reader")
        };
        let value = match name {
            "scheme" => resolved_ink(&mut engine, "reader").unwrap(),
            "caret" => resolved_color(
                &mut engine,
                "reader",
                exact_style_api::StyleId::CaretColor,
                None,
            )
            .unwrap(),
            _ => engine.style_trace(node, property).unwrap()[0].value.clone(),
        };
        drop(engine);
        std::fs::write(
            out.join(format!("window-repair-{name}.json")),
            serde_json::to_string(&value).unwrap(),
        )
        .unwrap();
        for dev in [false, true] {
            build(&app, &out.join(format!("window-repair-{name}-{dev}")), dev);
        }
    }
}

#[test]
#[ignore = "browser publication matrix"]
fn window_effect_publications() {
    let out = std::path::PathBuf::from(std::env::var_os("EXACT_MODE_PINS_OUT").unwrap());
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    for (effect, prelude, declarations, value) in [
        ("clock", "", "  state count = 0\n  action tick\n    count = count + 1\n  task once when armed\n    after(50, tick)\n", "${count}"),
        ("delivery", "shape Answer\n  title: string\nsource read() as shape Answer\n  url \"https://mode.example/read\"\n", "  resource answer = read() when armed as shape Answer else empty()\n", "${answer.title}"),
    ] {
        fixture(&app, &format!("{prelude}component App\n  state armed = false\n  action flip\n    setMode(\"density\", \"roomy\")\n    armed = true\n{declarations}  view\n    column gap=\"space\" testId=\"reader\"\n{FLIP}      text `{value}` testId=\"effect\"\n"));
        for dev in [false, true] {
            build(&app, &out.join(format!("window-effect-{effect}-{dev}")), dev);
        }
    }
}

#[test]
#[ignore = "browser publication matrix"]
fn window_order_publications() {
    let out = std::path::PathBuf::from(std::env::var_os("EXACT_MODE_PINS_OUT").unwrap());
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    let modal = r#"component App
  state count = 0
  action flip
    setMode("density", "roomy")
    showModal("notice")
    showModal("fail")
  action tone
    count = count + 1
    setMode("tone", "strong")
  view
    column gap="space" testId="reader"
      button "Outer" press=flip testId="flip"
      button "Inner" press=tone testId="tone"
      text `${count}` testId="count"
      dialog id="notice" background-color="transparent" testId="dialog"
        input aria-label="Focus" testId="focus"
      dialog id="fail" popover="manual" background-color="transparent" testId="fail"
        text "Second"
"#;
    let focus = r#"input aria-label="Focus" testId="focus""#;
    assert_eq!(modal.matches(focus).count(), 1);
    let modal_authored = modal.replacen(
        focus,
        r#"input aria-label="Focus" focus=tone testId="focus""#,
        1,
    );
    let registry = r#"shape Window
  width: number
component App
  resource viewport = exactViewport() as shape Window
  state shown = true
  action flip
    shown = not shown
    setMode("density", "roomy")
    showModal("notice")
  view
    column gap="space" testId="reader"
      button "Dialog" press=flip testId="flip"
      dialog id="notice" popover="manual" background-color="transparent" testId="dialog"
        text "Notice"
      text `${viewport.width}`
      if shown
        column -exact-mode="tone=strong" gap="space" testId="pin"
"#;
    let focusout = r#"component App
  state shown = true
  state zero = 0
  action flip
    setMode("density", "roomy")
    shown = false
  action refuse
    zero = 1 / zero
  view
    column gap="space" testId="reader"
      button "Remove" press=flip testId="flip"
      if shown
        input aria-label="Focus" focusout=refuse testId="field"
"#;
    let depth = r#"component App
  state count = 0
  state outside = 0
  state zero = 0
  action flip
    outside = 1
    setMode("density", "roomy")
    showModal("notice")
    showModal("fail")
  action middle
    count = count + 1
    setMode("tone", "strong")
    showModal("middle")
  action refuse
    setMode("emphasis", "high")
    zero = 1 / zero
  action sibling
    count = count + 1
    setMode("emphasis", "high")
  view
    column gap="space" testId="reader"
      button "Outer" press=flip testId="flip"
      button "Middle" press=middle testId="middle"
      button "Refuse" press=refuse testId="refuse"
      button "Sibling" press=sibling testId="sibling"
      text `${count}` testId="count"
      text `${outside}` testId="outside"
      dialog id="notice" background-color="transparent"
        input aria-label="Outer focus" testId="focus"
      dialog id="middle" background-color="transparent"
        input aria-label="Middle focus" testId="middle-focus"
      dialog id="fail" popover="manual" background-color="transparent" testId="fail"
        text "Final"
"#;
    let one_axis = r#"component App
  state shown = false
  state zero = 0
  action flip
    shown = true
    setMode("density", "roomy")
    showModal("notice")
  action early
    setMode("density", "roomy")
    zero = 1 / zero
  view
    column gap="space" testId="reader"
      button "Dialog" press=flip testId="flip"
      button "Early refusal" press=early testId="early"
      dialog id="notice" popover="manual" background-color="transparent" testId="dialog"
        text "Notice"
      column -exact-mode=(shown ? "density=roomy" : "density=compact") gap="space" testId="pin"
"#;
    let modal_call = "    showModal(\"notice\")\n";
    assert_eq!(one_axis.matches(modal_call).count(), 1);
    let local_pin = one_axis.replacen(modal_call, "", 1);
    for (name, source, extra_axes) in [
        ("modal", modal, "  tone = soft | strong\n"),
        (
            "modal-authored",
            &modal_authored,
            "  tone = soft | strong\n",
        ),
        ("registry", registry, "  tone = soft | strong\n"),
        ("focusout", focusout, ""),
        (
            "depth",
            depth,
            "  tone = soft | strong\n  emphasis = low | high\n",
        ),
        ("one-axis", one_axis, ""),
        ("local-pin", &local_pin, ""),
    ] {
        fixture(&app, source);
        std::fs::write(
            app.join("app.forma"),
            DESIGN.replace(
                "compact | roomy\n",
                &format!("compact | roomy\n{extra_axes}"),
            ),
        )
        .unwrap();
        for dev in [false, true] {
            build(&app, &out.join(format!("window-order-{name}-{dev}")), dev);
        }
    }
}
