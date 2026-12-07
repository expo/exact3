const _: &str = include_str!("../../ratchets/routed_state.toml");
const _: &str = include_str!("../../ratchets/routed_input_pages.toml");
use super::{generate, recorded};
use serde_json::{json, Value};
use std::path::Path;

#[test]
fn links_publish_canonical_anchors() {
    let dir = tempfile::tempdir().unwrap();
    let result = exact_static_web::build(&exact_static_web::Build {
        app: generate::root().join("apps/web-fixture/routes/links"),
        out: dir.path().join("site"),
        development: false,
        fragment: None,
    });
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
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
        let built = exact_static_web::build(&exact_static_web::Build {
            app: generate::root().join(format!("apps/web-fixture/routes/{name}")),
            out: out.clone(),
            development: false,
            fragment: None,
        });
        assert_eq!(built.exit_code, 0, "{:?}", built.findings);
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

fn checked_router(
    plan: &exact_plan::Plan,
) -> Result<Option<Box<dyn exact_runner::runner::router::Routing>>, exact_runner::runner::RunnerError>
{
    use exact_plan::{Plan, Stdlib, Value};
    use exact_route::Router;
    use exact_runner::runner::router::{routing, RouterChange, Routing};
    use exact_runner::runner::RunnerError;
    use exact_runner::share_in::Claims;
    use std::cell::RefMut;

    struct Checked {
        inner: Box<dyn Routing>,
        plan: Plan,
    }
    impl Routing for Checked {
        fn change(&self, value: &Value) -> Result<Option<RouterChange>, RunnerError> {
            let Some(mut change) = self.inner.change(value)? else {
                return Ok(None);
            };
            let url = change.location();
            match exact_engine_host::canonical_url(&self.plan, Some(&url)) {
                Ok(canonical) => change.url = canonical,
                Err(e) => {
                    let route = self
                        .plan
                        .routes
                        .iter()
                        .find(|r| self.plan.str(r.pattern) == change.pattern)
                        .map_or("no declared route", |r| self.plan.str(r.name));
                    return Err(RunnerError::Router(format!(
                        "the location table refuses `{url}` (route `{route}`): {e}"
                    )));
                }
            }
            Ok(Some(change))
        }
        fn slot(&self) -> exact_plan::SlotsId {
            self.inner.slot()
        }
        fn call(&self, plan: &Plan, f: Stdlib, args: &[Value]) -> Option<Value> {
            self.inner.call(plan, f, args)
        }
        fn refuse(&self, intent: &str, message: &str) {
            self.inner.refuse(intent, message)
        }
        fn initial(&self, carried: Option<&Router>, launch: &str) -> Result<Value, RunnerError> {
            self.inner.initial(carried, launch)
        }
        fn read(&self, value: &Value) -> Option<Router> {
            self.inner.read(value)
        }
        fn back_to(&self, value: &Value, source: u64, destination: u64) -> Option<Value> {
            self.inner.back_to(value, source, destination)
        }
        fn root(&self, value: &Value, location: &str) -> Option<Value> {
            self.inner.root(value, location)
        }
        fn commit(&mut self, value: Value, change: Option<RouterChange>) {
            self.inner.commit(value, change)
        }
        fn take_refusals(&self) -> Vec<String> {
            self.inner.take_refusals()
        }
        fn take_change(&mut self) -> Option<RouterChange> {
            self.inner.take_change()
        }
        fn ahead(&self) -> Option<&str> {
            self.inner.ahead()
        }
        fn set_forward(&mut self, forward: bool) {
            self.inner.set_forward(forward)
        }
        fn matches_pattern(&self, location: &str) -> bool {
            self.inner.matches_pattern(location)
        }
        fn one_location(&self) -> bool {
            self.inner.one_location()
        }
        fn share(&self, token: &str, files: Value) -> bool {
            self.inner.share(token, files)
        }
        fn claims(&self, seed: f64) -> RefMut<'_, Claims> {
            self.inner.claims(seed)
        }
        fn fragment_due(&self) -> bool {
            self.inner.fragment_due()
        }
        fn take_fragment(&mut self) -> Option<(u64, String, u64)> {
            self.inner.take_fragment()
        }
        fn activated(&self) -> bool {
            self.inner.activated()
        }
        fn forget_activation(&self) {
            self.inner.forget_activation()
        }
    }
    let Some(inner) = routing(plan)? else {
        return Ok(None);
    };
    Ok(Some(Box::new(Checked {
        inner,
        plan: plan.clone(),
    })))
}

