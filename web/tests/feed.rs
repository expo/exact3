#[allow(dead_code)]
#[path = "support/records.rs"]
mod recorded;
#[allow(dead_code)]
mod support;
#[test]
fn feed_builds_a_first_paint_before_its_reply() {
    let app = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/web-fixture/feed");
    let temp = tempfile::tempdir().unwrap();
    let options = support::options(&app, &temp.path().join("site"));
    let result = exact_static_web::build(&options);
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    let html = std::fs::read_to_string(options.out.join("index.html")).unwrap();
    assert!(html.contains("data-testid=\"count\">0</div>"));
    assert!(html.contains("function deliver("));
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
    let report = exact_engine_slice::run(&mut engine, &app).unwrap();
    assert!(report.failures().is_empty(), "{:?}", report.failures());
}
#[path = "support/feed.rs"]
mod feed;
#[test]
fn feed_bounded_engine_schedules() {
    let plan = contract::compile_path(&feed::app().join("app.contract"))
        .unwrap()
        .encode();
    let start = std::time::Instant::now();
    let schedules = feed::schedules(1);
    let mut steps = 0;
    for schedule in &schedules {
        let frames = feed::trace(&plan, schedule);
        assert_eq!(frames.len(), schedule.len() + 1);
        steps += schedule.len() + 1;
    }
    println!(
        "feed blocking: {} schedules, {steps} steps, {:?}",
        schedules.len(),
        start.elapsed()
    );
    assert!(start.elapsed().as_secs_f64() < 1.);
}

