const _: &str = include_str!("../ratchets/words_beside_live.toml");
#[allow(dead_code)]
#[path = "support/records.rs"]
mod recorded;

use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn zero_script(html: &str) -> bool {
    !html.contains("<script")
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn check_document_sha256(name: &str, bytes: &[u8], expected: &str) -> Result<(), String> {
    let actual = sha256_hex(bytes);
    if actual != expected {
        return Err(format!(
            "{name}: expected sha256 {expected}, got {actual} ({} bytes)",
            bytes.len()
        ));
    }
    Ok(())
}

struct ExpectedReason {
    kind: &'static str,
    field: &'static str,
    name: &'static str,
    extra: Option<(&'static str, &'static str)>,
    line: Option<u64>,
    column: Option<u64>,
}

fn check_reason(
    shape: &str,
    actual: Option<&Value>,
    expected: &ExpectedReason,
) -> Result<(), String> {
    let reason = actual.ok_or_else(|| {
        format!(
            "{shape}: missing static_route_reasons entry (expected kind={} {}={})",
            expected.kind, expected.field, expected.name
        )
    })?;
    let kind = reason["kind"].as_str().unwrap_or("<missing>");
    if kind != expected.kind {
        return Err(format!(
            "{shape}: expected reason kind {:?} naming {}={:?}, got {reason}",
            expected.kind, expected.field, expected.name
        ));
    }
    let actual_name = reason[expected.field].as_str().unwrap_or("<missing>");
    if actual_name != expected.name {
        return Err(format!(
            "{shape}: expected {}={:?}, got {reason}",
            expected.field, expected.name
        ));
    }
    if let Some((key, value)) = expected.extra {
        let actual_extra = reason[key].as_str().unwrap_or("<missing>");
        if actual_extra != value {
            return Err(format!("{shape}: expected {key}={value:?}, got {reason}"));
        }
    }
    if let Some(line) = expected.line {
        if reason["node"].as_u64().is_none() {
            return Err(format!("{shape}: expected numeric node id, got {reason}"));
        }
        if reason["file"].as_str() != Some("app.contract") {
            return Err(format!(
                "{shape}: expected file=\"app.contract\", got {reason}"
            ));
        }
        if reason["line"].as_u64() != Some(line) {
            return Err(format!("{shape}: expected line {line}, got {reason}"));
        }
    }
    if let Some(column) = expected.column {
        if reason["column"].as_u64() != Some(column) {
            return Err(format!("{shape}: expected column {column}, got {reason}"));
        }
    }
    Ok(())
}

fn source_position(source: &str, needle: &str) -> (u64, u64) {
    let (index, line) = source
        .lines()
        .enumerate()
        .find(|(_, line)| line.contains(needle))
        .unwrap_or_else(|| panic!("missing needle {needle:?} in source"));
    let col = line.len() - line.trim_start().len();
    ((index + 1) as u64, (col + 1) as u64)
}

fn build_source(source: &str) -> (tempfile::TempDir, PathBuf, exact_op::Envelope) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::copy(
        root().join("apps/web-fixture/routes/app.json"),
        dir.path().join("app.json"),
    )
    .unwrap();
    std::fs::write(dir.path().join("app.contract"), source).unwrap();
    let out = dir.path().join("site");
    let built = exact_static_web::build(&exact_static_web::Build {
        app: dir.path().into(),
        out: out.clone(),
        development: false,
        fragment: None,
    });
    (dir, out, built)
}

fn template(
    preamble: &str,
    members: &str,
    effect: &str,
    task: &str,
    binding_a: &str,
    extra_b: &str,
    trailing: &str,
) -> String {
    format!(
        "{preamble}routes nav\n  a \"/\" render=build\n  b \"/b\" render=build\n  notfound render=build\ncomponent Routes\n  state value = 0\n{members}  action follow(url: string)\n{effect}    nav = go(nav, url)\n  action add\n    value = value + 1\n{task}  view\n    column navigationKey=`${{top(nav).id}}` navigate=follow\n      link href=path(\"a\")\n        text \"A\"\n      link href=path(\"b\") testId=\"b\"\n        text \"B\"\n      if top(nav).name == \"a\"\n        text \"Static\"\n{binding_a}      if top(nav).name == \"b\"\n        text `${{value}}` testId=\"value\"\n        button press=add\n          text \"Add\"\n{extra_b}{trailing}"
    )
}

