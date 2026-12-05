use exact_plan::{TypeKind, Value};
use exact_static_web::{build, Build};
use std::path::Path;

#[path = "../src/dataset-format.rs"]
mod data_format;

const ESCAPED: &str = "\"<&\n";
const MARKERS: &str = "Literal data- and hatch= stay text.";

fn scalars(kind: TypeKind) -> &'static [(&'static str, &'static str, &'static str)] {
    match kind {
        TypeKind::Number => &[("number", "1.25", "1.25")],
        TypeKind::Bool => &[("bool", "false", "false")],
        // A Contract enum carries the plan's String kind.
        TypeKind::String => &[
            ("raw", r#""\"<&\n""#, ESCAPED),
            ("empty-word", r#""""#, ""),
            ("tone-choice", "tone", "warm"),
        ],
        // Unit, list and record have no data value. Option lifts the scalar cases.
        TypeKind::Unit | TypeKind::List | TypeKind::Record | TypeKind::Option => &[],
    }
}

fn representative(kind: TypeKind) -> Value {
    match kind {
        TypeKind::Number => Value::Number(1.25),
        TypeKind::Bool => Value::Bool(false),
        TypeKind::String => Value::str(ESCAPED),
        TypeKind::Unit => Value::Unit,
        TypeKind::List => Value::list(vec![]),
        TypeKind::Record => Value::record(vec![Value::str("label")]),
        TypeKind::Option => Value::Option(None),
    }
}

type ScalarCase = (&'static str, &'static str, &'static str);

fn admitted_scalars(
    format: impl Fn(&Value) -> Option<Option<String>>,
) -> Result<Vec<ScalarCase>, TypeKind> {
    let mut admitted = Vec::new();
    for kind in TypeKind::ALL {
        let examples = scalars(kind);
        match format(&representative(kind)) {
            Some(Some(_)) if !examples.is_empty() => admitted.extend_from_slice(examples),
            Some(None) if kind == TypeKind::Option => (),
            None if examples.is_empty() && kind != TypeKind::Option => (),
            _ => return Err(kind),
        }
    }
    Ok(admitted)
}

#[test]
fn dataset_examples_follow_the_formatters_admission() {
    let published = admitted_scalars(data_format::text).unwrap();
    assert_eq!(published.len(), 5);
    let refused = TypeKind::ALL
        .into_iter()
        .map(representative)
        .filter(|value| data_format::text(value).is_none())
        .collect::<Vec<_>>();
    assert!(!refused.is_empty());
    for value in refused {
        assert_eq!(data_format::text(&Value::Option(Some(value.into()))), None);
    }
    let allow_unit = |value: &Value| match value {
        Value::Unit => Some(Some(String::new())),
        _ => data_format::text(value),
    };
    assert_eq!(admitted_scalars(allow_unit), Err(TypeKind::Unit));
}

fn cases(phase: usize) -> Vec<(String, String, Option<&'static str>)> {
    let mut cases = vec![("a9-z0".into(), r#""edge""#.into(), Some("edge"))];
    for (word, source, value) in admitted_scalars(data_format::text).unwrap() {
        cases.push((word.into(), source.into(), Some(value)));
        cases.push((
            format!("option-{word}"),
            format!("some({source})"),
            Some(value),
        ));
    }
    cases.push((
        "toggle".into(),
        r#"(phase == 0 ? some("on") : none)"#.into(),
        (phase == 0).then_some("on"),
    ));
    cases
}

fn source(size: usize, phase: usize, live: bool) -> (serde_json::Value, String) {
    fixture_source(size, phase, live, false)
}

fn fixture_source(
    size: usize,
    phase: usize,
    live: bool,
    routed: bool,
) -> (serde_json::Value, String) {
    let mut words = vec!["row-tone".to_string(), "row-stable".to_string()];
    let mut data = String::new();
    for (word, expression, _) in cases(phase) {
        data.push_str(&format!(" data-{word}={expression}"));
        words.push(word);
    }
    let rows = (0..size)
        .map(|n| n.to_string())
        .collect::<Vec<_>>()
        .join(",");
    let actions = if live {
        r#"  action change
    phase = 1
  action quiet
    quietValue = quietValue + 1
  action refuse
    phase = 1
    bad = true
"#
    } else {
        ""
    };
    let buttons = if live {
        r#"      button testId="change" press=change
        text "Change"
      button testId="quiet" press=quiet
        text "Quiet"
      button testId="refuse" press=refuse
        text "Refuse"
"#
    } else {
        ""
    };
    let visible = if live {
        r#"`${quietValue + guard}`"#
    } else {
        r#""1""#
    };
    let (routes, action, navigation, scroller, indent) = if routed {
        (
            "routes nav\n  tab home \"/\" render=build\n  tab away \"/away\" render=build\n\n",
            "  action follow(url: string)\n    nav = go(nav, url)\n",
            r#" navigationKey=`${top(nav).id}` navigate=follow"#,
            "      scroll height=200 overflow-y=\"auto\"\n",
            "  ",
        )
    } else {
        ("", "", "", "", "")
    };
    let width = if live {
        r#"(phase == 0 ? "80px" : "120px")"#
    } else if phase == 0 {
        r#""80px""#
    } else {
        r#""120px""#
    };
    let source = format!(
        r#"{routes}component App
  state phase = {phase}
  state quietValue = 0
  state bad = false
  state tone: enum<"warm", "cold"> = "warm"
  derive guard = range(bad ? -1 : 1).length
{actions}{action}  view
    main{navigation}
      section hatch="pane-adapter" {data} width={width} testId="pane" title="Authored title"
        text "{MARKERS}" testId="child"
{scroller}{indent}      for index in [{rows}] key=index
{indent}        text "row" testId=(index == 0 ? "first" : "row") data-row-tone=(index == 0 and phase == 1 ? "changed" : "same") data-row-stable="stable"
{buttons}      text {visible} testId="visible"
"#
    );
    let manifest = serde_json::json!({
        "name": "Authored data",
        "app": {"id": "dev.exact.fixture.authored-data", "name": "Authored data"},
        "data": words,
        "hatches": {"pane-adapter": ["ios"]},
    });
    (manifest, source)
}

fn prepare(dir: &Path, manifest: &serde_json::Value, source: &str, development: bool) -> Build {
    std::fs::create_dir_all(dir).unwrap();
    let app = dir.join("app");
    std::fs::create_dir_all(&app).unwrap();
    std::fs::write(app.join("app.json"), manifest.to_string()).unwrap();
    std::fs::write(app.join("app.contract"), source).unwrap();
    Build {
        app,
        out: dir.join("site"),
        development,
        fragment: None,
    }
}

fn cold_markup(html: &str, phase: usize) -> Result<(), &'static str> {
    let markup = html
        .rsplit_once("<script")
        .map_or(html.as_ref(), |(body, _)| body);
    if !markup.contains(" data-raw=\"&quot;&lt;&amp;\n\"") {
        return Err("cold data value must be escaped");
    }
    for (word, _, value) in cases(phase) {
        let name = format!("data-{word}=");
        let rendered = value.map(|v| {
            format!(
                "{name}\"{}\"",
                v.replace('&', "&amp;")
                    .replace('<', "&lt;")
                    .replace('"', "&quot;")
            )
        });
        if !rendered
            .as_ref()
            .map_or_else(|| !markup.contains(&name), |value| markup.contains(value))
        {
            return Err("cold data does not match its plan type");
        }
    }
    for attr in ["data-row-tone=\"same\"", "title=\"Authored title\""] {
        if !markup.contains(attr) {
            return Err("cold data or ordinary attribute missing");
        }
    }
    if !markup.contains(MARKERS) || !markup.contains("<section") {
        return Err("hatch keeps the authored element and children");
    }
    if html.contains("data-hatch=") || html.contains("pane-adapter") {
        return Err("native hatch word ships in the publication");
    }
    Ok(())
}

#[test]
fn cold_attributes_and_hatch_publish_in_both_modes() {
    let root = tempfile::tempdir().unwrap();
    for development in [false, true] {
        for phase in [0, 1] {
            let (manifest, source) = source(8, phase, false);
            let build = prepare(
                &root.path().join(format!("{development}-{phase}")),
                &manifest,
                &source,
                development,
            );
            let result = exact_static_web::build(&build);
            assert!(result.findings.is_empty(), "{:?}", result.findings);
            assert_eq!(result.exit_code, 0, "{result:?}");
            let html = std::fs::read_to_string(build.out.join("index.html")).unwrap();
            assert_eq!(cold_markup(&html, phase), Ok(()));
            let escaped = " data-raw=\"&quot;&lt;&amp;\n\"";
            assert_eq!(html.matches(escaped).count(), 1);
            let unescaped = html.replace(escaped, &format!(" data-raw=\"{ESCAPED}\""));
            assert_ne!(html, unescaped, "escaping seed must reach the attribute");
            assert_eq!(
                cold_markup(&unescaped, phase),
                Err("cold data value must be escaped")
            );
            let dropped = html.replacen(MARKERS, "", 1);
            assert_ne!(html, dropped, "child seed must reach the element");
            assert_eq!(
                cold_markup(&dropped, phase),
                Err("hatch keeps the authored element and children")
            );
        }
    }
}

#[test]
fn hatch_without_a_web_adapter_preserves_the_document_and_refuses_if_web_is_declared() {
    let root = tempfile::tempdir().unwrap();
    for development in [false, true] {
        let mut rendered = Vec::new();
        for hatched in [false, true] {
            let manifest = serde_json::json!({
                "name": "Hatch", "app": {"id": "dev.exact.fixture.hatch", "name": "Hatch"},
                "hatches": {"pane-adapter": ["ios"]}
            });
            let hatch = if hatched {
                r#" hatch="pane-adapter""#
            } else {
                ""
            };
            let request = prepare(
                &root.path().join(format!("{development}-{hatched}")),
                &manifest,
                &format!("component App\n  view\n    section{hatch}\n      text \"{MARKERS}\"\n"),
                development,
            );
            let result = build(&request);
            assert_eq!(result.exit_code, 0, "{result:?}");
            let html = std::fs::read_to_string(request.out.join("index.html")).unwrap();
            // Source ranges include the hatch's spelling in a development publication
            // (which also changes the development inline script's CSP digest).
            let comparable = if let Some((prefix, mapped)) = html.split_once("let hostSites=") {
                let (_, suffix) = mapped.split_once(";const hostStyles=").unwrap();
                let mut text = format!("{prefix};const hostStyles={suffix}");
                if let Some((before, rest)) =
                    text.split_once("<meta http-equiv=\"Content-Security-Policy\"")
                {
                    if let Some((_, after)) = rest.split_once('>') {
                        text = format!("{before}{after}");
                    }
                }
                text
            } else {
                html
            };
            rendered.push(comparable);
        }
        assert!(
            rendered[0] == rendered[1],
            "the hatch adds no script or markup (development={development})"
        );
        let request = prepare(
            &root.path().join(format!("{development}-web")),
            &serde_json::json!({
                "name": "Hatch", "app": {"id": "dev.exact.fixture.hatch", "name": "Hatch"},
                "hatches": {"pane-adapter": ["ios", "web"]}
            }),
            "component App\n  view\n    section hatch=\"pane-adapter\"\n",
            development,
        );
        let result = build(&request);
        assert_ne!(result.exit_code, 0);
        assert!(!request.out.exists());
        let finding = result
            .findings
            .iter()
            .find(|f| f.message.contains("pane-adapter"));
        let finding = finding.unwrap_or_else(|| panic!("{:?}", result.findings));
        assert!(finding.message.contains("ios, web"), "{finding:?}");
        assert!(
            finding
                .fixes
                .iter()
                .any(|fix| fix.title.contains("manifest")),
            "{finding:?}"
        );
    }
}

#[test]
fn an_inert_hatch_preserves_shared_column_script() {
    let root = tempfile::tempdir().unwrap();
    let source = include_str!("../../apps/web-fixture/turn-startup/slots/app.contract");
    let button = r#"button press=choose("North") testId="north""#;
    assert_eq!(source.matches(button).count(), 1);
    let hatched = source.replace(button, &format!(r#"{button} hatch="pane-adapter""#));
    let manifest = serde_json::json!({
        "name": "Shapes", "app": {"id": "dev.exact.fixture.hatch-shape", "name": "Shapes"},
        "hatches": {"pane-adapter": ["ios"]},
    });
    for development in [false, true] {
        let publish = |case, source| {
            let request = prepare(&root.path().join(case), &manifest, source, development);
            let result = build(&request);
            assert_eq!(result.exit_code, 0, "{:?}", result.findings);
            let html = std::fs::read_to_string(request.out.join("index.html")).unwrap();
            assert!(
                html.contains("<script type=\"application/json\">"),
                "fixture must share the columns"
            );
            let suffix = html.split_once("<script>").unwrap().1;
            if let Some((before, mapped)) = suffix.split_once("let hostSites=") {
                // Development source ranges move when the spelling changes.
                let (_, after) = mapped.split_once(";const hostStyles=").unwrap();
                format!("{before};const hostStyles={after}")
            } else {
                suffix.to_string()
            }
        };
        let plain = publish(format!("{development}-plain"), source);
        let hatched = publish(format!("{development}-hatched"), hatched.as_str());
        assert!(
            plain.contains("shapeSites"),
            "fixture must share the columns"
        );
        assert!(
            hatched.contains("shapeSites"),
            "inert hatch disabled shared column script"
        );
        if plain != hatched {
            let at = plain
                .bytes()
                .zip(hatched.bytes())
                .take_while(|(a, b)| a == b)
                .count();
            panic!(
                "inert hatch changed shared column script (development={development}) at byte {at}: {:?} / {:?}",
                plain.as_bytes().get(at..at + 60).map(String::from_utf8_lossy),
                hatched.as_bytes().get(at..at + 60).map(String::from_utf8_lossy),
            );
        }
    }
}

#[test]
fn literal_data_selects_no_live_writer() {
    let root = tempfile::tempdir().unwrap();
    let (mut manifest, _) = source(8, 0, false);
    manifest["data"]
        .as_array_mut()
        .unwrap()
        .extend(["total".into(), "label".into()]);
    for development in [false, true] {
        let request = prepare(
            &root.path().join(development.to_string()),
            &manifest,
            r#"component App
  state count = 1
  derive fixed = 3 + 4
  derive label = `${count}`
  action change
    count = 2
  view
    column data-a9-z0="edge" data-total=(1 + 2) data-label=fixed
      button press=change
        text label
"#,
            development,
        );
        let result = build(&request);
        assert_eq!(result.exit_code, 0, "{result:?}");
        let html = std::fs::read_to_string(request.out.join("index.html")).unwrap();
        assert!(html.contains("data-a9-z0=\"edge\""));
        assert!(html.contains("data-total=\"3\""));
        assert!(html.contains("data-label=\"7\""));
        assert!(html.contains("<script>"), "fixture must activate");
        assert!(
            !html.contains("$dataValue"),
            "constant data needs no writer"
        );
        assert_eq!(no_data_removal_hook(&html), Ok(()));
        let (script, end) = html.rsplit_once("</script>").expect("inline activation");
        let seeded = format!(
            "{script}function seeded(node,name,value){{while(true){{{REMOVAL_STEP}break;}}}}</script>{end}"
        );
        assert_eq!(
            no_data_removal_hook(&seeded),
            Err("constant data needs no removal hook")
        );
        assert!(
            !seeded.contains("value===null)node.removeAttribute(name)"),
            "the old assertion missed the emitted removal step"
        );
    }
}

#[test]
fn unused_head_and_route_words_are_available_to_authors() {
    let root = tempfile::tempdir().unwrap();
    for development in [false, true] {
        let request = prepare(
            &root.path().join(development.to_string()),
            &serde_json::json!({
                "name": "Words", "app": {"id": "dev.exact.fixture.data-words", "name": "Words"},
                "data": ["route-color", "head-count"],
            }),
            "component App\n  view\n    column data-route-color=\"green\" data-head-count=2\n",
            development,
        );
        let result = build(&request);
        assert_eq!(result.exit_code, 0, "{:?}", result.findings);
        let html = std::fs::read_to_string(request.out.join("index.html")).unwrap();
        assert!(
            html.contains("data-route-color=\"green\"") && html.contains("data-head-count=\"2\"")
        );
    }
}

#[test]
fn invalid_data_refuses_with_the_word_and_no_site() {
    let root = tempfile::tempdir().unwrap();
    for development in [false, true] {
        for (ix, (attr, words, message)) in [
            ("data-other=\"x\"", vec![], "other"),
            ("data-testid=\"x\"", vec![], "testid"),
            ("data-Title=\"x\"", vec![], "Title"),
            ("data-x=\"authored\"", vec!["x"], "data-x"),
            ("data-k=(false ? some(\"x\") : none)", vec!["k"], "data-k"),
            ("data-other=[]", vec!["other"], "data-other"),
        ]
        .into_iter()
        .enumerate()
        {
            let manifest = serde_json::json!({
                "name": "Invalid data",
                "app": {"id": "dev.exact.fixture.invalid-data", "name": "Invalid data"},
                "data": words,
            });
            let source = format!("component App\n  view\n    column {attr}\n");
            let request = prepare(
                &root.path().join(format!("{development}-{ix}")),
                &manifest,
                &source,
                development,
            );
            let result = build(&request);
            assert_ne!(result.exit_code, 0, "{attr}");
            assert!(!request.out.exists(), "{attr} created a site");
            assert!(
                result.findings.iter().any(|f| f.message.contains(message)),
                "{attr}: {:?}",
                result.findings
            );
        }
    }
}

#[test]
#[ignore = "publishes the fixtures used by Chromium"]
fn publish_browser_fixtures() {
    let root = std::env::var_os("EXACT_AUTHORED_DATA_OUT").unwrap();
    let origin = std::env::var("EXACT_AUTHORED_DATA_ORIGIN").unwrap();
    publish_fixtures(Path::new(&root), &origin);
}

fn publish_fixtures(root: &Path, origin: &str) {
    for development in [false, true] {
        for size in [8, 64] {
            for (phase, routed) in [(0, false), (1, false), (0, true), (1, true)] {
                let (manifest, source) = fixture_source(size, phase, true, routed);
                let request = prepare(
                    &root.join(format!("{development}-{size}-{phase}-{routed}")),
                    &manifest,
                    &source,
                    development,
                );
                let result = build(&request);
                assert_eq!(result.exit_code, 0, "{result:?}");
                let html = std::fs::read_to_string(request.out.join("index.html")).unwrap();
                assert_eq!(cold_markup(&html, phase), Ok(()));
                let expected = cases(phase)
                    .into_iter()
                    .map(|(word, _, value)| (word, value))
                    .collect::<std::collections::BTreeMap<_, _>>();
                assert!(
                    expected.len() >= 12,
                    "all scalar and present option cases publish"
                );
                std::fs::write(
                    request.app.join("expected-data.json"),
                    serde_json::to_vec(&expected).unwrap(),
                )
                .unwrap();
            }
        }
        for count in [1, 2] {
            let request = prepare(
                &root.join(format!("cache-{development}-{count}")),
                &data_manifest(&["tone"], false),
                &format!(
                    r#"component App
  state count = {count}
  derive label = `${{count}}`
  action change
    count = 2
  view
    main
      button press=change testId="change"
        text "Change"
      text label data-tone=label testId="pane"
"#
                ),
                development,
            );
            let result = build(&request);
            assert_eq!(result.exit_code, 0, "{:?}", result.findings);
        }
        publish_data_browser_fixtures(root, development);
        let source = format!(
            r#"source toneReply() as shape option<string>
  url "{origin}/answer/{development}"
source pauseReply() as shape option<bool>
  url "{origin}/pause/{development}"
source resumeReply() as shape option<bool>
  url "{origin}/resume/{development}"
component App
  resource pause = pauseReply() as shape option<bool> else empty()
  resource resume = resumeReply() as shape option<bool> else empty()
  resource tone = toneReply() when pause == none or resume != none as shape option<string> else empty()
  view
    main
      section data-tone=tone testId="pane"
        text "Resource"
      text (failed(tone) ? "refused" : "ready") testId="status"
      text (tone == none ? "empty" : "present") testId="state"
      text `${{pending(tone)}}` testId="pending"
      text (pause == none ? "running" : "paused") testId="pause"
"#
        );
        for (fixture, source) in [
            ("resource", source.clone()),
            (
                "refused-recovery",
                source.replace(
                    "data-tone=tone",
                    r#"data-tone=(failed(tone) ? some("failed\u{0}view") : tone)"#,
                ),
            ),
        ] {
            let request = prepare(
                &root.join(format!("{fixture}-{development}")),
                &data_manifest(&["tone"], false),
                &source,
                development,
            );
            let result = build(&request);
            assert_eq!(result.exit_code, 0, "{result:?}");
            let html = std::fs::read_to_string(request.out.join("index.html")).unwrap();
            assert!(!html
                .rsplit_once("<script")
                .map_or(html.as_ref(), |(body, _)| body)
                .contains("data-tone="));
        }
    }
}

#[test]
fn every_browser_fixture_script_parses_without_a_browser() {
    let root = tempfile::tempdir().unwrap();
    publish_fixtures(root.path(), "https://data.example");
    let parsed = std::process::Command::new("bun")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args([
            "-e",
            r#"
import { readFileSync, readdirSync } from 'node:fs';
import { join } from 'node:path';
import { parseAst } from 'rolldown/parseAst';
const root = process.argv.at(-1);
let count = 0;
const failures = [];
let cacheScript;
const syntaxError = script => {
  try { parseAst(script); }
  catch (error) { return error.message; }
};
for (const file of readdirSync(root, { recursive: true }).sort()) {
  if (!file.includes('/site/')) continue;
  const path = join(root, file);
  const scripts = /\.html$/.test(file)
    ? [...readFileSync(path, 'utf8').matchAll(/<script\b([^>]*)>([\s\S]*?)<\/script>/g)]
        .filter(([, attrs]) => !/\btype="application\/json"/.test(attrs))
        .map(([, , script]) => script)
    : /\.m?js$/.test(file) ? [readFileSync(path, 'utf8')] : [];
  for (const script of scripts) {
    count++;
    const error = syntaxError(script);
    if (error) failures.push(file + ': ' + error);
    if (file === 'cache-false-1/site/index.html') cacheScript = script;
  }
}
if (count < 26) throw Error('expected executable scripts from every fixture, parsed ' + count);
if (failures.length) throw Error(failures.join('\n'));
const objectBody = '()=>$dataObject({"data-tone":';
if (cacheScript?.split(objectBody).length !== 2) throw Error('seed must reach one cached data expression');
const seeded = cacheScript.replace(objectBody, '()=>{"data-tone":');
const error = syntaxError(seeded);
if (!error?.includes('Expected a semicolon')) throw Error('cached data syntax seed: ' + error);
console.log('Parsed ' + count + ' fixture scripts');
"#,
            "--",
        ])
        .arg(root.path())
        .output()
        .unwrap();
    assert!(
        parsed.status.success(),
        "{}",
        String::from_utf8_lossy(&parsed.stderr)
    );
    print!("{}", String::from_utf8_lossy(&parsed.stdout));
}

fn data_manifest(words: &[&str], snapshot: bool) -> serde_json::Value {
    let mut manifest = serde_json::json!({
        "name": "Data attributes", "app": {"id": "dev.exact.fixture.data-txn", "name": "Data attributes"},
        "data": words,
    });
    if snapshot {
        manifest["web"] = serde_json::json!({"url_states": ["/"], "snapshots": {}});
    }
    manifest
}

fn delivered_files(dir: &Path) -> Vec<std::path::PathBuf> {
    std::fs::read_dir(dir)
        .unwrap()
        .flat_map(|entry| {
            let path = entry.unwrap().path();
            if path.is_dir() {
                delivered_files(&path)
            } else {
                vec![path]
            }
        })
        .collect()
}

#[test]
fn inert_hatches_leave_routed_startup_selection_unchanged() {
    const STARTUP: &str = include_str!("../../apps/web-fixture/delivery-turn/startup/app.contract");
    let split = STARTUP
        .find("            if visit.name == \"other\" and marks != 0\n")
        .unwrap();
    let (shell, panels) = STARTUP.split_at(split);
    let sections: Vec<_> = panels.split_inclusive(" : `Marked ${marks}`)\n").collect();
    assert_eq!(sections.len(), 128);
    let source = format!("{shell}{}", sections[..62].concat());
    let hatch = "hatch=\"panel-adapter\" ";
    let with = |attribute: &str| {
        source.replacen(
            "column testId=\"panel-",
            &format!("column {attribute}testId=\"panel-"),
            7,
        )
    };
    // Keep development's source positions identical when comparing scripts.
    let plain = with(&" ".repeat(hatch.len()));
    let hatched = with(hatch);
    assert_eq!(hatched.matches("hatch=").count(), 7);
    let root = tempfile::tempdir().unwrap();
    let mut manifest = data_manifest(&[], false);
    manifest["hatches"] = serde_json::json!({"panel-adapter":["ios"]});
    let scripts = |source: &str, name: &str, development| {
        let request = prepare(
            &root.path().join(format!("{name}-{development}")),
            &manifest,
            source,
            development,
        );
        let result = build(&request);
        assert_eq!(result.exit_code, 0, "{:?}", result.findings);
        ["index.html", "routes/1.html", "other/index.html"].map(|file| {
            let html = std::fs::read_to_string(request.out.join(file)).unwrap();
            html.split("<script")
                .skip(1)
                .map(|part| part.split_once("</script>").unwrap().0)
                .collect::<Vec<_>>()
                .join("</script>")
        })
    };
    for development in [false, true] {
        let before = scripts(&plain, "plain", development);
        let after = scripts(&hatched, "hatched", development);
        assert!(before
            .iter()
            .all(|s| !s.contains("function startupBoundary(")));
        for (left, right) in before.iter().zip(&after) {
            let first = left
                .bytes()
                .zip(right.bytes())
                .take_while(|(a, b)| a == b)
                .count();
            assert!(left == right, "seven inert hatches changed the scripts (development={development}, startupBoundary={}): {:?} / {:?}",
                right.contains("function startupBoundary("),
                left.as_bytes().get(first..first+100).map(String::from_utf8_lossy),
                right.as_bytes().get(first..first+100).map(String::from_utf8_lossy));
        }
    }
}

#[test]
fn dependency_free_calls_do_not_select_the_dataset_writer() {
    let root = tempfile::tempdir().unwrap();
    let mut refusals = Vec::new();
    for development in [false, true] {
        let request = prepare(
            &root.path().join(development.to_string()),
            &data_manifest(&["total"], false),
            r#"component App
  state count = 0
  action change
    count = count + 1
  view
    column data-total=(1 + sin(0))
      button press=change
        text `${count}`
"#,
            development,
        );
        let result = build(&request);
        if result.exit_code == 0 {
            let html = std::fs::read_to_string(request.out.join("index.html")).unwrap();
            assert!(html.contains("data-total=\"1\""));
            assert!(
                !html.contains("$dataValue"),
                "constant data selected a live writer"
            );
        } else {
            refusals.push((
                development,
                result
                    .findings
                    .into_iter()
                    .map(|f| f.message)
                    .collect::<Vec<_>>(),
            ));
        }
    }
    assert!(
        refusals.is_empty(),
        "dependency-free dataset call was lowered for the browser: {refusals:?}"
    );
}

const REMOVAL_STEP: &str =
    "if(value===null){if(node.hasAttribute(name))node.removeAttribute(name);continue;}";

fn no_data_removal_hook(html: &str) -> Result<(), &'static str> {
    if html.contains(REMOVAL_STEP) {
        return Err("constant data needs no removal hook");
    }
    Ok(())
}

fn publish_data_browser_fixtures(root: &Path, development: bool) {
    let draft = r#"component Form
  state draft = "initial"
  state count = 0
  action edit(value: string)
    draft = value
    count = count + 1
  action submit
    count = count + 1
  view
    column DATA_ATTRIBUTE
      input value=draft input=edit submit=submit aria-label="Draft" testId="field"
      text `${count}` testId="visible"
"#;
    let fixtures = [
        (
            "aggregate",
            vec!["first", "second"],
            false,
            AGGREGATE.into(),
        ),
        (
            "snapshot-constant",
            vec!["fixed"],
            true,
            SNAPSHOT_CONSTANT.into(),
        ),
        (
            "snapshot-constant-seeded",
            vec!["fixed"],
            true,
            SNAPSHOT_CONSTANT
                .replace("name = name +", "name = copy +")
                .replace("    copy = name\n", ""),
        ),
        ("aggregate-single", vec!["value"], false, AGGREGATE_BOUNDARY.into()),
        (
            "aggregate-many",
            vec!["empty", "fixed", "mode", "value", "missing"],
            false,
            AGGREGATE_BOUNDARY.replace("data-value=draft", r#"data-empty="" data-fixed="quote \"\" slash \\ line\n" data-mode=false data-missing=none data-value=draft"#),
        ),
        ("projected-record", vec!["name"], false, CONSTRUCTED_RECORD.into()),
        ("projected-record-cold", vec!["name"], false, CONSTRUCTED_RECORD.replace(
            "state slug = \"displayed\"",
            "state slug = \"updated\"",
        )),
        ("window-input", vec!["count"], false, WINDOW_DRAFT.into()),
        (
            "plain-window-input",
            vec![],
            false,
            WINDOW_DRAFT.replace(" data-count=count", ""),
        ),
        (
            "input",
            vec!["count"],
            false,
            draft.replace(" DATA_ATTRIBUTE", " data-count=count"),
        ),
        (
            "plain-input",
            vec![],
            false,
            draft.replace(" DATA_ATTRIBUTE", ""),
        ),
    ];
    use exact_engine_api::host_seams::web_runtime::{WebEvent as Event, WebRunner as Runner};

    let plan = contract::compile(SNAPSHOT_CONSTANT).unwrap();
    let mut runner = Runner::boot(
        plan,
        (),
        exact_engine_api::host_seams::web_runtime::WebDom::with_monospace(),
        Default::default(),
        "/",
    )
    .unwrap();
    let button = runner
        .kernel()
        .node_by_key(runner.kernel().find_by_test_id("change")[0])
        .unwrap()
        .id;
    let reading = |runner: &Runner<()>| {
        let pane = runner.kernel().find_by_test_id("pane")[0];
        let node = runner.kernel().node_by_key(pane).unwrap();
        let attrs: serde_json::Value =
            serde_json::from_str(node.props.str(exact_scene_schema::PropId::Dataset).unwrap())
                .unwrap();
        (
            node.props
                .str(exact_scene_schema::PropId::Text)
                .unwrap()
                .to_owned(),
            attrs["fixed"].as_str().unwrap().to_owned(),
        )
    };
    let mut presses = vec![reading(&runner)];
    for _ in 0..2 {
        runner.dispatch(button, Event::Press).unwrap();
        presses.push(reading(&runner));
    }
    assert_eq!(presses[1], ("a!".into(), "baked".into()));
    std::fs::write(
        root.join("snapshot-presses.json"),
        serde_json::to_vec(&presses).unwrap(),
    )
    .unwrap();

    use exact_engine_api::host_seams::stdlib::native_props;
    use exact_plan::Value;

    let one = [Value::str("value"), Value::str("")];
    let many = [
        Value::str("empty"),
        Value::str(""),
        Value::str("fixed"),
        Value::str("quote \"\" slash \\ line\n"),
        Value::str("mode"),
        Value::Bool(false),
        Value::str("missing"),
        Value::Option(None),
        Value::str("value"),
        Value::str(""),
    ];
    let budgets = serde_json::json!({
        "limit": exact_engine_api::host_seams::vm::MAX_STRING,
        "aggregate-single": native_props(&one).unwrap().len(),
        "aggregate-many": native_props(&many).unwrap().len(),
    });
    std::fs::write(root.join("dataset-budgets.json"), budgets.to_string()).unwrap();

    for (name, words, snapshot, source) in fixtures {
        let request = prepare(
            &root.join(format!("{name}-{development}")),
            &data_manifest(&words, snapshot),
            &source,
            development,
        );
        let result = build(&request);
        assert_eq!(
            result.exit_code, 0,
            "{name}, development={development}: {:?}",
            result.findings
        );
        if name.ends_with("window-input") {
            let html = std::fs::read_to_string(request.out.join("index.html")).unwrap();
            // The control writer owns the windowed field, and no second writer is beside it.
            assert!(
                html.contains("function controlPublish(") && !html.contains("windowDraft"),
                "{name}: windowed input writer"
            );
        }
    }
}

const WINDOW_DRAFT: &str = r#"component App
  state draft = "initial"
  state count = 0
  action change
    draft = "after"
    count = 1
  view
    main data-count=count
      button press=change testId="change"
        text "Change"
      list virtualized=true estimated-item-height=40 appearance="none" display="block" height=120 overflow-y="auto"
        for item in [1] key=item
          row height=40
            input value=draft readonly=false aria-label="Draft" testId="field-1"
"#;

const AGGREGATE_BOUNDARY: &str = r#"component App
  state draft = "small"
  action edit(value: string)
    draft = value
  view
    main
      input value=draft input=edit aria-label="Draft" testId="field"
      text (draft == "small" ? "initial" : "edited") data-value=draft testId="pane"
"#;

const AGGREGATE: &str = r#"component App
  state draft = "small"
  action edit(value: string)
    draft = value
  view
    main
      input value=draft input=edit aria-label="Draft" testId="field"
      text draft data-first=draft data-second=draft testId="pane"
"#;

#[test]
fn runner_refuses_two_individually_valid_strings_in_one_dataset() {
    use exact_engine_api::host_seams::vm;
    let plan = contract::compile(AGGREGATE).unwrap();
    let code = plan
        .bindings
        .iter()
        .find(|b| {
            b.kind == exact_plan::BindingKind::Prop
                && b.id == exact_scene_schema::PropId::Dataset as u16
        })
        .unwrap()
        .expr;
    let size = 34 * 1024 * 1024;
    assert!(size < vm::MAX_STRING);
    let slots = [exact_plan::Value::str(&"x".repeat(size))];
    let env = vm::Env {
        plan: &plan,
        strings: &vm::intern(&plan),
        slots: &slots,
        router: None,
        lists: None,
        format: None,
        geometry: None,
        demand: None,
        derives: &[],
        resources: (&[][..]).into(),
        params: &[],
        frames: &[],
        now_ms: 0.,
        pending_resources: (&[][..]).into(),
        current_resources: (&[][..]).into(),
        failed_resources: (&[][..]).into(),
        failed_why: (&[][..]).into(),
        pending_mutations: &[],
        failed_mutations: &[],
        store_dependent_derives: &[],
        store_dependent_resources: (&[][..]).into(),
    };
    assert!(matches!(
        vm::eval(plan.code(code), &env, &[]),
        Err(vm::Trap::StringTooLong { .. })
    ));
}

const SNAPSHOT_CONSTANT: &str = r#"routes nav
  tab home "/" render=build

component App
  state name = "a"
  state copy = ""
  action change
    copy = name
    name = name + "!"
  view
    main
      button press=change testId="change"
        text "Change"
      text name data-fixed="baked" testId="pane"
"#;

#[test]
fn snapshot_data_requires_constant_words() {
    let root = tempfile::tempdir().unwrap();
    let cases = [
        (
            "state",
            SNAPSHOT_CONSTANT.replace(r#"data-fixed="baked""#, r#"data-fixed="baked" data-state=name"#),
        ),
        (
            "row",
            SNAPSHOT_CONSTANT.replace(
                "      text name",
                "      for row in [1] key=row\n        text \"item\" data-row=row",
            ),
        ),
        (
            "resource",
            SNAPSHOT_CONSTANT
                .replace("component App\n", "source reply() as shape option<string>\n  url \"https://example.com/reply\"\n\ncomponent App\n  resource answer = reply() as shape option<string> else empty()\n")
                .replace(r#"data-fixed="baked""#, r#"data-fixed="baked" data-resource=answer"#),
        ),
    ];
    let mut failures = Vec::new();
    for development in [false, true] {
        for (word, source) in &cases {
            let mut manifest = data_manifest(&["fixed", word], true);
            manifest["web"]["snapshots"] =
                serde_json::json!({"https://example.com/reply":"reply.json"});
            let request = prepare(
                &root.path().join(format!("{word}-{development}")),
                &manifest,
                source,
                development,
            );
            std::fs::write(request.app.join("reply.json"), r#""baked""#).unwrap();
            let result = build(&request);
            let expected = format!("\"data-{word}\" on snapshot route \"/\" must be constant");
            let fix = "Make the value constant here or remove \"/\" from web.url_states";
            let refused = result.findings.iter().any(|finding| {
                finding.message == expected
                    && finding.range.is_some()
                    && finding.fixes.iter().any(|item| item.title == fix)
            });
            if result.exit_code == 0 || request.out.exists() || !refused {
                failures.push((development, *word, result.findings));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn snapshot_constant_data_preserves_delivery() {
    use sha2::{Digest, Sha256};

    let root = tempfile::tempdir().unwrap();
    let mut observed = Vec::new();
    for development in [false, true] {
        let request = prepare(
            &root.path().join(development.to_string()),
            &data_manifest(&["fixed"], true),
            SNAPSHOT_CONSTANT,
            development,
        );
        let result = build(&request);
        assert_eq!(result.exit_code, 0, "{:?}", result.findings);
        let html = std::fs::read_to_string(request.out.join("index.html")).unwrap();
        assert!(html.contains("data-fixed=\"baked\""));
        let mut files = delivered_files(&request.out);
        files.sort();
        observed.push(
            files
                .into_iter()
                .map(|file| {
                    format!(
                        "{} {:x}",
                        file.strip_prefix(&request.out).unwrap().display(),
                        Sha256::digest(std::fs::read(&file).unwrap())
                    )
                })
                .collect::<Vec<_>>(),
        );
    }
    // Static builds include <meta http-equiv="Content-Security-Policy">, csp.json, and _headers (LLP 1210.004 D3).
    let markup = "404.html da11b7cfd2e8adbb43e21c6cfc3fed857995fcdb5695a8ac6f976d3c1fe470f3";
    let headers = "_headers aa30a73fd0dd1f9b63b4ee65aee7fc2307c0c6beb0b879c64d977ee9a11d1e72";
    let csp = "csp.json e8c1b4ca901aabbe8272bfcb290d2c571ed9b8ec46e668bf9215ad1bca1763af";
    let document = "index.html b14e4aa621351a7244049f79a0c98c6d41c71a045ec1543155b19b3cc1974729";
    let routes = "routes.json 1705165c75dd510aa390b77336353efa49e02e699055f4b4690d81c93a49af8a";
    let provenance =
        "provenance.json 532a48f7bd6b7a3aa3e87e0146ab7191cb16068d7c5f7581c97c33b1a6966327";
    assert_eq!(
        observed,
        [
            vec![markup, headers, csp, document, routes],
            vec![markup, headers, csp, document, provenance, routes]
        ],
    );
}

const RECORD_SENTINEL: &str = "unread-profile-field";
const CONSTRUCTED_RECORD: &str = r#"shape Profile
  name: string
  hidden: string

component App
  state slug = "displayed"
  action change
    slug = "updated"
  view
    main
      button press=change testId="change"
        text "Change"
      section data-name=Profile(name=slug, hidden="unread-profile-field").name testId="pane"
"#;

#[test]
fn constructed_data_records_deliver_only_the_selected_field() {
    let root = tempfile::tempdir().unwrap();
    let leaks = |dir: &Path| {
        let files = delivered_files(dir);
        assert!(!files.is_empty());
        files
            .into_iter()
            .filter(|file| {
                std::fs::read(file)
                    .unwrap()
                    .windows(RECORD_SENTINEL.len())
                    .any(|bytes| bytes == RECORD_SENTINEL.as_bytes())
            })
            .map(|file| file.strip_prefix(dir).unwrap().display().to_string())
            .collect::<Vec<_>>()
    };
    let mut delivered = Vec::new();
    for development in [false, true] {
        let request = prepare(
            &root.path().join(development.to_string()),
            &data_manifest(&["name"], false),
            CONSTRUCTED_RECORD,
            development,
        );
        let result = build(&request);
        assert_eq!(result.exit_code, 0, "{:?}", result.findings);
        let html = std::fs::read_to_string(request.out.join("index.html")).unwrap();
        assert!(html.contains("data-name=\"displayed\""), "{html}");
        delivered.extend(
            leaks(&request.out)
                .into_iter()
                .map(|file| (development, file)),
        );
        let seed = request.out.join("hidden.txt");
        std::fs::write(&seed, RECORD_SENTINEL).unwrap();
        assert!(leaks(&request.out).contains(&"hidden.txt".into()));
        std::fs::remove_file(seed).unwrap();
    }
    assert!(
        delivered.is_empty(),
        "unread field was delivered in {delivered:?}"
    );
}
