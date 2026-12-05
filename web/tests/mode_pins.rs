use exact_engine_api::host_seams::web_runtime::WebEngine as Interim;
use exact_engine_api::{Answered, Engine, Question};
use exact_style::StyleRead;
use std::path::Path;

fn open_engine(path: &Path) -> Result<Interim, String> {
    contract::compile_path(path)
        .map_err(|e| e.to_string())
        .map(|p| {
            Interim::from_decoded_plan(
                p,
                1,
                exact_engine_api::Viewport {
                    width: 390.0,
                    height: 844.0,
                    font: 17.0,
                },
            )
            .with_app_dir(path.parent().unwrap().to_path_buf())
        })
}

const SOURCE: &str = r#"component App
  view
    column -exact-mode="density=roomy"
      column
        column gap="space" testId="reader"
      column -exact-mode="density=compact" gap="space" testId="nearer"
"#;
const DESIGN: &str = r#"forma pins

axes
  density = compact | roomy

theme
  space = 4px
    when density=roomy: 8px
"#;

fn fixture(app: &Path, source: &str) {
    std::fs::create_dir_all(app).unwrap();
    std::fs::write(app.join("app.contract"), source).unwrap();
    std::fs::write(app.join("app.forma"), DESIGN).unwrap();
    std::fs::write(
        app.join("app.json"),
        r#"{"name":"Static mode pins","app":{"name":"Static mode pins","id":"dev.exact.staticpins"}}"#,
    )
    .unwrap();
}

fn build(app: &Path, out: &Path, development: bool) -> String {
    let result = exact_static_web::build(&exact_static_web::Build {
        app: app.into(),
        out: out.into(),
        development,
        fragment: None,
    });
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    if std::env::var_os("EXACT_MODE_PINS_BYTES").is_some() {
        println!(
            "{} {}",
            out.file_name().unwrap().to_string_lossy(),
            result.result["files"]
        );
    }
    std::fs::read_to_string(out.join("index.html")).unwrap()
}

fn paints(html: &str, target: &str, expected: &str) -> Result<(), String> {
    let marker = format!("data-testid=\"{target}\"");
    let declaration = format!("row-gap:{expected};");
    let (_, tag) = html
        .split_once(&marker)
        .ok_or_else(|| format!("missing {target}"))?;
    let tag = tag.split('>').next().unwrap();
    if !tag.contains(&declaration) {
        return Err(format!("{target} needs {declaration} in {tag}"));
    }
    Ok(())
}

#[test]
fn static_mode_pins_fold_to_the_engines_css_without_release_script() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    fixture(&app, SOURCE);
    let mut engine = open_engine(&app.join("app.contract")).unwrap();
    engine.open("/").unwrap();
    for (target, expected) in [("reader", "8px"), ("nearer", "4px")] {
        let Answered::Node(Some(node)) = engine
            .sync(Question::Find {
                test_id: target.into(),
            })
            .unwrap()
        else {
            panic!("missing engine node {target}");
        };
        assert_eq!(
            engine.style_trace(node, "row_gap").unwrap()[0].value,
            expected
        );
    }
    for dev in [false, true] {
        let html = build(&app, &temp.path().join(format!("site-{dev}")), dev);
        paints(&html, "reader", "8px").unwrap();
        paints(&html, "nearer", "4px").unwrap();
        assert!(!html.contains("var(--exact-token"));
        if !dev {
            assert!(!html.contains("<script"));
        }
        if let Some(output) = std::env::var_os("EXACT_STATIC_PINS_OUT") {
            std::fs::write(Path::new(&output).join(format!("static-{dev}.html")), html).unwrap();
        }
    }
}

#[test]
fn seeded_static_mode_pin_ignored_by_the_emitter_fails_its_css_check() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    let pin = " -exact-mode=\"density=roomy\"";
    assert_eq!(SOURCE.matches(pin).count(), 1);
    fixture(&app, &SOURCE.replacen(pin, "", 1));
    for dev in [false, true] {
        let html = build(&app, &temp.path().join(format!("seed-{dev}")), dev);
        paints(&html, "reader", "4px").unwrap();
        let error = paints(&html, "reader", "8px").unwrap_err();
        assert!(error.starts_with("reader needs row-gap:8px;"), "{error}");
    }
}

const FLIP: &str = "      button \"Flip\" press=flip testId=\"flip\"\n";
const PIN: &str = "-exact-mode=(on ? \"density=roomy\" : \"density=compact\")";
const WINDOW_PRESS: &str = "  action flip\n    setMode(\"density\", \"roomy\")\n";

#[test]
#[ignore = "browser publication matrix"]
fn window_modes_publish_engine_readings() {
    let out = std::path::PathBuf::from(
        std::env::var_os("EXACT_MODE_PINS_OUT").expect("browser publication directory"),
    );
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    let mut refusals = Vec::new();
    for placement in ["plain", "scroll", "route", "tabs", "viewport"] {
        for size in [8, 512] {
            for pins in [false, true] {
                let mut source = String::from("component App\n  state on = false\n  state quiet = false\n  action flip\n    setMode(\"density\", on ? \"compact\" : \"roomy\")\n    on = not on\n  action idle\n    quiet = not quiet\n  view\n    column gap=\"space\" testId=\"reader\"\n      button \"Flip\" press=flip testId=\"flip\"\n      button \"Idle\" press=idle testId=\"idle\"\n");
                if matches!(placement, "route" | "tabs") {
                    let header = if placement == "tabs" {
                        "routes nav\n  tab home \"/\"\n  tab other \"/other\"\n\n"
                    } else {
                        "routes nav\n  tab home \"/\"\n\n"
                    };
                    source.insert_str(0, header);
                    if placement == "tabs" {
                        let root = "    column gap=\"space\" testId=\"reader\"";
                        assert_eq!(source.matches(root).count(), 1);
                        source = source.replacen(
                        root,
                        r#"    main navigationKey=`${top(nav).id}` gap="space" testId="reader""#,
                        1,
                    );
                    }
                }
                if placement == "viewport" {
                    let root = "component App\n";
                    assert_eq!(source.matches(root).count(), 1);
                    source = source.replacen(
                        root,
                        "shape Window\n  width: number\ncomponent App\n  resource viewport = exactViewport() as shape Window\n",
                        1,
                    );
                    source.push_str("      text `${viewport.width}`\n");
                    if !pins {
                        source.push_str(
                            "      for row in [\"Viewport row\"] key=row\n        text row\n",
                        );
                    }
                }
                let mut ids = vec!["reader"];
                if pins {
                    source.push_str("      column -exact-mode=\"density=compact\" gap=\"space\" aria-label=(quiet ? \"Changed label\" : \"/*mode.accept*/\") testId=\"same\"\n      column -exact-mode=\"tone=strong\" gap=\"space\" testId=\"other\"\n      for item in [\"Row\"] key=item\n        column -exact-mode=(item == \"Row\" ? \"density=compact\" : \"density=roomy\") gap=\"space\" testId=\"row\"\n");
                    source.push_str("      for item in [\"First\", \"Second\"] key=item\n        column -exact-mode=\"density=compact\" gap=\"space\" aria-label=(item == \"Second\" ? (quiet ? \"Changed second\" : \"Second\") : \"First\") testId=`fixed-${item}`\n      column -exact-mode=\"density=compact\" gap=\"space\" aria-label=(quiet ? \"Changed fourth\" : \"Fourth\") testId=\"watch-all\"\n");
                    ids.extend(["same", "other", "row"]);
                }
                source.push_str("      column testId=\"retained\"\n");
                let scroll = placement == "scroll";
                let indent = if scroll {
                    source.push_str("        scroll height=40 overflow=\"auto\"\n");
                    "          "
                } else {
                    "        "
                };
                for index in 0..size - 1 - usize::from(scroll) {
                    let text = if index == 0 {
                        "for(const node of old.values())node.remove();".into()
                    } else {
                        index.to_string()
                    };
                    source.push_str(&format!(
                        "{indent}text \"{text}\" testId=\"retained-{index}\"\n"
                    ));
                }
                fixture(&app, &source);
                std::fs::write(
                    app.join("app.forma"),
                    DESIGN.replace(
                        "compact | roomy\n",
                        "compact | roomy\n  tone = soft | strong\n",
                    ),
                )
                .unwrap();
                let label = format!("window-{placement}-{size}-{pins}");
                let expected = readings(&app, &ids);
                std::fs::write(out.join(format!("{label}.json")), expected.to_string()).unwrap();
                for development in [false, true] {
                    let result = exact_static_web::build(&exact_static_web::Build {
                        app: app.clone(),
                        out: out.join(format!("{label}-{development}")),
                        development,
                        fragment: None,
                    });
                    if result.exit_code != 0 {
                        refusals.push(format!("{label}/{development}: {:?}", result.findings));
                    }
                }
            }
        }
    }
    assert!(refusals.is_empty(), "{}", refusals.join("\n"));
}