#[test]
fn static_route_proof_preserves_navigation_effects_and_live_inputs() {
    let mut accepted = 0;
    for (name, effect, binding, task, expected) in [
        ("plain", "", "", "", true),
        ("effect", "    value = value + 1\n", "", "", false),
        ("reset", "    value = 0\n", "", "", true),
        (
            "query",
            "",
            "      text searchParam(top(nav), \"q\")\n",
            "",
            false,
        ),
        ("state", "", "      text `${value}`\n", "", false),
        (
            "timer",
            "",
            "",
            "  task pulse when top(nav).name == \"a\"\n    every(1000, add)\n",
            false,
        ),
    ] {
        let source = template("", "", effect, task, binding, "", "");
        let (_dir, out, built) = build_source(&source);
        assert_eq!(built.exit_code, 0, "{name}: {:?}", built.findings);
        accepted += 1;
        let html = std::fs::read_to_string(out.join("index.html")).unwrap();
        if include_str!("root-full-awaited.json").contains("static route") {
            assert!(!zero_script(&html));
            continue;
        }
        assert_eq!(
            zero_script(&html),
            expected,
            "{name}: baked document script"
        );
        if name == "query" {
            let rows: Vec<serde_json::Value> =
                serde_json::from_slice(&std::fs::read(out.join("routes.json")).unwrap()).unwrap();
            assert!(rows
                .iter()
                .any(|row| row["pattern"] == "/" && row["document"] == "index.html"));
            assert!(!out.join("routes/0.html").exists());
        }
        assert!(!zero_script(
            &std::fs::read_to_string(out.join("b/index.html")).unwrap()
        ));
        let seeded = if expected {
            html.replace("</body>", "<script>throw Error('seed')</script></body>")
        } else {
            html.replace("<script>", "<template>")
        };
        assert_ne!(
            zero_script(&seeded),
            expected,
            "the same route check refuses a wrong tier"
        );
    }
    assert_eq!(accepted, 6, "every generated shape must reach publication");
}

#[test]
fn words_beside_live_fixture_reports_resource_reason_and_keeps_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("site");
    let built = exact_static_web::build(&exact_static_web::Build {
        app: root().join("apps/web-fixture/words-beside-live"),
        out: out.clone(),
        development: false,
        fragment: None,
    });
    assert_eq!(built.exit_code, 0, "{:?}", built.findings);

    let limits = recorded::ratchets();
    let route_limits = limits["words_beside_live"].as_table().unwrap();
    let files = built.result["files"].as_array().unwrap();
    let documents: Vec<_> = files
        .iter()
        .filter(|row| row["file"].as_str().unwrap().ends_with(".html"))
        .collect();
    assert_eq!(
        documents.len(),
        4,
        "fixture publishes four routed documents"
    );
    assert_eq!(documents.len(), route_limits.len());
    let release_record: Value = serde_json::from_str(include_str!(
        "omitted-release/apps%2Fweb-fixture%2Fwords-beside-live.json"
    ))
    .unwrap();
    let recorded_files = release_record["apps/web-fixture/words-beside-live"]["files"]
        .as_object()
        .unwrap();
    for row in documents {
        let name = row["file"].as_str().unwrap();
        let bytes = std::fs::read(out.join(name)).unwrap();
        let html = std::str::from_utf8(&bytes).unwrap();
        assert!(!zero_script(html), "{name}: keeps main's scripted output");
        let expected_sha = recorded_files[name]["sha256"].as_str().unwrap();
        check_document_sha256(name, &bytes, expected_sha).unwrap();
        if name == "about/index.html" {
            let smaller = html.replace("Build-rendered ", "");
            assert!(smaller.len() < bytes.len() && !zero_script(&smaller));
            let err = check_document_sha256(name, smaller.as_bytes(), expected_sha)
                .expect_err("a smaller scripted document must fail the release SHA-256 check");
            assert!(err.contains(expected_sha), "{err}");
        }
        for key in ["raw", "brotli"] {
            let ceiling = route_limits[name][key].as_integer().unwrap() as u64;
            let actual = row[key].as_u64().unwrap();
            let accepts = |count| count <= ceiling;
            assert!(accepts(actual), "{name}.{key}={actual}/{ceiling}");
            assert!(!accepts(ceiling + 1), "{name}.{key}: growth must refuse");
            assert!(accepts(0), "{name}.{key}: shrinkage passes");
        }
    }

    let reasons = built.result["static_route_reasons"]
        .as_object()
        .expect("static_route_reasons reported for build-rendered routes");
    assert_eq!(
        reasons.len(),
        2,
        "only render=build literal routes get entries: {reasons:?}"
    );
    let expected = ExpectedReason {
        kind: "resource",
        field: "resource",
        name: "catalog",
        extra: None,
        line: None,
        column: None,
    };
    for doc in ["about/index.html", "404.html"] {
        check_reason(doc, reasons.get(doc), &expected).unwrap();
    }
    assert!(!reasons.contains_key("index.html"));
    assert!(!reasons.contains_key("routes/2.html"));
}

