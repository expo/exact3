const _: &str = include_str!("../../ratchets/routed_state.toml");
const _: &str = include_str!("../../ratchets/routed_input_pages.toml");
use super::{generate, recorded};
use serde_json::{json, Value};
use std::path::Path;

#[test]
fn links_publish_canonical_anchors() {
    let dir = tempfile::tempdir().unwrap();
    super::publish(
        "apps/web-fixture/routes/links",
        dir.path().join("site"),
        false,
    );
    let html = std::fs::read_to_string(dir.path().join("site/index.html")).unwrap();
    assert!(html.contains("href=\"/items/a\""), "{html}");
}
#[test]
fn routed_input_publications_hold_their_byte_ceiling() {
    let limits: toml::Value = recorded::ratchets();
    let mut failures = vec![];
    for name in ["links", "navigate"] {
        let temp = tempfile::tempdir().unwrap();
        let out = temp.path().join("site");
        let built = super::publish(format!("apps/web-fixture/routes/{name}"), &out, false);
        let files = built.result["files"].as_array().unwrap();
        assert!(files.len() >= 5);
        for file in files {
            assert_eq!(
                std::fs::metadata(out.join(file["file"].as_str().unwrap()))
                    .unwrap()
                    .len(),
                file["raw"].as_u64().unwrap()
            );
            for key in ["raw", "brotli"] {
                let limit = limits["routed_input_pages"][key].as_integer().unwrap() as u64;
                let accepts = |size| size <= limit;
                if !accepts(file[key].as_u64().unwrap()) {
                    failures.push(format!(
                        "{name}/{} {key}: {}/{limit}",
                        file["file"], file[key]
                    ));
                }
                assert!(!accepts(limit + 1));
                assert!(accepts(0));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn link_trace(case: &generate::Case) -> serde_json::Value {
    use exact_engine_api::{Answered, Engine, Event, Question, Verdict};
    use exact_kernel_style::PropId;

    let plan =
        contract::compile_path(&generate::root().join(&case.subject).join("app.contract")).unwrap();
    let routes = exact_core_route::Routes::new(&plan).unwrap();
    let mut engine = super::routes::open_engine(&plan, &case.entry).unwrap();
    let mut frames = vec![];
    for step in std::iter::once(None).chain(case.steps.iter().map(Some)) {
        let mut verdict = "Accepted";
        if let Some(step) = step {
            let test_id = step["id"].as_str().unwrap();
            let snap = engine.style_snapshot().unwrap();
            let key = snap.tree().find_first_by_test_id(test_id).unwrap();
            let node = snap.tree().node_by_key(key).unwrap();
            if step["op"] == "link" {
                let href =
                    exact_core_route::canonical_url(&plan, node.props.str(PropId::Href)).unwrap();
                engine.open(&href).unwrap();
            } else if step["op"] == "navigate" {
                let target = step["url"].as_str().unwrap();
                if engine.open(target).is_err() {
                    verdict = "CommitRefused";
                }
            } else {
                let Answered::Node(Some(id)) = engine
                    .sync(Question::Find {
                        test_id: test_id.into(),
                    })
                    .unwrap()
                else {
                    panic!("missing control {test_id}");
                };
                assert_eq!(engine.post(Event::Press { node: id }), Verdict::Queued);
                assert_eq!(engine.run(), Verdict::Accepted);
            }
        }
        let snap = engine.style_snapshot().unwrap();
        let router_slot = plan.router.unwrap();
        let router = routes
            .router(snap.slot(plan.str(plan.slot(router_slot).name)).unwrap())
            .unwrap();
        let url = exact_route::top(&router).unwrap().location();
        let visits: Vec<(u64, String)> = router
            .tabs
            .iter()
            .flat_map(|t| &t.stack)
            .map(|e| (e.id, e.url.clone()))
            .collect();
        fn read(
            node: exact_core_engine::SsrNode<'_>,
            plan: &exact_plan::Plan,
            texts: &mut std::collections::BTreeSet<String>,
            links: &mut std::collections::BTreeMap<String, String>,
        ) {
            if let Some(text) = node.props.str(PropId::Text).filter(|s| !s.is_empty()) {
                texts.insert(text.into());
            }
            if let (Some(id), Some(href)) =
                (node.props.str(PropId::TestId), node.props.str(PropId::Href))
            {
                links.insert(
                    id.into(),
                    exact_core_route::canonical_url(plan, Some(href)).unwrap(),
                );
            }
            for child in node.child_nodes() {
                read(child, plan, texts, links);
            }
        }
        let mut texts = Default::default();
        let mut links = Default::default();
        for root in snap.roots() {
            read(snap.view_node(root).unwrap(), &plan, &mut texts, &mut links);
        }
        frames.push(
            json!({"url":url,"visits":visits,"painted":texts,"links":links,"verdict":verdict}),
        );
    }
    json!({"steps":case.steps,"expected":frames})
}

#[test]
fn visit_state_publishes() {
    let dir = tempfile::tempdir().unwrap();
    super::publish(generate::GATES, dir.path().join("site"), false);
}

#[test]
#[ignore = "Chrome links and browser history state run hourly"]
fn links_browser_acceptance() {
    browser(&[
        ("links", "apps/web-fixture/routes/links"),
        ("navigate", "apps/web-fixture/routes/navigate"),
    ]);
}

#[test]
#[ignore = "Chrome visit entry state runs hourly"]
fn routes_emitted_comparison_awaits_url_lowering_visit_state() {
    browser(&[
        ("state", generate::GATES),
        ("stateDevelopment", generate::GATES),
        ("visit", "apps/web-fixture/tabs"),
        ("visitDevelopment", "apps/web-fixture/tabs"),
    ]);
}

fn seed_pages(site: &Path, mutant: &Path, files: &Value, mutation: (&str, &str, &str)) {
    let (seed, from, to) = mutation;
    let mut applied = 0;
    let names = files
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["file"].as_str().unwrap());
    super::seed_site(site, mutant, names, |file, original| {
        let count = original.matches(from).count();
        assert!(count <= 1, "{seed} repeats {from:?} in {file}");
        applied += count;
        original.replacen(from, to, 1)
    });
    assert!(applied > 0, "{seed} needs {from:?} in {site:?}");
}

fn browser(apps: &[(&str, &str)]) {
    let dir = tempfile::tempdir().unwrap();
    let mut sites = json!({});
    for &(name, app) in apps {
        let site = dir.path().join(name);
        let result = super::publish(
            app,
            &site,
            matches!(
                name,
                "links" | "navigate" | "stateDevelopment" | "visitDevelopment"
            ),
        );
        let mutations: &[(&str, &str, &str)] = match name {
            "state" | "stateDevelopment" => &[(
                "unreachable-entry-kept",
                "history[push?'pushState':'replaceState']",
                "history[push&&!navigation.entries()[navigation.currentEntry.index+1]?'pushState':'replaceState']",
            )],
            "visit" | "visitDevelopment" => &[
                (
                    "visit-shown-on-another",
                    "keptLoad(visit[0],saved[0]);",
                    "keptLoad(visit[0],saved[0]);else if(!arrival){const other=stack.findLast(e=>e[2]===d.url);if(other)keptLoad(visit[0],other[0]);}",
                ),
                (
                    "visit-not-restored",
                    "out.next=Math.max(out.next,id+1);keptLoad(id);",
                    "out.next=Math.max(out.next,id+1);",
                ),
            ],
            _ => &[],
        };
        if !mutations.is_empty() {
            let mut seeds = json!({});
            for &(seed, from, to) in mutations {
                let mutant = dir.path().join(format!("{name}-{seed}"));
                seed_pages(&site, &mutant, &result.result["files"], (seed, from, to));
                seeds[seed] = json!(mutant);
            }
            sites["stateSeeds"][name] = seeds;
        }
        if name == "navigate" {
            let case = generate::case(
                "navigate",
                app,
                "/",
                json!([
                    {"op":"navigate","id":"navigator","url":"/about"},
                    {"op":"navigate","id":"navigator","url":"/items/a"},
                    {"op":"navigate","id":"navigator","url":"/items/%2F"}
                ]),
                &[],
            );
            let trace = link_trace(&case);
            assert_eq!(trace["expected"][3]["verdict"], "CommitRefused", "{trace}");
            std::fs::write(
                site.join("navigate-trace.json"),
                serde_json::to_vec(&trace).unwrap(),
            )
            .unwrap();
            let mut seeds = json!({});
            for (seed, from, to) in [
                (
                    "wrong-location",
                    "const p0=e.location;",
                    "const p0='/about';",
                ),
                (
                    "ignored-action",
                    "n._navigateRun=row.press;",
                    "n._navigateRun=()=>{};",
                ),
            ] {
                let mutant = dir.path().join(seed);
                seed_pages(&site, &mutant, &result.result["files"], (seed, from, to));
                std::fs::write(
                    mutant.join("navigate-trace.json"),
                    serde_json::to_vec(&trace).unwrap(),
                )
                .unwrap();
                seeds[seed] = json!(mutant);
            }
            sites["navigateSeeds"] = seeds;
        }
        if name == "links" {
            let release = dir.path().join("links-release");
            super::publish(app, &release, false);
            sites["linkRelease"] = json!(release);
            let case = generate::case(
                "links",
                app,
                "/",
                json!([
                    {"op":"link","id":"item-link"},
                    {"op":"press","id":"change"},
                    {"op":"link","id":"state-link"},
                    {"op":"press","id":"change"},
                    {"op":"link","id":"row-c"}
                ]),
                &[],
            );
            let trace = link_trace(&case);
            std::fs::write(
                site.join("links-trace.json"),
                serde_json::to_vec(&trace).unwrap(),
            )
            .unwrap();
            let mut seeds = json!({});
            for (seed,from,to) in [
                // Anchored on the name callers use; the original runs renamed, whatever its
                // parameters. The map hangs off the hoisted wrapper: the first view runs before
                // the declaration's line, where a `const` would still be uninitialised.
                ("stale-href", "function routeHref(", "function routeHref(raw){const seen=routeHref.seen??=new Map(),key=raw.slice(0,-1);raw=seen.get(key)||raw;seen.set(key,raw);return seedRouteHref(raw);}function seedRouteHref("),
                ("document-reload", "event.intercept({focusReset:'manual',handler()", "return;event.intercept({focusReset:'manual',handler()"),
                ("modified-intercepted", "navigation.addEventListener('navigate',event=>{\n  if(publishing", "r.addEventListener('click',e=>{if(e.ctrlKey||e.metaKey){e.preventDefault();navigation.navigate(e.target.closest('a').href);}});navigation.addEventListener('navigate',event=>{\n  if(publishing"),
                ("noncanonical-href", "href:\"/items/a\"", "href:\"/items/%61\"")
            ] {
                let mutant = dir.path().join(seed);
                seed_pages(&site, &mutant, &result.result["files"], (seed, from, to));
                std::fs::write(mutant.join("links-trace.json"), serde_json::to_vec(&trace).unwrap())
                    .unwrap();
                seeds[seed] = json!(mutant);
            }
            sites["linkSeeds"] = seeds;
        }
        sites[name] = json!(site);
    }
    if let Some(output) = std::env::var_os("EXACT_LINKS_CASES") {
        sites["temporary"] = json!(dir.keep());
        std::fs::write(output, serde_json::to_vec(&sites).unwrap()).unwrap();
        return;
    }
    assert!(std::process::Command::new("bun")
        .args([
            "test",
            "web/tests/routes/browser.test.mjs",
            "--test-name-pattern",
            "routed links and visit state"
        ])
        .env("EXACT_LINKS", sites.to_string())
        .current_dir(generate::root())
        .status()
        .unwrap()
        .success());
}

#[test]
fn routed_state_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let result = super::publish(generate::GATES, dir.path().join("site"), false);
    let html = std::fs::read_to_string(dir.path().join("site/index.html")).unwrap();
    let script = recorded::inline_scripts(&html);
    let script_brotli = super::script_brotli(&script);
    let file = result.result["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["file"] == "index.html")
        .unwrap();
    let measured = json!({"raw":file["raw"], "brotli":file["brotli"], "script":script.len(), "script_brotli":script_brotli});
    println!("ROUTED_STATE_BYTES={measured}");
    let limits: toml::Value = recorded::ratchets();
    let check = |bytes: &serde_json::Value| {
        bytes
            .as_object()
            .unwrap()
            .iter()
            .filter_map(|(key, value)| {
                let limit = limits["routed_state"][key].as_integer().unwrap() as u64;
                (value.as_u64().unwrap() > limit).then(|| format!("{key}: {value}/{limit}"))
            })
            .collect::<Vec<_>>()
    };
    assert!(
        check(&measured).is_empty(),
        "{}",
        check(&measured).join("\n")
    );
    let limits = json!({"raw": limits["routed_state"]["raw"].as_integer().unwrap(), "brotli": limits["routed_state"]["brotli"].as_integer().unwrap(), "script": limits["routed_state"]["script"].as_integer().unwrap(), "script_brotli": limits["routed_state"]["script_brotli"].as_integer().unwrap()});
    for key in ["raw", "brotli", "script", "script_brotli"] {
        let mut growth = limits.clone();
        growth[key] = json!(limits[key].as_u64().unwrap() + 1);
        assert_eq!(
            check(&growth).len(),
            1,
            "{key}: growth is refused by the acceptance path"
        );
        growth[key] = json!(0);
        assert!(check(&growth).is_empty(), "shrinkage passes");
    }
}

#[test]
#[ignore = "Explicit release-byte capture for the thirteen-app baseline"]
fn routes_capture_release_artifacts() {
    let baseline: serde_json::Value =
        serde_json::from_value(recorded::json("events-baseline")).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mut hashes = json!({});
    let mut sizes = json!({});
    for app in baseline.as_object().unwrap().keys() {
        let site = dir.path().join(app.replace('/', "-"));
        let result = super::publish(app, &site, false);
        hashes[app] = json!(result
            .artifacts
            .iter()
            .map(|a| (&a.path[site.to_str().unwrap().len() + 1..], &a.revision))
            .collect::<std::collections::BTreeMap<_, _>>());
        sizes[app] = result.result["files"].clone();
    }
    std::fs::write(
        generate::root().join("target/route-release-artifact-hashes.json"),
        serde_json::to_vec_pretty(&hashes).unwrap(),
    )
    .unwrap();
    std::fs::write(
        generate::root().join("target/route-release-artifact-sizes.json"),
        serde_json::to_vec_pretty(&sizes).unwrap(),
    )
    .unwrap();
}

#[test]
fn boolean_gate_uses_a_transaction() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("app");
    std::fs::create_dir(&app).unwrap();
    std::fs::write(
        app.join("app.contract"),
        include_str!("../../../apps/web-fixture/routes/gates/boolean.contract"),
    )
    .unwrap();
    std::fs::copy(
        generate::root().join(generate::GATES).join("app.json"),
        app.join("app.json"),
    )
    .unwrap();
    let site = dir.path().join("site");
    super::publish(&app, &site, true);
    let case = generate::case(
        "boolean gate",
        app.to_str().unwrap(),
        "/items/a",
        json!([{"op":"cancelPrerequisite"}]),
        &[],
    );
    let file = dir.path().join("payload.json");
    std::fs::write(&file,serde_json::to_vec(&json!({"subject":"boolean gate","site":site,"pages":[super::routes::trace(&case)],"seeds":{},"seedCases":{}})).unwrap()).unwrap();
    super::carriers(&file, false);
    let source = std::fs::read_to_string(app.join("app.contract")).unwrap();
    assert_eq!(source.matches("enabled = false").count(), 1);
    std::fs::write(
        app.join("app.contract"),
        source.replace("enabled = false", "refresh item"),
    )
    .unwrap();
    let out = dir.path().join("refused");
    let result = exact_static_web::build(&super::publication(app, &out, false));
    assert_eq!(result.exit_code, 1);
    assert_eq!(
        result.findings[0].message,
        "Unsupported pair: resource refresh + scalar routes. Scalar routed refresh needs transactional action lowering"
    );
    assert!(!out.exists());
}