#[test]
#[ignore = "browser publication matrix"]
fn changing_mode_count_fixtures_publish() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    let output = std::env::var_os("EXACT_MODE_PINS_OUT")
        .map_or_else(|| temp.path().join("sites"), std::path::PathBuf::from);
    let mut refusals = Vec::new();
    for placement in [
        "alone",
        "ink",
        "nested",
        "keyed",
        "scroller",
        "routed",
        "nested-wide",
        "nested-wide-keyed",
        "nested-wide-scroller",
        "nested-wide-routed",
        "leaf",
    ] {
        let wide = placement.starts_with("nested-wide");
        let nested = placement.starts_with("nested");
        let scroller = placement.ends_with("scroller");
        for size in [8, 512] {
            for development in [false, true] {
                let mut source = String::from(
                    "component App\n  state on = false\n  state quiet = false\n  action flip\n    on = not on\n  action idle\n    quiet = not quiet\n  view\n    column\n",
                );
                if placement == "nested-wide" {
                    let view = "  view\n";
                    assert_eq!(source.matches(view).count(), 1);
                    source = source.replacen(view, "  state limit = 1\n  action reject\n    on = not on\n    limit = -1\n  view\n", 1);
                }
                if placement == "leaf" {
                    let unread = "  state quiet = false\n";
                    assert_eq!(source.matches(unread).count(), 1);
                    let edit = "quiet = not quiet";
                    assert_eq!(source.matches(edit).count(), 1);
                    source = source
                        .replacen(unread, "  state note = \"before\"\n", 1)
                        .replacen(edit, "note = \"after\"", 1);
                    source.push_str("      for item in [\"fixed\"] key=item\n        text note testId=\"edited\"\n");
                }
                source.push_str(FLIP);
                source.push_str("      button \"Idle\" press=idle testId=\"idle\"\n");
                let mut prefix = "      ".to_owned();
                if matches!(placement, "ink" | "nested" | "keyed" | "scroller") {
                    source.push_str("      column color=\"ink\"\n");
                    prefix.push_str("  ");
                }
                if nested && !wide {
                    source.push_str(&format!("{prefix}column {PIN} testId=\"outer\"\n"));
                    prefix.push_str("  ");
                }
                if placement.ends_with("keyed") {
                    source.push_str(&format!("{prefix}for item in [\"item\"] key=item\n"));
                    prefix.push_str("  ");
                }
                if placement.ends_with("routed") {
                    source.insert_str(
                        0,
                        "routes nav\n  tab home \"/\"\n  tab other \"/other\"\n\n",
                    );

                    let view = "  view\n";
                    assert_eq!(source.matches(view).count(), 1);
                    source = source.replacen(view, "  action home\n    nav = select(nav, \"home\")\n  action other\n    nav = select(nav, \"other\")\n  view\n", 1);
                    let root = "  view\n    column\n";
                    assert_eq!(source.matches(root).count(), 1);
                    source = source.replacen(
                        root,
                        "  view\n    main navigationKey=`${top(nav).id}` navigationBack=\"back\" color=\"ink\"\n",
                        1,
                    );
                    source.push_str("      button \"Home\" press=home testId=\"show-home\"\n      button \"Other\" press=other testId=\"show-other\"\n      for tab in nav.tabs key=tab.name\n        for entry in tab.stack key=entry.id\n          column navigationKey=`${entry.id}`\n            if entry.name == \"home\"\n");
                    prefix = "              ".into();
                }
                if wide {
                    source.push_str(&format!("{prefix}column {PIN} testId=\"outer\"\n"));
                    prefix.push_str("  ");
                    for index in 0..size {
                        let text = if placement == "nested-wide-keyed" && index == 0 {
                            "const child=mounted.get(key);".into()
                        } else {
                            index.to_string()
                        };
                        source.push_str(&format!(
                            "{prefix}text \"{text}\" testId=\"retained-{index}\"\n"
                        ));
                    }
                }
                let pin = if nested {
                    "-exact-mode=(on ? \"tone=strong\" : \"tone=soft\")"
                } else {
                    PIN
                };
                source.push_str(&format!(
                    "{prefix}column {pin} gap=\"space\" testId=\"boundary\"\n"
                ));
                prefix.push_str("  ");
                if scroller {
                    source.push_str(&format!("{prefix}scroll height=100 overflow=\"auto\"\n"));
                    prefix.push_str("  ");
                }
                let retained = if wide {
                    0
                } else {
                    size - 1 - usize::from(scroller)
                };
                for index in 0..retained {
                    source.push_str(&format!(
                        "{prefix}text \"{index}\" testId=\"retained-{index}\"\n"
                    ));
                }
                if placement.ends_with("routed") {
                    source.push_str(
                        "            else\n              text \"Covered\" testId=\"other\"\n",
                    );
                }
                if placement == "nested-wide" {
                    source.push_str("      button \"Reject\" press=reject testId=\"reject\"\n      text `${limit}` testId=\"limit\"\n      column width=(range(limit).length > 0 ? \"4px\" : \"8px\")\n");
                }
                fixture(&app, &source);
                std::fs::write(
                    app.join("app.forma"),
                    DESIGN.replace(
                        "compact | roomy\n",
                        "compact | roomy\n  tone = soft | strong\n",
                    ) + "  ink = #112233 scheme=fixed\n    when density=roomy: #aabbcc\n    when density=roomy tone=strong: #bbccdd\n",
                )
                .unwrap();
                let result = exact_static_web::build(&exact_static_web::Build {
                    app: app.clone(),
                    out: output.join(format!("{placement}-{size}-{development}")),
                    development,
                    fragment: None,
                });
                if placement == "nested-wide" && size == 8 {
                    let state = "state on = false";
                    assert_eq!(source.matches(state).count(), 1);
                    std::fs::write(
                        app.join("app.contract"),
                        source.replacen(state, "state on = true", 1),
                    )
                    .unwrap();
                    build(
                        &app,
                        &output.join(format!("nested-wide-cold-{development}")),
                        development,
                    );
                }
                if result.exit_code != 0 {
                    refusals.push(format!(
                        "{placement}/{size}/{development}: {:?}",
                        result
                            .findings
                            .iter()
                            .map(|finding| &finding.message)
                            .collect::<Vec<_>>()
                    ));
                } else if size == 8 && matches!(placement, "nested" | "keyed" | "routed") {
                    let state = "state on = false";
                    assert_eq!(source.matches(state).count(), 1);
                    std::fs::write(
                        app.join("app.contract"),
                        source.replacen(state, "state on = true", 1),
                    )
                    .unwrap();
                    build(
                        &app,
                        &output.join(format!("{placement}-{size}-{development}-on")),
                        development,
                    );
                }
            }
        }
    }
    assert!(refusals.is_empty(), "{}", refusals.join("\n"));
}

