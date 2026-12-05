use super::*;

#[test]
#[ignore = "browser publication matrix"]
fn covered_pin_publications() {
    let out = std::path::PathBuf::from(std::env::var_os("EXACT_MODE_PINS_OUT").unwrap());
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    let source = format!(
        r#"routes nav
  tab home "/"
  tab other "/other"

component App
  state on = false
  action flip
    on = not on
  action pick(name: string)
    nav = select(nav, name)
  view
    main navigationKey=`${{top(nav).id}}` navigationBack="back"
{FLIP}      button "Home" press=pick("home") testId="home"
      button "Other" press=pick("other") testId="other"
      text (on ? "roomy" : "compact") testId="state"
      for tab in nav.tabs key=tab.name
        for entry in tab.stack key=entry.id
          if entry.name == "other"
            column navigationKey=`${{entry.id}}` {PIN} testId="parent"
              column {PIN} gap="space" testId="child"
"#
    );
    fixture(&app, &source);
    use exact_engine_api::{Event, Verdict};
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
    for id in ["flip", "other"] {
        let Answered::Node(Some(node)) =
            engine.sync(Question::Find { test_id: id.into() }).unwrap()
        else {
            panic!("missing {id}");
        };
        assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
        assert_eq!(engine.run(), Verdict::Accepted);
    }
    let Answered::Node(Some(child)) = engine
        .sync(Question::Find {
            test_id: "child".into(),
        })
        .unwrap()
    else {
        panic!("engine did not mount the child");
    };
    let gap = &engine.style_trace(child, "row_gap").unwrap()[0].value;
    assert_eq!(gap, "8px");
    drop(engine);
    for dev in [false, true] {
        build(&app, &out.join(format!("covered-pin-{dev}")), dev);
    }
}

