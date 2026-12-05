use exact_engine_api::host_seams::web_runtime::{
    WebDom as Kernel, WebEvent as Event, WebRunner as Runner,
};
use exact_scene::{walk, Facts, Heading, Role};
use exact_scene_schema::dom::Offer;
use std::path::Path;

fn check(plan: exact_plan::Plan) -> Result<(), String> {
    let mut runner =
        Runner::boot(plan, (), Kernel::with_monospace(), Default::default(), "/nowhere")
            .map_err(|e| format!("{e:?}"))?;
    for root in runner.roots() {
        runner.kernel_mut().compute_layout(root, Offer::definite(390., 844.)).unwrap();
    }
    let tables = walk(runner.kernel(), &Facts::default())?;
    let mut snapshot = exact_scene::Snapshot::default();
    let revision = exact_scene::Producer::new(1, 1).unwrap().next(tables).unwrap().unwrap();
    snapshot.apply(&revision)?;
    let find = |id: &str| {
        runner
            .kernel()
            .find_by_test_id(id)
            .first()
            .and_then(|key| runner.kernel().node_by_key(*key))
            .map(|n| n.id)
            .ok_or_else(|| format!("missing {id}"))
    };
    let title = find("not-found-title")?;
    if snapshot.role(title) != Some(Role::Heading)
        || snapshot.row::<Heading>(title).map(|(h, _)| h.level) != Some(1)
    {
        return Err("not-found title needs heading level 1".into());
    }
    let texts: Vec<_> = snapshot
        .all_reading_order()
        .into_iter()
        .filter_map(|id| snapshot.row::<exact_scene::Text>(id).map(|(_, text)| text.as_str()))
        .collect();
    if texts != ["Page not found", "There is no page at /nowhere.", "Home"] {
        return Err(format!("not-found page differs: {texts:?}"));
    }
    let home = find("not-found-home")?;
    runner.dispatch(home, Event::Press).map_err(|e| format!("Home press: {e:?}"))?;
    if runner.take_router_change().is_none_or(|change| change.location() != "/")
        || !runner.kernel().find_by_test_id("not-found").is_empty()
    {
        return Err("Home press must navigate to the notes root".into());
    }
    Ok(())
}

#[test]
fn authored_not_found_pages_and_seeded_wrong_heading_or_home() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    for app in ["apps/notes", "apps/web-fixture/pages"] {
        let path = root.join(app).join("app.contract");
        let source = std::fs::read_to_string(&path).unwrap();
        check(contract::compile_path(&path).unwrap()).unwrap();
        for (from, to, reason) in [
            ("h1 \"Page not found\"", "text \"Page not found\"", "heading level 1"),
            ("nav = go(nav, path(\"notes\"))", "nav = nav", "Home press must navigate"),
        ] {
            assert!(source.contains(from), "seed does not touch {app}: {from}");
            let seeded = contract::compile_path_source(&path, &source.replace(from, to)).unwrap();
            assert!(check(seeded).unwrap_err().contains(reason));
        }
    }
}