fn resolved_ink(engine: &mut Interim, target: &str) -> Option<String> {
    ink_in_scheme(engine, target, None)
}

fn ink_in_scheme(engine: &mut Interim, target: &str, scheme: Option<bool>) -> Option<String> {
    resolved_color(engine, target, exact_style_api::StyleId::TextColor, scheme)
}

fn resolved_color(
    engine: &mut Interim,
    target: &str,
    row: exact_style_api::StyleId,
    scheme: Option<bool>,
) -> Option<String> {
    let Answered::Node(node) = engine
        .sync(Question::Find {
            test_id: target.into(),
        })
        .unwrap()
    else {
        panic!("invalid Find reply");
    };
    let node = node?;
    Some(
        engine
            .read_development(|runner, _, _| {
                let node = runner.kernel().node(node).unwrap();
                let exact_style_api::css::RowValue::ColorValue(color) = node.computed(row) else {
                    panic!("expected themed colour");
                };
                let color =
                    color.resolve(scheme.or_else(|| node.color_scheme_dark()).unwrap_or(false));
                let mut rendered = String::new();
                exact_engine_api::host_seams::row_json(
                    row,
                    exact_style_api::css::RowValue::ColorValue(
                        exact_style_api::css::ColorValue::Fixed(color),
                    ),
                    &mut rendered,
                );
                Ok(serde_json::from_str::<String>(&rendered).unwrap())
            })
            .unwrap(),
    )
}

#[test]
#[ignore = "browser publication matrix"]
fn scheme_boundary_publications() {
    use exact_engine_api::{Event, Verdict};
    let out = std::path::PathBuf::from(
        std::env::var_os("EXACT_MODE_PINS_OUT").expect("browser publication directory"),
    );
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("scheme");
    let design = "forma scheme\n\ntheme\n  ink = light-dark(#111111, #eeeeee)\n";
    fixture(
        &app,
        "component App\n  view\n    column color-scheme=\"light\" color=\"ink\"\n      column color-scheme=\"dark\"\n        text \"Inherited\" testId=\"inherited\"\n      column color-scheme=\"dark\" color=\"ink\"\n        text \"Redeclared\" testId=\"redeclared\"\n",
    );
    std::fs::write(app.join("app.forma"), design).unwrap();
    let mut engine = open_engine(&app.join("app.contract")).unwrap();
    engine.open("/").unwrap();
    for target in ["inherited", "redeclared"] {
        assert_eq!(
            resolved_ink(&mut engine, target).as_deref(),
            Some("#eeeeee")
        );
    }
    for development in [false, true] {
        build(
            &app,
            &out.join(format!("scheme-{development}")),
            development,
        );
    }

    let source = "component App\n  state dark = false\n  action flip\n    dark = not dark\n  view\n    column color-scheme=\"light\" color=\"ink\"\n      button \"Flip\" press=flip testId=\"flip\"\n      input type=\"checkbox\" checked=dark aria-label=\"Dark\"\n      column color-scheme=(dark ? \"dark\" : \"light\") testId=\"boundary\"\n        text \"Inherited\" testId=\"inherited\"\n        if dark\n          text \"Mounted later\" testId=\"late\"\n        column color=\"#123456\"\n          column color-scheme=\"dark\"\n            text \"Fixed\" testId=\"fixed\"\n";
    fixture(&app, source);
    std::fs::write(app.join("app.forma"), design).unwrap();
    let mut engine = open_engine(&app.join("app.contract")).unwrap();
    engine.open("/").unwrap();
    let mut expected = Vec::new();
    for step in 0..3 {
        if step > 0 {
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
        }
        expected.push(["inherited", "late", "fixed"].map(|id| resolved_ink(&mut engine, id)));
    }
    std::fs::write(
        out.join("live-scheme.json"),
        serde_json::to_vec(&expected).unwrap(),
    )
    .unwrap();
    for development in [false, true] {
        build(
            &app,
            &out.join(format!("live-scheme-{development}")),
            development,
        );
    }
}

fn readings(app: &Path, ids: &[&str]) -> serde_json::Value {
    use exact_engine_api::{Event, Verdict};
    let mut engine = open_engine(&app.join("app.contract")).unwrap();
    engine.open("/").unwrap();
    let steps: Vec<_> = (0..3)
        .map(|step| {
            if step > 0 {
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
            }
            ids.iter()
                .map(|&id| {
                    let Answered::Node(node) =
                        engine.sync(Question::Find { test_id: id.into() }).unwrap()
                    else {
                        panic!("invalid Find reply");
                    };
                    let style = node.map(|node| {
                        let trace = &engine.style_trace(node, "row_gap").unwrap()[0];
                        serde_json::json!({"value":trace.value,"selection":trace.selection})
                    });
                    (id, style)
                })
                .collect::<std::collections::BTreeMap<_, _>>()
        })
        .collect();
    serde_json::json!(steps)
}

