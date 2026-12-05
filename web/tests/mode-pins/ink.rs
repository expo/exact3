use super::*;

const THREE_MODES: &str = "forma ink\n\naxes\n  density = compact | roomy | wide\n\ntheme\n";

#[test]
#[ignore = "browser publication matrix"]
fn window_ink_publications() {
    use exact_engine_api::{Event, Verdict};
    let out = std::path::PathBuf::from(std::env::var_os("EXACT_MODE_PINS_OUT").unwrap());
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    let mut expected = serde_json::Map::new();
    for (kind, extra) in [
        ("spacing", ""),
        ("contrast", "    when density=roomy tone=strong: #334455\n"),
    ] {
        for (start, tone, shown) in [
            ("mounted", "soft | strong", true),
            ("late", "soft | strong", false),
            ("rebuilt", "strong | soft", true),
        ] {
            let source = format!(
                r#"component App
  state shown = {shown}
  action change
    setMode("tone", "strong")
  action mount
    shown = true
  view
    column color="ink" testId="owner"
      button "Change" press=change testId="change"
      button "Mount" press=mount testId="mount"
      if shown
        column -exact-mode="density=roomy" gap="space" testId="pin"
          text "Inherited" testId="reader"
"#
            );
            fixture(&app, &source);
            let design = format!(
                "forma window-ink\n\naxes\n  density = compact | roomy\n  tone = {tone}\n\ntheme\n  space = 4px\n    when density=roomy: 8px\n  ink = #112233 scheme=fixed\n    when tone=strong: #aabbcc\n{extra}"
            );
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
            let read = |engine: &mut Interim| {
                [
                    resolved_ink(engine, "owner"),
                    resolved_ink(engine, "reader"),
                ]
            };
            let mut phases = vec![read(&mut engine)];
            if start != "rebuilt" {
                for target in ["change", "mount"] {
                    let Answered::Node(Some(node)) = engine
                        .sync(Question::Find {
                            test_id: target.into(),
                        })
                        .unwrap()
                    else {
                        panic!("missing {target}");
                    };
                    assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
                    assert_eq!(engine.run(), Verdict::Accepted);
                    phases.push(read(&mut engine));
                }
            }
            expected.insert(format!("{kind}-{start}"), serde_json::json!(phases));
            for dev in [false, true] {
                build(
                    &app,
                    &out.join(format!("window-ink-{kind}-{start}-{dev}")),
                    dev,
                );
            }
        }
    }
    std::fs::write(
        out.join("window-ink.json"),
        serde_json::to_vec(&expected).unwrap(),
    )
    .unwrap();
}

#[test]
#[ignore = "browser publication matrix"]
fn inherited_keyword_publications() {
    use exact_engine_api::{Event, Verdict};
    let out = std::path::PathBuf::from(std::env::var_os("EXACT_MODE_PINS_OUT").unwrap());
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    for on in [false, true] {
        let mut source = format!(
            "component App\n  state on = {on}\n  action flip\n    on = not on\n  view\n    column color-scheme=\"light\"\n{FLIP}      column color=\"ink\"\n"
        );
        let mut ids = Vec::new();
        for keyword in ["inherit", "unset", "currentColor"] {
            source.push_str(&format!(
                "        column color=\"{keyword}\" testId=\"via-{keyword}\"\n          column color-scheme=(on ? \"light\" : \"dark\")\n            text \"Scheme\" testId=\"scheme-{keyword}\"\n          column {PIN}\n            text \"Pin\" testId=\"pin-{keyword}\"\n"
            ));
            ids.extend([format!("scheme-{keyword}"), format!("pin-{keyword}")]);
        }
        fixture(&app, &source);
        std::fs::write(
            app.join("app.forma"),
            format!(
                "{DESIGN}  ink = light-dark(#112233, #aabbcc)\n    when density=roomy: light-dark(#334455, #ccddee)\n"
            ),
        )
        .unwrap();
        for dev in [false, true] {
            build(&app, &out.join(format!("ink-keywords-{on}-{dev}")), dev);
        }
        if on {
            continue;
        }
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
        let read = |engine: &mut Interim| -> Vec<_> {
            ids.iter()
                .map(|id| resolved_ink(engine, id).unwrap())
                .collect()
        };
        let before = read(&mut engine);
        assert_eq!(before, ["#aabbcc", "#112233"].repeat(3));
        let Answered::Node(Some(node)) = engine
            .sync(Question::Find {
                test_id: "flip".into(),
            })
            .unwrap()
        else {
            panic!("missing flip");
        };
        assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
        assert_eq!(engine.run(), Verdict::Accepted);
        let after = read(&mut engine);
        assert_eq!(after, ["#112233", "#334455"].repeat(3));
        std::fs::write(
            out.join("ink-keywords.json"),
            serde_json::to_vec(&(ids, [before, after])).unwrap(),
        )
        .unwrap();
    }
}

