//! The scene walk's one traversal answers, for every node, what `site_of` answers for it
//! alone: the plan site and every key and arm crossed.
use super::*;
use exact_runner::instance::InstanceStep;

type Sites = Vec<(exact_kernel::ViewId, exact_plan::NodesId, Vec<InstanceStep>)>;

/// Nodes compared, keyed nodes among them, and the nodes the two reads disagree on.
fn compare(engine: &Interim, all: Sites) -> (usize, usize, Vec<String>) {
    let runner = engine.runner.as_ref().unwrap();
    let mut one = std::collections::HashMap::new();
    for (view, site, steps) in all {
        one.entry(view).or_insert((site, steps));
    }
    let (mut compared, mut keyed, mut wrong) = (0, 0, vec![]);
    let kernel = runner.kernel();
    let mut stack = kernel.roots();
    while let Some(view) = stack.pop() {
        let Some(node) = kernel.node(view) else {
            continue;
        };
        stack.extend(node.children());
        let alone = runner.site_of(view);
        compared += alone.is_some() as usize;
        let rows = |s: &[InstanceStep]| s.iter().any(|s| matches!(s, InstanceStep::Row { .. }));
        keyed += alone.as_ref().is_some_and(|(_, s)| rows(s)) as usize;
        if alone != one.remove(&view) {
            wrong.push(format!("{view:?}"));
        }
    }
    (compared, keyed, wrong)
}

fn feed() -> Interim {
    let app = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/web-fixture/feed");
    let mut engine = Interim::new(&app.join("app.contract"), 1).unwrap();
    engine.open("/").unwrap();
    let body = br#"[{"id":"a","title":"A"},{"id":"b","title":"B"},{"id":"c","title":"C"}]"#;
    for w in engine.take_work() {
        let reply = Reply::Response {
            status: 200,
            headers: vec![],
            body: body.to_vec(),
        };
        assert_eq!(engine.deliver(&w.capability, reply), Verdict::Accepted);
    }
    engine
}

fn notes() -> Interim {
    let app = token_tests::App::notes();
    let mut engine = Interim::new(&app.path().join("app.contract"), 1).unwrap();
    let report = exact_engine_slice::run(&mut engine, app.path()).unwrap();
    assert!(report.failures().is_empty(), "{:#?}", report.failures());
    engine
}

#[test]
fn one_traversal_answers_what_each_node_alone_does() {
    for (name, engine, floor) in [("feed", feed(), 3), ("notes", notes(), 2)] {
        let all = engine.runner.as_ref().unwrap().sites_all();
        let (compared, keyed, wrong) = compare(&engine, all);
        eprintln!(
            "{name}: {compared} nodes, {keyed} in rows, {} wrong",
            wrong.len()
        );
        assert!(wrong.is_empty(), "{name}: {wrong:?}");
        assert!(
            compared > floor && keyed >= floor,
            "{name}: {compared} {keyed}"
        );
    }
}

/// Seed: a traversal that loses the rows' keys is refused.
#[test]
fn seeded_traversal_without_row_keys_is_refused() {
    let engine = feed();
    let mut all = engine.runner.as_ref().unwrap().sites_all();
    for (_, _, steps) in &mut all {
        steps.retain(|s| !matches!(s, InstanceStep::Row { .. }));
    }
    let (_, keyed, wrong) = compare(&engine, all);
    assert!(keyed >= 3 && wrong.len() == keyed, "{keyed} {wrong:?}");
}

#[test]
fn a_shared_node_explains_the_guard_of_its_own_use() {
    let app = tempfile::tempdir().unwrap();
    let entry = app.path().join("app.contract");
    std::fs::write(
        &entry,
        r#"component App
  state show = false
  action reveal
    show = true
  view
    column
      button "show" press=reveal
      Badge(id="a")
      if show
        Badge(id="b")
component Badge
  props
    id: string
  view
    text id testId=id
"#,
    )
    .unwrap();
    let mut engine = Interim::new(&entry, 1).unwrap();
    engine.open("/").unwrap();
    let explained = engine.excluded("b").expect("b has an authored guard");
    assert_eq!(explained.len(), 1);
    assert_eq!(explained[0].kind, "condition");
    assert_eq!(explained[0].now, "false");
    assert_eq!(explained[0].reads, ["show"]);
    assert!(engine.excluded("a").unwrap().is_empty());
}

#[test]
fn a_true_arm_without_mounted_nodes_does_not_hide_the_false_inner_guard() {
    let app = tempfile::tempdir().unwrap();
    let entry = app.path().join("app.contract");
    std::fs::write(
        &entry,
        r#"component App
  state outer = true
  state inner = false
  view
    column
      Badge(id="other")
      if outer
        if inner
          Badge(id="b")
component Badge
  props
    id: string
  view
    text id testId=id
"#,
    )
    .unwrap();
    let mut engine = Interim::new(&entry, 1).unwrap();
    engine.open("/").unwrap();
    let explained = engine.excluded("b").unwrap();
    assert_eq!(explained.len(), 1);
    assert_eq!(explained[0].kind, "condition");
    assert_eq!(explained[0].now, "false");
    assert_eq!(explained[0].reads, ["inner"]);
}

