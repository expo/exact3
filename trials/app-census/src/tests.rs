use super::*;
fn control(v: &Value) -> Result<(), String> {
    if v["compiler"]["counts"] != json!({}) {
        return Err("compiler control refused".into());
    }
    if v["engine"]["first_scene"]["Ok"].is_null() {
        return Err("engine control has no scene".into());
    }
    if v["web"]["exit"] != 0 {
        return Err("web control refused".into());
    }
    if v["audit"]["web"].as_object().is_some_and(|c| !c.is_empty()) {
        return Err("web table control refused".into());
    }
    if v["audit"]["engine"]
        .as_object()
        .is_some_and(|c| !c.is_empty())
    {
        return Err("engine table control refused".into());
    }
    if v["audit"]["apple"]
        .as_object()
        .is_some_and(|c| !c.is_empty())
    {
        return Err("Apple control refused".into());
    }
    Ok(())
}
#[test]
fn controls_stay_clean() {
    for name in ["hello", "notes"] {
        control(&survey(&root().join(format!("apps/{name}")))).unwrap();
    }
}
#[test]
fn seeded_control_node_refuses_through_the_same_audit() {
    let (mut p, map) =
        contract::compile_path_all(&root().join("apps/hello/app.contract"), true).unwrap();
    let map = map.unwrap();
    let mut v = json!({"app":"apps/hello","compiler":{"counts":{}},"engine":{"first_scene":{"Ok":"scene"}},"web":{"exit":0},"audit":audit(&p,&map,&root().join("apps/hello"))});
    control(&v).unwrap();
    p.nodes.to_mut()[0].node_type = exact_kernel::NodeType::NativeView as u8;
    v["audit"] = audit(&p, &map, &root().join("apps/hello"));
    let refused = control(&v).unwrap_err();
    println!("seeded NativeView in hello refused: {refused}");
    assert!(
        v["audit"]["web"].is_null(),
        "web findings come from the authored publication"
    );
    assert_eq!(v["audit"]["apple"]["scene.kind:NativeView"]["count"], 1);
}
#[test]
fn seeded_multiple_refusals_are_all_counted() {
    let app = root().join("apps/hello");
    let (mut plan, map) = contract::compile_path_all(&app.join("app.contract"), true).unwrap();
    let mut node = plan.nodes.iter().next().unwrap();
    plan.nodes.to_mut()[0].node_type = exact_kernel::NodeType::NativeView as u8;
    node.node_type = exact_kernel::NodeType::Canvas as u8;
    plan.nodes.to_mut().push(node);
    let result = audit(&plan, &map.unwrap(), &app);
    assert!(
        result["web"].is_null(),
        "web findings come from the authored publication"
    );
    assert_eq!(result["apple"]["scene.kind:NativeView"]["count"], 1);
    assert_eq!(result["apple"]["scene.kind:Canvas"]["count"], 1);
    println!("seeded NativeView and Canvas sites retained together for the scene");
}
#[test]
fn seeded_link_omission_is_refused_by_name() {
    let p = contract::compile_path(&root().join("apps/notes/app.contract")).unwrap();
    let mut links = exact_core_link::dynamic(exact_core_plan::StyleColumn::Web);
    links.routes = None;
    let host = HostInputs {
        viewport: DEFAULT_VIEWPORT,
        platform: Box::new(Fixed),
        column: exact_core_plan::StyleColumn::Web,
    };
    let e = CoreEngine::selected(p, 1, host, links).err().unwrap();
    assert!(e.contains("router") || e.contains("routes"), "{e}");
    println!("seeded omitted router refused: {e}");
}
#[test]
fn counts_and_whole_fixture_membership_are_not_truncated() {
    let mut paths = vec![];
    discover(&root().join("apps/web-fixture"), &mut paths);
    assert!(
        paths.len() >= 21,
        "the whole fixture corpus must be surveyed"
    );
    let mut f = Findings::default();
    for site in ["a", "b", "a"] {
        f.add("s", "c", site, "fixture:1".into(), "table");
    }
    f.add("s", "c", "a", "other:2".into(), "another validator");
    let v = f.value();
    assert_eq!(v["s"]["c"]["count"], 2);
    assert_eq!(v["s"]["c"]["sites"].as_array().unwrap().len(), 2);
}
#[test]
fn ceiling() {
    let lines = include_str!("main.rs").lines().count() + include_str!("tests.rs").lines().count();
    assert!(
        lines <= 1250,
        "tool grew to {lines} lines; ceiling is 1250 including formatted reading and tests"
    );
}
#[test]
fn published_fixture_controls_have_no_web_table_refusals() {
    for name in ["counter", "draft", "feed", "products", "routes", "saves"] {
        let app = root().join(format!("apps/web-fixture/{name}"));
        let (plan, map) = contract::compile_path_all(&app.join("app.contract"), true).unwrap();
        let a = audit(&plan, &map.unwrap(), &app);
        assert!(a["web"].is_null(), "{name}: {}", a["web"]);
    }
}