#[test]
fn total_pin_publications() {
    let temp = tempfile::tempdir().unwrap();
    let out = std::env::var_os("EXACT_MODE_PINS_OUT")
        .map_or_else(|| temp.path().join("sites"), std::path::PathBuf::from);
    let app = temp.path().join("total");
    let mut failures = Vec::new();
    for (name, test) in [("equal", "n == 1"), ("greater", "n > 0")] {
        fixture(
            &app,
            &format!("component App\n  state n = 0\n  action flip\n    n = 1 - n\n  view\n    column\n{FLIP}      text `${{n}}` testId=\"state\"\n      column -exact-mode=({test} ? \"density=roomy\" : \"density=cozy\") gap=\"space\" box-shadow=\"shade\" testId=\"boundary\"\n"),
        );
        std::fs::write(
            app.join("app.forma"),
            r#"forma pins

axes
  density = compact | roomy | cozy

theme
  space = 4px
    when density=roomy: 8px
  shade: box-shadow = 0 1px 3px light-dark(#000000, #eeeeee)
    when density=roomy: 0 1px 3px #111111
    when density=cozy: 0 1px 3px #222222
"#,
        )
        .unwrap();
        for development in [false, true] {
            let label = format!("total-{name}-{development}");
            let directory = out.join(&label);
            let result = exact_static_web::build(&exact_static_web::Build {
                app: app.clone(),
                out: directory.clone(),
                development,
                fragment: None,
            });
            if result.exit_code != 0 {
                failures.push(format!("{name}/{development}: {:?}", result.findings));
            } else {
                let html = std::fs::read(directory.join("index.html")).unwrap();
                if let Some(difference) = publication_difference(&label, &html) {
                    failures.push(difference);
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn fragment(app: &Path, out: &Path, development: bool) -> exact_op::Envelope {
    exact_static_web::build(&exact_static_web::Build {
        app: app.into(),
        out: out.into(),
        development,
        fragment: Some("guest-app".into()),
    })
}

#[test]
#[ignore = "browser publication matrix"]
fn fragment_sheet_publications() {
    let out = std::path::PathBuf::from(std::env::var_os("EXACT_MODE_PINS_OUT").unwrap());
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("guest");
    fixture(
        &app,
        &format!("component App\n  state on = false\n  action flip\n    on = not on\n  view\n    column\n{FLIP}      column {PIN} gap=\"space\" testId=\"guest\"\n"),
    );
    for dev in [false, true] {
        std::fs::write(app.join("app.forma"), DESIGN).unwrap();
        let initial = out.join(format!("initial-sheet-{dev}"));
        let result = fragment(&app, &initial, dev);
        assert_eq!(result.exit_code, 0, "{:?}", result.findings);
        let path = initial.join("index.html");
        let html = std::fs::read_to_string(&path).unwrap();
        std::fs::write(path, format!("<!doctype html><section id=\"guest-app\"><div data-testid=\"loading\">Loading</div>{html}</section>")).unwrap();

        std::fs::write(
            app.join("app.forma"),
            DESIGN.replace("4px", "6px").replace("8px", "12px"),
        )
        .unwrap();
        let result = fragment(&app, &out.join(format!("rebuilt-sheet-{dev}")), dev);
        assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    }
}

#[test]
#[ignore = "browser publication matrix"]
fn sibling_pin_publications() {
    let out = std::path::PathBuf::from(std::env::var_os("EXACT_MODE_PINS_OUT").unwrap());
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("siblings");
    for size in [8, 512] {
        let mut source = format!("component App\n  state on = false\n  state quiet = false\n  state edited = false\n  action flip\n    on = not on\n  action idle\n    quiet = not quiet\n  action touch\n    edited = not edited\n  view\n    column\n{FLIP}      button \"Quiet\" press=idle testId=\"quiet\"\n      button \"Edit Child\" press=touch testId=\"touch\"\n      column {PIN} opacity=(quiet ? 0.5 : 1) testId=\"outer\"\n");
        for id in 0..size {
            let attr = if id == 0 {
                " opacity=(edited ? 0.5 : 1)"
            } else {
                ""
            };
            source.push_str(&format!(
                "        column {PIN} gap=\"space\" testId=\"pin-{id}\"{attr}\n"
            ));
        }
        fixture(&app, &source);
        for dev in [false, true] {
            build(&app, &out.join(format!("siblings-{size}-{dev}")), dev);
        }
    }
}

#[test]
fn embedded_viewport_mode_publication_names_its_admission_boundary() {
    let temp = tempfile::tempdir().unwrap();
    let app = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mode-viewport");
    for dev in [false, true] {
        let out = temp.path().join(format!("embedded-{dev}"));
        let result = fragment(&app, &out, dev);
        assert_ne!(result.exit_code, 0);
        assert!(
            result.findings.iter().any(|finding| finding
                .message
                .contains("an embedded mount does not measure itself yet")
                && finding.range.is_some()),
            "{:?}",
            result.findings
        );
        assert!(!out.join("index.html").exists());
        let html = build(&app, &temp.path().join(format!("document-{dev}")), dev);
        assert!(
            html.contains("data-exact-mode~="),
            "the standalone control carries mode CSS"
        );
    }
}

#[test]
#[ignore = "browser publication matrix"]
fn fragment_token_edit_publications() {
    let out = std::path::PathBuf::from(std::env::var_os("EXACT_MODE_PINS_OUT").unwrap());
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("guest");
    fixture(
        &app,
        &format!("component App\n  state on = false\n  action flip\n    on = not on\n  view\n    column\n{FLIP}      column {PIN} gap=\"space\" testId=\"boundary\"\n      column gap=\"spare\" testId=\"spare\"\n"),
    );
    let design = format!("{DESIGN}  spare = 2px\n");
    let path = app.join("app.forma");
    std::fs::write(&path, &design).unwrap();
    let host = exact_static_web::Design::read_fragment(&app, "guest-app").unwrap();
    let refusal = host
        .prepare_token_edit("space", "6px")
        .err()
        .expect("the token edit must refuse");
    assert!(refusal.contains("changes a live mode rule"));
    let edit = host.prepare_token_edit("spare", "3px").unwrap();
    let edited = edit.design().to_owned();
    let table = edit.table;
    assert_eq!(std::fs::read_to_string(&path).unwrap(), design);
    std::fs::write(out.join("fragment-edit.json"), table.to_string()).unwrap();
    for dev in [false, true] {
        for (variant, text) in [("live", &design), ("fresh", &edited)] {
            std::fs::write(&path, text).unwrap();
            let dir = out.join(format!("fragment-edit-{variant}-{dev}"));
            let result = fragment(&app, &dir, dev);
            assert_eq!(result.exit_code, 0, "{:?}", result.findings);
            let path = dir.join("index.html");
            let html = std::fs::read_to_string(&path).unwrap();
            std::fs::write(
                path,
                format!(
                    r#"<!doctype html><section id="guest-app" style="--exact-mode-0:99px">{html}</section>"#
                ),
            )
            .unwrap();
        }
    }
}
