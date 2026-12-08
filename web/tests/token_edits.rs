use exact_static_web::{Build, Design};
use std::{fs, path::Path};

#[path = "paint_edits/ranges.rs"]
mod ranges;

fn publish(app: &Path, out: &Path, before: &str, after: &str) {
    let source = app.join("app.contract");
    fs::write(&source, before).unwrap();
    let oracle = Design::read(app).unwrap();
    let old = oracle.prepare_source(before).unwrap();
    let full = oracle.prepare_source(after).unwrap();
    let mut design = Design::read(app).unwrap();
    let launched = design.publish(&out.join("development"));
    assert_eq!(launched.exit_code, 0, "{:?}", launched.findings);
    let table = design
        .prepare_source(after)
        .unwrap_or_else(|error| panic!("{}: {error}", out.display()));
    assert_eq!(
        ranges::sites_after(&old["sites"], &table["sites"]),
        full["sites"]
    );
    assert_eq!(table["inputs_sha256"], full["inputs_sha256"]);
    if table["styles"] != full["styles"] {
        let changes: serde_json::Map<_, _> = full["styles"]
            .as_object()
            .unwrap()
            .iter()
            .filter(|(site, value)| old["styles"].get(*site) != Some(*value))
            .map(|(site, value)| (site.clone(), value.clone()))
            .collect();
        assert_eq!(table["styles"], serde_json::Value::Object(changes));
    }
    publications(app, out, &source, before, after, full);
}

fn publications(
    app: &Path,
    out: &Path,
    input: &Path,
    before: &str,
    after: &str,
    table: serde_json::Value,
) {
    for (path, development, text) in [
        ("development", true, before),
        ("development-edited", true, after),
        ("release", false, before),
        ("release-edited", false, after),
    ] {
        if path == "development" && out.join(path).is_dir() {
            continue;
        }
        fs::write(input, text).unwrap();
        let answer = exact_static_web::build(&Build {
            app: app.into(),
            out: out.join(path),
            development,
            fragment: None,
        });
        assert_eq!(answer.exit_code, 0, "{:?}", answer.findings);
    }
    fs::write(out.join("edit.json"), serde_json::to_vec(&table).unwrap()).unwrap();
}