#[test]
#[ignore = "browser publication matrix"]
fn changing_modes_publish_engine_readings() {
    let out = std::path::PathBuf::from(
        std::env::var_os("EXACT_MODE_PINS_OUT").expect("browser publication directory"),
    );
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    let originals = Path::new(env!("CARGO_MANIFEST_DIR")).join("../session/tests/style_origins");
    let original = std::fs::read_to_string(originals.join("selection.contract")).unwrap();
    let design = std::fs::read_to_string(originals.join("selection.forma")).unwrap();
    assert_eq!(original.matches(PIN).count(), 1);
    let compact_source = original.replacen(PIN, "-exact-mode=\"density=compact\"", 1);
    fixture(&app, &compact_source);
    std::fs::write(app.join("app.forma"), &design).unwrap();
    let compact_out = out.join("compact-refusal");
    let compact = exact_static_web::build(&exact_static_web::Build {
        app: app.clone(),
        out: compact_out.clone(),
        development: false,
        fragment: None,
    });
    assert_ne!(compact.exit_code, 0);
    assert!(!compact_out.exists());
    assert!(
        compact.findings.iter().any(|finding| {
            finding.id == "web.static-required"
                && finding.message.starts_with("active binding beyond text")
                && finding.range.as_ref().is_some_and(|range| {
                    compact_source
                        .get(range.start..range.end)
                        .is_some_and(|site| site.contains("disabled=on"))
                })
        }),
        "{:?}",
        compact.findings
    );
    for on in [false, true] {
        let declaration = "state on = false";
        assert_eq!(original.matches(declaration).count(), 1);
        let source = original.replacen(declaration, &format!("state on = {on}"), 1);
        fixture(&app, &source);
        std::fs::write(app.join("app.forma"), &design).unwrap();
        let expected = readings(&app, &["mode"]);
        std::fs::write(out.join(format!("full-{on}.json")), expected.to_string()).unwrap();
        for development in [false, true] {
            build(
                &app,
                &out.join(format!("full-{on}-{development}")),
                development,
            );
        }
    }

    let source = format!(
        "component App\n  state on = false\n  action flip\n    on = not on\n  view\n    column\n{FLIP}      column {PIN} gap=\"space\" testId=\"boundary\"\n        column\n          column\n            column gap=\"held\" testId=\"deep\"\n        column -exact-mode=\"density=compact\" gap=\"space\" testId=\"nearer\"\n        column -exact-mode=\"tone=strong\" gap=\"mix\" testId=\"inner\"\n          column gap=\"mix\" testId=\"below\"\n        for item in [\"one\", \"two\"] key=item\n          column -exact-mode=(item == \"one\" ? \"tone=strong\" : \"tone=soft\") gap=\"mix\" testId=item\n        if on\n          column -exact-mode=\"tone=strong\" gap=\"mix\" testId=\"late\"\n      text \"const stamp=JSON.stringify(prepared);\" testId=\"authored\"\n"
    );
    let design = design.replace(
        "  density = compact | roomy\n",
        "  density = compact | roomy\n  tone = soft | strong\n  board = matte | gloss\n",
    ) + "  mix = small\n    when density=roomy tone=strong: 12px\n  held = small\n    when density=roomy: large\n    when board=gloss density=roomy: 16px\n";
    let ids = [
        "boundary", "deep", "nearer", "inner", "below", "one", "two", "late",
    ];
    for on in [false, true] {
        assert_eq!(source.matches("state on = false").count(), 1);
        fixture(
            &app,
            &source.replacen("state on = false", &format!("state on = {on}"), 1),
        );
        std::fs::write(app.join("app.forma"), &design).unwrap();
        let expected = readings(&app, &ids);
        std::fs::write(out.join(format!("nested-{on}.json")), expected.to_string()).unwrap();
        for development in [false, true] {
            build(
                &app,
                &out.join(format!("nested-{on}-{development}")),
                development,
            );
        }
    }

    let source = format!("component App\n  state on = false\n  state amount = 1\n  state zero = 0\n  action flip\n    on = not on\n  action refuse\n    on = not on\n    amount = amount / zero\n  view\n    column color=\"ink\"\n{FLIP}      button \"Refuse\" press=refuse testId=\"refuse\"\n      text `${{amount}}` testId=\"amount\"\n      column {PIN} gap=\"space\" testId=\"boundary\"\n        text \"Leaf\"\n");
    fixture(&app, &source);
    std::fs::write(
        app.join("app.forma"),
        design + "  ink = #112233 scheme=fixed\n    when density=roomy: #aabbcc\n",
    )
    .unwrap();
    for development in [false, true] {
        build(
            &app,
            &out.join(format!("refused-{development}")),
            development,
        );
    }

    let source = format!(
        "component App\n  state on = false\n  state quiet = false\n  action flip\n    on = not on\n  action edit(v: bool)\n    quiet = v\n  view\n    column\n{FLIP}      input type=\"checkbox\" checked=quiet input=edit aria-label=\"Quiet\"\n      column {PIN} gap=\"space\" testId=\"boundary\"\n        text \"Leaf\"\n"
    );
    assert_eq!(source.matches(PIN).count(), 1);
    for development in [false, true] {
        for dynamic in [false, true] {
            let source = if dynamic {
                source.clone()
            } else {
                source.replacen(PIN, "-exact-mode=\"density=compact\"", 1)
            };
            fixture(&app, &source);
            build(
                &app,
                &out.join(format!("bytes-{dynamic}-{development}")),
                development,
            );
        }
    }
}

