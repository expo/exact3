use exact_static_web::Design;
use std::fs;

#[path = "paint_edits/ranges.rs"]
mod ranges;
use ranges::sites_after;

fn app(source: &str) -> tempfile::TempDir {
    let app = tempfile::tempdir().unwrap();
    fs::write(app.path().join("app.contract"), source).unwrap();
    fs::write(
        app.path().join("app.json"),
        include_str!("../../apps/hello/app.json")
            .replace("  \"contractEdition\": \"slate-1\",\n", ""),
    )
    .unwrap();
    app
}

fn publish(app: &tempfile::TempDir) -> Design {
    let mut design = Design::read(app.path()).unwrap();
    let result = design.publish(&app.path().join("published"));
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    design
}

fn full(app: &tempfile::TempDir, source: &str) -> serde_json::Value {
    Design::read(app.path())
        .unwrap()
        .prepare_source(source)
        .unwrap()
}

fn compare_delta(old: &serde_json::Value, new: &serde_json::Value, short: &serde_json::Value) {
    let old_sites = &old["sites"];
    let old = old["styles"].as_object().unwrap();
    let new_styles = new["styles"].as_object().unwrap();
    let changed: serde_json::Map<_, _> = new_styles
        .iter()
        .filter(|(site, value)| old.get(*site) != Some(*value))
        .map(|(site, value)| (site.clone(), value.clone()))
        .collect();
    assert_eq!(
        short["styles"],
        serde_json::Value::Object(changed),
        "changed node-style records"
    );
    assert!(
        short["sites"].is_object(),
        "paint edit carries a range shift"
    );
    assert_eq!(
        sites_after(old_sites, &short["sites"]),
        new["sites"],
        "development sites"
    );
    assert_eq!(short["inputs_sha256"], new["inputs_sha256"], "input digest");
}

#[test]
fn paint_preparation_visits_only_changed_style_records() {
    for count in [8, 64, 512] {
        let before = "component App\n  state count = 0\n  action add\n    count = count + 1\n  view\n    column\n      button press=add opacity=1 testId=\"paint\"\n        text `${count}`\n".to_owned()
            + &(0..count).map(|i| format!("      text \"Retained\" testId=\"retained-{i}\"\n")).collect::<String>();
        let edited = before.replace("opacity=1", "opacity=0.8");
        let app = app(&before);
        let design = publish(&app);
        let short = design.prepare_source(&edited).unwrap();
        assert_eq!(
            short["styles"].as_object().unwrap().len(),
            1,
            "{count} retained rows"
        );
        compare_delta(&full(&app, &before), &full(&app, &edited), &short);
    }
}

#[test]
fn a_fixed_colour_token_uses_the_changed_records() {
    let source = "component App\n  view\n    column\n      text \"First\" color=\"test.ink\"\n      text \"Second\" color=\"test.ink\"\n      text \"Other\"\n";
    let app = app(source);
    fs::write(
        app.path().join("app.forma"),
        "forma paint\n\ntheme\n  test.ink = #1d4ed8  scheme=fixed\n",
    )
    .unwrap();
    let design = publish(&app);
    let checked = design.prepare_token_edit("test.ink", "#B91C1C").unwrap();
    assert!(checked.design().contains("#B91C1C"));
    let short = checked.table;
    let oracle = Design::read(app.path()).unwrap();
    let full = oracle
        .prepare_token_edit("test.ink", "#B91C1C")
        .unwrap()
        .table;
    let old = oracle.prepare_source(source).unwrap();
    assert_eq!(short["styles"].as_object().unwrap().len(), 2);
    assert!(short["sites"].is_object());
    assert_eq!(sites_after(&old["sites"], &short["sites"]), full["sites"]);
    assert_eq!(short["inputs_sha256"], full["inputs_sha256"]);
    for (id, style) in short["styles"].as_object().unwrap() {
        assert_eq!(style, &full["styles"][id]);
        assert!(style.as_str().unwrap().contains("color:#b91c1c"));
    }
    let alias_app = self::app(source);
    fs::write(
        alias_app.path().join("app.forma"),
        "forma paint\n\ntheme\n  test.ink = test.source  scheme=fixed\n  test.source = #1d4ed8  scheme=fixed\n",
    )
    .unwrap();
    let design = publish(&alias_app);
    let next = design
        .prepare_token_edit("test.ink", "#B91C1C")
        .unwrap()
        .table;
    assert!(
        next["sites"].is_array(),
        "changing a token alias rebuilds its provenance chain"
    );
}

#[test]
fn shared_records_match_full_and_edits_outside_the_proof_use_full_preparation() {
    let before = r#"style Paint
  opacity=0.6
component App
  state selected = true
  action toggle
    selected = !selected
  view
    column gap=12
      button press=toggle
        text "Toggle"
      text "First" class=Paint
      text "Second" class=Paint
      text "Conditional" opacity=(selected ? 0.2 : 0.3)
"#;
    let app = app(before);
    let design = publish(&app);
    let old = full(&app, before);
    let paint = before.replace("opacity=0.6", "opacity=0.8");
    let actual = design.prepare_source(&paint).unwrap();
    assert_eq!(actual["styles"].as_object().unwrap().len(), 2);
    compare_delta(&old, &full(&app, &paint), &actual);

    let length = before.replace("gap=12", "gap=16");
    let actual = design.prepare_source(&length).unwrap();
    assert!(actual["sites"].is_array());
    assert_eq!(actual, full(&app, &length));

    let conditional = before.replace("selected ? 0.2 : 0.3", "selected ? 0.3 : 0.2");
    let expected = Design::read(app.path())
        .unwrap()
        .prepare_source(&conditional);
    assert!(expected
        .as_ref()
        .unwrap_err()
        .contains("differs beyond its styles"));
    assert_eq!(design.prepare_source(&conditional), expected);
}

#[test]
fn literal_colour_and_shadow_match_full_preparation() {
    let before = r##"component App
  view
    column
      text "Paint" color="#225588" box-shadow="0 2px 4px #222" testId="paint"
      text "Unchanged"
"##;
    let app = app(before);
    let design = publish(&app);
    let old = full(&app, before);
    for text in [
        before.replace("#225588", "#A33528"),
        before.replace("0 2px 4px #222", "0 1px 3px #555"),
    ] {
        let next = full(&app, &text);
        compare_delta(&old, &next, &design.prepare_source(&text).unwrap());
    }
}

#[path = "paint_edits/accepted.rs"]
mod accepted;