#[test]
fn static_route_reasons_cover_every_proof_stop() {
    let resource_src = template(
        "type Item = {\n  title: string,\n}\nsource readItem() -> Item:\n  url \"https://example.test/item\"\n",
        "  resource item = readItem() when top(nav).name == \"b\" as shape Item else empty()\n",
        "",
        "",
        "",
        "        text item.title\n",
        "",
    );
    let mutation_src = template(
        "type Item = {\n  title: string,\n}\nsource writeItem() -> Item:\n  url \"https://example.test/item\"\n  method \"POST\"\n",
        "  mutation saved as shape Item\n  action save\n    send saved = writeItem()\n",
        "",
        "",
        "",
        "        button press=save\n          text \"Save\"\n",
        "",
    );
    let owned_slot_src = "routes nav\n  tab a \"/\" render=build\n  tab b \"/b\" render=build\n  notfound render=build\ncomponent Routes\n  action pick(name: string)\n    nav = select(nav, name)\n  view\n    main navigationKey=`${top(nav).id}`\n      button appearance=\"none\" press=pick(\"a\")\n        text \"A\"\n      button appearance=\"none\" press=pick(\"b\")\n        text \"B\"\n      for t in nav.tabs key=t.name\n        for e in t.stack key=e.id\n          column navigationKey=`${e.id}`\n            if e.name == \"a\"\n              text \"Static\"\n            if e.name == \"b\"\n              Draft()\ncomponent Draft\n  state draft = \"\"\n  action edit(v: string)\n    draft = v\n  view\n    input aria-label=\"Draft\" value=draft input=edit\n".to_string();
    let timer_src = template(
        "",
        "",
        "",
        "  task pulse when top(nav).name == \"a\"\n    every(1000, add)\n",
        "",
        "",
        "",
    );
    let state_src = template("", "", "", "", "      text `${value}`\n", "", "");
    let (state_line, state_col) = source_position(&state_src, "text `${value}`");
    let query_src = template(
        "",
        "",
        "",
        "",
        "      text searchParam(top(nav), \"q\")\n",
        "",
        "",
    );
    let (query_line, query_col) = source_position(&query_src, "searchParam");
    let handler_src = template(
        "",
        "",
        "",
        "",
        "      button press=add\n        text \"Bump\"\n",
        "",
        "",
    );
    let (handler_line, handler_col) = source_position(&handler_src, "button press=add");
    let command_src = template("", "", "    setScheme(\"dark\")\n", "", "", "", "");
    let effect_src = template("", "", "    value = value + 1\n", "", "", "", "");

    let cases = [
        (
            "resource",
            resource_src,
            ExpectedReason {
                kind: "resource",
                field: "resource",
                name: "item",
                extra: None,
                line: None,
                column: None,
            },
        ),
        (
            "mutation",
            mutation_src,
            ExpectedReason {
                kind: "mutation",
                field: "mutation",
                name: "saved",
                extra: None,
                line: None,
                column: None,
            },
        ),
        (
            "owned_slot",
            owned_slot_src,
            ExpectedReason {
                kind: "slot",
                field: "slot",
                name: "draft",
                extra: Some(("why", "owner")),
                line: None,
                column: None,
            },
        ),
        (
            "timer",
            timer_src,
            ExpectedReason {
                kind: "timer",
                field: "task",
                name: "pulse",
                extra: None,
                line: None,
                column: None,
            },
        ),
        (
            "state",
            state_src,
            ExpectedReason {
                kind: "state_binding",
                field: "slot",
                name: "value",
                extra: None,
                line: Some(state_line),
                column: Some(state_col),
            },
        ),
        (
            "query",
            query_src,
            ExpectedReason {
                kind: "url_input_binding",
                field: "input",
                name: "query",
                extra: None,
                line: Some(query_line),
                column: Some(query_col),
            },
        ),
        (
            "handler",
            handler_src,
            ExpectedReason {
                kind: "handler",
                field: "action",
                name: "add",
                extra: None,
                line: Some(handler_line),
                column: Some(handler_col),
            },
        ),
        (
            "link_command",
            command_src,
            ExpectedReason {
                kind: "link_effect",
                field: "target",
                name: "/b",
                extra: Some(("effect", "command")),
                line: None,
                column: None,
            },
        ),
        (
            "effect",
            effect_src,
            ExpectedReason {
                kind: "link_slot_write",
                field: "slot",
                name: "value",
                extra: Some(("target", "/b")),
                line: None,
                column: None,
            },
        ),
    ];

    let mut accepted = 0;
    for (name, source, expected) in cases {
        let (_dir, out, built) = build_source(&source);
        assert_eq!(built.exit_code, 0, "{name}: {:?}", built.findings);
        accepted += 1;
        let html = std::fs::read_to_string(out.join("index.html")).unwrap();
        assert!(!zero_script(&html), "{name}: should keep script");
        let reason = built.result["static_route_reasons"].get("index.html");
        check_reason(name, reason, &expected).unwrap();
        println!("SHAPE_REASON {name}: {}", reason.unwrap());
    }
    assert_eq!(accepted, 9, "every table row shape must publish");
}