#[test]
fn token_edit_publications() {
    let temp = tempfile::tempdir().unwrap();
    let dest = std::env::var_os("EXACT_TOKEN_EDIT_PUBLICATIONS")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| temp.path().join("publications"));
    let starter = Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/forma-starter");
    let large = std::env::var_os("EXACT_TOKEN_EDIT_LARGE")
        .is_some()
        .then_some(5_000);
    let legacy_manifest = include_str!("../../apps/forma-starter/app.json")
        .replace("  \"contractEdition\": \"slate-1\",\n", "");
    for count in [0, 8, 64, 512].into_iter().chain(large) {
        let app = temp.path().join(count.to_string());
        fs::create_dir(&app).unwrap();
        for name in ["app.json", "app.forma"] {
            fs::copy(starter.join(name), app.join(name)).unwrap();
        }
        let authored = fs::read_to_string(starter.join("app.contract")).unwrap();
        let anchor = "testId=\"starter-primary\", press=increment";
        assert_eq!(authored.matches(anchor).count(), 1);
        let before = authored.replace(anchor, &format!("{anchor}, opacity=1"))
            + &(0..count)
                .map(|i| format!("      text(\"Retained\", testId=\"retained-{i}\")\n"))
                .collect::<String>();
        let after = before.replace("opacity=1", "opacity=0.8");
        publish(&app, &dest.join(count.to_string()), &before, &after);
    }
    for count in [8, 64, 512] {
        let name = format!("keyed-{count}");
        let app = temp.path().join(&name);
        fs::create_dir(&app).unwrap();
        fs::write(app.join("app.json"), &legacy_manifest).unwrap();
        let covered = include_str!("fixtures/turn-covered.contract");
        let input = "input value=draft";
        let visits = "      for t in nav.tabs";
        let scroller = "column navigationKey=`${e.id}`";
        assert_eq!(covered.matches(input).count(), 1);
        assert_eq!(covered.matches(visits).count(), 1);
        assert_eq!(covered.matches(scroller).count(), 1);
        let retained: String = (0..count)
            .map(|i| format!("      text \"Retained\" testId=\"retained-{i}\"\n"))
            .collect();
        let before = covered
            .replace(input, &format!("{input} opacity=1"))
            .replace(
                scroller,
                &format!("{scroller} testId=`scroll-${{e.name}}` overflow-y=\"auto\" height=8"),
            )
            .replace(visits, &format!("{retained}{visits}"));
        let after = before.replace("opacity=1", "opacity=0.8");
        publish(&app, &dest.join(name), &before, &after);
    }
    for count in [8, 64, 512] {
        let name = format!("index-{count}");
        let app = temp.path().join(&name);
        fs::create_dir(&app).unwrap();
        fs::write(app.join("app.json"), &legacy_manifest).unwrap();
        let before = format!(
            r#"routes nav
  tab home "/"
  tab away "/away"
component App
  state shown = true
  action toggle
    shown = !shown
  view
    main navigationKey=`${{top(nav).id}}` testId="index-main"
      button press=toggle testId="toggle"
        text "Toggle"
      for id in [23] key=id
        text "First" opacity=1 testId="first-site"
      for id in [3] key=id
        text "Second" opacity=0.5 testId="second-site"
      if shown
        column testId="subtree"
          for id in range({count}) key=id
            text `${{id}}` padding=2 testId=`index-row-${{id}}`
"#,
        );
        let after = before
            .replace("opacity=1", "opacity=0.8")
            .replace("opacity=0.5", "opacity=0.6")
            .replace("padding=2", "padding=4");
        publish(&app, &dest.join(name), &before, &after);
    }
    for count in [8, 64, 512] {
        let name = format!("viewport-{count}");
        let app = temp.path().join(&name);
        fs::create_dir(&app).unwrap();
        fs::write(app.join("app.json"), &legacy_manifest).unwrap();
        let before = format!(
            r#"shape Window
  width: number
component App
  resource measured = exactViewport() as shape Window
  view
    column testId="viewport-main"
      for id in range({count}) key=id
        text "Reader" opacity=1 testId="viewport-row"
      text (measured.width >= 640 ? "Wide" : "Narrow") testId="viewport-size"
"#
        );
        publish(
            &app,
            &dest.join(name),
            &before,
            &before.replace("opacity=1", "opacity=0.8"),
        );
    }
    for count in [8, 64, 512].into_iter().chain(large) {
        let name = format!("shared-{count}");
        let app = temp.path().join(&name);
        fs::create_dir(&app).unwrap();
        fs::write(app.join("app.json"), &legacy_manifest).unwrap();
        let mut before = String::from(
            "style Pad\n  padding=12\ncomponent App\n  state count = 0\n  action add\n    count = count + 1\n  view\n    column\n      button press=add\n        text `${count}`\n",
        );
        for i in 0..count {
            before.push_str(&format!(
                "      text \"Reader\" class=Pad testId=\"shared-{i}\"\n"
            ));
        }
        publish(
            &app,
            &dest.join(name),
            &before,
            &before.replace("padding=12", "padding=16"),
        );
    }
    let mode = temp.path().join("mode-edit");
    fs::create_dir(&mode).unwrap();
    fs::write(mode.join("app.json"), &legacy_manifest).unwrap();
    fs::write(
        mode.join("app.forma"),
        "forma mode

axes
  density = compact | roomy

theme
  ink = #123456
    when density=roomy: #abcdef
",
    )
    .unwrap();
    let source = r#"component App
  action flip
    setMode("density", "roomy")
  view
    main color="ink"
      button "Flip" press=flip testId="flip"
      column testId="surface" padding=12
        text "Surface"
      button "Open" testId="opener" opacity=1
      column testId="panel" padding=12
        text "Panel"