fn feed_bytes(html: &[u8], script: &[u8]) {
    use std::io::Write;
    let ratchets: toml::Value = recorded::ratchets();
    let mut failures = vec![];
    for (raw, compressed, bytes) in [("raw", "brotli", html), ("script", "script_brotli", script)] {
        // Match the emitted artifact's compressor; encoders may choose different streams.
        let mut child = std::process::Command::new("bun")
            .args(["-e", "const {brotliCompressSync,constants}=require('node:zlib');const bytes=Buffer.from(await Bun.stdin.arrayBuffer());console.log(brotliCompressSync(bytes,{params:{[constants.BROTLI_PARAM_QUALITY]:11,[constants.BROTLI_PARAM_LGWIN]:22}}).length)"])
            .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(bytes).unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        let brotli = std::str::from_utf8(&output.stdout)
            .unwrap()
            .trim()
            .parse::<usize>()
            .unwrap();
        for (key, count) in [(raw, bytes.len()), (compressed, brotli)] {
            println!("feed.{key} = {count}");
            if count > ratchets["feed"][key].as_integer().unwrap() as usize {
                failures.push(format!(
                    "feed.{key} = {count}: growth needs a recorded exception"
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
#[test]
fn feed_closure_and_handwritten_bytes() {
    let temp = tempfile::tempdir().unwrap();
    let options = support::options(&feed::app(), &temp.path().join("feed"));
    let result = exact_static_web::build(&options);
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    let html = std::fs::read_to_string(options.out.join("index.html")).unwrap();
    let script = recorded::inline_scripts(&html);
    feed_bytes(html.as_bytes(), script.as_bytes());
    let handwritten = include_str!("../src/resource.js");
    let (door, rest) = handwritten.split_once("function carry(").unwrap();
    let (carrier, rest) = rest.split_once("function cancel(").unwrap();
    let (lifecycle, _) = rest.split_once("function patch(").unwrap();
    println!("door including lifecycle: {} lines, {} bytes; carrier: {} lines, {} bytes; all handwritten runtime: {} lines, {} bytes; printed closure: {} bytes",
        door.lines().count()+lifecycle.lines().count(), door.len()+lifecycle.len()+"function cancel(".len(),
        carrier.lines().count(), carrier.len()+"function carry(".len(), handwritten.lines().count(),handwritten.len(),script.len()-handwritten.len());
}
#[test]
fn seeded_feed_byte_growth_is_refused() {
    let r: toml::Value = recorded::ratchets();
    feed_bytes(b"", b"");
    for key in ["raw", "script"] {
        let bytes = vec![b' '; r["feed"][key].as_integer().unwrap() as usize + 1];
        let failure = std::panic::catch_unwind(|| {
            if key == "raw" {
                feed_bytes(&bytes, b"")
            } else {
                feed_bytes(b"", &bytes)
            }
        });
        assert!(failure.is_err(), "{key}: byte growth passed");
    }
}

#[test]
fn feed_admits_a_press_inside_a_keyed_row() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    std::fs::create_dir(&app).unwrap();
    std::fs::copy(feed::app().join("app.json"), app.join("app.json")).unwrap();
    let source = std::fs::read_to_string(feed::app().join("app.contract"))
        .unwrap()
        .replace(
            "          text entry.title testId=`row-${entry.id}`",
            "          button press=toggle\n            text entry.title testId=`row-${entry.id}`",
        );
    std::fs::write(app.join("app.contract"), source).unwrap();
    let options = support::options(&app, &temp.path().join("site"));
    let result = exact_static_web::build(&options);
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    assert!(options.out.join("index.html").exists());
}

#[test]
fn feed_refuses_projections_beyond_its_compared_slice() {
    for (from, to) in [
        ("text f.code", "text f.message"),
        ("`${feed.length}`", "`${feed}`"),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let app = temp.path().join("app");
        std::fs::create_dir(&app).unwrap();
        std::fs::copy(feed::app().join("app.json"), app.join("app.json")).unwrap();
        let source = std::fs::read_to_string(feed::app().join("app.contract"))
            .unwrap()
            .replace(from, to);
        std::fs::write(app.join("app.contract"), source).unwrap();
        let options = support::options(&app, &temp.path().join("site"));
        let result = exact_static_web::build(&options);
        assert_eq!(result.exit_code, 1, "{from} -> {to}: {:?}", result.findings);
        assert!(
            matches!(
                result.findings[0].id.as_str(),
                "web.static-required" | "web.input-invalid"
            ),
            "{from} -> {to}: {:?}",
            result.findings
        );
        assert!(!options.out.exists());
    }
}

#[test]
fn feed_unreached_state_actions_and_sources_cost_no_bytes() {
    let temp = tempfile::tempdir().unwrap();
    let source = std::fs::read_to_string(feed::app().join("app.contract")).unwrap();
    let mut pages = vec![];
    for (name,text) in [("control",source.clone()),("unused",source.replace("component App", "source unused() as shape Entry[]\n  url \"https://unused.example/entries\"\n\ncomponent App").replace("  state enabled", "  state unreachable = \"unused\"\n  action unusedAction\n    unreachable = \"changed\"\n  state enabled"))] {
        let app=temp.path().join(name);
        std::fs::create_dir(&app).unwrap();
        std::fs::copy(feed::app().join("app.json"),app.join("app.json")).unwrap();
        std::fs::write(app.join("app.contract"),text).unwrap();
        let options=support::options(&app,&temp.path().join(format!("{name}-site")));
        let result=exact_static_web::build(&options);
        assert_eq!(result.exit_code,0,"{:?}",result.findings);
        pages.push(std::fs::read(options.out.join("index.html")).unwrap());
    }
    assert_eq!(pages[0], pages[1]);
}

#[test]
fn feed_two_press_handlers_are_refused_before_publication() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    std::fs::create_dir(&app).unwrap();
    std::fs::copy(feed::app().join("app.json"), app.join("app.json")).unwrap();
    let source = std::fs::read_to_string(feed::app().join("app.contract"))
        .unwrap()
        .replace(
            "press=refreshFeed testId",
            "press=refreshFeed press=toggle testId",
        );
    std::fs::write(app.join("app.contract"), source).unwrap();
    let options = support::options(&app, &temp.path().join("site"));
    let result = exact_static_web::build(&options);
    assert_eq!(result.exit_code, 1, "{:?}", result.findings);
    assert_eq!(result.findings[0].id, "web.input-invalid");
    println!("source refuses duplicate press: {:?}", result.findings);
    assert!(!options.out.exists());
}

#[test]
fn feed_product_generates_valid_plans_for_every_fixture_choice() {
    let product = feed::product();
    let names: std::collections::BTreeSet<_> = product.iter().map(|s| &s.name).collect();
    assert_eq!(names.len(), 3240);
    assert_eq!(
        product.iter().map(|s| s.steps.len() + 1).sum::<usize>(),
        11520
    );
    let sources: std::collections::BTreeSet<_> = product.iter().map(feed::source).collect();
    assert_eq!(sources.len(), 90);
    for source in sources {
        contract::compile(&source).unwrap();
    }
}

#[test]
fn feed_refuses_a_live_style_without_constant_typed_conversion() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    std::fs::create_dir(&app).unwrap();
    std::fs::copy(feed::app().join("app.json"), app.join("app.json")).unwrap();
    let source = std::fs::read_to_string(feed::app().join("app.contract"))
        .unwrap()
        .replace("  state enabled", "  state size = 100\n  state enabled")
        .replace(
            "    enabled = not enabled",
            "    enabled = not enabled\n    size = size + 1",
        )
        .replace(
            "text `${feed.length}` testId=\"count\"",
            "text `${feed.length}` testId=\"count\" width=size",
        );
    std::fs::write(app.join("app.contract"), source).unwrap();
    let options = support::options(&app, &temp.path().join("site"));
    let result = exact_static_web::build(&options);
    assert_eq!(result.exit_code, 1, "{:?}", result.findings);
    assert_eq!(result.findings[0].id, "web.static-required");
    assert!(
        result.findings[0]
            .message
            .contains("value needs finite constant alternatives"),
        "{:?}",
        result.findings
    );
    assert!(!options.out.exists());
}

fn hostless_rows(rows: Vec<feed::Scenario>, seed: bool) {
    use std::io::Write;
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    std::fs::create_dir(&app).unwrap();
    std::fs::copy(feed::app().join("app.json"), app.join("app.json")).unwrap();
    let mut programs = std::collections::BTreeMap::new();
    let mut payloads = vec![];
    let mut failures = vec![];
    let mut checked = 0;
    let wire = |reply: exact_engine_api::Reply| match reply {
        exact_engine_api::Reply::Response { status, body, .. } => {
            serde_json::json!({"status":status,"body":String::from_utf8(body).unwrap()})
        }
        exact_engine_api::Reply::Failed { kind, message } => {
            serde_json::json!({"kind":format!("{kind:?}"),"message":message})
        }
        _ => unreachable!("the feed issues only HTTP work"),
    };
    for s in rows {
        let source = feed::source(&s);
        if !programs.contains_key(&source) {
            std::fs::write(app.join("app.contract"), &source).unwrap();
            let plan = contract::compile_path(&app.join("app.contract"))
                .unwrap()
                .encode();
            let options =
                support::options(&app, &temp.path().join(format!("site-{}", programs.len())));
            let result = exact_static_web::build(&options);
            let html = std::fs::read_to_string(options.out.join("index.html"))
                .ok()
                .filter(|_| result.exit_code == 0);
            assert_eq!(result.exit_code, 0, "{:?}", result.findings);
            programs.insert(source.clone(), Some((html.unwrap(), plan)));
        }
        let Some((html, plan)) = &programs[&source] else {
            continue;
        };
        let expected = feed::trace_keys(plan, &s.steps, s.keys);
        let tickets = expected
            .iter()
            .flat_map(|f| f["released"].as_array().unwrap())
            .count();
        let replies: Vec<Vec<_>> = (0..tickets)
            .map(|ticket| {
                (0..9)
                    .map(|outcome| wire(feed::reply_keys(ticket, outcome, s.keys)))
                    .collect()
            })
            .collect();
        payloads.push(serde_json::json!({"html":html,"name":s.name,"steps":s.steps,"expected":expected,"ids":feed::TEXTS,"replies":replies,"outcomes":(0..9).map(|o|wire(feed::reply_keys(0,o,s.keys))).collect::<Vec<_>>(),"seed":seed}));
        checked += 1;
        if payloads.len() == 128 {
            if !hostless_batch(&payloads) {
                failures.push(checked);
            }
            payloads.clear();
        }
    }
    if !payloads.is_empty() && !hostless_batch(&payloads) {
        failures.push(checked);
    }
    assert!(failures.is_empty(), "feed hostless batches: {failures:?}");
    println!("feed hostless: {checked} accepted schedules");
    fn hostless_batch(payloads: &[serde_json::Value]) -> bool {
        let mut child = std::process::Command::new("bun")
            .arg("web/tests/feed-hostless.mjs")
            .current_dir(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .parent()
                    .unwrap(),
            )
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(&serde_json::to_vec(payloads).unwrap())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        println!("{}", String::from_utf8_lossy(&out.stdout));
        if !out.status.success() {
            println!("{}", String::from_utf8_lossy(&out.stderr));
        }
        out.status.success()
    }
}
#[test]
fn seeded_feed_hostless_forced_refresh() {
    let mut s = feed::product()
        .into_iter()
        .find(|s| s.keys == 0 && s.gate == 0 && s.nesting == 0 && s.style == 0 && s.gated == 1)
        .unwrap();
    s.steps = vec![feed::Step::Refresh];
    hostless_rows(vec![s], true);
}
#[test]
#[ignore = "Exhaustive emitted feed pages run hourly."]
fn feed_hourly_hostless_product() {
    let mut rows = feed::product();
    let base = rows
        .iter()
        .find(|s| s.keys == 0 && s.gate == 0 && s.nesting == 0 && s.style == 0 && s.gated == 1)
        .unwrap()
        .clone();
    rows.extend(
        feed::schedules(4)
            .into_iter()
            .enumerate()
            .map(|(i, steps)| feed::Scenario {
                name: format!("word-{i}"),
                steps,
                ..base.clone()
            }),
    );
    hostless_rows(rows, false);
}