#[test]
fn a_shared_guard_reads_the_state_that_supplied_its_match_binding() {
    let app = tempfile::tempdir().unwrap();
    let entry = app.path().join("app.contract");
    std::fs::write(
        &entry,
        r#"component App
  state outer = some(true)
  state flag = some(false)
  view
    column
      Badge(id="a", show=true)
      match outer
        case some(unused)
          match flag
            case some(enabled)
              Badge(id="b", show=enabled)
            case none
              text "No flag"
        case none
          text "No outer value"
component Badge
  props
    id: string
    show: bool
  view
    column
      if show
        text id testId=id
"#,
    )
    .unwrap();
    let mut engine = Interim::new(&entry, 1).unwrap();
    engine.open("/").unwrap();
    let excluded = engine.excluded("b").unwrap();
    let [guard] = excluded.as_slice() else {
        panic!("one guard should exclude b: {excluded:?}");
    };
    assert!(guard.use_id.is_some(), "{guard:?}");
    assert_eq!((guard.kind, guard.now), ("condition", "false"));
    assert_eq!(guard.reads, ["flag"]);
    assert!(engine.excluded("a").unwrap().is_empty());
}

#[test]
fn plans_without_shared_uses_record_plain_mounts_in_scene_order() {
    let engine = feed();
    assert!(engine.plan.component_uses.is_empty());
    let plain = engine
        .plain_mounts()
        .expect("a plain plan selects the plain walk");
    assert!(!plain.is_empty());
    let shown = engine.scene();
    assert!(shown.iter().all(|node| node.use_id.is_none()));
    let projected: Vec<_> = shown
        .into_iter()
        .map(|node| (node.site, node.keys.unwrap()))
        .collect();
    assert_eq!(plain, projected);
}

#[cfg(debug_assertions)]
#[test]
fn plain_inspection_under_nested_arms_does_not_resolve_shared_uses() {
    let app = tempfile::tempdir().unwrap();
    let entry = app.path().join("app.contract");
    let source = r#"component App
  state outer = true
  state inner = false
  view
    column
      if outer
        if inner
          text "Then"
        else
          text "Else" testId="shown"
"#;
    std::fs::write(&entry, source).unwrap();
    let mut engine = Interim::new(&entry, 1).unwrap();
    assert!(engine.plan.component_uses.is_empty());
    engine.open("/").unwrap();
    let Answered::Node(Some(node)) = engine
        .sync(Question::Find {
            test_id: "shown".into(),
        })
        .unwrap()
    else {
        panic!("the nested else arm must be mounted");
    };
    let Answered::Site(site) = engine.sync(Question::Site { node }).unwrap() else {
        panic!("the mounted node must answer its authored site");
    };
    assert_eq!(
        &source[site.source.start as usize..site.source.end as usize],
        "text \"Else\" testId=\"shown\""
    );
    assert!(site.instance.is_none());
    assert_eq!(engine.take_development_visits(), 0);
}

#[test]
fn verification_token_edits_keep_caller_records_omitted() {
    let app = tempfile::tempdir().unwrap();
    let entry = app.path().join("app.contract");
    std::fs::write(&entry, "component App\n  view\n    column\n      Badge(id=\"a\")\n      Badge(id=\"b\")\ncomponent Badge\n  props\n    id: string\n  view\n    text id testId=id color=\"ink\"\n").unwrap();
    let design = app.path().join("app.forma");
    std::fs::write(&design, "forma app\n\ntheme\n  ink = #111111\n").unwrap();
    let compiled = Compiled::for_verification(&entry).unwrap();
    let mut engine = Interim::compiled(&compiled, 1).unwrap();
    engine.open("/").unwrap();
    let Answered::Node(Some(badge)) = engine
        .sync(Question::Find {
            test_id: "b".into(),
        })
        .unwrap()
    else {
        panic!("the shared badge must be mounted");
    };
    let check = |engine: &mut Interim| {
        let (table, uses) = engine.development_locations().unwrap();
        assert!(table.contract_revision().is_none());
        assert!(uses.is_none());
        let site = engine.site(badge).unwrap();
        assert!(site.instance.is_none());
        assert_eq!(
            engine.at.files[site.source.file as usize],
            Path::new("app.contract")
        );
    };
    check(&mut engine);
    let before = engine.plan.encode();
    let edited = engine.sync(Question::SetToken {
        name: "ink".into(),
        value: "#222222".into(),
    });
    assert!(matches!(edited, Ok(Answered::Texts(diff)) if !diff.is_empty()));
    assert_ne!(engine.plan.encode(), before);
    assert!(std::fs::read_to_string(design).unwrap().contains("#222222"));
    check(&mut engine);
    let (_, development) = contract::compile_path_mapped(&entry).unwrap();
    assert_eq!(development.component_use_count(), 2);
}

#[test]
fn a_shared_site_read_counts_its_frame_probe() {
    let app = tempfile::tempdir().unwrap();
    let entry = app.path().join("app.contract");
    std::fs::write(&entry, "component App\n  view\n    column\n      Badge(id=\"a\")\n      Badge(id=\"b\")\ncomponent Badge\n  props\n    id: string\n  view\n    text id testId=id\n").unwrap();
    let mut engine = Interim::new(&entry, 1).unwrap();
    assert!(!engine.plan.component_uses.is_empty());
    engine.open("/").unwrap();
    let Answered::Node(Some(node)) = engine
        .sync(Question::Find {
            test_id: "b".into(),
        })
        .unwrap()
    else {
        panic!("the shared badge must be mounted");
    };
    engine.take_development_visits();
    let Answered::Site(site) = engine.sync(Question::Site { node }).unwrap() else {
        panic!("the mounted node must answer its authored site");
    };
    assert!(site.instance.is_some());
    assert_eq!(engine.take_development_visits(), 1);
}