#[test]
fn changing_modes_refuse_incompatible_binding_shapes_by_name() {
    let cases = [
        (
            "text_color",
            "ink",
            "\n      text \"ink\" color=\"ink\"",
            "dials\n  accent: color = inherit\n\ntheme\n  ink = accent\n    when density=roomy: #123456\n",
        ),
        (
            "tint_color",
            "ink",
            "\n      image \"symbol:add\" -exact-tint-color=\"ink\"",
            "theme\n  ink = currentcolor\n    when density=roomy: #123456\n",
        ),
        (
            "height",
            "size",
            " height=\"size\"",
            "theme\n  size: length = 8px\n    when density=roomy: 100%\n",
        ),
        (
            "box_shadow",
            "shade",
            " box-shadow=\"shade\"",
            "theme\n  shade: box-shadow = 0 1px 3px #000000\n    when density=roomy: 0 1px 3px #000000, 0 2px 4px #111111\n",
        ),
        (
            "box_shadow",
            "shade",
            " box-shadow=\"shade\"",
            "theme\n  shade: box-shadow = 0 1px 3px #000000\n    when density=roomy: 0 1px 3px light-dark(#000000, #eeeeee)\n",
        ),
    ];
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    let mut failures = vec![];
    for (index, (property, token, binding, design)) in cases.iter().enumerate() {
        let source = format!(
            "component App\n  state on = false\n  action flip\n    on = not on\n  view\n    column {PIN}{binding}\n{FLIP}"
        );
        fixture(&app, &source);
        std::fs::write(
            app.join("app.forma"),
            format!("forma shapes\n\naxes\n  density = compact | roomy\n\n{design}"),
        )
        .unwrap();
        for development in [false, true] {
            let output = temp.path().join(format!("shape-{index}-{development}"));
            let result = exact_static_web::build(&exact_static_web::Build {
                app: app.clone(),
                out: output.clone(),
                development,
                fragment: None,
            });
            let messages: Vec<_> = result
                .findings
                .iter()
                .map(|finding| finding.message.as_str())
                .collect();
            let identifies = messages.iter().any(|message| match index {
                0 => {
                    message.contains(token)
                        && message.contains("mixes inherited and authored values")
                }
                1 => message.contains("currentcolor") && message.contains("no token can hold"),
                2 => message.contains("100%") && message.contains("not a percentage"),
                _ => message.contains(property) && message.contains(token),
            });
            if result.exit_code == 0 || !identifies || output.join("index.html").exists() {
                failures.push(format!(
                    "{index}/{development}: exit={} messages={messages:?}",
                    result.exit_code
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
#[ignore = "browser publication matrix"]
fn trapping_pin_publications() {
    use exact_engine_api::{Event, Verdict};
    let out = std::path::PathBuf::from(std::env::var_os("EXACT_MODE_PINS_OUT").unwrap());
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("trap");
    for (id, initial, bad, outer, condition) in [
        ("range", 1, -1, "", "range(n).length > 0"),
        (
            "division",
            1,
            0,
            " -exact-mode=\"density=roomy\"",
            "range(1 / n).length > 1",
        ),
    ] {
        for (state, n) in [("initial", initial), ("cold", bad)] {
            fixture(
                &app,
                &format!(
                    "component App\n  state n = {n}\n  action flip\n    n = {bad}\n  action reset\n    n = {initial}\n  view\n    column{outer}\n{FLIP}      button \"Reset\" press=reset testId=\"reset\"\n      text `${{n}}` testId=\"state\"\n      column -exact-mode=({condition} ? \"density=roomy\" : \"density=compact\") gap=\"space\" testId=\"boundary\"\n"
                ),
            );
            let mut engine = open_engine(&app.join("app.contract")).unwrap();
            engine.open("/").unwrap();
            let find = |engine: &mut Interim, id: &str| {
                let Answered::Node(Some(node)) =
                    engine.sync(Question::Find { test_id: id.into() }).unwrap()
                else {
                    panic!("missing {id}");
                };
                node
            };
            let mut expected = Vec::new();
            for action in if state == "initial" {
                vec![None, Some("flip"), Some("reset")]
            } else {
                vec![None]
            } {
                if let Some(action) = action {
                    let node = find(&mut engine, action);
                    assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
                    assert_eq!(engine.run(), Verdict::Accepted);
                }
                let boundary = find(&mut engine, "boundary");
                let node = find(&mut engine, "state");
                let Answered::Texts(text) = engine.sync(Question::Text { node }).unwrap() else {
                    panic!("missing state text");
                };
                let tuple = engine
                    .read_development(|runner, _, _| Ok(runner.tuple_at(boundary)))
                    .unwrap();
                let gap = &engine.style_trace(boundary, "row_gap").unwrap()[0].value;
                let h = engine.take_revision().unwrap().unwrap().header;
                let at =
                    exact_engine_api::Acknowledgement::new(h.session, h.revision, h.generation);
                assert_eq!(engine.acknowledge(at), Verdict::Accepted);
                expected.push(serde_json::json!({"state":text[0], "tuple":(["density=compact","density=roomy"][tuple as usize]), "gap":gap}));
            }
            std::fs::write(
                out.join(format!("trap-{id}-{state}.json")),
                serde_json::to_vec(&expected).unwrap(),
            )
            .unwrap();
            for dev in [false, true] {
                build(&app, &out.join(format!("trap-{id}-{state}-{dev}")), dev);
            }
        }
    }
}

#[test]
#[ignore = "browser publication matrix"]
fn folded_pin_trace_publications() {
    let out = std::path::PathBuf::from(std::env::var_os("EXACT_MODE_PINS_OUT").unwrap());
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("folded");
    fixture(
        &app,
        &format!(
            "component App\n  state on = false\n  action flip\n    on = not on\n  view\n    column\n{FLIP}      column -exact-mode=\"density=roomy\"\n        column gap=\"space\" testId=\"folded\"\n      column gap=\"space\" testId=\"default\"\n      column {PIN} gap=\"space\" testId=\"changing\"\n"
        ),
    );
    let expected = readings(&app, &["folded", "default", "changing"]);
    std::fs::write(out.join("folded.json"), expected.to_string()).unwrap();
    for dev in [false, true] {
        build(&app, &out.join(format!("folded-{dev}")), dev);
    }
}

#[test]
#[ignore = "browser publication matrix"]
fn changing_pin_token_edit_publications() {
    let out = std::path::PathBuf::from(std::env::var_os("EXACT_MODE_PINS_OUT").unwrap());
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("edit");
    fixture(
        &app,
        &format!(
            "component App\n  state on = false\n  action flip\n    on = not on\n  view\n    column\n{FLIP}      column {PIN} gap=\"space\" testId=\"boundary\"\n      column gap=\"spare\" testId=\"spare\"\n"
        ),
    );
    let design = format!("{DESIGN}  spare = 2px\n");
    let path = app.join("app.forma");
    std::fs::write(&path, &design).unwrap();
    let host = exact_static_web::Design::read(&app).unwrap();
    let edit = match host.prepare_token_edit("space", "6px") {
        Ok(edit) => serde_json::json!({"kept":edit.table}),
        Err(reason) => serde_json::json!({"refused":reason}),
    };
    let spare = host.prepare_token_edit("spare", "3px").unwrap().table;
    assert_eq!(std::fs::read_to_string(&path).unwrap(), design);
    let mut engine = open_engine(&app.join("app.contract")).unwrap();
    engine.open("/").unwrap();
    engine
        .sync(Question::SetToken {
            name: "space".into(),
            value: "6px".into(),
        })
        .unwrap();
    let Answered::Node(Some(node)) = engine
        .sync(Question::Find {
            test_id: "boundary".into(),
        })
        .unwrap()
    else {
        panic!("missing boundary");
    };
    let style = &engine.style_trace(node, "row_gap").unwrap()[0].value;
    assert_eq!(style, "6px");
    let edited = std::fs::read_to_string(&path).unwrap();
    let seed = exact_static_web::Design::read(&app)
        .unwrap()
        .prepare_token_edit("space", "6px")
        .unwrap()
        .table;
    std::fs::write(
        out.join("edit.json"),
        serde_json::json!({ "edit":edit, "spare":spare, "seed":seed, "gap":style }).to_string(),
    )
    .unwrap();
    for dev in [false, true] {
        std::fs::write(&path, &design).unwrap();
        build(&app, &out.join(format!("edit-live-{dev}")), dev);
        std::fs::write(&path, &edited).unwrap();
        build(&app, &out.join(format!("edit-fresh-{dev}")), dev);
    }
}

#[test]
#[ignore = "browser publication matrix"]
fn two_app_mode_publications() {
    let out = std::path::PathBuf::from(std::env::var_os("EXACT_MODE_PINS_OUT").unwrap());
    let temp = tempfile::tempdir().unwrap();
    let pin = r#"-exact-mode=(on ? "density=compact tone=soft" : "density=roomy tone=strong")"#;
    let design = DESIGN.replace(
        "  density = compact | roomy\n",
        "  density = compact | roomy\n  tone = soft | strong\n",
    );
    let host = temp.path().join("host");
    let guest = temp.path().join("guest");
    let source = |id| {
        format!(
            "component App\n  state on = false\n  action flip\n    on = not on\n  view\n    column\n{FLIP}      column {pin} gap=\"space\" testId=\"{id}\"\n"
        )
    };
    fixture(&host, &source("host"));
    fixture(&guest, &source("guest"));
    std::fs::write(
        host.join("app.forma"),
        design
            .replace("space = 4px", "space = 14px")
            .replace("density=roomy: 8px", "density=roomy tone=strong: 24px"),
    )
    .unwrap();
    std::fs::write(guest.join("app.forma"), design).unwrap();
    let expected = serde_json::json!({
        "host": readings(&host, &["host"]),
        "guest": readings(&guest, &["guest"]),
    });
    std::fs::write(out.join("two-apps.json"), expected.to_string()).unwrap();
    for dev in [false, true] {
        let host_html = build(&host, &out.join(format!("host-{dev}")), dev);
        let fragment = out.join(format!("guest-{dev}"));
        let result = exact_static_web::build(&exact_static_web::Build {
            app: guest.clone(),
            out: fragment.clone(),
            development: dev,
            fragment: Some("guest-app".into()),
        });
        assert_eq!(result.exit_code, 0, "{:?}", result.findings);
        let guest_html = std::fs::read_to_string(fragment.join("index.html")).unwrap();
        assert_eq!(host_html.matches("</body>").count(), 1);
        let together = host_html.replacen(
            "</body>",
            &format!("<section id=\"guest-app\">{guest_html}</section></body>"),
            1,
        );
        let dir = out.join(format!("two-apps-{dev}"));
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("index.html"), together).unwrap();
    }
}

#[test]
fn mode_delivery_is_selected_by_computed_pins_across_region_arms() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("selection");
    let out = std::env::var_os("EXACT_MODE_PINS_OUT")
        .map_or_else(|| temp.path().join("sites"), std::path::PathBuf::from);
    let compact = r#"column gap="space" testId="choice""#;
    let roomy = r#"column -exact-mode="density=roomy" gap="space" testId="choice""#;
    let mixed = format!(
        "if on == 1\n        column -exact-mode=(on == 1 ? \"density=compact\" : \"density=roomy\") gap=\"space\" testId=\"choice\"\n      else\n        {roomy}"
    );
    let mut failures = Vec::new();
    for (name, view) in [("axes", compact), ("literal", roomy), ("mixed", &mixed)] {
        fixture(
            &app,
            &format!(
                "component App\n  state on = 0\n  action flip\n    on = 1 - on\n  view\n    column\n{FLIP}      text `${{on}}` testId=\"state\"\n      {view}\n"
            ),
        );
        let expected = readings(&app, &["choice"]);
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(
            out.join(format!("selection-{name}.json")),
            expected.to_string(),
        )
        .unwrap();
        for development in [false, true] {
            let label = format!("selection-{name}-{development}");
            let html = build(&app, &out.join(&label), development);
            if name != "mixed" || !development {
                if let Some(difference) = publication_difference(&label, html.as_bytes()) {
                    failures.push(difference);
                }
            }
            if name == "axes" && !development {
                let mut changed = html.into_bytes();
                changed.push(b' ');
                let error =
                    publication_difference(&label, &changed).expect("reject one extra byte");
                assert!(error.starts_with(&format!("{label}: {} bytes, digest ", changed.len())));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
#[ignore = "browser publication matrix"]
fn pressable_boundary_publications() {
    let out = std::path::PathBuf::from(
        std::env::var_os("EXACT_MODE_PINS_OUT").expect("browser publication directory"),
    );
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("scheme");
    let source = r##"component App
  state dark = false
  action flip
    dark = not dark
  view
    column color-scheme="light"
      button "Flip" press=flip testId="flip"
      input type="checkbox" checked=dark aria-label="Dark"
      column color="#123456"
        button "Literal" appearance="none" color-scheme="dark" testId="literal"
        button "Disabled" appearance="none" color-scheme="dark" disabled=true testId="disabled"
        link href="#target" color-scheme="dark" testId="link"
          text "Link"
        select value="one" aria-label="Choice" color-scheme="dark" testId="select"
          option "One" value="one"
        input value="Sample" aria-label="Sample" color-scheme="dark" testId="field"
      button "Unset" appearance="none" color-scheme="dark" testId="unset"
      column color="ink"
        button "Themed" appearance="none" color-scheme="dark" testId="themed"
      text "Target" id="target"
"##;
    fixture(&app, source);
    std::fs::write(
        app.join("app.forma"),
        "forma scheme

theme
  ink = light-dark(#111111, #eeeeee)
",
    )
    .unwrap();
    let mut engine = open_engine(&app.join("app.contract")).unwrap();
    engine.open("/").unwrap();
    let ids = [
        "literal", "unset", "themed", "disabled", "link", "select", "field",
    ];
    let rows = ids.map(|id| (id, resolved_ink(&mut engine, id)));
    drop(engine);
    assert_eq!(rows[0].1.as_deref(), Some("#123456"));
    assert_eq!(rows[2].1.as_deref(), Some("#eeeeee"));
    std::fs::write(
        out.join("pressable.json"),
        serde_json::to_vec(&rows).unwrap(),
    )
    .unwrap();
    for development in [false, true] {
        build(
            &app,
            &out.join(format!("pressable-{development}")),
            development,
        );
    }
}

#[test]
#[ignore = "browser publication matrix"]
fn pinned_ink_publications() {
    use exact_engine_api::{Event, Verdict};
    let out = std::path::PathBuf::from(
        std::env::var_os("EXACT_MODE_PINS_OUT").expect("browser publication directory"),
    );
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("pin");
    let design = "forma pins\n\naxes\n  density = compact | roomy\n\ntheme\n  aaa = 8px\n  ink = #112233 scheme=fixed\n    when density=roomy: #aabbcc\n  own = #ee2200\n    when density=roomy: #ffee00\n";
    let view = |pin, literal_color| {
        format!(
            r##"  view
    column color="ink" gap="aaa"
      column {pin} testId="ink"
        text "Inherited"
      column color={literal_color}
        column {pin} testId="literal-parent"
          text "Literal parent"
      column {pin} color="own" testId="own"
        text "--exact-mode-c-1:initial;"
"##
        )
    };
    let ids = ["ink", "literal-parent", "own"];
    for starting in ["off", "on", "literal"] {
        let source = if starting == "literal" {
            format!(
                "component App\n{}",
                view("-exact-mode=\"density=roomy\"", "\"#123456\"")
            )
        } else {
            let on = starting == "on";
            format!(
                "component App\n  state on = {on}\n  action flip\n    on = not on\n{}{FLIP}",
                view(PIN, "(on ? \"#123456\" : \"#456789\")")
            )
        };
        fixture(&app, &source);
        std::fs::write(app.join("app.forma"), design).unwrap();
        let mut engine = open_engine(&app.join("app.contract")).unwrap();
        engine.open("/").unwrap();
        let mut rows = vec![ids.map(|id| resolved_ink(&mut engine, id).unwrap())];
        if starting != "literal" {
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
            rows.push(ids.map(|id| resolved_ink(&mut engine, id).unwrap()));
        }
        assert_eq!(
            rows[0][0],
            if starting == "off" {
                "#112233"
            } else {
                "#aabbcc"
            }
        );
        drop(engine);
        std::fs::write(
            out.join(format!("pin-ink-{starting}.json")),
            serde_json::to_vec(&rows).unwrap(),
        )
        .unwrap();
        for development in [false, true] {
            let html = build(
                &app,
                &out.join(format!("pin-ink-{starting}-{development}")),
                development,
            );
            if starting == "literal" && !development {
                assert!(!html.contains("<script"));
            }
            if starting == "on" {
                let fragment = exact_static_web::build(&exact_static_web::Build {
                    app: app.clone(),
                    out: out.join(format!("fragment-pin-layer-{development}")),
                    development,
                    fragment: Some("layer-mount".into()),
                });
                assert_eq!(fragment.exit_code, 0, "{:?}", fragment.findings);
            }
        }
    }
}

#[test]
fn inherited_rows_awaiting_live_pin_projection_are_named() {
    use exact_style_api::StyleId;
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    let design = "forma pins\n\naxes\n  density = compact | roomy\n\ntheme\n  ink = #112233 scheme=fixed\n    when density=roomy: #aabbcc\n";
    for (index, (row, name, value, printed)) in [
        (StyleId::CaretColor, "caret-color", "ink", true),
        (StyleId::Fill, "fill", "ink", true),
        (StyleId::Stroke, "stroke", "ink", true),
        (StyleId::AccentColor, "accent-color", "ink", true),
        (StyleId::TextShadow, "text-shadow", "0px 0px 1px ink", false),
        (
            StyleId::TextStrokeColor,
            "-webkit-text-stroke-color",
            "ink",
            true,
        ),
        (
            StyleId::SymbolPalette,
            "-exact-symbol-palette",
            "ink #000",
            false,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let source = format!(
            "component App\n  state on = true\n  view\n    column {name}=\"{value}\" testId=\"owner\"\n      column {PIN} testId=\"boundary\"\n        text \"Inherited\"\n"
        );
        fixture(&app, &source);
        std::fs::write(app.join("app.forma"), design).unwrap();
        let mut engine = open_engine(&app.join("app.contract")).unwrap();
        engine.open("/").unwrap();
        let read = |engine: &mut Interim, target| {
            let Answered::Node(Some(node)) =
                engine.sync(Question::Find { test_id: target }).unwrap()
            else {
                panic!("missing engine node");
            };
            engine
                .read_development(|runner, _, _| {
                    let node = runner.kernel().node(node).unwrap();
                    let mut css = String::new();
                    exact_engine_api::host_seams::row_json(row, node.computed(row), &mut css);
                    Ok(css)
                })
                .unwrap()
        };
        let owner = read(&mut engine, "owner".into());
        let implied = read(&mut engine, "boundary".into());
        assert_ne!(owner, implied, "{name}: the engine re-reads the token");
        drop(engine);
        for development in [false, true] {
            let out = temp.path().join(format!("{index}-{development}"));
            let result = exact_static_web::build(&exact_static_web::Build {
                app: app.clone(),
                out: out.clone(),
                development,
                fragment: None,
            });
            if printed {
                assert_eq!(result.exit_code, 0, "{name}: {:?}", result.findings);
                let html = std::fs::read_to_string(out.join("index.html")).unwrap();
                assert!(
                    html.contains(&format!("{name}:#aabbcc")),
                    "{name}: the cold engine row should be printed"
                );
                assert!(
                    !html.contains(&format!("\\\"{name}:#aabbcc")),
                    "{name}: live pin projection is awaited"
                );
            } else {
                assert_ne!(result.exit_code, 0, "{name}");
                assert!(
                    result
                        .findings
                        .iter()
                        .any(|finding| finding.message.contains(row.name())),
                    "{name}: {:?}",
                    result.findings
                );
            }
        }
    }
}

#[test]
#[ignore = "browser publication matrix"]
fn fragment_ink_publications() {
    let out = std::path::PathBuf::from(
        std::env::var_os("EXACT_MODE_PINS_OUT").expect("browser publication directory"),
    );
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("fragment");
    let header = "component App\n  state dark = true\n  action flip\n    dark = not dark\n  view\n";
    for (name, mount, next, light, dark) in [
        ("host", None, "slice-a", "#232323", "#dddddd"),
        ("a", Some("slice-a"), "slice-b", "#334455", "#aabbcc"),
        ("b", Some("slice-b"), "tail", "#556677", "#ccddee"),
    ] {
        let mut source = format!(
            "{header}    column color-scheme=\"light\"\n      button \"Flip\" press=flip testId=\"{name}-flip\"\n      input type=\"checkbox\" checked=dark aria-label=\"{name} dark\"\n      column color-scheme=\"dark\" testId=\"{name}-bare\"\n        text \"Bare\"\n      column color=\"ink\" testId=\"{name}-owner\"\n        column color-scheme=(dark ? \"dark\" : \"light\") testId=\"{name}-themed\"\n          text \"Themed\"\n        column id=\"{next}\"\n"
        );
        let (axes, variants) = match name {
            "a" => (
                "axes\n  density = compact | roomy\n  tone = soft | strong\n\n",
                "    when density=roomy tone=strong: #cc2244\n",
            ),
            "b" => (
                "axes\n  density = compact | roomy\n  tone = soft | strong\n\n",
                "    when density=roomy: #228844\n",
            ),
            _ => ("", ""),
        };
        if !axes.is_empty() {
            source.push_str(&format!(
                "      column -exact-mode=(dark ? \"density=roomy tone=strong\" : \"density=compact tone=soft\") color=\"ink\" gap=4 testId=\"{name}-pin\"\n"
            ));
            for index in 0..7 {
                source.push_str(&format!(
                    "        text \"Own {index}\" testId=\"retained-{index}\"\n"
                ));
            }
        }
        fixture(&app, &source);
        std::fs::write(
            app.join("app.json"),
            format!(r#"{{"name":"Embedded ink","app":{{"name":"Embedded ink","id":"dev.exact.ink.{name}"}}}}"#),
        )
        .unwrap();
        std::fs::write(
            app.join("app.forma"),
            format!("forma ink\n\n{axes}theme\n  ink = light-dark({light}, {dark})\n{variants}"),
        )
        .unwrap();
        let mut engine = open_engine(&app.join("app.contract")).unwrap();
        engine.open("/").unwrap();
        assert_eq!(
            resolved_ink(&mut engine, &format!("{name}-themed")).as_deref(),
            Some(dark)
        );
        if name == "b" {
            assert_eq!(
                resolved_ink(&mut engine, "b-pin").as_deref(),
                Some("#228844")
            );
        }
        drop(engine);
        let variants = if name == "b" {
            let state = "state dark = true";
            assert_eq!(source.matches(state).count(), 1);
            let off = source.replacen(state, "state dark = false", 1);
            let mut large = source.clone();
            for index in 7..511 {
                large.push_str(&format!(
                    "        text \"Own {index}\" testId=\"retained-{index}\"\n"
                ));
            }
            vec![("b", source), ("b-off", off), ("b-large", large)]
        } else {
            vec![(name, source)]
        };
        for (variant, source) in variants {
            std::fs::write(app.join("app.contract"), source).unwrap();
            for development in [false, true] {
                let result = exact_static_web::build(&exact_static_web::Build {
                    app: app.clone(),
                    out: out.join(format!("fragment-ink-{variant}-{development}")),
                    development,
                    fragment: mount.map(str::to_owned),
                });
                assert_eq!(result.exit_code, 0, "{:?}", result.findings);
            }
        }
    }
}

#[test]
#[ignore = "browser publication matrix"]
fn pin_cascade_publications() {
    let out = std::path::PathBuf::from(std::env::var_os("EXACT_MODE_PINS_OUT").unwrap());
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    for (name, pin, labels) in [
        ("sibling", PIN, "color=\"#aa5522\""),
        (
            "literal-sibling",
            "-exact-mode=\"density=roomy\"",
            "color=\"#aa5522\"",
        ),
        ("no-boundary", "", "color=\"ink\""),
    ] {
        fixture(&app, &format!(
            "component App\n  state on = false\n  action flip\n    on = not on\n  view\n    column\n{FLIP}      input type=\"checkbox\" checked=on aria-label=\"On\"\n      column {pin} gap=\"space\" testId=\"space\"\n      column\n        text \"Label\" {labels} testId=\"label\"\n"
        ));
        std::fs::write(app.join("app.forma"), format!("{DESIGN}  ink = #aa5522\n")).unwrap();
        for dev in [false, true] {
            build(&app, &out.join(format!("cascade-{name}-{dev}")), dev);
        }
    }
    for (case, rule) in [("pin", PIN), ("vary", PIN), ("scheme", "")] {
        let source = format!(
            r##"component App
  state on = false
  action flip
    on = not on
  view
    column color-scheme="light"
      button "Flip" press=flip testId="flip"
      input type="checkbox" checked=on aria-label="On"
      column id="bare-owner"
        column color-scheme="dark" testId="bare"
      column color="ink"
        column {rule} id="pin" testId="direct"
          column color-scheme=(on ? "light" : "dark") testId="below"
          column {rule} color-scheme=(on ? "light" : "dark") testId="both"
          link color-scheme=(on ? "light" : "dark") href="#pin" color="inherit" testId="link"
            text "Link"
          select {rule} color-scheme=(on ? "light" : "dark") color="inherit" value="a" aria-label="Shade" testId="select"
            option "Alpha" value="a"
        column id="wrapper"
          column {rule} testId="under-pin"
            text "Under pin"
          column color-scheme="dark" testId="under-scheme"
            text "Under scheme"
"##
        );
        fixture(&app, &source);
        std::fs::write(
            app.join("app.forma"),
            format!(
                "forma cascade\n\naxes\n  density = compact | roomy\n\ntheme\n  ink = light-dark(#112233, #aabbcc)\n{}",
                if case == "vary" { "    when density=roomy: light-dark(#112233, #bbccdd)\n" } else { "" }
            ),
        )
        .unwrap();
        for dev in [false, true] {
            build(&app, &out.join(format!("cascade-{case}-{dev}")), dev);
        }
        let mut engine = open_engine(&app.join("app.contract")).unwrap();
        engine.open("/").unwrap();
        let readers = ["below", "both", "link", "select", "under-scheme"];
        for id in readers {
            assert_eq!(
                resolved_ink(&mut engine, id).as_deref(),
                Some("#aabbcc"),
                "{id}"
            );
        }
        let Answered::Node(Some(flip)) = engine
            .sync(Question::Find {
                test_id: "flip".into(),
            })
            .unwrap()
        else {
            panic!("missing flip");
        };
        use exact_engine_api::{Event, Verdict};
        assert_eq!(engine.post(Event::Press { node: flip }), Verdict::Queued);
        assert_eq!(engine.run(), Verdict::Accepted);
        for id in readers {
            let want = if id == "under-scheme" {
                "#aabbcc"
            } else {
                "#112233"
            };
            assert_eq!(resolved_ink(&mut engine, id).as_deref(), Some(want), "{id}");
        }
        drop(engine);
        let state = "state on = false";
        assert_eq!(source.matches(state).count(), 1);
        std::fs::write(
            app.join("app.contract"),
            source.replacen(state, "state on = true", 1),
        )
        .unwrap();
        for dev in [false, true] {
            build(&app, &out.join(format!("cascade-{case}-{dev}-on")), dev);
        }
    }
}

fn publication_difference(name: &str, bytes: &[u8]) -> Option<String> {
    use sha2::{Digest, Sha256};
    let expected = include_str!("fixtures/mode-publication-main.sha256")
        .lines()
        .filter_map(|line| line.split_once("  "))
        .find_map(|(digest, key)| (key == name).then_some(digest))
        .unwrap_or_else(|| panic!("record the main publication for {name}"));
    let actual = format!("{:x}", Sha256::digest(bytes));
    (actual != expected).then(|| {
        format!(
            "{name}: {} bytes, digest {actual}, expected {expected}",
            bytes.len()
        )
    })
}

#[path = "mode-pins/repairs.rs"]
mod repairs;

#[path = "mode-pins/ink.rs"]
mod ink;
#[path = "mode-pins/window.rs"]
mod window;
