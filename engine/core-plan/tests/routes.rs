use exact_core_eval::routes::Routes;
use exact_plan::Value;
#[test]
fn a_forged_route_keeps_neither_a_duplicate_identity_nor_an_unmatched_url() {
    let p=contract::compile("routes nav\n  tab home \"/\"\n    post \"/p/:id\"\n\ncomponent App\n  view\n    text \"home\"\n").unwrap();
    let routes = Routes::new(&p).unwrap();
    let value = routes.launch("/p/1").unwrap();
    let mut r = routes.router(&value).unwrap();
    assert_eq!(routes.value(&r), value);
    let old = r.tabs[0].stack[1].id;
    r.tabs[0].stack[1].id = r.tabs[0].stack[0].id;
    assert!(routes.router(&routes.value(&r)).is_none());
    r.tabs[0].stack[1].id = old;
    r.tabs[0].stack[1].url = "/undeclared".into();
    assert!(routes.router(&routes.value(&r)).is_none());
    assert!(routes.router(&Value::Unit).is_none());
}

/// A refused launch boots `/` and a refused verb keeps the router; both are
/// journaled with the runner's words, once per commit.
#[test]
fn refused_launch_and_push_are_journaled_as_the_runner_journals_them() {
    let p = contract::compile(
        "routes nav\n  tab home \"/\"\n\ncomponent App\n  state target = \"/nowhere\"\n  state empty = \"\"\n  state answer = push(nav, target)\n  action again\n    answer = push(nav, target)\n  action bad\n    answer = push(nav, target)\n    target = encodeRouteSegment(empty)\n  view\n    text \"home\"\n",
    )
    .unwrap();
    let core = exact_core_plan::boot_at(&p, 1, Default::default(), "/missing", 0.).unwrap();
    let runner = exact_runner::Runner::boot(
        p.clone(),
        (),
        exact_kernel::Kernel::with_monospace(),
        Default::default(),
        "/missing",
    )
    .unwrap();
    // The runner stamps each line with its clock; the core's journal is unstamped.
    let journal: Vec<_> = (runner.journal())
        .filter_map(|l| l.strip_prefix("t=0 ").filter(|l| l.starts_with("router ")))
        .collect();
    assert_eq!(journal.len(), 2, "{journal:?}");
    assert_eq!(core.journal(), journal);
    let mut core = core;
    core.action(exact_plan::ActionsId(0), &[]).unwrap();
    assert_eq!(
        core.journal().len(),
        3,
        "a later commit journals its refusal again"
    );
    let refused = core.action(exact_plan::ActionsId(1), &[]).unwrap_err();
    assert!(
        format!("{refused:?}").contains("PathParameter"),
        "{refused:?}"
    );
    assert_eq!(core.journal().len(), 3, "a refused turn journals nothing");
    let home = exact_core_plan::boot_at(&p, 2, Default::default(), "/", 0.).unwrap();
    assert_eq!(core.slot(p.router.unwrap()), home.slot(p.router.unwrap()));
    assert_eq!(home.journal().len(), 1);
}

#[test]
fn build_routes_select_deep_links_and_keep_the_session_router() {
    let p = contract::compile("routes nav\n  tab home \"/\" render=build\n    post \"/p/1\" render=build\n\ncomponent App\n  action home\n    nav = go(nav, \"/\")\n  view\n    text top(nav).url\n").unwrap();
    assert!(exact_core_plan::admit(&p).unwrap().missing.is_empty());
    let mut session = exact_core_plan::boot_at(&p, 1, Default::default(), "/p/1", 0.).unwrap();
    assert_eq!(session.reader().node_at(0).unwrap().text, "/p/1");
    session.action(exact_plan::ActionsId(0), &[]).unwrap();
    assert_eq!(session.reader().node_at(0).unwrap().text, "/");
}
