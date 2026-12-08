//! Acceptance checks for authored `content-visibility` and
//! `contain-intrinsic-height` emission and release `long_list_hints`.
use exact_static_web::{build, Build};
use std::{fs, path::Path};

fn fixture_dir() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/web-fixture/long-list")
}

fn build_app(app: &Path, development: bool) -> (serde_json::Value, String, String) {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    let env = build(&Build {
        app: app.to_path_buf(),
        out: out.clone(),
        development,
        fragment: None,
    });
    assert_eq!(env.exit_code, 0, "dev={development}: {:?}", env.findings);
    let html = fs::read_to_string(out.join("index.html")).unwrap();
    (env.result, env.text, html)
}

fn build_source(source: &str, development: bool) -> (serde_json::Value, String, String) {
    let dir = tempfile::tempdir().unwrap();
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(fixture_dir().join("app.json")).unwrap()).unwrap();
    if source
        .lines()
        .any(|l| l.starts_with("component ") && !l.trim_end().ends_with(':'))
    {
        manifest.as_object_mut().unwrap().remove("contractEdition");
    }
    fs::write(
        dir.path().join("app.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    fs::write(dir.path().join("app.contract"), source).unwrap();
    build_app(dir.path(), development)
}

fn extract_script(html: &str) -> &str {
    let start = html.find("<script>").expect("document has <script>");
    let end = html.rfind("</script>").expect("document closes </script>");
    &html[start..end + "</script>".len()]
}

fn brotli_size(bytes: &[u8]) -> usize {
    use std::io::Write;
    let mut out = Vec::new();
    {
        let mut writer = brotli::CompressorWriter::new(&mut out, 4096, 11, 22);
        writer.write_all(bytes).unwrap();
    }
    out.len()
}

fn check_row_declarations(html: &str) -> Result<(), String> {
    if !html.contains("content-visibility:auto;") {
        return Err("missing content-visibility:auto;".into());
    }
    if !html.contains("contain-intrinsic-height:auto 36px;") {
        return Err("missing contain-intrinsic-height:auto 36px;".into());
    }
    Ok(())
}

fn check_one_hint(result: &serde_json::Value, expected_len: &str) -> Result<(), String> {
    let hints = result
        .get("long_list_hints")
        .and_then(|v| v.as_object())
        .ok_or("missing long_list_hints object")?;
    if hints.len() != 1 {
        return Err(format!("expected 1 hint, got {}", hints.len()));
    }
    let (key, entry) = hints.iter().next().unwrap();
    if !key.starts_with("index.html#app.contract:") {
        return Err(format!("unexpected hint key: {key}"));
    }
    let expected_hint = format!(
        "rows declare {expected_len}; content-visibility=\"auto\" with contain-intrinsic-height=\"auto {expected_len}\" lets a browser skip rows off screen (web only; a skipped row is clipped to its box)"
    );
    if entry["rows"] != expected_len || entry["hint"] != expected_hint {
        return Err(format!("unexpected hint entry: {entry}"));
    }
    Ok(())
}

const ADDED_STYLE_BYTES: &str =
    "+\"content-visibility:auto;\"+\"contain-intrinsic-height:auto 36px;\"";

fn expected_declared_script(control_script: &str) -> Result<String, String> {
    let anchor = "style:\"color:unset;\"+\"height:36px;\"";
    let count = control_script.matches(anchor).count();
    if count != 1 {
        return Err(format!("expected 1 occurrence of {anchor}, got {count}"));
    }
    Ok(control_script.replacen(anchor, &format!("{anchor}{ADDED_STYLE_BYTES}"), 1))
}

#[test]
fn long_list_fixture_writes_both_declarations_and_zero_extra_script_logic() {
    let with_src = fs::read_to_string(fixture_dir().join("app.contract")).unwrap();
    let control_src = with_src.replace(
        ", content-visibility=\"auto\", contain-intrinsic-height=\"auto 36px\"",
        "",
    );
    assert_ne!(with_src, control_src);

    let (res_with, text_with, html_with) = build_app(&fixture_dir(), false);
    let (res_ctrl, text_ctrl, html_ctrl) = build_source(&control_src, false);

    check_row_declarations(&html_with).unwrap();
    assert!(!html_ctrl.contains("content-visibility"));
    assert!(!html_ctrl.contains("contain-intrinsic-height"));

    // Script equals control's with the two authored CSS declaration literals added
    // to the row's style text and nothing else (zero renumbered binding ids).
    let expected = expected_declared_script(extract_script(&html_ctrl)).unwrap();
    assert_eq!(extract_script(&html_with), expected);

    // Release build hints: absent when declared, one exact entry when omitted.
    assert!(res_with.get("long_list_hints").is_none(), "{res_with}");
    check_one_hint(&res_ctrl, "36px").unwrap();

    // Terminal output does not mention long_list_hints or content-visibility.
    assert_eq!(text_with, text_ctrl);
    assert!(!text_ctrl.contains("content-visibility"));
    assert!(!text_ctrl.contains("long_list_hints"));

    // W1 seeds: mutating either declaration or dropping the hint is refused.
    assert!(
        check_row_declarations(&html_with.replacen("content-visibility:auto;", "", 1)).is_err()
    );
    assert!(check_row_declarations(&html_with.replacen(
        "contain-intrinsic-height:auto 36px;",
        "",
        1
    ))
    .is_err());
    assert!(check_one_hint(&res_with, "36px").is_err());
    assert!(check_one_hint(&res_ctrl, "48px").is_err());

    // Development build emits no long_list_hints.
    let (dev_ctrl, _, _) = build_source(&control_src, true);
    assert!(dev_ctrl.get("long_list_hints").is_none());
}

#[test]
fn static_long_list_emits_declarations_and_zero_script() {
    let with_decl = r#"component App
  view
    column
      for i in range(250) key=i
        view height=36 content-visibility="auto" contain-intrinsic-height="auto 36px"
          text `Row ${i}`
"#;
    let without_decl = with_decl.replace(
        " content-visibility=\"auto\" contain-intrinsic-height=\"auto 36px\"",
        "",
    );
    let (res_with, _, html_with) = build_source(with_decl, false);
    let (res_without, _, html_without) = build_source(&without_decl, false);
    assert!(!html_with.contains("<script"));
    assert!(!html_without.contains("<script"));
    assert_eq!(html_with.matches("content-visibility:auto;").count(), 250);
    assert_eq!(
        html_with
            .matches("contain-intrinsic-height:auto 36px;")
            .count(),
        250
    );
    assert!(res_with.get("long_list_hints").is_none());
    check_one_hint(&res_without, "36px").unwrap();
}

#[test]
fn defaults_write_nothing_and_bound_choices_emit_only_non_defaults() {
    let defaults = r#"component App
  view
    column
      view testId="def" height=36 content-visibility="visible" contain-intrinsic-height="none"
        text "Default"
"#;
    let plain = r#"component App
  view
    column
      view testId="def" height=36
        text "Default"
"#;
    let (_, _, html_def) = build_source(defaults, false);
    let (_, _, html_plain) = build_source(plain, false);
    assert_eq!(html_def, html_plain);
    assert!(!html_def.contains("content-visibility"));
    assert!(!html_def.contains("contain-intrinsic-height"));

    let bound = r#"component App
  state skip = false
  action toggle
    skip = not skip
  view
    column
      button press=toggle
        text "Toggle"
      view testId="row" height=36 content-visibility=(skip ? "auto" : "visible") contain-intrinsic-height=(skip ? "auto 36px" : "none")
        text "Item"
"#;
    let (_, _, html_bound) = build_source(bound, false);
    assert!(html_bound.contains("content-visibility:auto;"));
    assert!(html_bound.contains("contain-intrinsic-height:auto 36px;"));
    assert!(!html_bound.contains("content-visibility:visible;"));
    assert!(!html_bound.contains("contain-intrinsic-height:none;"));
}

#[test]
fn long_list_hints_respect_all_four_conditions() {
    let header = "shape Row\n  id: string\n  title: string\n\nsource loadRows() as shape Row[]\n  url \"https://example.test/rows\"\n";

    // Threshold: range(199) -> no hint; range(200) -> 1 hint.
    let r199 = "component App\n  view\n    column\n      for i in range(199) key=i\n        view height=36\n          text `${i}`\n";
    let (e199, _, _) = build_source(r199, false);
    assert!(e199.get("long_list_hints").is_none());

    let r200 = r199.replace("range(199)", "range(200)");
    let (e200, _, _) = build_source(&r200, false);
    check_one_hint(&e200, "36px").unwrap();

    // Small list literal -> no hint.
    let small = "component App\n  view\n    column\n      for i in [1, 2, 3] key=i\n        view height=36\n          text `${i}`\n";
    let (e_small, _, _) = build_source(small, false);
    assert!(e_small.get("long_list_hints").is_none());

    // Scroll container ancestors -> no hint.
    for wrapper in [
        "scroll height=400",
        "list virtualized=true estimated-item-height=36 height=400",
        "column height=400 overflow-y=\"auto\"",
        "column height=400 overflow=\"scroll\"",
    ] {
        let src = format!(
            "{header}component App\n  resource rows = loadRows() as shape Row[] else empty()\n  view\n    {wrapper}\n      for r in rows key=r.id\n        view height=36\n          text r.title\n"
        );
        let (res, _, _) = build_source(&src, false);
        assert!(res.get("long_list_hints").is_none(), "{wrapper}: {res}");
    }

    // min-height fallback & fractional px length -> hinted with that pixel length.
    let min_h = format!(
        "{header}component App\n  resource rows = loadRows() as shape Row[] else empty()\n  view\n    column\n      for r in rows key=r.id\n        view min-height=44\n          text r.title\n"
    );
    let (e_min, _, _) = build_source(&min_h, false);
    check_one_hint(&e_min, "44px").unwrap();

    let frac_h = min_h.replace("min-height=44", "height=\"36.5px\"");
    let (e_frac, _, _) = build_source(&frac_h, false);
    check_one_hint(&e_frac, "36.5px").unwrap();

    // Non-pixel row height (2.5rem) -> no hint because contain-intrinsic-height takes pixels only.
    let rem_h = min_h.replace("min-height=44", "height=\"2.5rem\"");
    let (e_rem, _, _) = build_source(&rem_h, false);
    assert!(
        e_rem.get("long_list_hints").is_none(),
        "non-pixel height must not suggest invalid contain-intrinsic-height: {e_rem}"
    );

    // No height, height="auto", height="50%", or explicit content-visibility="visible" -> no hint.
    for row_attr in [
        "",
        " height=\"auto\"",
        " height=\"50%\"",
        " height=36 content-visibility=\"visible\"",
    ] {
        let src = format!(
            "{header}component App\n  resource rows = loadRows() as shape Row[] else empty()\n  view\n    column\n      for r in rows key=r.id\n        view{row_attr}\n          text r.title\n"
        );
        let (res, _, _) = build_source(&src, false);
        assert!(res.get("long_list_hints").is_none(), "{row_attr:?}: {res}");
    }

    // Multi-route app keys the hint under only the route whose output file reaches the repeat.
    let multi = r#"routes nav
  home "/" render=build
  items "/items" render=build

component App
  view
    column
      if top(nav).name == "items"
        for i in range(220) key=i
          view height=36
            text `${i}`
      else
        text "Home"
"#;
    let dir = tempfile::tempdir().unwrap();
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(fixture_dir().join("app.json")).unwrap()).unwrap();
    manifest.as_object_mut().unwrap().remove("contractEdition");
    fs::write(
        dir.path().join("app.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    fs::write(dir.path().join("app.contract"), multi).unwrap();
    let out = dir.path().join("out");
    let env = build(&Build {
        app: dir.path().to_path_buf(),
        out,
        development: false,
        fragment: None,
    });
    assert_eq!(env.exit_code, 0, "{:?}", env.findings);
    let hints = env.result["long_list_hints"].as_object().unwrap();
    assert_eq!(hints.len(), 1, "{hints:?}");
    let key = hints.keys().next().unwrap();
    assert!(key.starts_with("items/index.html#app.contract:"), "{key}");
}

#[test]
fn a_reply_field_is_judged_by_its_own_maximum() {
    // A `Field` instruction names its field by position: the second field here is the long one.
    let reply = |field: &str| {
        format!(
            r#"shape Row
  id: number
shape Reply
  few: Row[2]
  many: Row[]
source load() as shape Reply
  url "https://bounds.example/reply"
component App
  resource reply = load() as shape Reply else empty()
  view
    column
      for r in reply.{field} key=r.id
        view height=36
          text r.id.toString()
"#
        )
    };
    let (many, _, _) = build_source(&reply("many"), false);
    check_one_hint(&many, "36px").unwrap();
    let (few, _, _) = build_source(&reply("few"), false);
    assert!(
        few.get("long_list_hints").is_none(),
        "Row[2] in a reply must not get a hint: {few}"
    );
}

#[test]
fn bounded_collection_gets_no_hint() {
    // Existing list-maximum-reply.contract declares `Row[2]` (under 200 -> no hint).
    let bounded_fixture = include_str!("fixtures/list-maximum-reply.contract");
    let bounded_list = format!(
        "{bounded_fixture}\n      for r in rows key=r.id\n        view height=36\n          text r.id.toString()\n"
    );
    let (e_bounded, _, _) = build_source(&bounded_list, false);
    assert!(
        e_bounded.get("long_list_hints").is_none(),
        "Row[2] must not get hint: {e_bounded}"
    );
    let bounded_199 = bounded_list.replace("Row[2]", "Row[199]");
    let (e_b199, _, _) = build_source(&bounded_199, false);
    assert!(
        e_b199.get("long_list_hints").is_none(),
        "Row[199] must not get hint: {e_b199}"
    );
    let bounded_200 = bounded_list.replace("Row[2]", "Row[200]");
    let (e_b200, _, _) = build_source(&bounded_200, false);
    check_one_hint(&e_b200, "36px").unwrap();

    // A derive over a bounded resource also keeps its maximum (< 200 -> no hint).
    let bounded_derive = r#"shape Row
  id: number
source load() as shape Row[2]
  url "https://bounds.example/rows"
component App
  resource rows = load() as shape Row[2] else empty()
  derive shown = rows.filter(r => r.id > 0)
  view
    column
      for r in shown key=r.id
        view height=36
          text r.id.toString()
"#;
    let (e_derived, _, _) = build_source(bounded_derive, false);
    assert!(
        e_derived.get("long_list_hints").is_none(),
        "derived Row[2] must not get hint: {e_derived}"
    );
}

#[test]
fn overflow_hidden_suppresses_hint_and_clip_does_not() {
    let header = "shape Row\n  id: string\n  title: string\n\nsource loadRows() as shape Row[]\n  url \"https://example.test/rows\"\n";
    for wrapper in [
        "column height=400 overflow=\"hidden\"",
        "column height=400 overflow-y=\"hidden\"",
    ] {
        let src = format!(
            "{header}component App\n  resource rows = loadRows() as shape Row[] else empty()\n  view\n    {wrapper}\n      for r in rows key=r.id\n        view height=36\n          text r.title\n"
        );
        let (res, _, _) = build_source(&src, false);
        assert!(res.get("long_list_hints").is_none(), "{wrapper}: {res}");
    }
    let clip_src = format!(
        "{header}component App\n  resource rows = loadRows() as shape Row[] else empty()\n  view\n    column height=400 overflow=\"clip\"\n      for r in rows key=r.id\n        view height=36\n          text r.title\n"
    );
    let (e_clip, _, _) = build_source(&clip_src, false);
    check_one_hint(&e_clip, "36px").unwrap();
}

#[test]
fn state_list_of_unknown_length_gets_no_hint() {
    // A 5-row list held in state (no resource/collection) with a literal row height
    // builds cleanly and must not be hinted.
    let state_list = r#"component App
  state rows = ["A", "B", "C", "D", "E"]
  state query = ""
  derive shown = query == "" ? rows : rows.filter(r => r == query)
  action edit(value: string)
    query = value
  view
    column
      input value=query input=edit aria-label="Filter"
      for r in rows key=r
        view height=36
          text r
      for r in shown key=r
        view height=36
          text r
"#;
    let (e_state, _, _) = build_source(state_list, false);
    assert!(
        e_state.get("long_list_hints").is_none(),
        "state list (direct or derived) must not get hint: {e_state}"
    );
}

#[test]
fn contain_intrinsic_height_emits_integer_and_fractional_px() {
    let src = r#"component App
  view
    column
      view testId="int" contain-intrinsic-height="auto 36px"
        text "Int"
      view testId="frac" contain-intrinsic-height="auto 36.5px"
        text "Frac"
"#;
    let (_, _, html) = build_source(src, false);
    assert!(
        html.contains("contain-intrinsic-height:auto 36px;"),
        "{html}"
    );
    assert!(
        html.contains("contain-intrinsic-height:auto 36.5px;"),
        "{html}"
    );
}

#[test]
fn control_publication_matches_main_bytes() {
    use sha2::{Digest, Sha256};
    use std::collections::BTreeMap;

    fn collect_hashes(root: &Path, dir: &Path, out: &mut BTreeMap<String, (usize, String)>) {
        let mut entries: Vec<_> = fs::read_dir(dir).unwrap().map(|e| e.unwrap()).collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let path = entry.path();
            if path.is_dir() {
                collect_hashes(root, &path, out);
            } else {
                let rel = path
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                let bytes = fs::read(&path).unwrap();
                let mut h = Sha256::new();
                h.update(&bytes);
                let hex = h
                    .finalize()
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>();
                out.insert(rel, (bytes.len(), hex));
            }
        }
    }

    let with_src = fs::read_to_string(fixture_dir().join("app.contract")).unwrap();
    let control_src = with_src.replace(
        ", content-visibility=\"auto\", contain-intrinsic-height=\"auto 36px\"",
        "",
    );
    let dir = tempfile::tempdir().unwrap();
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(fixture_dir().join("app.json")).unwrap()).unwrap();
    manifest.as_object_mut().unwrap().remove("contractEdition");
    fs::write(
        dir.path().join("app.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    fs::write(dir.path().join("app.contract"), control_src).unwrap();
    let out = dir.path().join("out");
    let env = build(&Build {
        app: dir.path().to_path_buf(),
        out: out.clone(),
        development: false,
        fragment: None,
    });
    assert_eq!(env.exit_code, 0, "{:?}", env.findings);

    let mut files = BTreeMap::new();
    collect_hashes(&out, &out, &mut files);
    assert!(!files.is_empty());
    let actual: String = files
        .iter()
        .map(|(rel, (len, sha))| format!("{sha}  {len}  {rel}\n"))
        .collect();

    let record_path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/list-decl-control-main.sha256");
    if std::env::var_os("EXACT_LIST_DECL_RECORD_CONTROL").is_some() {
        fs::write(&record_path, &actual).unwrap();
        return;
    }
    let recorded = fs::read_to_string(&record_path).unwrap_or_else(|e| {
        panic!(
            "missing main control record {}: {e}; record with EXACT_LIST_DECL_RECORD_CONTROL=1 on main's sources",
            record_path.display()
        )
    });
    assert_eq!(
        actual, recorded,
        "control variant release publication differs from main's recorded SHA-256 digests"
    );

    // W1 seed: mutating 1 byte of a published output changes its digest and fails comparison.
    let seeded = recorded.replacen("index.html", "index.htm", 1);
    assert_ne!(actual, seeded);
}

#[test]
#[ignore = "run by web/tests/list-decl-browser.test.mjs"]
fn export_publications_for_browser_suite() {
    let dest = std::env::var("EXACT_LIST_DECL_OUT").expect("EXACT_LIST_DECL_OUT");
    let dest = Path::new(&dest);
    fs::create_dir_all(dest).unwrap();

    let with_src = fs::read_to_string(fixture_dir().join("app.contract")).unwrap();
    let control_src = with_src.replace(
        ", content-visibility=\"auto\", contain-intrinsic-height=\"auto 36px\"",
        "",
    );

    let (_, _, with_rel) = build_app(&fixture_dir(), false);
    let (_, _, with_dev) = build_app(&fixture_dir(), true);
    let (_, _, ctrl_rel) = build_source(&control_src, false);
    let (_, _, ctrl_dev) = build_source(&control_src, true);

    // Wrong declaration fixture: 36px declared, every 4th row actually 72px tall
    // via its content (no fixed height on the row itself, so contain-intrinsic-height
    // governs skipped rows until measured).
    let wrong_src = r##"shape Row
  id: string
  order: number
  title: string
  tall: bool

source loadRows() as shape Row[]
  url "https://wrong-decl.example/rows"

component App
  resource rows = loadRows() as shape Row[] else empty()
  view
    column testId="page"
      column testId="list"
        for item in rows key=item.id
          link href=`/detail/${item.id}` id=`row-${item.id}` testId=`row-${item.id}` content-visibility="auto" contain-intrinsic-height="auto 36px" box-sizing="border-box" display="flex" align-items="center" padding="0 12px" color="inherit" text-decoration="none" border-bottom-width=1 border-bottom-style="solid" border-bottom-color="#e2e8f0"
            view height=(item.tall ? 72 : 36) display="flex" align-items="center"
              text item.title
"##;
    let (_, _, wrong_rel) = build_source(wrong_src, false);

    fs::write(dest.join("long-list-release.html"), &with_rel).unwrap();
    fs::write(dest.join("long-list-dev.html"), &with_dev).unwrap();
    fs::write(dest.join("control-release.html"), &ctrl_rel).unwrap();
    fs::write(dest.join("control-dev.html"), &ctrl_dev).unwrap();
    fs::write(dest.join("wrong-decl-release.html"), &wrong_rel).unwrap();

    let with_br = brotli_size(with_rel.as_bytes());
    let ctrl_br = brotli_size(ctrl_rel.as_bytes());
    eprintln!(
        "LIST_DECL_BYTES={}",
        serde_json::json!({
            "with_raw": with_rel.len(),
            "with_brotli": with_br,
            "control_raw": ctrl_rel.len(),
            "control_brotli": ctrl_br,
            "delta_raw": with_rel.len() as isize - ctrl_rel.len() as isize,
            "delta_brotli": with_br as isize - ctrl_br as isize,
        })
    );
}