#[test]
#[ignore = "browser publication matrix"]
fn reachable_ink_publications() {
    let out = std::path::PathBuf::from(std::env::var_os("EXACT_MODE_PINS_OUT").unwrap());
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    let design = "forma reach\n\naxes\n  density = compact | roomy\n  tone = soft | strong\n\ntheme\n  space = 4px\n    when density=roomy: 8px\n  fixed = #112233\n  ink = #112233 scheme=fixed\n    when tone=strong: #aabbcc\n    when density=roomy tone=strong: #334455\n";
    let mut readings = Vec::new();
    for (kind, owner, outer, inner) in [
        ("space", "ink", "", PIN),
        ("fixed", "fixed", "", "color-scheme=\"dark\""),
        (
            "literal-over-changing",
            "moving",
            PIN,
            "-exact-mode=\"density=compact\"",
        ),
        (
            "correlated",
            "ink",
            PIN,
            "-exact-mode=(on ? \"tone=strong\" : \"tone=soft\")",
        ),
    ] {
        for on in [false, true] {
            let source = format!(
                "component App\n  state on = {on}\n  action flip\n    on = not on\n  view\n    column color-scheme=\"light\"\n{FLIP}      input type=\"checkbox\" checked=on aria-label=\"On\"\n      column color=\"{owner}\"\n        column {outer}\n          column {inner} gap=\"space\" testId=\"pin\"\n            text \"Inherited\" testId=\"reader\"\n"
            );
            fixture(&app, &source);
            let extra = if kind == "literal-over-changing" {
                "  moving = #112233 scheme=fixed\n    when density=roomy: #aabbcc\n"
            } else {
                ""
            };
            std::fs::write(app.join("app.forma"), format!("{design}{extra}")).unwrap();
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
            readings.push((kind, on, resolved_ink(&mut engine, "reader").unwrap()));
            for dev in [false, true] {
                build(&app, &out.join(format!("ink-reach-{kind}-{on}-{dev}")), dev);
            }
        }
    }
    std::fs::write(
        out.join("ink-reach.json"),
        serde_json::to_vec(&readings).unwrap(),
    )
    .unwrap();
}