"#;
    publish(
        &mode,
        &dest.join("mode-edit"),
        source,
        &source
            .replace("padding=12", "padding=16")
            .replace("opacity=1", "opacity=0.8"),
    );
    let region = temp.path().join("cold-region");
    fs::create_dir(&region).unwrap();
    fs::write(region.join("app.json"), &legacy_manifest).unwrap();
    fs::write(
        region.join("app.contract"),
        r#"routes nav
  home "/" render=build
    detail "/detail" render=request
component App
  state count = 1
  action add
    count = count + 1
  action follow(url: string)
    nav = go(nav, url)
  view
    main navigationKey=`${top(nav).id}` navigate=follow
      if top(nav).name == "home"
        button "Add" press=add testId="region-add"
        for id in range(count) key=id
          text `${id}` testId="region-row"
        link href="/detail"
          text "Detail"
      else
        text "Detail"
"#,
    )
    .unwrap();
    let result = exact_static_web::build(&Build {
        app: region,
        out: dest.join("cold-region/release"),
        development: false,
        fragment: None,
    });
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    let marker = temp.path().join("marker");
    fs::create_dir(&marker).unwrap();
    fs::write(marker.join("app.json"), &legacy_manifest).unwrap();
    let before = include_str!("fixtures/token-shape.contract");
    publish(
        &marker,
        &dest.join("marker"),
        before,
        &before.replace("padding=12", "padding=16"),
    );

    let nested = dest.join("nested-roundness");
    let button = before.replace(
        "testId=\"increment\"",
        "testId=\"increment\" border-radius=\"control.radius\"",
    );
    fs::write(marker.join("app.contract"), button).unwrap();
    fs::copy(starter.join("app.forma"), marker.join("app.forma")).unwrap();
    let mut design = Design::read(&marker).unwrap();
    let result = design.publish(&nested.join("development"));
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    let edit = design
        .prepare_ranged_token_edit(
            "roundness",
            "12px",
            Some(&exact_session_host::DialRange {
                bounds: "0px..24px".into(),
                step: None,
            }),
        )
        .unwrap();
    fs::write(nested.join("edit.json"), edit.table.to_string()).unwrap();

    let ordered = dest.join("ordered-color");
    let source = "component App\n  view\n    text \"Reader\" testId=\"reader\" color=\"ui.tint\" width=\"ui.width\"\n";
    fs::write(marker.join("app.contract"), source).unwrap();
    let forms = marker.join("app.forma");
    fs::write(
        &forms,
        "forma starter\n\ndials\n  accent: color = inherit\n\ntheme\n  ui.tint = accent\n  ui.width = 20px\n",
    )
    .unwrap();
    let mut design = Design::read(&marker).unwrap();
    let result = design.publish(&ordered.join("development"));
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    let edit = design.prepare_token_edit("accent", "#245f93").unwrap();
    assert!(edit.table["sites"].is_object());
    fs::write(forms, edit.design).unwrap();
    for (name, development) in [("development-edited", true), ("release-edited", false)] {
        let result = exact_static_web::build(&Build {
            app: marker.clone(),
            out: ordered.join(name),
            development,
            fragment: None,
        });
        assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    }
    fs::write(ordered.join("edit.json"), edit.table.to_string()).unwrap();

    let cold_counter = temp.path().join("cold-counter");
    fs::create_dir(&cold_counter).unwrap();
    fs::write(cold_counter.join("app.json"), &legacy_manifest).unwrap();
    let counter = before
        .replace(
            "  view\n",
            "  action refuse\n    count = count + 1 / 0\n  view\n",
        )
        .replace("testId=\"increment\"", "testId=\"increment\" opacity=1")
        + "      button press=refuse testId=\"refuse\"\n        text \"Refuse\"\n";
    publish(
        &cold_counter,
        &dest.join("cold-counter"),
        &counter,
        &counter.replace("opacity=1", "opacity=0.8"),
    );
    let resource = r#"source load() as shape number[]
  url "https://cold.example/rows"
component App
  resource rows = load() as shape number[] else empty()
  view
    main
      text `${rows.join(",")}` opacity=1 testId="loaded"
"#;
    publish(
        &cold_counter,
        &dest.join("cold-resource"),
        resource,
        &resource.replace("opacity=1", "opacity=0.8"),
    );
    let returns = r#"routes nav
  tab home "/"
  tab away "/away"
component App
  state count = 0
  action fill(size: number)
    count = size
  view
    main navigationKey=`${top(nav).id}` testId="return-mount"
      button press=fill(1000) testId="fill-small"
        text "Fill"
      button press=fill(10000) testId="fill-large"
        text "Fill"
      text "Held" opacity=1 testId="held"
      for id in range(count) key=id
        text "Reader" opacity=1 testId="fresh-leaf"
