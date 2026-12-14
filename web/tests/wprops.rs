const _: &str = include_str!("../ratchets/wprops_image.toml");
const _: &str = include_str!("../ratchets/wprops_reference.toml");
const _: &str = include_str!("../ratchets/wprops_symbol.toml");
const _: &str = include_str!("../ratchets/wprops_image_state.toml");
use std::path::{Path, PathBuf};
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .find(|p| p.join("apps/hello/app.json").is_file())
        .unwrap()
        .into()
}
fn build(source: &str) -> (tempfile::TempDir, exact_op::Envelope) {
    build_mode(source, false)
}

fn build_mode(source: &str, development: bool) -> (tempfile::TempDir, exact_op::Envelope) {
    publish(app_fixture(source), development)
}

fn app_fixture(source: &str) -> tempfile::TempDir {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    std::fs::create_dir(&app).unwrap();
    std::fs::copy(
        root().join("apps/web-fixture/wprops/app.json"),
        app.join("app.json"),
    )
    .unwrap();
    std::fs::write(app.join("app.contract"), source).unwrap();
    temp
}

fn publish(temp: tempfile::TempDir, development: bool) -> (tempfile::TempDir, exact_op::Envelope) {
    let result = exact_static_web::build(&exact_static_web::Build {
        app: temp.path().join("app"),
        out: temp.path().join("site"),
        development,
        fragment: None,
    });
    (temp, result)
}
#[test]
#[ignore = "hourly: wprops publication"]
fn wprops_publication() {
    let source = include_str!("../../apps/web-fixture/wprops/app.contract");
    let (mut temp, mut result) = build(source);
    let awaiting = include_str!("wprops-awaited.json").contains("viewportFit");
    if awaiting {
        assert_ne!(result.exit_code, 0);
        assert!(format!("{:?}", result.findings).contains("viewportFit"));
        (temp, result) = build(&source.replace(" viewport-fit=\"cover\"", ""));
    }
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    let html = std::fs::read_to_string(temp.path().join("site/index.html")).unwrap();
    assert_eq!(html.matches("name=\"viewport\"").count(), 1);
    assert_eq!(html.contains("viewport-fit=cover"), !awaiting);
    if let Some(out) = std::env::var_os("EXACT_WPROPS_PAGE") {
        std::fs::write(out, &html).unwrap();
    }
}
#[test]
fn wprops_symbol_refusal_names_missing_licensed_art() {
    let (_, result) = build("component Symbols\n  view\n    image \"symbol:sf/flag.checkered\"\n");
    assert_ne!(result.exit_code, 0);
    let licensed = format!("{:?}", result.findings).contains("licensed");
    assert_eq!(
        licensed,
        !include_str!("wprops-awaited.json").contains("licensed")
    );
}
#[test]
fn wprops_ambiguous_reference_names_both_sites() {
    let (_, result) = build("component Refs\n  view\n    column\n      button aria-controls=\"target\"\n        text \"Open\"\n      view id=\"target\"\n      view id=\"target\"\n");
    assert_ne!(result.exit_code, 0);
    let reason = format!("{:?}", result.findings);
    assert_eq!(
        reason.contains("sites"),
        !include_str!("wprops-awaited.json").contains("sites"),
        "{reason}"
    );
}

#[test]
fn wprops_navigation_metadata_keeps_authored_structure() {
    let (temp, result) = build(include_str!(
        "../../apps/web-fixture/wprops/navigation.contract"
    ));
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    let html = std::fs::read_to_string(temp.path().join("site/index.html")).unwrap();
    assert!(html.contains("<header>"));
    assert!(!html.contains("navigationBar") || !html.contains("<script"));
    if let Some(out) = std::env::var_os("EXACT_WPROPS_NAV_PAGE") {
        std::fs::write(out, &html).unwrap();
    }
}
#[test]
fn wprops_tint_prints_current_color_ink() {
    let (temp, result) = build(include_str!("../../apps/web-fixture/wprops/tint.contract"));
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    let html = std::fs::read_to_string(temp.path().join("site/index.html")).unwrap();
    assert!(html.contains("color:#ff0000ff"), "{html}");
    assert!(html.contains("fill:currentcolor"));
}
#[test]
fn wprops_image_state_without_resources_activates() {
    let (temp, result) = build(include_str!("../../apps/web-fixture/wprops/state.contract"));
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    let html = std::fs::read_to_string(temp.path().join("site/index.html")).unwrap();
    if let Some(out) = std::env::var_os("EXACT_WPROPS_STATE_PAGE") {
        std::fs::write(out, html).unwrap();
    }
}
#[test]
#[ignore = "hourly: wprops nested row ids publish"]
fn wprops_nested_row_ids_publish() {
    let (temp, result) = build(include_str!(
        "../../apps/web-fixture/wprops/nested.contract"
    ));
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    let html = std::fs::read_to_string(temp.path().join("site/index.html")).unwrap();
    if let Some(out) = std::env::var_os("EXACT_WPROPS_NESTED_PAGE") {
        std::fs::write(out, html).unwrap();
    }
}