#[test]
fn a_source_only_fixture_counts_the_missing_manifest() {
    let app = root().join("apps/web-fixture/turn-shop/back-members");
    let (plan, map) = contract::compile_path_mapped(&app.join("app.contract")).unwrap();
    let findings = audit(&plan, &map, &app);
    for stage in ["apple", "web"] {
        let missing = findings[stage]
            .as_object()
            .unwrap()
            .iter()
            .filter(|(class, _)| {
                class.starts_with(match stage {
                    "apple" => "manifest unavailable:",
                    _ => "Cannot read app.json",
                })
            })
            .map(|(_, finding)| finding["count"].as_u64().unwrap())
            .sum::<u64>();
        assert_eq!(missing, 1, "{stage}: {findings}");
    }
}
#[test]
fn every_recorded_publication_has_a_clean_web_audit() {
    let reading: Value = serde_json::from_str(include_str!("../data/web-now.json")).unwrap();
    let mut accepted = 0;
    for entry in reading["entries"].as_array().unwrap() {
        let now = &entry["now"];
        if now["web"]["exit"] != 0 {
            continue;
        }
        let app = root().join(now["app"].as_str().unwrap());
        let (plan, map) = contract::compile_path_all(&app.join("app.contract"), true).unwrap();
        let findings = audit(&plan, &map.unwrap(), &app);
        assert!(
            findings["web"].is_null(),
            "{}: {}",
            app.display(),
            findings["web"]
        );
        assert!(
            !now.get("apple-builds").is_some(),
            "web reading invokes Apple builds"
        );
        accepted += 1;
    }
    assert!(accepted >= 20, "only {accepted} publications checked");
}
#[test]
fn root_all_classes_stay_retired() {
    let app = root().join("apps/web-fixture");
    let (plan, map) = contract::compile_path_all(&app.join("app.contract"), true).unwrap();
    let findings = audit(&plan, &map.unwrap(), &app);
    assert!(findings["web"].is_null(), "{}", findings["web"]);
}

#[test]
fn compiler_all_diagnostics_reproduces_the_recorded_refusals() {
    for (name, expected) in [("web-fixture", json!({})), ("forma-starter", json!({}))] {
        let errors =
            contract::compile_path_all(&root().join(format!("apps/{name}/app.contract")), true)
                .err()
                .unwrap_or_default();
        let mut counts = BTreeMap::<String, usize>::new();
        for e in errors {
            *counts.entry(e.id).or_default() += 1;
        }
        assert_eq!(json!(counts), expected);
    }
}
#[test]
fn web_nodes_and_props_recount() {
    let mut rows = serde_json::Map::new();
    let mut apps = serde_json::Map::new();
    let mut paths = vec![];
    for name in [
        "hello",
        "notes",
        "caltrain",
        "web-fixture",
        "forma-starter",
        "duo-lab",
    ] {
        let app = root().join(format!("apps/{name}"));
        if name == "web-fixture" {
            discover(&app, &mut paths);
        } else {
            paths.push(app);
        }
    }
    assert!(
        paths.len() >= 26,
        "all controls and fixture entries must be surveyed"
    );
    for app in paths {
        let name = app
            .strip_prefix(root().join("apps"))
            .unwrap()
            .to_str()
            .unwrap();
        let (plan, map) = match contract::compile_path_all(&app.join("app.contract"), true) {
            Ok(compiled) => compiled,
            Err(errors) => {
                apps.insert(
                    name.into(),
                    json!({"unknown":errors.iter().map(|e|&e.id).collect::<Vec<_>>()}),
                );
                continue;
            }
        };
        let findings = audit(&plan, &map.unwrap(), &app);
        let mut classes = serde_json::Map::new();
        if let Some(web) = findings["web"].as_object() {
            for (class, value) in web {
                if class.contains(" node projection") || class.contains(" property ") {
                    rows.insert(format!("{name}/{class}"), value.clone());
                    classes.insert(class.clone(), value.clone());
                }
            }
        }
        apps.insert(name.into(), json!({"classes":classes}));
    }
    let before: Value = serde_json::from_str(include_str!("../data/nodes-before.json")).unwrap();
    let latest: Value = serde_json::from_str(include_str!("../data/web-now.json")).unwrap();
    for (class, value) in &rows {
        let baseline = before["classes"][class]["count"]
            .as_u64()
            .or_else(|| {
                latest["entries"].as_array().unwrap().iter().find_map(|e| {
                    let name = e["now"]["app"].as_str()?.strip_prefix("apps/")?;
                    let key = class.strip_prefix(&format!("{name}/"))?;
                    e["now"]["audit"]["web"][key]["count"].as_u64()
                })
            })
            .unwrap_or(0);
        assert!(
            value["count"].as_u64().unwrap() <= baseline,
            "new class {class}"
        );
    }
    let data = json!({"classes":rows,"apps":apps});
    if let Some(path) = std::env::var_os("EXACT_NODES_RECOUNT") {
        std::fs::write(path, serde_json::to_vec_pretty(&data).unwrap()).unwrap();
    }
    println!("{data}");
}

