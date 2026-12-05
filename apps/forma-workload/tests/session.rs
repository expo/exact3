mod support;
use exact_engine_api::host_seams::web_runtime::WebEvent as Event;
use exact_scene_schema::PropId;
use support::*;

#[test]
fn every_session_target_is_in_the_selected_compiled_route() {
    let session = manifest("forma-workload", "session.toml");
    let lab = contract::compile_path_mapped(&apps().join("duo-lab/app.contract")).unwrap();
    let map: serde_json::Value = serde_json::from_str(&lab.1.json(&lab.0.encode())).unwrap();
    let mut url = "/";
    for row in session["step"]
        .as_array()
        .unwrap()
        .iter()
        .chain(session["brief"].as_array().unwrap())
    {
        if let Some(next) = row.get("url").and_then(toml::Value::as_str) {
            url = next;
        }
        let app = row["app"].as_str().unwrap();
        let plan = if app == "duo-lab" {
            lab.0.clone()
        } else {
            starter_plan()
        };
        let r = boot(plan, if app == "duo-lab" { url } else { "/" });
        let active_panel = match url {
            "/arrangement" => "panel-arrangement",
            "/panes" => "panel-panes",
            "/" => "panel-fold",
            other => panic!("undeclared session URL {other}"),
        };
        let in_selected_panel = |id: u32| {
            let mut node = r.kernel().node(id).unwrap();
            loop {
                if let Some(panel) = node
                    .props
                    .str(PropId::Id)
                    .filter(|s| s.starts_with("panel-"))
                {
                    return panel == active_panel;
                }
                let Some(parent) = node.parent else {
                    return true;
                };
                node = r.kernel().node(parent).unwrap();
            }
        };
        if let Some(target) = row.get("reader").and_then(toml::Value::as_str) {
            assert!(
                in_selected_panel(view(&r, target)),
                "{} reader {target} is hidden at {url}",
                row["id"]
            );
        }
        if let Some(target) = row.get("node").and_then(toml::Value::as_str) {
            assert!(
                in_selected_panel(view(&r, target)),
                "{} target {target} is hidden at {url}",
                row["id"]
            );
        }
        if let Some(targets) = row.get("related_nodes").and_then(toml::Value::as_array) {
            for target in targets {
                assert!(in_selected_panel(view(&r, target.as_str().unwrap())));
            }
        }
        if let Some(component) = row.get("component").and_then(toml::Value::as_str) {
            let mut pending = r.roots();
            let mut found = false;
            while let Some(id) = pending.pop() {
                let node = r.kernel().node(id).unwrap();
                pending.extend(node.children());
                let Some((site, _)) = r.site_of(node.id) else {
                    continue;
                };
                if map["nodes"][site.0 as usize]["component"].as_str() == Some(component)
                    && in_selected_panel(node.id)
                {
                    found = true;
                    break;
                }
            }
            assert!(
                found,
                "{} component {component} is not selected at {url}",
                row["id"]
            );
        }
    }
}

#[test]
fn the_unnamed_icon_brief_introduces_a_new_compiled_name_and_keeps_activation() {
    let session = manifest("forma-workload", "session.toml");
    let brief = session["brief"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["id"].as_str() == Some("accessibility-fix"))
        .unwrap();
    let target = brief["node"].as_str().unwrap();
    // Before the brief the action has no name, and the compiler refuses it there.
    let refused = contract::compile(&starter_source()).unwrap_err();
    assert_eq!(refused.id, "lower-control-image-unnamed", "{refused}");
    let line = starter_source()
        .lines()
        .position(|l| l.contains(&format!("testId=\"{target}\"")));
    assert_eq!(Some(refused.span.line as usize - 1), line, "{refused}");
    let after = brief["name_after"]
        .as_str()
        .expect("brief must require a new name");
    assert!(!after.is_empty());
    let source = starter_source().replace(
        &format!("testId=\"{target}\""),
        &format!("testId=\"{target}\" aria-label=\"{after}\""),
    );
    let (plan, warnings) = contract::compile_warned(&source);
    assert!(warnings.is_empty(), "{warnings:?}");
    let mut r = boot(plan.unwrap(), "/");
    let id = view(&r, target);
    assert_eq!(
        r.kernel()
            .node(id)
            .unwrap()
            .props
            .str(PropId::AccessibilityLabel),
        Some(after)
    );
    r.dispatch(id, Event::Press).unwrap();
    assert_eq!(text(&r, "starter-count"), "1 action");
}