fn compressed(bytes: &[u8]) -> usize {
    use std::io::Write;
    let mut out = vec![];
    {
        let mut encoder = brotli::CompressorWriter::new(&mut out, 4096, 11, 22);
        encoder.write_all(bytes).unwrap();
    }
    out.len()
}
#[test]
fn wprops_feature_costs_hold_their_ratchets() {
    let limits: toml::Value = crate::recorded::ratchets();
    let mut failures = vec![];
    for (name, source, plain) in [
        (
            "wprops_image_state",
            include_str!("../../apps/web-fixture/wprops/state.contract"),
            include_str!("../../apps/web-fixture/wprops/state.contract")
                .replace("image source", "image \"/first.svg\""),
        ),
        (
            "wprops_image",
            include_str!("../../apps/web-fixture/wprops/images.contract"),
            include_str!("../../apps/web-fixture/wprops/images.contract")
                .replace("image product.image", "image \"/first.svg\""),
        ),
        (
            "wprops_reference",
            include_str!("../../apps/web-fixture/wprops/references.contract"),
            include_str!("../../apps/web-fixture/wprops/references.contract")
                .replace(" aria-controls=\"details\"", "")
                .replace(" id=\"details\"", ""),
        ),
    ] {
        let (temp, result) = build(source);
        assert_eq!(result.exit_code, 0, "{:?}", result.findings);
        let (base, verdict) = build(&plain);
        assert_eq!(verdict.exit_code, 0, "{:?}", verdict.findings);
        let page = std::fs::read(temp.path().join("site/index.html")).unwrap();
        let baseline = std::fs::read(base.path().join("site/index.html")).unwrap();
        let raw = page.len() as i64 - baseline.len() as i64;
        let brotli = compressed(&page) as i64 - compressed(&baseline) as i64;
        println!("WPROPS_BYTES {name}: raw={raw} brotli={brotli}");
        let refuses = |bytes: &[u8]| {
            bytes.len() as i64 - baseline.len() as i64 > limits[name]["raw"].as_integer().unwrap()
                || compressed(bytes) as i64 - compressed(&baseline) as i64
                    > limits[name]["brotli"].as_integer().unwrap()
        };
        let mut seed = page.clone();
        seed.resize(
            baseline.len() + limits[name]["raw"].as_integer().unwrap() as usize + 1,
            b' ',
        );
        assert!(
            refuses(&seed),
            "{name}: a byte above the ceiling must refuse"
        );
        if raw > limits[name]["raw"].as_integer().unwrap() {
            failures.push(format!("{name} raw={raw}"));
        }
        if brotli > limits[name]["brotli"].as_integer().unwrap() {
            failures.push(format!("{name} brotli={brotli}"));
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
fn wprops_static_repeated_references_are_scoped() {
    let source="component StaticRefs\n  view\n    column\n      for value in [1,2] key=value\n        column\n          button aria-controls=\"details\"\n            text \"Details\"\n          text `${value}` id=\"details\"\n";
    let (temp, result) = build(source);
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    let html = std::fs::read_to_string(temp.path().join("site/index.html")).unwrap();
    assert!(!html.contains("<script"));
    let ids: Vec<_> = html
        .split(" id=\"")
        .skip(1)
        .map(|s| s.split('"').next().unwrap())
        .collect();
    let refs: Vec<_> = html
        .split(" aria-controls=\"")
        .skip(1)
        .map(|s| s.split('"').next().unwrap())
        .collect();
    assert_eq!(ids.len(), 2);
    assert_ne!(ids[0], ids[1]);
    assert_eq!(refs, ids);
}

#[test]
fn wprops_named_portable_symbols_publish_only_their_art() {
    let source="component Symbols\n  view\n    column\n      image \"symbol:add\" width=24 height=24 color=\"#ff0000\" alt=\"Add\" testId=\"symbol\"\n      image \"symbol:add\" font-size=20 alt=\"Default symbol\" testId=\"default-symbol\"\n      image \"symbol:add\" alt=\"\" testId=\"decorative-symbol\"\n";
    let (temp, result) = build(source);
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    let html = std::fs::read_to_string(temp.path().join("site/index.html")).unwrap();
    assert!(html.contains("M12 5v14M5 12h14"));
    assert!(!html.contains("m6 6 12 12M18 6 6 18"));
    if let Some(out) = std::env::var_os("EXACT_WPROPS_SYMBOL_PAGE") {
        std::fs::write(out, html).unwrap();
    }
}
#[test]
fn wprops_function_choices_resolve_app_icons_and_sf_names() {
    let temp = app_fixture(
        r#"fn choose(n: number) -> string = n == 25 ? "symbol:icon.day" : "symbol:sf/moon.stars.fill"
type Viewport = { width: number, prefersReducedMotion: bool }
component App:
  resource viewport = exactViewport() as shape Viewport
  state n = 25
  action grow:
    n = 75
  view:
    column width=viewport.width:
      image choose(n) width=100 height=30 testId="art"
      button "Grow" press=grow
"#,
    );
    let app = temp.path().join("app");
    std::fs::write(
        app.join("app.forma"),
        r#"forma Sky
icons
  icon.day = icon(sf "sunrise.fill", svg "day.svg")
  icon.night = icon(sf "moon.stars.fill", svg "night.svg")
"#,
    )
    .unwrap();
    std::fs::create_dir(app.join("assets")).unwrap();
    let paths = [("day", "M2 2H22V22H2Z"), ("night", "M12 2L22 22H2Z")];
    for (name, path) in paths {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="{path}"/></svg>"#
        );
        std::fs::write(app.join(format!("assets/{name}.svg")), svg).unwrap();
    }
    let (temp, result) = publish(temp, false);
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    let html = std::fs::read_to_string(temp.path().join("site/index.html")).unwrap();
    for (_, path) in paths {
        assert!(html.contains(path), "{path}");
    }
}

#[test]
fn wprops_live_symbol_rows_publish() {
    let source = include_str!("../../apps/web-fixture/wprops/symbols-live.contract");
    for (replacement, message) in [
        ("/icon.svg", "separate image nodes"),
        ("symbol:sf/missing-glyph", "no licensed portable web glyph"),
    ] {
        let (_, refused) = build(&source.replace("symbol:refresh", replacement));
        assert!(
            refused
                .findings
                .iter()
                .any(|finding| { finding.message.contains(message) && finding.range.is_some() }),
            "{:?}",
            refused.findings
        );
    }
    let (temp, result) = build(source);
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    let html = std::fs::read_to_string(temp.path().join("site/index.html")).unwrap();
    if let Some(out) = std::env::var_os("EXACT_WPROPS_LIVE_SYMBOL_PAGE") {
        std::fs::write(out, html).unwrap();
    }
}
#[test]
#[ignore = "hourly: wprops symbol delivery compares inline and sprite"]
fn wprops_symbol_delivery_compares_inline_and_sprite() {
    for count in [1, 10] {
        let roles = if count == 1 {
            vec!["add"]
        } else {
            exact_kernel_style::generated::SYMBOL_ROLES
                .iter()
                .copied()
                .take(count)
                .collect()
        };
        let source = format!(
            "component Symbols\n  view\n    column\n{}",
            roles
                .iter()
                .map(|role| format!(
                    "      image \"symbol:{role}\" width=24 height=24 alt=\"Add\"\n"
                ))
                .collect::<String>()
        );
        let (temp, result) = build(&source);
        assert_eq!(result.exit_code, 0, "{:?}", result.findings);
        let inline = std::fs::read_to_string(temp.path().join("site/index.html")).unwrap();
        let paths: Vec<_> = inline
            .split("<svg ")
            .skip(1)
            .map(|s| s.split_once('>').unwrap().1.split("</svg>").next().unwrap())
            .collect();
        assert_eq!(
            paths.len(),
            count,
            "every generated source must be accepted"
        );
        let mut sprite = inline.clone();
        let mut definitions = String::new();
        for (i, path) in paths.iter().enumerate() {
            assert_eq!(sprite.matches(path).count(), 1);
            sprite = sprite.replacen(path, &format!("<use href=\"#exact-{i}\"></use>"), 1);
            definitions.push_str(&format!(
                "<symbol id=\"exact-{i}\" viewBox=\"0 0 24 24\">{path}</symbol>"
            ));
        }
        assert_eq!(sprite.matches("<body>").count(), 1);
        sprite = sprite.replacen(
            "<body>",
            &format!("<body><svg aria-hidden=\"true\" style=\"display:none\">{definitions}</svg>"),
            1,
        );
        println!(
            "WPROPS_SYMBOLS count={count} inline={}/{} sprite={}/{} raw/Brotli",
            inline.len(),
            compressed(inline.as_bytes()),
            sprite.len(),
            compressed(sprite.as_bytes())
        );
        if count == 1 {
            let (base, result) = build(&source.replace("symbol:add", "/first.svg"));
            assert_eq!(result.exit_code, 0);
            let base = std::fs::read(base.path().join("site/index.html")).unwrap();
            println!(
                "WPROPS_BYTES wprops_symbol: raw={} brotli={}",
                inline.len() as i64 - base.len() as i64,
                compressed(inline.as_bytes()) as i64 - compressed(&base) as i64
            );
            let limits: toml::Value = crate::recorded::ratchets();
            assert!(
                inline.len() as i64 - base.len() as i64
                    <= limits["wprops_symbol"]["raw"].as_integer().unwrap()
            );
            assert!(
                compressed(inline.as_bytes()) as i64 - compressed(&base) as i64
                    <= limits["wprops_symbol"]["brotli"].as_integer().unwrap()
            );
        }
        assert!(
            compressed(inline.as_bytes()) <= compressed(sprite.as_bytes()),
            "choose the lower delivered closure for {count} symbols"
        );
    }
}
#[test]
#[ignore = "hourly: wprops repeated alerts publish"]
fn wprops_repeated_alerts_publish() {
    let (temp, result) = build(include_str!(
        "../../apps/web-fixture/wprops/alerts.contract"
    ));
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    if let Some(out) = std::env::var_os("EXACT_WPROPS_ALERT_PAGE") {
        std::fs::copy(temp.path().join("site/index.html"), out).unwrap();
    }
}
#[test]
fn wprops_raster_tint_keeps_its_named_mask_dependency() {
    for source in ["component Raster\n  view\n    image \"/first.svg\" width=40 height=20 -exact-tint-color=\"#ff0000\"\n".to_string(),include_str!("../../apps/web-fixture/wprops/images.contract").replace("alt=\"Product\"","alt=\"Product\" -exact-tint-color=\"#ff0000\"")] {
        let (_,result)=build(&source);
        assert_ne!(result.exit_code,0);
        assert!(format!("{:?}",result.findings).contains("template image mask"));
    }
}

#[test]
fn wprops_raster_accent_keeps_the_image_in_both_publications() {
    for development in [false, true] {
        for accent in ["red", "auto"] {
            let source = format!("component Raster\n  view\n    image \"/photo.png\" width=40 height=20 alt=\"Photo\" accent-color=\"{accent}\"\n");
            let (temp, result) = build_mode(&source, development);
            assert_eq!(result.exit_code, 0, "{accent}: {:?}", result.findings);
            let html = std::fs::read_to_string(temp.path().join("site/index.html")).unwrap();
            assert!(
                html.contains("<img ") && html.contains("src=\"/photo.png\""),
                "{html}"
            );
            assert!(!html.contains("mask-image:"), "{html}");
        }
    }
}

/// A paragraph's runs, plain and emphasised, project inline and in order, in
/// the page and in the view a development page renders again.
#[test]
fn wprops_paragraph_runs_project_inline_in_both_publications() {
    let source = "component Prose\n  view\n    column\n      p testId=\"para\"\n        text \"Please \"\n        strong \"Read\"\n        text \" it \"\n        em \"now\"\n        text \".\"\n";
    let runs = [
        ">Please </span>",
        ">Read</strong>",
        "> it </span>",
        ">now</em>",
        ">.</span>",
    ];
    for development in [false, true] {
        let (temp, result) = build_mode(source, development);
        assert_eq!(result.exit_code, 0, "{:?}", result.findings);
        let html = std::fs::read_to_string(temp.path().join("site/index.html")).unwrap();
        let at = html.find("data-testid=\"para\"").expect("the paragraph");
        let para = &html[at..at + html[at..].find("</div>").expect("its close")];
        assert!(!para.contains("<div"), "{para}");
        let mut from = 0;
        for run in runs {
            let found = para[from..]
                .find(run)
                .unwrap_or_else(|| panic!("{run} after {from}: {para}"));
            from += found + run.len();
        }
        if development {
            let tags: Vec<&str> = html
                .split("tag:'")
                .skip(1)
                .filter_map(|t| t.split('\'').next())
                .collect();
            assert!(
                tags.ends_with(&["span", "strong", "span", "em", "span"]),
                "{tags:?}"
            );
        }
    }
}

/// A run a loop shows is still a run of its paragraph: the view a development
/// page renders again finds the paragraph across the arm.
#[test]
fn wprops_a_run_an_arm_shows_is_inline_in_both_publications() {
    let source = "component Prose\n  view\n    column\n      p testId=\"para\"\n        text \"Please \"\n        for w in [\"Read\"] key=w\n          strong w\n          text \" now\"\n        text \".\"\n";
    for development in [false, true] {
        let (temp, result) = build_mode(source, development);
        assert_eq!(result.exit_code, 0, "{:?}", result.findings);
        let html = std::fs::read_to_string(temp.path().join("site/index.html")).unwrap();
        let at = html.find("data-testid=\"para\"").expect("the paragraph");
        let para = &html[at..at + html[at..].find("</div>").expect("its close")];
        assert!(!para.contains("<div"), "{para}");
        assert!(
            para.contains(">Read</strong>") && para.contains("> now</span>"),
            "{para}"
        );
        let tags: Vec<&str> = html
            .split("tag:'")
            .skip(1)
            .filter_map(|t| t.split('\'').next())
            .collect();
        let mut tags = tags;
        tags.sort();
        let want: &[&str] = match development {
            true => &["div", "div", "span", "span", "span", "strong"],
            false => &[],
        };
        assert_eq!(tags, want);
    }
}

#[test]
fn wprops_prose_projects_in_both_publications() {
    let source = r#"component Prose
  view
    column
      p "Intro"
      strong "Bold"
      em "Italic"
      blockquote
        p "Quote"
      ul
        li
          p "Bullet"
      ol
        li
          p "Number"
"#;
    for development in [false, true] {
        let (temp, result) = build_mode(source, development);
        assert_eq!(result.exit_code, 0, "{:?}", result.findings);
        let html = std::fs::read_to_string(temp.path().join("site/index.html")).unwrap();
        for fact in [
            "role=\"paragraph\"",
            "role=\"blockquote\"",
            "<ul",
            "<ol",
            "<li",
            "<strong",
            "<em",
            "font-weight:700",
            "font-style:italic",
            "Intro",
            "Bold",
            "Italic",
            "Quote",
            "Bullet",
            "Number",
        ] {
            assert!(html.contains(fact), "missing {fact}: {html}");
        }
    }
}
#[test]
#[ignore = "hourly: wprops literal marker text does not link image code"]
fn wprops_literal_marker_text_does_not_link_image_code() {
    for image in ["", "      image \"/first.svg\"\n"] {
        let source = include_str!("../../apps/web-fixture/wprops/references.contract");
        let anchor = "\n    column:\n";
        assert_eq!(source.matches(anchor).count(), 1);
        let source = source.replacen(
            anchor,
            &format!("{anchor}{image}      text \"$image(\"\n"),
            1,
        );
        let (a, result) = build(&source);
        assert_eq!(result.exit_code, 0);
        let (b, result) = build(&source.replace("$image(", "$imagx("));
        assert_eq!(result.exit_code, 0);
        assert_eq!(
            std::fs::metadata(a.path().join("site/index.html"))
                .unwrap()
                .len(),
            std::fs::metadata(b.path().join("site/index.html"))
                .unwrap()
                .len()
        );
    }
}

#[test]
fn viewport_fit_publishes_safe_area_environment_lengths() {
    let source = "component SafeArea\n  view\n    column viewport-fit=\"cover\" padding-top=\"env(safe-area-inset-top)\" padding-right=\"env(safe-area-inset-right)\" padding-bottom=\"env(safe-area-inset-bottom)\" padding-left=\"env(safe-area-inset-left)\"\n      text \"Safe\"\n";
    let (temp, result) = build(source);
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    let html = std::fs::read_to_string(temp.path().join("site/index.html")).unwrap();
    assert_eq!(html.matches("viewport-fit=cover").count(), 1);
    assert!(
        html.contains("padding:env(safe-area-inset-top) env(safe-area-inset-right) env(safe-area-inset-bottom) env(safe-area-inset-left);"),
        "{html}"
    );
}
