use exact_kernel_style::{RowValue, StyleId};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{fs, path::Path};
const SOURCE: &str = include_str!("../../apps/web-fixture/shadow/app.contract");
const FIRST: &str = "0px 2px 4px light-dark(#555555, #aaaaaa)";
fn publish(name: &str, source: &str, development: bool) -> (tempfile::TempDir, exact_op::Envelope) {
    publish_options(name, source, development, None, None)
}
fn publish_options(
    name: &str,
    source: &str,
    development: bool,
    scheme: Option<&str>,
    fragment: Option<&str>,
) -> (tempfile::TempDir, exact_op::Envelope) {
    let temp = tempfile::tempdir().unwrap();
    let manifest = include_str!("../../apps/web-fixture/shadow/app.json");
    let mut manifest: serde_json::Value = serde_json::from_str(manifest).unwrap();
    if let Some(scheme) = scheme {
        manifest["userInterfaceStyle"] = json!(scheme);
    }
    fs::write(
        temp.path().join("app.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    fs::write(temp.path().join("app.contract"), source).unwrap();
    let result = exact_static_web::build(&exact_static_web::Build {
        app: temp.path().into(),
        out: temp.path().join("site"),
        development,
        fragment: fragment.map(str::to_owned),
    });
    if result.exit_code == 0 {
        record_html(temp.path(), "index.html", name, development);
    }
    (temp, result)
}
fn record_html(app: &Path, file: &str, name: &str, development: bool) {
    if let Some(out) = std::env::var_os("EXACT_SHADOW_OUTPUT") {
        fs::create_dir_all(&out).unwrap();
        let mode = if development {
            "development"
        } else {
            "release"
        };
        fs::copy(
            app.join("site").join(file),
            Path::new(&out).join(format!("{name}-{mode}.html")),
        )
        .unwrap();
    }
}

fn constant(value: &str) -> String {
    format!(
        "component Shadow:\n  view:\n    button box-shadow=\"{value}\" testId=\"shadow\":\n      text \"Shadow\"\n"
    )
}
const DEAD_SHADOW: &str = r#"component Shadow
  state changed = false
  view
    column
      if false
        button box-shadow=(changed ? "0px 2px 4px #555555" : "0px 2px 4px #aaaaaa")
          text "Hidden"
      text "Visible"
"#;

#[test]
fn never_mounted_shadow_keeps_static_document_bytes() {
    let (site, result) = publish("dead", DEAD_SHADOW, false);
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    let html = fs::read(site.path().join("site/index.html")).unwrap();
    assert!(
        html == include_bytes!("shadow-before/dead-shadow.html").as_slice(),
        "a shadow on an uncreated node changes the complete release document ({} bytes)",
        html.len()
    );
}
#[test]
fn local_membership_publishes_with_an_unmounted_shadow() {
    let source = r#"component Shadow:
  state changed = false
  action change:
    changed = true
  view:
    column:
      if false:
        button box-shadow=(changed ? "0px 2px 4px #555555" : "0px 2px 4px #aaaaaa"):
          text "Hidden"
      button "Change" press=change
      if changed:
        text "Visible"
"#;
    let (temp, result) = publish("dead-with-mutable-region", source, false);
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    let html = fs::read_to_string(temp.path().join("site/index.html")).unwrap();
    assert!(html.contains(">Change</div>"));
    assert!(!html.contains(">Hidden</div>"));
    assert!(!html.contains(">Visible</div>"));
}

#[test]
fn shadow_free_hello_keeps_release_and_development_bytes() {
    let baseline: serde_json::Value =
        serde_json::from_str(include_str!("shadow-before/hello.json")).unwrap();
    let app = Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/hello");
    for (mode, development) in [("release", false), ("development", true)] {
        let temp = tempfile::tempdir().unwrap();
        let out = temp.path().join("site");
        let result = exact_static_web::build(&exact_static_web::Build {
            app: app.clone(),
            out: out.clone(),
            development,
            fragment: None,
        });
        assert_eq!(result.exit_code, 0, "{:?}", result.findings);
        record_html(temp.path(), "index.html", "hello", development);
        let html = fs::read(out.join("index.html")).unwrap();
        document_identity("hello", &baseline, mode, &html);
    }
}

fn document_identity(key: &str, baseline: &serde_json::Value, mode: &str, html: &[u8]) -> String {
    let digest = format!("{:x}", Sha256::digest(html));
    if mode == "development" && std::env::var("EXACT_SHADOW_IDENTITY_RECORD").as_deref() == Ok("1")
    {
        let mut row = baseline[key].clone();
        row[mode] = json!(digest);
        recorded::write("shadow-before", key, &row);
    } else {
        assert_eq!(
            Some(digest.as_str()),
            baseline[key][mode].as_str(),
            "{mode} {key} differs from the recorded complete HTML ({} raw bytes)",
            html.len()
        );
    }
    digest
}
#[test]
fn shadow_publication() {
    let mut failures = vec![];
    for development in [false, true] {
        for (name, source) in [
            ("live", SOURCE.to_string()),
            (
                "rebuilt",
                SOURCE.replace("changed = false", "changed = true"),
            ),
            ("constant", constant(FIRST)),
        ] {
            let (temp, result) = publish(name, &source, development);
            if include_str!("shadow-awaited.json").contains("box_shadow") {
                assert_ne!(result.exit_code, 0, "listed shadow must still refuse");
                assert!(format!("{:?}", result.findings).contains("style box_shadow projection"));
                if development {
                    assert!(
                        format!("{:?}", result.findings).contains("resource style 57 projection")
                    );
                }
                continue;
            }
            if result.exit_code != 0 {
                failures.push(format!(
                    "{name} development={development}: {:?}",
                    result.findings
                ));
                continue;
            }
            if name == "constant" {
                for scheme in ["light", "dark"] {
                    let source = source.replace(
                        "button box-shadow",
                        &format!("button color-scheme=\"{scheme}\" box-shadow"),
                    );
                    let (_, result) = publish(&format!("forced-{scheme}"), &source, development);
                    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
                }
            }
            if name == "constant" && !development {
                let html = fs::read_to_string(temp.path().join("site/index.html")).unwrap();
                assert!(!html.contains("<script"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
#[test]
fn shadow_scheme_publications() {
    let paired = constant(FIRST);
    let mixed = SOURCE.replace(FIRST, "0px 2px 4px #555555");
    for development in [false, true] {
        for (name, source, scheme, fragment) in [
            ("fixed", constant("0px 2px 4px #555555"), None, None),
            ("none", constant("none"), None, None),
            ("manifest-light", paired.clone(), Some("light"), None),
            ("manifest-dark", paired.clone(), Some("dark"), None),
            ("fragment", paired.clone(), None, Some("mount")),
            ("fragment-dark", paired.clone(), Some("dark"), Some("mount")),
            ("mixed", mixed.clone(), None, None),
            ("routes-home", shadow_routes(), None, None),
        ] {
            let source = if name == "fixed" || name == "none" {
                source.replace(
                    "button ",
                    "button background-color=\"light-dark(#dddddd, #222222)\" ",
                )
            } else {
                source
            };
            let (_, result) = publish_options(name, &source, development, scheme, fragment);
            assert_eq!(result.exit_code, 0, "{name}: {:?}", result.findings);
        }
    }
}

fn shadow_routes() -> String {
    format!(
        "routes nav\n  home \"/\" render=build\n  shadow \"/shadow\" render=build\ncomponent App\n  view\n    column\n      if top(nav).name == \"shadow\"\n        button box-shadow=\"{FIRST}\"\n          text \"Shadow\"\n      else\n        text \"Plain\"\n"
    )
}

#[test]
fn source_shadow_edit_prepares_the_candidate_document_scheme() {
    let app = tempfile::tempdir().unwrap();
    fs::write(
        app.path().join("app.json"),
        include_str!("../../apps/web-fixture/shadow/app.json"),
    )
    .unwrap();
    let design =
        "forma shadows\n\ntheme\n  ink = #555555\n  shadow.rest: box-shadow = 0 2px 4px ink\n";
    fs::write(app.path().join("app.forma"), design).unwrap();
    let source = constant("shadow.rest");
    fs::write(app.path().join("app.contract"), &source).unwrap();
    let host = exact_static_web::Design::read(app.path()).unwrap();
    assert!(host.prepare_token_edit("ink", "#224466").is_ok());

    let token = host
        .prepare_token_edit("ink", "light-dark(#555555, #aaaaaa)")
        .err();
    let source_edit = host.prepare_source(&constant(FIRST)).unwrap();
    assert_eq!(
        token.as_deref(),
        Some(
            "ink: editing this token changes the document scheme for a paired box-shadow; rebuild the page"
        )
    );
    assert!(source_edit["edit_css"]
        .as_str()
        .unwrap()
        .contains("html{color-scheme:light dark}"));
    assert_eq!(host.source(), source);
    assert_eq!(
        fs::read_to_string(app.path().join("app.forma")).unwrap(),
        design
    );

    fs::write(app.path().join("app.contract"), constant(FIRST)).unwrap();
    for development in [false, true] {
        let out = app.path().join(if development { "dev" } else { "release" });
        let result = exact_static_web::build(&exact_static_web::Build {
            app: app.path().into(),
            out: out.clone(),
            development,
            fragment: None,
        });
        assert_eq!(result.exit_code, 0, "{:?}", result.findings);
        assert!(fs::read_to_string(out.join("index.html"))
            .unwrap()
            .contains("html{color-scheme:light dark}"));
    }
}

#[test]
fn token_edit_that_changes_live_shadow_alternatives_requires_rebuild() {
    let app = tempfile::tempdir().unwrap();
    fs::write(
        app.path().join("app.json"),
        include_str!("../../apps/web-fixture/shadow/app.json"),
    )
    .unwrap();
    let design = "forma shadows\n\ntheme\n  ink = #555555\n  spare = #111111\n  shadow.rest: box-shadow = 0 2px 4px ink\n  shadow.raised: box-shadow = 3px -1px 4px 2px ink\n";
    fs::write(app.path().join("app.forma"), design).unwrap();
    let source = SOURCE.replace(FIRST, "shadow.rest").replace(
        "3px -1px 4px 2px light-dark(#224466, #aaccee)",
        "shadow.raised",
    );
    fs::write(app.path().join("app.contract"), source).unwrap();
    let host = exact_static_web::Design::read(app.path()).unwrap();
    let draft = host.prepare_token_edit("spare", "#222222").unwrap();
    assert!(draft.design().contains("spare = #222222"));
    drop(draft);
    let reason = host
        .prepare_token_edit("ink", "#224466")
        .err()
        .expect("the token edit must refuse");
    assert_eq!(
        reason,
        "ink: editing this token changes a live box-shadow; rebuild the page"
    );
    assert_eq!(
        fs::read_to_string(app.path().join("app.forma")).unwrap(),
        design
    );
    let accepted = host.prepare_token_edit("ink", "#555555").unwrap();
    assert!(accepted.design().contains("spare = #111111"));
}

fn build_routes(source: &str) -> String {
    format!("routes nav\n  home \"/\" render=build\n  other \"/other\" render=build\n{source}")
}

#[test]
fn two_build_routes_publish_the_same_local_shadow_region() {
    let source = build_routes(SOURCE);
    for development in [true, false] {
        let (temp, result) = publish("build-routes", &source, development);
        assert_eq!(
            result.exit_code, 0,
            "development={development}: {:?}",
            result.findings
        );
        let other = "other/index.html";
        assert_eq!(
            fs::read(temp.path().join("site/index.html")).unwrap(),
            fs::read(temp.path().join("site").join(other)).unwrap(),
            "both literal routes publish the same shadow"
        );
        record_html(temp.path(), other, "build-routes-other", development);
    }
    let reads_router = source.replace("text \"Change shadow\"", "text top(nav).name");
    let (temp, result) = publish("reads-router", &reads_router, false);
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    // A route read is stateful. Each literal route must publish its own name.
    for (file, name) in [("index.html", "home"), ("other/index.html", "other")] {
        let html = fs::read_to_string(temp.path().join("site").join(file)).unwrap();
        assert!(
            html.contains(&format!(">{name}<")),
            "{file} did not show {name}"
        );
        assert!(html.contains("box-shadow:"), "{file} lost its shadow");
    }
}
#[test]
fn shadow_runner_values() {
    #[path = "support/core_engine.rs"]
    mod core_engine;
    let plan = contract::compile(SOURCE).unwrap();
    let mut runner = core_engine::TestRunner::boot(plan, (), Default::default(), "/").unwrap();
    let key = runner.kernel().find_first_by_test_id("shadow").unwrap();
    let id = runner.kernel().node_by_key(key).unwrap().id;
    let mut values = vec![];
    for changed in [false, true] {
        if changed {
            runner.dispatch(id, core_engine::TestEvent::Press).unwrap();
        }
        let node = runner.kernel().node(id).unwrap();
        let RowValue::BoxShadow(shadows) = node.style.get(StyleId::BoxShadow) else {
            panic!("typed shadow")
        };
        assert_eq!(shadows.shadows().len(), 1);
        let exact_kernel_style::style::BoxShadow {
            color,
            offset,
            blur,
            spread,
            inset,
        } = shadows.shadows()[0];
        let colors = [false, true].map(|dark| {
            let c = color.resolve(dark);
            json!([c.r(), c.g(), c.b(), c.a()])
        });
        values.push(json!({"offset":[offset.x,offset.y],"blur":blur,"spread":spread,"inset":inset,"colors":colors}));
    }
    println!("SHADOW_RUNNER {values:?}");
    if let Some(out) = std::env::var_os("EXACT_SHADOW_OUTPUT") {
        fs::create_dir_all(&out).unwrap();
        fs::write(
            Path::new(&out).join("runner.json"),
            serde_json::to_vec(&values).unwrap(),
        )
        .unwrap();
    }
}

#[test]
fn shadow_layers_keep_order_alpha_and_inset() {
    let live = SOURCE
        .replace(FIRST, "0 0 0 1px #fff, 0 4px 18px #0008")
        .replace(
            "3px -1px 4px 2px light-dark(#224466, #aaccee)",
            "inset 0 0 0 1px #fff",
        );
    for development in [false, true] {
        let (_dir, result) = publish("live-layers", &live, development);
        assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    }
    for (value, css) in [
        (
            "0 0 0 1px #fff, 0 4px 18px #0008",
            "0px 0px 0px 1px #ffffffff, 0px 4px 18px 0px #00000088",
        ),
        ("inset 0 0 0 1px #fff", "inset 0px 0px 0px 1px #ffffffff"),
    ] {
        for development in [false, true] {
            let (dir, result) = publish("layers", &constant(value), development);
            assert_eq!(result.exit_code, 0, "{:?}", result.findings);
            let html = fs::read_to_string(dir.path().join("site/index.html")).unwrap();
            assert!(html.contains(&format!("box-shadow:{css};")), "{html}");
            if !development {
                assert!(!html.contains("<script"));
            }
        }
    }
}
#[test]
fn shadow_non_numeric_lengths_are_refused() {
    let unrecognized = "a word is neither a length in px (unitless zero) nor a colour";
    for (value, reason) in [
        ("1em 2px 4px #555555", unrecognized),
        ("0px 2px -1px #555555", "a blur radius is never negative"),
        ("NaNpx 2px 4px #555555", unrecognized),
    ] {
        for development in [false, true] {
            let (temp, result) = publish("invalid", &constant(value), development);
            assert_ne!(result.exit_code, 0, "{value} must refuse");
            assert!(!temp.path().join("site").exists());
            let expected =
                format!("`box-shadow=\"{value}\"` is not a valid `box-shadow`: {reason}");
            let matches = |findings: &[exact_diag::Diagnostic]| match findings {
                [d] => {
                    d.id == "web.input-invalid"
                        && d.message == expected
                        && d.range
                            .as_ref()
                            .is_some_and(|r| r.line == 3 && r.column == 12)
                        && !d.fixes.is_empty()
                }
                _ => false,
            };
            assert!(matches(&result.findings), "{:?}", result.findings);
            let mut seed = result.findings;
            seed[0].message = "box-shadow".to_owned();
            assert!(
                !matches(&seed),
                "a property name alone is not the length diagnostic"
            );
        }
    }
}

#[test]
fn filters_publish_in_both_profiles() {
    for attribute in ["filter", "backdrop-filter"] {
        let source = constant(FIRST)
            .replace("box-shadow", attribute)
            .replace(FIRST, "blur(2px)");
        for development in [false, true] {
            let (_, result) = publish(attribute, &source, development);
            assert_eq!(result.exit_code, 0, "{:?}", result.findings);
        }
    }
}

#[test]
fn live_clip_validates_each_shape_before_publication() {
    let source = r#"component App:
  state clipped = true
  action toggle:
    clipped = !clipped
  view:
    column:
      button "Toggle" press=toggle testId="toggle"
      button testId="entry" width=100 height=60 clip-path=(clipped ? "inset(50%)" : "none"):
        text "Diary entry"
"#;
    for development in [false, true] {
        let (_, result) = publish("live-clip", source, development);
        assert_eq!(result.exit_code, 0, "{:?}", result.findings);
        let unresolved = source.replace("\"none\"", "\"url(#missing)\"");
        let (_, result) = publish("unresolved-clip", &unresolved, development);
        assert_ne!(result.exit_code, 0);
        assert!(
            result.findings.iter().any(
                |d| d.message.contains("clip") && d.range.as_ref().is_some_and(|r| r.line == 8)
            ),
            "{:?}",
            result.findings
        );
    }
}

#[test]
fn unsupported_paint_shapes_are_located_in_both_profiles() {
    for (attribute, value, reason) in [
        (
            "shape-outside",
            "circle(25%)",
            "cannot emit the shape_outside style",
        ),
        (
            "clip-path",
            "url(#shape)",
            "use a basic shape or `path()` on a box",
        ),
    ] {
        for development in [false, true] {
            let source = constant(FIRST)
                .replace("box-shadow", attribute)
                .replace(FIRST, value);
            let (_, result) = publish("paint-refusal", &source, development);
            assert_ne!(result.exit_code, 0);
            assert!(
                result.findings.iter().any(|d| d.message.contains(reason)
                    && d.range.as_ref().is_some_and(|range| range.line == 3)),
                "{:?}",
                result.findings
            );
        }
    }
}

#[test]
fn shadow_cost_publications() {
    for size in [8, 64] {
        let source = format!(
            "component Shadow\n  state changed = false\n  action change\n    changed = !changed\n  view\n    column\n      button box-shadow=(changed ? \"3px -1px 4px 2px light-dark(#224466, #aaccee)\" : \"{FIRST}\") press=change testId=\"shadow\"\n        text \"Change shadow\"\n      for value in range({size}) key=value\n        text \"Retained\" testId=\"retained\"\n"
        );
        for development in [false, true] {
            let (_, result) = publish(&format!("rows-{size}"), &source, development);
            assert_eq!(result.exit_code, 0, "{:?}", result.findings);
            let (temp, result) = publish(
                &format!("build-routes-rows-{size}"),
                &build_routes(&source),
                development,
            );
            assert_eq!(result.exit_code, 0, "{:?}", result.findings);
            record_html(
                temp.path(),
                "other/index.html",
                &format!("build-routes-other-rows-{size}"),
                development,
            );
        }
    }
}

const _: &str = include_str!("../ratchets/shadow_constant.toml");
const _: &str = include_str!("../ratchets/shadow_live.toml");
#[allow(dead_code)]
#[path = "support/records.rs"]
mod recorded;
fn compressed(bytes: &[u8]) -> usize {
    if bytes.is_empty() {
        return 0;
    }
    use std::io::Write;
    let mut output = vec![];
    {
        let mut writer = brotli::CompressorWriter::new(&mut output, 4096, 11, 22);
        writer.write_all(bytes).unwrap();
    }
    output.len()
}
fn scripts(html: &str) -> String {
    html.split("<script>")
        .skip(1)
        .map(|s| s.split("</script>").next().unwrap())
        .collect()
}
const BYTE_KEYS: [&str; 4] = ["raw", "brotli", "script_raw", "script_brotli"];

fn shadow_bytes(name: &str, source: &str) -> [usize; 4] {
    let (temp, result) = publish(name, source, false);
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    let html = fs::read_to_string(temp.path().join("site/index.html")).unwrap();
    let script = scripts(&html);
    [
        html.len(),
        compressed(html.as_bytes()),
        script.len(),
        compressed(script.as_bytes()),
    ]
}
fn byte_failures(name: &str, counts: [usize; 4], ceilings: [usize; 4]) -> Vec<String> {
    BYTE_KEYS
        .into_iter()
        .zip(counts)
        .zip(ceilings)
        .filter(|&((_, count), ceiling)| count > ceiling)
        .map(|((key, count), ceiling)| format!("shadow_{name}.{key}: {count} > {ceiling}"))
        .collect()
}

#[test]
fn shadow_bytes_and_helpers() {
    let mut failures = vec![];
    let limits = recorded::ratchets();
    // A real changed publication establishes growth in each dimension.
    let label = "Change shadow";
    assert_eq!(SOURCE.matches(label).count(), 1);
    let seed = SOURCE.replacen(
        label,
        "Toggle between the compact and raised shadow treatments",
        1,
    );
    let grown = shadow_bytes("byte-seed", &seed);
    for (name, source) in [("constant", constant(FIRST)), ("live", SOURCE.to_string())] {
        let counts = shadow_bytes(name, &source);
        println!(
            "SHADOW_BYTES {name}: document={}/{} script={}/{} raw/Brotli",
            counts[0], counts[1], counts[2], counts[3]
        );
        if std::env::var("EXACT_SHADOW_RECORD").as_deref() == Ok("1") {
            fs::write(Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("ratchets/shadow_{name}.toml")), format!("# One outer shadow, including automatic light/dark CSS; no shadow-specific script helper.\n[shadow_{name}]\nraw = {}\nbrotli = {}\nscript_raw = {}\nscript_brotli = {}\n", counts[0], counts[1], counts[2], counts[3])).unwrap();
        } else {
            let ceilings = BYTE_KEYS
                .map(|key| limits[format!("shadow_{name}")][key].as_integer().unwrap() as usize);
            failures.extend(byte_failures(name, counts, ceilings));
        }

        // Publish a real changed page. Test each dimension with the other three
        // open, so a raw byte refusal cannot stand in for a Brotli refusal.
        assert!(byte_failures(name, counts, counts).is_empty());
        for (index, key) in BYTE_KEYS.iter().enumerate() {
            let mut ceiling = [usize::MAX; 4];
            ceiling[index] = counts[index];
            let mut one_over = counts;
            one_over[index] += 1;
            for changed in [one_over, grown] {
                let refusal = format!(
                    "shadow_{name}.{key}: {} > {}",
                    changed[index], counts[index]
                );
                assert_eq!(
                    byte_failures(name, changed, ceiling),
                    std::slice::from_ref(&refusal)
                );
                println!("SHADOW_BYTE_SEED {refusal}");
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn shadow_only_selects_local_transaction() {
    let plain = include_str!("fixtures/one-checkbox.contract");
    for (name, source) in [("plain-local", plain), ("shadow-local", SOURCE)] {
        assert_eq!(contract::compile(source).unwrap().handlers.len(), 1);
        let (temp, result) = publish(name, source, false);
        assert_eq!(result.exit_code, 0, "{:?}", result.findings);
        let script = scripts(&fs::read_to_string(temp.path().join("site/index.html")).unwrap());
        assert!(!script.is_empty(), "{name}: a local update needs a handler");
        assert!(
            script.contains("function turn(body){"),
            "{name}: local updates use a turn"
        );
        for transport in [
            "crypto.randomUUID",
            "requestFor=",
            "function deliver(",
            "function decodeReply(",
        ] {
            assert!(
                !script.contains(transport),
                "{name}: local script includes {transport}"
            );
        }
    }
}

#[test]
fn shadow_refused_turn_keeps_the_accepted_style() {
    let source = format!(
        "component Shadow\n  state changed = false\n  state amount = 1\n  state zero = 0\n  action change\n    changed = true\n  action refuse\n    changed = true\n    amount = amount / zero\n  view\n    column\n      button box-shadow=(changed ? \"3px -1px 4px 2px light-dark(#224466, #aaccee)\" : \"{FIRST}\") press=change testId=\"shadow\"\n        text \"Change\"\n      button press=refuse testId=\"refuse\"\n        text \"Refuse\"\n      text `${{amount}}` testId=\"amount\"\n"
    );
    #[path = "support/core_engine.rs"]
    mod core_engine;
    let mut runner = core_engine::TestRunner::boot(
        contract::compile(&source).unwrap(),
        (),
        Default::default(),
        "/",
    )
    .unwrap();
    let id = |runner: &core_engine::TestRunner<()>, name| {
        let key = runner.kernel().find_first_by_test_id(name).unwrap();
        runner.kernel().node_by_key(key).unwrap().id
    };
    let shadow = id(&runner, "shadow");
    let before = runner.kernel().node(shadow).unwrap().style.clone();
    assert!(runner
        .dispatch(id(&runner, "refuse"), core_engine::TestEvent::Press)
        .is_err());
    assert_eq!(runner.kernel().node(shadow).unwrap().style, &before);
    for development in [false, true] {
        let (_, result) = publish("refused-turn", &source, development);
        assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    }
}

#[test]
fn shadow_free_static_route_keeps_its_bytes() {
    let source = shadow_routes();
    let baseline: serde_json::Value =
        serde_json::from_str(include_str!("shadow-before/routes-home.json")).unwrap();
    for (mode, development) in [("release", false), ("development", true)] {
        let (shadow, result) = publish("routes", &source, development);
        assert_eq!(result.exit_code, 0, "{:?}", result.findings);
        let html = fs::read_to_string(shadow.path().join("site/index.html")).unwrap();
        let expected = document_identity("routes-home", &baseline, mode, html.as_bytes());
        if !development {
            let plain = source.replace(&format!(" box-shadow=\"{FIRST}\""), "");
            let (control, result) = publish("routes-control", &plain, false);
            assert_eq!(result.exit_code, 0, "{:?}", result.findings);
            assert_eq!(
                html,
                fs::read_to_string(control.path().join("site/index.html")).unwrap()
            );
        }
        let anchor = "body{margin:0;font:1rem system-ui,sans-serif}";
        assert_eq!(html.matches(anchor).count(), 1);
        let seed = html.replacen(
            anchor,
            &format!("html{{color-scheme:light dark}}{anchor}"),
            1,
        );
        assert!(
            format!("{:x}", Sha256::digest(&seed)) != expected,
            "{mode} home identity refuses a leaked scheme"
        );
    }
}