/// The web expression classes, by class: sites and distinct source locations. Run before and after a lowering change.
#[test]
#[ignore = "a recount, printed"]
fn web_expression_classes() {
    let mut apps = vec![];
    for a in [
        "hello",
        "notes",
        "caltrain",
        "web-fixture",
        "forma-starter",
        "duo-lab",
    ] {
        let p = root().join(format!("apps/{a}"));
        if a == "web-fixture" {
            discover(&p, &mut apps);
        } else {
            apps.push(p);
        }
    }
    let mut total = BTreeMap::<String, (usize, std::collections::BTreeSet<String>)>::new();
    for app in apps {
        let Ok((p, map)) = contract::compile_path_all(&app.join("app.contract"), true) else {
            continue;
        };
        let web = audit(&p, &map.unwrap(), &app)["web"].clone();
        for (class, v) in web.as_object().into_iter().flatten() {
            for s in v["sites"].as_array().unwrap().iter().filter(|s| {
                s["evidence"]
                    .as_str()
                    .unwrap()
                    .starts_with("shared emitter expression")
            }) {
                let e = total.entry(class.clone()).or_default();
                e.0 += 1;
                e.1.insert(s["location"].as_str().unwrap().to_string());
                println!(
                    "site {} {class} {}",
                    public(&app.display().to_string()),
                    s["location"]
                );
            }
        }
    }
    for (class, (n, locations)) in &total {
        println!("class {n} {} {class}", locations.len());
    }
    println!(
        "total {} sites, {} locations",
        total.values().map(|v| v.0).sum::<usize>(),
        total
            .values()
            .flat_map(|v| v.1.iter())
            .collect::<std::collections::BTreeSet<_>>()
            .len()
    );
}

#[test]
fn default_workloads_include_every_tracked_app_entry() {
    let expected: std::collections::BTreeSet<_> = git(&["ls-files", "apps"])
        .lines()
        .filter_map(|p| p.strip_suffix("/app.contract"))
        .map(|p| root().join(p))
        .collect();
    let actual: std::collections::BTreeSet<_> = workloads(&[]).into_iter().collect();
    assert_eq!(actual, expected);
    assert!(actual.len() >= 30);
    assert_eq!(
        workloads(&["apps/hello".into(), "apps/hello".into()]).len(),
        1
    );
}

#[test]
fn native_fixture_styles_use_product_admission_and_refuse_an_unsupported_style() {
    for name in [
        "apple-fields",
        "apple-alerts",
        "apple-appearance",
        "apple-navigation",
    ] {
        let app = root().join("apps").join(name);
        let (mut plan, map) = contract::compile_path_all(&app.join("app.contract"), true).unwrap();
        let map = map.unwrap();
        let findings = audit(&plan, &map, &app);
        assert!(
            !findings["apple"].as_object().is_some_and(|rows| rows
                .keys()
                .any(|name| name.starts_with("style not carried:"))),
            "{name}: {findings}"
        );
        if name == "apple-fields" {
            let binding = plan
                .bindings
                .to_mut()
                .iter_mut()
                .find(|b| b.kind == exact_plan::BindingKind::Style)
                .unwrap();
            binding.id = exact_kernel::generated::StyleId::TouchAction as u16;
            let seeded = audit(&plan, &map, &app);
            assert_eq!(
                seeded["apple"]["style not carried:touch_action"]["count"], 1,
                "{seeded}"
            );
        }
    }
}

#[test]
fn vector_fixture_has_no_apple_findings() {
    let app = root().join("apps/apple-vectors");
    let (plan, map) = contract::compile_path_mapped(&app.join("app.contract")).unwrap();
    let reading = audit(&plan, &map, &app);
    let count: u64 = reading["apple"]
        .as_object()
        .into_iter()
        .flat_map(|v| v.values())
        .map(|v| v["count"].as_u64().unwrap())
        .sum();
    eprintln!(
        "vector fixture: {count} Apple findings: {}",
        reading["apple"]
    );
    assert_eq!(count, 0);
}