#[test]
#[ignore = "browser publication matrix"]
fn tint_boundary_publications() {
    let out = std::path::PathBuf::from(std::env::var_os("EXACT_MODE_PINS_OUT").unwrap());
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    let mut expected = Vec::new();
    for on in [false, true] {
        let source = format!(
            r##"component App
  state on = {on}
  action flip
    on = not on
  view
    column color-scheme="light"
{FLIP}      column color="ink"
        column -exact-tint-color="#f09000" testId="tint"
          column color-scheme=(on ? "light" : "dark") testId="scheme"
            text "Scheme text"
          column {PIN} testId="pin"
            text "Pin text"
      column color="quiet"
        column -exact-tint-color="#f09000" testId="spacing-tint"
          column {PIN} gap="space" testId="spacing"
            text "Spacing pin"
"##
        );
        fixture(&app, &source);
        std::fs::write(
            app.join("app.forma"),
            format!("{THREE_MODES}  space = 4px\n    when density=roomy: 8px\n  ink = light-dark(#112233, #aabbcc)\n    when density=roomy: light-dark(#334455, #ccddee)\n  quiet = #223344 scheme=fixed\n    when density=wide: #334455\n"),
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
        let [scheme, pin, spacing] =
            ["scheme", "pin", "spacing"].map(|id| resolved_ink(&mut engine, id).unwrap());
        expected.push(["#f09000".into(), scheme, pin, "#f09000".into(), spacing]);
        for dev in [false, true] {
            build(&app, &out.join(format!("ink-tint-{on}-{dev}")), dev);
        }
    }
    std::fs::write(
        out.join("ink-tint.json"),
        serde_json::to_vec(&expected).unwrap(),
    )
    .unwrap();
}

#[test]
#[ignore = "browser publication matrix"]
fn boundary_control_ink_publications() {
    let out = std::path::PathBuf::from(std::env::var_os("EXACT_MODE_PINS_OUT").unwrap());
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    let mut ids = Vec::new();
    let mut rows = Vec::new();
    for on in [false, true] {
        let mut source = format!(
            "component App\n  state on = {on}\n  action flip\n    on = not on\n  view\n    column color-scheme=\"light\" color=\"ink\"\n{FLIP}      input type=\"checkbox\" checked=on aria-label=\"On\"\n      text (on ? \"On\" : \"Off\") id=\"phase\" testId=\"phase\"\n"
        );
        ids.clear();
        for (kind, boundary) in [
            ("scheme", r#"color-scheme=(on ? "light" : "dark")"#),
            ("pin", PIN),
        ] {
            source.push_str(&format!(
                r##"      link href="#phase" {boundary} testId="{kind}-link"
        column
          text "Phase"
      select value="one" aria-label="Choice" {boundary} testId="{kind}-select"
        option "One" value="one"
      input type="text" value="Draft" aria-label="Draft" {boundary} testId="{kind}-field"
"##
            ));
            ids.extend(["link", "select", "field"].map(|tag| format!("{kind}-{tag}")));
        }
        fixture(&app, &source);
        std::fs::write(
            app.join("app.forma"),
            format!("{THREE_MODES}  ink = #112233 scheme=fixed\n    when density=wide: #334455\n"),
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
        rows.push(
            ids.iter()
                .map(|id| {
                    use exact_style_api::StyleId::TextColor;
                    let Answered::Node(Some(view)) = engine
                        .sync(Question::Find {
                            test_id: id.clone(),
                        })
                        .unwrap()
                    else {
                        panic!("missing {id}");
                    };
                    engine
                        .read_development(|runner, _, _| {
                            let node = runner.kernel().node(view).unwrap();
                            assert!(runner.is_boundary(view), "{id}");
                            assert!(node.style.mask.has(TextColor), "{id} has no implied colour");
                            assert!(
                                !node.style.written.has(TextColor),
                                "{id} has authored colour"
                            );
                            let color = node
                                .style
                                .text_color
                                .resolve(node.color_scheme_dark().unwrap_or(false));
                            assert_eq!(color.0 & 255, 255);
                            Ok(format!("#{:06x}", color.0 >> 8))
                        })
                        .unwrap()
                })
                .collect::<Vec<_>>(),
        );
        drop(engine);
        for dev in [false, true] {
            build(&app, &out.join(format!("ink-controls-{on}-{dev}")), dev);
        }
    }
    assert_eq!(rows, [vec!["#112233"; 6], vec!["#112233"; 6]]);
    std::fs::write(
        out.join("ink-controls.json"),
        serde_json::to_vec(&(ids, rows)).unwrap(),
    )
    .unwrap();
}

#[test]
#[ignore = "browser publication matrix"]
fn edited_pin_ink_publications() {
    let out = std::path::PathBuf::from(std::env::var_os("EXACT_MODE_PINS_OUT").unwrap());
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    let mut expected = Vec::new();
    for on in [false, true] {
        fixture(
            &app,
            &format!(
                r#"component App
  state on = {on}
  action flip
    on = not on
  view
    column color="ink" testId="edit-owner"
{FLIP}      input type="checkbox" checked=on aria-label="On"
      column -exact-mode=(on ? "density=compact" : "density=roomy") testId="edit-pin"
        text "Inherited" testId="edit-reader"
"#
            ),
        );
        let path = app.join("app.forma");
        // The third mode keeps the two equal, reachable slices in the compiled plan.
        let design = format!(
            "{THREE_MODES}  ink = #111111 scheme=fixed\n    when density=roomy: #111111\n    when density=wide: #333333\n"
        );
        std::fs::write(&path, &design).unwrap();
        let mut host = exact_static_web::Design::read(&app).unwrap();
        let edit = host
            .prepare_token_edit("ink", "#222222")
            .expect("accept colour edit");
        let edited = edit.design().to_owned();
        let table = edit.table.clone();
        assert!(host.prepare_token_edit("ink", "4px").is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), design);
        let seed = host.prepare_token_edit("ink", "#111111").unwrap().table;
        host.accept_token_edit(edit).unwrap();
        if !on {
            std::fs::write(
                out.join("ink-edit-tables.json"),
                serde_json::to_vec(&[table, seed]).unwrap(),
            )
            .unwrap();
        }
        for (stage, design) in [("equal", design), ("edited", edited)] {
            std::fs::write(&path, design).unwrap();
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
            expected.push(
                ["edit-owner", "edit-reader"].map(|id| resolved_ink(&mut engine, id).unwrap()),
            );
            for dev in [false, true] {
                build(&app, &out.join(format!("ink-edit-{stage}-{on}-{dev}")), dev);
            }
        }
    }
    assert_eq!(
        expected,
        [
            ["#111111", "#111111"],
            ["#222222", "#111111"],
            ["#111111", "#111111"],
            ["#222222", "#222222"],
        ]
    );
    std::fs::write(
        out.join("ink-edit.json"),
        serde_json::to_vec(&expected).unwrap(),
    )
    .unwrap();
}

#[test]
#[ignore = "browser publication matrix"]
fn wide_scheme_ink_publications() {
    let out = std::path::PathBuf::from(std::env::var_os("EXACT_MODE_PINS_OUT").unwrap());
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    let mut expected = Vec::new();
    for on in [false, true] {
        fixture(
            &app,
            &format!(
                r#"component App
  state on = {on}
  action flip
    on = not on
  view
    column color-scheme="light" color="ink" testId="wide-owner"
{FLIP}      input type="checkbox" checked=on aria-label="On"
      column color-scheme=(on ? "dark" : "light") testId="wide-boundary"
        text "Inherited" testId="wide-reader"
"#
            ),
        );
        std::fs::write(
            app.join("app.forma"),
            format!("{DESIGN}  ink = light-dark(color(display-p3 1 0 0), #ff0000)\n"),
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
                test_id: "wide-reader".into(),
            })
            .unwrap()
        else {
            panic!("missing wide colour reader");
        };
        let light = engine
            .read_development(|runner, _, _| {
                let node = runner.kernel().node(reader).unwrap();
                let row = node.computed(exact_style_api::StyleId::TextColor);
                let exact_style_api::css::RowValue::ColorValue(
                    color @ exact_style_api::css::ColorValue::Wide(id),
                ) = row
                else {
                    panic!("the engine must retain the colour spaces");
                };
                let pair = exact_style_api::css::wide::wide(id).unwrap();
                assert_eq!(color.resolve(false), color.resolve(true));
                assert_eq!(node.color_scheme_dark(), Some(on));
                assert_ne!(pair.light, pair.dark.unwrap());
                Ok(pair.light.css())
            })
            .unwrap();
        expected.push(if on {
            resolved_ink(&mut engine, "wide-reader").unwrap()
        } else {
            light
        });
        for dev in [false, true] {
            build(&app, &out.join(format!("ink-wide-{on}-{dev}")), dev);
        }
    }
    std::fs::write(
        out.join("ink-wide.json"),
        serde_json::to_vec(&expected).unwrap(),
    )
    .unwrap();
}

#[test]
#[ignore = "browser publication matrix"]
fn scheme_only_fragment_publications() {
    let out = std::path::PathBuf::from(std::env::var_os("EXACT_MODE_PINS_OUT").unwrap());
    let host = out.join("fragment-scheme-host");
    std::fs::create_dir_all(&host).unwrap();
    std::fs::write(
        host.join("index.html"),
        r#"<!doctype html><link rel="icon" href="data:,"><body style="color-scheme:light"><main id="scheme-mount"></main>"#,
    )
    .unwrap();
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    fixture(
        &app,
        &format!(
            r##"component App
  state on = false
  action flip
    on = not on
  view
    column box-shadow="0px 1px 2px light-dark(#000000, #ffffff)"
{FLIP}      input type="checkbox" checked=on aria-label="On"
      text (on ? "On" : "Off") color="ink" testId="fragment-text"
"##
        ),
    );
    std::fs::write(
        app.join("app.json"),
        r#"{"name":"Scheme fragment","app":{"name":"Scheme fragment","id":"dev.exact.scheme"},"userInterfaceStyle":"dark"}"#,
    )
    .unwrap();
    std::fs::write(
        app.join("app.forma"),
        "forma fragment\n\ntheme\n  ink = light-dark(#112233, #aabbcc)\n",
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
    let want =
        [false, true].map(|dark| ink_in_scheme(&mut engine, "fragment-text", Some(dark)).unwrap());
    std::fs::write(
        out.join("fragment-scheme.json"),
        serde_json::to_vec(&want).unwrap(),
    )
    .unwrap();
    for development in [false, true] {
        let result = exact_static_web::build(&exact_static_web::Build {
            app: app.clone(),
            out: out.join(format!("fragment-scheme-{development}")),
            development,
            fragment: Some("scheme-mount".into()),
        });
        assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    }
}