"#;
    publish(
        &cold_counter,
        &dest.join("return-leaves"),
        returns,
        &returns.replace("opacity=1", "opacity=0.8"),
    );
    let height = counter.replace("padding=12", "height=80");
    publish(
        &cold_counter,
        &dest.join("root-height"),
        &height,
        &height.replace("height=80", "height=\"100%\""),
    );

    let conditional = temp.path().join("conditional-token");
    fs::create_dir(&conditional).unwrap();
    fs::write(conditional.join("app.json"), &legacy_manifest).unwrap();
    fs::write(
        conditional.join("app.contract"),
        r#"routes nav
  tab home "/"
  tab away "/away"
component App
  state selected = true
  action toggle
    selected = !selected
  view
    main navigationKey=`${top(nav).id}`
      button press=toggle testId="toggle"
        text "Toggle"
      text "Reader" color=(selected ? "note.ink" : "black") testId="awaited-color"
"#,
    )
    .unwrap();
    let input = conditional.join("app.forma");
    let before = include_str!("../../apps/notes/app.forma");
    fs::write(&input, before).unwrap();
    let checked = Design::read(&conditional)
        .unwrap()
        .prepare_token_edit("note.ink", "#B91C1C")
        .unwrap();
    assert!(checked.requires_reopen());
    let after = checked.design().to_owned();
    let mut table = checked.table;
    table["reopen"] = true.into();
    publications(
        &conditional,
        &dest.join("conditional-token"),
        &input,
        before,
        &after,
        table,
    );

    let pointer = temp.path().join("pointer-rule");
    fs::create_dir(&pointer).unwrap();
    fs::write(pointer.join("app.json"), &legacy_manifest).unwrap();
    let before = include_str!("../../apps/web-fixture/viewport-pointer/style/app.contract");
    let after = before
        .replace("\"red\"", "\"green\"")
        .replace("\"blue\"", "\"purple\"");
    publish(&pointer, &dest.join("pointer-rule"), before, &after);
}

#[test]
fn resident_publications_select_optional_paint_helpers() {
    let app = tempfile::tempdir().unwrap();
    let manifest = include_str!("../../apps/forma-starter/app.json")
        .replace("  \"contractEdition\": \"slate-1\",\n", "");
    fs::write(app.path().join("app.json"), manifest).unwrap();
    let controls = "    button\n      text \"Button\"\n";
    let shadow = "    text \"Shadow\" box-shadow=\"0px 2px 4px #555555\"\n";
    let marker = "button_layout";
    let mapping = r#""box-shadow""#;
    for (name, element, layout, has_shadow) in [
        ("text", "    text \"Resident\"\n", false, false),
        ("button", controls, true, false),
        ("shadow", shadow, false, true),
    ] {
        fs::write(
            app.path().join("app.contract"),
            format!("component App\n  view\n{element}"),
        )
        .unwrap();
        let development = app.path().join(format!("{name}-dev"));
        let result = Design::read(app.path()).unwrap().publish(&development);
        assert_eq!(result.exit_code, 0, "{:?}", result.findings);
        let html = fs::read_to_string(development.join("index.html")).unwrap();
        assert_eq!(html.contains(marker), layout, "{name}: layout helper");
        assert_eq!(
            html.contains(mapping),
            has_shadow,
            "{name}: shadow CSS mapping"
        );
        let helper = include_str!("../src/host-edit-ranges.js");
        assert_eq!(
            html.matches(helper).count(),
            1,
            "{name}: resident edit helper"
        );
        let release = app.path().join(format!("{name}-release"));
        let result = exact_static_web::build(&Build {
            app: app.path().into(),
            out: release.clone(),
            development: false,
            fragment: None,
        });
        assert_eq!(result.exit_code, 0, "{:?}", result.findings);
        let html = fs::read_to_string(release.join("index.html")).unwrap();
        for piece in [
            marker,
            mapping,
            "hostOwnsStyle",
            "hostValidShift",
            "data-exact-edit-sheet",
        ] {
            assert_eq!(
                html.matches(piece).count(),
                0,
                "{name}: release contains {piece}"
            );
        }
    }
}