#[test]
fn accepted_and_non_candidate_routes_get_no_reason_entry() {
    let source = "routes nav\n  a \"/\" render=build\n  b \"/b\"\n  item \"/items/:id\"\n  notfound render=build\ncomponent Routes\n  state value = 0\n  action follow(url: string)\n    nav = go(nav, url)\n  action add\n    value = value + 1\n  view\n    column navigationKey=`${top(nav).id}` navigate=follow\n      link href=path(\"a\")\n        text \"A\"\n      link href=path(\"b\")\n        text \"B\"\n      if top(nav).name == \"a\"\n        text \"Static\"\n      if top(nav).name == \"b\"\n        text `${value}`\n        button press=add\n          text \"Add\"\n      if top(nav).name == \"item\"\n        text `${value}`\n";
    let (_dir, out, built) = build_source(source);
    assert_eq!(built.exit_code, 0, "{:?}", built.findings);
    assert!(zero_script(
        &std::fs::read_to_string(out.join("index.html")).unwrap()
    ));
    assert!(zero_script(
        &std::fs::read_to_string(out.join("404.html")).unwrap()
    ));
    assert!(
        built.result.get("static_route_reasons").is_none(),
        "accepted routes, non-build routes and parameterized routes get no entry: {}",
        built.result["static_route_reasons"]
    );
}

#[test]
fn seeded_swapped_mutation_reason_is_refused_by_name() {
    let mutation_src = template(
        "type Item = {\n  title: string,\n}\nsource writeItem() -> Item:\n  url \"https://example.test/item\"\n  method \"POST\"\n",
        "  mutation saved as shape Item\n  action save\n    send saved = writeItem()\n",
        "",
        "",
        "",
        "        button press=save\n          text \"Save\"\n",
        "",
    );
    let (_dir, _out, built) = build_source(&mutation_src);
    assert_eq!(built.exit_code, 0, "{:?}", built.findings);
    let expected = ExpectedReason {
        kind: "mutation",
        field: "mutation",
        name: "saved",
        extra: None,
        line: None,
        column: None,
    };
    let actual = built.result["static_route_reasons"].get("index.html");
    check_reason("mutation", actual, &expected).unwrap();
    let swapped = serde_json::json!({ "kind": "resource", "resource": "saved" });
    let err = check_reason("mutation", Some(&swapped), &expected)
        .expect_err("swapped resource reason must fail the mutation shape check");
    assert!(err.contains("mutation"), "{err}");
    assert!(err.contains("saved"), "{err}");

    let wrong_name = serde_json::json!({ "kind": "mutation", "mutation": "other" });
    let err = check_reason("mutation", Some(&wrong_name), &expected)
        .expect_err("right kind with wrong mutation name must fail the mutation shape check");
    assert!(err.contains("mutation"), "{err}");
    assert!(err.contains("saved"), "{err}");
    assert!(err.contains("other"), "{err}");
}

