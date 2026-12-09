mod support;
use exact_core_engine::CoreEngine;
use exact_engine_api::Engine;
use exact_kernel::PropId;
use support::*;

fn navigate(e: &mut CoreEngine, url: &str) {
    e.open(url).unwrap();
    drain_calls(e);
    present(e);
}

#[test]
#[ignore = "requires Bun"]
fn web_bar_toml_agrees_with_bun() {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };

    for name in ["bar.toml", "bar-readings.toml"] {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../web-fixture")
            .join(name);
        let source = std::fs::read_to_string(&path).unwrap();
        let rust: toml::Value = toml::from_str(&source).unwrap();
        let mut bun = Command::new("bun")
            .args([
                "-e",
                "import { deepStrictEqual } from 'node:assert/strict';
                 deepStrictEqual(Bun.TOML.parse(await Bun.file(process.argv[1]).text()),
                                 JSON.parse(await Bun.stdin.text()));",
            ])
            .arg(&path)
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let written = bun
            .stdin
            .take()
            .unwrap()
            .write_all(&serde_json::to_vec(&rust).unwrap());
        let bun = bun.wait_with_output().unwrap();
        assert!(
            bun.status.success(),
            "{name}: {}",
            String::from_utf8_lossy(&bun.stderr)
        );
        written.unwrap();
    }
}

#[test]
fn every_bar_target_exists_on_the_route_open_at_that_step() {
    let bar = manifest("web-fixture", "bar.toml");
    let full = web_plan();
    for row in bar["route"].as_array().unwrap() {
        let entry = row.get("entry_source").and_then(toml::Value::as_str);
        let plan = entry.map_or_else(|| full.clone(), entry_plan);
        for leg in [
            row["interaction"].as_array().unwrap(),
            bar["measures"]["repeat"]["steps"].as_array().unwrap(),
        ] {
            let mut r = boot(plan.clone(), row["entry_url"].as_str().unwrap());
            let s = snap(&r);
            view(&s, row["ready"].as_str().unwrap());
            for target in row["stateful_regions"].as_array().unwrap() {
                view(&s, target.as_str().unwrap());
            }
            let mut history: Vec<(String, Option<CoreEngine>)> = Vec::new();
            let mut ahead: Vec<(String, Option<CoreEngine>)> = Vec::new();
            let mut url = row["entry_url"].as_str().unwrap().to_owned();
            for step in leg {
                let resolve = |s: &str| {
                    s.strip_prefix('$')
                        .map_or(s, |key| row[key].as_str().unwrap())
                        .to_owned()
                };
                if step.get("measure").and_then(toml::Value::as_str) == Some("inp") {
                    let pattern = row["pattern"].as_str().unwrap();
                    assert!(
                        if pattern.contains(":id") {
                            url.starts_with("/products/")
                        } else {
                            url.split(['?', '#']).next().unwrap() == pattern
                        },
                        "INP on wrong route: {url}"
                    );
                }
                match step["op"].as_str().unwrap() {
                    "navigate" => {
                        ahead.clear();
                        history.push((url.clone(), Some(r)));
                        url = resolve(step["url"].as_str().unwrap());
                        r = boot(plan.clone(), &url);
                    }
                    "back" => {
                        let (previous, document) = history
                            .pop()
                            .expect("Back needs a prior document or fragment");
                        let old_url = std::mem::replace(&mut url, previous);
                        if let Some(document) = document {
                            ahead.push((old_url, Some(std::mem::replace(&mut r, document))));
                        } else {
                            ahead.push((old_url, None));
                            navigate(&mut r, &url);
                        }
                    }
                    "forward" => {
                        let (next, document) =
                            ahead.pop().expect("Forward needs a traversed entry");
                        let old_url = std::mem::replace(&mut url, next);
                        if let Some(document) = document {
                            history.push((old_url, Some(std::mem::replace(&mut r, document))));
                        } else {
                            history.push((old_url, None));
                            navigate(&mut r, &url);
                        }
                    }
                    "reload" => {
                        r = boot(plan.clone(), &url);
                    }
                    "wait-for" => {
                        let target = resolve(step["target"].as_str().unwrap());
                        let predicate = step["predicate"].as_str().unwrap();
                        if target.starts_with("live-item-") {
                            let i: f64 = target.trim_start_matches("live-item-").parse().unwrap();
                            let need = (i + 1.0) as u64;
                            let current = r
                                .slot_by_name("tick")
                                .and_then(exact_plan::Value::as_number)
                                .unwrap_or(0.0) as u64;
                            if need > current {
                                advance(&mut r, (need - current) as f64 * 1000.0);
                            }
                        }
                        let s = snap(&r);
                        view(&s, &target);
                        if predicate.contains("before live-item-4 appears") {
                            assert!(s.kernel().find_by_test_id("live-item-4").is_empty());
                        }
                        if let Some(expected) = predicate
                            .strip_prefix("text=")
                            .map(|p| p.split(';').next().unwrap())
                        {
                            assert_eq!(text(&s, &target), expected, "{} at {url}", row["name"]);
                        }
                        if let Some(expected) = predicate.split("href=").nth(1) {
                            let id = view(&s, &target);
                            assert_eq!(
                                s.kernel().node(id).unwrap().props.str(PropId::Href),
                                Some(expected.split(';').next().unwrap())
                            );
                        }
                        if let Some(expected) = predicate.split("URL=").nth(1) {
                            assert_eq!(url, expected.split(';').next().unwrap());
                        }
                    }
                    "type" => {
                        let target = step["target"].as_str().unwrap();
                        let value = step["value"].as_str().unwrap();
                        type_text(&mut r, target, value);
                        let s = snap(&r);
                        let id = view(&s, target);
                        assert_eq!(
                            s.kernel().node(id).unwrap().props.str(PropId::Value),
                            Some(value)
                        );
                    }
                    "tap" => {
                        let target = step["target"].as_str().unwrap();
                        let s = snap(&r);
                        let id = view(&s, target);
                        if let Some(href) = s
                            .kernel()
                            .node(id)
                            .unwrap()
                            .props
                            .str(PropId::Href)
                            .map(str::to_owned)
                        {
                            ahead.clear();
                            history.push((url.clone(), None));
                            url = href;
                            navigate(&mut r, &url);
                        } else {
                            press(&mut r, target);
                        }
                    }
                    other => panic!("unsupported driver operation {other}"),
                }
            }
        }
    }
}

#[test]
fn fresh_navigation_resets_in_its_commit_and_timer_retirement_keeps_progress() {
    let mut r = boot(web_plan(), "/live");
    assert_eq!(text(&snap(&r), "live-count"), "0 updates");
    advance(&mut r, 1000.0);
    assert_eq!(text(&snap(&r), "live-count"), "1 update");
    press(&mut r, "live-mark");
    assert_eq!(text(&snap(&r), "live-mark-state"), "Marked");
    advance(&mut r, 4000.0);
    assert_eq!(text(&snap(&r), "live-count"), "5 updates");
    navigate(&mut r, "/counter");
    advance(&mut r, 5000.0);
    assert_eq!(
        r.slot_by_name("tick"),
        Some(&exact_plan::Value::Number(5.0))
    );
    navigate(&mut r, "/live");
    // Inspect before advancing or settling: no later reset may hide an old entry frame.
    assert_eq!(text(&snap(&r), "live-count"), "0 updates");
    assert_eq!(text(&snap(&r), "live-mark-state"), "Unmarked");
    advance(&mut r, 1000.0);
    assert_eq!(text(&snap(&r), "live-count"), "1 update");
}