fn link_trace(case: &generate::Case) -> serde_json::Value {
    use exact_kernel::{Kernel, PropId};
    let plan =
        contract::compile_path(&generate::root().join(&case.subject).join("app.contract")).unwrap();
    let links = exact_runner::RunnerLinks {
        router: Some(checked_router),
        ..exact_runner::RunnerLinks::ALL
    };
    let mut runner = exact_runner::Runner::boot_with_delivery_linked(
        links,
        plan,
        (),
        Kernel::with_monospace(),
        None,
        vec![],
        Default::default(),
        Default::default(),
        &case.entry,
    )
    .unwrap();
    let mut frames = vec![];
    let mut url = String::new();
    let mut visits = vec![];
    for step in std::iter::once(None).chain(case.steps.iter().map(Some)) {
        let mut verdict = "Accepted";
        if let Some(step) = step {
            let key = runner
                .kernel()
                .find_first_by_test_id(step["id"].as_str().unwrap())
                .unwrap();
            let node = runner.kernel().node_by_key(key).unwrap();
            if step["op"] == "link" {
                let href =
                    exact_engine_host::canonical_url(runner.plan(), node.props.str(PropId::Href))
                        .unwrap();
                runner.host_go(&href).unwrap();
            } else if step["op"] == "navigate" {
                let id = node.id;
                verdict = if runner
                    .dispatch(
                        id,
                        exact_runner::Event::Navigate(step["url"].as_str().unwrap().into()),
                    )
                    .is_ok()
                {
                    "Accepted"
                } else {
                    "CommitRefused"
                };
            } else {
                let id = node.id;
                runner.dispatch(id, exact_runner::Event::Press).unwrap();
            }
        }
        if let Some(change) = runner.take_router_change() {
            url = change.location();
            visits = change.visits;
        }
        fn read(
            node: exact_kernel::NodeRef<'_>,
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
                    exact_engine_host::canonical_url(plan, Some(href)).unwrap(),
                );
            }
            for child in node.child_nodes() {
                read(child, plan, texts, links);
            }
        }
        let mut texts = Default::default();
        let mut links = Default::default();
        for root in runner.kernel().roots() {
            read(
                runner.kernel().node(root).unwrap(),
                runner.plan(),
                &mut texts,
                &mut links,
            );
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
    let result = exact_static_web::build(&exact_static_web::Build {
        app: generate::root().join(generate::GATES),
        out: dir.path().join("site"),
        development: false,
        fragment: None,
    });
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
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
    for row in files.as_array().unwrap() {
        let file = row["file"].as_str().unwrap();
        let original = std::fs::read_to_string(site.join(file)).unwrap();
        let count = original.matches(from).count();
        assert!(count <= 1, "{seed} repeats {from:?} in {file}");
        applied += count;
        let target = mutant.join(file);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(target, original.replacen(from, to, 1)).unwrap();
    }
    assert!(applied > 0, "{seed} needs {from:?} in {site:?}");
}

fn browser(apps: &[(&str, &str)]) {
    let dir = tempfile::tempdir().unwrap();
    let mut sites = json!({});
    for &(name, app) in apps {
        let site = dir.path().join(name);
        let result = exact_static_web::build(&exact_static_web::Build {
            app: generate::root().join(app),
            out: site.clone(),
            development: matches!(
                name,
                "links" | "navigate" | "stateDevelopment" | "visitDevelopment"
            ),
            fragment: None,
        });
        assert_eq!(result.exit_code, 0, "{app}: {:?}", result.findings);
        let mutations: &[(&str, &str, &str)] = match name {
            "state" | "stateDevelopment" => &[(
                "unreachable-entry-kept",
                "history[push?'pushState':'replaceState']",
                "history[push&&!navigation.entries()[navigation.currentEntry.index+1]?'pushState':'replaceState']",
            )],
            "visit" | "visitDevelopment" => &[
                (
                    "visit-shown-on-another",
                    "if(saved?.[2]===raw&&current().scope===routeScope)keptLoad(visit[0],saved[0]);",
                    "if(saved?.[2]===raw&&current().scope===routeScope)keptLoad(visit[0],saved[0]);else if(!arrival){const other=stack.findLast(e=>e[2]===d.url);if(other)keptLoad(visit[0],other[0]);}",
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
            let built = exact_static_web::build(&exact_static_web::Build {
                app: generate::root().join(app),
                out: release.clone(),
                development: false,
                fragment: None,
            });
            assert_eq!(built.exit_code, 0, "{:?}", built.findings);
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
    let result = exact_static_web::build(&exact_static_web::Build {
        app: generate::root().join(generate::GATES),
        out: dir.path().join("site"),
        development: false,
        fragment: None,
    });
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    let html = std::fs::read_to_string(dir.path().join("site/index.html")).unwrap();
    let script = recorded::inline_scripts(&html);
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut child = Command::new("bun").args(["-e", "import{brotliCompressSync,constants as c}from'node:zlib';console.log(brotliCompressSync(Buffer.from(await Bun.stdin.arrayBuffer()),{params:{[c.BROTLI_PARAM_QUALITY]:11,[c.BROTLI_PARAM_LGWIN]:22}}).length)"]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(script.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let script_brotli: usize = String::from_utf8(output.stdout)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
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
        let result = exact_static_web::build(&exact_static_web::Build {
            app: generate::root().join(app),
            out: site.clone(),
            development: false,
            fragment: None,
        });
        assert_eq!(result.exit_code, 0, "{app}: {:?}", result.findings);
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
    let result = exact_static_web::build(&exact_static_web::Build {
        app: app.clone(),
        out: site.clone(),
        development: true,
        fragment: None,
    });
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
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
    let result = exact_static_web::build(&exact_static_web::Build {
        app,
        out: out.clone(),
        development: false,
        fragment: None,
    });
    assert_eq!(result.exit_code, 1);
    assert_eq!(
        result.findings[0].message,
        "Unsupported pair: resource refresh + scalar routes. Scalar routed refresh needs transactional action lowering"
    );
    assert!(!out.exists());
}