#[test]
fn stripped_cold_scalar_route_reports_no_reason() {
    let source = "routes nav\n  a \"/\" render=build\n  b \"/b\" render=request\n  notfound render=build\ncomponent Routes\n  state value = 0\n  action follow(url: string)\n    nav = go(nav, url)\n  action add\n    value = value + 1\n  view\n    column navigationKey=`${top(nav).id}` navigate=follow\n      link href=path(\"a\")\n        text \"A\"\n      link href=path(\"b\") testId=\"b\"\n        text \"B\"\n      if top(nav).name == \"a\"\n        text \"Static\"\n        text `${value}`\n      if top(nav).name == \"b\"\n        text `${value}` testId=\"value\"\n        button press=add\n          text \"Add\"\n";
    let (_dir, out, built) = build_source(source);
    assert_eq!(built.exit_code, 0, "{:?}", built.findings);
    let html = std::fs::read_to_string(out.join("index.html")).unwrap();
    let has_script = !zero_script(&html);
    let entry = built
        .result
        .get("static_route_reasons")
        .and_then(|reasons| reasons.get("index.html"));
    assert!(
        !has_script,
        "cold scalar publisher strips index.html's script"
    );
    assert_eq!(
        entry.is_some(),
        has_script,
        "index.html reason must appear iff final bytes hold a script; entry={entry:?}"
    );
    let notfound_html = std::fs::read_to_string(out.join("404.html")).unwrap();
    assert!(
        zero_script(&notfound_html),
        "cold scalar publisher strips 404.html's script"
    );
    assert!(
        built.result.get("static_route_reasons").is_none(),
        "no script-free document should leave a static_route_reasons entry: {}",
        built.result["static_route_reasons"]
    );
}

#[test]
fn region_split_moved_script_reports_reason_under_shell_file() {
    let source = "routes nav\n  a \"/\" render=build\n  b \"/b\" render=request\n  notfound render=build\ncomponent Routes\n  state value = 0\n  action follow(url: string)\n    nav = go(nav, url)\n  action add\n    value = value + 1\n  view\n    column navigationKey=`${top(nav).id}` navigate=follow\n      link href=path(\"a\")\n        text \"A\"\n      link href=path(\"b\") testId=\"b\"\n        text \"B\"\n      if top(nav).name == \"a\"\n        text searchParam(top(nav), \"q\")\n      if top(nav).name == \"b\"\n        text `${value}` testId=\"value\"\n        button press=add\n          text \"Add\"\n";
    let (query_line, query_col) = source_position(source, "searchParam");
    let (_dir, out, built) = build_source(source);
    assert_eq!(built.exit_code, 0, "{:?}", built.findings);
    let index_html = std::fs::read_to_string(out.join("index.html")).unwrap();
    let shell_html = std::fs::read_to_string(out.join("routes/0.html")).unwrap();
    assert!(zero_script(&index_html), "index.html ships no script");
    assert!(
        !zero_script(&shell_html),
        "routes/0.html ships the moved dynamic script"
    );
    let reasons = built.result["static_route_reasons"]
        .as_object()
        .expect("static_route_reasons reported for moved script shell");
    assert!(
        !reasons.contains_key("index.html"),
        "script-free index.html must not have an entry: {reasons:?}"
    );
    check_reason(
        "moved_query_shell",
        reasons.get("routes/0.html"),
        &ExpectedReason {
            kind: "url_input_binding",
            field: "input",
            name: "query",
            extra: None,
            line: Some(query_line),
            column: Some(query_col),
        },
    )
    .unwrap();
}

#[test]
fn counter_fixture_reports_reason_for_scalar_build_route() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("site");
    let built = exact_static_web::build(&exact_static_web::Build {
        app: root().join("apps/web-fixture/counter"),
        out: out.clone(),
        development: false,
        fragment: None,
    });
    assert_eq!(built.exit_code, 0, "{:?}", built.findings);
    let release_record: Value = serde_json::from_str(include_str!(
        "omitted-release/apps%2Fweb-fixture%2Fcounter.json"
    ))
    .unwrap();
    let recorded_files = release_record["apps/web-fixture/counter"]["files"]
        .as_object()
        .unwrap();
    for name in ["index.html", "counter/index.html", "404.html"] {
        let bytes = std::fs::read(out.join(name)).unwrap();
        check_document_sha256(
            name,
            &bytes,
            recorded_files[name]["sha256"].as_str().unwrap(),
        )
        .unwrap();
    }
    let index_html = std::fs::read_to_string(out.join("index.html")).unwrap();
    let counter_html = std::fs::read_to_string(out.join("counter/index.html")).unwrap();
    assert!(zero_script(&index_html), "index.html stays script-free");
    assert!(
        !zero_script(&counter_html),
        "counter/index.html keeps its scalar script"
    );
    let reasons = built.result["static_route_reasons"]
        .as_object()
        .expect("counter/index.html must report why it kept its script");
    assert!(!reasons.contains_key("index.html"), "{reasons:?}");
    let entry = reasons
        .get("counter/index.html")
        .expect("counter/index.html must have a reason entry");
    println!("COUNTER_REASON: {entry}");
    check_reason(
        "counter",
        Some(entry),
        &ExpectedReason {
            kind: "slot",
            field: "slot",
            name: "count",
            extra: Some(("why", "owner")),
            line: None,
            column: None,
        },
    )
    .unwrap();
}

#[test]
fn url_input_reasons_name_known_fields_and_preserve_merged_fallback() {
    let query_src = template(
        "",
        "",
        "",
        "",
        "      text searchParam(top(nav), \"q\")\n",
        "",
        "",
    );
    let fragment_src = template("", "", "", "", "      text top(nav).fragment\n", "", "");
    let url_src = template("", "", "", "", "      text top(nav).url\n", "", "");
    let derive_fragment_src = template(
        "",
        "  derive entry = top(nav)\n",
        "",
        "",
        "      text entry.fragment\n",
        "",
        "",
    );
    let derive_url_src = template(
        "",
        "  derive entry = top(nav)\n",
        "",
        "",
        "      text entry.url\n",
        "",
        "",
    );
    let unknown_src = template(
        "",
        "",
        "",
        "",
        "      for e in stack(nav) key=e.id\n        text e.url\n",
        "",
        "",
    );
    let cases = [
        ("query", query_src, "searchParam", "query"),
        ("fragment", fragment_src, "top(nav).fragment", "fragment"),
        ("url", url_src, "top(nav).url", "url"),
        (
            "derive_fragment",
            derive_fragment_src,
            "entry.fragment",
            "fragment",
        ),
        ("derive_url", derive_url_src, "entry.url", "url"),
        ("unknown", unknown_src, "text e.url", "query or fragment"),
    ];
    let mut accepted = 0;
    for (name, source, needle, expected_input) in cases {
        let (line, col) = source_position(&source, needle);
        let (_dir, out, built) = build_source(&source);
        assert_eq!(built.exit_code, 0, "{name}: {:?}", built.findings);
        accepted += 1;
        let html = std::fs::read_to_string(out.join("index.html")).unwrap();
        assert!(!zero_script(&html), "{name}: should keep script");
        let reason = built.result["static_route_reasons"].get("index.html");
        check_reason(
            name,
            reason,
            &ExpectedReason {
                kind: "url_input_binding",
                field: "input",
                name: expected_input,
                extra: None,
                line: Some(line),
                column: Some(col),
            },
        )
        .unwrap();
    }
    assert_eq!(accepted, 6);
}
